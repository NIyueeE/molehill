//! The molehill binary: parses the CLI, installs logging, and runs the
//! configured instance (server, client, or `--genkey`) until shutdown.
use anyhow::Result;
use clap::Parser;
use molehill_rathole::logging;
use molehill_rathole::{Cli, run};
use tokio::sync::broadcast;
use tracing::{debug, info};

/// How many runtime workers a process gets unless the environment says otherwise.
///
/// Two measurements disagree and the objective's priority order decides between
/// them: **latency > throughput > memory > processor.**
///
/// - **Processor cost** prefers few. On a twenty-core bench host the same
///   workload cost `0.93 s` of CPU per Gbit at twenty workers and `0.64` at four,
///   with delivered throughput moving by less than a tenth — because tokio's
///   workers spin briefly before they park, so idle ones burn CPU the carrier is
///   charged for.
/// - **Latency** prefers more, and on the cell that gates the release it prefers
///   it by a factor of two. A fresh connection's per-stream Noise handshake is a
///   handful of polls on this runtime; with four bulk streams on four workers
///   those polls queue behind them. Measured on the staged schedule, first stage
///   against last: `hs_p50` **26 501 µs at four workers and 12 970 at eight**,
///   while the last stage read 1 004 and 1 132 — so the workers buy the *busy*
///   stage's arrival, not the idle one's. The stage's own median and p99 fell in
///   both orderings of the pair (p50 65.1 → 39.5 and 37.6 → 2.0 ms).
///
/// Latency is first, so eight is the default and `min(cores, 8)` is what a small
/// machine gets. `TOKIO_WORKER_THREADS` still overrides it, and a deployment that
/// would rather have the CPU back can set it to four.
const DEFAULT_WORKERS: usize = 8;

/// The workers this process will start.
fn workers() -> usize {
    let cores =
        std::thread::available_parallelism().map_or(DEFAULT_WORKERS, std::num::NonZero::get);
    std::env::var("TOKIO_WORKER_THREADS")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .filter(|n| *n > 0)
        .unwrap_or_else(|| cores.min(DEFAULT_WORKERS))
}

fn main() -> Result<()> {
    let workers = workers();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(workers)
        .enable_all()
        .build()?;
    runtime.block_on(entry())
}

async fn entry() -> Result<()> {
    let args = Cli::parse();

    let (shutdown_tx, shutdown_rx) = broadcast::channel::<bool>(1);
    // Generators print one machine-readable answer and exit; they must not
    // emit a startup banner or install a signal task.
    let utility = args.genkey.is_some() || args.gen_token || args.check || args.show_config;
    if !utility {
        tokio::spawn(async move {
            if let Err(e) = stop_signal().await {
                eprintln!("failed to listen for a stop signal: {e:?}");
                std::process::exit(1);
            }

            if let Err(e) = shutdown_tx.send(true) {
                // shutdown signal must be caught and handled properly
                // `rx` must not be dropped
                eprintln!("failed to send the shutdown signal: {e:?}");
                std::process::exit(1);
            }
        });

        // Colored levels + span context; ANSI only on a TTY (respects NO_COLOR)
        logging::init("info");

        info!(
            "molehill v{} ({}, {})",
            env!("CARGO_PKG_VERSION"),
            option_env!("VERGEN_GIT_DESCRIBE").unwrap_or("no-git-info"),
            option_env!("VERGEN_CARGO_TARGET_TRIPLE").unwrap_or("unknown-target"),
        );
        debug!(
            "Built with features: {}",
            option_env!("VERGEN_CARGO_FEATURES").unwrap_or("none")
        );
    }

    run(args, shutdown_rx).await
}

/// Wait for the stop signal an operator or an orchestrator sends.
///
/// On Unix that is `SIGTERM` (systemd's default stop signal, and the one every
/// container runtime sends) or `SIGINT` (Ctrl-C). The release image runs this
/// binary as PID 1, where a signal with no handler is discarded: handling only
/// Ctrl-C left a container unable to stop except by the runtime's SIGKILL, and
/// systemd units waiting out their stop timeout. Both reach the same shutdown
/// broadcast.
#[cfg(unix)]
async fn stop_signal() -> std::io::Result<()> {
    use tokio::signal::unix::{SignalKind, signal as unix_signal};
    let mut terminate = unix_signal(SignalKind::terminate())?;
    let mut interrupt = unix_signal(SignalKind::interrupt())?;
    tokio::select! {
        _ = terminate.recv() => Ok(()),
        _ = interrupt.recv() => Ok(()),
    }
}

/// Windows has no SIGTERM; Ctrl-C is the stop signal it offers.
#[cfg(not(unix))]
async fn stop_signal() -> std::io::Result<()> {
    tokio::signal::ctrl_c().await
}
