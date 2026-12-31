//! Unauthenticated ingress: the handshake and the hello must not be a lever on
//! the accept loop, on a task, or on a socket.
//!
//! Four properties, each a failure mode the pre-#508 shape had:
//!
//! * a stalled peer (connected, sent nothing) must not hold the accept loop —
//!   the old loop awaited the transport handshake inline for its whole 5 s
//!   timeout, so every later connection waited behind it;
//! * a stalled hello (the one-byte plain selector, then nothing) must be timed
//!   out — the old hello read had no deadline and held the task, the socket and
//!   the pending slot until the process ended;
//! * more pending handshakes than the per-IP bound must be closed promptly,
//!   not queued forever, and dropping them must free the slots;
//! * a healthy handshake must stay invisible to the log budget — measured by
//!   `log_budget_test`, which drives the real binary.
//!
//! The client here is hand-written over the published `NoiseTransport` and a
//! three-value mirror of the control hello, so the test measures a handshake,
//! not a client implementation. Run serially: `--test-threads=1`.
#![cfg(all(feature = "noise", feature = "server"))]
#![expect(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "a test unwraps, expects and asserts on values it just produced"
)]

mod common;

use anyhow::Result;
use common::run_molehill_server;
use molehill_rathole::{
    AddrMaybeCached, CURRENT_PROTO_VERSION as PROTO, MaskedString, NoiseConfig, NoiseStream,
    NoiseTransport, Transport, TransportConfig, TransportType,
};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::broadcast;
use tokio::time::{sleep, timeout};
use tracing_subscriber::EnvFilter;

/// The fixed test keypair: `CLIENT_PRIVATE` is authorized by the server
/// fixture, and `SERVER_PUBLIC` is the server's static key.
const CLIENT_PRIVATE: &str = "8JlJQXXN0lFqz5ghIjJRq3bfRiCDKJHuXxbfu5jIxWE=";
const SERVER_PUBLIC: &str = "mEnUEACy9UrTBmwoCJb6fcKWBRdvfD9XzuBVsroOLFg=";

/// Mirrors `MAX_PENDING_HANDSHAKES_PER_IP` in `src/core/server.rs` (the per-IP
/// bound is the one loopback trips first: 64 < the global 256).
const PENDING_PER_IP: usize = 64;
/// Mirrors `PLAIN_SELECTOR` in `src/protocol.rs`: plain transport, then a
/// postcard hello.
const PLAIN_SELECTOR: u8 = 0x00;
/// One control hello on the wire: postcard enum tag (1) + version (2) + digest (32).
const HELLO_LEN: usize = 35;

/// How long a *valid* handshake may take (a loaded machine's budget, not the
/// mechanism's — the ingress deadline itself is 5 s and a healthy local
/// handshake is milliseconds). This is what proves the accept loop is free:
/// under the old inline-handshake loop a single stalled peer pushed the next
/// handshake past 5 s, so this 3 s budget could not be met.
const VALID_HANDSHAKE_BUDGET: Duration = Duration::from_secs(3);

/// The wire 'version' tuple: postcard writes a newtype struct as its inner
/// value, so the two bytes are what `ProtocolVersion` serializes to.
type Version = (u8, u8);
type Digest = [u8; 32];

/// The one hello variant this file needs, mirrored independently of the
/// (private) protocol module. Variant order is the contract: `ControlChannelHello`
/// is index 0, which is what the server reads first.
#[derive(Serialize, Deserialize, Debug)]
enum Hello {
    ControlChannelHello(Version, Digest),
}

fn init() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::from("info")),
        )
        .try_init();
}

/// A server fixture on its own reserved ports.
struct Fixture {
    shutdown: broadcast::Sender<bool>,
    control: String,
}

impl Fixture {
    async fn start(label: &str) -> Fixture {
        let ([control, exposed], held) = common::ports::reserve::<2>();
        let control_addr = format!("127.0.0.1:{control}");
        let dir =
            std::env::temp_dir().join(format!("molehill-ingress-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let cfg = dir.join("server.toml");
        std::fs::write(
            &cfg,
            format!(
                "config_version = 2\n\
                 \n\
                 [server]\n\
                 allow_ports = [\"{exposed}\"]\n\
                 \n\
                 [server.clients.default]\n\
                 public_key = \"zDdpcSQP+7Y5Mr+7UdEZMkz3gO6NGbQ1hko8/yt5knE=\"\n\
                 \n\
                 [server.control]\n\
                 bind_addr = \"127.0.0.1:{control}\"\n\
                 \n\
                 [server.noise]\n\
                 private_key = \"kQiSRtS3bs8BoGCJYgFnl1FLrTG1lV53Dj8jSjmg8tE=\"\n"
            ),
        )
        .unwrap();

        // The reservation held both numbers; the server binds them now.
        drop(held);
        let (shutdown, shutdown_rx) = broadcast::channel(1);
        let cfg = cfg.to_string_lossy().into_owned();
        tokio::spawn(async move {
            if let Err(e) = run_molehill_server(&cfg, shutdown_rx).await {
                panic!("the ingress fixture server failed: {e:#}");
            }
        });

        // Wait for the control listener. Each probe is a connection the server
        // accepts and sees close; that is one harmless refusal at DEBUG.
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if TcpStream::connect(&control_addr).await.is_ok() {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "the control listener at {control_addr} never came up"
            );
            sleep(Duration::from_millis(50)).await;
        }
        Fixture {
            shutdown,
            control: control_addr,
        }
    }

    fn stop(self) {
        let _ = self.shutdown.send(true);
    }
}

/// Open a KK-wrapped connection to the control listener.
async fn connect_noise(addr: &str) -> Result<NoiseStream<TcpStream>> {
    let transport = NoiseTransport::new(&TransportConfig {
        transport_type: TransportType::Noise,
        noise: Some(NoiseConfig {
            public_key: SERVER_PUBLIC.to_owned(),
            private_key: MaskedString::from(CLIENT_PRIVATE),
        }),
    })?;
    transport.connect(&AddrMaybeCached::new(addr)).await
}

/// Complete one valid control handshake: Noise KK, the control hello, and the
/// server's hello back. Returns the open stream so the caller can keep or drop
/// the session.
async fn handshake_control(control: &str) -> NoiseStream<TcpStream> {
    timeout(VALID_HANDSHAKE_BUDGET, async {
        let mut conn = connect_noise(control).await?;
        let hello = Hello::ControlChannelHello((PROTO.major, PROTO.minor), [0x42; 32]);
        conn.write_all(&postcard::to_stdvec(&hello)?).await?;
        conn.flush().await?;
        let mut buf = [0u8; HELLO_LEN];
        conn.read_exact(&mut buf).await?;
        let Hello::ControlChannelHello(version, _nonce) = postcard::from_bytes::<Hello>(&buf)?;
        assert_eq!(
            version,
            (PROTO.major, PROTO.minor),
            "the server answered in a different dialect"
        );
        Ok::<_, anyhow::Error>(conn)
    })
    .await
    .expect("a valid handshake did not finish in its budget")
    .expect("a valid handshake failed")
}

/// A stalled peer (connected, sent nothing) must not delay the next valid
/// handshake. Before the fix the accept loop awaited the transport handshake
/// inline under a 5 s timeout, so the next connection waited the whole of it.
#[tokio::test(flavor = "multi_thread")]
async fn a_stalled_peer_does_not_block_a_valid_handshake() {
    init();
    let server = Fixture::start("stalled-peer").await;

    // Connect and say nothing. The accept loop accepts it and hands it to a
    // task; it must not be holding the loop.
    let stalled = TcpStream::connect(&server.control).await.unwrap();
    sleep(Duration::from_millis(250)).await;

    let started = Instant::now();
    let conn = handshake_control(&server.control).await;
    let waited = started.elapsed();
    assert!(
        waited < VALID_HANDSHAKE_BUDGET,
        "a valid handshake waited {waited:?} behind a stalled peer"
    );

    drop(conn);
    drop(stalled);
    server.stop();
}

/// A stalled hello — the plain selector byte, then nothing — must hit the
/// ingress deadline and close, releasing its socket and pending slot. Before
/// the fix the hello read had no deadline and the connection stayed open until
/// the process ended.
#[tokio::test(flavor = "multi_thread")]
async fn a_stalled_hello_is_timed_out_and_released() {
    init();
    let server = Fixture::start("stalled-hello").await;

    let started = Instant::now();
    let mut stalled = TcpStream::connect(&server.control).await.unwrap();
    stalled.write_all(&[PLAIN_SELECTOR]).await.unwrap();
    stalled.flush().await.unwrap();

    let mut buf = [0u8; 1];
    // The deadline is 5 s; the wait is 10 s so a loaded machine has headroom
    // for the timer while the assertion still proves it fired.
    let closed = timeout(Duration::from_secs(10), stalled.read(&mut buf))
        .await
        .expect("the stalled hello was never timed out");
    assert!(
        matches!(closed, Ok(0) | Err(_)),
        "the stalled hello should be closed, got {closed:?}"
    );
    let waited = started.elapsed();
    assert!(
        waited >= Duration::from_secs(4),
        "the hello deadline fired early at {waited:?}"
    );

    // The slot is free and the listener is still healthy: a valid handshake
    // completes inside its budget.
    let conn = handshake_control(&server.control).await;
    drop(conn);
    server.stop();
}

/// More pending connections than the per-IP bound are closed promptly instead
/// of being queued forever, and once the pending peers go away the bound frees.
#[tokio::test(flavor = "multi_thread")]
async fn excess_pending_handshakes_are_closed_and_released() {
    init();
    let server = Fixture::start("excess-pending").await;

    // Fill the per-IP bound with peers that connect and send nothing. Each one
    // holds a pending slot until its ingress deadline (5 s).
    let mut stalled = Vec::with_capacity(PENDING_PER_IP);
    for _ in 0..PENDING_PER_IP {
        let conn = TcpStream::connect(&server.control).await.unwrap();
        stalled.push(conn);
    }
    // Let the accept loop admit all of them before asking for one more.
    sleep(Duration::from_millis(500)).await;

    // The next connection is over the bound: the server closes it at accept,
    // so the caller sees EOF promptly rather than waiting out the deadline.
    let mut overflow = TcpStream::connect(&server.control).await.unwrap();
    let mut buf = [0u8; 1];
    let closed = timeout(Duration::from_secs(2), overflow.read(&mut buf))
        .await
        .expect("the connection over the per-IP bound was left open");
    assert!(
        matches!(closed, Ok(0) | Err(_)),
        "the over-bound connection should be closed, got {closed:?}"
    );
    drop(overflow);

    // Dropping the pending peers closes their sockets; the server sees EOF on
    // the selector read and frees the slots, so a valid handshake fits again.
    drop(stalled);
    sleep(Duration::from_millis(500)).await;
    let conn = handshake_control(&server.control).await;
    drop(conn);
    server.stop();
}
