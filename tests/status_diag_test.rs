//! Status API and diagnostics contracts from the v1.2.0 audit (issue #14
//! P1-7 status part, P1-8): what a browser can reach, what `/status` says
//! about states and a dead backend, and what a client does when its configured
//! status listener cannot bind.
//!
//! The CORS/preflight cases drive the real client over raw HTTP because the
//! contract is about headers a browser reads. The dead-backend case drives a
//! real server/client pair so the per-service counters come from the real data
//! path, not from a unit test of the counter. The bind-failure case drives the
//! real entry point, because the contract there is startup failure.
#![expect(
    clippy::expect_used,
    clippy::panic,
    reason = "an integration test expects and asserts on values it just produced"
)]
mod common;

use anyhow::{Context, Result, bail};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::broadcast;

use crate::common::{run_molehill_client, run_molehill_server};

/// The token these fixtures use: 32 bytes of hex, the shape `--gen-token`
/// prints, so no token-policy check has anything to object to.
const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

/// One raw HTTP request over a fresh connection; `(head, body)`.
async fn request_at(addr: &str, request: &str) -> Result<(String, String)> {
    let mut stream = tokio::net::TcpStream::connect(addr).await?;
    stream.write_all(request.as_bytes()).await?;
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).await?;
    let raw = String::from_utf8_lossy(&buf).into_owned();
    let (head, body) = raw.split_once("\r\n\r\n").unwrap_or((raw.as_str(), ""));
    Ok((head.to_owned(), body.to_owned()))
}

async fn get_status(addr: &str) -> Result<(String, String)> {
    request_at(
        addr,
        &format!("GET /status HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {TOKEN}\r\n\r\n"),
    )
    .await
}

/// Poll `/status` until the listener answers a 200 report.
async fn wait_for_status(addr: &str) -> Result<serde_json::Value> {
    let mut last = String::new();
    for _ in 0..200 {
        match get_status(addr).await {
            Ok((head, body)) if head.starts_with("HTTP/1.1 200") => {
                return Ok(serde_json::from_str(&body)?);
            }
            Ok((head, body)) => last = format!("{head}: {body}"),
            Err(err) => last = format!("{err:#}"),
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    bail!("the status listener never answered: {last}")
}

/// Wait until something accepts TCP on the loopback port.
async fn wait_for_listener(port: u16) -> Result<()> {
    let addr = format!("127.0.0.1:{port}");
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        match tokio::net::TcpStream::connect(&addr).await {
            Ok(_) => return Ok(()),
            Err(e) => {
                if Instant::now() >= deadline {
                    bail!("{addr} never accepted a connection: {e}");
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }
    }
}

/// Wait until the JSON report satisfies `done`, polling, then return it.
async fn wait_for_report(
    addr: &str,
    what: &str,
    done: impl Fn(&serde_json::Value) -> bool,
) -> Result<serde_json::Value> {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let report = wait_for_status(addr).await?;
        if done(&report) {
            return Ok(report);
        }
        if Instant::now() >= deadline {
            bail!("the report never reached {what}: {report}");
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn workdir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "molehill-status-diag-{label}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("the test's temp directory");
    dir
}

/// A client whose status listener answers, whose one enabled service can never
/// connect (its server profile names a closed port), and whose second service
/// is disabled on its own switch. The status listener is the thing under test;
/// the unreachable session also keeps the shared report shape real.
fn write_unreachable_client(
    dir: &std::path::Path,
    down: u16,
    status: u16,
    public_a: u16,
    public_b: u16,
) -> PathBuf {
    let path = dir.join("client.toml");
    std::fs::write(
        &path,
        format!(
            r#"
config_version = 2

[client.identities.host]
private_key = "8JlJQXXN0lFqz5ghIjJRq3bfRiCDKJHuXxbfu5jIxWE="

[client.servers.down]
control_addr = "127.0.0.1:{down}"
identity = "host"
carrier = "mhd"
noise.public_key = "mEnUEACy9UrTBmwoCJb6fcKWBRdvfD9XzuBVsroOLFg="

[client.services.echo]
server = "down"
local_addr = "127.0.0.1:{public_a}"
remote_bind_addr = "127.0.0.1:{public_a}"

[client.services.off]
server = "down"
enabled = false
local_addr = "127.0.0.1:{public_b}"
remote_bind_addr = "127.0.0.1:{public_b}"

[client.status]
bind_addr = "127.0.0.1:{status}"
token = "{TOKEN}"
"#
        ),
    )
    .expect("writing the test config");
    path
}

/// The browser contract over one live listener: the preflight is answered,
/// every refusal — the 401 included — carries the origin header, and HEAD
/// mirrors GET without a body.
async fn assert_browser_contract(addr: &str) -> Result<()> {
    // The preflight a browser sends before a GET with an Authorization header.
    let (head, body) = request_at(
        addr,
        "OPTIONS /status HTTP/1.1\r\nHost: panel.example\r\n\
         Origin: http://panel.example\r\n\
         Access-Control-Request-Method: GET\r\n\
         Access-Control-Request-Headers: authorization\r\n\r\n",
    )
    .await?;
    assert!(head.starts_with("HTTP/1.1 204"), "preflight: {head}");
    assert!(
        head.contains("Access-Control-Allow-Origin: *\r\n"),
        "preflight must open the origin: {head}"
    );
    assert!(
        head.contains("Access-Control-Allow-Methods: GET, HEAD, OPTIONS\r\n"),
        "preflight must name the methods: {head}"
    );
    assert!(
        head.contains("Access-Control-Allow-Headers: Authorization\r\n"),
        "preflight must allow the bearer header: {head}"
    );
    assert!(body.is_empty(), "a 204 carries no body: {body:?}");

    // The 401 a panel reads to prompt for the token carries the origin header
    // too, and the challenge it already carried.
    let (head, body) = request_at(addr, "GET /status HTTP/1.1\r\nHost: x\r\n\r\n").await?;
    assert!(head.starts_with("HTTP/1.1 401"), "no token: {head}");
    assert!(head.contains("WWW-Authenticate: Bearer"));
    assert!(
        head.contains("Access-Control-Allow-Origin: *\r\n"),
        "a panel must be able to read the refusal: {head}"
    );
    assert_eq!(body, "");

    // A method that is not served is a 405 that names what is served, still
    // readable cross-origin.
    let (head, _) = request_at(addr, "POST /status HTTP/1.1\r\nHost: x\r\n\r\n").await?;
    assert!(head.starts_with("HTTP/1.1 405"), "POST: {head}");
    assert!(head.contains("Allow: GET, HEAD, OPTIONS\r\n"), "{head}");
    assert!(
        head.contains("Access-Control-Allow-Origin: *\r\n"),
        "{head}"
    );

    // HEAD mirrors GET's headers without the body.
    let (head, body) = request_at(
        addr,
        &format!("HEAD /status HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {TOKEN}\r\n\r\n"),
    )
    .await?;
    assert!(head.starts_with("HTTP/1.1 200"), "HEAD: {head}");
    assert!(
        head.contains("Content-Type: application/json\r\n"),
        "{head}"
    );
    assert!(
        head.contains("Content-Length: ") && !head.contains("Content-Length: 0\r\n"),
        "HEAD states the length of the report it omits: {head}"
    );
    assert!(body.is_empty(), "HEAD must not send a body: {body:?}");
    Ok(())
}

/// A browser panel on another origin can read the report: the preflight is
/// answered, every refusal — the 401 included — carries the origin header, and
/// HEAD mirrors GET without a body.
#[tokio::test]
async fn a_cross_origin_panel_can_preflight_and_read_the_status() -> Result<()> {
    let ([down, status_port, public_a, public_b], reserved) = common::ports::reserve::<4>();
    drop(reserved);
    let dir = workdir("cors");
    let config = write_unreachable_client(&dir, down, status_port, public_a, public_b);
    let (client_tx, client_rx) = broadcast::channel(1);
    let path = config.to_string_lossy().into_owned();
    let client = tokio::spawn(async move { run_molehill_client(&path, client_rx).await });
    let addr = format!("127.0.0.1:{status_port}");
    wait_for_status(&addr).await?;
    assert_browser_contract(&addr).await?;

    // And the GET itself is unchanged: the report plus its headers.
    let (head, body) = get_status(&addr).await?;
    assert!(head.starts_with("HTTP/1.1 200"), "GET: {head}");
    assert!(head.contains("Access-Control-Allow-Origin: *\r\n"));
    assert!(head.contains("Cache-Control: no-store\r\n"));
    assert!(head.contains("X-Content-Type-Options: nosniff\r\n"));
    let report: serde_json::Value = serde_json::from_str(&body)?;
    assert_eq!(report["schema_version"], 1);

    // The split of `down`: one disabled service, one disconnected service.
    let summary = &report["summary"]["services"];
    assert_eq!(summary["configured"], 2);
    assert_eq!(summary["active"], 0);
    assert_eq!(summary["down"], 2);
    assert_eq!(summary["disabled"], 1);
    assert_eq!(summary["disconnected"], 1);
    assert_eq!(summary["registering"], 0);
    assert_eq!(summary["rejected"], 0);

    client_tx.send(true)?;
    tokio::time::timeout(Duration::from_secs(10), client)
        .await
        .context("the client did not stop")???;
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

/// The server half of a live pair: one authorized client, one allowed port.
fn write_pair_server_config(path: &std::path::Path, control: u16, exposed: u16) {
    std::fs::write(
        path,
        format!(
            r#"
config_version = 2

[server]
allow_ports = ["{exposed}"]

[server.clients.default]
public_key = "zDdpcSQP+7Y5Mr+7UdEZMkz3gO6NGbQ1hko8/yt5knE="

[server.control]
bind_addr = "127.0.0.1:{control}"

[server.noise]
private_key = "kQiSRtS3bs8BoGCJYgFnl1FLrTG1lV53Dj8jSjmg8tE="
"#
        ),
    )
    .expect("writing the server config");
}

/// The client half of a live pair, optionally with its status listener.
fn write_pair_client_config(
    path: &std::path::Path,
    control: u16,
    exposed: u16,
    local: u16,
    status: Option<u16>,
) {
    let status_block = status.map_or_else(String::new, |port| {
        format!("\n[client.status]\nbind_addr = \"127.0.0.1:{port}\"\ntoken = \"{TOKEN}\"\n")
    });
    std::fs::write(
        path,
        format!(
            r#"
config_version = 2

[client.identities.host]
private_key = "8JlJQXXN0lFqz5ghIjJRq3bfRiCDKJHuXxbfu5jIxWE="

[client.servers.default]
control_addr = "127.0.0.1:{control}"
data_addr = "127.0.0.1:{control}"
identity = "host"

[client.servers.default.noise]
data_enable = true
public_key = "mEnUEACy9UrTBmwoCJb6fcKWBRdvfD9XzuBVsroOLFg="

[client.services.echo]
server = "default"
local_addr = "127.0.0.1:{local}"
remote_bind_addr = "127.0.0.1:{exposed}"
{status_block}"#
        ),
    )
    .expect("writing the client config");
}

/// A dead local backend stays `active` (there is no health check) but its
/// failures are counted in `/status` with the last error sentence, so the
/// operator can tell an empty reply from a network problem.
#[tokio::test]
async fn a_dead_local_backend_is_counted_in_the_service_report() -> Result<()> {
    let ([control, exposed, dead_backend, status_port], held) = common::ports::reserve::<4>();
    drop(held);
    let dir = workdir("dead-backend");
    let server_cfg = dir.join("server.toml");
    write_pair_server_config(&server_cfg, control, exposed);
    let client_cfg = dir.join("client.toml");
    write_pair_client_config(
        &client_cfg,
        control,
        exposed,
        dead_backend,
        Some(status_port),
    );

    let (server_tx, server_rx) = broadcast::channel(1);
    let (client_tx, client_rx) = broadcast::channel(1);
    let server_path = server_cfg.to_string_lossy().into_owned();
    let client_path = client_cfg.to_string_lossy().into_owned();
    let server = tokio::spawn(async move { run_molehill_server(&server_path, server_rx).await });
    let client = tokio::spawn(async move { run_molehill_client(&client_path, client_rx).await });
    let status_addr = format!("127.0.0.1:{status_port}");
    wait_for_status(&status_addr).await?;
    wait_for_listener(exposed).await?;

    // Wait until the service is registered, then make one visitor connection
    // whose backend does not exist: the client's dial fails and the server
    // closes the visitor (an empty reply for the visitor).
    wait_for_report(&status_addr, "an active service", |report| {
        report["services"].as_array().is_some_and(|services| {
            services
                .iter()
                .any(|service| service["actual"]["state"] == "active")
        })
    })
    .await?;
    let mut visitor = tokio::net::TcpStream::connect(format!("127.0.0.1:{exposed}")).await?;
    let _ = visitor.write_all(b"ping").await;
    let mut scratch = [0u8; 16];
    let _ = tokio::time::timeout(Duration::from_secs(5), visitor.read(&mut scratch)).await;

    let report = wait_for_report(&status_addr, "a counted backend failure", |report| {
        report["services"].as_array().is_some_and(|services| {
            services.iter().any(|service| {
                service["actual"]["local_failures"]
                    .as_u64()
                    .is_some_and(|n| n >= 1)
            })
        })
    })
    .await?;
    let service = report["services"]
        .as_array()
        .and_then(|services| services.iter().find(|s| s["name"] == "echo"))
        .context("the echo service is reported")?;
    assert_eq!(
        service["actual"]["state"], "active",
        "registration state does not change when the backend is dead: {service}"
    );
    assert!(
        service["actual"]["local_failures"]
            .as_u64()
            .is_some_and(|n| n >= 1),
        "the dead backend is counted: {service}"
    );
    let error = service["actual"]["last_local_error"]
        .as_str()
        .context("the last backend failure is named")?;
    assert!(
        error.contains("Failed to connect to") && error.contains(&dead_backend.to_string()),
        "the error names the backend it could not reach: {error}"
    );

    client_tx.send(true)?;
    server_tx.send(true)?;
    tokio::time::timeout(Duration::from_secs(10), client)
        .await
        .context("the client did not stop")???;
    tokio::time::timeout(Duration::from_secs(10), server)
        .await
        .context("the server did not stop")???;
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

/// A configured status listener that cannot bind fails startup: there is no
/// `/status` to read a flag from, and a process that keeps running without its
/// metrics endpoint looks healthy to an orchestrator.
#[tokio::test]
async fn a_status_listener_that_cannot_bind_fails_startup() -> Result<()> {
    let ([down, public_a, public_b], held) = common::ports::reserve::<3>();
    // Hold the would-be status port ourselves: the client cannot bind it.
    let blocker = std::net::TcpListener::bind("127.0.0.1:0").expect("a loopback listener");
    let status_port = blocker.local_addr().expect("the blocker's port").port();
    let dir = workdir("bind-fail");
    let config = write_unreachable_client(&dir, down, status_port, public_a, public_b);
    drop(held);
    let (client_tx, client_rx) = broadcast::channel(1);
    let path = config.to_string_lossy().into_owned();
    let outcome = tokio::time::timeout(
        Duration::from_secs(10),
        run_molehill_client(&path, client_rx),
    )
    .await
    .context("a client with an unbindable status listener must fail, not hang")?;
    let error = outcome.expect_err("an unbindable status listener must fail startup");
    let text = format!("{error:#}");
    assert!(
        text.contains("status.bind_addr"),
        "the failure names the key to change: {text}"
    );
    assert!(
        text.contains("failed to listen at"),
        "the failure names the bind that failed: {text}"
    );
    drop(blocker);
    let _ = client_tx.send(true);
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

/// The real binary exits non-zero with the same message; a library error alone
/// would not prove the process boundary.
#[cfg(native_target)]
#[test]
fn the_binary_exits_nonzero_when_the_status_listener_cannot_bind() {
    let ([down, public_a, public_b], held) = common::ports::reserve::<3>();
    let blocker = std::net::TcpListener::bind("127.0.0.1:0").expect("a loopback listener");
    let status_port = blocker.local_addr().expect("the blocker's port").port();
    let dir = workdir("bind-fail-binary");
    let config = write_unreachable_client(&dir, down, status_port, public_a, public_b);
    drop(held);
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_molehill"))
        .arg("--client")
        .arg(&config)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("the compiled binary is runnable");
    let deadline = Instant::now() + Duration::from_secs(30);
    let status = loop {
        if let Some(status) = child.try_wait().expect("the child can be polled") {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            panic!("the binary kept running with no status listener");
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let output = child.wait_with_output().expect("the child's output");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        !status.success(),
        "an unbindable status listener must exit non-zero: {text}"
    );
    assert!(text.contains("status.bind_addr"), "{text}");
    drop(blocker);
    let _ = std::fs::remove_dir_all(&dir);
}
/// A child process killed when the test ends, including on a failed assertion:
/// a leaked child would hold its loopback ports.
#[cfg(native_target)]
struct ChildGuard(std::process::Child);

#[cfg(native_target)]
impl ChildGuard {
    fn kill(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[cfg(native_target)]
impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[cfg(native_target)]
fn spawn_logged(
    dir: &std::path::Path,
    name: &str,
    mode: &str,
    config: &std::path::Path,
) -> (ChildGuard, PathBuf) {
    let log = dir.join(format!("{name}.log"));
    let out = std::fs::File::create(&log).expect("the child's log file");
    let err = out.try_clone().expect("a second handle on the log file");
    let child = std::process::Command::new(env!("CARGO_BIN_EXE_molehill"))
        .arg(mode)
        .arg(config)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::from(out))
        .stderr(std::process::Stdio::from(err))
        .spawn()
        .expect("the compiled binary is runnable");
    (ChildGuard(child), log)
}

#[cfg(native_target)]
fn wait_for_port_sync(port: u16, timeout: Duration) {
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let deadline = Instant::now() + timeout;
    loop {
        if std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(200)).is_ok() {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "nothing listened on {addr} within {timeout:?}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(native_target)]
fn wait_for_log(path: &std::path::Path, needle: &str, timeout: Duration) -> String {
    let deadline = Instant::now() + timeout;
    loop {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        if text.contains(needle) {
            return text;
        }
        assert!(
            Instant::now() < deadline,
            "log never contained {needle:?}: {text}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(native_target)]
fn write_binary_server_config(
    path: &std::path::Path,
    control: u16,
    exposed: u16,
    authorized_key: &str,
) {
    std::fs::write(
        path,
        format!(
            r#"
config_version = 2

[server]
allow_ports = ["{exposed}"]

[server.clients.default]
public_key = "{authorized_key}"

[server.control]
bind_addr = "127.0.0.1:{control}"

[server.noise]
private_key = "kQiSRtS3bs8BoGCJYgFnl1FLrTG1lV53Dj8jSjmg8tE="
"#
        ),
    )
    .expect("writing the server config");
}

#[cfg(native_target)]
fn write_binary_client_config(path: &std::path::Path, control: u16, exposed: u16, local: u16) {
    std::fs::write(
        path,
        format!(
            r#"
config_version = 2

[client.identities.host]
private_key = "8JlJQXXN0lFqz5ghIjJRq3bfRiCDKJHuXxbfu5jIxWE="

[client.servers.default]
control_addr = "127.0.0.1:{control}"
data_addr = "127.0.0.1:{control}"
identity = "host"

[client.servers.default.noise]
data_enable = true
public_key = "mEnUEACy9UrTBmwoCJb6fcKWBRdvfD9XzuBVsroOLFg="

[client.services.echo]
server = "default"
local_addr = "127.0.0.1:{local}"
remote_bind_addr = "127.0.0.1:{exposed}"
"#
        ),
    )
    .expect("writing the client config");
}

/// A client whose Noise key is not in `[server.clients]` must leave one
/// default-level server line saying so, with no key material in it, and a
/// retry flood must not turn into a warning flood.
#[cfg(native_target)]
#[test]
fn an_unauthorized_noise_key_warns_once_without_key_material() {
    let ([control, exposed, local], held) = common::ports::reserve::<3>();
    drop(held);
    let dir = workdir("unauthorized-noise");
    let server_cfg = dir.join("server.toml");
    // Authorizes a key that is not the client's.
    write_binary_server_config(
        &server_cfg,
        control,
        exposed,
        "mEnUEACy9UrTBmwoCJb6fcKWBRdvfD9XzuBVsroOLFg=",
    );
    let client_cfg = dir.join("client.toml");
    write_binary_client_config(&client_cfg, control, exposed, local);
    let (mut server, server_log) = spawn_logged(&dir, "server", "--server", &server_cfg);
    wait_for_port_sync(control, Duration::from_secs(15));
    let (mut client, _) = spawn_logged(&dir, "client", "--client", &client_cfg);
    let first = wait_for_log(
        &server_log,
        "not in any [server.clients] entry",
        Duration::from_secs(20),
    );
    // Let the client retry: the repeat must stay at DEBUG.
    std::thread::sleep(Duration::from_millis(1500));
    let text = std::fs::read_to_string(&server_log).unwrap_or(first);
    assert_eq!(
        text.lines().filter(|line| line.contains(" WARN ")).count(),
        1,
        "one refused key must produce exactly one WARN line:\n{text}"
    );
    assert_eq!(
        text.matches("not in any [server.clients] entry").count(),
        1,
        "the refused-key notice is reported once:\n{text}"
    );
    for key in ["zDdpcSQP", "8JlJQXXN", "mEnUEACy9", "kQiSRtS3"] {
        assert!(
            !text.contains(key),
            "the refused-key line must name no key material ({key}):\n{text}"
        );
    }
    client.kill();
    server.kill();
    let _ = std::fs::remove_dir_all(&dir);
}

/// A TCP service's startup logs each listener once: the control listener and
/// the per-service line. The pool task used to repeat the service line, so a
/// TCP service printed `Listening at` three times.
#[cfg(native_target)]
#[test]
fn startup_logs_each_listener_once() {
    let ([control, exposed, local], held) = common::ports::reserve::<3>();
    drop(held);
    let dir = workdir("listening");
    let server_cfg = dir.join("server.toml");
    write_binary_server_config(
        &server_cfg,
        control,
        exposed,
        "zDdpcSQP+7Y5Mr+7UdEZMkz3gO6NGbQ1hko8/yt5knE=",
    );
    let client_cfg = dir.join("client.toml");
    write_binary_client_config(&client_cfg, control, exposed, local);
    let (mut server, server_log) = spawn_logged(&dir, "server", "--server", &server_cfg);
    wait_for_port_sync(control, Duration::from_secs(15));
    let (mut client, _) = spawn_logged(&dir, "client", "--client", &client_cfg);
    let _ = wait_for_log(&server_log, "service=echo", Duration::from_secs(20));
    // The pool task used to log its own `Listening at` right after registration.
    std::thread::sleep(Duration::from_millis(400));
    client.kill();
    server.kill();
    let text = std::fs::read_to_string(&server_log).unwrap_or_default();
    let listening: Vec<&str> = text
        .lines()
        .filter(|line| line.contains("Listening at"))
        .collect();
    assert_eq!(
        listening.len(),
        2,
        "one control line and one service line, no pool duplicate:\n{text}"
    );
    assert!(
        listening
            .iter()
            .any(|line| line.contains(&format!("127.0.0.1:{control}"))),
        "the control listener is named: {listening:?}"
    );
    assert!(
        listening.iter().any(|line| {
            line.contains("service=echo") && line.contains(&format!("127.0.0.1:{exposed}"))
        }),
        "the service listener is named with its service: {listening:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
