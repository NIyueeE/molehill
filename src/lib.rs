//! molehill: a secure, stable, high-performance reverse proxy for NAT
//! traversal — a Rust alternative to frp / ngrok. It began as a fork of
//! [rathole](https://github.com/rapiz1/rathole) and is developed
//! independently since.
//!
//! The client runs next to the service behind NAT and keeps a control
//! channel to the server on a public host; visitors hit the server's public
//! endpoint and their traffic is relayed over data channels. See the README
//! and `docs/` for configuration, transports, and the protocol design.

mod cli;
mod common;
mod config;
mod core;
pub mod logging;
#[cfg(feature = "multiplex")]
mod mux;
mod protocol;
#[cfg(feature = "client")]
mod status;
#[cfg(any(feature = "client", feature = "server"))]
mod stripe;
#[cfg(mh_l3)]
mod transparent;
mod transport;

/// The pool-less `mhd` lane pair the bench's protocol-level harness drives.
///
/// `#[doc(hidden)]` for the same reason the other measurement-facing exports are:
/// it is a seam for pricing the engine, not a supported API, and its one promise
/// is that no product path goes through it (see the module docs for what it
/// deliberately does not measure).
#[cfg(all(feature = "mhd", any(feature = "client", feature = "server")))]
#[doc(hidden)]
pub mod probe;

pub use cli::Cli;
use cli::KeypairType;
pub use common::constants::DEFAULT_UDP_BUFFER_SIZE;
pub use config::Config;

use anyhow::{Result, anyhow};
use tokio::sync::{broadcast, mpsc, oneshot};
use tracing::{debug, error, info};

#[cfg(feature = "client")]
use core::run_client;

#[cfg(feature = "server")]
use core::run_server;

/// How many v4 control sessions this process has accepted and authenticated so
/// far (see the integration suite's session-count assertions).
#[cfg(feature = "server")]
pub use core::control_sessions_accepted;

/// The dialect this build speaks, re-exported for the integration suite: the
/// session tests hand-write hellos, so they must name the current version
/// rather than a copy of it that goes stale at the next bump.
#[doc(hidden)]
pub use protocol::CURRENT_PROTO_VERSION;

/// The wire types the session tests need to open a KK control connection by
/// hand: they mirror the protocol independently, so they must build the same
/// handshake the real client does.
#[cfg(feature = "noise")]
#[doc(hidden)]
pub use config::parsing::MaskedString;
pub use config::{NoiseConfig, TransportConfig, TransportType};
#[cfg(any(feature = "client", feature = "server"))]
#[doc(hidden)]
pub use stripe::set_initial_stripes;
#[cfg(feature = "carrier")]
#[doc(hidden)]
pub use transport::carrier::Carrier;
/// The client's pinned tunnel pool, re-exported for the integration suite:
/// the pool's own state is what the pool tests assert on, instead of parsing
/// the telemetry text (see `tests/integration_test.rs`).
#[cfg(feature = "multiplex")]
#[doc(hidden)]
pub use transport::multiplex::live_pools;
#[doc(hidden)]
pub use transport::stats::stream_migrations;

/// What the kernel actually granted the `mhd` sockets' buffers,
/// `(receive, send)` bytes, or `None` before the first socket is tuned.
///
/// A `setsockopt` that succeeds is not a buffer that was given: Linux clamps
/// `SO_RCVBUF`/`SO_SNDBUF` to `net.core.rmem_max`/`wmem_max` and reports
/// success, so a host on the stock 208 KiB limit runs this carrier's bursts
/// against a buffer a hundred and fifty times smaller than the one it asked
/// for. The integration suite prints this beside a truncated visitor, where the
/// regime is otherwise invisible.
#[cfg(all(feature = "mhd", any(feature = "client", feature = "server")))]
#[doc(hidden)]
#[must_use]
pub fn mhd_socket_buffers() -> Option<(usize, usize)> {
    transport::mhd::granted_buffers()
}
#[cfg(feature = "noise")]
#[doc(hidden)]
pub use transport::{AddrMaybeCached, NoiseStream, NoiseTransport, Transport};
#[cfg(feature = "multiplex")]
#[doc(hidden)]
pub use transport::{PoolSnapshot, TunnelPool};

use crate::config::{ConfigChange, ConfigWatcherHandle};

/// When this process entered [`run`]; the status API reports it as uptime.
static PROCESS_STARTED: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();

/// Seconds since this process started serving.
pub(crate) fn uptime_seconds() -> u64 {
    PROCESS_STARTED
        .get_or_init(std::time::Instant::now)
        .elapsed()
        .as_secs()
}

#[cfg(feature = "noise")]
const DEFAULT_CURVE: KeypairType = KeypairType::X25519;

#[cfg(feature = "noise")]
fn get_str_from_keypair_type(curve: KeypairType) -> &'static str {
    match curve {
        KeypairType::X25519 => "25519",
        KeypairType::X448 => "448",
    }
}

#[cfg(feature = "noise")]
fn genkey(curve: Option<KeypairType>) -> Result<()> {
    use base64::Engine;
    let curve = curve.unwrap_or(DEFAULT_CURVE);
    let builder = snow::Builder::new(
        format!(
            "Noise_KK_{}_ChaChaPoly_BLAKE2s",
            get_str_from_keypair_type(curve)
        )
        .parse()?,
    );
    // snow's own message for a curve its resolver cannot do is
    // "initialization error: GetDhImpl", which names neither the curve nor the
    // reason, while the CLI offers the value (--help lists it). Say what is
    // wrong: this build resolves Diffie-Hellman through ring, which provides
    // x25519 alone.
    let keypair = builder.generate_keypair().map_err(|e| {
        anyhow!(
            "cannot generate a {curve:?} keypair: {e}. This build's Noise resolver (ring) \
             provides x25519 only — use `--genkey x25519`."
        )
    })?;

    println!(
        "Private Key:\n{}\n",
        base64::engine::general_purpose::STANDARD.encode(&keypair.private)
    );
    println!(
        "Public Key:\n{}",
        base64::engine::general_purpose::STANDARD.encode(&keypair.public)
    );
    Ok(())
}

/// Generate a 256-bit status-API bearer token in lowercase hex.
///
/// Hex is the one encoding every shell, TOML value and HTTP header accepts
/// unchanged: 32 CSPRNG bytes become 64 characters with nothing to escape and
/// no padding rule to get wrong.
fn gen_token() -> Result<()> {
    use rand::TryRng;
    let mut token = [0u8; 32];
    rand::rngs::SysRng
        .try_fill_bytes(&mut token)
        .map_err(|e| anyhow!("cannot generate a token: {e}"))?;
    println!("{}", hex::encode(token));
    Ok(())
}

#[cfg(not(feature = "noise"))]
fn genkey(_curve: Option<KeypairType>) -> Result<()> {
    crate::common::helper::feature_not_compile("noise")
}

/// How a running instance ended: `None` when it stopped because the watcher
/// asked it to (a restart is coming), `Some(error)` when it failed.
type InstanceEnd = Option<anyhow::Error>;

/// What became of one spawned instance before it served its first request.
///
/// "Ready" is the instance's own report that its listeners are bound (see
/// [`run_instance`]); "Ended" is the end message the reporter task sent, or
/// `None` when the reporter task is gone. A reload uses this to tell a
/// startup failure (roll back to the configuration that was serving) from a
/// failure of an instance that did start (fatal, as before).
enum Start {
    Ready(mpsc::Sender<ConfigChange>),
    Ended(Option<InstanceEnd>),
}

/// Turn a running instance's end into this process's result.
///
/// An error is fatal here: with no instance this process has nothing listening,
/// and this is the only place anything looks. It used to be a `JoinHandle`
/// awaited only when the *next* general configuration change arrived, so a
/// failure during startup left the process alive, silent and serving nothing —
/// measured with the control port already bound: four lines of `INFO`
/// ("Running as a server" among them), no error, and no listener.
fn instance_ended(end: Option<InstanceEnd>) -> Result<()> {
    match end {
        Some(None) => Ok(()),
        Some(Some(e)) => Err(anyhow!("the instance stopped: {e:#}")),
        // The reporter owns the sender, so a closed channel cannot happen while
        // an instance runs: report it as the bug it is rather than as a stop.
        None => Err(anyhow!("the instance stopped without reporting why")),
    }
}

/// Spawn one instance and wait until it reports ready, or until it ends.
///
/// The reporter task sends the end on `end_tx` after `run_instance` returns,
/// so an instance that fails before binding drops `ready_tx` first: both
/// branches below cover that race without a sleep.
async fn start_instance(
    config: Config,
    args: &Cli,
    shutdown_tx: &broadcast::Sender<bool>,
    end_tx: &mpsc::UnboundedSender<InstanceEnd>,
    end_rx: &mut mpsc::UnboundedReceiver<InstanceEnd>,
) -> Start {
    let (service_update_tx, service_update_rx) = mpsc::channel(1024);
    let (ready_tx, mut ready_rx) = oneshot::channel();
    let end = end_tx.clone();
    let instance_args = args.clone();
    let instance_shutdown = shutdown_tx.subscribe();
    tokio::spawn(async move {
        let outcome = run_instance(
            config,
            instance_args,
            instance_shutdown,
            service_update_rx,
            ready_tx,
        )
        .await;
        // Reported, never swallowed: this is the only place the process learns
        // that its instance is gone.
        let _ = end.send(outcome.err());
    });

    tokio::select! {
        ready = &mut ready_rx => {
            if ready.is_ok() {
                return Start::Ready(service_update_tx);
            }
        }
        end = end_rx.recv() => return Start::Ended(end),
    }
    // `ready_tx` was dropped without a signal: the instance ended before it
    // was ready. Its end follows on the reporter channel.
    match tokio::time::timeout(std::time::Duration::from_secs(5), end_rx.recv()).await {
        Ok(end) => Start::Ended(end),
        Err(_) => Start::Ended(Some(Some(anyhow!(
            "the instance exited before reporting that it was ready"
        )))),
    }
}

/// The state `run` keeps across configuration changes: the channels that
/// start and stop an instance, and what is currently serving.
struct Lifecycle {
    args: Cli,
    shutdown_tx: broadcast::Sender<bool>,
    end_tx: mpsc::UnboundedSender<InstanceEnd>,
    end_rx: mpsc::UnboundedReceiver<InstanceEnd>,
    /// The service-update sender of the running instance. Only the `notify`
    /// feature sends on it, but both builds have to keep it *alive*: the
    /// instance selects on the receiving end, and a closed channel would wake
    /// it with `None` on every iteration — a spin, not an error.
    service_update: Option<mpsc::Sender<ConfigChange>>,
    /// The configuration the running instance was started from: the rollback
    /// target when a replacement cannot bind or start.
    current_config: Option<Config>,
    running: bool,
}

impl Lifecycle {
    fn new(args: Cli) -> Self {
        let (shutdown_tx, _) = broadcast::channel(1);
        let (end_tx, end_rx) = mpsc::unbounded_channel();
        Self {
            args,
            shutdown_tx,
            end_tx,
            end_rx,
            service_update: None,
            current_config: None,
            running: false,
        }
    }

    /// Apply one `General` configuration change.
    ///
    /// A reload whose listeners cannot bind is rejected before the serving
    /// instance is stopped; a replacement that still fails to start restores
    /// the previous server configuration.
    async fn apply(&mut self, config: Config) -> Result<()> {
        if self.running {
            // P1-3: a syntactically valid configuration that cannot bind its
            // listeners must not take the serving instance down. Check the
            // addresses the replacement would bind before stopping the instance
            // that still holds them.
            #[cfg(feature = "server")]
            if let Some(previous) = self.current_config.clone()
                && let Err(e) = preflight_server_reload(&previous, &config).await
            {
                error!("Configuration reload rejected: {e:#}; keeping the running instance");
                return Ok(());
            }
            info!("Configuration changed; restarting");
            self.shutdown_tx.send(true)?;
            // The end of the instance just asked to stop orders the restart,
            // and a failure that arrived with the signal is still a failure.
            instance_ended(self.end_rx.recv().await)?;
        }

        debug!("{:?}", config);

        match start_instance(
            config.clone(),
            &self.args,
            &self.shutdown_tx,
            &self.end_tx,
            &mut self.end_rx,
        )
        .await
        {
            Start::Ready(sender) => {
                self.service_update = Some(sender);
                self.current_config = Some(config);
                self.running = true;
                Ok(())
            }
            Start::Ended(end) => self.recover(end).await,
        }
    }

    /// A replacement failed before it was ready. Restore the previous server
    /// configuration when there is one; otherwise the failure is this
    /// process's, exactly as it was before reloads were transactional.
    async fn recover(&mut self, end: Option<InstanceEnd>) -> Result<()> {
        // Only a server is rolled back: its configuration changes only through
        // `General` events, so `current_config` is exactly what was serving. A
        // client's services also move through incremental events, so its last
        // `General` configuration can be stale and restoring it would undo
        // service changes that did apply.
        let Some(previous) = self.current_config.clone().filter(|c| c.server.is_some()) else {
            return instance_ended(end);
        };
        let reason = match &end {
            Some(Some(e)) => format!("{e:#}"),
            _ => "the instance stopped before it was ready".to_string(),
        };
        error!(
            "The changed configuration failed to start: {reason}; restoring the previous configuration"
        );
        match start_instance(
            previous,
            &self.args,
            &self.shutdown_tx,
            &self.end_tx,
            &mut self.end_rx,
        )
        .await
        {
            Start::Ready(sender) => {
                self.service_update = Some(sender);
                Ok(())
            }
            Start::Ended(end) => instance_ended(end),
        }
    }

    /// Final stop: signal the instance and wait for its own teardown to finish
    /// before this process exits.
    async fn shutdown(mut self) -> Result<()> {
        let _ = self.shutdown_tx.send(true);
        // On a final stop (a signal, or a closed config watcher) wait for the
        // instance's own teardown to finish before this process exits. Without
        // this the signal handler returned while the spawned instance was still
        // running: its shutdown lines were cut off mid-way and active
        // connections were dropped without the listener having been closed
        // first.
        if self.running {
            instance_ended(self.end_rx.recv().await)?;
        }
        // Dropping `self` releases `service_update`: nothing is left to forward
        // a service update to, and (without the `notify` feature) this is what
        // reads the sender at all.
        Ok(())
    }
}

/// Run molehill until shutdown.
///
/// Loads the configuration through the config watcher (hot-reload aware),
/// spawns the instance as a server or a client, and restarts the instance
/// on general configuration changes.
///
/// A configuration change that cannot bind its listeners is rejected before
/// the serving instance is stopped, and a replacement that still fails to
/// start restores the configuration that was serving.
///
/// # Errors
///
/// Fails when no config path is given, when the config watcher cannot be
/// started, or when an instance stops with an error and nothing is left
/// serving — a startup failure, or a failure that arrives while an instance
/// is running. A configuration change that cannot bind or start is rejected
/// and the configuration that was serving is kept.
pub async fn run(args: Cli, shutdown_rx: broadcast::Receiver<bool>) -> Result<()> {
    if args.gen_token {
        return gen_token();
    }
    if let Some(curve) = args.genkey {
        return genkey(curve);
    }
    if args.check || args.show_config {
        let path = args
            .config_path
            .as_ref()
            .ok_or_else(|| anyhow!("--check and --show-config need a config path"))?;
        let config = Config::from_file(path).await?;
        let selected = determine_run_mode(&config, &args);
        // The same mode/block agreement the runtime applies: `--client` on a
        // server-only file used to print an empty effective view and exit 0,
        // while starting with the same flags failed. `--check` must accept
        // exactly what startup accepts.
        require_mode_block(&config, &selected)?;
        let mode = match selected {
            RunMode::Server => "server",
            RunMode::Client => "client",
            RunMode::Transparent => "transparent",
            RunMode::Undetermine => return Err(anyhow!(undetermined_reason(&config))),
        };
        // Warnings are advice on stderr: they change neither the exit status
        // nor the effective view on stdout.
        for warning in crate::config::inspect::warnings(path, &config, mode) {
            eprintln!("warning: {warning}");
        }
        print!("{}", crate::config::inspect::describe(path, &config, mode));
        return Ok(());
    }
    let _ = PROCESS_STARTED.get_or_init(std::time::Instant::now);

    // Raise `nofile` limit on linux and mac
    let _ = fdlimit::raise_fd_limit();

    // The opt-in phase reporter, whichever carrier ends up carrying the data:
    // a run that prices the record layer has to be able to see it on both.
    crate::transport::stats::spawn_reporter();

    // Spawn a config watcher. The watcher will send a initial signal to start the instance with a config
    let config_path = args
        .config_path
        .as_ref()
        .ok_or_else(|| anyhow!("Missing config path"))?;
    info!("Using config {}", config_path.display());
    let mut cfg_watcher = ConfigWatcherHandle::new(config_path, shutdown_rx).await?;

    // The instance's channels and what is currently serving.
    let mut lifecycle = Lifecycle::new(args);

    loop {
        // While an instance runs, its end is an event like any other: this
        // process has to notice that it has nothing serving, whether or not a
        // configuration change ever arrives.
        let event = if lifecycle.running {
            tokio::select! {
                event = cfg_watcher.event_rx.recv() => event,
                end = lifecycle.end_rx.recv() => return instance_ended(end),
            }
        } else {
            cfg_watcher.event_rx.recv().await
        };
        let Some(event) = event else {
            break;
        };

        match event {
            ConfigChange::General(config) => lifecycle.apply(*config).await?,
            #[cfg(feature = "hot-reload")]
            ev => {
                // The full service/profile dump (addresses, public keys) is
                // per-change detail: `debug` is where troubleshooting looks, and
                // a config edit must not put a ~700-character dump at INFO.
                debug!("Service change: {:?}", ev);
                if let Some(service_update_tx) = &lifecycle.service_update {
                    let _ = service_update_tx.send(ev).await;
                }
            }
        }
    }

    lifecycle.shutdown().await
}

/// Whether binding `a` would conflict with a listener bound at `b`.
///
/// Only an `AddrInUse` is asked about, and only TCP listeners: a wildcard
/// address covers every address on that port, and two specific addresses on
/// the same port can coexist.
#[cfg(feature = "server")]
fn binds_overlap(a: std::net::SocketAddr, b: std::net::SocketAddr) -> bool {
    a.port() == b.port() && (a.ip() == b.ip() || a.ip().is_unspecified() || b.ip().is_unspecified())
}

/// Resolve one `host:port` listener address, or nothing when it does not
/// resolve (the bind itself reports that error).
#[cfg(feature = "server")]
async fn resolve_listener(addr: &str) -> Vec<std::net::SocketAddr> {
    match tokio::net::lookup_host(addr).await {
        Ok(addrs) => addrs.collect(),
        Err(_) => Vec::new(),
    }
}

/// Check, before stopping the instance that is serving, that the listeners a
/// changed server configuration would bind can be bound.
///
/// P1-3: a syntactically valid configuration naming an occupied address used
/// to take the running server down — the old instance was shut down first, the
/// new one failed with `Address already in use`, and the process exited with
/// nothing listening. This preflight turns that into a rejected reload that
/// leaves the serving configuration (and its listeners) alone.
#[cfg(feature = "server")]
async fn preflight_server_reload(previous: &Config, next: &Config) -> Result<()> {
    let Some(server) = next.server.as_ref() else {
        return Ok(());
    };

    // Addresses the running instance holds: a bind failure on one of these is
    // expected, because the restart releases them before the new instance
    // binds. A failure on any other address is the configuration's.
    let mut held_by_previous = Vec::new();
    if let Some(old) = previous.server.as_ref() {
        held_by_previous.extend(resolve_listener(&old.control.bind_addr).await);
        #[cfg(feature = "multiplex")]
        held_by_previous.extend(resolve_listener(old.data_bind_addr()).await);
    }

    // The data listener only exists with `multiplex`, and it shares the
    // control listener when its address is the same.
    let data_candidate: Option<(&str, &str)> = {
        #[cfg(feature = "multiplex")]
        {
            (server.data_bind_addr() != server.control.bind_addr)
                .then_some(("server.data.bind_addr", server.data_bind_addr()))
        }
        #[cfg(not(feature = "multiplex"))]
        {
            None
        }
    };
    let control = (
        "server.control.bind_addr",
        server.control.bind_addr.as_str(),
    );
    for (key, addr) in std::iter::once(control).chain(data_candidate) {
        match tokio::net::TcpListener::bind(addr).await {
            Ok(listener) => drop(listener),
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
                let covered = resolve_listener(addr).await.iter().any(|new_addr| {
                    held_by_previous
                        .iter()
                        .any(|old_addr| binds_overlap(*new_addr, *old_addr))
                });
                if !covered {
                    return Err(anyhow!("Failed to listen at `{key}` ({addr}): {e}"));
                }
            }
            Err(e) => return Err(anyhow!("Failed to listen at `{key}` ({addr}): {e}")),
        }
    }
    Ok(())
}

async fn run_instance(
    config: Config,
    args: Cli,
    shutdown_rx: broadcast::Receiver<bool>,
    service_update: mpsc::Receiver<ConfigChange>,
    ready: oneshot::Sender<()>,
) -> Result<()> {
    // The control channel is authenticated with a challenge the server
    // publishes *before* reading any credential, and its session nonce is the
    // credential every data channel of the session authenticates with — on a
    // plain control channel that nonce is broadcast to the path, and with it
    // the ability to join the session's data plane. Encrypting the control
    // channel is therefore not a deployment choice: it is what keeps the
    // data-plane credential off the wire. The per-connection selector stays —
    // the data plane may still be plain where the operator says so — but the
    // control leg is noise, always.
    // With neither mode compiled in, every arm below diverges before an
    // instance can report ready.
    #[cfg(not(any(feature = "client", feature = "server")))]
    let _ = ready;

    let mode = determine_run_mode(&config, &args);
    require_mode_block(&config, &mode)?;
    match mode {
        RunMode::Undetermine => Err(anyhow!("{}", undetermined_reason(&config))),
        RunMode::Client => {
            info!("Running as a client");
            #[cfg(not(feature = "client"))]
            crate::common::helper::feature_not_compile("client");
            #[cfg(feature = "client")]
            {
                let _ = ready.send(());
                run_client(config, shutdown_rx, service_update).await
            }
        }
        RunMode::Transparent => {
            info!("Running as a transparent (L3) client");
            #[cfg(not(feature = "client"))]
            crate::common::helper::feature_not_compile("client");
            #[cfg(feature = "client")]
            {
                let _ = ready.send(());
                run_client(config.into_l3_client()?, shutdown_rx, service_update).await
            }
        }
        RunMode::Server => {
            info!("Running as a server");
            #[cfg(not(feature = "server"))]
            crate::common::helper::feature_not_compile("server");
            #[cfg(feature = "server")]
            run_server(config, shutdown_rx, service_update, ready).await
        }
    }
}

#[derive(PartialEq, Eq, Debug)]
enum RunMode {
    Server,
    Client,
    /// The L3 client: a `[transparent]` block, run through the same client
    /// engine on the config it lowers to.
    Transparent,
    Undetermine,
}

fn determine_run_mode(config: &Config, args: &Cli) -> RunMode {
    // A flag wins over the config, and two flags are never a mode: the same
    // rule as before, now with a third one.
    let flags = [args.server, args.client, args.transparent];
    if flags.iter().filter(|asked| **asked).count() > 1 {
        return RunMode::Undetermine;
    }
    if args.server {
        return RunMode::Server;
    }
    if args.client {
        return RunMode::Client;
    }
    if args.transparent {
        return RunMode::Transparent;
    }

    // Otherwise the file says which mode it is, and it says exactly one: the
    // three blocks are three roles, and a host with two of them is two
    // processes.
    match (
        config.server.is_some(),
        config.client.is_some(),
        config.transparent.is_some(),
    ) {
        (true, false, false) => RunMode::Server,
        (false, true, false) => RunMode::Client,
        (false, false, true) => RunMode::Transparent,
        _ => RunMode::Undetermine,
    }
}

/// The block the selected run mode needs, checked before anything runs.
///
/// A flag selects a mode independently of the file, so `--client` on a
/// server-only config is a valid *selection* with no block to run. Both the
/// `--check`/`--show-config` path and the instance path go through this one
/// check, which is what makes `--check` accept exactly what startup accepts
/// and refuse the rest with the startup's own message.
fn require_mode_block(config: &Config, mode: &RunMode) -> Result<()> {
    match mode {
        RunMode::Server if config.server.is_none() => Err(anyhow!(
            "Try to run as a server, but the configuration is missing. Please add the `[server]` block"
        )),
        RunMode::Client if config.client.is_none() => Err(anyhow!(
            "Try to run as a client, but the configuration is missing. Please add the `[client]` block"
        )),
        RunMode::Transparent if config.transparent.is_none() => Err(anyhow!(
            "Try to run as a transparent (L3) client, but the configuration is missing. Please \
             add the `[transparent]` block"
        )),
        RunMode::Undetermine => Err(anyhow!("{}", undetermined_reason(config))),
        _ => Ok(()),
    }
}

/// Why the mode could not be determined, naming what the file carries.
///
/// "Cannot determine" without the reason is a puzzle; the file's own blocks
/// are the answer to it.
fn undetermined_reason(config: &Config) -> String {
    let mut blocks = Vec::new();
    if config.server.is_some() {
        blocks.push("`[server]`");
    }
    if config.client.is_some() {
        blocks.push("`[client]`");
    }
    if config.transparent.is_some() {
        blocks.push("`[transparent]`");
    }
    if blocks.is_empty() {
        return "The configuration defines none of `[server]`, `[client]` or `[transparent]`"
            .to_string();
    }
    format!(
        "The configuration defines {}, and they are separate run modes: exactly one may be \
         present. A host that is both, or a client that both forwards and claims, runs a \
         second process",
        blocks.join(" and ")
    )
}

#[cfg(all(test, feature = "client", feature = "server"))]
mod tests {
    use super::*;
    use crate::config::transparent::TransparentClientConfig;
    use crate::config::{ClientConfig, ServerConfig};

    #[test]
    fn test_determine_run_mode() {
        // (config has `[server]`, `[client]`, `[transparent]`;
        //  `--server`, `--client`, `--transparent`)
        let tests: [(bool, bool, bool, bool, bool, bool, RunMode); 13] = [
            (
                false,
                false,
                false,
                false,
                false,
                false,
                RunMode::Undetermine,
            ),
            (true, false, false, false, false, false, RunMode::Server),
            (false, true, false, false, false, false, RunMode::Client),
            // The L3 client is the third mode, and its block alone decides it.
            (
                false,
                false,
                true,
                false,
                false,
                false,
                RunMode::Transparent,
            ),
            (true, true, false, false, false, false, RunMode::Undetermine),
            // Two blocks are two roles: a host that is both is two processes.
            (true, false, true, false, false, false, RunMode::Undetermine),
            (false, true, true, false, false, false, RunMode::Undetermine),
            // A flag decides, and it wins over an ambiguous file.
            (true, true, false, true, false, false, RunMode::Server),
            (true, true, false, false, true, false, RunMode::Client),
            (true, true, false, false, false, true, RunMode::Transparent),
            // Two flags are never a mode.
            (true, true, true, true, true, false, RunMode::Undetermine),
            (true, true, true, true, false, true, RunMode::Undetermine),
            (true, true, true, false, true, true, RunMode::Undetermine),
        ];

        for (cfg_s, cfg_c, cfg_t, arg_s, arg_c, arg_t, run_mode) in tests {
            let config = Config {
                config_version: None,
                server: if cfg_s {
                    Some(ServerConfig::default())
                } else {
                    None
                },
                client: if cfg_c {
                    Some(ClientConfig::default())
                } else {
                    None
                },
                transparent: if cfg_t {
                    Some(TransparentClientConfig::default())
                } else {
                    None
                },
            };

            let args = Cli {
                config_path: Some(std::path::PathBuf::new()),
                server: arg_s,
                client: arg_c,
                transparent: arg_t,
                ..Default::default()
            };

            assert_eq!(determine_run_mode(&config, &args), run_mode);
        }
    }

    #[test]
    fn an_undetermined_mode_names_the_blocks_the_file_carries() {
        let empty = Config {
            config_version: None,
            server: None,
            client: None,
            transparent: None,
        };
        let message = undetermined_reason(&empty);
        assert!(message.contains("none of"), "{message}");

        let two = Config {
            config_version: None,
            server: Some(ServerConfig::default()),
            client: Some(ClientConfig::default()),
            transparent: Some(TransparentClientConfig::default()),
        };
        let message = undetermined_reason(&two);
        assert!(message.contains("`[server]`"), "{message}");
        assert!(message.contains("`[client]`"), "{message}");
        assert!(message.contains("`[transparent]`"), "{message}");
        assert!(message.contains("second process"), "{message}");
    }
}
