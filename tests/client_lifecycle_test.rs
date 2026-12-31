//! Client lifecycle regressions for issue #14: P1-1 (a refused service was
//! terminal), P1-2 (a reconnect left the old tunnel pools alive) and P1-9
//! (removing every service must apply through hot reload).
//!
//! Both scenarios drive a real in-process pair the way the other integration
//! binaries do; the suite is serial (`--test-threads=1`). Every port comes from
//! `common::ports::reserve`, never a fixed number.
#![cfg(all(feature = "client", feature = "server"))]
#![expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "integration tests unwrap, expect and assert on values they just produced"
)]

mod common;

use std::path::{Path, PathBuf};
use std::time::Duration;

#[cfg(feature = "multiplex")]
use anyhow::bail;
use anyhow::{Context, Result, ensure};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
#[cfg(feature = "multiplex")]
use tokio::net::UdpSocket;
use tokio::sync::broadcast;
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep, timeout};

use crate::common::{PING, PONG, run_molehill_client, run_molehill_server};

const STATUS_TOKEN: &str = "status-token";

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "molehill-client-lifecycle-{label}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create the test directory");
    dir
}

fn write_config(dir: &Path, contents: &str) -> String {
    let path = dir.join("config.toml");
    std::fs::write(&path, contents).expect("write the test config");
    path.to_string_lossy().into_owned()
}

fn spawn_backend(addr: String, udp: bool) -> JoinHandle<Result<()>> {
    tokio::spawn(async move {
        if udp {
            common::udp::pingpong_server(addr).await
        } else {
            common::tcp::pingpong_server(addr).await
        }
    })
}

/// Wait until something accepts on the port (a probe connection that never
/// handshakes, so it is not counted as a control session).
async fn wait_for_listener(port: u16) -> Result<()> {
    let addr = format!("127.0.0.1:{port}");
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if TcpStream::connect(&addr).await.is_ok() {
            return Ok(());
        }
        ensure!(Instant::now() < deadline, "nothing listened on {addr}");
        sleep(Duration::from_millis(50)).await;
    }
}

/// Wait until a stopped server's listener has actually been released. The
/// server's accept task is detached from the `Server::run` future, so its
/// socket can outlive the joined task by a scheduling tick; binding the next
/// server before it is gone is the test racing the product's own shutdown.
async fn wait_for_port_free(port: u16) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Ok(listener) = std::net::TcpListener::bind(("127.0.0.1", port)) {
            drop(listener);
            return Ok(());
        }
        ensure!(
            Instant::now() < deadline,
            "the control port {port} was never released by the stopped server"
        );
        sleep(Duration::from_millis(50)).await;
    }
}

async fn tcp_pingpong(addr: &str) -> Result<()> {
    let mut conn = TcpStream::connect(addr).await?;
    conn.write_all(PING.as_bytes()).await?;
    let mut buf = [0u8; PONG.len()];
    timeout(Duration::from_secs(5), conn.read_exact(&mut buf))
        .await
        .context("the forwarded TCP round trip timed out")??;
    ensure!(buf == PONG.as_bytes(), "the forwarded TCP reply was wrong");
    Ok(())
}

async fn wait_for_tcp_pingpong(addr: &str) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(25);
    loop {
        if tcp_pingpong(addr).await.is_ok() {
            return Ok(());
        }
        ensure!(
            Instant::now() < deadline,
            "the forwarded TCP endpoint {addr} never answered"
        );
        sleep(Duration::from_millis(100)).await;
    }
}

/// A UDP round trip has to retry a lost first datagram (the proxy's queue
/// policy allows it), exactly like the other UDP scenarios in this suite.
#[cfg(feature = "multiplex")]
async fn udp_pingpong(addr: &str) -> Result<()> {
    let sock = UdpSocket::bind("127.0.0.1:0").await?;
    sock.connect(addr).await?;
    let mut buf = [0u8; PONG.len()];
    for _ in 0..5 {
        sock.send(PING.as_bytes()).await?;
        if let Ok(Ok(n)) = timeout(Duration::from_secs(2), sock.recv(&mut buf)).await
            && n == PONG.len()
            && buf[..n] == *PONG.as_bytes()
        {
            return Ok(());
        }
    }
    bail!("the forwarded UDP endpoint {addr} never answered");
}

#[cfg(feature = "multiplex")]
async fn wait_for_udp_pingpong(addr: &str) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(25);
    loop {
        if udp_pingpong(addr).await.is_ok() {
            return Ok(());
        }
        ensure!(
            Instant::now() < deadline,
            "the forwarded UDP endpoint {addr} never answered"
        );
        sleep(Duration::from_millis(200)).await;
    }
}

async fn status_at(addr: &str) -> Result<serde_json::Value> {
    let request =
        format!("GET /status HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {STATUS_TOKEN}\r\n\r\n");
    let exchange = async {
        let mut stream = TcpStream::connect(addr).await?;
        stream.write_all(request.as_bytes()).await?;
        let mut buf = Vec::new();
        stream.read_to_end(&mut buf).await?;
        let raw = String::from_utf8_lossy(&buf).into_owned();
        let (_, body) = raw
            .split_once("\r\n\r\n")
            .context("the status response carried no body")?;
        serde_json::from_str::<serde_json::Value>(body).context("the status body was not JSON")
    };
    timeout(Duration::from_secs(3), exchange)
        .await
        .context("the status request timed out")?
}

async fn wait_for_status(
    addr: &str,
    what: &str,
    mut ready: impl FnMut(&serde_json::Value) -> bool,
) -> Result<serde_json::Value> {
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut last;
    loop {
        match status_at(addr).await {
            Ok(report) => {
                if ready(&report) {
                    return Ok(report);
                }
                last = serde_json::to_string(&report).unwrap_or_default();
            }
            Err(e) => last = format!("{e:#}"),
        }
        ensure!(
            Instant::now() < deadline,
            "the status API never showed {what}; last: {last}"
        );
        sleep(Duration::from_millis(100)).await;
    }
}

fn service_state(report: &serde_json::Value, name: &str) -> Option<String> {
    report["services"]
        .as_array()?
        .iter()
        .find(|service| service["name"] == name)
        .and_then(|service| service["actual"]["state"].as_str())
        .map(str::to_owned)
}

fn service_error(report: &serde_json::Value, name: &str) -> Option<String> {
    report["services"]
        .as_array()?
        .iter()
        .find(|service| service["name"] == name)
        .and_then(|service| service["actual"]["error"].as_str())
        .map(str::to_owned)
}

/// control, exposed victim, exposed sibling, backend victim, backend sibling,
/// status.
fn port_conflict_config(ports: [u16; 6]) -> String {
    let [
        control,
        exposed_victim,
        exposed_sibling,
        backend_victim,
        backend_sibling,
        status,
    ] = ports;
    format!(
        r#"config_version = 2

[client.identities.host]
private_key = "8JlJQXXN0lFqz5ghIjJRq3bfRiCDKJHuXxbfu5jIxWE="

[client.servers.default]
control_addr = "127.0.0.1:{control}"
data_addr = "127.0.0.1:{control}"
identity = "host"

[client.servers.default.noise]
data_enable = true
public_key = "mEnUEACy9UrTBmwoCJb6fcKWBRdvfD9XzuBVsroOLFg="

[client.services.alpha]
local_addr = "127.0.0.1:{backend_sibling}"
remote_bind_addr = "127.0.0.1:{exposed_sibling}"
server = "default"

[client.services.zulu]
local_addr = "127.0.0.1:{backend_victim}"
remote_bind_addr = "127.0.0.1:{exposed_victim}"
server = "default"

[client.status]
bind_addr = "127.0.0.1:{status}"
token = "{STATUS_TOKEN}"

[server]
allow_ports = ["{exposed_victim}", "{exposed_sibling}"]

[server.clients.default]
public_key = "zDdpcSQP+7Y5Mr+7UdEZMkz3gO6NGbQ1hko8/yt5knE="

[server.control]
bind_addr = "127.0.0.1:{control}"

[server.noise]
private_key = "kQiSRtS3bs8BoGCJYgFnl1FLrTG1lV53Dj8jSjmg8tE="
"#
    )
}

/// P1-1: a service the server refuses only because another process holds its
/// port is **not** terminal. The conflict is removed with no client restart,
/// no config reload and no new control session, and the service becomes active
/// on its own.
#[tokio::test]
async fn a_port_conflict_rejection_is_retried_until_the_port_frees() -> Result<()> {
    let (ports, held) = common::ports::reserve::<6>();
    drop(held);
    let [
        control,
        exposed_victim,
        exposed_sibling,
        backend_victim,
        backend_sibling,
        status,
    ] = ports;

    let victim = spawn_backend(format!("127.0.0.1:{backend_victim}"), false);
    let sibling = spawn_backend(format!("127.0.0.1:{backend_sibling}"), false);

    let dir = temp_dir("port-conflict");
    let config = write_config(&dir, &port_conflict_config(ports));

    // Hold the victim's public port before the server ever sees it: this is
    // the conflicting service, and dropping it is the operator freeing the
    // port.
    let conflict = std::net::TcpListener::bind(("127.0.0.1", exposed_victim))
        .context("reserve the conflicting public port")?;

    let (server_shutdown_tx, server_shutdown_rx) = broadcast::channel(1);
    let (client_shutdown_tx, client_shutdown_rx) = broadcast::channel(1);
    let server_config = config.clone();
    let server = tokio::spawn(async move {
        run_molehill_server(&server_config, server_shutdown_rx)
            .await
            .unwrap();
    });
    wait_for_listener(control).await?;
    let sessions_before = molehill_rathole::control_sessions_accepted();

    let client_config = config.clone();
    let client = tokio::spawn(async move {
        run_molehill_client(&client_config, client_shutdown_rx)
            .await
            .unwrap();
    });

    // The sibling is up while the victim is blocked in the server's bind
    // retry (five seconds) and then refused: a refusal costs that service
    // alone (D2).
    let exposed_sibling = format!("127.0.0.1:{exposed_sibling}");
    let exposed_victim = format!("127.0.0.1:{exposed_victim}");
    let status_addr = format!("127.0.0.1:{status}");
    wait_for_tcp_pingpong(&exposed_sibling).await?;

    let report = wait_for_status(&status_addr, "the victim refused", |report| {
        service_state(report, "zulu").as_deref() == Some("rejected")
            && service_state(report, "alpha").as_deref() == Some("active")
    })
    .await?;
    let error = service_error(&report, "zulu").context("a rejected service must carry an error")?;
    ensure!(
        error.contains("already in use"),
        "the rejection should name the port conflict, got {error:?}"
    );
    ensure!(
        report["summary"]["services"]["active"] == 1,
        "only the sibling may be active while the victim is refused: {report}"
    );

    // The conflict goes away. Nothing else changes: no reload, no restart.
    drop(conflict);

    let report = wait_for_status(&status_addr, "the victim active", |report| {
        service_state(report, "zulu").as_deref() == Some("active")
            && service_state(report, "alpha").as_deref() == Some("active")
    })
    .await?;
    ensure!(
        service_error(&report, "zulu").is_none(),
        "an active service must not keep the old error: {report}"
    );
    ensure!(
        report["summary"]["services"]["active"] == 2,
        "both services should be active: {report}"
    );
    wait_for_tcp_pingpong(&exposed_victim).await?;
    ensure!(
        molehill_rathole::control_sessions_accepted() - sessions_before == 1,
        "the retry must reuse the one control session — no reconnect and no restart"
    );

    let _ = client_shutdown_tx.send(true);
    let _ = server_shutdown_tx.send(true);
    let _ = tokio::join!(client, server);
    victim.abort();
    sibling.abort();
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

#[cfg(all(feature = "multiplex", target_os = "linux"))]
fn open_fds() -> usize {
    match std::fs::read_dir("/proc/self/fd") {
        Ok(entries) => entries.count(),
        Err(_) => 0,
    }
}

#[cfg(all(feature = "multiplex", not(target_os = "linux")))]
fn open_fds() -> usize {
    0
}

#[cfg(all(feature = "multiplex", target_os = "linux"))]
fn rss_kib() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|status| {
            status
                .lines()
                .find(|line| line.starts_with("VmRSS:"))
                .and_then(|line| line.split_whitespace().nth(1))
                .and_then(|value| value.parse().ok())
        })
        .unwrap_or(0)
}

#[cfg(all(feature = "multiplex", not(target_os = "linux")))]
fn rss_kib() -> u64 {
    0
}

/// control/data, exposed UDP, exposed TCP a, exposed TCP b, backend UDP,
/// backend TCP, status.
#[cfg(feature = "multiplex")]
fn ghost_pools_config(ports: [u16; 7]) -> String {
    let [
        control,
        exposed_udp,
        exposed_a,
        exposed_b,
        backend_udp,
        backend_tcp,
        status,
    ] = ports;
    format!(
        r#"config_version = 2

[client.identities.host]
private_key = "8JlJQXXN0lFqz5ghIjJRq3bfRiCDKJHuXxbfu5jIxWE="

[client.servers.default]
control_addr = "127.0.0.1:{control}"
data_addr = "127.0.0.1:{control}"
identity = "host"

[client.servers.default.noise]
data_enable = true
public_key = "mEnUEACy9UrTBmwoCJb6fcKWBRdvfD9XzuBVsroOLFg="

[client.services.echo-udp]
protocol = "udp"
max_udp_workers = 1
local_addr = "127.0.0.1:{backend_udp}"
remote_bind_addr = "127.0.0.1:{exposed_udp}"
server = "default"

[client.services.echo-a]
local_addr = "127.0.0.1:{backend_tcp}"
remote_bind_addr = "127.0.0.1:{exposed_a}"
server = "default"

[client.services.echo-b]
local_addr = "127.0.0.1:{backend_tcp}"
remote_bind_addr = "127.0.0.1:{exposed_b}"
server = "default"

[client.status]
bind_addr = "127.0.0.1:{status}"
token = "{STATUS_TOKEN}"

[server]
allow_ports = ["{exposed_udp}", "{exposed_a}", "{exposed_b}"]

[server.clients.default]
public_key = "zDdpcSQP+7Y5Mr+7UdEZMkz3gO6NGbQ1hko8/yt5knE="

[server.control]
bind_addr = "127.0.0.1:{control}"

[server.noise]
private_key = "kQiSRtS3bs8BoGCJYgFnl1FLrTG1lV53Dj8jSjmg8tE="
"#
    )
}

#[cfg(feature = "multiplex")]
fn session_pools(pool_tag: &str) -> Vec<molehill_rathole::PoolSnapshot> {
    molehill_rathole::live_pools()
        .into_iter()
        .filter(|pool| pool.key.contains(pool_tag))
        .collect()
}

/// The `/status` side of the P1-2 invariant: exactly one live pool owned by the
/// answering session, with the configured tunnels and no double-counted
/// streams.
#[cfg(feature = "multiplex")]
async fn assert_one_live_pool(status_addr: &str, pool_tag: &str, round: u32) -> Result<()> {
    let report = wait_for_status(status_addr, "one live pool", |report| {
        report["summary"]["pools"]["live"] == 1
            && report["pools"]
                .as_array()
                .is_some_and(|pools| pools.len() == 1)
            && report["summary"]["services"]["active"] == 3
    })
    .await?;
    let key = report["pools"][0]["key"]
        .as_str()
        .context("a pool key is a string")?;
    ensure!(
        key.contains(pool_tag),
        "round {round}: the one live pool is not this session's: {key}"
    );
    assert_eq!(
        report["pools"][0]["actual"]["session_up"].as_bool(),
        Some(true),
        "round {round}: the one pool must be owned by the answering session: {report}"
    );
    let tunnels_live = report["summary"]["pools"]["tunnels_live"]
        .as_u64()
        .context("tunnels_live is a number")?;
    ensure!(
        (4..=6).contains(&tunnels_live),
        "round {round}: expected the configured four tunnels (plus at most the two spare), got \
         {tunnels_live}: {report}"
    );
    let streams = report["summary"]["pools"]["streams"]
        .as_u64()
        .context("streams is a number")?;
    ensure!(
        streams <= 8,
        "round {round}: streams are double-counted across pools: {report}"
    );
    Ok(())
}

fn spawn_server(config: &str, shutdown_rx: broadcast::Receiver<bool>) -> JoinHandle<()> {
    let config = config.to_owned();
    tokio::spawn(async move {
        run_molehill_server(&config, shutdown_rx).await.unwrap();
    })
}

fn spawn_client(config: &str, shutdown_rx: broadcast::Receiver<bool>) -> JoinHandle<()> {
    let config = config.to_owned();
    tokio::spawn(async move {
        run_molehill_client(&config, shutdown_rx).await.unwrap();
    })
}

/// Wait until all three services of the P1-2 scenario forward again: the UDP
/// one (a persistent channel) and both TCP ones.
#[cfg(feature = "multiplex")]
async fn wait_for_all_services(exposed_udp: &str, exposed_a: &str, exposed_b: &str) -> Result<()> {
    wait_for_udp_pingpong(exposed_udp).await?;
    wait_for_tcp_pingpong(exposed_a).await?;
    wait_for_tcp_pingpong(exposed_b).await?;
    Ok(())
}

/// The whole P1-2 invariant after one reconnect: one live pool in the process
/// registry and in `/status`, with the configured tunnels and no double-counted
/// streams.
#[cfg(feature = "multiplex")]
async fn assert_single_pool(
    status_addr: &str,
    pool_tag: &str,
    round: u32,
    what: &str,
) -> Result<()> {
    let pools = session_pools(pool_tag);
    ensure!(
        pools.len() == 1,
        "{what}: expected one live pool, got {}: {pools:?}",
        pools.len()
    );
    assert_one_live_pool(status_addr, pool_tag, round).await
}

/// P1-2: restarting the server three times must leave exactly **one** tunnel
/// pool for the session, with the configured tunnels and streams and no ghost
/// pool repairing under the old session nonce. File descriptors and resident
/// memory stay bounded, and `/status` shows one pool and all services active.
#[cfg(feature = "multiplex")]
#[tokio::test]
async fn reconnects_leave_no_ghost_pools() -> Result<()> {
    let (ports, held) = common::ports::reserve::<7>();
    drop(held);
    let [
        control,
        exposed_udp,
        exposed_a,
        exposed_b,
        backend_udp,
        backend_tcp,
        status,
    ] = ports;

    let udp_backend = spawn_backend(format!("127.0.0.1:{backend_udp}"), true);
    let tcp_backend = spawn_backend(format!("127.0.0.1:{backend_tcp}"), false);

    let dir = temp_dir("ghost-pools");
    let config = write_config(&dir, &ghost_pools_config(ports));
    let exposed_udp = format!("127.0.0.1:{exposed_udp}");
    let exposed_a = format!("127.0.0.1:{exposed_a}");
    let exposed_b = format!("127.0.0.1:{exposed_b}");
    let status_addr = format!("127.0.0.1:{status}");
    let pool_tag = format!(":{control}:");

    let (server_shutdown_tx, server_shutdown_rx) = broadcast::channel(1);
    let mut server = spawn_server(&config, server_shutdown_rx);
    wait_for_listener(control).await?;

    let (client_shutdown_tx, client_shutdown_rx) = broadcast::channel(1);
    let client = spawn_client(&config, client_shutdown_rx);

    wait_for_all_services(&exposed_udp, &exposed_a, &exposed_b).await?;
    sleep(Duration::from_millis(500)).await;
    let baseline_fds = open_fds();
    let baseline_rss = rss_kib();

    for round in 1..=3 {
        let _ = server_shutdown_tx.send(true);
        let _ = server.await;
        wait_for_port_free(control).await?;
        server = spawn_server(&config, server_shutdown_tx.subscribe());
        wait_for_listener(control).await?;
        wait_for_all_services(&exposed_udp, &exposed_a, &exposed_b).await?;
        // Let a ghost pool (the bug) have time to show its own repair, and the
        // old one (the fix) time to be closed out of the registry.
        sleep(Duration::from_millis(1200)).await;
        assert_single_pool(&status_addr, &pool_tag, round, "after a server restart").await?;
    }

    // A same-process client instance restart must also leave no ghost: its
    // session ends, its pools are shut down, and the replacement builds one.
    let _ = client_shutdown_tx.send(true);
    let _ = client.await;
    sleep(Duration::from_millis(300)).await;
    let (next_client_shutdown_tx, next_client_shutdown_rx) = broadcast::channel(1);
    let next_client = spawn_client(&config, next_client_shutdown_rx);
    wait_for_udp_pingpong(&exposed_udp).await?;
    wait_for_tcp_pingpong(&exposed_a).await?;
    sleep(Duration::from_millis(1200)).await;
    assert_single_pool(
        &status_addr,
        &pool_tag,
        4,
        "after a same-process client restart",
    )
    .await?;

    let final_fds = open_fds();
    let final_rss = rss_kib();
    if baseline_fds > 0 {
        assert!(
            final_fds <= baseline_fds + 10,
            "file descriptors grew across reconnects: {baseline_fds} -> {final_fds}"
        );
    }
    if baseline_rss > 0 {
        assert!(
            final_rss <= baseline_rss.saturating_add(96 * 1024),
            "resident memory grew across reconnects: {baseline_rss} KiB -> {final_rss} KiB"
        );
    }

    let _ = next_client_shutdown_tx.send(true);
    let _ = server_shutdown_tx.send(true);
    let _ = tokio::join!(next_client, server);
    udp_backend.abort();
    tcp_backend.abort();
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

/// The server half of a two-file pair: one authorized client and a whitelist
/// naming `allow` — the service's exposed port, or another one when the
/// refusal is meant to be policy.
fn server_config(control: u16, allow: u16) -> String {
    format!(
        r#"config_version = 2

[server]
allow_ports = ["{allow}"]

[server.clients.default]
public_key = "zDdpcSQP+7Y5Mr+7UdEZMkz3gO6NGbQ1hko8/yt5knE="

[server.control]
bind_addr = "127.0.0.1:{control}"

[server.noise]
private_key = "kQiSRtS3bs8BoGCJYgFnl1FLrTG1lV53Dj8jSjmg8tE="
"#
    )
}

/// The client half of a two-file pair: one TCP service `echo`, or none when
/// `service` is false (an omitted services table is a client with zero
/// services). A short reconnect cap keeps the policy-replay test quick.
fn client_config(control: u16, exposed: u16, backend: u16, status: u16, service: bool) -> String {
    let service = if service {
        format!(
            "\n[client.services.echo]\nlocal_addr = \"127.0.0.1:{backend}\"\nremote_bind_addr = \"127.0.0.1:{exposed}\"\nserver = \"default\"\n"
        )
    } else {
        String::new()
    };
    format!(
        r#"config_version = 2

[client.identities.host]
private_key = "8JlJQXXN0lFqz5ghIjJRq3bfRiCDKJHuXxbfu5jIxWE="

[client.servers.default]
control_addr = "127.0.0.1:{control}"
data_addr = "127.0.0.1:{control}"
identity = "host"
retry_backoff_max = 2

[client.servers.default.noise]
data_enable = true
public_key = "mEnUEACy9UrTBmwoCJb6fcKWBRdvfD9XzuBVsroOLFg="
{service}
[client.status]
bind_addr = "127.0.0.1:{status}"
token = "{STATUS_TOKEN}"
"#
    )
}

/// P1-9: deleting the last service is expressible and applies through hot
/// reload — the client stays up, the public listener is dropped, and
/// `/status` reports no configured services; restoring the block brings it
/// back.
#[tokio::test]
async fn empty_services_hot_reload_removes_the_service() -> Result<()> {
    let (ports, held) = common::ports::reserve::<4>();
    drop(held);
    let [control, exposed, backend, status] = ports;

    let backend_task = spawn_backend(format!("127.0.0.1:{backend}"), false);
    let dir = temp_dir("empty-services");
    let server_cfg = dir.join("server.toml");
    let client_cfg = dir.join("client.toml");
    std::fs::write(&server_cfg, server_config(control, exposed)).expect("write the server config");
    std::fs::write(
        &client_cfg,
        client_config(control, exposed, backend, status, true),
    )
    .expect("write the client config");
    let server_cfg = server_cfg.to_string_lossy().into_owned();
    let client_cfg = client_cfg.to_string_lossy().into_owned();

    let (server_shutdown_tx, server_shutdown_rx) = broadcast::channel(1);
    let (client_shutdown_tx, client_shutdown_rx) = broadcast::channel(1);
    let server = spawn_server(&server_cfg, server_shutdown_rx);
    wait_for_listener(control).await?;
    let client = spawn_client(&client_cfg, client_shutdown_rx);

    let exposed_addr = format!("127.0.0.1:{exposed}");
    let status_addr = format!("127.0.0.1:{status}");
    wait_for_tcp_pingpong(&exposed_addr).await?;
    wait_for_status(&status_addr, "the service active", |report| {
        service_state(report, "echo").as_deref() == Some("active")
    })
    .await?;

    // Delete the last service: the config stays valid and the running client
    // applies the removal.
    std::fs::write(
        &client_cfg,
        client_config(control, exposed, backend, status, false),
    )
    .expect("rewrite the client config");
    let report = wait_for_status(&status_addr, "no configured services", |report| {
        report["services"].as_array().is_some_and(Vec::is_empty)
            && report["summary"]["services"]["configured"] == 0
    })
    .await?;
    ensure!(
        report["summary"]["services"]["down"] == 0,
        "no service is down when none is configured: {report}"
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    while tcp_pingpong(&exposed_addr).await.is_ok() {
        ensure!(
            Instant::now() < deadline,
            "the removed service still forwarded on {exposed_addr}"
        );
        sleep(Duration::from_millis(100)).await;
    }

    // Restore it: the same config path brings the service back.
    std::fs::write(
        &client_cfg,
        client_config(control, exposed, backend, status, true),
    )
    .expect("restore the client config");
    wait_for_tcp_pingpong(&exposed_addr).await?;
    let report = wait_for_status(&status_addr, "the service active again", |report| {
        service_state(report, "echo").as_deref() == Some("active")
    })
    .await?;
    ensure!(
        report["summary"]["services"]["active"] == 1,
        "the restored service should be active: {report}"
    );

    let _ = client_shutdown_tx.send(true);
    let _ = server_shutdown_tx.send(true);
    let _ = tokio::join!(client, server);
    backend_task.abort();
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

/// P1-1's policy half: a refusal that names policy (`allow_ports`) stays
/// terminal — it is not retried — and `/status` reports the refusal; when the
/// server comes back with a wider list, the reconnect replays the refused
/// service, which becomes active with no client-side change.
#[tokio::test]
async fn a_policy_refusal_replays_after_a_reconnect_with_a_wider_allow_list() -> Result<()> {
    let (ports, held) = common::ports::reserve::<5>();
    drop(held);
    let [control, exposed, backend, status, other] = ports;

    let backend_task = spawn_backend(format!("127.0.0.1:{backend}"), false);
    let dir = temp_dir("policy-refusal");
    let server_cfg = dir.join("server.toml");
    let client_cfg = dir.join("client.toml");
    // The server whitelists another port, so the service is refused as policy.
    std::fs::write(&server_cfg, server_config(control, other)).expect("write the server config");
    std::fs::write(
        &client_cfg,
        client_config(control, exposed, backend, status, true),
    )
    .expect("write the client config");
    let server_cfg = server_cfg.to_string_lossy().into_owned();
    let client_cfg = client_cfg.to_string_lossy().into_owned();

    let (server_shutdown_tx, server_shutdown_rx) = broadcast::channel(1);
    let (client_shutdown_tx, client_shutdown_rx) = broadcast::channel(1);
    let mut server = spawn_server(&server_cfg, server_shutdown_rx);
    wait_for_listener(control).await?;
    let client = spawn_client(&client_cfg, client_shutdown_rx);

    let status_addr = format!("127.0.0.1:{status}");
    let report = wait_for_status(&status_addr, "the policy refusal", |report| {
        service_state(report, "echo").as_deref() == Some("rejected")
    })
    .await?;
    let error = service_error(&report, "echo").context("a rejected service must carry an error")?;
    ensure!(
        error.contains("allow_ports"),
        "the refusal should name the allow_ports policy, got {error:?}"
    );
    // A policy refusal is not retried: it is still rejected after the first
    // backoff periods would have elapsed.
    sleep(Duration::from_millis(1500)).await;
    let report = status_at(&status_addr).await?;
    ensure!(
        service_state(&report, "echo").as_deref() == Some("rejected"),
        "a policy refusal must not be retried: {report}"
    );

    // The operator widens the server's policy and restarts it. The client
    // reconnects and replays every service, including the refused one.
    let _ = server_shutdown_tx.send(true);
    let _ = server.await;
    wait_for_port_free(control).await?;
    std::fs::write(&server_cfg, server_config(control, exposed)).expect("widen the allow list");
    server = spawn_server(&server_cfg, server_shutdown_tx.subscribe());
    wait_for_listener(control).await?;

    let report = wait_for_status(
        &status_addr,
        "the service active after the replay",
        |report| service_state(report, "echo").as_deref() == Some("active"),
    )
    .await?;
    ensure!(
        service_error(&report, "echo").is_none(),
        "an active service must not keep the old error: {report}"
    );
    wait_for_tcp_pingpong(&format!("127.0.0.1:{exposed}")).await?;

    let _ = client_shutdown_tx.send(true);
    let _ = server_shutdown_tx.send(true);
    let _ = tokio::join!(client, server);
    backend_task.abort();
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}
