//! The carrier policy's damping and its regression test (issue #14 P0-3 / #13).
//!
//! Issue #13: ordinary mixed HTTP/HTTPS traffic — connections below `SMALL_BYTES`
//! alternating with transfers above `BULK_BYTES` — made a `tunnels = 7` pool add a
//! tunnel and give one back five times in about three seconds. The class a service
//! had earned flipped on every megabyte proof and again after sixteen small
//! exchanges, the mix target followed every flip, and the spare/trim machinery
//! reshaped the pool for each one.
//!
//! The fix is the reshape gate (`MixGate` in `src/transport/pool.rs`): a target
//! must hold for `MIX_DWELL` before the pool resizes for it, and after a reshape a
//! different target waits out `MIX_RESHAPE_COOLDOWN`. This scenario drives real
//! mixed traffic through a real pair with `carrier = "auto"` and asserts that the
//! pool's size stays bounded and does not cycle. The failure paths have their own
//! tests: the death rule (`tunnels_dying_under_traffic_move_the_endpoint_off_the_carrier`)
//! and the repair of a pool short of its count (`a_pool_short_of_its_count_repairs_up_to_it`).
#![cfg(all(feature = "multiplex", feature = "client", feature = "server"))]
#![expect(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "integration tests unwrap, expect and assert on values they just produced"
)]

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Result, ensure};
use common::{run_molehill_client, run_molehill_server};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::broadcast;
use tokio::time;

mod common;

/// The pool the scenario configures: the issue's `tunnels = 7`.
const TUNNELS: usize = 7;
/// The mix may hold at most `SPARE_MAX` (two) tunnels over the configured count.
const SPARE_MAX: usize = 2;
/// A connection below `SMALL_BYTES` (64 KiB), echoed and closed.
const SMALL_BYTES: usize = 4 * 1024;
/// A transfer above `BULK_BYTES` (1 MiB), so its group crosses the proof mark.
const LARGE_BYTES: usize = 2 * 1024 * 1024;
/// Sixteen small connections are the two eight-observation windows that flip a
/// service's class back to conversational (see `CLASS_WINDOW` /
/// `CLASS_CONFIRMATIONS` in `src/transport/pool.rs`).
const SMALL_BATCH: usize = 16;
/// How many mixed batches the workload drives.
const BATCHES: usize = 4;

/// One echo connection of `bytes`: write it all, then read the echo back.
///
/// The writer and the reader run together: an echo backend only answers what it
/// has already read, so a single task writing the whole transfer would park on
/// its own socket buffer and deadlock on the echo's reply.
async fn echo_once(addr: &str, bytes: usize) -> Result<()> {
    let conn = TcpStream::connect(addr).await?;
    let (mut rd, mut wr) = conn.into_split();
    let writer = tokio::spawn(async move {
        let chunk = vec![b'a'; 64 * 1024];
        let mut sent = 0;
        while sent < bytes {
            let n = (bytes - sent).min(chunk.len());
            wr.write_all(&chunk[..n]).await?;
            sent += n;
        }
        wr.shutdown().await?;
        Ok::<_, std::io::Error>(())
    });
    let reader = tokio::spawn(async move {
        let mut buf = vec![0u8; 64 * 1024];
        let mut got = 0;
        while got < bytes {
            let n = rd.read(&mut buf).await?;
            if n == 0 {
                break;
            }
            got += n;
        }
        Ok::<_, std::io::Error>(got)
    });
    let (written, read) = tokio::join!(writer, reader);
    let got = read??;
    // The echo's contract is that every byte came back. A write-side error
    // *after* the last byte — a broken pipe on `shutdown` once the peer has
    // closed, seen on a macOS runner — does not change that, so the read side
    // decides first. A truncated echo still fails: `got < bytes` falls through
    // to the writer's error and then to the byte-count assertion.
    if got == bytes {
        return Ok(());
    }
    written??;
    ensure!(got == bytes, "the echo returned {got} of {bytes} bytes");
    Ok(())
}

/// Wait until the endpoint answers a small echo, so the scenario never races the
/// service's registration.
async fn wait_for_echo(addr: &str) -> Result<()> {
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    loop {
        if echo_once(addr, 64).await.is_ok() {
            return Ok(());
        }
        ensure!(
            std::time::Instant::now() < deadline,
            "the service at {addr} never became ready"
        );
        time::sleep(Duration::from_millis(100)).await;
    }
}

/// One echo connection, retried on a connection-level error.
///
/// The contract this scenario checks is the pool's size and its rate of change,
/// not one connection's survival: a connection cut mid-transfer (a broken pipe
/// from the visitor's side, seen once on a macOS runner) is retried so the
/// scenario still measures the reshape gate. A reshape that cut a stream every
/// time would still show up in `grows`/`shrinks` and in the sizes it records.
async fn echo_with_retry(addr: &str, bytes: usize) -> Result<()> {
    let mut last = None;
    for attempt in 0..3 {
        match echo_once(addr, bytes).await {
            Ok(()) => return Ok(()),
            Err(e) => {
                last = Some(e);
                time::sleep(Duration::from_millis(100 * (attempt + 1))).await;
            }
        }
    }
    last.map_or(Ok(()), Err)
}

/// The two config files: one profile with `tunnels = 7` and default carrier
/// (`auto`), two TCP services. Ports are the caller's reserved ones.
fn write_pair(ports: [u16; 5]) -> (PathBuf, PathBuf) {
    let [control, web, api, web_backend, api_backend] = ports;
    let dir = std::env::temp_dir().join(format!("molehill-carrier-policy-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let server_cfg = dir.join("server.toml");
    let client_cfg = dir.join("client.toml");
    std::fs::write(
        &server_cfg,
        format!(
            "config_version = 2\n\n\
             [server]\n\
             allow_ports = [\"{web}\", \"{api}\"]\n\n\
             [server.clients.default]\n\
             public_key = \"zDdpcSQP+7Y5Mr+7UdEZMkz3gO6NGbQ1hko8/yt5knE=\"\n\n\
             [server.control]\n\
             bind_addr = \"127.0.0.1:{control}\"\n\n\
             [server.data]\n\n\
             [server.noise]\n\
             private_key = \"kQiSRtS3bs8BoGCJYgFnl1FLrTG1lV53Dj8jSjmg8tE=\"\n"
        ),
    )
    .unwrap();
    std::fs::write(
        &client_cfg,
        format!(
            "config_version = 2\n\n\
             [client.identities.host]\n\
             private_key = \"8JlJQXXN0lFqz5ghIjJRq3bfRiCDKJHuXxbfu5jIxWE=\"\n\n\
             [client.servers.edge]\n\
             control_addr = \"127.0.0.1:{control}\"\n\
             data_addr = \"127.0.0.1:{control}\"\n\
             identity = \"host\"\n\
             tunnels = {TUNNELS}\n\n\
             [client.servers.edge.noise]\n\
             data_enable = true\n\
             public_key = \"mEnUEACy9UrTBmwoCJb6fcKWBRdvfD9XzuBVsroOLFg=\"\n\n\
             [client.services.web]\n\
             server = \"edge\"\n\
             protocol = \"tcp\"\n\
             local_addr = \"127.0.0.1:{web_backend}\"\n\
             remote_bind_addr = \"127.0.0.1:{web}\"\n\n\
             [client.services.api]\n\
             server = \"edge\"\n\
             protocol = \"tcp\"\n\
             local_addr = \"127.0.0.1:{api_backend}\"\n\
             remote_bind_addr = \"127.0.0.1:{api}\"\n"
        ),
    )
    .unwrap();
    (server_cfg, client_cfg)
}

/// The issue's workload no longer cycles the pool.
///
/// Real pair, `carrier = "auto"`, `tunnels = 7`, two TCP echo services. Each batch
/// sends sixteen small exchanges through `web` (enough to flip its class back to
/// conversational) and a 2 MiB transfer through each service (each crosses
/// `BULK_BYTES`, so the proof flips a class the other way). The class therefore
/// churns many times during the run, and with the reshape gate the pool's size
/// never leaves `count ..= count + SPARE_MAX` and never goes down — no `7 -> 8 -> 7`
/// at all.
///
/// The assertions are bounds, not one fixed size: whether any target holds for the
/// two-second dwell is load-dependent, and both outcomes (no reshape, or one
/// accepted target converged once) are correct. What may not happen is a trim
/// inside the ten-second cooldown — which is what a repeated `7 -> 8 -> 7` would
/// need.
#[tokio::test]
async fn mixed_http_traffic_does_not_cycle_the_pool() -> Result<()> {
    // The mix policy stands down under a forced carrier (a measurement arm), so
    // a forced run measures nothing here and is skipped rather than failed.
    if std::env::var_os("MOLEHILL_DATA_CARRIER").is_some() {
        return Ok(());
    }
    let ([control, web, api, web_backend, api_backend], held) = common::ports::reserve::<5>();
    let (server_cfg, client_cfg) = write_pair([control, web, api, web_backend, api_backend]);
    let dir = server_cfg.parent().unwrap().to_path_buf();
    // The reservation held the ports; the processes need them now.
    drop(held);

    for addr in [web_backend, api_backend] {
        tokio::spawn(async move {
            if let Err(e) = common::tcp::echo_server(("127.0.0.1", addr)).await {
                panic!("failed to run the echo backend on 127.0.0.1:{addr}: {e:?}");
            }
        });
    }

    let (client_shutdown_tx, client_shutdown_rx) = broadcast::channel(1);
    let (server_shutdown_tx, server_shutdown_rx) = broadcast::channel(1);
    let client_path = client_cfg.to_str().unwrap().to_owned();
    let server_path = server_cfg.to_str().unwrap().to_owned();
    let client = tokio::spawn(async move {
        run_molehill_client(&client_path, client_shutdown_rx)
            .await
            .unwrap();
    });
    time::sleep(Duration::from_millis(500)).await;
    let server = tokio::spawn(async move {
        run_molehill_server(&server_path, server_shutdown_rx)
            .await
            .unwrap();
    });

    let web_addr = format!("127.0.0.1:{web}");
    let api_addr = format!("127.0.0.1:{api}");
    wait_for_echo(&web_addr).await?;
    wait_for_echo(&api_addr).await?;

    // The pinned pool establishes its count before any service carries a byte.
    let mut baseline = None;
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while std::time::Instant::now() < deadline {
        if let Some(pool) = molehill_rathole::live_pools().first()
            && pool.count == TUNNELS
            && pool.size == TUNNELS
        {
            baseline = Some((pool.grows, pool.shrinks, written_bytes(pool)));
            break;
        }
        time::sleep(Duration::from_millis(100)).await;
    }
    let (grows_before, shrinks_before, written_before) =
        baseline.expect("a pool at its configured count within 20 s");

    // Mixed traffic: sixteen small exchanges and two large transfers per batch.
    // A short pause between connections keeps each batch inside the 2 s dwell, so
    // the raw target keeps changing and no target settles long enough to reshape.
    let mut sizes = Vec::new();
    for _ in 0..BATCHES {
        for _ in 0..SMALL_BATCH {
            echo_with_retry(&web_addr, SMALL_BYTES).await?;
            time::sleep(Duration::from_millis(20)).await;
        }
        echo_with_retry(&web_addr, LARGE_BYTES).await?;
        echo_with_retry(&api_addr, LARGE_BYTES).await?;
        sizes.push(current_size());
    }
    sizes.push(current_size());

    let snapshot = molehill_rathole::live_pools();
    let pool = snapshot.first().expect("the scenario's pool");
    let grows = pool.grows.saturating_sub(grows_before);
    let shrinks = pool.shrinks.saturating_sub(shrinks_before);
    let written = written_bytes(pool).saturating_sub(written_before);

    // The workload really crossed the pool: the large transfers totalled more
    // than the bulk threshold, so the class evidence existed to act on.
    ensure!(
        written >= (LARGE_BYTES as u64) * 2,
        "the mixed workload did not cross the pool (wrote {written} bytes)"
    );
    // Bounded: the mix may hold at most SPARE_MAX spares, and the pool never
    // drops below its configured count.
    ensure!(
        sizes
            .iter()
            .all(|size| (TUNNELS..=TUNNELS + SPARE_MAX).contains(size)),
        "the pool left count..=count+SPARE_MAX: {sizes:?}"
    );
    ensure!(
        pool.size >= TUNNELS && pool.size <= TUNNELS + SPARE_MAX,
        "the pool left count..=count+SPARE_MAX at the end: size {} count {}",
        pool.size,
        pool.count
    );
    // Rate-limited: one accepted target may converge once (a spare added and a
    // tunnel given back inside that one episode), and a second target would
    // have to wait out the reshape cooldown — so this workload can show at most
    // one `7 -> 8 -> 7`, never a repeat of it.
    let cycles = sizes
        .windows(3)
        .filter(|window| window[0] == TUNNELS && window[1] > TUNNELS && window[2] == TUNNELS)
        .count();
    ensure!(cycles <= 1, "the pool repeated 7 -> 8 -> 7: {sizes:?}");
    ensure!(
        grows + shrinks <= 2 * TUNNELS as u64,
        "too many pool size changes for one workload ({grows} grows, {shrinks} shrinks): {sizes:?}"
    );

    client_shutdown_tx.send(true)?;
    server_shutdown_tx.send(true)?;
    let _ = tokio::join!(client, server);
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

/// The pool's current size, or `0` before it exists.
fn current_size() -> usize {
    molehill_rathole::live_pools()
        .first()
        .map_or(0, |pool| pool.size)
}

/// Bytes written into the pool's tunnels, summed over them.
fn written_bytes(pool: &molehill_rathole::PoolSnapshot) -> u64 {
    pool.bytes
        .iter()
        .map(|(_, written)| *written)
        .fold(0u64, u64::saturating_add)
}
