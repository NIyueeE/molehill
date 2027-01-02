use crate::common::helper::{datagram_len, udp_connect};
#[cfg(feature = "hot-reload")]
use crate::config::ClientServiceChange;
use crate::config::ConfigChange;
use crate::config::{
    CarrierPreference, ClientConfig, ClientServiceConfig, Config, NoiseConfig, ServiceType,
    TransportConfig, TransportType,
};
use crate::logging::RepeatNotice;
use crate::protocol::Hello::{self, ControlChannelHello};
#[cfg(feature = "multiplex")]
use crate::protocol::read_ack;
use crate::protocol::{
    self, Ack, CURRENT_PROTO_VERSION, ControlChannelCmd, DataChannelCmd, HASH_WIDTH_IN_BYTES,
    LaneId, MAX_UDP_HEADER_LEN, SUPPORTED_PROTO_VERSIONS, ServiceId, ServiceRegistration,
    SessionCmd, SessionRegistration, UdpTraffic, read_control_cmd, read_data_cmd, read_hello,
    read_register_result, write_session_cmd, write_stream_prologue,
};
// The mux prologue is written only where multiplexed tunnels exist.
#[cfg(feature = "multiplex")]
use crate::protocol::write_tunnel_prologue;
// The lane *prologue* is what only a transparent build writes; the
// `LaneId` type itself is imported above for every build, because a data
// channel's signature carries `Option<LaneId>` wherever it is compiled.
#[cfg(mh_l3_client)]
use crate::protocol::write_lane_prologue;
#[cfg(mh_l3_client)]
use crate::transparent::Direction;
#[cfg(mh_l3_client)]
use crate::transparent::Endpoint;
#[cfg(mh_l3_client)]
use crate::transparent::hub::TunHub;
#[cfg(mh_l3_client)]
use crate::transparent::lanes::{self, ClaimLoad, LaneLoad};
#[cfg(any(feature = "multiplex", mh_l3_client))]
use crate::transport::carrier::{Carrier, CarrierChoice};
#[cfg(feature = "multiplex")]
use crate::transport::carrier::{MHD_ATTEMPT_BUDGET, initial_carrier};
use crate::transport::{AddrMaybeCached, SocketOpts, TcpTransport, Transport};
use anyhow::{Context, Result, anyhow, bail};
use backon::BackoffBuilder;
use backon::ExponentialBuilder;
use backon::Retryable;
use bytes::{Bytes, BytesMut};
use rand::TryRng;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::io::{
    self, AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader,
};
use tokio::net::{TcpStream, UdpSocket};
use tokio::sync::mpsc::error::TrySendError;
#[cfg(feature = "multiplex")]
use tokio::sync::watch;
use tokio::sync::{RwLock, broadcast, mpsc, oneshot};
use tokio::time::{self, Duration, Instant};
use tracing::{Instrument, Span, debug, error, info, instrument, trace, warn};

#[cfg(feature = "multiplex")]
use crate::transport::multiplex::{
    ClientTunnel, Dialer, PoolLane, PoolOptions, StreamLease, TunnelPool, as_lane,
};

use crate::common::constants::{
    DEFAULT_MAX_UDP_WORKERS, DEFAULT_UDP_BUFFER_SIZE, UDP_CODEL_TARGET, UDP_QUEUE_SIZE,
    backoff_cap, run_control_chan_backoff, udp_lifetime,
};

// The entrypoint of running a client
pub async fn run_client(
    config: Config,
    shutdown_rx: broadcast::Receiver<bool>,
    update_rx: mpsc::Receiver<ConfigChange>,
) -> Result<()> {
    let config = config.client.ok_or_else(|| {
        anyhow!(
        "Try to run as a client, but the configuration is missing. Please add the `[client]` block"
    )
    })?;

    let mut client = Client::from(config);
    client.run(shutdown_rx, update_rx).await
}

type Nonce = protocol::Digest;

/// Data-plane knobs for one service, resolved from its server profile.
#[derive(Clone, Debug, Default)]
struct DataOpts {
    /// Whether the service multiplexes its data plane onto tunnels. Derived
    /// from the service type rather than configured
    /// ([`ClientServiceConfig::uses_pool`]); only the `multiplex` build has
    /// tunnels, so the field does not exist without it.
    #[cfg(feature = "multiplex")]
    enabled: bool,
    /// Endpoint the data plane dials: the server profile's `data_addr`.
    addr: String,
    /// The server profile's pool width. Every service of the session draws on
    /// this one pool.
    #[cfg(feature = "multiplex")]
    tunnels: usize,
    /// Noise key config, `Some` iff the control transport is `noise`; mhd
    /// tunnels wrap it on top (the crypto stack is kept).
    #[cfg(all(feature = "multiplex", feature = "mhd", feature = "noise"))]
    noise: Option<NoiseConfig>,
}

/// Placeholder so the channel-opening code keeps one shape without the
/// `multiplex` feature (the data plane is always direct there, and no tunnel
/// can exist).
#[cfg(not(feature = "multiplex"))]
struct Tunnels;

/// A data-channel open the tunnel pool refused. Reported once per process,
/// then DEBUG: the visitor's failure is per-connection, the condition behind it
/// is the operator's to see (the pool at its ceiling, or a repair the server's
/// valve refuses).
#[cfg(feature = "multiplex")]
static OPEN_REFUSED: RepeatNotice = RepeatNotice::new();

/// The client's UDP pin accounting, as the hub sees it. Without tunnels there
/// is nothing to pin a peer to, so the handle is a unit: the plumbing keeps
/// one shape and the feature only decides whether it does anything.
#[cfg(feature = "multiplex")]
type Pins = crate::transport::multiplex::PinRegistry;
#[cfg(not(feature = "multiplex"))]
type Pins = ();

/// One connection dialed by the client, after its v3 transport selector
/// byte: plain TCP, or TCP wrapped in the Noise record stream. The
/// transport is a per-service decision (see `ClientTransport`).
///
/// A `Mhd` variant is the carrier's own stream. A mhd *tunnel* is a lane whose
/// streams are handed straight to the pool, so this variant exists for the
/// **direct** data channels, where one stream of a lane is the channel.
enum ClientStream {
    Plain(TcpStream),
    #[cfg(feature = "noise")]
    Noise(Box<crate::transport::NoiseStream<TcpStream>>),
    #[cfg(feature = "mhd")]
    Mhd(MhdChannel),
}

/// One direct data channel over the carrier: its lane, kept alive by the
/// channel, and the stream the lane produced.
///
/// The lane must outlive the stream: its pump owns the UDP socket, and a
/// channel that dropped its lane would lose the socket in the middle of a
/// visitor's request.
#[cfg(feature = "mhd")]
struct MhdChannel {
    _lane: std::sync::Arc<crate::transport::mhd::MhdLane>,
    stream: crate::transport::multiplex::CarrierStream,
}

#[cfg(feature = "mhd")]
impl std::fmt::Debug for MhdChannel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MhdChannel").finish_non_exhaustive()
    }
}

#[cfg(feature = "mhd")]
impl tokio::io::AsyncRead for MhdChannel {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.stream).poll_read(cx, buf)
    }
}

#[cfg(feature = "mhd")]
impl tokio::io::AsyncWrite for MhdChannel {
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        std::pin::Pin::new(&mut self.stream).poll_write(cx, buf)
    }

    fn poll_flush(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.stream).poll_flush(cx)
    }

    fn poll_shutdown(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}

impl std::fmt::Debug for ClientStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ClientStream::Plain(s) => f.debug_tuple("Plain").field(s).finish(),
            #[cfg(feature = "noise")]
            ClientStream::Noise(_) => f.debug_tuple("Noise").finish(),
            #[cfg(feature = "mhd")]
            ClientStream::Mhd(s) => f.debug_tuple("Mhd").field(s).finish(),
        }
    }
}

impl ClientStream {
    /// Apply socket options to the underlying TCP socket.
    ///
    /// A mhd stream has no socket of its own: its lane's UDP socket is tuned
    /// where it is created (`transport::mhd::pump`), and the per-connection
    /// TCP options have nothing to land on.
    fn hint(&self, opts: SocketOpts) {
        match self {
            ClientStream::Plain(s) => opts.apply(s),
            #[cfg(feature = "noise")]
            ClientStream::Noise(s) => opts.apply(s.get_inner()),
            #[cfg(feature = "mhd")]
            ClientStream::Mhd(_) => {}
        }
    }
}

impl tokio::io::AsyncRead for ClientStream {
    fn poll_read(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match self.get_mut() {
            ClientStream::Plain(s) => std::pin::Pin::new(s).poll_read(cx, buf),
            #[cfg(feature = "noise")]
            ClientStream::Noise(s) => std::pin::Pin::new(s).poll_read(cx, buf),
            #[cfg(feature = "mhd")]
            ClientStream::Mhd(s) => std::pin::Pin::new(s).poll_read(cx, buf),
        }
    }
}

impl tokio::io::AsyncWrite for ClientStream {
    fn poll_write(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        match self.get_mut() {
            ClientStream::Plain(s) => std::pin::Pin::new(s).poll_write(cx, buf),
            #[cfg(feature = "noise")]
            ClientStream::Noise(s) => std::pin::Pin::new(s).poll_write(cx, buf),
            #[cfg(feature = "mhd")]
            ClientStream::Mhd(s) => std::pin::Pin::new(s).poll_write(cx, buf),
        }
    }
    fn poll_flush(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match self.get_mut() {
            ClientStream::Plain(s) => std::pin::Pin::new(s).poll_flush(cx),
            #[cfg(feature = "noise")]
            ClientStream::Noise(s) => std::pin::Pin::new(s).poll_flush(cx),
            #[cfg(feature = "mhd")]
            ClientStream::Mhd(s) => std::pin::Pin::new(s).poll_flush(cx),
        }
    }
    fn poll_shutdown(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match self.get_mut() {
            ClientStream::Plain(s) => std::pin::Pin::new(s).poll_shutdown(cx),
            #[cfg(feature = "noise")]
            ClientStream::Noise(s) => std::pin::Pin::new(s).poll_shutdown(cx),
            #[cfg(feature = "mhd")]
            ClientStream::Mhd(s) => std::pin::Pin::new(s).poll_shutdown(cx),
        }
    }
}

/// The client's wire stack, resolved **per service**: the service's
/// `transport.type` override wins over `[client.transport].type`, and the
/// service's `transport.noise` keys win over the global ones.
enum ClientTransport {
    Plain(TcpTransport),
    #[cfg(feature = "noise")]
    // Boxed: the NoiseTransport state dwarfs the plain variant; the enum
    // lives in per-service Arcs and on the stack of dial paths.
    Noise(Box<crate::transport::NoiseTransport>),
}

impl ClientTransport {
    /// The tag that separates one session's tunnel pools: services that share
    /// a control session but not their data transport cannot share a pool.
    ///
    /// A pool's encryption is fixed when it is built, while `data_enable` is
    /// resolved per service, so a plain and a Noise service of one session
    /// must each establish (and find) their own pool.
    /// The transport's name in a status answer or a pool key.
    fn kind(&self) -> &'static str {
        match self {
            ClientTransport::Plain(_) => "plain",
            #[cfg(feature = "noise")]
            ClientTransport::Noise(_) => "noise",
        }
    }

    #[cfg(feature = "multiplex")]
    fn pool_tag(&self) -> &'static str {
        self.kind()
    }

    /// The KK pair one service's session authenticates with: the client-wide
    /// pair with the service's own key overrides applied.
    ///
    /// It is the session's identity input beside the endpoint: two services
    /// share a control connection exactly when both match. A service that
    /// only flips `data_enable` keeps the same pair and therefore the same
    /// session — the switch changes its data channels, never the control leg.
    fn noise_keys(service: &ClientServiceConfig) -> NoiseConfig {
        service.profile().noise.clone()
    }

    /// The control channel's stack: always Noise with the effective pair.
    fn control_config(service: &ClientServiceConfig) -> TransportConfig {
        TransportConfig {
            transport_type: TransportType::Noise,
            noise: Some(Self::noise_keys(service)),
        }
    }

    /// The data plane's stack: Noise with the same pair when the service's
    /// effective `data_enable` is true, plain otherwise.
    fn data_config(service: &ClientServiceConfig) -> TransportConfig {
        let enabled = service.data_enabled();
        TransportConfig {
            transport_type: if enabled {
                TransportType::Noise
            } else {
                TransportType::Plain
            },
            noise: enabled.then(|| Self::noise_keys(service)),
        }
    }

    /// Build a wire stack from an effective transport config.
    fn from_config(cfg: &TransportConfig) -> Result<ClientTransport> {
        match cfg.transport_type {
            TransportType::Plain => Ok(ClientTransport::Plain(TcpTransport::new(cfg)?)),
            TransportType::Noise => {
                #[cfg(feature = "noise")]
                {
                    Ok(ClientTransport::Noise(Box::new(
                        crate::transport::NoiseTransport::new(cfg)?,
                    )))
                }
                #[cfg(not(feature = "noise"))]
                {
                    let _ = cfg;
                    Err(anyhow!("This binary was built without the `noise` feature"))
                }
            }
        }
    }

    /// Dial a connection with this transport's selector byte and optional
    /// Noise handshake.
    async fn connect(&self, addr: &AddrMaybeCached) -> Result<ClientStream> {
        match self {
            ClientTransport::Plain(t) => t.connect(addr).await.map(ClientStream::Plain),
            #[cfg(feature = "noise")]
            ClientTransport::Noise(n) => n
                .connect(addr)
                .await
                .map(|s| ClientStream::Noise(Box::new(s))),
        }
    }
}

impl DataOpts {
    /// Resolve the data-plane knobs for one service from its server profile.
    fn for_service(s: &ClientServiceConfig) -> DataOpts {
        DataOpts {
            #[cfg(feature = "multiplex")]
            enabled: s.uses_pool(),
            addr: s.data_endpoint().to_owned(),
            #[cfg(feature = "multiplex")]
            tunnels: s.effective_tunnels(),
            #[cfg(all(feature = "multiplex", feature = "mhd", feature = "noise"))]
            noise: s.data_enabled().then(|| ClientTransport::noise_keys(s)),
        }
    }
}

/// One service placed on one session: the wire form of everything the
/// session needs to register it, keep it warm and serve its visitors.
struct ServiceSlot {
    /// The id this client allocated for the service on this session. It is
    /// kept for as long as the service lives there, so hot reload can name it
    /// in `SessionCmd::Deregister`.
    id: ServiceId,
    service: ClientServiceConfig,
    /// The wire stack this service's data plane dials with. The control
    /// connection's stack belongs to the session (see [`SessionKey`]).
    transport: Arc<ClientTransport>,
    /// The resolved data-plane knobs for this service.
    data: DataOpts,
    /// Data channels opened before a visitor arrives. A UDP service's
    /// `udp_workers` (its worker set, default 2) are opened as soon as the
    /// registration is accepted — the server shards distinct visitors across
    /// them. A TCP service opens none: one channel per visitor, on demand.
    channels: usize,
    /// What this client's transparent device can take. `None` for every
    /// forwarding service.
    transparent_capabilities: Option<crate::protocol::TransparentCapabilities>,
    /// Local-backend failure counters for `/status`, shared with the data
    /// channels that forward to the backend and are the tasks that see a dead
    /// one.
    health: Arc<crate::status::ServiceHealth>,
}

impl ServiceSlot {
    /// The wire form of this service's registration. Its identity is the
    /// Noise-authenticated session that carries it.
    fn registration(&self) -> Result<SessionRegistration> {
        let bind_addr: SocketAddr = self.service.remote_bind_addr.parse().map_err(|_| {
            anyhow!(
                "service {}: invalid `remote_bind_addr`: {:?}",
                self.service.name,
                self.service.remote_bind_addr
            )
        })?;
        Ok(SessionRegistration {
            service_id: self.id,
            reg: ServiceRegistration {
                name: self.service.name.clone(),
                service_type: self.service.service_type,
                bind_addr,
                // The carrier this profile will **try first**: its `carrier`
                // preference, the build default when unset, or a forced
                // carrier. The server opens the listener that needs opening
                // and validates nothing further: a channel that arrives on the
                // other carrier is served exactly the same, which is what lets
                // the fallback work without a second registration.
                carrier: {
                    #[cfg(feature = "multiplex")]
                    {
                        registration_carrier(&self.service)
                    }
                    #[cfg(not(feature = "multiplex"))]
                    {
                        protocol::Carrier::Tcp
                    }
                },
                udp_buffer_size: self
                    .service
                    .udp_buffer_size
                    .unwrap_or_else(|| u16::try_from(DEFAULT_UDP_BUFFER_SIZE).unwrap_or(u16::MAX)),
                max_udp_workers: match self.service.service_type {
                    ServiceType::Udp => self
                        .service
                        .max_udp_workers
                        .unwrap_or(DEFAULT_MAX_UDP_WORKERS),
                    ServiceType::Tcp | ServiceType::Transparent => 0,
                },
                transparent_capabilities: self.transparent_capabilities,
            },
        })
    }
}

/// The carrier a service's first registration advertises to its server.
#[cfg(feature = "multiplex")]
fn registration_carrier(service: &ClientServiceConfig) -> protocol::Carrier {
    protocol::Carrier::from_data_carrier(initial_carrier(service.effective_carrier()))
}

/// What the client's other code asks a session to do.
enum SessionRequest {
    /// Register (or re-register) a service on this session.
    Register(Box<ServiceSlot>),
    /// Drop a service: the server releases its public endpoint while the
    /// session keeps serving its siblings.
    Deregister(ServiceId),
    /// Rebuild one service's data plane: deregister it and register it again.
    ///
    /// The claim's own replacement path cannot always recover it — a carrier that
    /// was blocked for a while leaves lanes that join and carry nothing, which
    /// eleven fixes on the lane path each moved rather than ended (`HANDOFF.md`
    /// §4 I). A **rebuild** puts the claim through the path that is healthy in
    /// every run's first seconds: deregister (which forgets the claim, its lanes
    /// and its hub members on both ends) and register again (which opens the
    /// member set the client just asked for). One visible reconnect per claim per
    /// block, which is what every peer in the record already does.
    #[cfg(mh_l3_client)]
    Restart(ServiceId),
    /// Ask the peer to stop using one of a claim's lanes, or to take it back.
    ///
    /// The allocator decides (it is the only thing that reads the evidence) but
    /// does not own the writer, so the ask travels through the same channel a
    /// registration does.
    #[cfg(mh_l3_client)]
    DrainLane {
        service: ServiceId,
        lane: [u8; 4],
        cancel: bool,
    },
}

/// What every tunnel of this process has carried so far, as
/// `(delivered, written)` pairs in pool order.
///
/// **Delivered** is read out of the tunnel; **written** is handed into it. This
/// is the L4 quality signal: a carrier that is slow shows up as a low
/// per-tunnel rate, and backpressure makes both ends observe the same rate — so
/// the deciding end can measure it here, with no peer report. (L3 could not:
/// there the *loss* is on the peer's offering side, which this end never sees.)
///
/// The counters live in each tunnel's own
/// [`TunnelCounters`](crate::transport::multiplex::TunnelCounters) — two
/// relaxed adds per IO poll, no lock — and the pool snapshot carries them, so
/// this reads the same registry every pool is already in. The predecessor was
/// a process-wide `Mutex<HashMap>` the *same* IO poll took on every read and
/// write, which serialized every multiplexed byte behind one lock whether or
/// not anyone had asked for the diagnostic.
///
/// Cumulative for a tunnel's life: a policy compares *windows*, so it takes
/// two snapshots and differences them, exactly as the lane policy does.
#[cfg(feature = "multiplex")]
pub(crate) fn tunnel_bytes() -> Vec<(u64, u64)> {
    crate::transport::multiplex::live_pools()
        .into_iter()
        .flat_map(|pool| pool.bytes)
        .collect()
}

/// Print each tunnel's cumulative bytes once a second, while
/// `MOLEHILL_TUNNEL_STATS` is set.
///
/// The instrument has to be readable in a run to be worth having: it exists to
/// answer one question the L4 work is falsifiable on — **do tunnels on different
/// carriers carry materially different rates?** — which is the same shape the
/// lane counters had (S1 measured before S2 decided).
#[cfg(feature = "multiplex")]
fn spawn_tunnel_stats() {
    if std::env::var_os("MOLEHILL_TUNNEL_STATS").is_none() {
        return;
    }
    std::thread::spawn(|| {
        loop {
            std::thread::sleep(std::time::Duration::from_secs(1));
            let mut counts = tunnel_bytes();
            if counts.is_empty() {
                continue;
            }
            // Pool order, numbered: the line has no tunnel ids (they live in
            // the pool-stats line beside it), but the position is stable
            // between lines of the same run, so a reader can difference two.
            let line: Vec<String> = counts
                .drain(..)
                .enumerate()
                .map(|(i, (delivered, written))| format!("{i}:{delivered}/{written}"))
                .collect();
            tracing::info!(
                "tunnel-stats: delivered/written bytes per tunnel {}",
                line.join(" ")
            );
        }
    });
}

/// One lane's cumulative counters as of the previous tick.
///
/// `(peer offered, peer refused, this end injected)`: the peer's two are what its
/// report carries, and the third is this end's own view of the same lane. A
/// window is the difference between two of these.
#[cfg(mh_l3_client)]
type LaneSample = (u64, u64, u64);

/// What the server said about the drains this client asked for, by lane.
///
/// The dialer cannot see the flows the peer placed on a lane, so its own
/// emptiness is only half the question; this is the other half, and a lane is
/// only retired once it says [`crate::protocol::LANE_DRAIN_READY`].
#[cfg(mh_l3_client)]
#[derive(Debug, Default)]
struct LaneDrainState {
    states: std::sync::Mutex<HashMap<(ServiceId, LaneId), u8>>,
}

#[cfg(mh_l3_client)]
impl LaneDrainState {
    fn set(&self, service: ServiceId, lane: LaneId, state: u8) {
        if let Ok(mut states) = self.states.lock() {
            states.insert((service, lane), state);
        }
    }

    fn take(&self, service: ServiceId, lane: LaneId) -> Option<u8> {
        self.states
            .lock()
            .ok()
            .and_then(|mut states| states.remove(&(service, lane)))
    }
}

/// The identity of one control session: the endpoint it dials and the KK pair
/// it authenticates with.
///
/// Two services share a session exactly when both match, so the normal
/// case — every service of a client on one endpoint with the client-wide pair
/// and Noise identity — is a single control connection for the whole client
/// (D1). A service whose profile changes the KK pair keeps a connection of its
/// own: one connection cannot carry two Noise identities.
#[derive(Debug, Clone, PartialEq, Eq)]
struct SessionKey {
    /// The server profile's control endpoint.
    addr: String,
    /// The effective KK pair of the service's server profile. The control
    /// channel is always Noise, so the pair — not a transport type — is what
    /// distinguishes one session from another.
    noise: NoiseConfig,
}

/// A live session, as the client's other code sees it.
struct SessionEntry {
    key: SessionKey,
    handle: ClientSessionHandle,
    /// Source of the service ids handed out on this session.
    next_id: u32,
    /// The status task's window on this session, and the stable id the report
    /// lists it under.
    status_id: u64,
    ask_tx: mpsc::UnboundedSender<crate::status::SessionAsk>,
    /// Shared with the session task, so the status answer can state why a
    /// session is not answering even while it is between attempts.
    health: crate::status::SessionHealth,
}

/// Where one service was placed, so hot reload can deregister it.
struct ServiceLocation {
    session: SessionKey,
    id: ServiceId,
}

// Holds the state of a client
struct Client {
    config: ClientConfig,
    /// One session per `(endpoint, transport)`.
    sessions: Vec<SessionEntry>,
    /// Every service this client runs, by name.
    services: HashMap<String, ServiceLocation>,
    /// The status API's live session table: one entry per session, updated as
    /// sessions are created and reaped. A watch rather than a snapshot cloned
    /// into the listener at startup, so a session added by hot reload is
    /// visible and two sessions on one endpoint no longer shadow each other.
    status_sessions: tokio::sync::watch::Sender<Vec<crate::status::StatusSession>>,
    next_status_session_id: u64,
    /// The configured half of the status answer, kept current across hot
    /// reloads. The listener clones a receiver per request; a receiver that
    /// subscribes after a reload still sees the latest list.
    status_configured: tokio::sync::watch::Sender<Vec<crate::status::ConfiguredService>>,
    /// The configured server profiles, including disabled and unused ones.
    status_profiles: tokio::sync::watch::Sender<Vec<crate::status::ConfiguredProfile>>,
}

/// The order the client's services start in: by name.
///
/// A session's `retry_backoff_max` is decided by the service that starts it
/// (one session, one reconnect loop), so the order has to be a property of the
/// file. The hash map's own iteration order is not: two services on one
/// endpoint with different caps gave the session a different cap from one run
/// to the next.
fn startup_order(services: &HashMap<String, ClientServiceConfig>) -> Vec<ClientServiceConfig> {
    let mut ordered: Vec<ClientServiceConfig> = services.values().cloned().collect();
    ordered.sort_by(|a, b| a.name.cmp(&b.name));
    ordered
}

/// The status answer's spelling of a profile's carrier preference.
fn carrier_preference_name(preference: CarrierPreference) -> &'static str {
    match preference {
        CarrierPreference::Auto => "auto",
        CarrierPreference::Mhd => "mhd",
        CarrierPreference::Tcp => "tcp",
    }
}

impl Client {
    // Create a Client from `[client]` config block. The transport is
    // resolved per service (see `ClientTransport`), so there is nothing
    // to build here.
    fn from(config: ClientConfig) -> Client {
        let (status_configured, _) = tokio::sync::watch::channel(Vec::new());
        let (status_profiles, _) = tokio::sync::watch::channel(Vec::new());
        let (status_sessions, _) = tokio::sync::watch::channel(Vec::new());
        Client {
            config,
            sessions: Vec::new(),
            services: HashMap::new(),
            status_sessions,
            next_status_session_id: 0,
            status_configured,
            status_profiles,
        }
    }

    /// Keep the status listener's configured half aligned with the live service
    /// table. Called after startup and after every hot-reload add or delete;
    /// the watch retains the latest list for a listener that subscribes later.
    fn sync_status_configured(&self) {
        let configured: Vec<crate::status::ConfiguredService> = self
            .config
            .services
            .values()
            .map(|service| {
                let data_transport = if service.data_enabled() {
                    "noise"
                } else {
                    "plain"
                };
                crate::status::ConfiguredService {
                    name: service.name.clone(),
                    kind: crate::status::kind_name(service.service_type),
                    enabled: service.is_enabled(),
                    profile_enabled: service.profile().enabled,
                    profile: service.profile().name.clone(),
                    session: service.control_endpoint().to_owned(),
                    data_transport,
                    remote_addr: service.remote_bind_addr.clone(),
                    local_addr: service.local_addr.clone(),
                    lanes: (service.service_type == ServiceType::Transparent)
                        .then_some(service.transparent_lanes),
                }
            })
            .collect();
        self.status_configured.send_replace(configured);
        self.sync_status_profiles();
        self.sync_status_sessions();
    }

    /// Publish every configured server profile to the status listener,
    /// including disabled and unused ones. A profile's live session is the
    /// session its enabled services use; the status report resolves that join.
    fn sync_status_profiles(&self) {
        let mut names: Vec<&String> = self.config.servers.keys().collect();
        names.sort();
        let profiles: Vec<crate::status::ConfiguredProfile> = names
            .into_iter()
            .filter_map(|name| {
                let raw = self.config.servers.get(name)?;
                let resolved = self
                    .config
                    .services
                    .values()
                    .find(|service| service.profile().name == *name)
                    .map(ClientServiceConfig::profile);
                let (enabled, control_addr, data_addr, carrier, data_enable) =
                    if let Some(profile) = resolved {
                        (
                            profile.enabled,
                            profile.control_addr.clone(),
                            profile.data_addr.clone(),
                            profile.carrier,
                            profile.data_enable,
                        )
                    } else {
                        let data_addr = raw
                            .data_addr
                            .clone()
                            .filter(|addr| !addr.is_empty())
                            .unwrap_or_else(|| raw.control_addr.clone());
                        (
                            raw.enabled.unwrap_or(true),
                            raw.control_addr.clone(),
                            data_addr,
                            raw.carrier,
                            raw.noise.data_enable.unwrap_or(true),
                        )
                    };
                #[cfg(feature = "multiplex")]
                let tunnels = match resolved {
                    Some(profile) => u16::try_from(profile.tunnels).ok(),
                    None => Some(
                        raw.tunnels
                            .unwrap_or(crate::common::constants::DEFAULT_MUX_TUNNELS)
                            .clamp(1, crate::common::constants::MAX_MUX_TUNNELS_CAP),
                    ),
                };
                #[cfg(not(feature = "multiplex"))]
                let tunnels = None;
                Some(crate::status::ConfiguredProfile {
                    name: (*name).clone(),
                    enabled,
                    identity: raw.identity.clone(),
                    control_addr,
                    data_addr,
                    carrier: carrier_preference_name(carrier),
                    tunnels,
                    data_enable,
                })
            })
            .collect();
        self.status_profiles.send_replace(profiles);
    }

    /// Publish the live session table to the status listener: one entry per
    /// session, including sessions added or removed by hot reload.
    fn sync_status_sessions(&self) {
        let sessions: Vec<crate::status::StatusSession> = self
            .sessions
            .iter()
            .map(|entry| {
                let mut profiles: Vec<String> = self
                    .services
                    .iter()
                    .filter(|(_, location)| location.session == entry.key)
                    .filter_map(|(name, _)| self.config.services.get(name))
                    .map(|service| service.profile().name.clone())
                    .collect();
                profiles.sort();
                profiles.dedup();
                crate::status::StatusSession {
                    id: entry.status_id,
                    endpoint: entry.key.addr.clone(),
                    profiles,
                    ask: entry.ask_tx.clone(),
                    health: entry.health.clone(),
                }
            })
            .collect();
        self.status_sessions.send_replace(sessions);
    }

    // The entrypoint of Client
    async fn run(
        &mut self,
        mut shutdown_rx: broadcast::Receiver<bool>,
        mut update_rx: mpsc::Receiver<ConfigChange>,
    ) -> Result<()> {
        // Every service dials its endpoint on a session the client shares with
        // the others; the session reconnects and re-registers on its own.
        for config in startup_order(&self.config.services) {
            if !config.is_enabled() {
                continue;
            }
            self.add_service(config)?;
        }

        self.sync_status_configured();

        // The optional status API: one read-only listener the sessions answer.
        // Off unless `[client.status]` exists. The listener is bound **here**,
        // before the task is spawned, so a bind failure fails startup: a
        // `/status` flag cannot report a listener that never bound, and a
        // process that keeps running without its configured metrics endpoint
        // looks healthy to an orchestrator.
        let status_task = match self.config.status.clone() {
            Some(status) => {
                let listener = crate::status::bind(&status).await?;
                let sessions = self.status_sessions.subscribe();
                let shutdown = shutdown_rx.resubscribe();
                let configured = self.status_configured.subscribe();
                let profiles = self.status_profiles.subscribe();
                Some(tokio::spawn(async move {
                    if let Err(e) = crate::status::run(
                        status, listener, shutdown, sessions, configured, profiles,
                    )
                    .await
                    {
                        error!("status API stopped: {e:#}");
                    }
                }))
            }
            None => None,
        };

        // Wait for the shutdown signal
        loop {
            tokio::select! {
                val = shutdown_rx.recv() => {
                    match val {
                        Ok(_) => {}
                        Err(err) => {
                            error!("Unable to listen for shutdown signal: {}", err);
                        }
                    }
                    break;
                },
                e = update_rx.recv() => {
                    if let Some(e) = e {
                        #[cfg(feature = "hot-reload")]
                        self.handle_hot_reload(e);
                        // Without the `notify` feature the config never
                        // changes at runtime; nothing can arrive here.
                        #[cfg(not(feature = "hot-reload"))]
                        warn!("Ignored {e:?} since running as a client");
                    }
                }
            }
        }

        // Shutdown every session: dropping the control connection releases all
        // of that endpoint's public ports on the server.
        for entry in self.sessions.drain(..) {
            entry.handle.shutdown();
        }

        // The status task ends on its own (its select carries the same
        // shutdown signal); keep the handle so the join is not silently
        // detached work at exit.
        if let Some(task) = status_task {
            let _ = task.await;
        }

        Ok(())
    }

    /// The endpoint and wire stack one service dials.
    fn session_key(cfg: &ClientServiceConfig) -> SessionKey {
        SessionKey {
            addr: cfg.control_endpoint().to_owned(),
            noise: ClientTransport::noise_keys(cfg),
        }
    }

    /// Start one service: place it on the session that owns its endpoint.
    ///
    /// A service that already runs is re-registered: on the same session it
    /// keeps its id and the server takes the previous endpoint over, on
    /// another endpoint the old registration is dropped first so its public
    /// port is released.
    fn add_service(&mut self, cfg: ClientServiceConfig) -> Result<()> {
        if !cfg.is_enabled() {
            return Ok(());
        }
        let name = cfg.name.clone();
        let key = Self::session_key(&cfg);
        // Two stacks per service: the session's control channel always speaks
        // KK, while its data channels follow the service's effective
        // `data_enable`. They share the pair, never the type.
        let control_transport = Arc::new(ClientTransport::from_config(
            &ClientTransport::control_config(&cfg),
        )?);
        let transport = Arc::new(ClientTransport::from_config(
            &ClientTransport::data_config(&cfg),
        )?);
        let data = DataOpts::for_service(&cfg);
        // The client opens its configured channels itself: a v4 registration
        // asks the server for none. A UDP service starts one worker — its
        // sharding targets are streams inside the pool, so the pool's width
        // does not have to cover them — and the server asks for more up to
        // `max_udp_workers`; TCP opens none, because the server asks for one
        // channel per visitor; a transparent service opens its **lanes** — one
        // carrier connection per lane, from the carrier's budget — and keeps
        // them, because the claim's inner flows are spread across them and the
        // server asks for a replacement for each lane that ends.
        let channels = match cfg.service_type {
            ServiceType::Tcp => 0,
            // UDP starts one worker; the server asks for another when its
            // queue/affinity state needs one, up to max_udp_workers.
            ServiceType::Udp => 1,
            ServiceType::Transparent => cfg.lanes(),
        };
        // The cap belongs to the session (one reconnect loop), so the service
        // that starts it decides: its own key, else the client-wide one, else
        // the adaptive default (resolved per failure inside the session). At
        // startup that is the first service by name that dials the endpoint
        // (see [`startup_order`]); a service added by hot reload decides only
        // the session it creates.
        let retry_backoff_max = cfg.effective_retry_backoff_max();
        let heartbeat_timeout = cfg.effective_heartbeat_timeout();
        let carrier_preference = cfg.effective_carrier();

        // A transparent service's prerequisites are the operator's to satisfy
        // and this process's to verify: on Linux it must already own the
        // address it claims and the kernel must accept injected packets; on
        // macOS the daemon creates the utun and assigns the claimed address. The
        // same call reports what the device can take, which is what the
        // registration declares to the server.
        let transparent_capabilities = if cfg.service_type == ServiceType::Transparent {
            Some(check_transparent_client(&cfg)?)
        } else {
            None
        };

        let previous = self.services.remove(&name);
        if let Some(loc) = &previous
            && loc.session != key
        {
            // The service moved to another server: its public endpoint on the
            // old one has to go.
            if let Some(old) = self.sessions.iter().find(|s| s.key == loc.session) {
                old.handle.deregister(loc.id);
            }
        }

        let idx = self.session_index(
            key.clone(),
            control_transport,
            retry_backoff_max,
            heartbeat_timeout,
            carrier_preference,
        );
        let entry = &mut self.sessions[idx];
        let id = match &previous {
            Some(loc) if loc.session == key => loc.id,
            _ => {
                let id = ServiceId::new(entry.next_id);
                entry.next_id += 1;
                id
            }
        };
        info!("Starting service {name}");
        entry.handle.register(Box::new(ServiceSlot {
            id,
            service: cfg,
            transport,
            data,
            channels,
            transparent_capabilities,
            health: Arc::new(crate::status::ServiceHealth::new()),
        }));
        self.services
            .insert(name, ServiceLocation { session: key, id });
        // A service that moved away may have left its old session empty.
        self.reap_idle_sessions();
        Ok(())
    }

    /// Stop every session no service dials any more.
    ///
    /// A session outlives its services by design (its siblings use it), but a
    /// service that hot-reloads to another endpoint, or is deleted, must not
    /// leave an authenticated connection — and its server-side registrations —
    /// behind for the client's whole lifetime.
    fn reap_idle_sessions(&mut self) {
        let live: Vec<SessionKey> = self.services.values().map(|l| l.session.clone()).collect();
        let before = self.sessions.len();
        let mut i = 0;
        while i < self.sessions.len() {
            if live.contains(&self.sessions[i].key) {
                i += 1;
                continue;
            }
            let entry = self.sessions.remove(i);
            debug!(
                "Session {} carries no services any more, stopping it",
                entry.key.addr
            );
            entry.handle.shutdown();
        }
        if self.sessions.len() != before {
            self.sync_status_sessions();
        }
    }

    /// The index of the session that owns `key`, starting it on first use.
    fn session_index(
        &mut self,
        key: SessionKey,
        transport: Arc<ClientTransport>,
        retry_backoff_max: Option<u64>,
        heartbeat_timeout: Option<u64>,
        carrier_preference: CarrierPreference,
    ) -> usize {
        if let Some(i) = self.sessions.iter().position(|s| s.key == key) {
            return i;
        }
        #[cfg(not(any(feature = "multiplex", mh_l3_client)))]
        let _ = carrier_preference;
        let (req_tx, req_rx) = mpsc::unbounded_channel();
        let (ask_tx, ask_rx) = mpsc::unbounded_channel::<crate::status::SessionAsk>();
        let (shutdown_tx, shutdown_rx) = oneshot::channel();
        #[cfg(feature = "multiplex")]
        let (refuse_tx, refuse_rx) = mpsc::unbounded_channel::<SessionCmd>();
        #[cfg(not(feature = "multiplex"))]
        let (_refuse_tx, refuse_rx) = mpsc::unbounded_channel::<SessionCmd>();
        let health = crate::status::SessionHealth::new();
        let session = ClientSession {
            remote_addr: key.addr.clone(),
            transport,
            default_heartbeat_timeout: heartbeat_timeout,
            #[cfg(any(feature = "multiplex", mh_l3_client))]
            carrier_preference,
            req_rx,
            ask_rx,
            health: health.clone(),
            shutdown_rx,
            services: HashMap::new(),
            pending_drops: Vec::new(),
            rebuilt_at: std::sync::Mutex::new(HashMap::new()),
            #[cfg(feature = "multiplex")]
            refuse_tx: refuse_tx.clone(),
            refuse_rx,
            #[cfg(feature = "multiplex")]
            pools: HashMap::new(),
            #[cfg(feature = "multiplex")]
            pins: Arc::new(crate::transport::multiplex::PinRegistry::new()),
            #[cfg(mh_l3_client)]
            lane_pool: None,
            #[cfg(mh_l3_client)]
            req_tx: req_tx.clone(),
            #[cfg(mh_l3_client)]
            lane_drains: Arc::new(LaneDrainState::default()),
            #[cfg(any(feature = "multiplex", mh_l3_client))]
            carriers: HashMap::new(),
        };
        tokio::spawn(
            async move {
                session.drive(retry_backoff_max).await;
            }
            .instrument(Span::current()),
        );
        let status_id = self.next_status_session_id;
        self.next_status_session_id = self.next_status_session_id.wrapping_add(1);
        self.sessions.push(SessionEntry {
            key,
            handle: ClientSessionHandle {
                req_tx,
                shutdown_tx,
            },
            next_id: 0,
            status_id,
            ask_tx,
            health,
        });
        // The status task asks every live session for its view; a session
        // that never answers (reconnecting) is a gap in one report, not an
        // error.
        self.sync_status_sessions();
        self.sessions.len() - 1
    }

    /// Apply one client-service config change (add or remove a service).
    #[cfg(feature = "hot-reload")]
    fn handle_hot_reload(&mut self, e: ConfigChange) {
        match e {
            ConfigChange::ClientChange(client_change) => match *client_change {
                ClientServiceChange::Add(cfg) => {
                    let name = cfg.name.clone();
                    self.config.services.insert(name.clone(), (*cfg).clone());
                    if cfg.is_enabled() {
                        if let Err(e) = self.add_service(*cfg) {
                            warn!("Failed to start service {name}: {e:#}");
                        }
                    } else if let Some(loc) = self.services.remove(&name) {
                        if let Some(session) =
                            self.sessions.iter().find(|entry| entry.key == loc.session)
                        {
                            session.handle.deregister(loc.id);
                        }
                        self.reap_idle_sessions();
                    }
                }
                ClientServiceChange::Delete(s) => {
                    self.config.services.remove(&s);
                    // Deregister from the session that owns the service: the
                    // server releases its public port, the session and the
                    // siblings carry on.
                    if let Some(loc) = self.services.remove(&s)
                        && let Some(session) = self.sessions.iter().find(|e| e.key == loc.session)
                    {
                        session.handle.deregister(loc.id);
                    }
                    self.reap_idle_sessions();
                }
            },
            ignored @ ConfigChange::General(_) => {
                warn!("Ignored {ignored:?} since running as a client");
            }
        }
        self.sync_status_configured();
    }
}

struct RunDataChannelArgs {
    /// The nonce the server issued for the control session: a data channel
    /// authenticates by presenting this session credential.
    session_nonce: Nonce,
    /// Where a failed open reports its group, so the server's gather can fail the
    /// attempt at once instead of waiting out its budget (§4.460).
    ///
    /// Only the multiplexed path opens channels, so a build without it has no
    /// reader for this sender.
    #[cfg(feature = "multiplex")]
    refuse_tx: mpsc::UnboundedSender<SessionCmd>,
    /// The service this channel is for. Every v4 channel announces it with the
    /// four-byte prologue before the server's forwarding command arrives.
    service_id: ServiceId,
    remote_addr: AddrMaybeCached,
    connector: Arc<ClientTransport>,
    /// The carrier decision for this service's data endpoint, shared with every
    /// other channel that dials it: a **direct** channel asks it which carrier
    /// to use, and reports back what happened (the multiplex path makes the same
    /// decision once, when it establishes its pool).
    #[cfg(any(feature = "multiplex", mh_l3_client))]
    carrier: Arc<CarrierChoice>,
    socket_opts: SocketOpts,
    service: ClientServiceConfig,
    /// The service's local-backend failure counters, shared with the session's
    /// `/status` view. Every data channel of the service holds this same cell.
    health: Arc<crate::status::ServiceHealth>,
    /// Mints this service session's data-channel ids: the key the UDP pin
    /// accounting uses to name the tunnel a peer's route ends on.
    #[cfg(feature = "multiplex")]
    channels: std::sync::atomic::AtomicU64,
    /// Shared UDP hub for the service; `Some` iff this is a UDP service.
    udp: Option<Arc<UdpHub>>,
    /// The service's Noise keys, when its control transport is `noise`: a mhd
    /// data channel carries the same record stream a TCP one does, so it is
    /// wrapped under exactly the same rule.
    #[cfg(all(feature = "multiplex", feature = "mhd", feature = "noise"))]
    noise: Option<NoiseConfig>,
    /// Stripe-group registry of the service session: stripes of one
    /// visitor connection arrive as independent data channels and park
    /// here until the group is complete (see [`crate::stripe`]).
    stripes: Arc<crate::stripe::StripeGroups<ClientDataChannel>>,
    /// Placement state of this service's stripe groups, by group id (D24).
    #[cfg(feature = "multiplex")]
    stripe_placements: StripePlacements,
    /// Mints the *lane* ids this service's transparent claims dial.
    ///
    /// A lane is one physical carrier connection, and it is the unit a carrier
    /// can be compared per — not the hub slot it happens to hold (a slot is
    /// reused by whatever takes it next). The id is named in the lane's
    /// prologue so the server knows which connection it is reading, which is
    /// what will let it report what it received from a lane the client has
    /// already retired.
    #[cfg(mh_l3_client)]
    lane_ids: std::sync::atomic::AtomicU32,
}

#[cfg(mh_l3_client)]
impl RunDataChannelArgs {
    /// The next lane id: unique per service session, and never reused inside
    /// one (a retired lane's id must not be read as its replacement's).
    fn next_lane_id(&self) -> u32 {
        self.lane_ids
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    }
}

/// What the server's `CreateDataChannelForStripe` said about one data channel:
/// which group it belongs to and how many stripes the group has.
///
/// The stripe *index* is deliberately not kept. The gather labels a channel
/// when it arrives (`StartForwardStripedTcp`), so the index a request carries
/// is the slot the sender expects, not a fact about this channel — and the
/// client's placement needs only the group and its K.
#[cfg(feature = "multiplex")]
#[derive(Clone, Copy)]
struct StripeOpen {
    /// The wire's four big-endian group bytes, read back as the `u32` the
    /// server's own group counter and the stripe commands use.
    group: u32,
    /// The group's stripe count, from the request.
    count: u8,
}

/// Placeholder so the open path keeps one shape without the `multiplex`
/// feature: there is no pool for a group's identity to steer, and the request
/// simply opens the channel it asks for.
#[cfg(not(feature = "multiplex"))]
type StripeOpen = ();

/// The client-side bound on tracked stripe groups per service.
///
/// A group's entry lives only while its stripes are being placed (it is dropped
/// as soon as the last one is), so the ordinary case is one entry per *live*
/// gather. The bound is a leak guard for the abnormal one: a gather that dies
/// server-side never places its last stripe, and a service may serve striped
/// visitors for the whole session.
#[cfg(feature = "multiplex")]
const MAX_TRACKED_STRIPE_GROUPS: usize = 64;

/// The placement state of one service's stripe groups (D24 structural).
///
/// Whether the client keeps local connections across a carrier move.
///
/// The same switch the server reads: on by default, off when
/// `MOLEHILL_STREAM_MIGRATION=0` is set on **both** ends. Both ends have to agree,
/// and one variable is what makes an operator's answer true of both.
fn stream_migration_enabled() -> bool {
    crate::stripe::stream_migration_enabled()
}

/// A local connection a carrier move left behind: the backend socket the group was
/// forwarding to, kept so the server's next pairing of the same visitor continues
/// on it instead of opening a second one.
///
/// Its two halves arrive at different times, and the difference is the fix for the
/// truncation in `HANDOFF-archive.md` §4.558: the read half is free the moment the group's
/// send direction ends, while the write half is still owed to a receive direction
/// whose last write is parked on the far side's backpressure. Waiting for the two
/// together deadlocked any request/response service — the backend answers only
/// what it has read, and it reads only once its answers are taken — so the
/// continuation is parked as soon as the read half is here and the write half
/// follows as [`ClientDest::Owed`].
struct Continuation {
    /// The backend connection's read half: the group's source until it ended.
    read: tokio::net::tcp::OwnedReadHalf,
    /// The backend connection's write half, or the promise of it.
    dest: ClientDest,
}

/// A forwarded group's destination side: the backend connection's write half, or
/// the promise of it from the group this connection is moving away from.
///
/// A move hands the write half over only after the old group's receive direction
/// has finished writing into it, and that write can only finish once someone
/// reads the other direction of the same connection. The re-paired group is
/// therefore started on the read half alone and waits here for the write half,
/// because its own reading is what lets the old group finish (see
/// [`Continuation`]). The wait is bounded by the group's idle watchdog: an old
/// end that never drains is aborted after `FORWARD_IDLE_TIMEOUT`, which drops the
/// promise and fails the write below rather than hanging the visitor silently.
enum ClientDest {
    Here(tokio::net::tcp::OwnedWriteHalf),
    /// Boxed because the promise resolves to another `ClientDest`: a connection
    /// that moved twice has a chain of two, and the chain is walked by the poll
    /// below rather than by a type that cannot be sized.
    Owed(Box<tokio::sync::oneshot::Receiver<ClientDest>>),
}

impl AsyncWrite for ClientDest {
    fn poll_write(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<io::Result<usize>> {
        let this = self.get_mut();
        loop {
            let owed = match this {
                ClientDest::Here(half) => return std::pin::Pin::new(half).poll_write(cx, buf),
                ClientDest::Owed(owed) => owed,
            };
            match std::pin::Pin::new(&mut **owed).poll(cx) {
                std::task::Poll::Pending => return std::task::Poll::Pending,
                std::task::Poll::Ready(Ok(dest)) => *this = dest,
                std::task::Poll::Ready(Err(_)) => {
                    return std::task::Poll::Ready(Err(closed_before_it_arrived()));
                }
            }
        }
    }

    fn poll_flush(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<io::Result<()>> {
        let this = self.get_mut();
        loop {
            let owed = match this {
                ClientDest::Here(half) => return std::pin::Pin::new(half).poll_flush(cx),
                ClientDest::Owed(owed) => owed,
            };
            match std::pin::Pin::new(&mut **owed).poll(cx) {
                std::task::Poll::Pending => return std::task::Poll::Pending,
                std::task::Poll::Ready(Ok(dest)) => *this = dest,
                std::task::Poll::Ready(Err(_)) => {
                    return std::task::Poll::Ready(Err(closed_before_it_arrived()));
                }
            }
        }
    }

    fn poll_shutdown(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<io::Result<()>> {
        match self.get_mut() {
            ClientDest::Here(half) => std::pin::Pin::new(half).poll_shutdown(cx),
            // Nothing was written through a half this end never held: there is no
            // stream here to half-close, and the end that holds it decides.
            ClientDest::Owed(_) => std::task::Poll::Ready(std::result::Result::Ok(())),
        }
    }
}

/// The write half a move promised never arrived: the connection did not continue,
/// so a write on it cannot be pretended into succeeding.
fn closed_before_it_arrived() -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::BrokenPipe,
        "the connection a carrier move was carrying did not come back",
    )
}

static CONTINUATIONS: std::sync::Mutex<Vec<(u32, String, std::time::Instant, Continuation)>> =
    std::sync::Mutex::new(Vec::new());

/// How long an unclaimed continuation is kept, and how many are kept.
///
/// **This is a leak guard, never a budget for a move.** The end that asks for the
/// move waits for its own receive direction to drain before it pairs again, and
/// that wait is deliberately unbounded (`pair_striped_group`: dropping the socket
/// on a slow drain truncates the visitor). A TTL shorter than a drain turns that
/// patience into a truncated transfer: the continuation is gone when the re-pair
/// looks for it, the re-pair dials a *second* backend connection, and the reply
/// still queued on the first is lost. Measured — CI, `feature powerset` leg,
/// 2026-12-13: `striped_data_channels_under_a_stalled_reader` read 3 930 112 of
/// 8 388 608 bytes, `carrier moves: 1`, `continuation lookup found=false` for a
/// group whose socket had been parked 12 s earlier under a 5 s TTL. A minute is
/// three orders of magnitude above the teardown this actually has to cover, and
/// [`MAX_CONTINUATIONS`] is what bounds the table, not the clock.
const CONTINUATION_TTL: std::time::Duration = std::time::Duration::from_secs(60);
const MAX_CONTINUATIONS: usize = 64;

/// How long a completed group waits for the connection its move left behind.
///
/// The server pairs again as soon as its own group has drained, so the wait only
/// has to cover this end's teardown of the old one — milliseconds on any path.
const CONTINUATION_WAIT: std::time::Duration = std::time::Duration::from_millis(2000);

/// The path's re-send share above which a move is refused, in percent.
///
/// The threshold is the measured trade, not a guess: the cell this capability
/// regressed on (`loss1`, one percent of loss) reads above one percent of
/// re-sent datagrams, while every clean cell reads a fraction of a percent. A
/// move buys throughput only in the second case, and the kernel carrier's TCP
/// loses more under loss than the datagram carrier's ARQ does.
#[cfg(feature = "multiplex")]
const MOVE_MAX_PATH_RESENT_PCT: f64 = 1.0;

/// How many megabytes the server's own move offer proves a service carried.
///
/// It offers only after one connection passed the server's bulk threshold
/// (`MIGRATION_BULK_BYTES`, four megabytes), so four is not a guess: it is the
/// evidence the offer is made of, recorded against the service's class so the
/// pool grows the carrier that connection earned while the offer is still live.
#[cfg(feature = "multiplex")]
const MOVE_PROOF_UNITS: u64 = 4;

/// Group ids this end has already paired once. A *first* pairing has no
/// continuation and never will, so it must not wait for one: waiting there delays
/// every ordinary visitor by the whole budget (measured: raising it to two seconds
/// made the exposed service fail to come up inside fifteen).
/// One running group's controls: the stop its send direction watches, and the
/// flag that keeps its socket from being half-closed (see
/// [`crate::stripe::GroupControl::hand_back`]).
struct RunningGroup {
    stop: tokio::sync::watch::Sender<bool>,
    hand_back: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

/// Groups this process is currently forwarding, so a prepare-to-move can stop
/// the right one. Keyed by the group id the server named.
///
/// A map, not a vector: every visitor's group registers when it starts and
/// unregisters when it ends, so a linear scan here made opening and closing a
/// connection O(active visitors) under one process-wide lock — the cost that
/// grows quadratically under connection churn. The ids are the lookup key; the
/// old vector only existed to carry them.
static RUNNING_GROUPS: std::sync::LazyLock<std::sync::Mutex<HashMap<u32, RunningGroup>>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(HashMap::new()));

/// Record a running group's stop handle.
fn register_running_group(
    group: u32,
    stop: tokio::sync::watch::Sender<bool>,
    hand_back: std::sync::Arc<std::sync::atomic::AtomicBool>,
) {
    let mut running = RUNNING_GROUPS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    running.insert(group, RunningGroup { stop, hand_back });
}

/// Forget a group that has ended.
fn unregister_running_group(group: u32) {
    let mut running = RUNNING_GROUPS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    running.remove(&group);
}

/// Groups a prepare-to-move has been accepted for.
///
/// The distinction a re-pair turns on: a group the server asked to move has a
/// connection this end is trying to park, so a re-pair that finds nothing to
/// continue must fail rather than dial a second one; a group the server merely
/// re-gathered (its attempt broke, `pair_striped_group`'s retry) never had a
/// running connection and dials as any first pairing does. Bounded like
/// `MAX_CONTINUATIONS`; an id falls off the front only after sixty-four later
/// ones.
static MOVED_GROUPS: std::sync::Mutex<Vec<u32>> = std::sync::Mutex::new(Vec::new());

/// Record that a move was accepted for this group.
fn note_moved(group: u32) {
    let mut moved = MOVED_GROUPS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if moved.contains(&group) {
        return;
    }
    if moved.len() >= MAX_CONTINUATIONS {
        moved.remove(0);
    }
    moved.push(group);
}

/// Whether this group was moved: its re-pair must continue a connection.
fn was_moved(group: u32) -> bool {
    MOVED_GROUPS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .contains(&group)
}

/// Stop a running group so both ends can drain: the server asked to move it.
fn stop_running_group(group: u32) -> bool {
    let running = RUNNING_GROUPS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let present = running.contains_key(&group);
    debug!(
        group,
        running = present,
        "carrier move: prepare-to-move arrived"
    );
    let Some(entry) = running.get(&group) else {
        return false;
    };
    // **The backend connection must survive the drain.** The server closes its
    // channels first, so this end's receive direction can end before the stop
    // below is even read; the flag is what keeps that end from writing the FIN
    // that would end the local connection the visitor is using.
    // Recorded before the stop: the re-pair that follows this move has to be
    // able to tell "continue the connection this end is parking" from "this
    // group is new to me" (see `was_moved`).
    note_moved(group);
    entry
        .hand_back
        .store(true, std::sync::atomic::Ordering::Release);
    entry.stop.send(true).is_ok()
}

/// Watch one running group: park its socket when the move hands it back, and prove
/// what its connection is while it runs.
///
/// Two jobs that belong to the same watchdog. **The proof**: a connection that has
/// carried [`crate::transport::pool::BULK_BYTES`] is bulk traffic by the pool's own
/// definition, and reading it here — at the group, where the bytes are — is what
/// lets the pool grow the carrier the connection earned *before* the server offers
/// to move it. Without it the class arrives a window late (measured: the class
/// changed 200 ms after the first offer, the kernel tunnel 250 ms after that) and
/// every offer in between is one the placement can only decline.
///
/// **The park**: await the *source half*, not the group and not both halves. A
/// client-side group does not end on the server's stop alone — its receive
/// direction waits for the peer's channels to close, which the peer does when its
/// own send finishes — so awaiting the whole group parked nothing, ever
/// (measured: `found=false` on every lookup). And waiting for the destination half
/// as well parked nothing whenever the backend still had a write outstanding,
/// which is the deadlock §4.558 records; the destination is carried along as a
/// promise instead (see [`Continuation`]).
#[cfg(feature = "multiplex")]
fn spawn_group_keeper(
    group: u32,
    local: String,
    control: crate::stripe::GroupControl<tokio::net::tcp::OwnedReadHalf, ClientDest>,
    pool: Option<&Tunnels>,
    service_id: ServiceId,
) {
    let pool = pool.cloned();
    let frames = std::sync::Arc::clone(&control.frames);
    let mut src_back = control.src_back;
    let dest_back = control.dest_back;
    tokio::spawn(async move {
        let mut bulk = std::pin::pin!(frames.wait_for_bytes(crate::transport::pool::BULK_BYTES));
        let mut proved = false;
        loop {
            tokio::select! {
                parked = &mut src_back => {
                    // **Whether the socket was parked is the question a truncated
                    // visitor turns on.** A re-pair looks for the continuation under
                    // this group's id and address; a lookup that finds nothing opens
                    // a fresh backend connection and the bytes still queued on the
                    // old one are lost. A group that ends without handing its halves
                    // back looks identical from the server's end, so both outcomes
                    // say so here rather than being inferred from the clock.
                    match parked {
                        Ok(read) => {
                            unregister_running_group(group);
                            // The destination half goes along as the promise it still
                            // is: the receive direction may be parked on a write that
                            // only the re-paired group's reading can release, so
                            // awaiting it here would put the deadlock back.
                            let dest = ClientDest::Owed(Box::new(dest_back));
                            park_continuation(group, &local, Continuation { read, dest });
                            debug!(group, local = %local, "carrier move: parked a continuation");
                        }
                        Err(e) => debug!(
                            group,
                            local = %local,
                            "carrier move: the group never handed its socket back: {e}"
                        ),
                    }
                    return;
                }
                () = bulk.as_mut(), if !proved => {
                    proved = true;
                    if let Some(tunnel) = pool.as_ref() {
                        tunnel.pool().note_proven_bulk(service_id, 1);
                    }
                }
            }
        }
    });
}

/// The same watchdog in a build with no tunnel pool: there is nothing to prove
/// and no carrier to grow, so all it does is park the socket.
#[cfg(not(feature = "multiplex"))]
fn spawn_group_keeper(
    group: u32,
    local: String,
    control: crate::stripe::GroupControl<tokio::net::tcp::OwnedReadHalf, ClientDest>,
    _pool: Option<&Tunnels>,
    _service_id: ServiceId,
) {
    tokio::spawn(async move {
        if let Ok(read) = control.src_back.await {
            unregister_running_group(group);
            let dest = ClientDest::Owed(Box::new(control.dest_back));
            park_continuation(group, &local, Continuation { read, dest });
        }
    });
}

/// Park a connection whose group just ended, for the server's next pairing.
fn park_continuation(group: u32, local: &str, continuation: Continuation) {
    let mut parked = CONTINUATIONS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let now = std::time::Instant::now();
    parked.retain(|(_, _, at, _)| now.duration_since(*at) < CONTINUATION_TTL);
    if parked.len() >= MAX_CONTINUATIONS {
        parked.remove(0);
    }
    parked.push((group, local.to_owned(), now, continuation));
}

/// Take the connection a group left behind, if it is still within its TTL.
fn take_continuation(group: u32, local: &str) -> Option<Continuation> {
    let mut parked = CONTINUATIONS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let now = std::time::Instant::now();
    parked.retain(|(_, _, at, _)| now.duration_since(*at) < CONTINUATION_TTL);
    let index = parked
        .iter()
        .position(|(id, addr, _, _)| *id == group && addr == local)?;
    Some(parked.remove(index).3)
}

/// The server names the group in every `CreateDataChannelForStripe`, so the
/// client knows what the placement rule alone never could: which of its opens
/// belong together. It remembers the tunnels a group's stripes already took and
/// hands the list to the pool, which avoids them — so the group's K data
/// channels land on K distinct tunnels while the pool has that many and share
/// them when it does not. Without it, K requests were K indistinguishable opens
/// and the whole group stacked on one tunnel.
///
/// The map is per service (`RunDataChannelArgs` is one service's), so the group
/// id alone is the key: a group belongs to one service of one session.
#[cfg(feature = "multiplex")]
#[derive(Default)]
struct StripePlacements {
    groups: std::sync::Mutex<HashMap<u32, Arc<StripePlacement>>>,
}

#[cfg(feature = "multiplex")]
impl StripePlacements {
    /// The state of one group, created on its first stripe request.
    fn entry(&self, group: u32, count: u8) -> Arc<StripePlacement> {
        let mut groups = self
            .groups
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(known) = groups.get(&group) {
            return Arc::clone(known);
        }
        // Bounded: the oldest entry is the one least likely to still be placing
        // stripes, and evicting it only narrows a later stripe's choice (it
        // falls back to the ordinary least-loaded rule) — never correctness.
        if groups.len() >= MAX_TRACKED_STRIPE_GROUPS
            && let Some(oldest) = groups
                .iter()
                .min_by_key(|(_, place)| place.started)
                .map(|(id, _)| *id)
        {
            groups.remove(&oldest);
        }
        let place = Arc::new(StripePlacement::new(count));
        groups.insert(group, Arc::clone(&place));
        place
    }

    /// Forget one group whose stripes are all placed, so the map tracks only
    /// live gathers.
    ///
    /// Only the entry this placement came from is removed: a request that
    /// arrived after an eviction created a fresh one, and dropping *that* would
    /// throw away the tunnels its stripes already took.
    fn finish(&self, group: u32, placed: &Arc<StripePlacement>) {
        let mut groups = self
            .groups
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if groups
            .get(&group)
            .is_some_and(|known| Arc::ptr_eq(known, placed))
        {
            groups.remove(&group);
        }
    }
}

/// One group's placement state: the tunnels its stripes took, and how many
/// stripes are placed.
#[cfg(feature = "multiplex")]
struct StripePlacement {
    /// The group's stripe count, from the server's request.
    count: u8,
    /// The tunnels this group's stripes were placed on, in placement order.
    used: std::sync::Mutex<Vec<usize>>,
    /// Stripes placed so far.
    placed: std::sync::atomic::AtomicU8,
    /// When the entry was created: the eviction order of the bounded map.
    started: Instant,
}

#[cfg(feature = "multiplex")]
impl StripePlacement {
    fn new(count: u8) -> Self {
        Self {
            count,
            used: std::sync::Mutex::new(Vec::new()),
            placed: std::sync::atomic::AtomicU8::new(0),
            started: Instant::now(),
        }
    }

    /// The tunnels the group already occupies.
    fn used(&self) -> Vec<usize> {
        self.used
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Record one placed stripe and report whether the group is now complete.
    ///
    /// The read above and this append are not one atomic step, and they do not
    /// have to be: the group's stripes are placed concurrently, and the pool's
    /// reservation is charged before its first `await`, so a stripe that missed
    /// a sibling's tunnel here is still steered onto a free one by the
    /// placement rule. This list is what makes the exclusion explicit and
    /// carries it to the stripes that arrive later.
    fn record(&self, tunnel: usize) -> bool {
        {
            let mut used = self
                .used
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if !used.contains(&tunnel) {
                used.push(tunnel);
            }
        }
        self.placed.fetch_add(1, Ordering::Relaxed) + 1 >= self.count
    }
}

/// The service session's stripe-group registry type. The registry is
/// transport-agnostic: a stripe may be a yamux stream or a direct data
/// channel, so the type exists in every client build.
type StripeRegistry = crate::stripe::StripeGroups<ClientDataChannel>;

impl RunDataChannelArgs {
    /// The session's stripe-group registry.
    fn stripes(&self) -> &StripeRegistry {
        &self.stripes
    }
}

/// Dial the carrier a **direct** data channel rides.
///
/// TCP goes through the service's transport (`ClientTransport`, so Noise is
/// applied where the control channel's wire stack says it should be) with the
/// usual retry: a visitor may arrive while the server is briefly unreachable.
/// mhd opens a session on the data endpoint directly — the carrier owns its own
/// socket stack — and its reliability makes the retry loop meaningless: a lost
/// datagram is mhd's business, and there is no connect error to retry on.
async fn connect_direct_channel(args: &RunDataChannelArgs) -> Result<ClientStream> {
    // mhd first, where the endpoint's choice still allows it: an attempt is
    // bounded, and a path that cannot bring a session up in that budget is one
    // where UDP is going nowhere — the fallback turns that into a delay on this
    // channel rather than a data plane that never comes up.
    #[cfg(all(feature = "multiplex", feature = "mhd"))]
    if args.carrier.try_mhd() {
        let remote_addr = {
            let mut probe = args.remote_addr.clone();
            // The address a claim's lane actually dials. The acceptance's claim
            // lane completes its handshake in a millisecond without the server
            // ever accepting a connection, so *where* it dials is the fact that
            // decides whether this is a routing bug or a resolution one.
            debug!(
                service = %args.service_id,
                addr = %probe.addr,
                "data channel: resolving the dial address"
            );
            probe
                .resolve()
                .await
                .with_context(|| format!("Failed to resolve the data endpoint {}", probe.addr))?;
            probe
                .socket_addr
                .ok_or_else(|| anyhow!("The data endpoint {} resolved to nothing", probe.addr))?
        };
        #[cfg(feature = "noise")]
        let noise = args.noise.as_ref();
        // Without `noise` the session has no keys to hand the lane. The type is
        // spelled out because `None` alone leaves `cloned()` ambiguous between
        // `Option<&T>` and `Option<&mut T>` (E0034).
        #[cfg(not(feature = "noise"))]
        let noise: Option<&NoiseConfig> = None;
        let lane_id = crate::transport::multiplex::next_tunnel_id();
        let attempt = tokio::time::timeout(MHD_ATTEMPT_BUDGET, async {
            let lane = crate::transport::mhd::MhdLane::dial(
                remote_addr,
                lane_id,
                noise.cloned(),
                args.session_nonce,
            )
            .await?;
            let stream = lane
                .open_channel()
                .await
                .map_err(|e| match lane.failure() {
                    Some(why) => anyhow!("the mhd lane refused a stream: {e} ({why})"),
                    None => anyhow!("the mhd lane refused a stream: {e}"),
                })?;
            Ok::<_, anyhow::Error>(MhdChannel {
                _lane: lane,
                stream,
            })
        })
        .await;
        match attempt {
            Ok(Ok(channel)) => {
                args.carrier.reached_mhd();
                return Ok(ClientStream::Mhd(channel));
            }
            Ok(Err(e)) => {
                if !args.carrier.on_mhd_failure(&format!("{e:#}")) {
                    return Err(e).context("the mhd session failed and the carrier is forced");
                }
            }
            Err(_) => {
                if !args
                    .carrier
                    .on_mhd_failure("the mhd session did not come up in time")
                {
                    bail!("the mhd session did not come up in time, and the carrier is forced");
                }
            }
        }
    }

    // Retry at least every 100ms, at most for 10 seconds
    let backoff = ExponentialBuilder::default()
        .with_max_delay(Duration::from_millis(100))
        .with_total_delay(Some(Duration::from_secs(10)));

    let conn = (|| async {
        args.connector
            .connect(&args.remote_addr)
            .await
            .with_context(|| format!("Failed to connect to {}", args.remote_addr))
    })
    .retry(backoff)
    .notify(|e: &anyhow::Error, duration| {
        // Per data channel: a visitor arrived while the server was briefly
        // unreachable. The control channel reports the outage that matters.
        debug!("{:#}. Retry in {:?}", e, duration);
    })
    .await?;
    Ok(conn)
}

async fn do_data_channel_handshake(
    args: Arc<RunDataChannelArgs>,
    group: u32,
) -> Result<(ClientStream, Option<LaneId>)> {
    let mut conn = connect_direct_channel(&args).await?;

    conn.hint(args.socket_opts);

    // Send nonce, then the v4 service prologue: a session carries N services,
    // so the channel names the one it was opened for and the server reads it
    // before anything else can follow.
    let hello = Hello::DataChannelHello(CURRENT_PROTO_VERSION, args.session_nonce);
    conn.write_all(&postcard::to_stdvec(&hello)?).await?;
    conn.flush().await?;
    // A transparent lane names itself, so the two ends can talk about the
    // *connection* rather than about a slot: a slot is one end's routing index
    // and is reused by whatever takes it next, which is what made a half-done
    // handover invisible to the policy. The id is kept here as well as sent:
    // the server reports what it offered *this* lane, and a report the dialer
    // cannot match to a lane is a number about nothing. Everything else keeps
    // the 4-byte prologue it has always written.
    #[cfg(mh_l3_client)]
    if args.service.service_type == ServiceType::Transparent {
        let lane = LaneId::new(args.next_lane_id());
        write_lane_prologue(&mut conn, args.service_id, lane).await?;
        return Ok((conn, Some(lane)));
    }
    write_stream_prologue(&mut conn, args.service_id, group).await?;

    Ok((conn, None))
}

async fn run_data_channel(args: Arc<RunDataChannelArgs>, group: u32) -> Result<()> {
    // The dial, in two steps and two lines: a channel that never reaches the
    // server leaves no trace today, and the L3 acceptance's claim dial is exactly
    // that shape — the client logs the intent, the server logs nothing, and the
    // dial itself says neither "connected" nor "failed". One line before the
    // handshake and one after it name the step that stops.
    debug!(service = %args.service_id, "data channel: handshake starting");
    // **The open's own span** (§4.87): from the dial to a finished handshake. The pairing wait
    // measured on the server is ~12 ms under bulk and flat in in-flight bytes, which is not what a
    // queue looks like; this says whether that time is inside the open.
    let opening = crate::transport::stats::enabled().then(std::time::Instant::now);
    // Do the handshake
    let (conn, lane) = do_data_channel_handshake(args.clone(), group).await?;
    if let Some(at) = opening {
        crate::transport::stats::note_open_span(at.elapsed());
    }
    debug!(service = %args.service_id, "data channel: handshake done");

    // Forward
    forward_data_channel(
        ClientDataChannel::Raw(conn),
        &args.service,
        args.service_id,
        args.udp.clone(),
        args.stripes(),
        lane,
        None,
    )
    .await
}

/// The established tunnel(s) of one control session, per `[client].tunnel`:
/// a yamux tunnel pool over TCP (arms 0/1) or mhd (arm 2).
#[cfg(feature = "multiplex")]
#[derive(Clone)]
enum Tunnels {
    Yamux(crate::transport::multiplex::TunnelPool),
}

#[cfg(feature = "multiplex")]
impl Tunnels {
    /// The same open, for a channel that names the service it carries — which is
    /// what lets the pool place it on the carrier that service's traffic earned
    /// (see [`TunnelPool::open_stream_for`]).
    async fn open_stream_for(&self, service: crate::protocol::ServiceId) -> Result<TunnelStream> {
        match self {
            Tunnels::Yamux(pool) => pool
                .open_stream_for(service)
                .await
                .map(TunnelStream::Yamux)
                .map_err(|e| self.refused(&e)),
        }
    }

    /// Open one stripe's data channel: a stream on a tunnel the group does not
    /// already occupy, growing the pool to the group's K first when it has
    /// fewer (see [`TunnelPool::open_stream_on_distinct`]).
    async fn open_stream_on_distinct(
        &self,
        service: crate::protocol::ServiceId,
        used: &[usize],
        stripes: usize,
    ) -> Result<TunnelStream> {
        match self {
            Tunnels::Yamux(pool) => pool
                .open_stream_on_distinct(service, used, stripes)
                .await
                .map(TunnelStream::Yamux)
                .map_err(|e| self.refused(&e)),
        }
    }

    /// The visitor whose open this was fails either way — and a failed request
    /// is DEBUG the way any per-connection failure is. The *condition* behind
    /// it is what an operator must be able to see, though: a pool at its
    /// ceiling, or a growth the server's valve refuses, is a state of the
    /// deployment and not a property of one visitor. So it is reported once per
    /// process and then demoted to the per-connection DEBUG (AGENTS.md §9's log
    /// contract, and the same shape the pool's own refused-growth line uses).
    fn refused(&self, e: &crate::transport::multiplex::OpenError) -> anyhow::Error {
        OPEN_REFUSED.report(
            || info!(pool = %self.pool().key(), "the pool refused a data channel: {e}"),
            || debug!(pool = %self.pool().key(), "the pool refused a data channel: {e}"),
        );
        anyhow!("Failed to open a multiplexed data channel: {e}")
    }

    /// The pool itself, for the session that owns it: sharing it with another
    /// service, or reading its state.
    fn pool(&self) -> &TunnelPool {
        match self {
            Tunnels::Yamux(pool) => pool,
        }
    }

    /// Stop the pool this handle refers to: drain its tunnels and end its
    /// maintenance, so a pool belonging to a connection that is gone cannot
    /// keep repairing with that connection's session nonce.
    fn shutdown(&self) {
        match self {
            Tunnels::Yamux(pool) => pool.shutdown(),
        }
    }
}

/// One opened data channel over the arm's tunnel transport.
///
/// The stream is the pool's [`StreamLease`], so the tunnel's stream count is
/// charged for exactly as long as the channel lives.
#[cfg(feature = "multiplex")]
enum TunnelStream {
    Yamux(StreamLease),
}

#[cfg(feature = "multiplex")]
impl TunnelStream {
    /// The tunnel this channel's stream is charged to: the UDP pin
    /// accounting's key (D30).
    fn tunnel_id(&self) -> usize {
        match self {
            TunnelStream::Yamux(lease) => lease.tunnel_id(),
        }
    }

    /// Record what one IO poll moved across this channel's tunnel (see
    /// [`StreamLease::count_bytes`]): the counters are the tunnel's own, so
    /// the poll pays two relaxed adds and no lock.
    fn count_bytes(&self, delivered: u64, written: u64) {
        match self {
            TunnelStream::Yamux(lease) => lease.count_bytes(delivered, written),
        }
    }
}

#[cfg(feature = "multiplex")]
impl tokio::io::AsyncRead for TunnelStream {
    fn poll_read(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match self.get_mut() {
            TunnelStream::Yamux(s) => std::pin::Pin::new(s).poll_read(cx, buf),
        }
    }
}

#[cfg(feature = "multiplex")]
impl tokio::io::AsyncWrite for TunnelStream {
    fn poll_write(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        match self.get_mut() {
            TunnelStream::Yamux(s) => std::pin::Pin::new(s).poll_write(cx, buf),
        }
    }

    fn poll_flush(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match self.get_mut() {
            TunnelStream::Yamux(s) => std::pin::Pin::new(s).poll_flush(cx),
        }
    }

    fn poll_shutdown(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match self.get_mut() {
            TunnelStream::Yamux(s) => std::pin::Pin::new(s).poll_shutdown(cx),
        }
    }
}

/// What one reporting window of channel openings looked like.
///
/// The per-event line only fires past five milliseconds, so it answers "how bad
/// is the tail" and not "what does an ordinary channel cost". That gap mattered:
/// a server-side pairing wait of eight milliseconds beside a client whose slow
/// openings are four per cent of arrivals is consistent with a fast client *and*
/// with a client that spends four milliseconds on every channel under a
/// threshold that never reports it. The distribution is what tells the two
/// apart, so it is reported as a window rather than as a line per event.
#[cfg(feature = "multiplex")]
#[derive(Default)]
struct ChannelStats {
    samples: std::sync::Mutex<Vec<(u32, u32, u32)>>,
}

/// The most channel openings one reporting window keeps.
#[cfg(feature = "multiplex")]
const CHANNEL_WINDOW_MAX: usize = 65_536;

#[cfg(feature = "multiplex")]
impl ChannelStats {
    fn note(&self, open_us: u32, ready_us: u32, cmd_us: u32) {
        let mut samples = self
            .samples
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if samples.len() < CHANNEL_WINDOW_MAX {
            samples.push((open_us, ready_us, cmd_us));
        }
    }

    fn drain(&self) -> Vec<(u32, u32, u32)> {
        let mut samples = self
            .samples
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        std::mem::take(&mut *samples)
    }
}

/// The process's window, and the task that reports it.
///
/// One reporter for the process rather than one per service: the numbers are a
/// property of the carrier and the machine, and a daemon carries a handful of
/// services whose channels would otherwise be reported separately at a tenth of
/// the sample count each.
#[cfg(feature = "multiplex")]
fn channel_stats() -> &'static std::sync::Arc<ChannelStats> {
    static STATS: std::sync::OnceLock<std::sync::Arc<ChannelStats>> = std::sync::OnceLock::new();
    STATS.get_or_init(|| {
        let stats = std::sync::Arc::new(ChannelStats::default());
        let reporter = std::sync::Arc::clone(&stats);
        tokio::spawn(async move {
            // One second, for the same reason as the server's arrival window: a
            // `churn-16` cell is five seconds long, so a ten-second window
            // never closes and reports nothing at all.
            loop {
                tokio::time::sleep(Duration::from_secs(1)).await;
                if !crate::transport::stats::enabled() {
                    continue;
                }
                let samples = reporter.drain();
                if samples.is_empty() {
                    continue;
                }
                let mut open: Vec<u32> = samples.iter().map(|(o, _, _)| *o).collect();
                let mut ready: Vec<u32> = samples.iter().map(|(_, r, _)| *r).collect();
                let mut cmd: Vec<u32> = samples.iter().map(|(_, _, c)| *c).collect();
                open.sort_unstable();
                ready.sort_unstable();
                cmd.sort_unstable();
                info!(
                    n = samples.len(),
                    open_p50_us = crate::transport::stats::pct_us(&open, 50, 100),
                    open_p99_us = crate::transport::stats::pct_us(&open, 99, 100),
                    open_max_us = open.last().copied().unwrap_or(0),
                    ready_p50_us = crate::transport::stats::pct_us(&ready, 50, 100),
                    ready_p99_us = crate::transport::stats::pct_us(&ready, 99, 100),
                    ready_max_us = ready.last().copied().unwrap_or(0),
                    cmd_p50_us = crate::transport::stats::pct_us(&cmd, 50, 100),
                    cmd_p99_us = crate::transport::stats::pct_us(&cmd, 99, 100),
                    cmd_max_us = cmd.last().copied().unwrap_or(0),
                    "client data channel, open to prologue"
                );
            }
        });
        stats
    })
}

/// Run a data channel as one stream of the multiplexed tunnels.
#[cfg(feature = "multiplex")]
#[expect(
    clippy::too_many_lines,
    reason = "one channel's whole open: placement, prologue, the refusal report and the \
              stamps the pairing joins against. Splitting it is a refactor for its own commit."
)]
async fn run_mux_data_channel(
    args: &Arc<RunDataChannelArgs>,
    tunnel: Tunnels,
    stripe: Option<StripeOpen>,
    started_us: u64,
    queued_at: std::time::Instant,
) -> Result<()> {
    // When the open itself began, so the wait can be split: the client's own open
    // and its write of the prologue happen before the server can see the channel,
    // and a visitor's wait that is spent here is a different fix from one spent
    // after the prologue.
    let opening = std::time::Instant::now();
    // `open_us` covers what the lane's own line does not: the pool's placement
    // (a lock over the group's record, then the tunnel order) *and* the lane's
    // open. A visitor whose channel is slow in placement and one whose channel is
    // slow in the handshake look identical from the server, and only these two
    // numbers tell them apart.
    let stream_opening = std::time::Instant::now();
    // Each open call bounded and counted on its own (`HANDOFF.md` §0).
    let stream = match stripe {
        Some(request) => tokio::time::timeout(
            crate::common::constants::PROLOGUE_BUDGET,
            open_stripe_stream(args, &tunnel, request),
        )
        .await
        .map_err(|_| {
            crate::transport::stats::note_open_stripe_stalled();
            anyhow!("mhd striped placement waited out its budget")
        })
        .and_then(|r| r),
        None => tokio::time::timeout(
            crate::common::constants::PROLOGUE_BUDGET,
            tunnel.open_stream_for(args.service_id),
        )
        .await
        .map_err(|_| {
            crate::transport::stats::note_open_plain_stalled();
            anyhow!("mhd placement waited out its budget")
        })
        .and_then(|r| r),
    };
    let group = stripe.map_or(0, |request| request.group);
    let mut stream = match stream {
        Ok(stream) => stream,
        Err(error) => {
            // The group can never complete, and the server would otherwise wait
            // out its whole budget to discover that (§4.460).
            let _ = args.refuse_tx.send(SessionCmd::ChannelRefused(
                args.service_id,
                group.to_be_bytes(),
            ));
            return Err(error);
        }
    };
    let open_us = u64::try_from(stream_opening.elapsed().as_micros()).unwrap_or(u64::MAX);
    // Every open, into a histogram: the log line below is a slow-open sample and
    // was mistaken for the median once already (see `stats::note_open_us`).
    crate::transport::stats::note_open_us(open_us);
    trace!("Multiplexed data channel opened");
    // A v4 tunnel belongs to the session, so each of its streams names the
    // service it carries: the server reads these bytes before its forwarding
    // command. Several services may share the tunnel — that is what a shared
    // pool produces — so the routing is per stream. The stream also names the
    // **tunnel** it rides, which is what lets the server say what it offered
    // that connection (see `TunnelId`).
    let tunnel_id =
        crate::protocol::TunnelId::new(u32::try_from(stream.tunnel_id()).unwrap_or(u32::MAX));
    // The group the server named in its request travels with the channel, so the
    // server can deliver this channel to *that* pairing instead of to whichever
    // visitor takes one from the shared queue first. Zero for a plain visitor.

    // **A prologue that fails is a channel the server never hears about.** This was a
    // bare `?`, so a failed write returned without the `channel open finished` line
    // and without any error line — measured, a group whose pairing then expired twice
    // logged `open started` and nothing else (`HANDOFF.md` §0).
    let prologue = tokio::time::timeout(
        crate::common::constants::PROLOGUE_BUDGET,
        write_tunnel_prologue(&mut stream, args.service_id, tunnel_id, group),
    )
    .await;
    if prologue.is_err() {
        // **A first write that waits forever.** Sixty-six opens in a soak started and
        // never finished with no failure and no panic: the await below is the only one
        // between those two lines with neither a bound nor a guard (`HANDOFF.md` §0).
        if crate::transport::stats::enabled() {
            debug!(group, "mhd channel prologue write waited out its budget");
        }
        crate::transport::stats::note_prologue_stalled();
    }
    if let Err(error) = prologue
        .map_err(|_| anyhow!("mhd channel prologue write timed out"))
        .and_then(|written| written)
    {
        if crate::transport::stats::enabled() {
            debug!(
                group,
                %error,
                "mhd channel open failed while writing the prologue"
            );
        }
        crate::transport::stats::note_prologue_failed();
        // The open reached the wire but never completed, and the server's gather
        // would wait out its budget for a group this channel can no longer
        // complete (§4.460).
        let _ = args.refuse_tx.send(SessionCmd::ChannelRefused(
            args.service_id,
            group.to_be_bytes(),
        ));
        return Err(error);
    }
    // **The client's own end of the hop the server never sees.** A prologue written
    // and a channel the server never delivered are two very different faults, and
    // only this line separates them.
    debug!(
        group,
        tunnel = stream.tunnel_id(),
        "mhd channel prologue written"
    );
    let ready_us = u64::try_from(opening.elapsed().as_micros()).unwrap_or(u64::MAX);
    // From the command leaving the control loop to the prologue being written:
    // the only interval in an arrival that no other instrument covers.
    let cmd_us = u64::try_from(queued_at.elapsed().as_micros()).unwrap_or(u64::MAX);
    // **The end of this end's work, in absolute epoch milliseconds.** Joined by
    // group with the server's task start and delivery, this is the one number that
    // can say whether the two ends' intervals are the same events: the four stamps
    // must be monotone and their sum must equal the pairing's own `wait_us`.
    if crate::transport::stats::enabled() {
        let end_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
        info!(
            group,
            end_ms, open_us, cmd_us, started_us, "mhd channel open finished"
        );
    }
    // Five milliseconds, behind the stats switch, exactly like the server's
    // pairing line — and with the group id, because that is the only way the two
    // ends' numbers can be matched event for event instead of by magnitude. A
    // hundred milliseconds here reported nothing on a cell whose whole tail is
    // twenty, which is how the handshake kept the blame for a wait it did not
    // own.
    if crate::transport::stats::enabled() {
        let clamp = |v: u64| u32::try_from(v).unwrap_or(u32::MAX);
        channel_stats().note(clamp(open_us), clamp(ready_us), clamp(cmd_us));
    }
    if ready_us >= 5_000 && crate::transport::stats::enabled() {
        info!(
            group,
            started_us,
            open_us,
            ready_us,
            cmd_us,
            "mhd client slow data channel: schedule, open, prologue, command"
        );
    }
    // The channel belongs to one tunnel now: the client's UDP pin accounting
    // keys on the channel, so a peer's route can move a tunnel's pinned count.
    let channel = args
        .channels
        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    if let Some(udp) = &args.udp {
        udp.bind_channel(channel, stream.tunnel_id());
    }
    let result = forward_data_channel(
        ClientDataChannel::Mux(stream),
        &args.service,
        args.service_id,
        args.udp.clone(),
        args.stripes(),
        // A stream of a multiplexed tunnel is not a lane: a claim never
        // multiplexes, so nothing here has an id to report or to match.
        None,
        Some(tunnel),
    )
    .await;
    if let Some(udp) = &args.udp {
        udp.unbind_channel(channel);
    }
    result
}

/// Open one stripe's stream, on a tunnel the group does not already occupy
/// (D24 structural).
///
/// The group's placement state is taken from this service's map, its tunnel
/// list handed to the pool, and the tunnel the pool chose recorded back — so
/// the group's next stripe (which the server has usually already requested)
/// avoids it. The record's return value is what lets an abandoned entry be
/// dropped instead of tracked for the session's life.
#[cfg(feature = "multiplex")]
async fn open_stripe_stream(
    args: &Arc<RunDataChannelArgs>,
    tunnel: &Tunnels,
    stripe: StripeOpen,
) -> Result<TunnelStream> {
    // **The four steps a stripe's placement is made of**, timed together so that
    // whichever one holds the visitor's milliseconds names itself. Every other
    // interval on this path has been measured and excluded: the control hop is a
    // tenth to one millisecond, the lane's own open round trip is under one, and
    // the pool's reservation is under one. What is left is here.
    let started = std::time::Instant::now();
    let placement = args.stripe_placements.entry(stripe.group, stripe.count);
    let entry = started.elapsed();
    let used = placement.used();
    let used_at = started.elapsed();
    let stream = tunnel
        .open_stream_on_distinct(args.service_id, &used, usize::from(stripe.count))
        .await?;
    let opened = started.elapsed();
    if placement.record(stream.tunnel_id()) {
        args.stripe_placements.finish(stripe.group, &placement);
    }
    let whole = started.elapsed();
    {
        // Every open, every step, into histograms: a threshold line at a
        // millisecond cannot see where the p99 lives (see `stats::note_open_step`).
        let micros = |d: std::time::Duration| u64::try_from(d.as_micros()).unwrap_or(u64::MAX);
        crate::transport::stats::note_open_step(0, micros(entry));
        crate::transport::stats::note_open_step(1, micros(used_at.saturating_sub(entry)));
        crate::transport::stats::note_open_step(2, micros(opened.saturating_sub(used_at)));
        crate::transport::stats::note_open_step(3, micros(whole.saturating_sub(opened)));
    }
    if whole >= std::time::Duration::from_millis(1) && crate::transport::stats::enabled() {
        let micros = |d: std::time::Duration| u64::try_from(d.as_micros()).unwrap_or(u64::MAX);
        info!(
            group = stripe.group,
            stripes = stripe.count,
            entry_us = micros(entry),
            used_us = micros(used_at.saturating_sub(entry)),
            open_us = micros(opened.saturating_sub(used_at)),
            record_us = micros(whole.saturating_sub(opened)),
            whole_us = micros(whole),
            "mhd stripe placement"
        );
    }
    Ok(stream)
}

/// One opened data channel, as one concrete type so a stripe group's
/// registry can park stripes that arrive on either path.
enum ClientDataChannel {
    Raw(ClientStream),
    #[cfg(feature = "multiplex")]
    Mux(TunnelStream),
}

#[cfg(any(feature = "multiplex", mh_l3_client))]
impl ClientDataChannel {
    /// The carrier this channel rides, when the channel *is* the carrier.
    ///
    /// A direct channel is one carrier connection — a plain TCP socket, a Noise
    /// stream over one, or an mhd session — so its own type is the answer, and
    /// that is what a transparent lane needs: the hub records it per slot so the
    /// allocator's carrier policy compares lanes by what they actually ride
    /// rather than by the choice in force when they were dialed. A multiplexed
    /// channel rides a tunnel whose carrier was decided when the pool was
    /// established, which the pool knows and this type does not.
    #[cfg_attr(
        not(feature = "multiplex"),
        expect(
            clippy::unnecessary_wraps,
            reason = "a direct channel is always a carrier; the multiplex arm can answer None, \
                      so the shared call site keeps one Option shape"
        )
    )]
    fn carrier(&self) -> Option<Carrier> {
        match self {
            // The mhd arm is the feature's: without `mhd` the variant does not
            // exist and every raw channel is a TCP connection, which is the
            // only carrier this build has.
            #[cfg(feature = "mhd")]
            Self::Raw(ClientStream::Mhd(_)) => Some(Carrier::Mhd),
            Self::Raw(_) => Some(Carrier::Tcp),
            #[cfg(feature = "multiplex")]
            Self::Mux(_) => None,
        }
    }
}

impl tokio::io::AsyncRead for ClientDataChannel {
    fn poll_read(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match self.get_mut() {
            ClientDataChannel::Raw(s) => std::pin::Pin::new(s).poll_read(cx, buf),
            #[cfg(feature = "multiplex")]
            ClientDataChannel::Mux(s) => {
                let before = buf.filled().len();
                let ready = std::pin::Pin::new(&mut *s).poll_read(cx, buf);
                if let std::task::Poll::Ready(Ok(())) = ready {
                    let got = buf.filled().len().saturating_sub(before);
                    if got > 0 {
                        s.count_bytes(u64::try_from(got).unwrap_or(u64::MAX), 0);
                    }
                }
                ready
            }
        }
    }
}

impl tokio::io::AsyncWrite for ClientDataChannel {
    fn poll_write(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        match self.get_mut() {
            ClientDataChannel::Raw(s) => std::pin::Pin::new(s).poll_write(cx, buf),
            #[cfg(feature = "multiplex")]
            ClientDataChannel::Mux(s) => {
                let ready = std::pin::Pin::new(&mut *s).poll_write(cx, buf);
                if let std::task::Poll::Ready(Ok(n)) = ready
                    && n > 0
                {
                    s.count_bytes(0, u64::try_from(n).unwrap_or(u64::MAX));
                }
                ready
            }
        }
    }

    fn poll_flush(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match self.get_mut() {
            ClientDataChannel::Raw(s) => std::pin::Pin::new(s).poll_flush(cx),
            #[cfg(feature = "multiplex")]
            ClientDataChannel::Mux(s) => std::pin::Pin::new(s).poll_flush(cx),
        }
    }

    fn poll_shutdown(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match self.get_mut() {
            ClientDataChannel::Raw(s) => std::pin::Pin::new(s).poll_shutdown(cx),
            #[cfg(feature = "multiplex")]
            ClientDataChannel::Mux(s) => std::pin::Pin::new(s).poll_shutdown(cx),
        }
    }
}

/// Wait for the server's forwarding command and start copying traffic.
///
/// `stripes` is the service session's stripe-group registry: a command that
/// announces a striped channel registers the stream in its group here, and
/// the registrar of the group's last stripe dials the local service once
/// and forwards the whole group (see [`crate::stripe`]).
#[expect(
    clippy::too_many_lines,
    reason = "one channel's four forwarding commands, each with its own validation and \
              the move/continuation handshake; splitting is a refactor for its own commit"
)]
async fn forward_data_channel(
    mut conn: ClientDataChannel,
    service: &ClientServiceConfig,
    service_id: ServiceId,
    udp_hub: Option<Arc<UdpHub>>,
    stripes: &StripeRegistry,
    #[cfg_attr(
        not(mh_l3_client),
        expect(
            unused_variables,
            reason = "only a transparent claim's lane names itself in its prologue"
        )
    )]
    lane: Option<LaneId>,
    // **Over the channel's opening only**, deliberately: a persistent channel
    // (a UDP worker) used to carry a `Tunnels` clone for its whole life, which
    // kept a pool from a previous session alive after a reconnect — its tasks
    // and keeper then repaired with the old session nonce. The pool is consumed
    // by the one branch that needs it beyond the open (a stripe group's
    // keeper); every other arm drops it before it awaits the traffic.
    pool: Option<Tunnels>,
) -> Result<()> {
    let sock_opts = SocketOpts::for_service();
    match read_data_cmd(&mut conn).await? {
        DataChannelCmd::StartForwardUdp => {
            #[cfg(feature = "multiplex")]
            release_pool(pool);
            if service.service_type != ServiceType::Udp {
                bail!("Expect UDP traffic. Please check the configuration.")
            }
            let hub = udp_hub
                .ok_or_else(|| anyhow!("Service {} has no UDP forwarding hub", service.name))?;
            run_data_channel_for_udp(conn, hub).await?;
        }
        DataChannelCmd::StartForwardStripedTcp(group_bytes, index, count) => {
            if service.service_type != ServiceType::Tcp {
                bail!("Expect TCP traffic. Please check the configuration.")
            }
            let group = u32::from_be_bytes(group_bytes);
            if let Some(done) =
                stripes.register(group, index, count, conn, &service.local_addr, sock_opts)?
            {
                // The group is complete: one local connection, shared by
                // every stripe of the group.
                debug!("Stripe group {group} complete with {count} stripes");
                // **Wait briefly for a continuation.** The server stops its own
                // group and pairs again immediately, so this end's old group may be
                // milliseconds from parking its socket when the new stripes arrive;
                // opening a fresh backend connection in that window would strand the
                // one the visitor is actually using. Migration path only, bounded.
                // A first pairing has nothing to continue and must not wait.
                // **Only a group that was moved waits**, and only a moved group
                // refuses to dial: a group the server merely re-gathered has no
                // connection to continue and must pair like any first one, or
                // every retried gather would pay this wait and then refuse.
                let waiting = stream_migration_enabled() && was_moved(group);
                let continued = if stream_migration_enabled() {
                    let deadline = std::time::Instant::now() + CONTINUATION_WAIT;
                    let mut found = take_continuation(group, &done.local_addr);
                    while waiting && found.is_none() && std::time::Instant::now() < deadline {
                        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                        found = take_continuation(group, &done.local_addr);
                    }
                    // The one line that says whether a move continued the visitor's
                    // backend connection or quietly opened a second one — a 10 MB loss
                    // in a 16 MB transfer has no other explanation.
                    debug!(
                        group,
                        found = found.is_some(),
                        local = %done.local_addr,
                        "carrier move: continuation lookup"
                    );
                    found
                } else {
                    None
                };
                let (read, dest) = if let Some(continued) = continued {
                    // The connection the move was carrying: its read half is here,
                    // its write half may still be finishing a write the group it came
                    // from could not complete (see [`ClientDest`]).
                    (continued.read, continued.dest)
                } else {
                    // **A group that was moved continues on its own connection or
                    // not at all.** A fresh dial here is a visitor whose first
                    // backend connection is still holding bytes the visitor is
                    // owed, and the second connection cannot deliver them: it is a
                    // hole in the middle of a stream, made by the code that was
                    // supposed to keep the stream continuous (measured as a
                    // silently short reply — 3 930 112 of 8 388 608 bytes — before
                    // [`CONTINUATION_TTL`] outlived the drain that hid it). Failing
                    // here costs the visitor its connection loudly; continuing
                    // costs it the bytes quietly.
                    if was_moved(group) {
                        bail!(
                            "stripe group {group} was moved but its connection never came back: \
                             refusing to open a second one"
                        );
                    }
                    let local = TcpStream::connect(&done.local_addr).await.map_err(|e| {
                        anyhow::Error::new(LocalBackendFailure {
                            message: format!("Failed to connect to {}: {e}", done.local_addr),
                        })
                    })?;
                    done.sock_opts.apply(&local);
                    let (read, write) = local.into_split();
                    (read, ClientDest::Here(write))
                };
                // The client does not size groups: no plan, so a stall here
                // reports to nobody.
                // The protocol's group id, not this end's own counter: the two
                // ends' stamp lines can only be joined if they name the same group.
                if stream_migration_enabled() {
                    // **Managed, so the local connection survives a carrier move.**
                    // The group ends when the server stops its own and drops the
                    // channels; the halves are parked under this group's identity and
                    // the server's next pairing of the same visitor continues on them.
                    let (task, control) = crate::stripe::spawn_managed(
                        read,
                        dest,
                        done.streams,
                        None,
                        Some(u64::from(group)),
                    );
                    register_running_group(
                        group,
                        control.stop.clone(),
                        std::sync::Arc::clone(&control.hand_back),
                    );
                    drop(task);
                    spawn_group_keeper(
                        group,
                        done.local_addr.clone(),
                        control,
                        pool.as_ref(),
                        service_id,
                    );
                } else {
                    crate::stripe::spawn_group_tagged(
                        read,
                        dest,
                        done.streams,
                        None,
                        u64::from(group),
                    );
                }
            }
            #[cfg(feature = "multiplex")]
            release_pool(pool);
        }
        DataChannelCmd::StartForwardTransparent(wire) => {
            #[cfg(feature = "multiplex")]
            release_pool(pool);
            if service.service_type != ServiceType::Transparent {
                bail!("Expect transparent traffic. Please check the configuration.")
            }
            #[cfg(mh_l3_client)]
            run_transparent_channel(conn, service, lane, wire).await?;
            #[cfg(not(mh_l3_client))]
            {
                let _ = (conn, service, wire);
                bail!(
                    "This build cannot carry a transparent service: it needs the `transparent` \
                     feature (which implies `carrier`) and Linux or macOS"
                );
            }
        }
    }
    Ok(())
}

/// Inject what the tunnel sends for this service's claimed endpoint, and hand
/// the kernel's return traffic back.
#[cfg(mh_l3_client)]
async fn run_transparent_channel(
    conn: ClientDataChannel,
    service: &ClientServiceConfig,
    lane: Option<LaneId>,
    wire: crate::protocol::FrameFormat,
) -> Result<()> {
    use crate::transparent::hub::{TunHub, forward_transparent};
    use crate::transparent::{Direction, Endpoint};

    let addr: SocketAddr = service.remote_bind_addr.parse().with_context(|| {
        format!(
            "service {}: invalid `remote_bind_addr`: {:?}",
            service.name, service.remote_bind_addr
        )
    })?;
    // The hub owns the data path's counters, so every channel of the claim —
    // its member set — counts into the same line. This channel becomes one
    // member of that set for as long as it runs; the set's width is what the
    // hub actually sees join, so a replacement inherits its predecessor's slot.
    let hub = TunHub::get_or_spawn(&service.transparent_tun, Direction::Source)?;
    let endpoint = Endpoint::new(addr.ip(), addr.port());
    if wire == crate::protocol::FrameFormat::Vnet && hub.format() != wire {
        bail!(
            "The server selected vnet frames for {}, but this device produces {:?} frames",
            endpoint,
            hub.format()
        );
    }
    hub.set_wire_format(endpoint, wire)?;
    // This end dialed the lane, so it knows which carrier it rides — the fact
    // the allocator's carrier policy compares instead of trusting the choice it
    // made earlier (a lane dialed before a switch rides the old carrier). The
    // lane id it named is handed to the hub for the same reason: the server
    // reports what it offered *that* connection, and a report this end cannot
    // match to a lane is a number about nothing.
    let carrier = conn.carrier();
    forward_transparent(conn, hub, endpoint, lane, carrier, wire).await
}

/// The client's side of a transparent service's contract, checked before the
/// service registers rather than after its first packet disappears.
#[cfg(mh_l3_client)]
fn check_transparent_client(
    cfg: &ClientServiceConfig,
) -> Result<crate::protocol::TransparentCapabilities> {
    use crate::transparent::{Direction, hub::TunHub};

    let addr: SocketAddr = cfg.remote_bind_addr.parse().with_context(|| {
        format!(
            "service {}: invalid `remote_bind_addr`: {:?}",
            cfg.name, cfg.remote_bind_addr
        )
    })?;
    // The device and the claimed address are the part the daemon owns on every
    // platform: Linux creates a missing device and assigns a missing address,
    // while macOS does both through the hub below. Everything around them —
    // the routes, the policy rule and the forwarding switches — stays the
    // operator's.
    #[cfg(mh_linux)]
    {
        crate::transparent::net::prepare_device(&cfg.transparent_tun)
            .with_context(|| format!("service {}: failed to prepare the TUN device", cfg.name))?;
        crate::transparent::net::claim_client(&cfg.transparent_tun, addr).with_context(|| {
            format!(
                "service {}: failed to assign {addr} to the device",
                cfg.name
            )
        })?;
    }
    let hub = TunHub::get_or_spawn(&cfg.transparent_tun, Direction::Source).with_context(|| {
        format!(
            "service {}: transparent prerequisites are not met",
            cfg.name
        )
    })?;
    #[cfg(mh_linux)]
    crate::transparent::check::check_client(&cfg.transparent_tun, &[addr.ip()]).with_context(
        || {
            format!(
                "service {}: transparent prerequisites are not met",
                cfg.name
            )
        },
    )?;
    #[cfg(mh_macos)]
    hub.ensure_claimed(addr.ip())
        .with_context(|| format!("service {}: failed to assign the claimed address", cfg.name))?;
    Ok(crate::protocol::TransparentCapabilities {
        vnet_frames: hub.format() == crate::protocol::FrameFormat::Vnet
            && !crate::transparent::force_ip_wire(),
    })
}

#[cfg(not(mh_l3_client))]
fn check_transparent_client(
    _cfg: &ClientServiceConfig,
) -> Result<crate::protocol::TransparentCapabilities> {
    bail!(
        "This build cannot carry a transparent service: it needs the `transparent` \
         feature (which implies `carrier`) and Linux or macOS"
    );
}

/// Dial an extra connection and upgrade it into a yamux data tunnel.
///
/// The returned sender shuts the driver down when dropped.
#[cfg(feature = "multiplex")]
async fn establish_tunnel(
    transport: &Arc<ClientTransport>,
    remote_addr: &AddrMaybeCached,
    session_nonce: Nonce,
    service_name: &str,
) -> Result<(std::sync::Arc<dyn PoolLane>, watch::Sender<bool>)> {
    let mut conn = transport
        .connect(remote_addr)
        .await
        .with_context(|| format!("Failed to connect the data tunnel to {remote_addr}"))?;
    conn.hint(SocketOpts::for_control_channel());

    let hello = Hello::DataChannelTunnelHello(CURRENT_PROTO_VERSION, session_nonce);
    conn.write_all(&postcard::to_stdvec(&hello)?).await?;
    conn.flush().await?;

    match read_ack(&mut conn).await? {
        Ack::Ok => {}
        v => bail!("Service {service_name}: the server refused the multiplexed data tunnel: {v}"),
    }

    let config = crate::transport::multiplex::mux_config();
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let tunnel = ClientTunnel::start(conn, config, shutdown_rx);
    // The per-tunnel byte counters start with the first tunnel, like the mhd
    // adapter's own stats task: no entry point has to know about it, and a
    // run that never multiplexes pays nothing.
    spawn_tunnel_stats();
    Ok((as_lane(tunnel), shutdown_tx))
}

/// Establish one service's tunnel pool: its configured count, plus the dialer
/// every repair uses.
///
/// All `tunnels` connections are dialed here, at service start, and kept for
/// the service's lifetime; a tunnel that dies is replaced by the pool's repair
/// tick, which is the only establishment after this point. The count is the
/// server profile's `tunnels` (or the default, `4`): every service of the
/// session draws on it, and no service raises it.
///
/// The carrier is chosen at runtime, not written: mhd first (feature `mhd`),
/// TCP when an mhd session cannot be established within the attempt's budget,
/// with the decision remembered per data endpoint and re-probed after a
/// cooldown (see [`crate::transport::carrier`]). The pool's identity is `key`:
/// `session` for a shared pool, `service:<name>` otherwise.
///
/// The returned senders shut the tunnel drivers down when dropped; a tunnel
/// the pool *grows* carries its own sender inside the pool, so a shrink can
/// release it.
#[cfg(feature = "multiplex")]
async fn establish_tunnels(
    dial: PoolDial<'_>,
    key: &str,
    pins: Arc<crate::transport::multiplex::PinRegistry>,
    choice: &Arc<CarrierChoice>,
) -> Result<Tunnels> {
    let opts = dial.opts;
    // The pool's tunnels are established here, together, and kept for the
    // session's lifetime: a deployment's capacity is what its configuration
    // says it is, not what it happened to be doing a minute ago. The dialer
    // stays with the pool for repair — a tunnel that dies is replaced so the
    // count survives — which is the only runtime establishment left.
    let target = opts.tunnels;
    // The carrier is decided once, here, and the choice remembers it for the
    // endpoints's other channels: a pool that established on TCP keeps dialing
    // TCP (its repair included), because a pool whose tunnels rode two carriers
    // would be two pools wearing one name.
    let (carrier, dialer, initial) = if choice.try_mhd() {
        match dial.dialer().await {
            Ok(dialer) => {
                let attempt = tokio::time::timeout(
                    MHD_ATTEMPT_BUDGET,
                    establish_initial(&dialer, target, key, Carrier::Mhd),
                )
                .await;
                match attempt {
                    Ok((established, _)) if !established.is_empty() => {
                        choice.reached_mhd();
                        (Carrier::Mhd, dialer, established)
                    }
                    Ok((_, failure)) => {
                        let why = failure.unwrap_or_else(|| "no mhd session came up".to_owned());
                        if !choice.on_mhd_failure(&why) {
                            bail!("{why}, and the carrier is forced");
                        }
                        let (dialer, initial) = tcp_pool_start(dial, target, key).await?;
                        (Carrier::Tcp, dialer, initial)
                    }
                    Err(_) => {
                        if !choice.on_mhd_failure("mhd establishment timed out") {
                            bail!("mhd establishment timed out, and the carrier is forced");
                        }
                        let (dialer, initial) = tcp_pool_start(dial, target, key).await?;
                        (Carrier::Tcp, dialer, initial)
                    }
                }
            }
            Err(e) => {
                if !choice.on_mhd_failure(&format!("{e:#}")) {
                    return Err(e).context("the mhd dial failed and the carrier is forced");
                }
                let (dialer, initial) = tcp_pool_start(dial, target, key).await?;
                (Carrier::Tcp, dialer, initial)
            }
        }
    } else {
        let (dialer, initial) = tcp_pool_start(dial, target, key).await?;
        (Carrier::Tcp, dialer, initial)
    };
    let established = initial.len();
    info!(
        pool = %key,
        carrier = carrier.as_str(),
        tunnels = target,
        established,
        "pool-stats: tunnel pool established"
    );
    // The pool is told how to ask which carrier to establish *now*: after a
    // fallback, repairs dial TCP while the 60 s cooldown holds and offer mhd
    // again once it expires, instead of dialing the born carrier (or TCP
    // forever after a fallback) for the pool's whole life.
    let preferred: crate::transport::multiplex::PreferredCarrier = {
        let choice = Arc::clone(choice);
        Arc::new(move || choice.dial_preference())
    };
    Ok(Tunnels::Yamux(TunnelPool::with_choice(
        carrier,
        key.to_owned(),
        initial,
        target,
        Some(dialer),
        preferred,
        pins,
        PoolOptions::from_env().with_carrier_choice(Some(Arc::clone(choice))),
    )))
}

/// Dial the pool's tunnels, concurrently, and hand back the ones that came up,
/// plus the first failure's reason when any dial failed (the carrier fallback
/// names what actually went wrong instead of a generic sentence).
///
/// A partial result is not a failure: the pool repairs what is missing (its
/// dialer is the same closure), and a service that cannot reach *any* tunnel
/// says so on its first open — which is a better answer than refusing to start
/// a service whose server is briefly unreachable.
#[cfg(feature = "multiplex")]
async fn establish_initial(
    dialer: &crate::transport::multiplex::Dialer,
    target: usize,
    key: &str,
    carrier: Carrier,
) -> (
    Vec<(
        std::sync::Arc<dyn PoolLane>,
        tokio::sync::watch::Sender<bool>,
    )>,
    Option<String>,
) {
    let mut dials = tokio::task::JoinSet::new();
    for _ in 0..target {
        let dial = Arc::clone(dialer);
        dials.spawn(async move { dial(carrier).await });
    }
    let mut initial = Vec::with_capacity(target);
    let mut failures = 0usize;
    let mut first_failure: Option<String> = None;
    while let Some(joined) = dials.join_next().await {
        match joined {
            Ok(Ok(tunnel)) => initial.push(tunnel),
            Ok(Err(e)) => {
                failures += 1;
                let why = format!("{e:#}");
                debug!(pool = %key, carrier = carrier.as_str(), "tunnel establishment failed: {why}");
                first_failure.get_or_insert(why);
            }
            Err(e) => {
                failures += 1;
                let why = format!("tunnel establishment panicked: {e}");
                debug!(pool = %key, carrier = carrier.as_str(), "tunnel establishment panicked: {e}");
                first_failure.get_or_insert(why);
            }
        }
    }
    if failures > 0 {
        debug!(
            pool = %key,
            carrier = carrier.as_str(),
            failures,
            "some of the pool's tunnels did not come up; the pool will repair them"
        );
    }
    (initial, first_failure)
}

/// The closure a pool calls to add a tunnel.
///
/// mhd tunnels are established by dialing the resolved endpoint directly (the
/// carrier owns its own socket stack), TCP tunnels by the service's transport
/// — so a Noise-wrapped pool keeps its crypto, exactly as the initial
/// establishment did.
#[cfg(feature = "multiplex")]
async fn tunnel_dialer(
    transport: &Arc<ClientTransport>,
    data_addr: &AddrMaybeCached,
    session_nonce: Nonce,
    opts: &DataOpts,
    choice: &Arc<CarrierChoice>,
) -> Result<Dialer> {
    // The mhd arm is the only reader of these; a TCP-only build still keeps
    // the same dialer signature.
    #[cfg(not(feature = "mhd"))]
    let _ = (opts, choice);
    // Both carriers are built, and the pool says which one to use **per call**:
    // a repair asks for the carrier the endpoint prefers *now*, which is what
    // lets a pool that came up on mhd bring its replacement up on TCP after UDP
    // stops working.
    /// One carrier's dial, before the choice of which to call: the composite
    /// below is what the pool holds.
    type OneDialer = std::sync::Arc<
        dyn Fn() -> std::pin::Pin<
                Box<
                    dyn std::future::Future<Output = crate::transport::multiplex::DialResult>
                        + Send,
                >,
            > + Send
            + Sync,
    >;
    let tcp: OneDialer = {
        {
            let transport = Arc::clone(transport);
            let data_addr = data_addr.clone();
            Arc::new(move || {
                let transport = Arc::clone(&transport);
                let data_addr = data_addr.clone();
                Box::pin(async move {
                    establish_tunnel(&transport, &data_addr, session_nonce, "pool")
                        .await
                        .map_err(|e| format!("{e:#}"))
                })
            })
        }
    };
    #[cfg(feature = "mhd")]
    let mhd: OneDialer = {
        // Resolved once, at pool creation: an mhd growth must not block on
        // DNS inside the placement path.
        let remote_addr = {
            let mut probe = AddrMaybeCached::new(&opts.addr);
            probe.resolve().await.with_context(|| {
                format!("Failed to resolve the mhd data endpoint {}", opts.addr)
            })?;
            probe
                .socket_addr
                .ok_or_else(|| anyhow!("The mhd data endpoint {} resolved to nothing", opts.addr))?
        };
        let opts = opts.clone();
        let choice = Arc::clone(choice);
        Arc::new(move || {
            let opts = opts.clone();
            let choice = Arc::clone(&choice);
            Box::pin(async move {
                let attempt = tokio::time::timeout(
                    MHD_ESTABLISH_TIMEOUT,
                    establish_one_mhd_tunnel(remote_addr, session_nonce, &opts, "pool"),
                )
                .await;
                let result = attempt
                    .map_err(|_| "mhd tunnel establishment timed out".to_owned())?
                    .map_err(|e| format!("{e:#}"));
                if let Err(e) = &result {
                    // A repair that cannot bring mhd up is the same news the
                    // *initial* establishment reports, and it is the only
                    // news the endpoint's choice would otherwise never get:
                    // the pool's dialer is fixed to the carrier the pool was
                    // born on, so without this the client keeps believing a
                    // path that has since stopped carrying UDP is fine —
                    // and every other pool, lane and future session that
                    // dials that endpoint keeps paying for the attempt.
                    choice.on_mhd_failure(e);
                } else {
                    // The symmetric half, and the one a fallback needs: a
                    // tunnel that *did* come up on mhd says the path carries
                    // UDP again. Only the pool's first establishment reported
                    // that, so an endpoint that had fallen back stayed on TCP
                    // — in its state and in its logs — while mhd tunnels
                    // carried beside it.
                    choice.reached_mhd();
                }
                result
            })
        })
    };
    Ok(Arc::new(move |wanted: Carrier| match wanted {
        Carrier::Tcp => tcp(),
        // A build without the feature has no way to be asked for mhd
        // (`CarrierChoice::try_mhd` answers false), and TCP is then the only
        // carrier there is.
        #[cfg(feature = "mhd")]
        Carrier::Mhd => mhd(),
        #[cfg(not(feature = "mhd"))]
        Carrier::Mhd => tcp(),
    }))
}

/// Everything one pool's dialing needs, so the functions that build a dialer,
/// start a pool and fall back to TCP pass one thing rather than four.
#[cfg(feature = "multiplex")]
#[derive(Clone, Copy)]
struct PoolDial<'a> {
    transport: &'a Arc<ClientTransport>,
    data_addr: &'a AddrMaybeCached,
    session_nonce: Nonce,
    opts: &'a DataOpts,
    /// The endpoint's carrier decision, so a dialer's own failures are reported
    /// to the one place that knows what the path is doing (see the mhd arm of
    /// [`tunnel_dialer`]).
    choice: &'a Arc<CarrierChoice>,
}

/// A pool's start on TCP: its dialer (which repair keeps using) and the tunnels
/// that came up. The fallback's own half, and the only half a build without the
/// `mhd` feature ever runs.
#[cfg(feature = "multiplex")]
async fn tcp_pool_start(
    dial: PoolDial<'_>,
    target: usize,
    key: &str,
) -> Result<(
    Dialer,
    Vec<(
        std::sync::Arc<dyn PoolLane>,
        tokio::sync::watch::Sender<bool>,
    )>,
)> {
    let dialer = dial.dialer().await?;
    let (initial, _) = establish_initial(&dialer, target, key, Carrier::Tcp).await;
    Ok((dialer, initial))
}

#[cfg(feature = "multiplex")]
impl PoolDial<'_> {
    /// The dialer one carrier's tunnels are established with.
    async fn dialer(&self) -> Result<Dialer> {
        tunnel_dialer(
            self.transport,
            self.data_addr,
            self.session_nonce,
            self.opts,
            self.choice,
        )
        .await
    }
}

/// Timeout for one mhd tunnel establishment (session dial + optional Noise
/// handshake + hello/ack). UDP gives no connect error, so a blackholed
/// endpoint must not hang the control channel forever; on timeout the usual
/// control-channel retry loop rebuilds the pool.
#[cfg(all(feature = "multiplex", feature = "mhd"))]
const MHD_ESTABLISH_TIMEOUT: Duration = Duration::from_secs(10);

/// Dial one mhd lane and hand it to the pool.
///
/// The lane is the pool's unit: one connection, its own UDP socket, its own
/// packet-number space, and as many streams as visitors need. Establishment is
/// proved by a throwaway stream — the server reserves the lane's tunnel slot on
/// the first hello — so a pool never counts a lane the valve refused.
#[cfg(all(feature = "multiplex", feature = "mhd"))]
async fn establish_one_mhd_tunnel(
    remote_addr: SocketAddr,
    session_nonce: Nonce,
    opts: &DataOpts,
    service_name: &str,
) -> Result<(std::sync::Arc<dyn PoolLane>, watch::Sender<bool>)> {
    // The mhd arm reads `opts` only to take the service's Noise keys.
    #[cfg(not(feature = "noise"))]
    let _ = opts;
    #[cfg(feature = "noise")]
    let noise = opts.noise.clone();
    #[cfg(not(feature = "noise"))]
    let noise = None;
    let id = crate::transport::multiplex::next_tunnel_id();
    let lane = tokio::time::timeout(
        MHD_ESTABLISH_TIMEOUT,
        crate::transport::mhd::MhdLane::connect(remote_addr, id, noise, session_nonce),
    )
    .await
    .with_context(|| format!("Service {service_name}: mhd lane establishment timed out"))??;

    // The pool removes a lane by dropping this sender: closing the connection
    // is what releases the socket, the peer's state and the pump.
    let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
    let ending = std::sync::Arc::clone(&lane);
    tokio::spawn(async move {
        let _ = shutdown_rx.changed().await;
        PoolLane::mark_dead(&*ending);
    });
    let lane: std::sync::Arc<dyn PoolLane> = lane;
    Ok((lane, shutdown_tx))
}

// Runtime-resolved per-service UDP options. Validation fills the defaults;
// the fallbacks here only guard against a missed validation.
fn udp_buffer_size(s: &ClientServiceConfig) -> usize {
    s.udp_buffer_size
        .map_or(DEFAULT_UDP_BUFFER_SIZE, |v| v as usize)
}

/// Creation-time parameters for the per-service UDP hub, resolved once from
/// the service configuration per control-channel session.
struct UdpForwardParams {
    local_addr: String,
    buffer_size: usize,
    /// Local-backend failure counters for `/status` (the service's own cell).
    health: Arc<crate::status::ServiceHealth>,
}

/// One remote peer's forwarding state.
struct UdpVisitorRoute {
    /// Queue into the peer's forwarder task (datagrams bound for the local
    /// service), carrying the sojourn timestamp `CoDel` reads.
    inbound: mpsc::Sender<(Instant, Bytes)>,
    /// Data-channel writer currently carrying the peer's traffic.
    outbound: mpsc::Sender<UdpTraffic>,
    /// That channel's id, so moving the peer to another channel moves the
    /// tunnel's pinned count with it (D30).
    #[cfg(feature = "multiplex")]
    channel: u64,
}

/// UDP state shared by every data channel of one service session.
///
/// Peers are keyed by their source address: each peer gets exactly one local
/// forwarder socket for its whole session, and its outbound datagrams are
/// pinned to the data channel its inbound traffic arrives on. This keeps the
/// `(ip, port)` tuple the local service sees stable. Stateful UDP sessions
/// (`RakNet`, QUIC, `WireGuard`, ...) break when a proxy splits one peer
/// across several source ports — a per-data-channel peer map does exactly
/// that whenever the server re-shards the peer onto another channel.
struct UdpHub {
    params: UdpForwardParams,
    routes: RwLock<HashMap<SocketAddr, UdpVisitorRoute>>,
    /// Writers of the currently live data channels, used as the outbound
    /// fallback when a pinned channel died.
    channels: RwLock<Vec<mpsc::Sender<UdpTraffic>>>,
    next_channel: AtomicUsize,
    /// Source of this service session's data-channel ids: the UDP pin
    /// accounting's keys. Deliberately *not* `next_channel`, which is the
    /// writer round-robin cursor.
    #[cfg(feature = "multiplex")]
    next_channel_id: std::sync::atomic::AtomicU64,
    /// The session's pin accounting: which tunnel each channel's stream is on.
    /// In the direct build the handle is the unit type, so the field is never
    /// read there.
    #[cfg_attr(
        not(feature = "multiplex"),
        expect(dead_code, reason = "the direct build has no tunnels to pin a peer to")
    )]
    pins: Option<Arc<Pins>>,
}

impl UdpHub {
    fn new(params: UdpForwardParams, pins: Arc<Pins>) -> Self {
        UdpHub {
            params,
            routes: RwLock::new(HashMap::new()),
            channels: RwLock::new(Vec::new()),
            next_channel: AtomicUsize::new(0),
            #[cfg(feature = "multiplex")]
            next_channel_id: std::sync::atomic::AtomicU64::new(0),
            pins: Some(pins),
        }
    }

    /// Mint this hub's next data-channel id.
    #[cfg(feature = "multiplex")]
    fn next_channel_id(&self) -> u64 {
        self.next_channel_id
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    }

    /// Record that this data channel is a stream of `tunnel`, so a peer
    /// pinned to the channel pins that tunnel too (D30).
    #[cfg(feature = "multiplex")]
    fn bind_channel(&self, channel: u64, tunnel: usize) {
        if let Some(pins) = &self.pins {
            pins.bind(channel, tunnel);
        }
    }

    /// Forget a data channel that ended.
    #[cfg(feature = "multiplex")]
    fn unbind_channel(&self, channel: u64) {
        if let Some(pins) = &self.pins {
            pins.unbind(channel);
        }
    }

    async fn register_channel(&self, tx: mpsc::Sender<UdpTraffic>) {
        self.channels.write().await.push(tx);
    }

    async fn unregister_channel(&self, tx: &mpsc::Sender<UdpTraffic>) {
        self.channels.write().await.retain(|c| !c.same_channel(tx));
    }

    /// Forward one datagram from the server to the peer's local socket,
    /// creating the forwarder (and the route) on first sight, and pinning
    /// the delivering channel as the peer's outbound path.
    async fn deliver(
        me: Arc<UdpHub>,
        from: SocketAddr,
        data: Bytes,
        channel: mpsc::Sender<UdpTraffic>,
        channel_id: u64,
    ) {
        {
            let mut routes = me.routes.write().await;
            if let Some(route) = routes.get_mut(&from) {
                #[cfg(feature = "multiplex")]
                {
                    repin(me.pins.as_deref(), route, channel, channel_id);
                }
                #[cfg(not(feature = "multiplex"))]
                {
                    route.outbound = channel;
                }
                if let Err(e) = route.inbound.try_send((Instant::now(), data)) {
                    debug!("UDP forwarder queue full for {from}, dropping a datagram: {e}");
                }
                return;
            }
        }
        // First datagram from this peer: bind its dedicated local socket
        // outside the lock, then insert the route. Another channel may have
        // created the peer in the meantime; reuse that forwarder.
        let socket = match udp_connect(&me.params.local_addr).await {
            Ok(s) => s,
            Err(e) => {
                let error = format!(
                    "Failed to connect to the local UDP service at {}: {e:#}",
                    me.params.local_addr
                );
                debug!("{error}");
                me.params.health.note_failure(error);
                return;
            }
        };
        let mut routes = me.routes.write().await;
        if let Some(route) = routes.get_mut(&from) {
            // Lost the race; drop our freshly bound socket and reuse the
            // existing forwarder.
            drop(socket);
            #[cfg(feature = "multiplex")]
            {
                repin(me.pins.as_deref(), route, channel, channel_id);
            }
            #[cfg(not(feature = "multiplex"))]
            {
                route.outbound = channel;
            }
            if let Err(e) = route.inbound.try_send((Instant::now(), data)) {
                debug!("UDP forwarder queue full for {from}, dropping a datagram: {e}");
            }
        } else {
            let (inbound_tx, inbound_rx) = mpsc::channel(UDP_QUEUE_SIZE);
            debug!("New UDP peer {from}, binding a local forwarder socket");
            tokio::spawn(run_udp_forwarder(
                socket,
                inbound_rx,
                Arc::clone(&me),
                from,
                inbound_tx.clone(),
                channel_id,
            ));
            routes.insert(
                from,
                UdpVisitorRoute {
                    inbound: inbound_tx.clone(),
                    outbound: channel,
                    #[cfg(feature = "multiplex")]
                    channel: channel_id,
                },
            );
            #[cfg(feature = "multiplex")]
            if let Some(pins) = me.pins.as_deref() {
                pins.update(channel_id, true);
            }
            if let Err(e) = inbound_tx.try_send((Instant::now(), data)) {
                debug!("UDP forwarder queue full for {from}, dropping a datagram: {e}");
            }
        }
    }

    /// Push one datagram from the local service towards the peer: onto the
    /// pinned channel when it lives, otherwise onto any live channel.
    ///
    /// Queues are written with `try_send` only: a slow path drops datagrams
    /// instead of stalling this peer's socket — and with it every other peer
    /// sharing the channel.
    async fn send_outbound(
        &self,
        from: SocketAddr,
        mut t: UdpTraffic,
        #[cfg_attr(
            not(feature = "multiplex"),
            expect(
                unused_variables,
                reason = "direct data channels have no tunnel to pin a peer to"
            )
        )]
        channel_id: u64,
    ) {
        let pinned = self
            .routes
            .read()
            .await
            .get(&from)
            .map(|r| r.outbound.clone());
        if let Some(tx) = pinned {
            match tx.try_send(t) {
                Ok(()) => return,
                Err(TrySendError::Full(_)) => {
                    debug!("UDP outbound queue full for {from}, dropping a datagram");
                    return;
                }
                Err(TrySendError::Closed(back)) => {
                    // Pinned channel died; fall back below.
                    t = back;
                }
            }
        }

        let fallback = {
            let channels = self.channels.read().await;
            if channels.is_empty() {
                debug!("No live UDP data channel, dropping a datagram for {from}");
                return;
            }
            let idx = self.next_channel.fetch_add(1, Ordering::Relaxed) % channels.len();
            channels[idx].clone()
        };
        // Re-pin so subsequent datagrams stop hitting the dead channel.
        let mut routes = self.routes.write().await;
        if let Some(route) = routes.get_mut(&from) {
            #[cfg(feature = "multiplex")]
            {
                repin(self.pins.as_deref(), route, fallback.clone(), channel_id);
            }
            #[cfg(not(feature = "multiplex"))]
            {
                route.outbound = fallback.clone();
            }
        }
        drop(routes);
        if let Err(e) = fallback.try_send(t) {
            debug!("Dropped a UDP datagram for {from}: {e}");
        }
    }
}

/// Move a peer's route onto `channel`: the tunnel it was pinned to loses one
/// pinned peer, the new one gains it (D30).
///
/// Without the `multiplex` feature there are no tunnels to pin, so the route
/// pointer moves and nothing else.
#[cfg(feature = "multiplex")]
fn repin(
    pins: Option<&crate::transport::multiplex::PinRegistry>,
    route: &mut UdpVisitorRoute,
    channel: mpsc::Sender<UdpTraffic>,
    channel_id: u64,
) {
    if route.channel != channel_id {
        if let Some(pins) = pins {
            pins.update(route.channel, false);
            pins.update(channel_id, true);
        }
        route.channel = channel_id;
    }
    route.outbound = channel;
}

#[instrument(skip_all)]
async fn run_data_channel_for_udp<S>(conn: S, hub: Arc<UdpHub>) -> Result<()>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    debug!("New data channel starts forwarding");
    // The channel's id, so a peer routed onto it pins the tunnel its stream
    // lives on. Direct data channels have no tunnel, hence the zero.
    #[cfg(feature = "multiplex")]
    let channel_id = hub.next_channel_id();
    #[cfg(not(feature = "multiplex"))]
    let channel_id = 0u64;
    let (wr_tx, mut wr_rx) = mpsc::channel::<UdpTraffic>(UDP_QUEUE_SIZE);
    hub.register_channel(wr_tx.clone()).await;

    let (mut rd, mut wr) = io::split(conn);

    // Keep sending datagrams the hub routes to this channel to the server.
    // The scratch buffer is reused across packets: each datagram is framed
    // into it once and emitted with a single write (single Noise record).
    let writer_hub = Arc::clone(&hub);
    tokio::spawn(async move {
        let mut scratch =
            BytesMut::with_capacity(MAX_UDP_HEADER_LEN + writer_hub.params.buffer_size);
        while let Some(t) = wr_rx.recv().await {
            trace!("outbound {:?}", t);
            if let Err(e) = UdpTraffic::write_frame(&mut wr, &mut scratch, t.from, &t.data)
                .await
                .with_context(|| "Failed to forward UDP traffic to the server")
            {
                debug!("{:?}", e);
                break;
            }
        }
    });

    let res = udp_read_loop(&mut rd, &hub, &wr_tx, channel_id).await;

    // Leave the channel registry (and drop our queue sender) whether the
    // read loop failed or the stream simply ended.
    hub.unregister_channel(&wr_tx).await;
    res
}

/// The read side of one UDP data channel: frame datagrams coming from the
/// server and hand each to its peer's forwarder through the hub.
async fn udp_read_loop<S>(
    rd: &mut S,
    hub: &Arc<UdpHub>,
    wr_tx: &mpsc::Sender<UdpTraffic>,
    channel_id: u64,
) -> Result<()>
where
    S: tokio::io::AsyncRead + Unpin,
{
    loop {
        // Read a packet from the server. `Ok(None)` means an oversized packet
        // was dropped; the stream stays in sync, so just keep going.
        let hdr_len = rd.read_u8().await?;
        let Some(packet) = UdpTraffic::read(rd, hdr_len, hub.params.buffer_size)
            .await
            .with_context(|| "Failed to read UDPTraffic from the server")?
        else {
            continue;
        };
        UdpHub::deliver(
            Arc::clone(hub),
            packet.from,
            packet.data,
            wr_tx.clone(),
            channel_id,
        )
        .await;
    }
}

/// Run the local socket of one remote peer.
///
/// Datagrams from the server are sent to the local service through this
/// socket — one socket per peer for the peer's whole session, so the local
/// service observes a stable source port. Replies are tagged with the
/// peer's address and pushed onto the pinned data channel, falling back to
/// any live channel when that one died.
#[instrument(skip_all, fields(from))]
async fn run_udp_forwarder(
    s: UdpSocket,
    mut inbound_rx: mpsc::Receiver<(Instant, Bytes)>,
    hub: Arc<UdpHub>,
    from: SocketAddr,
    my_inbound: mpsc::Sender<(Instant, Bytes)>,
    channel_id: u64,
) {
    debug!("Forwarder created");
    let mut buf = BytesMut::zeroed(hub.params.buffer_size);
    // The peer's own pace: the largest gap between two datagrams observed so
    // far. The mapping lifetime is a multiple of it (see udp_lifetime), so a
    // steady game session keeps its source port and a scanner does not.
    let mut last_seen = Instant::now();
    let mut max_gap = Duration::ZERO;

    loop {
        tokio::select! {
            // Receive from the server
            data = inbound_rx.recv() => {
                match data {
                    Some((enqueued, data)) => {
                        let now = Instant::now();
                        max_gap = max_gap.max(now.duration_since(last_seen));
                        last_seen = now;
                        if enqueued.elapsed() > UDP_CODEL_TARGET {
                            // CoDel: a datagram that waited past the sojourn
                            // target is dropped, not delivered late.
                            trace!("UDP CoDel drop for {from}: {:?}", enqueued.elapsed());
                            continue;
                        }
                        if let Err(e) = s.send(&data).await {
                            debug!("Failed to send to the local UDP service: {e:#}");
                            break;
                        }
                    }
                    None => break,
                }
            },

            // Receive from the service
            val = s.recv(&mut buf) => {
                // A reply longer than `udp_buffer_size` is delivered as its
                // prefix on both platforms; on Windows the kernel reports that
                // as `WSAEMSGSIZE` instead of a short read (see `datagram_len`).
                // The socket is connected, so no address is lost by reading the
                // error that way.
                let Ok(len) = datagram_len(val, buf.len()) else {
                    break;
                };

                let now = Instant::now();
                max_gap = max_gap.max(now.duration_since(last_seen));
                last_seen = now;
                let t = UdpTraffic{
                    from,
                    data: Bytes::copy_from_slice(&buf[..len])
                };

                hub.send_outbound(from, t, channel_id).await;
            },

            // No traffic for this peer's adaptive lifetime: give the mapping
            // (and the local source port) back.
            () = time::sleep(udp_lifetime(max_gap)) => {
                break;
            }
        }
    }

    // Remove the route only if it still points at this forwarder: another
    // forwarder may have taken over while we were exiting.
    let mut routes = hub.routes.write().await;
    if routes
        .get(&from)
        .is_some_and(|r| r.inbound.same_channel(&my_inbound))
    {
        routes.remove(&from);
    }

    debug!("Forwarder dropped");
}

/// Build the per-service UDP hub for a UDP service session: every data
/// channel registers with it, and every remote peer keeps one local
/// forwarder socket regardless of which channel carries it (session
/// affinity, see `UdpHub`). TCP services get `None`.
fn build_udp_hub(
    service: &ClientServiceConfig,
    pins: Arc<Pins>,
    health: Arc<crate::status::ServiceHealth>,
) -> Option<Arc<UdpHub>> {
    match service.service_type {
        ServiceType::Udp => Some(Arc::new(UdpHub::new(
            UdpForwardParams {
                local_addr: service.local_addr.clone(),
                buffer_size: udp_buffer_size(service),
                health,
            },
            pins,
        ))),
        ServiceType::Tcp | ServiceType::Transparent => None,
    }
}

/// A visitor connection could not be opened to the service's local backend.
///
/// A typed error so the data-channel task that holds the service's `/status`
/// counters can recognise and count it after the forwarding path has returned
/// it: the visitor sees a closed connection, the log line stays `DEBUG`, and
/// until this counter existed the operator had nothing at all.
#[derive(Debug)]
struct LocalBackendFailure {
    message: String,
}

impl std::fmt::Display for LocalBackendFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for LocalBackendFailure {}

/// Spawn one requested data channel: a stream off the tunnel pool when the
/// service multiplexes its data plane, a fresh transport connection
/// otherwise. `stripe` is `Some` only for a channel the server asked for as one
/// stripe of a named group (`CreateDataChannelForStripe`); each channel
/// then joins its stripe group when the server labels it with
/// `StartForwardStripedTcp` (see [`crate::stripe`]).
fn spawn_data_channel(
    args: Arc<RunDataChannelArgs>,
    #[cfg_attr(
        not(feature = "multiplex"),
        expect(
            unused_variables,
            reason = "without the multiplex feature the data plane is always direct"
        )
    )]
    tunnel: Option<&Tunnels>,
    #[cfg_attr(
        not(feature = "multiplex"),
        expect(
            unused_variables,
            reason = "without the multiplex feature no pool exists to place a stripe on"
        )
    )]
    stripe: Option<StripeOpen>,
    #[cfg_attr(
        not(feature = "multiplex"),
        expect(
            unused_variables,
            reason = "without the multiplex feature the data plane is always direct"
        )
    )]
    queued_at: std::time::Instant,
) {
    #[cfg(feature = "multiplex")]
    let tunnel = tunnel.cloned();
    // How long the task waited before its first poll. A spawned task that is
    // not scheduled for a second is a runtime that is saturated, and the wait is
    // otherwise attributed to the carrier — which is why it is measured here,
    // where the spawn happens, and not inside the open.
    //
    // It is handed to the open so that the three waits a visitor can pay are one
    // line and not three: `started_us` is spawn to first poll, `open_us` is the
    // pool's placement plus the lane-level open, and `ready_us` is the whole of
    // it through the prologue. At a hundred milliseconds each of them reported
    // nothing on a cell whose tail is twenty — the same four-times-too-coarse
    // mistake the pairing and opening lines were corrected for — so all three
    // are now read at five.
    let spawned = std::time::Instant::now();
    let is_claim = matches!(
        args.service.service_type,
        crate::config::ServiceType::Transparent
    );
    let claim_service = args.service_id;
    tokio::spawn(
        async move {
            // Only the multiplexed path consumes this: a direct channel has no
            // pool to place and no prologue to write, so the whole wait it can
            // pay is the dial itself.
            #[cfg(feature = "multiplex")]
            let started_us = u64::try_from(spawned.elapsed().as_micros()).unwrap_or(u64::MAX);
            #[cfg(not(feature = "multiplex"))]
            let _ = spawned;
            // Without the multiplex feature a direct channel still names the
            // group, because the server's queue serves both carriers.
            #[cfg(feature = "multiplex")]
            let group = stripe.map_or(0, |request| request.group);
            #[cfg(not(feature = "multiplex"))]
            let group = 0;
            let health = Arc::clone(&args.health);
            let res = {
                #[cfg(feature = "multiplex")]
                match tunnel {
                    Some(t) => run_mux_data_channel(&args, t, stripe, started_us, queued_at).await,
                    None => run_data_channel(args, group).await,
                }
                #[cfg(not(feature = "multiplex"))]
                run_data_channel(args, group).await
            };
            if let Err(e) = res.with_context(|| "Failed to run the data channel") {
                // A visitor whose connection could not reach the local backend
                // is counted on the service for `/status`; the visitor only sees
                // an empty reply and the log line below is DEBUG.
                if let Some(failure) = e
                    .chain()
                    .find_map(|cause| cause.downcast_ref::<LocalBackendFailure>())
                {
                    health.note_failure(failure.to_string());
                }
                // One visitor connection's life, and its end: the log line for
                // a dead local service is this one, so the level has to be the
                // per-connection one. A *failed request* is visible to the
                // visitor; the operator needs the cause only when debugging.
                //
                // A **claim's lane is not a visitor connection**: when it fails,
                // the claim has lost part of its whole data plane, and a silent
                // failure is what let a claim sit with no lanes for twenty
                // minutes in the first bench-standard record (`HANDOFF.md` §4 I).
                // The reason is the one thing the operator cannot infer, so a
                // lane's failure says so.
                if is_claim {
                    warn!(
                        service = %claim_service,
                        "a transparent claim's data channel failed: {e:#}"
                    );
                } else {
                    // The group is what a carrier move needs: a channel that failed
                    // for the group the re-pair asked for is the difference between
                    // "the open broke" and "the open arrived and was never paired".
                    debug!(group, "{:#}", e);
                }
            }
        }
        .instrument(Span::current()),
    );
}

/// Handle of a control session: the client's only way to reach one endpoint's
/// connection.
///
/// Dropping it does not stop the session — [`Self::shutdown`] does — so a
/// service that hot-reloads away cannot take the connection down by accident.
struct ClientSessionHandle {
    req_tx: mpsc::UnboundedSender<SessionRequest>,
    shutdown_tx: oneshot::Sender<u8>,
}

impl ClientSessionHandle {
    /// Ask the session to register (or re-register) one service.
    fn register(&self, slot: Box<ServiceSlot>) {
        // A send failure means the session stopped: a fatal error already
        // told the operator why, and there is nothing left to register on.
        let _ = self.req_tx.send(SessionRequest::Register(slot));
    }

    /// Ask the session to drop one service.
    fn deregister(&self, id: ServiceId) {
        let _ = self.req_tx.send(SessionRequest::Deregister(id));
    }

    fn shutdown(self) {
        // A send failure shows that the session has already stopped.
        let _ = self.shutdown_tx.send(0u8);
    }
}

/// An error no retry can fix: the two ends speak different dialects, the
/// server never answered the hello, or its declared heartbeat cadence makes
/// the configured timeout unsatisfiable. Retrying would only hide it, so the
/// session stops and says so instead (a human has to act).
#[derive(Debug)]
struct SessionFatal(String);

impl std::fmt::Display for SessionFatal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SessionFatal {}

/// The shortest heartbeat timeout that survives a server declaring
/// `interval`: two missed beats plus slack, never below 10 s. `None` when the
/// server declares no cadence (`interval == 0`), which means there is nothing
/// to time out (D11).
fn derived_heartbeat_floor(interval: u64) -> Option<Duration> {
    (interval != 0).then(|| {
        Duration::from_secs(interval.saturating_mul(2).saturating_add(5))
            .max(Duration::from_secs(10))
    })
}

/// Resolve one session's heartbeat timeout from the cadence the server
/// declared and the client-wide constraint.
///
/// The floor is `max(10 s, 2 × interval + 5 s)` — two missed beats plus slack
/// — and a configured timeout *below* it would declare a healthy server dead,
/// so it is refused with both numbers instead of obeyed (D11). A configured
/// timeout at or above the floor wins (it is the operator's explicit choice),
/// and `Some(0)` disables the check outright. Unset means "derive it".
fn resolve_heartbeat_timeout(interval: u64, default: Option<u64>) -> Result<Option<Duration>> {
    // An explicit 0 disables the check, whatever the server declares.
    if default == Some(0) {
        return Ok(None);
    }
    let floor = derived_heartbeat_floor(interval);
    let Some(configured) = default.map(Duration::from_secs) else {
        return Ok(floor);
    };
    if let Some(floor) = floor
        && configured < floor
    {
        return Err(SessionFatal(format!(
            "the server declares a {interval} s heartbeat, which needs at least {} s; \
             you configured {} s",
            floor.as_secs(),
            configured.as_secs()
        ))
        .into());
    }
    Ok(Some(configured))
}

/// The fatal error for a server that did not answer the hello at all.
///
/// This is what an older server does to this client: it reads the version
/// byte, fails its own check and closes without a reply. Naming the dialect
/// and the likely cause is the whole point — the alternative is a client that
/// looks healthy while none of its services are reachable. The interop matrix
/// greps the client's log for exactly this statement.
fn unanswered_hello_error(remote_addr: &str, cause: &anyhow::Error) -> anyhow::Error {
    SessionFatal(format!(
        "{cause:#}. The server at {remote_addr} closed the connection before answering the hello: \
         this client speaks protocol v{CURRENT_PROTO_VERSION}, so the server is likely older than \
         this client. Upgrade the server first, or run a client of the server's version."
    ))
    .into()
}

/// Sleep for the session's heartbeat timeout, or forever when it has none.
async fn wait_for_heartbeat(timeout: Option<Duration>) {
    match timeout {
        Some(t) => time::sleep(t).await,
        None => std::future::pending().await,
    }
}

/// Sleep until a transiently refused service is due for its next registration
/// attempt, or forever when no service is waiting.
async fn wait_for_service_retry(at: Option<Instant>) {
    match at {
        Some(at) => time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

/// Release a data channel's tunnel-pool handle before the channel awaits its
/// traffic. The parameter is taken by value so the clone really is dropped: a
/// persistent channel (a UDP worker) that kept it would hold the pool of a
/// previous session open after a reconnect. A build without `multiplex` has no
/// pool to release (the placeholder is zero-sized), so it calls nothing here.
#[cfg(feature = "multiplex")]
fn release_pool(pool: Option<Tunnels>) {
    drop(pool);
}

/// One service as its session holds it.
struct ServiceEntry {
    slot: Box<ServiceSlot>,
    state: ServiceState,
    /// The server's refusal reason when [`ServiceState::Rejected`] is set.
    /// Kept for the status answer so an operator can see why a service is
    /// down without reading the log from startup.
    last_error: Option<String>,
    /// When a *transient* refusal is retried; `None` unless the service is
    /// [`ServiceState::Rejected`] for a condition that can clear on its own.
    ///
    /// A policy refusal leaves this `None`: no retry can satisfy `allow_ports`
    /// or enable a server feature, so only a reconnect (a server restart or a
    /// relaxed policy) or a config reload replays it.
    retry_at: Option<Instant>,
    /// Consecutive transient refusals in this outage: the index into the
    /// retry backoff. Reset when the service becomes active, when a reconnect
    /// replays it, and when a `ServiceDropped` asks for it again.
    retry_attempts: u32,
}

/// The lifecycle of one service inside its session (D2): a service the server
/// refuses stops on its own, and the session and its siblings carry on.
enum ServiceState {
    /// Handed to the session, not yet answered by the server.
    Registering,
    /// Registered: the server bound the public endpoint and this side keeps
    /// its configured data channels open.
    Active(Box<ActiveService>),
    /// The server refused the registration. A **policy** refusal is terminal
    /// until something replays it (a reconnect, which brings a server that may
    /// have restarted with a wider policy, or a `ServiceDropped`, or a config
    /// reload); a **transient** refusal — a bind conflict or an address another
    /// service still claims — is retried with backoff through
    /// [`ServiceEntry::retry_at`].
    Rejected,
}

/// How long a transiently refused service waits before its first retry.
///
/// The server's own `bind_with_retry` already absorbs a five-second teardown
/// race before it answers a refusal, so this is the *client's* pace after a
/// settled refusal, not a second server-side grace window.
const SERVICE_RETRY_BASE: Duration = Duration::from_secs(1);

/// The cap of that backoff: a port somebody else holds stays refused, and the
/// operator reads it from the status error rather than from a log flood.
const SERVICE_RETRY_MAX: Duration = Duration::from_secs(30);

/// The wait before retry `attempts` (1-based): 1, 2, 4, 8, 16, 30, 30, ...
fn service_retry_backoff(attempts: u32) -> Duration {
    let shift = attempts.saturating_sub(1).min(5);
    SERVICE_RETRY_BASE
        .saturating_mul(1u32 << shift)
        .min(SERVICE_RETRY_MAX)
}

/// Whether a server refusal names a condition that can clear without this
/// client's configuration changing, so a retry is worth scheduling.
///
/// The wire carries the server's own sentence (`Ack::RegisterRejected(String)`),
/// not a class, so the client classifies on what the server said. Only the
/// conditions known to clear are listed: a port another service or process
/// holds, the mhd listener's bind racing the previous server's teardown, and a
/// transparent address another registration still claims. Everything else is
/// policy — `allow_ports`, a missing `[server.transparent]`, a device the
/// operator has to prepare — and retrying a policy refusal forever would hide
/// the one thing the operator has to fix.
fn rejection_is_retryable(reason: &str) -> bool {
    reason.contains("is already in use")
        || reason.contains("is already claimed by another transparent service")
        || reason.contains("Failed to bind the mhd data listener")
}

/// The lanes one carrier's claims hold, and the allocator that moves them.
///
/// A lane is a claim's carrier connection — one per lane, because a claim never
/// multiplexes. The configuration gives every claim of a carrier an equal share
/// of the operator's budget, which is the right *starting* point and the wrong
/// steady state: a claim carrying ten flows on one connection and a claim
/// carrying nothing have no use for the same number of connections. Once a
/// second this pool looks at what each claim's lanes are carrying and moves at
/// most one idle lane from a claim that can spare one to a claim carrying more
/// flows than it has lanes ([`crate::transparent::lanes`] owns the rule; this is
/// the runtime that reads the hubs and dials).
///
/// Two properties make it safe:
///
/// - a lane is asked to end **only when it holds no flow at all**, which is the
///   condition the hub re-checks under its own lock, and no flow ever moves —
///   so lending cannot reorder anything;
/// - the receiver's lane is dialed only after the donor's lane has actually
///   ended, so the pair never holds more carrier connections than the budget at
///   any instant: the server's `max_tunnels` valve, and the
///   operator's bill, both see a swap rather than a growth.
///
/// The allocator redistributes what the configuration gave these claims; it does
/// not invent lanes the configuration never allocated. That keeps the operator's
/// `tunnels` the number that decides how many connections exist, with the
/// *division* of them left to what the traffic turns out to be.
#[cfg(mh_l3_client)]
struct LanePool {
    /// Whether lending is on for this client (`[transparent.data].lend`).
    ///
    /// Off means the equal split stands: the pool still tracks its claims (the
    /// replacement bookkeeping is the same), it just never moves a lane.
    lend: bool,
    /// When this pool started, for the diagnostic switch below.
    started: std::time::Instant,
    /// Whether the one diagnostic switch has been made.
    switched: std::sync::atomic::AtomicBool,
    /// Drains this pool has asked for, with when it asked: a lane whose drain
    /// never becomes ready is called off rather than left unusable.
    draining: std::sync::Mutex<HashMap<(ServiceId, LaneId), std::time::Instant>>,
    /// When each claim's data plane was last rebuilt and how many times its endpoint
    /// had moved carriers at that moment, **by endpoint** — not on the claim entry,
    /// which is thrown away by the very rebuild it would have to pace.
    ///
    /// On the entry the cooldown was reset by re-registration, so a claim that could
    /// not keep a lane rebuilt on every tick: measured 2026-11-23, forty-nine
    /// rebuilds in six minutes, and a claim that is always registering never settles
    /// long enough to carry. The switch count is what makes a rebuild *worth it*: a
    /// carrier move is a new chance, and a claim with no lane only gets one rebuild
    /// per chance (`HANDOFF.md` §4 I).
    restarted: std::sync::Mutex<HashMap<Endpoint, (std::time::Instant, u32)>>,
    /// Per lane slot: what its peer last reported and what this end last handed it.
    silence: std::sync::Mutex<HashMap<(Endpoint, usize), LaneSilence>>,
    /// Per claim: how many frames its lanes have refused for want of queue space, and
    /// since when that has been happening.
    backpressure: std::sync::Mutex<HashMap<Endpoint, (u64, std::time::Instant)>>,
    /// When a lane last moved between claims, from a mutex-guarded cell: the
    /// allocator's ticks are one thread, but the field is written from a `&self`.
    last_lend: std::sync::Mutex<std::time::Instant>,
    /// When each claim was last rebuilt **for stalling** (backpressure or a rate
    /// collapse), on its own clock so the two triggers cannot spend the lane-less
    /// rebuild's permission.
    restarted_stalled: std::sync::Mutex<HashMap<Endpoint, std::time::Instant>>,
    /// Per claim: its peak delivery rate, the last rate, and since when it has been far
    /// below that peak.
    rate: std::sync::Mutex<HashMap<Endpoint, Rate>>,
    /// Claims that have carried traffic at least once since they were registered.
    ///
    /// The claim-wide fallback needs it: a claim that has **never** carried anything is
    /// starting, not broken, and moving its endpoint then cost the first stage of every
    /// run a second of p99 (measured 2026-11-24) — a repair that damages the healthy case
    /// is not a repair.
    carried: std::sync::Mutex<std::collections::HashSet<Endpoint>>,
    /// The previous tick's per-lane cumulative counters, so a tick is a window
    /// rather than a lifetime: `(peer offered, peer refused, this end injected)`.
    carrier_sample: std::sync::Mutex<HashMap<(Endpoint, LaneId), LaneSample>>,
    /// Consecutive ticks each claim has been judged to be losing traffic on the
    /// carrier it rides. One second of loss is a burst; the rule waits for
    /// [`CARRIER_CONFIRM_TICKS`] of them before it moves a lane.
    carrier_streak: std::sync::Mutex<HashMap<Endpoint, u32>>,
    /// Where an ask goes (the session owns the writer), and where its answer
    /// arrives (the peer's half of the agreement).
    req_tx: mpsc::UnboundedSender<SessionRequest>,
    drain_state: Arc<LaneDrainState>,
    /// The claims of this pool, by claimed endpoint.
    claims: std::sync::Mutex<HashMap<Endpoint, ClaimEntry>>,
}

/// How long a lane drain may wait for the peer's answer before it is called
/// off. The peer answers as soon as its own flows in the lane are gone, and a
/// flow that outlives this budget is one the drain must not wait for: a lane
/// nobody may use is worse than the carrier the drain was trying to leave.
#[cfg(mh_l3_client)]
const DRAIN_BUDGET: std::time::Duration = std::time::Duration::from_secs(30);

/// The wait before a claim's next lane dial, after `attempts` without one.
///
/// One second, doubling, capped by [`LANE_DIAL_BACKOFF_MAX`]: a claim that lost
/// its lane to a network condition recovers within a second of the condition
/// ending, and a claim that cannot get one at all costs a line a second at most
/// (and, after [`LANE_DIAL_WARN_AFTER`], not even that).
#[cfg(mh_l3_client)]
fn lane_dial_backoff(attempts: u32) -> std::time::Duration {
    let shift = attempts.saturating_sub(1).min(5);
    std::time::Duration::from_secs(1 << shift).min(LANE_DIAL_BACKOFF_MAX)
}

/// How many consecutive ticks a claim must be judged to be losing traffic on
/// the carrier it rides before a lane is handed over.
///
/// One second of loss is a burst — a visitor's blast, a queue that filled for a
/// moment — and moving a lane for it would trade a transient for a drain. Three
/// ticks is the order the lending allocator's own tick works at, and the move
/// itself is rate-limited again by
/// [`crate::transport::carrier::SWITCH_COOLDOWN`].
#[cfg(mh_l3_client)]
const CARRIER_CONFIRM_TICKS: u32 = 3;

/// The longest a claim with no lane waits between dial attempts.
///
/// A claim that cannot get a lane used to ask on every tick — one `INFO` line a
/// second for as long as the condition lasted, and (with the old `dial`, which
/// raised the want on every attempt) an ever-growing want. The wait doubles from
/// a second to this, and the attempt after [`LANE_DIAL_WARN_AFTER`] says so once.
#[cfg(mh_l3_client)]
const LANE_DIAL_BACKOFF_MAX: std::time::Duration = std::time::Duration::from_secs(30);

/// Failed lane dials after which a claim with no lane stops trying to patch
/// itself and asks for its whole data plane to be rebuilt.
///
/// Four attempts span fifteen seconds of the backoff: long enough that a claim
/// joining a cold carrier is not rebuilt for nothing, short enough that a blocked
/// carrier's twenty dead minutes become one reconnect.
#[cfg(mh_l3_client)]
const LANE_RESTART_AFTER: u32 = 4;

/// The least time between two rebuilds of the same claim.
///
/// Short, because the *evidence* is the carrier's own switch count: a rebuild is
/// worth one attempt per chance, and a new chance is a carrier move, not thirty
/// seconds of wall clock. The clock only keeps a claim that can never get a lane
/// from rebuilding in a tight loop — measured 2026-11-23, without any pacing it did
/// so forty-nine times in six minutes, and a claim that is always registering never
/// settles long enough to carry (`HANDOFF.md` §4 I).
#[cfg(mh_l3_client)]
const LANE_RESTART_COOLDOWN: std::time::Duration = std::time::Duration::from_secs(10);

/// The pool's own age before any claim may be rebuilt.
///
/// A session's first half minute is the coldest state there is: the carrier's pool is
/// being built, the claims' first lanes are dialling, and a dial that fails in that
/// window is the normal shape of a start. Rebuilding there cost the *first* stage
/// three quarters of its samples (measured 2026-11-24) — a repair that damages the one
/// stage every run begins with.
#[cfg(mh_l3_client)]
const LANE_REBUILD_GRACE: std::time::Duration = std::time::Duration::from_secs(30);

/// The pause between a rebuilt claim's deregistration and its registration.
///
/// A deregistration is asynchronous on the server: its claim's task ends when its
/// channel set does, and a registration inside that window opens lanes that join on
/// both ends and carry nothing (`HANDOFF.md` §4 I). The same order as the server's own
/// replacement backoff, and a constant of its own rather than the prologue budget,
/// which only exists in an `mhd` build.
#[cfg(mh_l3_client)]
const LANE_RESTART_PAUSE: std::time::Duration = std::time::Duration::from_millis(300);

/// How long a rebuilt service ignores the server's drop report for the data
/// plane that just ended.
///
/// A local rebuild deregisters the old claim, which makes its transparent task
/// return and report `ServiceDropped`. That report describes the old handle and
/// can arrive after the new registration's verdict. Re-registering on it
/// replaces the fresh handle with another one and strands the claim; the
/// nine-minute reproduction logged that second register and then `early eof`
/// for ever. The grace covers the asynchronous teardown without hiding a
/// failure of the new data plane for more than a moment.
const REBUILD_DROP_GRACE: std::time::Duration = std::time::Duration::from_secs(2);

/// Whether a drop report at `now` still belongs to the data plane rebuilt at
/// `at`. A future timestamp is treated as just rebuilt too: the safe answer is
/// to ignore the report.
fn within_rebuild_grace(at: std::time::Instant, now: std::time::Instant) -> bool {
    now.saturating_duration_since(at) < REBUILD_DROP_GRACE
}

/// The least time between two lanes moving between claims.
///
/// Lending is a *slow* policy — where a lane should live, not what to do about a packet
/// — and moving one retires the donor's idle lane and dials for the receiver, so a donor
/// is a lane short immediately afterwards. Without this window the two claims hand the
/// same lane back and forth (`HANDOFF.md` §4 I.1).
#[cfg(mh_l3_client)]
const LEND_COOLDOWN: std::time::Duration = std::time::Duration::from_secs(10);

/// How long every lane of a claim may be fed and silent before the claim's own carrier
/// is judged broken and the endpoint moved.
///
/// The carrier reports each lane's counters to the other end every second, so "fed and
/// silent" is a lane written into a void. Per lane that is hopeless (retiring them
/// during a block churns the claim); **per claim it is a statement about the carrier**,
/// which is the granularity the choice is made at: all of this claim's lanes are up,
/// all of them are fed, none of them hears anything back, and the carrier believes its
/// path is up. Then the endpoint moves once and the claim is rebuilt on the new carrier
/// (`HANDOFF.md` §4 I).
///
/// **Five seconds was too short, and it rebuilt healthy claims.** A TCP stream
/// on a lossy path legitimately stops handing its peer new bytes for several
/// seconds while its window closes and reopens, so the peer's `offered` counter
/// stands still for reasons that are not the carrier's. Measured on the release
/// sweep's tunnel leg (2026-12-10): one claim rebuilt six times in thirty
/// minutes, each rebuild re-pairing the visitor's streams, and two of the
/// `l3` arm's eighteen stages then carried no bulk at all because their
/// `iperf3` could not open its data streams through the claim while it was
/// rebuilding (`HANDOFF-archive.md` §4.548). A genuinely broken carrier stays broken
/// for the whole stage — the stages are 120 s — so the budget can be long
/// without losing the recovery it exists for.
#[cfg(mh_l3_client)]
const CLAIM_SILENT_BUDGET: std::time::Duration = std::time::Duration::from_secs(30);

/// How long a claim's lanes may refuse the device's frames for want of queue space
/// before they are judged too slow and the claim rebuilt.
///
/// This is the **bulk** counterpart of the silence rule: a lane that is fed, answers,
/// and still cannot keep up shows up as backpressure at the hub (`overflow_packets`),
/// and a path that policed the carrier for a minute leaves exactly that — the ramp
/// after such a stage times out at its first level while the interactive series reads
/// 1.5 ms (`HANDOFF.md` §4 I). Five seconds of refused frames is a lane that is not
/// going to recover its rate on its own.
#[cfg(mh_l3_client)]
const CLAIM_SLOW_BUDGET: std::time::Duration = std::time::Duration::from_secs(5);

/// The least time between two *stalled* rebuilds of the same claim — the pacing for a
/// claim that has lanes and is not getting their rate, which `hopeless` (the lane-less
/// gate) cannot pace.
#[cfg(mh_l3_client)]
const LANE_STALL_RESTART_COOLDOWN: std::time::Duration = std::time::Duration::from_secs(30);

/// A claim's delivery: its peak, its last cumulative total, and since when it has been
/// far below that peak.
#[cfg(mh_l3_client)]
type Rate = (u64, u64, Option<std::time::Instant>);

/// How far below its own recent peak a claim's delivery may sit before its lanes are
/// judged unable to recover.
#[cfg(mh_l3_client)]
const CLAIM_RATE_FLOOR_PCT: u64 = 20;

/// How long it may sit there.
///
/// Three seconds, not ten: the ramp's first level is bounded at twenty-six, and a repair
/// that lands after the measurement has ended is a repair the user never sees. Long
/// enough that a single slow round trip is not a verdict, short enough to fit inside the
/// first level of the cell this rule exists for (`HANDOFF.md` §4 I).
///
/// The third and last shape of "the lanes are not working": a claim that carries, that
/// nobody refuses, and that delivers a fraction of what it delivered a minute ago — the
/// state a path that policed the carrier's datagrams leaves behind (`HANDOFF.md` §4 I).
/// Ten seconds is longer than one TCP retransmit round and shorter than the twenty
/// minutes the original defect cost.
#[cfg(mh_l3_client)]
const CLAIM_RATE_BUDGET: std::time::Duration = std::time::Duration::from_secs(3);

/// What a lane's peer last reported and what this end last handed it, for the
/// claim-wide silence test.
#[cfg(mh_l3_client)]
type LaneSilence = (u64, u64, u64, std::time::Instant);

/// One lane's evidence in a claim's silence window.
#[cfg(mh_l3_client)]
#[derive(Clone, Copy, Debug)]
struct SilenceWindow {
    /// The lane's key in the per-slot bookkeeping.
    key: (Endpoint, usize),
    /// What the peer last reported offering this lane, or `None` when it has
    /// never reported at all.
    ///
    /// A lane with no report cannot be judged. `offered` is then a constant
    /// zero, so the window's "the peer's counter did not advance" test is true
    /// of a lane that is busy and simply has not been heard from — which is how
    /// a claim on a 1 %-loss tunnel leg came to be called silent five seconds
    /// after it started carrying and rebuilt every few seconds for thirty
    /// minutes (`HANDOFF-archive.md` §4.548).
    offered: Option<u64>,
    /// Packets this end has enqueued into the lane, cumulative over its life.
    fed: u64,
    /// Packets this end **could not** enqueue into the lane, cumulative over its
    /// life: the lane was there and refused them (a full queue), or its member
    /// was gone.
    ///
    /// The second half of "this end kept handing the lane packets": a lane whose
    /// queue is full refuses them at the door, so `fed` stops moving and a
    /// verdict built on `fed` alone goes **blind exactly when the lane is worst**
    /// — measured 2026-12-11, 25 500 frames of one claim refused in four bursts
    /// across a release sweep while the claim looked healthy from both ends
    /// (`HANDOFF-archive.md` §4.552).
    refused: u64,
}

/// Whether **every** lane of one claim has been fed into a void for
/// [`CLAIM_SILENT_BUDGET`]: this end kept handing the lane packets while the
/// peer's own `offered` counter did not move.
///
/// "Handing" includes the packets the lane **refused**: a full queue is the same
/// fact as a queue that takes them and delivers nothing — the peer's counts do
/// not move either way — and reading only the accepted ones made the verdict
/// unreachable in precisely the state it exists for.
///
/// A lane the peer has never reported is not evidence either way and keeps the
/// verdict false; its window is dropped rather than kept, so a report that
/// arrives later starts its own budget instead of inheriting a stale `since`.
#[cfg(mh_l3_client)]
fn claim_silent(
    windows: &[SilenceWindow],
    seen: &mut HashMap<(Endpoint, usize), LaneSilence>,
    now: std::time::Instant,
) -> bool {
    let mut all = !windows.is_empty();
    for window in windows {
        let Some(offered) = window.offered else {
            seen.remove(&window.key);
            all = false;
            continue;
        };
        if let Some((seen_offered, seen_fed, seen_refused, since)) = seen.get(&window.key).copied()
        {
            if offered != seen_offered || window.fed < seen_fed || window.refused < seen_refused {
                seen.insert(window.key, (offered, window.fed, window.refused, now));
                all = false;
            } else if (window.fed == seen_fed && window.refused == seen_refused)
                || now.saturating_duration_since(since) < CLAIM_SILENT_BUDGET
            {
                all = false;
            }
        } else {
            seen.insert(window.key, (offered, window.fed, window.refused, now));
            all = false;
        }
    }
    all
}

/// How long a claim that was just rebuilt is kept out of the lending pool.
///
/// Its emptiness is an artefact: the rebuild threw the flow table away, so the
/// allocator's "no flows, therefore spare" reading is about the rebuild and not
/// about the traffic. Measured 2026-12-10 on the release sweep: within a second
/// of each rebuild the claim's lane was lent to the busiest claim, and the
/// `iperf3` that started in that window could not open a data stream for the
/// rest of the stage (`HANDOFF-archive.md` §4.549). Thirty seconds is twice the lane
/// join grace, which is how long a rebuilt plane needs to be serving again.
#[cfg(mh_l3_client)]
const REBUILD_LEND_GRACE: std::time::Duration = std::time::Duration::from_secs(30);

/// How long a freshly registered claim may have no lane before the allocator
/// stops treating that as "still joining".
///
/// A claim's first lanes are opened by the registration path itself; the grace is
/// what keeps the allocator from dialling beside them.
#[cfg(mh_l3_client)]
const LANE_JOIN_GRACE: std::time::Duration = std::time::Duration::from_secs(10);

/// Failed lane dials after which the claim reports itself at `WARN`.
///
/// Five, not three: a healthy startup asks for its lanes while the hub is still
/// being built, and three attempts inside the first second warned on every start
/// (measured 2026-11-23). Five attempts span the first fifteen seconds of the
/// backoff, which a healthy claim never reaches and a stuck one always does.
#[cfg(mh_l3_client)]
const LANE_DIAL_WARN_AFTER: u32 = 5;

/// One claim, as the allocator knows it.
#[cfg(mh_l3_client)]
struct ClaimEntry {
    /// The device the claim's hub reads (`[transparent].tun`).
    tun: String,
    /// What one data channel of the claim needs, so another lane can be dialed
    /// for it without going back to the session.
    args: Arc<RunDataChannelArgs>,
    /// The lanes the configuration gave this claim (its equal share), which is
    /// what the pool's budget is the sum of — a move redistributes these, it
    /// does not create more.
    share: usize,
    /// The lanes the claim is wanted to hold right now: the share, adjusted by
    /// every move. It is also what tells a replacement the server asks for
    /// apart: a lane that *failed* leaves the claim short of its target, so the
    /// replacement is dialed; a lane retired on purpose lowered the target
    /// first, so that request is refused.
    ///
    /// **It is a want, not a tally of attempts.** An earlier version raised it
    /// by one on every `dial()`, so a dial that never landed asked for one more
    /// lane instead of satisfying the one already wanted: measured 2026-11-23, a
    /// claim whose carrier was refused dialled once a second for minutes, and
    /// every attempt made the claim want another lane (`HANDOFF.md` §4 I).
    target: usize,
    /// When this claim was registered, so the allocator can tell a claim whose
    /// lanes are still joining from one whose lanes are all gone.
    registered_at: std::time::Instant,
    /// Dial attempts that have not produced a lane, and when the next one may be
    /// made. A claim that cannot get a lane must not ask on every tick: the
    /// attempt interval doubles up to [`LANE_DIAL_BACKOFF_MAX`] and one `WARN`
    /// says so, because a claim with no lane is an operator fact and not a
    /// per-second one.
    dial_attempts: u32,
    next_dial_at: std::time::Instant,
}

#[cfg(mh_l3_client)]
impl LanePool {
    fn new(
        lend: bool,
        req_tx: mpsc::UnboundedSender<SessionRequest>,
        drain_state: Arc<LaneDrainState>,
    ) -> Self {
        Self {
            lend,
            started: std::time::Instant::now(),
            switched: std::sync::atomic::AtomicBool::new(false),
            draining: std::sync::Mutex::new(HashMap::new()),
            restarted: std::sync::Mutex::new(HashMap::new()),
            silence: std::sync::Mutex::new(HashMap::new()),
            backpressure: std::sync::Mutex::new(HashMap::new()),
            rate: std::sync::Mutex::new(HashMap::new()),
            restarted_stalled: std::sync::Mutex::new(HashMap::new()),
            last_lend: std::sync::Mutex::new(std::time::Instant::now()),
            carried: std::sync::Mutex::new(std::collections::HashSet::new()),
            carrier_sample: std::sync::Mutex::new(HashMap::new()),
            carrier_streak: std::sync::Mutex::new(HashMap::new()),
            req_tx,
            drain_state,
            claims: std::sync::Mutex::new(HashMap::new()),
        }
    }

    /// Add a claim to the pool, or update the one already there (a hot reload
    /// re-registers the same claim, possibly with a new share).
    fn register(
        &self,
        endpoint: Endpoint,
        tun: String,
        args: Arc<RunDataChannelArgs>,
        share: usize,
    ) {
        if let Ok(mut claims) = self.claims.lock() {
            let share = share.max(1);
            claims.insert(
                endpoint,
                ClaimEntry {
                    tun,
                    args,
                    share,
                    target: share,
                    registered_at: std::time::Instant::now(),
                    dial_attempts: 0,
                    next_dial_at: std::time::Instant::now(),
                },
            );
        }
    }

    /// A service is gone: its claim stops counting against the budget.
    fn unregister(&self, endpoint: &Endpoint) {
        if let Ok(mut claims) = self.claims.lock() {
            claims.remove(endpoint);
        }
    }

    /// Whether a data channel the server asked for is one this claim wants.
    ///
    /// A lane that failed leaves the claim short of its target, and the hub keeps
    /// the dead lane's slot for exactly that replacement. A lane that was retired
    /// on purpose lowered the target first, so this answers no — otherwise the
    /// allocator would undo its own move on every request.
    fn wants_another_lane(&self, endpoint: &Endpoint) -> bool {
        let Some((tun, target, chosen)) = self.claims.lock().ok().and_then(|claims| {
            claims.get(endpoint).map(|entry| {
                (
                    entry.tun.clone(),
                    entry.target,
                    entry.args.carrier.carrier(),
                )
            })
        }) else {
            return true;
        };
        match TunHub::get_or_spawn(&tun, Direction::Source) {
            Ok(hub) => {
                // **Only a lane that can still carry counts** (`satisfies_allotment`):
                // a lane on the carrier this claim has left is live and useless, and
                // counting it is what made this end refuse the peer's replacement —
                // the claim then carried nothing until the session ended
                // (`HANDOFF.md` §4 I).
                hub.member_stats()
                    .iter()
                    .filter(|lane| lane.satisfies_allotment(*endpoint, chosen))
                    .count()
                    < target
            }
            // The device is not up (yet): a claim with no hub has no lanes
            // either, so the channel is what it is waiting for.
            Err(_) => true,
        }
    }

    /// Start the allocator's tick for this pool.
    ///
    /// It runs for the session's lifetime rather than for its claims': a pool
    /// that emptied and filled again must not need a second start, and one wake
    /// per second with nothing to do costs nothing worth the bookkeeping.
    fn spawn_ticker(self: &Arc<Self>) {
        let pool = Arc::clone(self);
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(lanes::LANE_TICK);
            loop {
                tick.tick().await;
                pool.step();
            }
        });
    }

    /// What the policy sees: every claim's live lanes and what they carry, and
    /// how many lanes that is in total.
    fn snapshot(&self) -> (Vec<ClaimLoad>, usize) {
        let Ok(claims) = self.claims.lock() else {
            return (Vec::new(), 0);
        };
        // Lanes whose handover is in flight, as (service, lane) — read once, so
        // the loop below does not take the drain lock per lane.
        let handing_over: Vec<(ServiceId, LaneId)> = self
            .draining
            .lock()
            .map_or_default(|draining| draining.keys().copied().collect());
        let mut loads = Vec::with_capacity(claims.len());
        let mut used = 0;
        for (endpoint, entry) in claims.iter() {
            let Ok(hub) = TunHub::get_or_spawn(&entry.tun, Direction::Source) else {
                continue;
            };
            let service = entry.args.service_id;
            let lanes: Vec<LaneLoad> = hub
                .member_stats()
                .iter()
                .filter(|lane| lane.endpoint == *endpoint && lane.live)
                .map(|lane| LaneLoad {
                    slot: lane.slot,
                    flows: lane.flows,
                    // A lane is under a handover when this end asked the peer to
                    // drain it: the ask is what makes it unavailable to lending
                    // (a handover in flight outranks a lend).
                    handover: lane
                        .lane
                        .is_some_and(|key| handing_over.contains(&(service, key.id))),
                })
                .collect();
            used += lanes.len();
            // Fresh for lending purposes when either recovery path rebuilt it
            // inside the grace: the flow table it was judged on is gone.
            let fresh = {
                let plain = self
                    .restarted
                    .lock()
                    .ok()
                    .and_then(|m| m.get(endpoint).map(|(at, _)| *at));
                let stalled = self
                    .restarted_stalled
                    .lock()
                    .ok()
                    .and_then(|m| m.get(endpoint).copied());
                plain
                    .into_iter()
                    .chain(stalled)
                    .any(|at| at.elapsed() < REBUILD_LEND_GRACE)
            };
            loads.push(ClaimLoad {
                endpoint: *endpoint,
                lanes,
                fresh,
            });
        }
        (loads, used)
    }

    /// The budget these claims share: the lanes the configuration gave them.
    ///
    /// The *shares*, not the targets — a move must not raise the budget it moves
    /// within, or an allocator that dialed once could keep finding room to dial
    /// again.
    fn budget(&self) -> usize {
        self.claims
            .lock()
            .map_or(0, |claims| claims.values().map(|entry| entry.share).sum())
    }

    /// The hub of one claim, or `None` when its device is not up.
    fn hub(&self, endpoint: &Endpoint) -> Option<Arc<TunHub>> {
        let tun = self
            .claims
            .lock()
            .ok()
            .and_then(|claims| claims.get(endpoint).map(|entry| entry.tun.clone()))?;
        TunHub::get_or_spawn(&tun, Direction::Source).ok()
    }

    /// Ask the peer to stop using a lane, or to take it back.
    ///
    /// Recorded here so the ask is made once (a ticker that re-sent it every
    /// second would fill the session's writer with duplicates), and the deadline
    /// is what stops a lane being unusable forever when the answer never comes.
    fn ask_drain(&self, service: ServiceId, lane: LaneId, cancel: bool) {
        if let Ok(mut draining) = self.draining.lock() {
            if cancel {
                if draining.remove(&(service, lane)).is_none() {
                    return;
                }
            } else if draining
                .insert((service, lane), std::time::Instant::now())
                .is_some()
            {
                return;
            }
        }
        let _ = self.req_tx.send(SessionRequest::DrainLane {
            service,
            lane: lane.0,
            cancel,
        });
    }

    /// Act on the answers the server gave about the drains this pool asked for.
    ///
    /// A lane is only marked for retirement once the **peer** says it holds no
    /// flow in it: the dialer cannot see the flows the peer placed there, and
    /// retiring on this end's word alone is the retired-lane black hole. Once
    /// both halves hold, the existing retire path does the rest — the lane takes
    /// no new flows and ends when the ones it has are done.
    ///
    /// A drain that is never answered is called off: a lane nobody may use is
    /// worse than the carrier the drain was trying to leave.
    fn drain_step(&self) {
        use crate::protocol::LANE_DRAIN_READY;
        let asked: Vec<(ServiceId, LaneId)> = self
            .draining
            .lock()
            .map_or_default(|draining| draining.keys().copied().collect());
        for (service, lane) in asked {
            let Some(state) = self.drain_state.take(service, lane) else {
                // No answer yet: give up on a drain that has been waiting too
                // long rather than leaving the lane half-retired.
                let stale = self.draining.lock().is_ok_and(|draining| {
                    draining
                        .get(&(service, lane))
                        .is_some_and(|at| at.elapsed() >= DRAIN_BUDGET)
                });
                if stale {
                    info!(
                        "Lane {lane} of service {service}: no drain answer within {DRAIN_BUDGET:?}; \
                         calling the drain off"
                    );
                    self.ask_drain(service, lane, true);
                }
                continue;
            };
            if state != LANE_DRAIN_READY {
                // **A terminal answer can belong to an older ask.** Answers are
                // matched to asks by (service, lane) and nothing else, while a
                // claim mints its lane ids from 1 — so after a cancelled drain
                // (whose own `CANCELLED` ack arrives after this end stopped
                // tracking it) the next ask for the same lane can consume that
                // stale ack, believe the peer is not draining, and never send
                // the cancel it owes. The peer then keeps the lane drained on
                // this end's account: its slot takes no new flow, so the claim
                // routes nothing and every packet for it is dropped as
                // unclaimed, with the lane held and idle and nothing reporting
                // a fault — the silence in `HANDOFF-archive.md` §4.552/§4.553 that only
                // a rebuild cleared. A cancel is idempotent and answers
                // `CANCELLED` or `UNKNOWN` either way, so the safe reply to any
                // terminal answer is to cancel: `ask_drain` removes the entry
                // and sends it.
                self.ask_drain(service, lane, true);
                debug!("Lane {lane} of service {service}: drain answer {state}, not retiring it");
                continue;
            }
            // The peer holds nothing in it. Find the claim that owns the lane
            // and mark it: from here the lane takes no new flows and ends when
            // the ones it has are done.
            let claim = self.claims.lock().ok().and_then(|claims| {
                claims
                    .iter()
                    .find(|(_, entry)| entry.args.service_id == service)
                    .map(|(endpoint, entry)| (*endpoint, entry.tun.clone()))
            });
            let Some((endpoint, tun)) = claim else {
                debug!("Lane {lane} of service {service}: no claim of this session dials it");
                continue;
            };
            let Ok(hub) = TunHub::get_or_spawn(&tun, Direction::Source) else {
                debug!("Lane {lane} of service {service}: its device is not up");
                continue;
            };
            let Some(slot) = hub
                .member_stats()
                .into_iter()
                .find(|member| {
                    member.endpoint == endpoint && member.lane.is_some_and(|l| l.id == lane)
                })
                .map(|member| member.slot)
            else {
                // The peer answered about a lane this end does not hold — the
                // one inconsistency worth a line: the two ends disagree about
                // which connections exist, and a retirement decided on it would
                // be about nothing.
                info!(
                    "Lane {lane} of claim {endpoint}: the peer answered ready but this end holds \
                     no such lane; not retiring anything"
                );
                // Same rule as a terminal answer above: this end owes the peer
                // a cancel for every ask it made, whatever this end can find
                // locally.
                self.ask_drain(service, lane, true);
                continue;
            };
            let idle = hub.retire_lane(&endpoint, slot);
            if let Ok(mut draining) = self.draining.lock() {
                draining.remove(&(service, lane));
            }
            info!(
                "Lane {lane} of claim {endpoint}: the peer holds no flow in it; retiring it \
                 ({}) so its replacement rides the carrier now preferred",
                if idle {
                    "idle"
                } else {
                    "still carrying this end's flows"
                }
            );
        }
    }

    /// One look: move at most one lane, if the policy says to.
    ///
    /// The carrier rule runs first: a lane being handed over is unavailable to
    /// lending (`ClaimLoad::lendable` skips it), and a handover a lend would
    /// cancel is worse than a claim waiting one more tick for a lane. Then the
    /// diagnostic switch (a measurement hatch, not policy), then lending.
    fn step(&self) {
        self.drain_step();
        self.claim_fallback_step();
        self.carrier_step();
        self.diagnostic_switch();
        if !self.lend {
            return;
        }
        let (loads, used) = self.snapshot();
        // **A claim with no lane at all is short by definition**, and nothing
        // else will dial one: `lanes::plan` deliberately skips a lane-less claim
        // (its lanes may still be joining) and the peer only asks for a channel
        // when it has a visitor to place, which it cannot do without a lane. A
        // claim whose every lane died — which is what a UDP block on the
        // carrier's leg does — was therefore stranded for the rest of the run
        // (`HANDOFF.md` §4 I). The grace separates "still joining" from "all
        // gone"; the per-claim backoff keeps a failed dial from spinning.
        for load in &loads {
            if load.lanes.is_empty() && self.mature(&load.endpoint) {
                self.dial(&load.endpoint, false);
                // **And when dialling has stopped working, rebuild.** A claim that
                // has been short of every lane for four failed attempts is not a
                // claim whose next dial will land — it is one whose replacement
                // path has stopped working, and the honest repair is to put it
                // through the path that works (`SessionRequest::Restart`).
                if let Some(service) = self.hopeless(&load.endpoint) {
                    warn!(
                        "Claim {}: no lane after several attempts; rebuilding its data plane",
                        load.endpoint
                    );
                    self.restart(service);
                }
            }
        }
        // Nothing to move between, and no move without a reason.
        if loads.len() < 2 {
            return;
        }
        let Some(plan) = lanes::plan(&loads, self.budget(), used) else {
            // Nothing is short, so whatever a claim was waiting on has arrived:
            // its next failed dial, if any, starts from a second again. **Only a
            // claim that has a lane**: a claim with none is short by definition
            // (see the loop above), and resetting its backoff here made it dial
            // once a tick — 1 079 `WARN`s in four minutes, measured 2026-11-23.
            for load in &loads {
                if !load.lanes.is_empty() {
                    self.note_satisfied(&load.endpoint);
                }
            }
            return;
        };
        // **The decision itself, beside the inputs** (`l3-stats: lane planner
        // input` is the other half). Whether the ranking ever mattered is a
        // question about how often a plan is made at all: a single lend at start-up
        // would settle the allocation before any key could be consulted.
        debug!(
            used,
            budget = self.budget(),
            plan = %match &plan {
                lanes::Plan::Add { to } => format!("add->{to}"),
                lanes::Plan::Lend { from, to, .. } => format!("lend {from}->{to}"),
            },
            "l3-stats: lane plan"
        );
        match plan {
            lanes::Plan::Add { to } => {
                // Room under the budget means a claim is holding fewer lanes than
                // the configuration gave it — a lane died and its replacement has
                // not arrived — so this hands the room to the claim that needs it
                // rather than waiting for the dead one. It is a **restore**: the
                // want is already there, and a dial that fails must not raise it
                // (`dial`, `grow = false`).
                self.dial(&to, false);
            }
            lanes::Plan::Lend {
                from,
                from_slot,
                to,
            } => {
                // **A lend is expensive and it feeds on itself.** Moving a lane retires
                // the donor's idle one and dials for the receiver; the donor is then a
                // lane short, which makes it the next tick's `short`, and the two claims
                // hand the same lane back and forth — measured 2026-11-28 on the release
                // sweep: bursts of three lends inside three seconds, alternating between
                // two claims, through the capacity ramp, and the level they landed in
                // timed out (`HANDOFF.md` §4 I.1). One lend per this window is enough for
                // a policy that is deciding where a *lane* should live.
                let lent_recently = self
                    .last_lend
                    .lock()
                    .is_ok_and(|at| at.elapsed() < LEND_COOLDOWN);
                if lent_recently {
                    debug!(
                        "Lane {from_slot} of claim {from}: a lane moved less than \
                         {LEND_COOLDOWN:?} ago; not lending another this tick"
                    );
                    return;
                }
                let Some(hub) = self.hub(&from) else {
                    return;
                };
                if !hub.retire_lane(&from, from_slot) {
                    // The policy only names a lane that was carrying nothing, so
                    // this is the race with the packets that arrived since its
                    // snapshot: the lane is draining now, ends on its own, and
                    // the next tick can lend it.
                    debug!(
                        "Lane {from_slot} of claim {from} is not idle; not lending it this tick"
                    );
                    return;
                }
                if let Ok(mut claims) = self.claims.lock()
                    && let Some(entry) = claims.get_mut(&from)
                {
                    entry.target = entry.target.saturating_sub(1).max(1);
                }
                if let Ok(mut at) = self.last_lend.lock() {
                    *at = std::time::Instant::now();
                }
                info!("Lane allocator: lent lane {from_slot} of claim {from} to claim {to}");
                // Only now, with the donor's lane on its way out: a swap, never
                // a growth — but the *receiver's* want does rise with the channel
                // it is about to hold.
                self.dial(&to, true);
            }
        }
    }

    /// The measurement hatch for carrier switching: after
    /// `MOLEHILL_CARRIER_SWITCH_AT` seconds, move every claim of this pool to the
    /// other carrier and drain one lane so the replacement rides it.
    ///
    /// It exists so the *effect* of a switch can be measured before the policy
    /// that decides one is written — whether the lanes that follow it capture
    /// what the A/B says is available, and what a switch costs the flows that
    /// are on the lane being drained. It is a diagnostic switch, not a
    /// deployment knob: the production behaviour is a measured decision inside
    /// [`crate::transport::carrier::CarrierChoice`], and this is how the
    /// measurement that justifies it gets its data. Read once per pool; a value
    /// that is not a whole number of seconds is reported and ignored.
    fn diagnostic_switch(&self) {
        use std::sync::atomic::Ordering;
        static SWITCH_AT: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
        let Some(at) = *SWITCH_AT.get_or_init(|| {
            let Ok(raw) = std::env::var("MOLEHILL_CARRIER_SWITCH_AT") else {
                return None;
            };
            if let Ok(secs) = raw.trim().parse::<u64>() {
                Some(secs)
            } else {
                warn!(
                    "MOLEHILL_CARRIER_SWITCH_AT={raw:?} is not a whole number of seconds; \
                     ignoring it (the carrier is chosen at runtime)"
                );
                None
            }
        }) else {
            return;
        };
        if self.started.elapsed() < std::time::Duration::from_secs(at)
            || self.switched.swap(true, Ordering::Relaxed)
        {
            return;
        }
        let targets: Vec<(Endpoint, Arc<RunDataChannelArgs>, Option<LaneId>)> = {
            let Ok(claims) = self.claims.lock() else {
                return;
            };
            claims
                .iter()
                .map(|(endpoint, entry)| {
                    // The busiest live lane is the one whose replacement shows
                    // the other carrier's worth: an idle lane would move without
                    // carrying anything.
                    let busiest = TunHub::get_or_spawn(&entry.tun, Direction::Source)
                        .ok()
                        .and_then(|hub| {
                            hub.member_stats()
                                .into_iter()
                                .filter(|lane| lane.endpoint == *endpoint && lane.live)
                                .max_by_key(|lane| lane.flows)
                                .and_then(|lane| lane.lane)
                                .map(|lane| lane.id)
                        });
                    (*endpoint, Arc::clone(&entry.args), busiest)
                })
                .collect()
        };
        for (endpoint, args, lane) in targets {
            let choice = &args.carrier;
            let other = match choice.carrier() {
                Carrier::Mhd => Carrier::Tcp,
                Carrier::Tcp => Carrier::Mhd,
            };
            // `prefer` is per *endpoint* and the choice is shared by every claim
            // dialing it, so the first claim moves it and the rest find it
            // already there — the drain below is what each claim owes the switch
            // regardless, or the ones that find the choice moved would keep every
            // lane on the carrier being left.
            choice.prefer(other, "MOLEHILL_CARRIER_SWITCH_AT: diagnostic switch");
            if let Some(lane) = lane {
                // The lane is *asked* for, not taken: its dialer cannot see the
                // flows the peer placed on it, so it is retired only once the
                // peer answers that it holds none (see [`Self::drain_step`]).
                // That is the whole difference between this and the black hole
                // the earlier version of this switch could produce.
                self.ask_drain(args.service_id, lane, false);
                info!(
                    "Data carrier switched for claim {endpoint}: asked the peer to drain lane \
                     {lane} so its replacement rides the other carrier"
                );
            }
        }
    }

    // The carrier policy was here, and its rule is gone with it. It read
    // `forwarded`/`no_channel` per slot and called it carrier loss: those are
    // *local enqueue* results (a full queue and a missing lane share the second
    // one), and on a transparent claim the loss that matters happens at the
    // **peer**, which offers the packets. Measured on the divergence cell, this
    // end's counters read 61 forwarded and 0 `no_channel` for a whole round
    // while the peer refused hundreds of thousands — so the rule could not fire,
    // and would have been judging the wrong end if it had.
    //
    // The replacement is built on the pair the report makes readable: what the
    // peer offered each lane and what that lane's queue refused there, against
    // what this end injected off it, both keyed by the lane id the dialer named
    // (`LaneId`; `peer_offered`/`peer_refused` in the `l3-stats` line). It is
    // deliberately not written yet: a lane may only be retired once **both**
    // ends agree it is empty, and that agreement does not exist (HANDOFF.md).

    // The carrier rule reads the pair the report made readable — what the peer
    // offered each lane and what that lane's queue refused there, against what
    // this end injected off it — and acts through the two-sided drain. It is not
    // the predecessor that read `no_channel` (see the note above where that one
    // was): this one samples the *peer's* counters, which is the only place the
    // loss on a transparent claim is visible at all.

    /// One window of evidence for one claim: what the peer offered each of its
    /// lanes and refused there, against what this end injected off it, all as
    /// differences from the previous tick.
    ///
    /// Every counter involved is cumulative for a lane's life, so a tick is only
    /// a window once there is a previous sample: a lane seen for the first time
    /// contributes nothing, which is the safe direction (no evidence, no move).
    fn carrier_evidence(&self, endpoint: &Endpoint, hub: &Arc<TunHub>) -> Vec<lanes::LaneEvidence> {
        let mut evidence = Vec::new();
        let mut fresh = Vec::new();
        {
            let Ok(mut last) = self.carrier_sample.lock() else {
                return evidence;
            };
            for member in hub
                .member_stats()
                .into_iter()
                .filter(|member| member.endpoint == *endpoint && member.live)
            {
                let Some(lane) = member.lane else {
                    continue;
                };
                let now = (
                    member.remote.map_or(0, |remote| u64::from(remote.offered)),
                    member.remote.map_or(0, |remote| u64::from(remote.refused)),
                    member.counters.injected_packets,
                );
                let previous = last.get(&(*endpoint, lane.id)).copied();
                fresh.push(((*endpoint, lane.id), now));
                let Some(previous) = previous else {
                    continue;
                };
                evidence.push(lanes::LaneEvidence {
                    slot: member.slot,
                    lane: lane.id,
                    carrier: member.carrier,
                    offered: now.0.saturating_sub(previous.0),
                    refused: now.1.saturating_sub(previous.1),
                    injected: now.2.saturating_sub(previous.2),
                });
            }
            for (key, value) in fresh {
                last.insert(key, value);
            }
        }
        evidence
    }

    /// Move a claim's lane to the other carrier when the one it rides is
    /// measurably losing its traffic.
    ///
    /// One tick is a rate: each lane's counters are differenced against the
    /// previous tick's, and the rule ([`lanes::carrier_move`]) sees a window.
    /// A verdict is held for [`CARRIER_CONFIRM_TICKS`] ticks before anything
    /// moves — one second of loss is a burst — and the move itself is the drain
    /// both ends have to agree on, never a lane retired on this end's word.
    fn carrier_step(&self) {
        // A forced carrier is the run's answer, not a preference to be argued
        // with: `MOLEHILL_DATA_CARRIER` exists so a measurement can pin one
        // carrier, `prefer` refuses to move it, and asking the peer to drain
        // lanes anyway would take them out of service for a switch that cannot
        // happen. (Measured: the "forced mhd" control of the first A/B asked for
        // four drains, one per round, and moved lanes while claiming to be the
        // arm where nothing moves.)
        if crate::transport::carrier::forced_carrier().is_some() {
            return;
        }
        let Ok(claims) = self.claims.lock() else {
            return;
        };
        let claims: Vec<(Endpoint, String, ServiceId, Arc<RunDataChannelArgs>)> = claims
            .iter()
            .map(|(endpoint, entry)| {
                (
                    *endpoint,
                    entry.tun.clone(),
                    entry.args.service_id,
                    Arc::clone(&entry.args),
                )
            })
            .collect();
        for (endpoint, tun, service, args) in claims {
            let Ok(hub) = TunHub::get_or_spawn(&tun, Direction::Source) else {
                continue;
            };
            let evidence = self.carrier_evidence(&endpoint, &hub);
            // Only lanes that are not already being handed over are candidates:
            // a second drain for the same lane would be about a connection that
            // is already on its way out.
            let handing_over: Vec<LaneId> = self.draining.lock().map_or_default(|draining| {
                draining
                    .keys()
                    .filter(|(asked, _)| *asked == service)
                    .map(|(_, lane)| *lane)
                    .collect()
            });
            let evidence: Vec<lanes::LaneEvidence> = evidence
                .into_iter()
                .filter(|lane| !handing_over.contains(&lane.lane))
                .collect();
            let verdict = lanes::carrier_move(&evidence, args.carrier.carrier());
            let Ok(mut streaks) = self.carrier_streak.lock() else {
                return;
            };
            let streak = streaks.entry(endpoint).or_insert(0);
            let Some(moved) = verdict else {
                *streak = 0;
                continue;
            };
            *streak += 1;
            if *streak < CARRIER_CONFIRM_TICKS {
                continue;
            }
            *streak = 0;
            drop(streaks);
            // The evidence is what justifies the change, so it is what the log
            // line carries (once per switch: `prefer` is the notice).
            args.carrier.prefer(
                moved.prefer,
                "the carrier in use kept refusing this claim's traffic at the peer",
            );
            if args.carrier.carrier() != moved.prefer {
                // The cooldown from an earlier switch refused it: the decision
                // stands, the move waits, and no lane is taken out of service
                // for a carrier that cannot change yet.
                debug!(
                    "Claim {endpoint}: carrier move to {:?} deferred by the switch cooldown",
                    moved.prefer
                );
                continue;
            }
            self.ask_drain(service, moved.lane, false);
            info!(
                "Data carrier for claim {endpoint}: lane {} refused its share for \
                 {CARRIER_CONFIRM_TICKS} ticks; asked the peer to drain it so its replacement \
                 rides {:?}",
                moved.lane, moved.prefer
            );
        }
    }

    /// Move the endpoint's carrier and rebuild this claim, on the recovery switch.
    ///
    /// **The cooldown does not apply here.** It exists so *quality* decisions cannot
    /// flap; a claim whose every lane is fed and silent is not making a quality
    /// decision — it is trying to get its data plane back.
    fn move_and_rebuild(
        &self,
        endpoint: Endpoint,
        args: &Arc<RunDataChannelArgs>,
        other: crate::transport::carrier::Carrier,
    ) {
        #[cfg(feature = "multiplex")]
        let switched = args.carrier.prefer_for_lane(
            other,
            "every lane of this claim is fed and none of them hears back",
        );
        #[cfg(not(feature = "multiplex"))]
        let switched = false;
        // **The switch is the reason to rebuild, so it is also the permission.**
        // `hopeless` additionally requires `LANE_RESTART_AFTER` dial attempts,
        // and a lane that is alive but silent never makes one — it does not fail
        // to dial, it just stops answering. Measured on the `l3` cell at 5 %
        // loss: the carrier moved to TCP here, no rebuild followed, and the claim
        // was dead for the remaining 80 s of the stage (`HANDOFF.md`, "the l3
        // stall"). The one-rebuild-per-carrier-move guard below still applies, so
        // this cannot loop: the second call finds the carrier already moved and
        // `prefer_for_lane` answers false.
        // **One recovery per cooldown**, the same one the stall triggers spend.
        // The silence verdict is made from a five-second window, so a claim on a
        // path that loses the peer's reports can satisfy it again as soon as the
        // cooldown that does not exist would have run out: measured 2026-12-10,
        // six rebuilds of one claim in thirty minutes on the release sweep's
        // tunnel leg, each of them re-pairing the visitor's streams
        // (`HANDOFF-archive.md` §4.548). Pacing it does not take the recovery away —
        // `hopeless` still answers at once for a claim that has no lane at all.
        let service = self.hopeless(&endpoint).or_else(|| {
            if switched {
                self.stalled_rebuild(&endpoint)
            } else {
                None
            }
        });
        if let Some(service) = service {
            warn!(
                "Claim {endpoint}: every lane is fed and silent; moving the endpoint to \
                 {other:?} ({switched}) and rebuilding the claim's data plane"
            );
            self.restart(service);
        }
    }

    /// Rebuild a claim whose lanes will not take the device's frames, and say so.
    fn rebuild_for_backpressure(&self, endpoint: Endpoint) -> bool {
        let Some(service) = self.stalled_rebuild(&endpoint) else {
            return false;
        };
        warn!(
            "Claim {endpoint}: its lanes have refused the device's frames for \
             {CLAIM_SLOW_BUDGET:?}; rebuilding its data plane"
        );
        self.restart(service);
        true
    }

    /// Is this claim delivering a fraction of its own recent peak while it still has
    /// flows that want the lanes?
    fn rate_collapsed(
        &self,
        endpoint: Endpoint,
        members: &[crate::transparent::hub::MemberStat],
    ) -> bool {
        // Demand, not merely traffic: a claim with no flow placed is idle, and an idle
        // claim is not a slow one.
        if members.iter().map(|member| member.flows).sum::<usize>() == 0 {
            return false;
        }
        let total: u64 = members
            .iter()
            .map(|member| member.counters.enqueued_packets + member.counters.injected_packets)
            .sum();
        let Ok(mut rate) = self.rate.lock() else {
            return false;
        };
        let now = std::time::Instant::now();
        let Some((peak, last, low)) = rate.get(&endpoint).copied() else {
            rate.insert(endpoint, (total, total, None));
            return false;
        };
        let current = total.saturating_sub(last);
        // A peak that is never forgotten would rebuild a claim that legitimately slows
        // down for the rest of the session: it decays, one part in sixty-four a tick.
        let peak = peak.saturating_sub(peak / 64).max(current);
        if peak == 0 || current * 100 >= peak * CLAIM_RATE_FLOOR_PCT {
            rate.insert(endpoint, (peak, total, None));
            return false;
        }
        let since = low.unwrap_or(now);
        rate.insert(endpoint, (peak, total, Some(since)));
        since.elapsed() >= CLAIM_RATE_BUDGET
    }

    /// Rebuild a claim whose lanes deliver a fraction of what they used to, and say so.
    fn rebuild_for_slow_rate(&self, endpoint: Endpoint) -> bool {
        let Some(service) = self.stalled_rebuild(&endpoint) else {
            return false;
        };
        warn!(
            "Claim {endpoint}: its lanes deliver far below their own recent peak; \
             rebuilding its data plane"
        );
        if let Ok(mut rate) = self.rate.lock() {
            rate.remove(&endpoint);
        }
        self.restart(service);
        true
    }

    /// The rebuild pacing for a claim that **has** lanes and is not getting their rate.
    ///
    /// `hopeless` is the *lane-less* claim's gate and it never opens for a claim with
    /// lanes (`dial_attempts` is zero there), so sharing it made both the backpressure
    /// and the rate rule dead code — measured 2026-11-26: the release sweep's `l3`
    /// capacity level timed out with the backend having accepted six connections and
    /// **zero** rebuilds, because the rule that exists for exactly that state could not
    /// get past a gate that asks "how many dials have failed?".
    fn stalled_rebuild(&self, endpoint: &Endpoint) -> Option<ServiceId> {
        let service = {
            let claims = self.claims.lock().ok()?;
            claims.get(endpoint).map(|entry| entry.args.service_id)?
        };
        if self.started.elapsed() < LANE_REBUILD_GRACE {
            return None;
        }
        let mut restarted = self.restarted_stalled.lock().ok()?;
        if restarted
            .get(endpoint)
            .is_some_and(|at| at.elapsed() < LANE_STALL_RESTART_COOLDOWN)
        {
            return None;
        }
        restarted.insert(*endpoint, std::time::Instant::now());
        Some(service)
    }

    /// Have this claim's lanes spent long enough refusing the device's frames for want
    /// of queue space to be called too slow?
    fn lanes_slow(
        &self,
        endpoint: Endpoint,
        members: &[crate::transparent::hub::MemberStat],
    ) -> bool {
        let overflow: u64 = members
            .iter()
            .map(|member| member.counters.overflow_packets)
            .sum();
        let Ok(mut backpressure) = self.backpressure.lock() else {
            return false;
        };
        let now = std::time::Instant::now();
        match backpressure.get(&endpoint).copied() {
            Some((seen, since)) if overflow > seen => {
                backpressure.insert(endpoint, (overflow, since));
                since.elapsed() >= CLAIM_SLOW_BUDGET
            }
            Some(_) => false,
            None => {
                backpressure.insert(endpoint, (overflow, now));
                false
            }
        }
    }

    /// Move the endpoint's carrier and rebuild a claim whose **every** lane is fed and
    /// silent while the carrier believes its own path is up.
    ///
    /// The decision is the carrier rule's (one choice per endpoint) but the evidence is
    /// the claim's, which is the only granularity at which "fed and silent" is a
    /// statement about the carrier rather than about one lane.
    fn claim_fallback_step(&self) {
        let Ok(guard) = self.claims.lock() else {
            return;
        };
        let claims: Vec<(Endpoint, String, bool, crate::transport::carrier::Carrier)> = guard
            .iter()
            .map(|(endpoint, entry)| {
                let carrier = entry.args.carrier.as_ref();
                let chosen = carrier.carrier();
                let usable = carrier.usable();
                (*endpoint, entry.tun.clone(), usable, chosen)
            })
            .collect();
        drop(guard);
        for (endpoint, tun, usable, chosen) in claims {
            if !usable || crate::transport::carrier::forced_carrier().is_some() {
                continue;
            }
            let Ok(hub) = TunHub::get_or_spawn(&tun, Direction::Source) else {
                continue;
            };
            let Ok(mut silence) = self.silence.lock() else {
                return;
            };
            let now = std::time::Instant::now();
            let members: Vec<_> = hub
                .member_stats()
                .into_iter()
                .filter(|member| member.endpoint == endpoint && member.live)
                .collect();
            if members.is_empty() {
                continue;
            }
            // Only a claim that has carried something can be *silent*: one that has never
            // carried is starting.
            let carried = members.iter().any(|member| {
                member.counters.injected_packets > 0 || member.counters.enqueued_packets > 0
            });
            let known = {
                let Ok(mut set) = self.carried.lock() else {
                    return;
                };
                if carried {
                    set.insert(endpoint);
                }
                set.contains(&endpoint)
            };
            if !known {
                continue;
            }
            let windows: Vec<SilenceWindow> = members
                .iter()
                .map(|member| SilenceWindow {
                    key: (endpoint, member.slot),
                    offered: member.remote.map(|remote| u64::from(remote.offered)),
                    fed: member.counters.enqueued_packets,
                    refused: member.no_channel,
                })
                .collect();
            let all_silent = claim_silent(&windows, &mut silence, now);
            drop(silence);
            if !all_silent {
                continue;
            }
            // The verdict's own inputs, at one line: which slots were judged,
            // what the peer last reported for each, and how much this end had
            // fed it — accepted and refused apart, because a lane that is
            // refusing its frames and one that is taking them into a void are
            // the same silence and different repairs. `no report` is not silence
            // — it is a lane that cannot be judged, and a verdict made of those
            // is the one this line exists to make impossible to reach again.
            debug!(
                "Claim {endpoint}: every lane fed and silent ({})",
                windows
                    .iter()
                    .map(|window| match window.offered {
                        Some(offered) => format!(
                            "slot {}: peer offered {offered}, fed {}, refused {}",
                            window.key.1, window.fed, window.refused
                        ),
                        None => format!(
                            "slot {}: no report, fed {}, refused {}",
                            window.key.1, window.fed, window.refused
                        ),
                    })
                    .collect::<Vec<_>>()
                    .join("; ")
            );
            // **Or it is fed, answering, and too slow.** Backpressure first (the queue
            // says so directly), then the rate itself.
            if self.lanes_slow(endpoint, &members) && self.rebuild_for_backpressure(endpoint) {
                continue;
            }
            if self.rate_collapsed(endpoint, &members) && self.rebuild_for_slow_rate(endpoint) {
                continue;
            }
            if !all_silent {
                continue;
            }
            // Every lane is fed and silent: move the endpoint, then rebuild the claim so
            // its replacement set is dialled on the carrier that just changed.
            let other = match chosen {
                crate::transport::carrier::Carrier::Mhd => crate::transport::carrier::Carrier::Tcp,
                crate::transport::carrier::Carrier::Tcp => crate::transport::carrier::Carrier::Mhd,
            };
            let Ok(guard) = self.claims.lock() else {
                return;
            };
            let Some(args) = guard.get(&endpoint).map(|entry| Arc::clone(&entry.args)) else {
                continue;
            };
            drop(guard);
            self.move_and_rebuild(endpoint, &args, other);
        }
    }

    /// Dial one more lane for a claim, at most once per backoff step.
    ///
    /// `grow` separates the two reasons a dial happens, and they are not the same
    /// bookkeeping:
    ///
    /// * **restore** (`grow == false`) — a lane failed and the claim is short of
    ///   the want it already has. Raising the want here is what turned one lost
    ///   lane into an unbounded one (`HANDOFF.md` §4 I);
    /// * **transfer** (`grow == true`) — a lend moved a lane's want from the donor
    ///   to this claim, so the receiver's want rises with the channel it is about
    ///   to hold.
    ///
    /// A dial that fails leaves the want alone and doubles the wait to the next
    /// one; the attempt after [`LANE_DIAL_WARN_AFTER`] reports itself at `WARN`
    /// once, because a claim that cannot get a lane is a fact an operator needs
    /// and a per-second line is not.
    fn dial(&self, endpoint: &Endpoint, grow: bool) {
        let args = self.claims.lock().ok().and_then(|mut claims| {
            let entry = claims.get_mut(endpoint)?;
            let now = std::time::Instant::now();
            if now < entry.next_dial_at {
                return None;
            }
            entry.dial_attempts = entry.dial_attempts.saturating_add(1);
            let wait = lane_dial_backoff(entry.dial_attempts);
            entry.next_dial_at = now + wait;
            if grow {
                entry.target = entry.target.saturating_add(1);
            }
            // **No carrier switch here.** The choice is one per endpoint while a claim
            // is one of five, so five claims asking for "the other carrier" in the same
            // tick alternate it five times and land it wherever the last one left it
            // (`HANDOFF.md` §4 I). The carrier moves in `claim_fallback_step`, on the
            // claim's own evidence and once per chance; the repair here is the rebuild.
            if entry.dial_attempts == LANE_DIAL_WARN_AFTER {
                warn!(
                    "Lane allocator: claim {endpoint} has dialled for a lane {} times without \
                     getting one; retrying at most every {} s",
                    entry.dial_attempts,
                    wait.as_secs().max(1)
                );
            } else {
                debug!(
                    "Lane allocator: claim {endpoint} dials a lane (attempt {}, next in {} s)",
                    entry.dial_attempts,
                    wait.as_secs().max(1)
                );
            }
            Some(Arc::clone(&entry.args))
        });
        if let Some(args) = args {
            spawn_data_channel(args, None, None, std::time::Instant::now());
        }
    }

    /// Ask the session to rebuild this claim's data plane.
    fn restart(&self, service: ServiceId) {
        let _ = self.req_tx.send(SessionRequest::Restart(service));
    }

    /// Has this claim had time to open its share of lanes yet?
    fn mature(&self, endpoint: &Endpoint) -> bool {
        self.claims.lock().is_ok_and(|claims| {
            claims
                .get(endpoint)
                .is_some_and(|entry| entry.registered_at.elapsed() >= LANE_JOIN_GRACE)
        })
    }

    /// Has this claim failed to get a lane long enough that its own replacement
    /// path should be considered broken? Answers the service to rebuild.
    fn hopeless(&self, endpoint: &Endpoint) -> Option<ServiceId> {
        let service = {
            let claims = self.claims.lock().ok()?;
            let entry = claims.get(endpoint)?;
            if entry.dial_attempts < LANE_RESTART_AFTER
                || self.started.elapsed() < LANE_REBUILD_GRACE
            {
                return None;
            }
            entry.args.service_id
        };
        let switches = self
            .claims
            .lock()
            .ok()
            .and_then(|claims| {
                claims
                    .get(endpoint)
                    .map(|entry| entry.args.carrier.switches())
            })
            .unwrap_or(0);
        let mut restarted = self.restarted.lock().ok()?;
        if let Some((at, seen)) = restarted.get(endpoint) {
            // One rebuild per chance: the carrier has to have moved since the last
            // one, and the clock keeps a hopeless claim from a tight loop.
            if at.elapsed() < LANE_RESTART_COOLDOWN || *seen == switches {
                return None;
            }
        }
        restarted.insert(*endpoint, (std::time::Instant::now(), switches));
        Some(service)
    }

    /// The claim has the lanes it wants: its backoff, if any, is over.
    fn note_satisfied(&self, endpoint: &Endpoint) {
        if let Ok(mut claims) = self.claims.lock()
            && let Some(entry) = claims.get_mut(endpoint)
        {
            entry.dial_attempts = 0;
            entry.next_dial_at = std::time::Instant::now();
        }
    }
}

/// A registered service's live data plane.
struct ActiveService {
    /// Everything one data channel of this service needs.
    args: Arc<RunDataChannelArgs>,
    /// The multiplexed tunnel pool, when the service multiplexes its data
    /// plane. `None` means one connection per channel.
    ///
    /// The pool is *owned* by the session (see `ClientSession::pools`), not by
    /// this service: several services hold the same pool, so dropping one
    /// service must not tear the tunnels down.
    #[cfg(feature = "multiplex")]
    tunnel: Option<Tunnels>,
    /// The pool's key in the session, so the service can be counted against it.
    #[cfg(feature = "multiplex")]
    pool_key: Option<String>,
    /// The claimed endpoint this service's lanes carry, when it is a
    /// transparent service: the allocator names a claim by it.
    ///
    /// Gated with `mh_l3_client`: the lane allocator and carrier choice require
    /// `carrier`, not yamux, so a claim keeps its lanes on a no-multiplex build.
    #[cfg(mh_l3_client)]
    lane: Option<Endpoint>,
}

/// Open `count` data channels for a registered service.
///
/// The channels are the service's own: a v4 registration carries no pool (D5),
/// so the client opens what it needs and one more for every
/// `CreateDataChannelFor` the server sends. A UDP service's `udp_workers` are
/// opened when it becomes active; a TCP service opens none here (the server
/// asks for one channel per visitor), and the tunnel pool behind them starts
/// cold and grows on the first open.
fn open_channels(active: &ActiveService, count: usize) {
    // One request per channel; each takes the least-loaded tunnel, and the
    // reservation is charged before the first await, so back-to-back requests
    // land on distinct tunnels while the pool has them. A *stripe group* is
    // asked for one `CreateDataChannelForStripe` per stripe instead, which is
    // what makes that spread structural rather than a property of the pool's
    // current size (D24).
    for _ in 0..count {
        open_data_channel(active, None, std::time::Instant::now());
    }
}

/// Open one data channel for a service, as a stripe of a named group when the
/// server asked for one.
fn open_data_channel(
    active: &ActiveService,
    stripe: Option<StripeOpen>,
    queued_at: std::time::Instant,
) {
    // **When this end started the open, and how long the command sat queued.**
    // Absolute epoch milliseconds so it joins with the server's `ask_ms` for the
    // same group: `now_ms - ask_ms - queued_us` is what the command spent on the
    // control session itself, with this end's own queueing taken out.
    if crate::transport::stats::enabled() {
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
        // `StripeOpen` only exists with the multiplex feature, so the group is
        // read through the same gate that gives it a field.
        #[cfg(feature = "multiplex")]
        let group = stripe.as_ref().map_or(0, |s| s.group);
        #[cfg(not(feature = "multiplex"))]
        let group = 0;
        info!(
            group,
            now_ms,
            queued_us = u64::try_from(queued_at.elapsed().as_micros()).unwrap_or(u64::MAX),
            "mhd channel open started"
        );
    }
    // Every data channel this end dials, with the service it serves and whether
    // it is a claim's lane. A dial that never happens and a dial that is refused
    // before it reaches the wire look identical without this line, and the L3
    // acceptance's failure was exactly that ambiguity: the claim had no lane, the
    // counters said so, and nothing said whether this end ever asked for one.
    #[cfg(mh_l3_client)]
    debug!(
        service = %active.args.service_id,
        claim = ?active.lane,
        stripe = stripe.is_some(),
        "dialling a data channel"
    );
    #[cfg(not(mh_l3_client))]
    debug!(
        service = %active.args.service_id,
        stripe = stripe.is_some(),
        "dialling a data channel"
    );
    #[cfg(feature = "multiplex")]
    let tunnel = active.tunnel.as_ref();
    #[cfg(not(feature = "multiplex"))]
    let tunnel = None;
    spawn_data_channel(active.args.clone(), tunnel, stripe, queued_at);
}

/// One endpoint's control session: the connection, its command loop, and every
/// service that dials that endpoint (D1).
///
/// The session owns the connection — one `tokio::io::split` gives it a reader
/// half for the server's commands and a writer half for its own
/// [`SessionCmd`]s. A service never touches the socket: it hands over a
/// [`ServiceSlot`] and is answered with service-tagged commands.
struct ClientSession {
    /// The endpoint this session dials (its server profile's control
    /// address) — the session's identity in logs.
    remote_addr: String,
    /// The wire stack the session dials with, shared with the data plane of
    /// every service that joined it.
    transport: Arc<ClientTransport>,
    /// The profile's `heartbeat_timeout`: an explicit constraint, or `None` to
    /// derive the timeout from the server's declared cadence.
    default_heartbeat_timeout: Option<u64>,
    /// The server profile's carrier preference for this session's data plane.
    #[cfg(any(feature = "multiplex", mh_l3_client))]
    carrier_preference: CarrierPreference,
    /// Registrations the client asks for.
    req_rx: mpsc::UnboundedReceiver<SessionRequest>,
    /// The status API's asks, answered from this session's own state. A
    /// session without a status listener still holds the receiver: an ask
    /// channel nobody closes is one fewer conditional in the session loop.
    ask_rx: mpsc::UnboundedReceiver<crate::status::SessionAsk>,
    /// The session's own connection state, shared with the status answer so a
    /// reconnecting session can state why it is not answering.
    health: crate::status::SessionHealth,
    /// The client's shutdown signal.
    shutdown_rx: oneshot::Receiver<u8>,
    /// Services this session carries, by the id the client allocated.
    services: HashMap<ServiceId, ServiceEntry>,
    /// Services the server reported dropped *while a registration was in
    /// flight*. They are re-registered once that registration is done rather
    /// than from inside it, which would nest one verdict wait in another.
    pending_drops: Vec<ServiceId>,
    /// When each service last finished a rebuild. A drop report inside
    /// [`REBUILD_DROP_GRACE`] belongs to the data plane that rebuild replaced.
    rebuilt_at: std::sync::Mutex<HashMap<ServiceId, std::time::Instant>>,
    /// Where a failed channel open reports its group, and the session loop's end
    /// of it: the loop is the only place that can write a session command
    /// (§4.465).
    #[cfg(feature = "multiplex")]
    refuse_tx: mpsc::UnboundedSender<SessionCmd>,
    refuse_rx: mpsc::UnboundedReceiver<SessionCmd>,
    /// The session's tunnel pools, by key
    /// (`session:<data endpoint>:<data transport>`).
    ///
    /// The session owns it, not a service: every service of the session on
    /// that data transport draws on the same connections, and dropping one
    /// service must not tear them down.
    #[cfg(feature = "multiplex")]
    pools: HashMap<String, Tunnels>,
    /// The client's UDP pin accounting, shared by every hub of this session's
    /// services: a tunnel with pinned peers is never shrunk (D30).
    #[cfg(feature = "multiplex")]
    pins: Arc<crate::transport::multiplex::PinRegistry>,
    /// The lane allocator this session's transparent claims share.
    ///
    /// One per session, not one per claim: the lane budget is the client's, so
    /// the claims that share it are the claims the allocator can move a lane
    /// between — and they are exactly the claims that dial this session.
    #[cfg(mh_l3_client)]
    lane_pool: Option<Arc<LanePool>>,
    /// A second handle on this session's own request channel, so the lane
    /// allocator can ask for a drain without owning the writer.
    #[cfg(mh_l3_client)]
    req_tx: mpsc::UnboundedSender<SessionRequest>,
    /// What the server said about those drains, shared with the allocator.
    #[cfg(mh_l3_client)]
    lane_drains: Arc<LaneDrainState>,
    /// One carrier decision per data endpoint this session's services dial.
    ///
    /// The scope is the endpoint because the network path is: services dialing
    /// the same address share the decision (and the one bounded attempt it
    /// costs), while a service with its own `remote_addr` makes its own.
    #[cfg(any(feature = "multiplex", mh_l3_client))]
    carriers: HashMap<String, Arc<crate::transport::carrier::CarrierChoice>>,
}

/// One service as the status answer states it: the slot's configured shape
/// beside the session's registration state, the server's refusal reason and the
/// local-backend failure counters the service's data channels write.
fn service_status_snapshot(
    entry: &ServiceEntry,
    remote_addr: &str,
) -> crate::status::ServiceSnapshot {
    let service = &entry.slot.service;
    let health = entry.slot.health.snapshot();
    crate::status::ServiceSnapshot {
        name: service.name.clone(),
        kind: crate::status::kind_name(service.service_type),
        profile: service.profile().name.clone(),
        session: remote_addr.to_owned(),
        data_transport: entry.slot.transport.kind(),
        remote_addr: service.remote_bind_addr.clone(),
        local_addr: service.local_addr.clone(),
        state: match entry.state {
            ServiceState::Registering => "registering",
            ServiceState::Active(_) => "active",
            ServiceState::Rejected => "rejected",
        },
        error: entry.last_error.clone(),
        local_failures: health.failures,
        last_local_error: health.last_error,
    }
}

impl ClientSession {
    /// Drive the session until the client shuts it down, reconnecting with the
    /// usual backoff after a *retryable* failure.
    ///
    /// A [`SessionFatal`] error ends the task instead: no retry can fix a
    /// dialect mismatch or a refused Noise handshake, and the operator has to
    /// act.
    async fn drive(mut self, retry_backoff_max: Option<u64>) {
        let mut start = Instant::now();
        // Consecutive failures in the current outage: what the adaptive cap
        // reads. A session that stayed up for more than a few seconds starts
        // over, so the count describes one outage.
        let mut failures: u32 = 0;
        let mut logged_cap: Option<u64> = None;
        // A session that starts before its server retries every second. The
        // first line tells the operator what is happening; the hundredth only
        // fills the log, so it is a `debug`.
        let retry_notice = RepeatNotice::new();

        loop {
            self.health.attempting();
            let outcome = self
                .run()
                .await
                .with_context(|| "Failed to run the control session");
            // **The pools belong to the connection that ran.** However `run`
            // ended, the tunnels it built carry its session nonce and the next
            // connection will issue a new one: shut them down now rather than
            // leave a stale pool repairing with a nonce the server refuses
            // until the reconnect sweep happens to clear the map. A data
            // channel of the old session may still hold a handle for a moment;
            // the closed pool refuses opens and is hidden from `live_pools`.
            self.shutdown_pools();
            match outcome {
                Ok(()) => {
                    // `run` returns `Ok` only after the shutdown signal broke
                    // its loop, so there is nothing left to reconnect for.
                    return;
                }
                Err(err) => {
                    if self.shutdown_rx.try_recv() != Err(oneshot::error::TryRecvError::Empty) {
                        return;
                    }

                    let reason = format!("{err:#}");
                    // A dialect mismatch or a refused Noise handshake: a human
                    // must act, and a retry loop would only hide the reason.
                    if err.downcast_ref::<SessionFatal>().is_some() {
                        if start.elapsed() > Duration::from_secs(3) {
                            failures = 0;
                        }
                        failures = failures.saturating_add(1);
                        error!("{reason}");
                        self.health.failed(reason, failures);
                        return;
                    }

                    if start.elapsed() > Duration::from_secs(3) {
                        // The session ran for at least 3 secs and then dropped:
                        // this is a new outage.
                        failures = 0;
                        // It was up, so the next failure is news again.
                        retry_notice.clear();
                    }

                    failures = failures.saturating_add(1);
                    let cap = retry_backoff_max.unwrap_or_else(|| backoff_cap(failures));
                    if logged_cap != Some(cap) {
                        debug!(
                            failures,
                            cap_secs = cap,
                            explicit = retry_backoff_max.is_some(),
                            "control-channel retry backoff cap"
                        );
                        logged_cap = Some(cap);
                    }
                    let mut retry_backoff = run_control_chan_backoff(cap).build();
                    if let Some(duration) = retry_backoff.next() {
                        retry_notice.report(
                            || info!("{reason}. Retry in {:?}...", duration),
                            || debug!("{reason}. Retry in {:?}...", duration),
                        );
                        self.health
                            .backoff(reason, failures, std::time::Instant::now() + duration);
                        time::sleep(duration).await;
                    } else {
                        // Should never be reached with the current backoff
                        // policy, but keep the session alive instead of
                        // panicking.
                        let duration = Duration::from_secs(1);
                        warn!("{reason}. Backoff exhausted, retrying in 1s");
                        self.health
                            .backoff(reason, failures, std::time::Instant::now() + duration);
                        time::sleep(duration).await;
                    }

                    start = Instant::now();
                }
            }
        }
    }

    /// One connection's life: connect, authenticate once, then serve every
    /// service until the connection or the shutdown ends it.
    #[expect(
        clippy::too_many_lines,
        reason = "the session loop: every control command, the refusal report and shutdown. \
                  Splitting the match is a refactor for its own commit."
    )]
    async fn run(&mut self) -> Result<()> {
        let mut control_addr = AddrMaybeCached::new(&self.remote_addr);
        control_addr.resolve().await?;

        let conn = self
            .transport
            .connect(&control_addr)
            .await
            .with_context(|| format!("Failed to connect to {}", self.remote_addr))?;
        conn.hint(SocketOpts::for_control_channel());
        // Buffered so the handshake can peek at the ack's first byte and read
        // the shape the server actually sent (see `handshake`).
        let mut conn = BufReader::new(conn);

        let (nonce, interval) = self.handshake(&mut conn).await?;
        let heartbeat_timeout = self.heartbeat_timeout(interval)?;
        self.health.connected();

        // One split, two jobs: this task reads the server's commands from `rd`
        // and writes registrations to `wr`. Nothing else writes on a control
        // session — a service's data channels are their own connections.
        let (rd, mut wr) = tokio::io::split(conn);
        // A second buffer, around the read half only: `tokio::io::split`
        // hands out a plain `AsyncRead`, and the registration path has to
        // *peek* at the next frame's first byte to tell a verdict from a
        // sibling's command (`await_verdict`). The inner buffer is empty once
        // the handshake has read its frame, so nothing is copied twice.
        let mut rd = BufReader::new(rd);
        // The frame in flight, held across the loop's iterations: `select!`
        // recreates the read each time its other branch wins, and a read that
        // starts over would lose the tag byte it had already consumed (see
        // `ControlFrame`).
        let mut frame = crate::protocol::ControlFrame::new();

        info!("Control session established, remote {}", self.remote_addr);

        // Apply whatever the client asked for while this session was
        // connecting *before* re-registering: a service deleted in the
        // meantime must not come back for one round.
        self.apply_pending_requests();
        for id in self.services_to_reregister() {
            self.register(id, &nonce, &mut rd, &mut wr).await?;
            self.drain_dropped(&nonce, &mut rd, &mut wr).await?;
        }

        loop {
            // The earliest transiently refused service is due for a retry, if
            // any. Recomputed every iteration so the timer follows a retry's
            // new backoff and a service that became active drops out.
            let next_retry = self.next_service_retry();
            tokio::select! {
                cmd = read_control_cmd(&mut rd, &mut frame) => match cmd? {
                    // A visitor needs a channel for that service.
                    ControlChannelCmd::CreateDataChannelFor(id) => {
                        debug!(%id, "client asked for a data channel");
                        // Stamped here, not in the task: everything the client
                        // reports starts at that task's first poll, so a command
                        // that waited in this loop is otherwise invisible — and
                        // this loop is one task doing decode, placement and
                        // spawn at four thousand commands a second.
                        self.open_channel(id, std::time::Instant::now());
                    }
                    // A visitor's stripe group: the group is known, so the
                    // channel can be placed on a tunnel of its own (D24).
                    ControlChannelCmd::CreateDataChannelForStripe(id, group, index, count) => {
                        if crate::transport::stats::enabled() {
                            // The same group the server stamped when it asked: the
                            // difference is the control-plane hop, and its size
                            // decides between deleting the request and deleting the
                            // hand-off.
                            debug!(
                                group = u32::from_be_bytes(group),
                                at_us = crate::transport::stats::epoch_us(),
                                "channel request read by the client"
                            );
                        }
                        debug!(%id, group = %hex::encode(group), index, count, "client asked for a stripe");
                        self.open_stripe_channel(id, group, index, count, std::time::Instant::now());
                    }
                    // The server will never forward that group: the stripes
                    // parked for it are capacity nobody can use.
                    ControlChannelCmd::ReleaseStripedGroup(id, group) => {
                        self.release_stripe_group(id, group);
                    }
                    // The same cue as the other control loop: stop this group at a
                    // frame boundary so its send direction drains instead of being cut.
                    ControlChannelCmd::PrepareMove(id, group) => self.prepare_move(id, group),
                    ControlChannelCmd::HeartBeat => (),
                    // What the server offered one of this claim's lanes, and
                    // what that lane's queue refused there. Recorded against
                    // the lane, on the hub that owns it: the loss on a
                    // transparent claim happens where the packets are offered
                    // (the server), so this is the only view of it this end
                    // will ever have.
                    ControlChannelCmd::CarrierReport(id, lane, offered, refused, seq) => {
                        self.note_lane_report(id, lane, offered, refused, seq);
                    }
                    // The peer's half of a tunnel's ARQ health: what the
                    // server's session for that tunnel emitted and re-sent.
                    // Without it the carrier rule sees only what this end sent,
                    // which on a downstream workload is nothing (HANDOFF.md).
                    #[cfg(feature = "multiplex")]
                    ControlChannelCmd::TunnelHealth(id, tunnel, out, resent, handed, seq) => {
                        self.note_tunnel_report(id, tunnel, out, resent, handed, seq);
                    }
                    // No tunnels exist without `multiplex`, so no report can
                    // arrive: the arm exists for exhaustiveness alone.
                    #[cfg(not(feature = "multiplex"))]
                    ControlChannelCmd::TunnelHealth(..) => {}
                    // The peer's half of a lane retirement: it holds no flow in
                    // the lane, or it does not know the lane at all. Recorded
                    // for the allocator, which is what may now retire it.
                    ControlChannelCmd::LaneDrainAck(id, lane, state) => {
                        self.note_lane_drain(id, lane, state);
                    }
                    // The server lost that service's listener; re-register it.
                    ControlChannelCmd::ServiceDropped(id) => {
                        self.pending_drops.push(id);
                        self.drain_dropped(&nonce, &mut rd, &mut wr).await?;
                    }
                    // Tag 0 is the v3 command: a server that answers in that
                    // dialect is a mismatch this client must report, not
                    // mis-read as an ack frame.
                    ControlChannelCmd::CreateDataChannel => {
                        bail!(
                            "Protocol violation: the server sent the v3-only command \
                             `CreateDataChannel` on a v{CURRENT_PROTO_VERSION} control session"
                        );
                    }
                },
                req = self.req_rx.recv() => match req {
                    Some(SessionRequest::Register(slot)) => {
                        let id = slot.id;
                        self.services.insert(
                            id,
                            ServiceEntry {
                                slot,
                                state: ServiceState::Registering,
                                last_error: None,
                                retry_at: None,
                                retry_attempts: 0,
                            },
                        );
                        self.register(id, &nonce, &mut rd, &mut wr).await?;
                        self.drain_dropped(&nonce, &mut rd, &mut wr).await?;
                    }
                    Some(SessionRequest::Deregister(id)) => {
                        self.deregister(id, &mut wr).await?;
                    }
                    #[cfg(mh_l3_client)]
                    Some(SessionRequest::Restart(id)) => {
                        // **The deregistration has to reach the wire.** Taking the entry
                        // first and then calling `self.deregister` sent nothing: that
                        // method only writes the command when its own `remove` returns
                        // something, and the entry was already gone — so the server kept
                        // the old registration, the `Register` that followed was a second
                        // registration of a service it still held, and the claim stayed
                        // dead. Measured 2026-11-27 on the release sweep: seven client
                        // rebuilds, **one** registration on the server (`HANDOFF.md`
                        // §4 I.1).
                        if self.services.contains_key(&id) {
                            #[cfg(mh_l3_client)]
                            self.forget_claim(id);
                            if let Some(entry) = self.services.remove(&id) {
                                debug!("Deregistering service {id} for a rebuild");
                                write_session_cmd(&mut wr, &SessionCmd::Deregister(id)).await?;
                                // **Let the peer finish tearing the claim down.** A
                                // deregistration is asynchronous on the server: its
                                // claim's task ends when its channel set does, and a
                                // registration that lands inside that window opens lanes
                                // that join and carry nothing (`HANDOFF.md` §4 I). The
                                // pause is the same order as the server's own
                                // replacement backoff.
                                tokio::time::sleep(LANE_RESTART_PAUSE).await;
                                self.services.insert(
                                    id,
                                    ServiceEntry {
                                        slot: entry.slot,
                                        state: ServiceState::Registering,
                                        last_error: None,
                                        retry_at: None,
                                        retry_attempts: 0,
                                    },
                                );
                                self.register(id, &nonce, &mut rd, &mut wr).await?;
                                self.note_rebuilt(id);
                                self.drain_dropped(&nonce, &mut rd, &mut wr).await?;
                                info!("Service {id}: data plane rebuilt");
                            }
                        }
                    }
                    #[cfg(mh_l3_client)]
                    Some(SessionRequest::DrainLane { service, lane, cancel }) => {
                        let cmd = if cancel {
                            SessionCmd::CancelDrain(service, lane)
                        } else {
                            SessionCmd::DrainLane(service, lane)
                        };
                        write_session_cmd(&mut wr, &cmd).await?;
                    }
                    // The client is gone.
                    None => break,
                },
                ask = self.ask_rx.recv() => self.answer_ask(ask),
                () = wait_for_heartbeat(heartbeat_timeout) => {
                    bail!(
                        "Heartbeat timed out after {} seconds",
                        heartbeat_timeout.unwrap_or_default().as_secs()
                    );
                }
                // A refusal owed to the server (channel open failed, or move
                // offer declined): tell it at once instead of leaving the server
                // parked on its own budget or on an open offer.
                Some(cmd) = self.refuse_rx.recv() => {
                    write_session_cmd(&mut wr, &cmd).await?;
                }
                // A service refused for a condition that can clear (a bind
                // conflict, a claim another registration held) is due for its
                // next attempt. `none` means no service is waiting: the future
                // is pending and this branch never fires.
                () = wait_for_service_retry(next_retry) => {
                    for id in self.due_service_retries() {
                        self.register(id, &nonce, &mut rd, &mut wr).await?;
                        self.drain_dropped(&nonce, &mut rd, &mut wr).await?;
                    }
                }
                _ = &mut self.shutdown_rx => break,
            }
        }

        info!("Control session shutdown");
        Ok(())
    }

    /// A reconnect starts from nothing: the server has forgotten every service
    /// of this session, so they all go back to `Registering` — including a
    /// service the server once refused, because that verdict belonged to the
    /// server (or its policy) this session just left — and the ids to
    /// re-register come back in order.
    ///
    /// The tunnel pools go with the connection they were built on: their
    /// tunnels carry the *previous* session nonce and died with it, so a pool
    /// kept across a reconnect can only refuse streams, and its growth would be
    /// rejected as a stale nonce. They are **shut down**, not merely forgotten:
    /// a data channel of the old session may still hold a handle, and a pool
    /// that kept repairing would do so with the stale nonce. Each service builds
    /// a fresh pool when it re-activates.
    fn services_to_reregister(&mut self) -> Vec<ServiceId> {
        if let Ok(mut rebuilt) = self.rebuilt_at.lock() {
            rebuilt.clear();
        }
        self.shutdown_pools();
        for entry in self.services.values_mut() {
            entry.state = ServiceState::Registering;
            entry.last_error = None;
            entry.retry_at = None;
            entry.retry_attempts = 0;
        }
        let mut ids: Vec<ServiceId> = self.services.keys().copied().collect();
        ids.sort_unstable();
        ids
    }

    /// The earliest instant a transiently refused service is due for its next
    /// registration attempt, if any service is waiting.
    fn next_service_retry(&self) -> Option<Instant> {
        self.services
            .values()
            .filter_map(|entry| entry.retry_at)
            .min()
    }

    /// Move every service whose retry is due back into `Registering` and
    /// return its id in order. The backoff index is kept, so an attempt that is
    /// refused again backs off further; becoming active resets it.
    fn due_service_retries(&mut self) -> Vec<ServiceId> {
        let now = Instant::now();
        let mut ids: Vec<ServiceId> = self
            .services
            .iter_mut()
            .filter(|(_, entry)| entry.retry_at.is_some_and(|at| at <= now))
            .map(|(id, entry)| {
                entry.retry_at = None;
                entry.last_error = None;
                entry.state = ServiceState::Registering;
                *id
            })
            .collect();
        ids.sort_unstable();
        ids
    }

    /// Stop every tunnel pool this session holds: see [`Tunnels::shutdown`].
    /// The pools are keyed by endpoint and transport, and a reconnect rebuilds
    /// them for its own nonce.
    #[cfg(feature = "multiplex")]
    fn shutdown_pools(&mut self) {
        for (key, tunnel) in self.pools.drain() {
            debug!(pool = %key, "shutting down the session's tunnel pool");
            tunnel.shutdown();
        }
    }

    /// A build without `multiplex` holds no pool.
    #[cfg(not(feature = "multiplex"))]
    #[expect(
        clippy::unused_self,
        reason = "the multiplex build's same method drains the session's pools; one call site keeps one shape"
    )]
    fn shutdown_pools(&mut self) {}

    /// The session handshake: the hello that names the session, the server's
    /// v4 answer, and the ack that declares the server's heartbeat cadence.
    ///
    /// Returns the nonce the server issued — the data plane's credential — and
    /// the cadence it declared.
    async fn handshake(&mut self, conn: &mut BufReader<ClientStream>) -> Result<(Nonce, u64)> {
        // A random session tag: the session's identity is no longer derivable
        // from a service name the way a v3 digest was.
        let mut tag = [0u8; HASH_WIDTH_IN_BYTES];
        rand::rngs::SysRng.try_fill_bytes(&mut tag)?;
        debug!("Sending hello");
        let hello_send = ControlChannelHello(CURRENT_PROTO_VERSION, tag);
        conn.write_all(&postcard::to_stdvec(&hello_send)?).await?;
        conn.flush().await?;

        // Read hello. A server older than this client fails its version check
        // and closes without a reply, which surfaces here as a read error; the
        // version is checked as well, because a peer that answers in another
        // dialect would otherwise be discovered halfway through the session, or
        // not at all.
        debug!("Reading hello");
        let (version, hello) = read_hello(conn)
            .await
            .map_err(|e| unanswered_hello_error(&self.remote_addr, &e))?;
        if !SUPPORTED_PROTO_VERSIONS.contains(&version) {
            return Err(SessionFatal(format!(
                "The server answered in protocol v{version}, which this client does not accept: \
                 this build speaks protocol v{CURRENT_PROTO_VERSION} and accepts \
                 {SUPPORTED_PROTO_VERSIONS:?}. Upgrade the server to this version, or run a client \
                 that matches it."
            ))
            .into());
        }
        let ControlChannelHello(_, nonce) = hello else {
            bail!("Unexpected type of hello");
        };

        // The Noise handshake already authenticated both static keys, so the
        // server answers with the session cadence alone.
        debug!("Reading session ack");
        let ack = read_register_result(conn).await?;
        match ack {
            Ack::SessionOk {
                heartbeat_interval_secs,
            } => Ok((nonce, heartbeat_interval_secs)),
            v => bail!("Unexpected session ack: {v}"),
        }
    }

    /// The session's heartbeat timeout, from the cadence the server declared
    /// and the profile's `heartbeat_timeout` (see [`resolve_heartbeat_timeout`]).
    fn heartbeat_timeout(&self, interval: u64) -> Result<Option<Duration>> {
        resolve_heartbeat_timeout(interval, self.default_heartbeat_timeout)
    }

    /// Answer one status ask, or drop the channel when the asker is gone.
    fn answer_ask(&self, ask: Option<crate::status::SessionAsk>) {
        match ask {
            Some(crate::status::SessionAsk::Snapshot(tx)) => {
                let _ = tx.send(self.status_view());
            }
            // The status task is gone: nothing asks again.
            None => {}
        }
    }

    /// This session's own answer to a status ask: its services, its
    /// transparent claims and the keys of the pools it owns.
    ///
    /// Built from the same maps the session loop mutates, under no lock that
    /// matters — the ask arrives on the session's own select branch, so the
    /// read cannot race the write. The pools' counters are *not* answered
    /// here: they are a process registry (`live_pools`) the status task reads
    /// directly. The keys are, so the report can tell the pools this session
    /// owns from a registry entry whose session has stopped answering.
    fn status_view(&self) -> crate::status::SessionView {
        let services = self
            .services
            .values()
            .map(|entry| service_status_snapshot(entry, &self.remote_addr))
            .collect();

        #[cfg(mh_l3_client)]
        let claims = self.lane_pool.as_ref().map_or_default(|pool| {
            let claims: HashMap<String, (String, u16)> = self
                .services
                .values()
                .map(|entry| {
                    (
                        entry.slot.service.remote_bind_addr.clone(),
                        (
                            entry.slot.service.name.clone(),
                            entry.slot.service.transparent_lanes,
                        ),
                    )
                })
                .collect();
            pool.snapshot()
                .0
                .into_iter()
                .map(|load| {
                    let endpoint = load.endpoint.to_string();
                    let (name, configured_lanes) = claims
                        .get(&endpoint)
                        .cloned()
                        .unwrap_or_else(|| (endpoint.clone(), 0));
                    crate::status::ClaimSnapshot {
                        name,
                        endpoint,
                        configured_lanes: Some(configured_lanes),
                        lanes: load
                            .lanes
                            .into_iter()
                            .map(|lane| crate::status::LaneStatus {
                                slot: lane.slot,
                                flows: lane.flows,
                                handover: lane.handover,
                            })
                            .collect(),
                    }
                })
                .collect()
        });

        #[cfg(not(mh_l3_client))]
        let claims = Vec::new();

        #[cfg(feature = "multiplex")]
        let pool_keys: Vec<String> = self.pools.keys().cloned().collect();
        #[cfg(not(feature = "multiplex"))]
        let pool_keys = Vec::new();

        #[cfg(any(feature = "multiplex", mh_l3_client))]
        let carriers = self
            .carriers
            .values()
            .map(|choice| {
                let decision = choice.decision();
                crate::status::CarrierSnapshot {
                    endpoint: decision.endpoint,
                    carrier: decision.carrier.as_str(),
                    preference: match decision.preference {
                        None => "auto",
                        Some(Carrier::Mhd) => "mhd",
                        Some(Carrier::Tcp) => "tcp",
                    },
                    reason: decision.reason,
                    since_s: decision.since.as_secs(),
                    reconsider_in_ms: decision
                        .reconsider_in
                        .map(|wait| u64::try_from(wait.as_millis()).unwrap_or(u64::MAX)),
                }
            })
            .collect::<Vec<_>>();
        #[cfg(not(any(feature = "multiplex", mh_l3_client)))]
        let carriers = Vec::new();

        crate::status::SessionView {
            services,
            claims,
            carriers,
            pool_keys,
        }
    }

    /// Apply every request already queued, without waiting for one.
    ///
    /// Called once a connection is up, before the re-registration sweep: a
    /// service the client deleted while this session was connecting must not
    /// be re-registered for a round.
    fn apply_pending_requests(&mut self) {
        while let Ok(req) = self.req_rx.try_recv() {
            match req {
                SessionRequest::Register(slot) => {
                    let id = slot.id;
                    self.services.insert(
                        id,
                        ServiceEntry {
                            slot,
                            state: ServiceState::Registering,
                            last_error: None,
                            retry_at: None,
                            retry_attempts: 0,
                        },
                    );
                }
                SessionRequest::Deregister(id) => {
                    #[cfg(mh_l3_client)]
                    self.forget_claim(id);
                    self.services.remove(&id);
                }
                // A drain ask that arrives while the session is (re)connecting
                // is about lanes of the *previous* connection: they are gone
                // with it, and the allocator re-asks on its next tick if it
                // still wants one.
                #[cfg(mh_l3_client)]
                SessionRequest::DrainLane { .. } => {}
                // A rebuild that arrives while the session is (re)connecting is
                // already happening: the service is re-registered by the sweep
                // that follows this call, from the slot this end still holds.
                #[cfg(mh_l3_client)]
                SessionRequest::Restart(_) => {}
            }
        }
    }

    /// Send one `SessionCmd::Register` and wait for the server's verdict.
    ///
    /// The verdict is that service's own outcome: a rejection marks the
    /// service and leaves the session and its siblings running (D2).
    async fn register<R, W>(
        &mut self,
        id: ServiceId,
        nonce: &Nonce,
        rd: &mut R,
        wr: &mut W,
    ) -> Result<()>
    where
        R: AsyncBufRead + Unpin,
        W: AsyncWrite + Unpin,
    {
        let Some(entry) = self.services.get(&id) else {
            return Ok(());
        };
        let name = entry.slot.service.name.clone();
        let reg = entry.slot.registration()?;
        write_session_cmd(wr, &SessionCmd::Register(reg)).await?;

        debug!(service = %name, "Waiting for the registration result");
        match self.await_verdict(rd).await? {
            Ack::Ok => {}
            Ack::RegisterRejected(reason) => {
                // Per-service: the session and the siblings are untouched (D2).
                // The reason is the server's own sentence and names what it
                // refused for (`allow_ports`, the missing `[server.transparent]`
                // switch, a port conflict, ...), so this end classifies it: a
                // condition that can clear is retried with backoff, a policy
                // refusal is terminal until a reconnect or a reload replays it.
                let retryable = rejection_is_retryable(&reason);
                let Some(entry) = self.services.get_mut(&id) else {
                    debug!(
                        service = %name,
                        "the server rejected service {name} after this end dropped it: {reason}"
                    );
                    return Ok(());
                };
                entry.last_error = Some(reason.clone());
                entry.state = ServiceState::Rejected;
                if !retryable {
                    entry.retry_at = None;
                    error!(
                        "Server rejected service {name}: {reason}. This is a policy refusal: \
                         giving up on that service until a reconnect or a config reload; fix \
                         what the reason names — in the client config or in the server's \
                         policy — then reload."
                    );
                    return Ok(());
                }
                entry.retry_attempts = entry.retry_attempts.saturating_add(1);
                let attempts = entry.retry_attempts;
                let delay = service_retry_backoff(attempts);
                entry.retry_at = Some(Instant::now() + delay);
                if attempts == 1 {
                    warn!(
                        "Server rejected service {name}: {reason}. The condition can clear on \
                         the server; retrying in {delay:?} (backoff caps at {}s).",
                        SERVICE_RETRY_MAX.as_secs()
                    );
                } else {
                    debug!(
                        service = %name,
                        attempts,
                        "Server rejected service {name} again: {reason}. Retrying in {delay:?}."
                    );
                }
                return Ok(());
            }
            v @ Ack::SessionOk { .. } => bail!(
                "Protocol violation: the server answered a service registration with a session \
                 ack ({v})"
            ),
            v @ Ack::TunnelRefused => bail!(
                "Protocol violation: the server answered a service registration with a tunnel \
                 refusal ({v})"
            ),
        }

        self.activate(id, nonce).await
    }

    /// Wait for the verdict of the registration in flight.
    ///
    /// The verdict is not necessarily the next thing on the wire: the
    /// session's writer is a single queue shared by every service, so a
    /// sibling's `CreateDataChannelFor` can be queued between a `Register` and
    /// its ack — the server only orders the verdict against *that service's*
    /// own commands. Reading the next frame as an ack would then misparse a
    /// command, so the shapes are told apart first: a framed ack starts with
    /// its length prefix's high byte, which is zero for every ack the server
    /// sends, while a v4 command's tag is 1..=3.
    ///
    /// A `ServiceDropped` is queued rather than served here: re-registering
    /// from inside a registration would nest one verdict wait in another.
    async fn await_verdict<R: AsyncBufRead + Unpin>(&mut self, rd: &mut R) -> Result<Ack> {
        // This loop is not a `select!`, so nothing cancels the read mid-frame;
        // the frame is still the reader's state rather than a local buffer, so
        // the one reader serves both callers.
        let mut frame = crate::protocol::ControlFrame::new();
        loop {
            let framed = {
                let peek = rd
                    .fill_buf()
                    .await
                    .with_context(|| "Failed to read the registration result")?;
                match peek.first() {
                    Some(0) => true,
                    Some(_) => false,
                    None => bail!(
                        "The server closed the control session while a registration was in flight"
                    ),
                }
            };
            if framed {
                return read_register_result(rd).await;
            }
            match read_control_cmd(rd, &mut frame).await? {
                ControlChannelCmd::CreateDataChannelFor(id) => {
                    self.open_channel(id, std::time::Instant::now());
                }
                ControlChannelCmd::CreateDataChannelForStripe(id, group, index, count) => {
                    self.open_stripe_channel(id, group, index, count, std::time::Instant::now());
                }
                ControlChannelCmd::ReleaseStripedGroup(id, group) => {
                    self.release_stripe_group(id, group);
                }
                // The server is about to move this visitor: stop the group at a
                // frame boundary so both ends are empty when the socket is handed
                // over. Without it this end's send direction is cut mid-frame by the
                // half-close grace and its last frames are lost.
                ControlChannelCmd::PrepareMove(id, group) => self.prepare_move(id, group),
                ControlChannelCmd::HeartBeat => (),
                ControlChannelCmd::ServiceDropped(id) => self.pending_drops.push(id),
                // A report that arrives while a registration is in flight is
                // still the server's view of a live lane: recorded the same
                // way, so a claim does not lose its evidence to a reload.
                ControlChannelCmd::CarrierReport(id, lane, offered, refused, seq) => {
                    self.note_lane_report(id, lane, offered, refused, seq);
                }
                // See the other control loop: the peer's half of a tunnel's ARQ
                // health, routed to the pool that owns the tunnel.
                #[cfg(feature = "multiplex")]
                ControlChannelCmd::TunnelHealth(id, tunnel, out, resent, handed, seq) => {
                    self.note_tunnel_report(id, tunnel, out, resent, handed, seq);
                }
                #[cfg(not(feature = "multiplex"))]
                ControlChannelCmd::TunnelHealth(..) => {}
                // A drain answer that arrives while a registration is in flight
                // is still the peer's half of a retirement: recorded the same
                // way, so a claim does not lose the answer to a reload.
                ControlChannelCmd::LaneDrainAck(id, lane, state) => {
                    self.note_lane_drain(id, lane, state);
                }
                ControlChannelCmd::CreateDataChannel => bail!(
                    "Protocol violation: the server sent the v3-only command `CreateDataChannel` \
                     on a v{CURRENT_PROTO_VERSION} control session"
                ),
            }
        }
    }

    /// Record the peer's health report for one tunnel of one of this session's
    /// pools: what the server's session for that tunnel emitted and re-sent.
    ///
    /// Routed by the tunnel id the client itself assigned (`next_tunnel_id`), so
    /// no per-service ambiguity can arise: the same id is what the tunnel's
    /// stream prologue carries, which is how the server learned to attribute the
    /// report in the first place.
    #[cfg(feature = "multiplex")]
    fn note_tunnel_report(
        &self,
        id: ServiceId,
        tunnel: [u8; 4],
        out: [u8; 4],
        resent: [u8; 4],
        handed: [u8; 4],
        seq: u8,
    ) {
        // Every step that can drop a report says so at debug: a peer's evidence
        // is what the carrier rule acts on, and "the rule never fires" has to be
        // distinguishable from "the evidence never landed" without a rebuild.
        let Some(entry) = self.services.get(&id) else {
            debug!(service = %hex::encode(id.0), "tunnel report for an unknown service");
            return;
        };
        let ServiceState::Active(active) = &entry.state else {
            debug!(service = %hex::encode(id.0), "tunnel report for a service that is not active");
            return;
        };
        let Some(key) = active.pool_key.as_ref() else {
            debug!(service = %hex::encode(id.0), "tunnel report for a service with no pool");
            return;
        };
        let Some(Tunnels::Yamux(pool)) = self.pools.get(key) else {
            debug!(pool = %key, "tunnel report for a pool this session does not hold");
            return;
        };
        let recorded = pool.note_peer_health(
            crate::protocol::TunnelId(tunnel),
            (
                u64::from(u32::from_be_bytes(out)),
                u64::from(u32::from_be_bytes(resent)),
            ),
            u64::from(u32::from_be_bytes(handed)),
            seq,
        );
        // A heartbeat rather than one line per report (they arrive every 50 ms):
        // every twentieth frame shows the summed counters the rule reads, which
        // is what makes "the rule never fires" distinguishable from "the
        // evidence never reached the counters it reads".
        if seq.is_multiple_of(20) {
            debug!(
                tunnel = %hex::encode(tunnel),
                pool = %key,
                summed = ?recorded,
                "tunnel health recorded"
            );
        }
    }

    /// Record the server's view of one lane: what it offered it, and what that
    /// lane's queue refused there.
    ///
    /// The hub is the destination, not a map beside it: the hub is what knows
    /// which slot the lane id belongs to *now*, and a report matched by slot
    /// would land on whatever took the slot next — the exact confusion the lane
    /// id exists to remove. A report for a service that is not (or no longer) a
    /// transparent claim of this session is dropped: it is not this end's
    /// business, and inventing a place for it would make stale evidence
    /// readable.
    #[cfg(mh_l3_client)]
    fn note_lane_report(
        &self,
        id: ServiceId,
        lane: [u8; 4],
        offered: [u8; 4],
        refused: [u8; 4],
        seq: u8,
    ) {
        let Some(entry) = self.services.get(&id) else {
            return;
        };
        if entry.slot.service.service_type != ServiceType::Transparent {
            return;
        }
        let tun = &entry.slot.service.transparent_tun;
        let Ok(hub) = TunHub::get_or_spawn(tun, Direction::Source) else {
            return;
        };
        // The report is matched to the **claim** the service owns — its claimed
        // endpoint — before the lane id is consulted: every claim mints its lane
        // ids from 1 in one shared hub, so a report keyed by lane id alone
        // landed on the first claim holding that number (measured: the ladder's
        // claim's report read as an idle sibling's `peer_offered`), and the
        // carrier policy was reading evidence about nothing.
        let Some(claimed) = entry
            .slot
            .service
            .remote_bind_addr
            .parse::<std::net::SocketAddr>()
            .ok()
            .map(|addr| Endpoint::new(addr.ip(), addr.port()))
        else {
            return;
        };
        hub.note_remote(
            claimed,
            LaneId(lane),
            u32::from_be_bytes(offered),
            u32::from_be_bytes(refused),
            seq,
        );
    }

    /// A build without the transparent data path has no lane to report on.
    #[cfg(not(mh_l3_client))]
    #[expect(
        clippy::unused_self,
        reason = "the two shapes of this method are one call site: the build that has lanes \
                  reads them off itself, and the one that does not keeps the same signature"
    )]
    fn note_lane_report(
        &self,
        _id: ServiceId,
        _lane: [u8; 4],
        _offered: [u8; 4],
        _refused: [u8; 4],
        _seq: u8,
    ) {
    }

    /// Record the peer's half of a lane retirement, for the allocator to act on
    /// (see [`LanePool::drain_step`]).
    #[cfg(mh_l3_client)]
    fn note_lane_drain(&self, id: ServiceId, lane: [u8; 4], state: u8) {
        self.lane_drains.set(id, LaneId(lane), state);
    }

    /// A build without the transparent data path has no lane to retire.
    #[cfg(not(mh_l3_client))]
    #[expect(
        clippy::unused_self,
        reason = "the two shapes of this method are one call site: the build that has lanes \
                  records them on itself, and the one that does not keeps the signature"
    )]
    fn note_lane_drain(&self, _id: ServiceId, _lane: [u8; 4], _state: u8) {}

    /// Remember that a service's fresh data plane is ready for teardown reports
    /// from its predecessor to arrive.
    fn note_rebuilt(&self, id: ServiceId) {
        if let Ok(mut rebuilt) = self.rebuilt_at.lock() {
            rebuilt.insert(id, std::time::Instant::now());
        }
    }

    /// Whether a drop report describes the data plane a rebuild just replaced.
    #[must_use]
    fn recently_rebuilt(&self, id: ServiceId) -> bool {
        self.rebuilt_at.lock().is_ok_and(|rebuilt| {
            rebuilt
                .get(&id)
                .is_some_and(|at| within_rebuild_grace(*at, std::time::Instant::now()))
        })
    }

    /// Re-register every service the server reported dropped while this
    /// session was busy answering a registration.
    async fn drain_dropped<R, W>(&mut self, nonce: &Nonce, rd: &mut R, wr: &mut W) -> Result<()>
    where
        R: AsyncBufRead + Unpin,
        W: AsyncWrite + Unpin,
    {
        while let Some(id) = self.pending_drops.pop() {
            if self.recently_rebuilt(id) {
                debug!(service = %id, "ignoring a drop report for the data plane a rebuild just replaced");
                continue;
            }
            self.re_register(id, nonce, rd, wr).await?;
        }
        Ok(())
    }

    /// The session's tunnel pool for one data transport, created when its
    /// first service on that transport becomes active.
    ///
    /// The key is `session:<data endpoint>:<data transport>`: the *second*
    /// service of the session with the same transport finds the pool here and
    /// does not dial a second one. The data endpoint is in the key because
    /// two services cannot share a physical tunnel to different endpoints;
    /// the transport is in it because a pool's encryption is fixed when it is
    /// built while `data_enable` is per service, so the two transports of one
    /// session cannot share a pool either.
    #[cfg(feature = "multiplex")]
    async fn service_pool(
        &mut self,
        _id: ServiceId,
        name: &str,
        data_addr: &AddrMaybeCached,
        slot: &ServiceSlot,
        nonce: &Nonce,
    ) -> Result<(Tunnels, String)> {
        // The key carries the data endpoint and the data transport: services
        // cannot share a physical tunnel to different endpoints, and a plain
        // and a Noise service of one session cannot share a pool whose
        // encryption was fixed by whichever of them established it first. The
        // carrier is *not* part of it — a pool has one carrier for its
        // lifetime, chosen when it is established, so there is never a second
        // pool on the same key to tell apart.
        let key = format!("session:{data_addr}:{}", slot.transport.pool_tag());
        if let Some(pool) = self.pools.get(&key) {
            debug!(service = %name, pool = %key, "Reusing the session's tunnel pool");
            return Ok((pool.clone(), key));
        }
        let choice = self.carrier_for(data_addr);
        let dial = PoolDial {
            transport: &slot.transport,
            data_addr,
            session_nonce: *nonce,
            opts: &slot.data,
            choice: &choice,
        };
        let tunnel = establish_tunnels(dial, &key, Arc::clone(&self.pins), &choice)
            .await
            .with_context(|| format!("service {name}: failed to establish its tunnel pool"))?;
        self.pools.insert(key.clone(), tunnel.clone());
        Ok((tunnel, key))
    }

    /// The carrier decision for one data endpoint, created on first use.
    ///
    /// Per endpoint rather than per service: the decision is about a network
    /// path, and services that dial the same address share it — including the
    /// one bounded mhd attempt it costs when the path cannot carry mhd.
    #[cfg(any(feature = "multiplex", mh_l3_client))]
    fn carrier_for(&mut self, data_addr: &AddrMaybeCached) -> Arc<CarrierChoice> {
        let key = data_addr.addr.clone();
        Arc::clone(self.carriers.entry(key.clone()).or_insert_with(|| {
            let choice = CarrierChoice::with_preference(key.clone(), self.carrier_preference);
            debug!(
                endpoint = %key,
                carrier = choice.carrier().as_str(),
                "data endpoint will try this carrier first"
            );
            choice
        }))
    }

    /// Join one claim to the session's lane allocator, starting it on first use.
    ///
    /// One allocator per session (the lane budget is the client's, so the claims
    /// that share it are the claims a lane can move between), and it is what
    /// lets an idle lane of one claim become a lane of a congested sibling.
    #[cfg(mh_l3_client)]
    fn join_lane_pool(&mut self, endpoint: Endpoint, slot: &ServiceSlot, active: &ActiveService) {
        let share = slot.channels.max(1);
        let lend = slot.service.transparent_lend;
        let pool = Arc::clone(self.lane_pool.get_or_insert_with(|| {
            let pool = Arc::new(LanePool::new(
                lend,
                self.req_tx.clone(),
                Arc::clone(&self.lane_drains),
            ));
            pool.spawn_ticker();
            pool
        }));
        pool.register(
            endpoint,
            slot.service.transparent_tun.clone(),
            Arc::clone(&active.args),
            share,
        );
    }

    /// Turn a registered service into a live one: resolve its data endpoint,
    /// open (or join) its tunnel pool when it multiplexes, and pre-open its
    /// configured channels (D5).
    async fn activate(&mut self, id: ServiceId, nonce: &Nonce) -> Result<()> {
        let Some(entry) = self.services.remove(&id) else {
            return Ok(());
        };
        let ServiceEntry { slot, .. } = entry;
        let name = slot.service.name.clone();
        info!(
            service = %name,
            "Registered, exposed at {}",
            slot.service.remote_bind_addr
        );

        let mut data_addr = AddrMaybeCached::new(&slot.data.addr);
        data_addr.resolve().await.with_context(|| {
            format!(
                "service {name}: failed to resolve the data endpoint {}",
                slot.data.addr
            )
        })?;

        #[cfg(feature = "multiplex")]
        let (tunnel, pool_key) = if slot.data.enabled {
            let (tunnel, key) = self
                .service_pool(id, &name, &data_addr, &slot, nonce)
                .await?;
            (Some(tunnel), Some(key))
        } else {
            (None, None)
        };

        #[cfg(feature = "multiplex")]
        let pins = Arc::clone(&self.pins);
        #[cfg(not(feature = "multiplex"))]
        let pins = Arc::new(());
        // A transparent service's lanes are the claim's carrier connections,
        // and the allocator names the claim by the endpoint it carries. The
        // registration already validated this address (`check_transparent_client`),
        // so a parse that fails here means the config changed under us: the
        // service still runs, it just has no claim to lend lanes to or from.
        #[cfg(mh_l3_client)]
        let lane = if slot.service.service_type == ServiceType::Transparent {
            slot.service
                .remote_bind_addr
                .parse::<SocketAddr>()
                .ok()
                .map(|addr| Endpoint::new(addr.ip(), addr.port()))
        } else {
            None
        };

        // The carrier decision for this service's data endpoint (the same one
        // every service dialing it shares).
        #[cfg(any(feature = "multiplex", mh_l3_client))]
        let choice = self.carrier_for(&data_addr);
        let active = ActiveService {
            args: Arc::new(RunDataChannelArgs {
                session_nonce: *nonce,
                #[cfg(feature = "multiplex")]
                refuse_tx: self.refuse_tx.clone(),
                service_id: id,
                remote_addr: data_addr,
                connector: slot.transport.clone(),
                #[cfg(any(feature = "multiplex", mh_l3_client))]
                carrier: Arc::clone(&choice),
                socket_opts: SocketOpts::for_service(),
                service: slot.service.clone(),
                health: Arc::clone(&slot.health),
                udp: build_udp_hub(&slot.service, pins, Arc::clone(&slot.health)),
                #[cfg(all(feature = "multiplex", feature = "mhd", feature = "noise"))]
                noise: slot.data.noise.clone(),
                #[cfg(feature = "multiplex")]
                channels: std::sync::atomic::AtomicU64::new(0),
                stripes: Arc::new(crate::stripe::StripeGroups::new()),
                #[cfg(feature = "multiplex")]
                stripe_placements: StripePlacements::default(),
                #[cfg(mh_l3_client)]
                lane_ids: std::sync::atomic::AtomicU32::new(1),
            }),
            #[cfg(feature = "multiplex")]
            tunnel,
            #[cfg(feature = "multiplex")]
            pool_key,
            #[cfg(mh_l3_client)]
            lane,
        };
        open_channels(&active, slot.channels);
        // The claim joins the session's allocator, which is what lets an idle
        // lane of one claim become a lane of a congested sibling.
        #[cfg(mh_l3_client)]
        if let Some(endpoint) = lane {
            self.join_lane_pool(endpoint, &slot, &active);
        }
        self.services.insert(
            id,
            ServiceEntry {
                slot,
                state: ServiceState::Active(Box::new(active)),
                last_error: None,
                retry_at: None,
                retry_attempts: 0,
            },
        );
        Ok(())
    }

    /// One visitor arrived: hand the server one more channel for that service.
    fn open_channel(&self, id: ServiceId, queued_at: std::time::Instant) {
        self.open_placed_channel(id, None, queued_at);
    }

    /// The server offered to move one visitor's group to another carrier.
    ///
    /// Answered here because this end is the only one that *can* answer it: the
    /// pool holds the carriers, and the class policy that will place the re-pair
    /// lives here too. Taking the offer stops the group at a frame boundary,
    /// which pauses the visitor until it is paired again — so it is taken only
    /// when the pool already carries the carrier the group's class asks for.
    ///
    /// **A decline costs the visitor nothing.** The server only offers; it stops
    /// its own direction after this end has stopped, so nothing is paused while
    /// the answer is "not yet" and the offer is repeated. That is what makes it
    /// safe to be strict: a move taken with nowhere better to go would stop the
    /// visitor, place it back on the carrier it was already on, and spend the one
    /// move its connection has.
    #[cfg(feature = "multiplex")]
    fn prepare_move(&self, id: ServiceId, group: [u8; 4]) {
        let group_id = u32::from_be_bytes(group);
        let Some(active) = self.services.get(&id).and_then(|entry| match &entry.state {
            ServiceState::Active(active) => Some(active),
            _ => None,
        }) else {
            debug!(group = group_id, %id, "carrier move: for a service this end does not carry");
            let _ = self.refuse_tx.send(SessionCmd::MoveDeclined(id, group));
            return;
        };
        let Some(tunnel) = active.tunnel.as_ref() else {
            debug!(group = group_id, %id, "carrier move: for a service with no tunnel pool");
            let _ = self.refuse_tx.send(SessionCmd::MoveDeclined(id, group));
            return;
        };
        let pool = tunnel.pool();
        // The value the gate below acts on, on the record: without it a threshold
        // that never trips and a path that never loses look the same in the logs.
        if let Some(resent) = pool.path_resent_pct() {
            debug!(
                group = group_id,
                resent_pct = resent,
                "carrier move: the path's re-send share"
            );
        }
        // **The offer is evidence.** The server makes it only after one
        // connection carried [`MOVE_PROOF_UNITS`] megabytes, which no
        // request/response protocol does; without recording it the class waits
        // for two more windows of the same fact, the pool has not grown the
        // carrier the class asks for, and every offer is declined until the
        // window catches up — measured: class changed 200 ms after the offer, the
        // first kernel tunnel arrived 250 ms after that.
        pool.note_proven_bulk(id, MOVE_PROOF_UNITS);
        let Some(wanted) =
            crate::transport::pool::carrier_for(crate::transport::pool::ServiceClass::Bulk)
        else {
            let _ = self.refuse_tx.send(SessionCmd::MoveDeclined(id, group));
            return;
        };
        // **The path, before the carrier.** The kernel carrier collapses under
        // loss while the datagram carrier's own ARQ holds the rate, and the move's
        // whole job is to send bulk to the kernel — so a path that is already
        // re-sending has nothing to gain from it. Measured on `loss1`: 8.623
        // Gbit/s stayed on the datagram carrier, 6.073 after the move, with the
        // default's A/A twin at 8.623. Clean paths read a fraction of a percent,
        // so the win is untouched there.
        if let Some(resent) = pool.path_resent_pct()
            && resent >= MOVE_MAX_PATH_RESENT_PCT
        {
            debug!(
                group = group_id,
                %id,
                resent_pct = resent,
                "carrier move: declined, this path is re-sending datagrams"
            );
            let _ = self.refuse_tx.send(SessionCmd::MoveDeclined(id, group));
            return;
        }
        if !pool.carries(wanted) {
            // The class just flipped to Bulk and the pool mix gate is still in its
            // dwell: report an explicit refusal so the server re-asks once its
            // mix has grown a tunnel, rather than declining silently once.
            debug!(
                group = group_id,
                %id,
                pool = %pool.key(),
                wanted = wanted.as_str(),
                "carrier move: declined for now, the pool has no tunnel on the carrier this group earned"
            );
            let _ = self.refuse_tx.send(SessionCmd::MoveDeclined(id, group));
            return;
        }
        if !stop_running_group(group_id) {
            debug!(
                group = group_id,
                "carrier move: offered for a group that is not running"
            );
            let _ = self.refuse_tx.send(SessionCmd::MoveDeclined(id, group));
        }
    }

    /// Without tunnels there is nothing to place a group on: a move can only
    /// stop the group, and the re-pair lands where it was.
    #[cfg(not(feature = "multiplex"))]
    #[expect(
        clippy::unused_self,
        reason = "the pooled variant needs the session's services; one call site in two \
                  control loops is worth more than an associated function only one cfg uses"
    )]
    fn prepare_move(&self, _id: ServiceId, group: [u8; 4]) {
        stop_running_group(u32::from_be_bytes(group));
    }

    /// The server asked for one stripe of a named group
    /// (`CreateDataChannelForStripe`): open a channel, reserving a tunnel
    /// this group does not already occupy (D24).
    ///
    /// A command whose metadata contradicts itself is a wire error, not a
    /// channel to open: it is refused here, where nothing has been placed yet.
    fn open_stripe_channel(
        &self,
        id: ServiceId,
        group: [u8; 4],
        index: u8,
        count: u8,
        queued_at: std::time::Instant,
    ) {
        if count == 0 || index >= count {
            debug!(
                "Ignoring a stripe request for group {group:02x?} that claims stripe {index} of \
                 {count}"
            );
            return;
        }
        // Without the `multiplex` feature the request still opens a channel;
        // the group's identity has no pool to steer there (see `StripeOpen`).
        #[cfg(feature = "multiplex")]
        let stripe = Some(StripeOpen {
            group: u32::from_be_bytes(group),
            count,
        });
        #[cfg(not(feature = "multiplex"))]
        let stripe = None;
        self.open_placed_channel(id, stripe, queued_at);
    }

    /// The server gave up on a stripe group before forwarding it
    /// (`ReleaseStripedGroup`): drop the stripes it parked here.
    ///
    /// Those channels are pool capacity the server will never use, so they go
    /// back now rather than at the registry's TTL. The group id is tombstoned
    /// on the way out: a stripe the client was already opening when the
    /// release was written must not park after it.
    fn release_stripe_group(&self, id: ServiceId, group: [u8; 4]) {
        debug!(
            %id,
            group = %hex::encode(group),
            known = self.services.contains_key(&id),
            "the server released a stripe group"
        );
        if let Some(entry) = self.services.get(&id)
            && let ServiceState::Active(active) = &entry.state
        {
            let released = active.args.stripes.release(u32::from_be_bytes(group));
            debug!("Service {id} released stripe group {group:02x?} ({released} parked stripes)");
        }
    }

    /// Open one data channel for a service the server asked about.
    fn open_placed_channel(
        &self,
        id: ServiceId,
        stripe: Option<StripeOpen>,
        queued_at: std::time::Instant,
    ) {
        let Some(entry) = self.services.get(&id) else {
            debug!("The server asked for a data channel for unknown service {id}");
            return;
        };
        match &entry.state {
            ServiceState::Active(active) => {
                // A transparent claim's lanes are allotted, not asked for: the
                // server asks for a replacement whenever one ends, and a lane
                // the allocator retired on purpose is one the claim should not
                // get back (the allocator lowered its target first). A lane that
                // *failed* leaves the claim short, and this dials its
                // replacement.
                #[cfg(mh_l3_client)]
                if let Some(endpoint) = active.lane
                    && let Some(pool) = self.lane_pool.as_ref()
                    && !pool.wants_another_lane(&endpoint)
                {
                    debug!(
                        "Ignoring a data channel request for {id}: the claim holds the lanes it \
                         was allotted"
                    );
                    return;
                }
                open_data_channel(active, stripe, queued_at);
            }
            ServiceState::Rejected => {
                debug!("Ignoring a data channel request for rejected service {id}");
            }
            ServiceState::Registering => {
                debug!("Ignoring a data channel request for service {id}, still registering");
            }
        }
    }

    /// The server lost that service's listener: register it again so its
    /// public endpoint comes back.
    ///
    /// Only that service is touched: the session and its siblings keep
    /// running (D2).
    async fn re_register<R, W>(
        &mut self,
        id: ServiceId,
        nonce: &Nonce,
        rd: &mut R,
        wr: &mut W,
    ) -> Result<()>
    where
        R: AsyncBufRead + Unpin,
        W: AsyncWrite + Unpin,
    {
        let Some(entry) = self.services.get_mut(&id) else {
            debug!("The server dropped unknown service {id}");
            return Ok(());
        };
        // A dropped registration is replayed whatever this end last saw: an
        // active service lost its listener, and a refused one gets the new
        // answer of the server that is still holding the session — a policy or
        // a port conflict can be gone by now. Drop the old data plane with the
        // old registration: its tunnels are pinned to a listener that no longer
        // exists, and re-registering rebuilds both.
        debug!(service = %entry.slot.service.name, "Service dropped by the server, re-registering");
        entry.state = ServiceState::Registering;
        entry.last_error = None;
        entry.retry_at = None;
        entry.retry_attempts = 0;
        self.register(id, nonce, rd, wr).await?;
        self.note_rebuilt(id);
        Ok(())
    }

    /// Tell the lane allocator a service is gone, so its claim stops counting
    /// against its carrier's budget.
    #[cfg(mh_l3_client)]
    fn forget_claim(&self, id: ServiceId) {
        let Some(entry) = self.services.get(&id) else {
            return;
        };
        let ServiceState::Active(active) = &entry.state else {
            return;
        };
        let Some(endpoint) = active.lane else {
            return;
        };
        let tun = active.args.service.transparent_tun.clone();
        if let Some(pool) = self.lane_pool.as_ref() {
            pool.unregister(&endpoint);
        }
        // **And the claim's flows go with it.** A rebuilt claim is a new claim at the same
        // address; the flows the old one placed point into slots nothing carries any more,
        // and the next visitor's packet would be dropped there (`HANDOFF.md` §4 I).
        if let Ok(hub) = TunHub::get_or_spawn(&tun, Direction::Source) {
            hub.forget_claim(&endpoint);
        }
    }

    /// Drop one service: the server releases its public endpoint and the
    /// session keeps serving its siblings.
    async fn deregister<W: AsyncWrite + Unpin>(&mut self, id: ServiceId, wr: &mut W) -> Result<()> {
        #[cfg(mh_l3_client)]
        self.forget_claim(id);
        if self.services.remove(&id).is_some() {
            if let Ok(mut rebuilt) = self.rebuilt_at.lock() {
                rebuilt.remove(&id);
            }
            debug!("Deregistering service {id}");
            write_session_cmd(wr, &SessionCmd::Deregister(id)).await?;
        }
        Ok(())
    }
}

/// A session that is dropped has ended: nothing may keep its pools repairing
/// with a session nonce the server has forgotten.
impl Drop for ClientSession {
    fn drop(&mut self) {
        self.shutdown_pools();
    }
}

#[cfg(test)]
mod tests {
    // The failure these tests assert on *is* the assertion; a per-call
    // `.expect()` would bury it under noise.
    #![expect(
        clippy::expect_used,
        clippy::unwrap_used,
        reason = "tests unwrap and expect on values they just constructed"
    )]
    use super::*;

    /// **A stale drain answer still owes the peer a cancel.**
    ///
    /// Answers are matched to asks by `(service, lane)` and nothing else, while
    /// a claim mints its lane ids from 1: the `CANCELLED` ack of a
    /// budget-expired cancel is still in the state map when the *next* ask for
    /// the same lane arrives, and is taken as its answer. Treating that as "the
    /// peer is not draining" without telling the peer is what left its slot
    /// marked `peer_draining` on a healthy lane for good — the claim then routes
    /// nothing, the visitor's SYN is blackholed, and only a rebuild clears it
    /// (`HANDOFF-archive.md` §4.552, §4.553). The cancel is idempotent, so the safe
    /// reply to any terminal answer is to send it.
    #[cfg(mh_l3_client)]
    #[test]
    fn a_stale_drain_answer_still_sends_the_cancel() {
        let (req_tx, mut req_rx) = mpsc::unbounded_channel();
        let drain_state = std::sync::Arc::new(LaneDrainState::default());
        let pool = LanePool::new(false, req_tx, std::sync::Arc::clone(&drain_state));
        let service = ServiceId::new(7);
        let lane = LaneId::new(1);

        // The ack of a cancelled drain, left behind because its ask had already
        // been forgotten.
        drain_state.set(service, lane, crate::protocol::LANE_DRAIN_CANCELLED);
        // A new ask for the same lane id — every claim mints its ids from 1.
        pool.ask_drain(service, lane, false);
        // The stale answer is taken as this ask's.
        pool.drain_step();

        let sent: Vec<SessionRequest> = std::iter::from_fn(|| req_rx.try_recv().ok()).collect();
        assert!(
            sent.iter()
                .any(|request| matches!(request, SessionRequest::DrainLane { cancel: true, .. })),
            "a terminal answer to an ask this end made must cancel the peer's mark"
        );
        assert!(
            pool.draining.lock().unwrap().is_empty(),
            "and the ask is forgotten either way"
        );
    }

    /// A lane the peer has never reported cannot be called silent: its
    /// `offered` counter is a constant zero, so the "the peer's counter did not
    /// advance" test is true of a lane that is busy and merely has not been
    /// heard from yet.
    #[cfg(mh_l3_client)]
    #[test]
    fn a_claim_is_silent_only_when_its_peer_reports_and_stops_advancing() {
        use std::net::{IpAddr, Ipv4Addr};

        let endpoint = Endpoint::new(IpAddr::V4(Ipv4Addr::new(10, 99, 0, 2)), 2402);
        let key = (endpoint, 0usize);
        let mut seen = HashMap::new();
        let t0 = std::time::Instant::now();

        // No report at all: never silent, however long this end keeps feeding.
        let unreported = [SilenceWindow {
            key,
            offered: None,
            fed: 1_000,
            refused: 0,
        }];
        assert!(!claim_silent(&unreported, &mut seen, t0));
        assert!(
            !claim_silent(
                &[SilenceWindow {
                    key,
                    offered: None,
                    fed: 9_000,
                    refused: 0,
                }],
                &mut seen,
                t0 + CLAIM_SILENT_BUDGET * 4
            ),
            "a lane with no report is not evidence of silence"
        );
        assert!(seen.is_empty(), "an unreported lane keeps no window");

        // A report that stands still while this end keeps feeding: silent, and
        // only once the budget has passed.
        assert!(!claim_silent(
            &[SilenceWindow {
                key,
                offered: Some(7),
                fed: 1_000,
                refused: 0,
            }],
            &mut seen,
            t0
        ));
        assert!(
            !claim_silent(
                &[SilenceWindow {
                    key,
                    offered: Some(7),
                    fed: 1_500,
                    refused: 0,
                }],
                &mut seen,
                t0 + CLAIM_SILENT_BUDGET / 2
            ),
            "inside the budget the window is not yet a verdict"
        );
        assert!(claim_silent(
            &[SilenceWindow {
                key,
                offered: Some(7),
                fed: 2_000,
                refused: 0,
            }],
            &mut seen,
            t0 + CLAIM_SILENT_BUDGET * 2
        ));

        // A report that advances is progress: the window starts again.
        assert!(!claim_silent(
            &[SilenceWindow {
                key,
                offered: Some(8),
                fed: 2_500,
                refused: 0,
            }],
            &mut seen,
            t0 + CLAIM_SILENT_BUDGET * 3
        ));
    }

    /// A lane whose queue **refuses** this end's frames is as silent as one that
    /// takes them into a void, and it is the state the verdict was blind to.
    ///
    /// Measured on the 2026-12-11 release sweep: one claim's frames were refused
    /// 25 500 times in four bursts (`lane_absent=false` — the lane was there and
    /// full) and the claim never repaired, because `fed` stops moving exactly
    /// while the queue refuses and the verdict only read `fed`. The peer's own
    /// counters do not move either way: from the far end a full queue and a
    /// delivering lane's silence are the same fact (`HANDOFF-archive.md` §4.552).
    #[cfg(mh_l3_client)]
    #[test]
    fn a_claim_whose_lanes_refuse_its_frames_is_silent_too() {
        use std::net::{IpAddr, Ipv4Addr};

        let endpoint = Endpoint::new(IpAddr::V4(Ipv4Addr::new(10, 99, 0, 2)), 2402);
        let key = (endpoint, 0usize);
        let mut seen = HashMap::new();
        let t0 = std::time::Instant::now();
        // Fed nothing (the queue refused it all) and the peer reporting nothing
        // new: this is the black hole, and the refusal is the only evidence.
        let mut refused = |fed: u64, refused: u64, at: std::time::Instant| {
            let windows = [SilenceWindow {
                key,
                offered: Some(7),
                fed,
                refused,
            }];
            claim_silent(&windows, &mut seen, at)
        };
        assert!(!refused(0, 1_000, t0));
        assert!(
            !refused(0, 1_500, t0 + CLAIM_SILENT_BUDGET / 2),
            "inside the budget a refused frame is not yet a verdict"
        );
        assert!(
            refused(0, 2_000, t0 + CLAIM_SILENT_BUDGET * 2),
            "refusals the peer never answers are silence, with nothing accepted at all"
        );
    }

    /// Services start in name order, so which service starts a session — and
    /// with it which service's `retry_backoff_max` the session's single
    /// reconnect loop uses — is a property of the file rather than of the hash
    /// map's iteration order.
    #[test]
    fn services_start_in_name_order() {
        let mut services = HashMap::new();
        for name in ["web", "ssh", "dns", "api"] {
            services.insert(name.to_owned(), ClientServiceConfig::with_name(name));
        }
        let order: Vec<String> = startup_order(&services)
            .into_iter()
            .map(|service| service.name)
            .collect();
        assert_eq!(order, vec!["api", "dns", "ssh", "web"]);
    }

    /// Only a refusal whose condition can clear on its own is retried. The
    /// wire carries the server's sentence, not a class, so these are the exact
    /// shapes the server emits for a port conflict, a racing mhd listener and
    /// a held transparent claim — and the policy sentences that must stay
    /// terminal so the operator's error is not buried under retries.
    #[test]
    fn a_refusal_is_retried_only_when_its_condition_can_clear() {
        for transient in [
            "Port 8080 is already in use",
            "Address 10.0.0.1:80 is already claimed by another transparent service on this \
             server",
            "Failed to bind the mhd data listener at 0.0.0.0:2333: Address already in use (os \
             error 98)",
        ] {
            assert!(
                rejection_is_retryable(transient),
                "a condition that can clear must be retried: {transient:?}"
            );
        }
        for policy in [
            "Port 80 rejected: not covered by the server's `allow_ports` whitelist",
            "Port 80 rejected: dynamic registration is disabled on this server (`allow_ports` \
             is not configured)",
            "This server does not serve transparent (L3) services: `[server.transparent]` is \
             not configured",
            "Service web declared transparent capabilities but is not a transparent service",
            "Failed to prepare the TUN device: no such device",
        ] {
            assert!(
                !rejection_is_retryable(policy),
                "a policy refusal is terminal, not retried: {policy:?}"
            );
        }
    }

    /// A transient refusal's wait doubles to a cap, so a port another process
    /// keeps holds retries to one per half minute instead of a dial storm.
    #[test]
    fn a_transient_refusal_backs_off_and_caps() {
        let secs: Vec<u64> = (1..=8)
            .map(|n| service_retry_backoff(n).as_secs())
            .collect();
        assert_eq!(secs, vec![1, 2, 4, 8, 16, 30, 30, 30]);
        assert_eq!(service_retry_backoff(99).as_secs(), 30);
    }

    /// A transparent task reports the old data plane's death after a local
    /// rebuild has already registered its replacement. That report is stale;
    /// one for a data plane that failed later is not.
    #[test]
    fn a_drop_report_inside_the_rebuild_grace_is_stale() {
        let now = std::time::Instant::now();
        assert!(within_rebuild_grace(
            now.checked_sub(std::time::Duration::from_millis(300))
                .unwrap(),
            now,
        ));
        assert!(!within_rebuild_grace(
            now.checked_sub(REBUILD_DROP_GRACE).unwrap(),
            now,
        ));
        assert!(within_rebuild_grace(
            now.checked_add(std::time::Duration::from_secs(1)).unwrap(),
            now,
        ));
    }

    /// The wait a claim pays between lane dials: a second, doubling, capped —
    /// so a claim that lost its lane to a network condition is back within a
    /// second of it ending, and one that cannot get a lane costs a line a minute.
    #[cfg(mh_l3_client)]
    #[test]
    fn a_claim_that_cannot_get_a_lane_backs_off() {
        let secs: Vec<u64> = (0..8).map(|n| lane_dial_backoff(n).as_secs()).collect();
        assert_eq!(secs, vec![1, 1, 2, 4, 8, 16, 30, 30]);
        assert_eq!(lane_dial_backoff(99).as_secs(), 30);
    }

    /// A tunnel's byte counts accumulate per tunnel, and the snapshot is cumulative
    /// so a policy can difference two of them into a window.
    ///
    /// The accumulator itself is covered by the multiplex module's tests (the
    /// counters live on the pool's tunnels there); the *wiring* (counting every
    /// read and write of a mux channel) is exercised by the mux end-to-end
    /// suites, which carry traffic through it.
    #[cfg(all(feature = "multiplex", test))]
    #[test]
    fn tunnel_stats_thread_starts_without_env() {
        // The spawn call is what the old registry's `STARTED.once` did; a run
        // with `MOLEHILL_TUNNEL_STATS` unset must start no thread and never
        // panic — the reporter is strictly opt-in.
        spawn_tunnel_stats();
    }

    /// The literal the interop matrix greps for: a client that meets a server
    /// too old to answer has to *say* which dialect it speaks, and stop.
    #[test]
    fn a_server_that_never_answers_is_reported_as_a_protocol_mismatch() {
        let cause = anyhow!("Failed to read hello: failed to fill whole buffer");
        let err = unanswered_hello_error("127.0.0.1:2333", &cause);
        assert!(
            err.downcast_ref::<SessionFatal>().is_some(),
            "a silent server must be terminal for the session, not retried"
        );
        let msg = format!("{err:#}");
        assert!(
            msg.contains(&format!("protocol v{CURRENT_PROTO_VERSION}")),
            "the dialect must be named: {msg}"
        );
        assert!(
            msg.contains("older"),
            "the likely cause must be named: {msg}"
        );
    }

    /// The client-side stripe bookkeeping (D24): a group's tunnels are
    /// remembered while its stripes are placed, the entry goes as soon as the
    /// last stripe is placed, and a group whose gather died server-side cannot
    /// grow the map without bound.
    #[cfg(feature = "multiplex")]
    #[test]
    fn a_stripe_groups_placement_state_lives_exactly_as_long_as_its_stripes() {
        let placements = StripePlacements::default();
        let place = placements.entry(7, 2);
        assert!(
            !place.record(10),
            "the first of two stripes is not the last"
        );
        assert_eq!(place.used(), vec![10], "the tunnel is remembered");
        // A repeated tunnel is not a second entry: `used` is what the pool
        // avoids, and it is a set of tunnels, not a count of stripes.
        assert!(place.record(10), "the second stripe completes the group");
        assert_eq!(place.used(), vec![10]);
        placements.finish(7, &place);
        assert!(
            placements.groups.lock().unwrap().is_empty(),
            "a completed group must be forgotten"
        );

        // An evicted entry does not take a replacement's state with it.
        let fresh = placements.entry(7, 2);
        assert!(fresh.used().is_empty(), "a fresh group starts over");
        placements.finish(7, &place);
        assert!(
            placements.groups.lock().unwrap().contains_key(&7),
            "finishing an old entry must not remove the live one"
        );

        // The bound: the oldest entry gives way, so an abandoned group (whose
        // last stripe is never placed) cannot leak for the session's life.
        let bounded = StripePlacements::default();
        let oldest = bounded.entry(0, 4);
        std::thread::sleep(Duration::from_millis(2));
        for id in 1..u32::try_from(MAX_TRACKED_STRIPE_GROUPS).unwrap() {
            bounded.entry(id, 4);
        }
        assert_eq!(
            bounded.groups.lock().unwrap().len(),
            MAX_TRACKED_STRIPE_GROUPS
        );
        bounded.entry(999, 4);
        let groups = bounded.groups.lock().unwrap();
        assert_eq!(groups.len(), MAX_TRACKED_STRIPE_GROUPS, "the cap holds");
        assert!(
            !groups.contains_key(&0),
            "the oldest entry is the one evicted"
        );
        assert!(groups.contains_key(&999), "the new group is tracked");
        assert!(
            oldest.used().is_empty(),
            "the evicted entry keeps its own (empty) state, it does not alias the new one"
        );
    }

    /// `udp_send_queue_size` is the bound the peer's outbound queue actually
    /// enforces, and a full queue *drops*: the local service's replies go to
    /// the visitor through a data channel whose writer can park (a mux
    /// stream's window closes on a slow path), and a parked writer must cost
    /// datagrams rather than stall the peer's socket — which is why
    /// `send_outbound` only ever uses `try_send`.
    ///
    /// This is a unit test on purpose. The queue-full state is not reachable
    /// end to end on a loopback pair: the server's UDP worker reads the data
    /// channel continuously, so a real run never keeps the writer parked long
    /// enough to overflow the queue, and a test that tried would assert on
    /// scheduling rather than on the bound. Here the bound is driven where it
    /// lives — nothing drains the queue the hub writes to — so the number of
    /// datagrams that fit is exact.
    #[tokio::test]
    async fn the_udp_send_queue_holds_exactly_its_configured_size() {
        let service = ClientServiceConfig {
            name: "game".to_owned(),
            service_type: ServiceType::Udp,
            local_addr: "127.0.0.1:8103".to_owned(),
            remote_bind_addr: "127.0.0.1:2354".to_owned(),
            ..Default::default()
        };
        // The session's pin registry: a real one with tunnels, the unit handle
        // without them. `Default` is the one spelling that fits both builds
        // (and the one the `unit_arg` lint accepts).
        let pins: Arc<Pins> = Arc::default();
        let hub = build_udp_hub(
            &service,
            pins,
            Arc::new(crate::status::ServiceHealth::new()),
        )
        .expect("a UDP service must build a hub");

        // The queue `run_data_channel_for_udp` creates for one channel's
        // writer, with nobody draining it: a writer parked on a closed window.
        let (tx, mut rx) = mpsc::channel::<UdpTraffic>(2);
        hub.register_channel(tx).await;

        let peer: SocketAddr = "127.0.0.1:40000".parse().unwrap();
        let traffic = |i: u8| UdpTraffic {
            from: peer,
            data: Bytes::from(vec![i]),
        };
        // Four sends into a queue of two. A blocking send would park here for
        // ever, so the timeout is the assertion that the path never waits.
        tokio::time::timeout(Duration::from_secs(5), async {
            for i in 0..4 {
                hub.send_outbound(peer, traffic(i), 0).await;
            }
        })
        .await
        .expect("a full UDP send queue must drop, never park the sender");

        let queued: Vec<u8> = std::iter::from_fn(|| rx.try_recv().ok())
            .map(|t| t.data[0])
            .collect();
        assert_eq!(
            queued,
            vec![0, 1],
            "exactly the queue capacity is queued (in order); the rest are dropped"
        );
    }

    #[test]
    fn heartbeat_floor_is_two_beats_plus_slack() {
        // A 30 s cadence (the documented default) needs 65 s to survive two
        // missed beats; a fast one never drops below 10 s.
        assert_eq!(derived_heartbeat_floor(30), Some(Duration::from_secs(65)));
        assert_eq!(derived_heartbeat_floor(5), Some(Duration::from_secs(15)));
        assert_eq!(derived_heartbeat_floor(1), Some(Duration::from_secs(10)));
        assert_eq!(derived_heartbeat_floor(2), Some(Duration::from_secs(10)));
        // No declared cadence means nothing to time out (D11).
        assert_eq!(derived_heartbeat_floor(0), None);
    }

    #[test]
    fn an_unset_timeout_is_derived_from_the_server() {
        assert_eq!(
            resolve_heartbeat_timeout(30, None).unwrap(),
            Some(Duration::from_secs(65))
        );
        // A server that declares no cadence: no timeout either way.
        assert_eq!(resolve_heartbeat_timeout(0, None).unwrap(), None);
        // An explicit 0 disables the check, whatever the server declares.
        assert_eq!(resolve_heartbeat_timeout(30, Some(0)).unwrap(), None);
        // Above the floor is the operator's choice and is honored.
        assert_eq!(
            resolve_heartbeat_timeout(30, Some(90)).unwrap(),
            Some(Duration::from_secs(90))
        );
    }

    /// The contract the configuration page states: a value below the derived
    /// floor is refused with both numbers, not obeyed into a reconnect loop.
    #[test]
    fn a_timeout_below_the_floor_names_both_numbers() {
        for (interval, configured, floor) in [(30u64, 20u64, 65u64), (1, 5, 10), (5, 14, 15)] {
            let err = resolve_heartbeat_timeout(interval, Some(configured)).unwrap_err();
            assert!(
                err.downcast_ref::<SessionFatal>().is_some(),
                "the refusal must be terminal, got {err:#}"
            );
            let msg = format!("{err:#}");
            for needle in [
                format!("{interval} s heartbeat"),
                format!("at least {floor} s"),
                format!("you configured {configured} s"),
            ] {
                assert!(msg.contains(&needle), "{needle:?} missing from {msg:?}");
            }
        }
    }

    /// A server profile's `carrier` preference must reach the registration
    /// that tells the server whether to open its mhd listener. Choosing TCP on
    /// one profile and mhd on another used to send the build default for both.
    #[cfg(all(feature = "multiplex", feature = "mhd"))]
    #[test]
    fn a_profiles_carrier_preference_reaches_its_registration() {
        use crate::config::parsing::{TEST_CLIENT_PRIVATE, TEST_SERVER_PUBLIC};

        let config = format!(
            r#"
config_version = 2

[client.identities.host]
private_key = "{TEST_CLIENT_PRIVATE}"

[client.servers.tcp]
control_addr = "tcp.example.com:2333"
identity = "host"
carrier = "tcp"
noise.public_key = "{TEST_SERVER_PUBLIC}"

[client.servers.mhd]
control_addr = "mhd.example.com:2333"
identity = "host"
carrier = "mhd"
noise.public_key = "{TEST_SERVER_PUBLIC}"

[client.services.tcp]
server = "tcp"
local_addr = "127.0.0.1:8081"
remote_bind_addr = "0.0.0.0:8081"

[client.services.mhd]
server = "mhd"
local_addr = "127.0.0.1:8082"
remote_bind_addr = "0.0.0.0:8082"
"#
        );
        let parsed = Config::from_str(&config).expect("the carrier-preference config is valid");
        let client = parsed.client.expect("a client block");
        assert_eq!(
            registration_carrier(&client.services["tcp"]),
            protocol::Carrier::Tcp
        );
        assert_eq!(
            registration_carrier(&client.services["mhd"]),
            protocol::Carrier::Mhd
        );
    }
}
