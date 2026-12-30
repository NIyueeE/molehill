//! The status API: what `GET /status` answers, and what it refuses.
//!
//! The endpoint is the operator's window on a running client — the split
//! mihomo's external-controller made standard (this daemon serves JSON, a
//! panel is somebody else's program) — and a window with a lock on it: the
//! tests here are the lock's. The security tests prove it answers for nobody
//! without the token and nowhere but its one path; the shape tests prove the
//! answer is real (services from the session, pools from the registry). The
//! parser's refusals live with the other config fixtures
//! (`tests/config_test/*/status_*.toml`), which is where every other
//! refusal is pinned.
#![expect(
    clippy::expect_used,
    reason = "an integration test expects on values it just constructed"
)]
mod common;

use anyhow::{Context, Result};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::broadcast;

use crate::common::{PING, PONG, run_molehill_client, run_molehill_server};

const STATUS_ADDR: &str = "127.0.0.1:2399";
const STATUS_TOKEN: &str = "status-token";

/// `--gen-token` is the self-contained way to make a status bearer token: 256
/// bits from the system CSPRNG as one lowercase hex string, safe in TOML and
/// an HTTP header and usable straight from `$(molehill --gen-token)`.
#[test]
fn gen_token_prints_one_standard_256_bit_token() {
    let run = || {
        std::process::Command::new(env!("CARGO_BIN_EXE_molehill"))
            .arg("--gen-token")
            .output()
            .expect("the compiled binary must be runnable")
    };
    let first = run();
    assert!(
        first.status.success(),
        "--gen-token must succeed: {}",
        String::from_utf8_lossy(&first.stderr)
    );
    assert!(first.stderr.is_empty(), "a token is printed on stdout only");
    let token = String::from_utf8_lossy(&first.stdout);
    let token = token.trim();
    assert_eq!(
        token.len(),
        64,
        "256 bits in hex is 64 characters: {token:?}"
    );
    assert!(
        token
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
        "the token is lowercase hex: {token:?}"
    );
    let second = run();
    assert!(second.status.success());
    assert_ne!(
        token,
        String::from_utf8_lossy(&second.stdout).trim(),
        "two invocations must not print the same token"
    );
}

/// One raw HTTP request over a fresh connection; the answer's status line,
/// headers and body as bytes.
async fn status_request(request: &str) -> Result<(String, String)> {
    status_request_at(STATUS_ADDR, request).await
}

async fn status_request_at(addr: &str, request: &str) -> Result<(String, String)> {
    let mut stream = tokio::net::TcpStream::connect(addr).await?;
    stream.write_all(request.as_bytes()).await?;
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).await?;
    let raw = String::from_utf8_lossy(&buf).into_owned();
    let (head, body) = raw.split_once("\r\n\r\n").unwrap_or((raw.as_str(), ""));
    Ok((head.to_owned(), body.to_owned()))
}

/// Poll the status endpoint until it answers, then return the parsed report.
/// Used by the failing-session test, whose listener comes up while the client
/// is already retrying a closed server port.
async fn wait_for_status_report(addr: &str) -> Result<serde_json::Value> {
    let request =
        format!("GET /status HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {STATUS_TOKEN}\r\n\r\n");
    let mut last = String::new();
    for _ in 0..100 {
        match status_request_at(addr, &request).await {
            Ok((head, body)) if head.starts_with("HTTP/1.1 200") => {
                return Ok(serde_json::from_str(&body)?);
            }
            Ok((head, body)) => last = format!("{head}: {body}"),
            Err(err) => last = format!("{err:#}"),
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    anyhow::bail!("the status listener never answered: {last}")
}

#[tokio::test]
async fn the_status_api_answers_the_token_and_refuses_everybody_else() -> Result<()> {
    // The local service the fixture forwards to (the same backends the main
    // suite spawns; each test binary is its own process, so this one starts
    // its own).
    tokio::spawn(common::tcp::pingpong_server("127.0.0.1:8080"));
    let (server_tx, server_rx) = broadcast::channel(1);
    let (client_tx, client_rx) = broadcast::channel(1);
    let server = tokio::spawn(run_molehill_server(
        "tests/for_tcp/status_api.toml",
        server_rx,
    ));
    let client = tokio::spawn(run_molehill_client(
        "tests/for_tcp/status_api.toml",
        client_rx,
    ));

    // The service is up: the same readiness the other suite's tests use.
    common::tcp::wait_for_ready("127.0.0.1:2334").await?;

    // No token, wrong scheme, wrong token: the 401 with the challenge, on
    // every shape an attacker or a lazy client tries.
    for request in [
        "GET /status HTTP/1.1\r\nHost: x\r\n\r\n".to_owned(),
        format!("GET /status HTTP/1.1\r\nHost: x\r\nAuthorization: Basic {STATUS_TOKEN}\r\n\r\n"),
        "GET /status HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer wrong\r\n\r\n".to_owned(),
    ] {
        let (head, body) = status_request(&request).await?;
        assert!(
            head.starts_with("HTTP/1.1 401"),
            "an unauthenticated request must be a 401, got: {head}"
        );
        assert!(head.contains("WWW-Authenticate: Bearer"));
        assert!(body.is_empty(), "a refusal carries no body: {body}");
    }

    // The right token: the report, with the service the config declared.
    let (head, body) = status_request(&format!(
        "GET /status HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {STATUS_TOKEN}\r\n\r\n"
    ))
    .await?;
    assert!(head.starts_with("HTTP/1.1 200"), "got: {head}");
    assert!(head.contains("application/json"));
    assert!(head.contains("Access-Control-Allow-Origin: *"));
    assert!(head.contains("Cache-Control: no-store"));
    assert!(head.contains("X-Content-Type-Options: nosniff"));
    let report: serde_json::Value = serde_json::from_str(&body)?;
    assert_eq!(report["schema_version"], 1);
    assert_eq!(
        report["protocol_version"],
        molehill_rathole::CURRENT_PROTO_VERSION.to_string()
    );
    assert!(
        report["version"].as_str().is_some_and(|v| !v.is_empty()),
        "the report names the binary version: {body}"
    );
    assert!(report["uptime_s"].as_u64().is_some());
    assert_live_report_shape(&report, &body)?;

    // Anything but GET, and anywhere but /status: refused with a status
    // code, not an error page worth reading.
    let (head, _) = status_request("POST /status HTTP/1.1\r\nHost: x\r\n\r\n").await?;
    assert!(head.starts_with("HTTP/1.1 405"));
    let (head, _) = status_request(&format!(
        "GET / HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {STATUS_TOKEN}\r\n\r\n"
    ))
    .await?;
    assert!(head.starts_with("HTTP/1.1 404"));

    server_tx.send(true)?;
    client_tx.send(true)?;
    server.await??;
    client.await??;
    Ok(())
}

/// The profile, session and service sections of a healthy report, against the
/// `tests/for_tcp/status_api.toml` fixture: one profile, one session carrying
/// it, and the echo service active on it.
fn assert_live_report_shape(report: &serde_json::Value, body: &str) -> Result<()> {
    let sessions = report["sessions"]
        .as_array()
        .expect("the report lists its control sessions");
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0]["endpoint"], "127.0.0.1:2333");
    assert_eq!(sessions[0]["profiles"], serde_json::json!(["default"]));
    assert_eq!(sessions[0]["connected"], true);
    assert_eq!(sessions[0]["state"], "connected");
    assert_eq!(sessions[0]["failures"], 0);
    assert!(
        sessions[0].get("last_error").is_none(),
        "a connected session carries no outage error: {}",
        sessions[0]
    );
    assert!(
        sessions[0].get("retry_in_ms").is_none(),
        "a connected session is not in backoff: {}",
        sessions[0]
    );
    let profiles = report["profiles"]
        .as_array()
        .expect("the report lists its configured server profiles");
    assert_eq!(profiles.len(), 1);
    assert_eq!(profiles[0]["name"], "default");
    assert_eq!(profiles[0]["enabled"], true);
    assert_eq!(profiles[0]["identity"], "host");
    assert_eq!(profiles[0]["control_addr"], "127.0.0.1:2333");
    assert_eq!(profiles[0]["data_addr"], "127.0.0.1:2333");
    assert_eq!(profiles[0]["carrier"], "auto");
    // The pool width is a `multiplex` feature's schema field: on a build
    // without it the status answer states `null` rather than inventing a
    // width for a pool that cannot exist.
    #[cfg(feature = "multiplex")]
    assert_eq!(profiles[0]["tunnels"], 4);
    #[cfg(not(feature = "multiplex"))]
    assert!(
        profiles[0]["tunnels"].is_null(),
        "a build without multiplex reports no pool width: {}",
        profiles[0]
    );
    assert_eq!(profiles[0]["data_enable"], true);
    assert_eq!(profiles[0]["session_id"], sessions[0]["id"]);
    let services = report["services"].as_array().unwrap_or(&Vec::new()).clone();
    let names: Vec<&str> = services.iter().filter_map(|s| s["name"].as_str()).collect();
    assert!(
        names.contains(&"echo"),
        "the report must name the running service: {body}"
    );
    let Some(echo) = services
        .iter()
        .find(|s| s["name"] == "echo" && s["actual"]["state"] == "active")
    else {
        anyhow::bail!("the echo service is registered and active: {body}");
    };
    assert_eq!(echo["configured"]["session"], "127.0.0.1:2333");
    assert_eq!(echo["configured"]["session_id"], sessions[0]["id"]);
    assert_eq!(echo["configured"]["profile"], "default");
    assert_eq!(echo["configured"]["enabled"], true);
    assert_eq!(echo["configured"]["profile_enabled"], true);
    assert_eq!(echo["configured"]["data_transport"], "noise");
    assert_eq!(echo["configured"]["remote_addr"], "0.0.0.0:2334");
    assert_eq!(echo["configured"]["local_addr"], "127.0.0.1:8080");
    assert_eq!(report["summary"]["services"]["active"], 1);
    assert_eq!(report["summary"]["services"]["down"], 0);
    assert_eq!(report["summary"]["sessions"]["configured"], 1);
    assert_eq!(report["summary"]["sessions"]["connected"], 1);
    #[cfg(any(feature = "multiplex", mh_l3_client))]
    assert_carrier_decision(report, &sessions[0]["id"], body)?;
    // A build without a carrier choice (no `multiplex` and no L3 client) has
    // no decisions to report; the field is still an empty array, not absent.
    #[cfg(not(any(feature = "multiplex", mh_l3_client)))]
    assert!(
        report["carriers"].as_array().is_some_and(Vec::is_empty),
        "a build without a carrier choice reports no decision: {body}"
    );
    Ok(())
}

/// The carriers section of a healthy report: the data endpoint the session
/// dialed is listed, owned by the live session, with the chosen carrier, the
/// preference behind it, and the reason and age of the last decision.
#[cfg(any(feature = "multiplex", mh_l3_client))]
fn assert_carrier_decision(
    report: &serde_json::Value,
    session_id: &serde_json::Value,
    body: &str,
) -> Result<()> {
    let carriers = report["carriers"]
        .as_array()
        .expect("the report lists its carrier decisions");
    let Some(carrier) = carriers
        .iter()
        .find(|carrier| carrier["endpoint"] == "127.0.0.1:2333")
    else {
        anyhow::bail!("no carrier decision for the data endpoint: {body}");
    };
    assert_eq!(&carrier["session_id"], session_id);
    assert_eq!(carrier["preference"], "auto");
    assert!(
        matches!(carrier["carrier"].as_str(), Some("mhd" | "tcp")),
        "the decision names the carrier in use: {carrier}"
    );
    assert!(
        carrier["reason"]
            .as_str()
            .is_some_and(|reason| !reason.is_empty()),
        "the decision carries its reason: {carrier}"
    );
    assert!(
        carrier["since_s"].as_u64().is_some(),
        "the decision is dated: {carrier}"
    );
    Ok(())
}

/// A session that cannot reach its server still explains itself: `/status`
/// names the profile on the session, reports `backoff` with the failure and
/// retry countdown, and shows a disabled profile as disabled with no session.
/// Ports come from the OS because this config has no fixture file to own
/// 2399/2333.
#[tokio::test]
async fn a_failing_session_reports_its_state_and_profile_mapping() -> Result<()> {
    let ([down, off, status_port], held) = common::ports::reserve::<3>();
    let dir = std::env::temp_dir().join(format!("molehill-status-down-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    let config = dir.join("client.toml");
    // `tunnels` belongs to the `multiplex` feature's schema; a build without
    // it must not be handed a key its parser refuses.
    let tunnels = if cfg!(feature = "multiplex") {
        "tunnels = 6\n"
    } else {
        ""
    };
    std::fs::write(
        &config,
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

[client.servers.off]
control_addr = "127.0.0.1:{off}"
identity = "host"
enabled = false
carrier = "tcp"
{tunnels}
noise.public_key = "mEnUEACy9UrTBmwoCJb6fcKWBRdvfD9XzuBVsroOLFg="

[client.services.echo]
server = "down"
local_addr = "127.0.0.1:8080"
remote_bind_addr = "0.0.0.0:2334"

[client.services.off]
server = "off"
local_addr = "127.0.0.1:8081"
remote_bind_addr = "0.0.0.0:2335"

[client.status]
bind_addr = "127.0.0.1:{status_port}"
token = "{STATUS_TOKEN}"
"#
        ),
    )?;
    drop(held);

    let (client_tx, client_rx) = broadcast::channel(1);
    let path = config.to_string_lossy().into_owned();
    let client = tokio::spawn(async move { run_molehill_client(&path, client_rx).await });
    let status_addr = format!("127.0.0.1:{status_port}");

    // A refused loopback connection is retried with backoff; wait for the
    // retry state rather than assuming a particular sleep has elapsed.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let report = loop {
        let report = wait_for_status_report(&status_addr).await?;
        let in_backoff = report["sessions"]
            .as_array()
            .is_some_and(|sessions| sessions.len() == 1 && sessions[0]["state"] == "backoff");
        if in_backoff {
            break report;
        }
        if std::time::Instant::now() >= deadline {
            anyhow::bail!("the session never reported backoff: {report}");
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    };
    assert_failing_report(&report)?;

    client_tx.send(true)?;
    match tokio::time::timeout(std::time::Duration::from_secs(10), client).await {
        Ok(joined) => joined??,
        Err(_) => anyhow::bail!("the client did not stop"),
    }
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

/// The report from the unreachable-profile fixture: the `down` session is in
/// backoff with its error, the `off` profile is disabled with no session, and
/// the services join each profile to the session that carries it.
fn assert_failing_report(report: &serde_json::Value) -> Result<()> {
    let sessions = report["sessions"]
        .as_array()
        .context("the report must list its session")?;
    assert_eq!(sessions.len(), 1);
    let session = &sessions[0];
    assert_eq!(session["profiles"], serde_json::json!(["down"]));
    assert_eq!(session["connected"], false);
    assert_eq!(session["state"], "backoff");
    assert!(
        session["failures"].as_u64().is_some_and(|n| n >= 1),
        "the failed attempt is counted: {session}"
    );
    assert!(
        session["retry_in_ms"].as_u64().is_some_and(|ms| ms > 0),
        "backoff states state when the next attempt is due: {session}"
    );
    let error = session["last_error"]
        .as_str()
        .context("a backoff session carries the failure reason")?;
    assert!(
        error.to_lowercase().contains("connect"),
        "the error names the failed connection: {error}"
    );

    let profiles = report["profiles"]
        .as_array()
        .context("the report must list every configured profile")?;
    assert_eq!(profiles.len(), 2, "both profiles are listed: {profiles:?}");
    let down_profile = profiles
        .iter()
        .find(|profile| profile["name"] == "down")
        .context("the down profile is listed")?;
    assert_eq!(down_profile["enabled"], true);
    assert_eq!(down_profile["identity"], "host");
    assert_eq!(down_profile["carrier"], "mhd");
    #[cfg(feature = "multiplex")]
    assert_eq!(down_profile["tunnels"], 4);
    #[cfg(not(feature = "multiplex"))]
    assert!(
        down_profile["tunnels"].is_null(),
        "a build without multiplex reports no pool width: {down_profile}"
    );
    assert_eq!(down_profile["data_enable"], true);
    assert_eq!(down_profile["session_id"], session["id"]);
    let off_profile = profiles
        .iter()
        .find(|profile| profile["name"] == "off")
        .context("the disabled profile is listed")?;
    assert_eq!(off_profile["enabled"], false);
    assert_eq!(off_profile["carrier"], "tcp");
    #[cfg(feature = "multiplex")]
    assert_eq!(off_profile["tunnels"], 6);
    #[cfg(not(feature = "multiplex"))]
    assert!(
        off_profile["tunnels"].is_null(),
        "a build without multiplex reports no pool width: {off_profile}"
    );
    assert!(
        off_profile["session_id"].is_null(),
        "a disabled profile has no session to join: {off_profile}"
    );

    let services = report["services"]
        .as_array()
        .context("the report must list every configured service")?;
    assert_eq!(services.len(), 2);
    let echo = services
        .iter()
        .find(|service| service["name"] == "echo")
        .context("the enabled service is listed")?;
    assert_eq!(echo["configured"]["enabled"], true);
    assert_eq!(echo["configured"]["profile_enabled"], true);
    assert_eq!(echo["configured"]["session_id"], session["id"]);
    assert_eq!(echo["actual"]["state"], "disconnected");
    let off_service = services
        .iter()
        .find(|service| service["name"] == "off")
        .context("the service on the disabled profile is listed")?;
    assert_eq!(off_service["configured"]["enabled"], false);
    assert_eq!(off_service["configured"]["profile_enabled"], false);
    assert_eq!(off_service["actual"]["state"], "disabled");
    assert!(
        off_service["configured"]["session_id"].is_null(),
        "the disabled service has no session: {off_service}"
    );
    Ok(())
}

/// The report's pool block is the same registry `MOLEHILL_TUNNEL_STATS`
/// reads: present (empty is a valid state for a client between pools), and
/// its pools state their configured width honestly.
#[tokio::test]
async fn the_report_carries_the_pool_registry() -> Result<()> {
    tokio::spawn(common::tcp::pingpong_server("127.0.0.1:8080"));
    let (server_tx, server_rx) = broadcast::channel(1);
    let (client_tx, client_rx) = broadcast::channel(1);
    let server = tokio::spawn(run_molehill_server(
        "tests/for_tcp/status_api.toml",
        server_rx,
    ));
    let client = tokio::spawn(run_molehill_client(
        "tests/for_tcp/status_api.toml",
        client_rx,
    ));

    common::tcp::wait_for_ready("127.0.0.1:2334").await?;

    // The service answers end to end, so the answer below is about a live
    // forwarding path, not a config file.
    let reply = common::tcp::pingpong_round("127.0.0.1:2334").await?;
    assert_eq!(reply, PONG.as_bytes());

    let (head, body) = status_request(&format!(
        "GET /status HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {STATUS_TOKEN}\r\n\r\n"
    ))
    .await?;
    assert!(head.starts_with("HTTP/1.1 200"));
    let report: serde_json::Value = serde_json::from_str(&body)?;
    let Some(pools) = report["pools"].as_array() else {
        anyhow::bail!("the pools key is always present: {body}");
    };
    for pool in pools {
        // The configured width is stated even mid-repair; the live size
        // cannot exceed it, and the session that owns the pool answered.
        let (size, count) = (
            pool["actual"]["size"].as_u64().unwrap_or(0),
            pool["configured"]["size"].as_u64().unwrap_or(0),
        );
        assert_eq!(pool["actual"]["session_up"], true);
        assert!(
            size <= count,
            "live tunnels above the configured width: {pool}"
        );
        let tunnels = pool["actual"]["tunnels"].as_array().map_or(0, Vec::len);
        assert!(
            tunnels as u64 == size,
            "the per-tunnel block covers every live tunnel: {pool}"
        );
    }

    server_tx.send(true)?;
    client_tx.send(true)?;
    server.await??;
    client.await??;
    Ok(())
}

/// The backend this fixture forwards to: the pingpong server the other
/// suites use, so a status test that reads "active" has proven the whole
/// path, not just the registry.
mod backend {
    use super::*;

    #[tokio::test]
    #[ignore = "the fixture server, started by hand when debugging"]
    async fn pingpong() -> Result<()> {
        common::tcp::pingpong_server("127.0.0.1:8080").await
    }
}

const _: &str = PING;
