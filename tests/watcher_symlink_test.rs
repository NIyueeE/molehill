//! Hot reload through a symlinked configuration — the Kubernetes `ConfigMap`
//! layout (`config.toml -> ..data/config.toml`, `..data -> versions/<rev>`).
//!
//! The watcher used to watch only the link's parent and filter on the link's
//! file name, so a symlinked config never reloaded: the save lands on the
//! target directory, and a `ConfigMap` swap renames `..data`, not `config.toml`.
//! The two halves here are the two ways a symlinked config changes: the link
//! target moves to a new directory (the `ConfigMap` swap) and the target file is
//! rewritten in place.
//!
//! Ports come from the OS and the config is written at run time: the scenario
//! has to edit the file it is watching, and a fixed port would collide with a
//! stale child from an interrupted run.
#![cfg(all(unix, feature = "client", feature = "server", feature = "hot-reload"))]
#![expect(
    clippy::expect_used,
    reason = "an integration test expects on values it just produced"
)]
mod common;

use anyhow::{Context, Result, bail};
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::broadcast;

use crate::common::{run_molehill_client, run_molehill_server};

const ALPHA_REPLY: &[u8] = b"AAAA";
const BETA_REPLY: &[u8] = b"BBBB";
const PROBE: &[u8] = b"ping";
const RELOAD_BUDGET: Duration = Duration::from_secs(15);

/// A backend that answers every request with one fixed reply, so a probe names
/// the backend the service is currently wired to.
async fn fixed_reply_server(listener: TcpListener, reply: &'static [u8]) {
    loop {
        let Ok((mut conn, _)) = listener.accept().await else {
            return;
        };
        tokio::spawn(async move {
            let mut buf = [0u8; 64];
            while let Ok(n) = conn.read(&mut buf).await {
                if n == 0 || conn.write_all(reply).await.is_err() {
                    break;
                }
            }
        });
    }
}

async fn start_backend(reply: &'static [u8]) -> Result<u16> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    tokio::spawn(fixed_reply_server(listener, reply));
    Ok(port)
}

async fn probe_once(addr: &str) -> Result<Vec<u8>> {
    let attempt = async {
        let mut conn = TcpStream::connect(addr).await?;
        conn.write_all(PROBE).await?;
        let mut rd = [0u8; 4];
        conn.read_exact(&mut rd).await?;
        Ok::<_, std::io::Error>(rd.to_vec())
    };
    tokio::time::timeout(Duration::from_millis(500), attempt)
        .await
        .context("probe timed out")?
        .context("probe failed")
}

async fn wait_for_reply(addr: &str, expected: &[u8], budget: Duration) -> Result<()> {
    let deadline = Instant::now() + budget;
    let mut last;
    loop {
        match probe_once(addr).await {
            Ok(reply) if reply == expected => return Ok(()),
            Ok(reply) => last = String::from_utf8_lossy(&reply).into_owned(),
            Err(e) => last = format!("{e:#}"),
        }
        if Instant::now() >= deadline {
            bail!(
                "{addr} did not answer {:?} within {budget:?}; last observation: {last}",
                String::from_utf8_lossy(expected)
            );
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn workdir() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("molehill-watcher-symlink-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("the test's temp directory");
    dir
}

fn write_server_config(path: &Path, control: u16, exposed: u16) {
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

fn write_client_config(path: &Path, control: u16, exposed: u16, backend: u16) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("the config version directory");
    }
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
local_addr = "127.0.0.1:{backend}"
remote_bind_addr = "127.0.0.1:{exposed}"
"#
        ),
    )
    .expect("writing the client config");
}

#[tokio::test]
async fn a_configmap_style_symlink_reloads_on_swap_and_on_in_place_edit() -> Result<()> {
    let ([control, exposed], held) = common::ports::reserve::<2>();
    drop(held);
    let alpha = start_backend(ALPHA_REPLY).await?;
    let beta = start_backend(BETA_REPLY).await?;
    let dir = workdir();
    let server_cfg = dir.join("server.toml");
    write_server_config(&server_cfg, control, exposed);

    // The ConfigMap layout: config.toml -> ..data/config.toml and
    // ..data -> versions/v1, where the real files live.
    let versions = dir.join("versions");
    write_client_config(&versions.join("v1/config.toml"), control, exposed, alpha);
    write_client_config(&versions.join("v2/config.toml"), control, exposed, beta);
    let link = dir.join("config.toml");
    symlink("..data/config.toml", &link).expect("the config symlink");
    let data = dir.join("..data");
    symlink("versions/v1", &data).expect("the ..data symlink");

    let (server_tx, server_rx) = broadcast::channel(1);
    let (client_tx, client_rx) = broadcast::channel(1);
    let server_path = server_cfg.to_string_lossy().into_owned();
    let link_path = link.to_string_lossy().into_owned();
    let server = tokio::spawn(async move { run_molehill_server(&server_path, server_rx).await });
    let client = tokio::spawn(async move { run_molehill_client(&link_path, client_rx).await });

    let exposed_addr = format!("127.0.0.1:{exposed}");
    wait_for_reply(&exposed_addr, ALPHA_REPLY, RELOAD_BUDGET).await?;

    // Swap the link target the way a ConfigMap update does: the event names
    // `..data`, and only re-resolving the target notices the change.
    let next = dir.join("..data.new");
    symlink("versions/v2", &next).expect("the new ..data symlink");
    std::fs::rename(&next, &data).expect("swapping ..data atomically");
    wait_for_reply(&exposed_addr, BETA_REPLY, RELOAD_BUDGET).await?;

    // Rewrite the file the link resolves to in place: an event in the target
    // directory, which the link's parent alone would never see.
    write_client_config(&versions.join("v2/config.toml"), control, exposed, alpha);
    wait_for_reply(&exposed_addr, ALPHA_REPLY, RELOAD_BUDGET).await?;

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
