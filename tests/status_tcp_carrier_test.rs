//! The status API over the TCP carrier: the report must still come back, and
//! the pool must be there with every tunnel on `tcp` — not omitted, not hung.
//!
//! The carrier is forced through the child processes' environment rather than
//! through a process-wide in-memory switch: the switch is read once per
//! process, so an in-process test could leak its choice into its neighbours.

// The pool under test is a `multiplex` concept: a build without that feature
// has no carrier pool to report, and the status answer correctly says so.
#![cfg(feature = "multiplex")]

use anyhow::{Context, Result};
use std::process::{Child, Command, Stdio};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

mod common;

const STATUS_ADDR: &str = "127.0.0.1:2399";
const STATUS_TOKEN: &str = "status-token";
const EXPOSED: &str = "127.0.0.1:2334";

struct Children(Vec<Child>);

impl Drop for Children {
    fn drop(&mut self) {
        for child in &mut self.0 {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

async fn status_request(request: &str) -> Result<(String, String)> {
    let mut stream = tokio::net::TcpStream::connect(STATUS_ADDR).await?;
    stream.write_all(request.as_bytes()).await?;
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).await?;
    let raw = String::from_utf8_lossy(&buf).into_owned();
    let (head, body) = raw.split_once("\r\n\r\n").unwrap_or((raw.as_str(), ""));
    Ok((head.to_owned(), body.to_owned()))
}

#[test]
fn the_status_answer_is_complete_over_the_tcp_carrier() -> Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        tokio::spawn(common::tcp::pingpong_server("127.0.0.1:8080"));
        let bin = env!("CARGO_BIN_EXE_molehill");
        let spawn = |mode: &str| {
            Command::new(bin)
                .args([mode, "tests/for_tcp/status_api.toml"])
                .env("MOLEHILL_DATA_CARRIER", "tcp")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .context("spawn molehill")
        };
        let server = spawn("--server")?;
        for _ in 0..100 {
            if tokio::net::TcpStream::connect("127.0.0.1:2333")
                .await
                .is_ok()
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let client = spawn("--client")?;
        let _children = Children(vec![server, client]);
        common::tcp::wait_for_ready(EXPOSED).await?;
        let (head, body) = status_request(&format!(
            "GET /status HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {STATUS_TOKEN}\r\n\r\n"
        ))
        .await?;
        anyhow::ensure!(head.starts_with("HTTP/1.1 200"), "status answer: {head}");
        let report: serde_json::Value = serde_json::from_str(&body)?;
        let pools = report["pools"]
            .as_array()
            .context("the report must carry the pools array")?;
        anyhow::ensure!(!pools.is_empty(), "the live pool must be answered: {body}");
        let tunnels: Vec<&str> = pools
            .iter()
            .flat_map(|pool| pool["actual"]["tunnels"].as_array().into_iter().flatten())
            .filter_map(|tunnel| tunnel["carrier"].as_str())
            .collect();
        anyhow::ensure!(
            !tunnels.is_empty() && tunnels.iter().all(|carrier| *carrier == "tcp"),
            "every tunnel must be reported on the forced TCP carrier: {body}"
        );
        Ok::<(), anyhow::Error>(())
    })
}
