//! The default mhd data path on IPv6 endpoints.
//!
//! Regression for issue #14 P0-5: `pump::bind` bound an IPv4 wildcard for
//! every dial, so a client whose control and data endpoints were `[::1]` got
//! `EAFNOSUPPORT` (os error 97) on its first datagram, silently fell back to
//! TCP, and the carrier's INFO line named "the lane is gone" instead of the
//! socket error. This binary drives a real in-process server/client pair over
//! IPv6 only and reads the pool's own carrier, which is the fact the fallback
//! would change.
//!
//! Run serially (`--test-threads=1`): the suite's convention.
#![cfg(all(
    feature = "multiplex",
    feature = "mhd",
    feature = "client",
    feature = "server"
))]
#![expect(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "integration tests unwrap, expect and assert on values they just produced"
)]

use std::net::SocketAddr;
use std::time::Duration;

use anyhow::Result;
use common::{run_molehill_client, run_molehill_server};
use molehill_rathole::Carrier;
use tokio::sync::broadcast;
use tracing_subscriber::EnvFilter;

mod common;

fn init() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::from("info")),
        )
        .try_init();
}

/// The server/client pair the IPv6 scenario runs, both configured for `[::1]`
/// control and data endpoints, with a ping-pong backend behind the one service.
///
/// Every port is reserved from the OS through `common::ports` (never
/// hardcoded) and held for the run, so the scenario cannot collide with another
/// binary of the suite.
fn write_ipv6_pair(control: u16, data: u16, exposed: u16, backend: u16) -> (String, String) {
    let dir = std::env::temp_dir().join(format!("molehill-mhd-default-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let server_cfg = dir.join("server.toml");
    let client_cfg = dir.join("client.toml");
    std::fs::write(
        &server_cfg,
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
             bind_addr = \"[::1]:{control}\"\n\
             \n\
             [server.data]\n\
             bind_addr = \"[::1]:{data}\"\n\
             \n\
             [server.noise]\n\
             private_key = \"kQiSRtS3bs8BoGCJYgFnl1FLrTG1lV53Dj8jSjmg8tE=\"\n"
        ),
    )
    .unwrap();
    std::fs::write(
        &client_cfg,
        format!(
            "config_version = 2\n\
             \n\
             [client.identities.host]\n\
             private_key = \"8JlJQXXN0lFqz5ghIjJRq3bfRiCDKJHuXxbfu5jIxWE=\"\n\
             \n\
             [client.servers.default]\n\
             control_addr = \"[::1]:{control}\"\n\
             data_addr = \"[::1]:{data}\"\n\
             identity = \"host\"\n\
             tunnels = 2\n\
             \n\
             [client.servers.default.noise]\n\
             data_enable = true\n\
             public_key = \"mEnUEACy9UrTBmwoCJb6fcKWBRdvfD9XzuBVsroOLFg=\"\n\
             \n\
             [client.services.echo]\n\
             server = \"default\"\n\
             local_addr = \"[::1]:{backend}\"\n\
             remote_bind_addr = \"[::1]:{exposed}\"\n"
        ),
    )
    .unwrap();
    (
        server_cfg.to_string_lossy().into_owned(),
        client_cfg.to_string_lossy().into_owned(),
    )
}

/// A real server/client pair whose control channel, mhd data endpoint and
/// service endpoint are all `[::1]`: the pool must ride mhd, and the visitor
/// must be forwarded end to end.
#[tokio::test]
async fn ipv6_control_and_data_ride_mhd() -> Result<()> {
    init();
    let ([control, data, exposed, backend], held) = common::ports::reserve::<4>();
    let backend_addr: SocketAddr = format!("[::1]:{backend}").parse().unwrap();
    let exposed_addr = format!("[::1]:{exposed}");

    tokio::spawn(async move {
        if let Err(e) = common::tcp::pingpong_server(backend_addr).await {
            panic!("the IPv6 ping-pong backend failed: {e:?}");
        }
    });
    common::tcp::wait_for_ready(backend_addr).await?;

    let (server_cfg, client_cfg) = write_ipv6_pair(control, data, exposed, backend);
    let (server_shutdown_tx, server_shutdown_rx) = broadcast::channel(1);
    let (client_shutdown_tx, client_shutdown_rx) = broadcast::channel(1);

    // Server first, then wait for its control listener: a client dialled into a
    // server that is not yet listening proves nothing about the mhd bind.
    let server =
        tokio::spawn(async move { run_molehill_server(&server_cfg, server_shutdown_rx).await });
    let control_addr: SocketAddr = format!("[::1]:{control}").parse().unwrap();
    let mut listening = false;
    for _ in 0..50 {
        if tokio::net::TcpStream::connect(control_addr).await.is_ok() {
            listening = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(
        listening,
        "the server's IPv6 control listener never came up at {control_addr}"
    );

    let client =
        tokio::spawn(async move { run_molehill_client(&client_cfg, client_shutdown_rx).await });
    common::tcp::wait_for_ready(exposed_addr.as_str()).await?;

    // The pool's own carrier, not a log line: a silent fallback to TCP is
    // exactly what this regression has to fail on.
    let pools = molehill_rathole::live_pools();
    let pool = pools
        .first()
        .unwrap_or_else(|| panic!("the client must have established a pool: {pools:?}"));
    assert_eq!(
        pool.carrier, "mhd",
        "an IPv6 data endpoint must ride mhd, not fall back to TCP: {pool:?}"
    );
    assert!(
        pool.tunnels
            .iter()
            .all(|(_, _, _, carrier)| *carrier == Carrier::Mhd),
        "every tunnel of the pool must be an mhd lane: {pool:?}"
    );
    assert!(
        pool.key.contains("[::1]"),
        "the pool must be keyed by the IPv6 data endpoint: {pool:?}"
    );
    assert!(
        pool.size >= 1 && pool.streams() > 0,
        "the IPv6 pool must carry the service's stream: {pool:?}"
    );

    // One more round trip after the carrier assertions, so the forwarding path
    // is proved by traffic rather than by the pool's existence alone.
    common::tcp::wait_for_ready(exposed_addr.as_str()).await?;

    client_shutdown_tx.send(true)?;
    server_shutdown_tx.send(true)?;
    let (client, server) = tokio::join!(client, server);
    client.expect("the client task")?;
    server.expect("the server task")?;
    drop(held);
    Ok(())
}
