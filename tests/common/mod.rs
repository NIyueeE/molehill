//! Helpers shared by the integration test binaries. Each binary uses a subset,
//! so the ones it does not call are dead *in that binary* by construction.
#![allow(
    dead_code,
    reason = "a shared test-helper module compiled into several test binaries, each of which uses a subset"
)]

use std::path::PathBuf;

use anyhow::Result;
use tokio::{
    io::{self, AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream, ToSocketAddrs},
    sync::broadcast,
};

pub const PING: &str = "ping";
pub const PONG: &str = "pong";

pub async fn run_molehill_server(
    config_path: &str,
    shutdown_rx: broadcast::Receiver<bool>,
) -> Result<()> {
    let cli = molehill_rathole::Cli {
        config_path: Some(PathBuf::from(config_path)),
        server: true,
        client: false,
        ..Default::default()
    };
    molehill_rathole::run(cli, shutdown_rx).await
}

pub async fn run_molehill_client(
    config_path: &str,
    shutdown_rx: broadcast::Receiver<bool>,
) -> Result<()> {
    let cli = molehill_rathole::Cli {
        config_path: Some(PathBuf::from(config_path)),
        server: false,
        client: true,
        ..Default::default()
    };
    molehill_rathole::run(cli, shutdown_rx).await
}

/// Ports the OS hands back having checked **both** protocols.
///
/// A port that is free for TCP is not necessarily free for UDP. Windows
/// reserves whole ranges of UDP ports for Hyper-V/WinNAT, and a TCP `bind(0)`
/// will hand back a number inside one of them: the TCP listener comes up, and
/// the UDP bind mhd then does on the *same* number fails with `WSAEACCES`
/// ("an attempt was made to access a socket in a way forbidden by its access
/// permissions"). Measured on the `windows-latest` runner, 2026-12-05: a
/// control port of 52 106 was accepted for TCP and refused for UDP, and the
/// generated-keypair test then timed out waiting for a ping that could never be
/// forwarded. Every helper that used to ask for a TCP port alone asks here now.
pub mod ports {

    /// How many candidates one slot may try before giving up.
    ///
    /// Two things spend attempts. An **excluded range** (Windows reserves whole
    /// slices of the ephemeral space for Hyper-V/WinNAT) never yields a usable
    /// number, and the UDP allocator skips it — that is what the UDP-first order
    /// is for. A **live collision** does: a test's own connections take ports
    /// from the same pool as their source, so the number we just reserved for
    /// TCP can be gone by the time we bind it. Measured on the `windows-latest`
    /// runner: 64 was enough for most tests and not for the busiest ones
    /// (2 of 11 failed), which is a collision rate rather than an exclusion —
    /// so the bound is high enough that a burst cannot starve it, and low
    /// enough that a platform giving nothing usable still fails quickly.
    const ATTEMPTS: usize = 2048;

    /// The band the kernel does not hand out by itself: below the ephemeral
    /// range (`32768`–`60999` here, `49152`+ on the BSDs and Windows).
    ///
    /// Asking for port `0` puts the number *inside* that range, which is the
    /// pool a test's own outbound connections draw from. That is harmless while
    /// the listener is held, and a losing race the moment the caller drops it so
    /// a child process can bind: on the `test noise` leg of the 1.0.0 release
    /// (2026-12-14) the server refused its own exposed port with "Port 47674 is
    /// already in use" because the client had taken it as a source port in
    /// between. A number from this band stays free until someone asks for it by
    /// name, which is what `reserve` now prefers.
    const STABLE_FROM: u16 = 2600;
    const STABLE_TO: u16 = 32_000;

    /// One reserved port: its TCP listener and its UDP socket, both held, so
    /// nothing else can take the number while the caller writes its config.
    pub struct Held {
        _tcp: std::net::TcpListener,
        _udp: std::net::UdpSocket,
    }

    /// Bind both protocols on one number, or say nothing.
    fn bind_pair(port: u16) -> Option<Held> {
        // UDP first: a Windows host excludes whole ranges of ports for UDP,
        // and its allocator is the one that knows to skip them.
        let udp = std::net::UdpSocket::bind(("127.0.0.1", port)).ok()?;
        let tcp = std::net::TcpListener::bind(("127.0.0.1", port)).ok()?;
        Some(Held {
            _tcp: tcp,
            _udp: udp,
        })
    }

    /// `N` free localhost ports, reserved for both protocols and held until the
    /// caller drops them.
    ///
    /// The stable band is scanned first, so a caller that drops the hold for a
    /// child process to bind gets a number nothing else will take; the kernel's
    /// own allocator is the fallback for a host whose band is busy with real
    /// services.
    ///
    /// # Panics
    /// When the platform will not give out a loopback port that is free for
    /// both protocols, which no test can do anything about.
    #[expect(
        clippy::unwrap_used,
        clippy::expect_used,
        reason = "a test helper that cannot reserve a loopback port has nothing to report to and no way to recover"
    )]
    pub fn reserve<const N: usize>() -> ([u16; N], Vec<Held>) {
        let mut ports = [0u16; N];
        let mut held = Vec::with_capacity(N);
        for slot in &mut ports {
            let mut chosen = None;
            for port in STABLE_FROM..STABLE_TO {
                if let Some(h) = bind_pair(port) {
                    chosen = Some((port, h));
                    break;
                }
            }
            for _ in 0..ATTEMPTS {
                if chosen.is_some() {
                    break;
                }
                // **UDP first, and it is not a detail.** Windows excludes whole
                // ranges of ports for UDP (Hyper-V/WinNAT), and its *UDP*
                // allocator is the one that knows to skip them; asking TCP for
                // an ephemeral port and then binding UDP on it lands inside an
                // excluded range every time on such a host (measured: 64
                // candidates in a row refused on the `windows-latest` runner,
                // 2026-12-05). Taking the number from the UDP allocator and then
                // asking TCP for the same one inverts that: the excluded range
                // is never offered, and a TCP collision is the rare case the
                // retry is for.
                let Ok(udp) = std::net::UdpSocket::bind("127.0.0.1:0") else {
                    continue;
                };
                let port = udp.local_addr().unwrap().port();
                if let Ok(tcp) = std::net::TcpListener::bind(("127.0.0.1", port)) {
                    chosen = Some((
                        port,
                        Held {
                            _tcp: tcp,
                            _udp: udp,
                        },
                    ));
                    break;
                }
            }
            let (port, reservation) = chosen.expect("a loopback port free for TCP and for UDP");
            *slot = port;
            held.push(reservation);
        }
        (ports, held)
    }

    /// One free localhost port, checked for both protocols and **not** held:
    /// the caller binds it itself, which is what a test that spawns the process
    /// under test needs.
    #[must_use]
    pub fn free() -> u16 {
        let (ports, held) = reserve::<1>();
        drop(held);
        ports[0]
    }
}

pub mod tcp {
    use super::*;

    pub async fn echo_server<A: ToSocketAddrs>(addr: A) -> Result<()> {
        let l = TcpListener::bind(addr).await?;

        loop {
            let (conn, _addr) = l.accept().await?;
            tokio::spawn(async move {
                let _ = echo(conn).await;
            });
        }
    }

    /// Wait until the forwarded endpoint answers a full PING/PONG round: a
    /// bare connect can succeed against a listener whose registration is
    /// still settling, and the server closes such a connection — so the
    /// readiness signal is the protocol round itself, polled to a deadline.
    pub async fn wait_for_ready<A: ToSocketAddrs>(addr: A) -> Result<()> {
        for _ in 0..50 {
            if pingpong_round(&addr).await.is_ok() {
                return Ok(());
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        anyhow::bail!("the endpoint never became ready")
    }

    /// One PING/PONG round over a fresh connection.
    pub async fn pingpong_round<A: ToSocketAddrs>(addr: A) -> Result<Vec<u8>> {
        let mut conn = TcpStream::connect(&addr).await?;
        conn.write_all(PING.as_bytes()).await?;
        let mut buf = vec![0u8; PONG.len()];
        conn.read_exact(&mut buf).await?;
        Ok(buf)
    }

    pub async fn pingpong_server<A: ToSocketAddrs>(addr: A) -> Result<()> {
        let l = TcpListener::bind(addr).await?;

        loop {
            let (conn, _addr) = l.accept().await?;
            tokio::spawn(async move {
                let _ = pingpong(conn).await;
            });
        }
    }

    async fn echo(conn: TcpStream) -> Result<()> {
        let (mut rd, mut wr) = conn.into_split();
        io::copy(&mut rd, &mut wr).await?;

        Ok(())
    }

    async fn pingpong(mut conn: TcpStream) -> Result<()> {
        let mut buf = [0u8; PING.len()];

        while conn.read_exact(&mut buf).await? != 0 {
            assert_eq!(buf, PING.as_bytes());
            conn.write_all(PONG.as_bytes()).await?;
        }

        Ok(())
    }
}

pub mod udp {
    use molehill_rathole::DEFAULT_UDP_BUFFER_SIZE;
    use tokio::net::UdpSocket;
    use tracing::debug;

    use super::*;

    pub async fn echo_server<A: ToSocketAddrs>(addr: A) -> Result<()> {
        let l = UdpSocket::bind(addr).await?;
        debug!("UDP echo server listening");

        let mut buf = [0u8; DEFAULT_UDP_BUFFER_SIZE];
        loop {
            let (n, addr) = l.recv_from(&mut buf).await?;
            debug!("Get {:?} from {}", &buf[..n], addr);
            l.send_to(&buf[..n], addr).await?;
        }
    }

    pub async fn pingpong_server<A: ToSocketAddrs>(addr: A) -> Result<()> {
        let l = UdpSocket::bind(addr).await?;

        let mut buf = [0u8; DEFAULT_UDP_BUFFER_SIZE];
        loop {
            let (n, addr) = l.recv_from(&mut buf).await?;
            assert_eq!(&buf[..n], PING.as_bytes());
            l.send_to(PONG.as_bytes(), addr).await?;
        }
    }
}
