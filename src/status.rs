//! The status API: one read-only HTTP endpoint that answers "what is this
//! client carrying right now".
//!
//! The shape is the external-controller split (mihomo's): this process serves
//! **JSON only** — a panel is someone else's program, reading this one's
//! answer. What makes that split safe here is what the endpoint is bound to:
//! `127.0.0.1` by default, behind a required bearer token, on a port the
//! control protocol never touches. The control session is a Noise-guarded
//! wire of its own; teaching its accept loop to sniff HTTP would put a
//! protocol parser on the one connection the whole data plane trusts, and the
//! token would either bypass the session's authentication or require the
//! observer to speak Noise — so the status listener is a separate, optional
//! listener, and a request to the control port stays a protocol error.
//!
//! Why the client and not the server: the client is where this branch's own
//! instruments already look — the tunnel pool (with its per-tunnel bytes and
//! mhd ARQ health) is the client's, the L3 lane allocator is the client's,
//! and the server's per-tunnel health arrives *at the client* as the tunnel
//! report. The one process that can answer "what are my services and tunnels
//! doing" without a new wire command is the one behind the NAT.
//!
//! The answer is deliberately two-layered: every configured service and claim
//! is listed with its configured shape beside the state the sessions actually
//! report (`disconnected` when none does), and every pool states its configured
//! width beside its live tunnels and stream distribution. A reader can tell
//! what is supposed to be there, what is there, and how loaded it is without
//! keeping the config open.
//!
//! The HTTP is written by hand on purpose: one path, fixed response headers, no
//! routing, no framework — an axum dependency for a single endpoint is a
//! dependency-graph cost the gates would audit and reject. `GET` and `HEAD`
//! read the report, and `OPTIONS` answers the browser's preflight so a panel on
//! another origin can actually send its bearer token; every response, including
//! a `401` or `405`, carries the CORS origin header for the same reason.

use anyhow::{Context, Result};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::{mpsc, oneshot};
use tracing::{debug, info, warn};

use crate::config::{ServiceType, StatusConfig};
use crate::protocol;
// The pool registry exists only where tunnels do; without `multiplex` the
// report is services only (the session ask still answers, the pools block
// is empty), which is the same shape a TCP-only deployment has.
#[cfg(feature = "multiplex")]
use crate::transport::multiplex;

/// The one path this API serves. A request for anything else is a 404 with
/// no body worth reading: the surface does not grow by accident.
const PATH: &str = "/status";

/// The extra headers a preflight answer carries: the methods and headers the
/// browser may use, how long it may cache the answer, and the plain `Allow`
/// list for non-browser clients that read it.
const PREFLIGHT_HEADERS: &str = "Access-Control-Allow-Methods: GET, HEAD, OPTIONS\r\n\
                                 Access-Control-Allow-Headers: Authorization\r\n\
                                 Access-Control-Max-Age: 600\r\n\
                                 Allow: GET, HEAD, OPTIONS\r\n";

/// The `Allow` header of a `405`, naming the methods that do exist.
const ALLOW_HEADER: &str = "Allow: GET, HEAD, OPTIONS\r\n";

/// The JSON contract's version. Bumped when an existing field changes meaning
/// or disappears; additive fields leave it alone.
const STATUS_SCHEMA_VERSION: u8 = 1;

/// How long one request may take from accept to written response. A status
/// answer is built from in-memory counters; anything slower than this is a
/// stuck peer holding the accept loop open, not a slow query.
const REQUEST_BUDGET: std::time::Duration = std::time::Duration::from_secs(5);

/// How long the report waits for one session's snapshot. A healthy session
/// answers from its own maps immediately; one that is between reconnects is a
/// gap in the answer, not a reason to hold the whole request open.
const ASK_BUDGET: std::time::Duration = std::time::Duration::from_millis(100);

/// One service as the client's live service table states it. The session
/// answers carry the observed state; this list is what lets a service that no
/// session reports appear as `disconnected` instead of disappearing.
#[derive(Clone)]
pub(crate) struct ConfiguredService {
    pub(crate) name: String,
    pub(crate) kind: &'static str,
    /// Effective switch: the service's own `enabled` and its profile's.
    pub(crate) enabled: bool,
    /// The server profile's own `enabled` switch, so a reader can tell which
    /// layer turned an effective-disabled service off.
    pub(crate) profile_enabled: bool,
    /// The server profile this service names.
    pub(crate) profile: String,
    /// The server endpoint this service's control session dials.
    pub(crate) session: String,
    /// `noise` or `plain`: the service's effective data-channel transport.
    pub(crate) data_transport: &'static str,
    pub(crate) remote_addr: String,
    pub(crate) local_addr: String,
    /// Configured lanes for a transparent claim; `None` for a forwarding
    /// service.
    pub(crate) lanes: Option<u16>,
}

/// One configured server profile, including profiles that are disabled or
/// have no enabled service and therefore no live session.
#[derive(Clone)]
pub(crate) struct ConfiguredProfile {
    pub(crate) name: String,
    pub(crate) enabled: bool,
    pub(crate) identity: String,
    pub(crate) control_addr: String,
    pub(crate) data_addr: String,
    /// `"auto"`, `"mhd"` or `"tcp"`: the configured preference, never the
    /// carrier a live tunnel happens to use.
    pub(crate) carrier: &'static str,
    /// Configured pool width; `None` on a build without `multiplex`.
    pub(crate) tunnels: Option<u16>,
    pub(crate) data_enable: bool,
}

/// The configuration's name for a service kind, used by both the configured
/// list and the session's own view so the two spell it the same way.
pub(crate) fn kind_name(kind: ServiceType) -> &'static str {
    match kind {
        ServiceType::Tcp => "tcp",
        ServiceType::Udp => "udp",
        ServiceType::Transparent => "transparent",
    }
}

/// One service as a session reports it.
pub(crate) struct ServiceSnapshot {
    pub(crate) name: String,
    pub(crate) kind: &'static str,
    /// The resolved server profile's name.
    pub(crate) profile: String,
    /// The server endpoint this session dialed.
    pub(crate) session: String,
    /// `noise` or `plain`.
    pub(crate) data_transport: &'static str,
    pub(crate) remote_addr: String,
    pub(crate) local_addr: String,
    /// `active`, `registering` or `rejected`.
    pub(crate) state: &'static str,
    /// The server's refusal reason, when `state` is `rejected`.
    pub(crate) error: Option<String>,
    /// Failed connections to the service's local backend since the service was
    /// placed on this session, and the latest failure's sentence. A transparent
    /// claim has no local backend, so it stays zero.
    pub(crate) local_failures: u64,
    pub(crate) last_local_error: Option<String>,
}

/// One L3 lane of one claim, as the status answer states it.
#[derive(Clone, Serialize)]
pub(crate) struct LaneStatus {
    pub(crate) slot: usize,
    pub(crate) flows: usize,
    /// Whether a handover to another carrier is in flight for this lane.
    pub(crate) handover: bool,
}

/// One L3 claim as a session reports it.
pub(crate) struct ClaimSnapshot {
    pub(crate) name: String,
    pub(crate) endpoint: String,
    /// The claim's configured lane share, when the session knows it.
    pub(crate) configured_lanes: Option<u16>,
    pub(crate) lanes: Vec<LaneStatus>,
}

/// One service in the answer: its configured shape, and what the sessions say.
#[derive(Serialize)]
struct ServiceConfigured {
    kind: &'static str,
    /// Effective switch: the service's own `enabled` and its profile's.
    enabled: bool,
    /// The server profile's own `enabled` switch.
    profile_enabled: bool,
    /// The server profile this service names.
    profile: String,
    /// The server endpoint the service's session dials.
    session: String,
    /// Stable id of the session currently carrying the profile, when one is
    /// live; the join key into `sessions[].id`.
    session_id: Option<u64>,
    /// `noise` or `plain`.
    data_transport: &'static str,
    remote_addr: String,
    /// A claim has no local backend, so this is omitted for `transparent`.
    #[serde(skip_serializing_if = "Option::is_none")]
    local_addr: Option<String>,
}

#[derive(Serialize)]
struct ServiceActual {
    /// `active`, `registering`, `rejected` or `disconnected`.
    state: &'static str,
    /// The server's refusal reason for a rejected service.
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    /// Failed connections to the service's local backend since the service's
    /// session placed it; zero when every visitor reached the backend. This is
    /// the per-service count the visitor's empty reply never had.
    local_failures: u64,
    /// The most recent local-backend connection failure's sentence, absent
    /// while none has failed.
    #[serde(skip_serializing_if = "Option::is_none")]
    last_local_error: Option<String>,
}

#[derive(Serialize)]
struct ServiceReport {
    name: String,
    configured: ServiceConfigured,
    actual: ServiceActual,
}

/// One claim in the answer: the lanes it was configured with, and the lanes
/// that are actually attached.
#[derive(Serialize)]
struct ClaimConfigured {
    lanes: u16,
}

#[derive(Serialize)]
struct ClaimActual {
    /// The claim's service state; a lane set can be empty while the service is
    /// active if the lanes are still being re-established.
    state: &'static str,
    lanes_live: usize,
    flows: usize,
    lanes: Vec<LaneStatus>,
}

#[derive(Serialize)]
struct ClaimReport {
    name: String,
    endpoint: String,
    configured: ClaimConfigured,
    actual: ClaimActual,
}

/// One tunnel of one pool, as the status answer states it.
#[derive(Serialize)]
struct TunnelStatus {
    /// Position in the pool (stable between calls, as the pool orders).
    index: usize,
    /// Live streams charged to the tunnel, and how many are pending.
    streams: usize,
    pending: usize,
    /// Whether the tunnel still accepts new streams.
    accepting: bool,
    /// The carrier this tunnel rides (a handover's replacement says so).
    carrier: String,
    /// Cumulative bytes: what the tunnel delivered, what was written in.
    delivered_bytes: u64,
    written_bytes: u64,
    /// mhd ARQ health, `null` for a TCP tunnel: datagrams sent and segments
    /// re-sent, cumulative for the tunnel's life. A re-send rate above
    /// nothing is the carrier losing traffic — the signal the carrier rule
    /// acts on.
    mhd_datagrams_out: Option<u64>,
    mhd_retransmits: Option<u64>,
}

#[derive(Serialize)]
struct PoolConfigured {
    /// The width the pool was asked for (the server profile's `tunnels`).
    size: usize,
}

#[derive(Serialize)]
struct PoolActual {
    /// Whether the session that owns this pool answered the snapshot. A pool
    /// still in the process registry after its session stopped is reported
    /// with `session_up: false` and no live tunnels, not with the stale
    /// counters the registry last held.
    session_up: bool,
    /// Live tunnels; `size < configured.size` is a pool repairing itself.
    size: usize,
    /// Sum of the per-tunnel live streams and pending opens.
    streams: usize,
    pending: usize,
    /// Tunnels carrying no stream, and the busiest tunnel's stream count:
    /// together they show whether the pool is spread or stacked.
    idle_tunnels: usize,
    busiest_streams: usize,
    /// Tunnels still accepting new streams (a handover drains the others).
    accepting_tunnels: usize,
    /// Cumulative handovers the pool has done in each direction while its
    /// session answers; zero when it does not.
    grows: u64,
    shrinks: u64,
    /// The handover in flight, if any.
    handover: Option<String>,
    tunnels: Vec<TunnelStatus>,
}

#[derive(Serialize)]
struct PoolReport {
    /// The pool's key in its session
    /// (`session:<data endpoint>:<data transport>`).
    key: String,
    configured: PoolConfigured,
    actual: PoolActual,
}

#[derive(Serialize)]
struct ServiceSummary {
    configured: usize,
    active: usize,
    /// `configured - active`: every configured service not serving right now,
    /// whatever the reason. Kept for existing dashboards; the fields below split
    /// it so an intentional disablement is not mistaken for an outage.
    down: usize,
    disabled: usize,
    registering: usize,
    rejected: usize,
    disconnected: usize,
}

#[derive(Serialize)]
struct SessionSummary {
    configured: usize,
    connected: usize,
}

/// One control session as the status listener sees it.
#[derive(Serialize)]
struct SessionReport {
    /// Stable per process, so a panel can follow a session across requests.
    id: u64,
    endpoint: String,
    /// Profiles whose enabled services use this session; several when
    /// profiles share one control session.
    profiles: Vec<String>,
    /// Whether the session answered this request's snapshot.
    connected: bool,
    /// The session task's own connection state: `connecting`, `connected`,
    /// `backoff` or `failed`.
    state: &'static str,
    /// Consecutive failed attempts in the current outage; zero after a
    /// successful handshake.
    failures: u32,
    /// The last attempt's failure while the outage lasts; cleared on a
    /// successful handshake.
    #[serde(skip_serializing_if = "Option::is_none")]
    last_error: Option<String>,
    /// Time left before the next attempt while in `backoff`.
    #[serde(skip_serializing_if = "Option::is_none")]
    retry_in_ms: Option<u64>,
    /// Services and pools the session reported; zero when it did not answer.
    services: usize,
    pools: usize,
}

/// One data endpoint's carrier decision, as a session reports it.
///
/// The decision lives with the endpoint, not with a profile: two services of
/// one session dialing the same address share it, and the session answers for
/// it because it is the state the session's own dialer keeps.
#[derive(Clone)]
pub(crate) struct CarrierSnapshot {
    /// The data endpoint the decision is for.
    pub(crate) endpoint: String,
    /// `mhd` or `tcp`: the carrier chosen now.
    pub(crate) carrier: &'static str,
    /// `auto`, `mhd` or `tcp`: the preference the choice was made under.
    pub(crate) preference: &'static str,
    /// Why the last decision was taken.
    pub(crate) reason: String,
    /// Seconds since the last decision.
    pub(crate) since_s: u64,
    /// Time left before the decision may change, when one is scheduled.
    pub(crate) reconsider_in_ms: Option<u64>,
}

/// One data endpoint's carrier decision in the answer.
#[derive(Serialize)]
struct CarrierReport {
    /// The `sessions[].id` of the session that owns the decision.
    session_id: u64,
    /// The data endpoint the decision is for.
    endpoint: String,
    /// `mhd` or `tcp`: the carrier chosen now.
    carrier: &'static str,
    /// `auto`, `mhd` or `tcp`: the configured preference behind the choice.
    preference: &'static str,
    /// Why the last decision was taken: the initial choice, the mhd failure
    /// that fell back to TCP, the evidence behind a deliberate switch, or mhd
    /// coming back.
    reason: String,
    /// Seconds since the last decision.
    since_s: u64,
    /// Time left before the decision may change: the mhd re-probe after a
    /// fallback, or the end of a switch's hold. Absent when nothing is due.
    #[serde(skip_serializing_if = "Option::is_none")]
    reconsider_in_ms: Option<u64>,
}

/// One configured server profile, with the live session carrying it when one
/// exists.
#[derive(Serialize)]
struct ProfileReport {
    name: String,
    enabled: bool,
    identity: String,
    control_addr: String,
    data_addr: String,
    carrier: &'static str,
    /// Configured pool width; `null` on a build without `multiplex`.
    tunnels: Option<u16>,
    data_enable: bool,
    /// The live session carrying this profile's enabled services, if any.
    session_id: Option<u64>,
}

#[derive(Serialize)]
struct ClaimSummary {
    configured: usize,
    active: usize,
    /// `configured - active`; split as for `summary.services`.
    down: usize,
    disabled: usize,
    registering: usize,
    rejected: usize,
    disconnected: usize,
    lanes_configured: usize,
    lanes_live: usize,
}

#[derive(Serialize)]
struct PoolSummary {
    live: usize,
    tunnels_configured: usize,
    tunnels_live: usize,
    streams: usize,
}

/// The whole answer, with the counts a panel would otherwise have to add up.
#[derive(Serialize)]
struct Summary {
    services: ServiceSummary,
    claims: ClaimSummary,
    pools: PoolSummary,
    sessions: SessionSummary,
}

#[derive(Serialize)]
struct StatusReport {
    /// `schema_version` versions the JSON contract for panels and scripts.
    schema_version: u8,
    version: &'static str,
    commit: &'static str,
    protocol_version: String,
    /// Seconds since this process started.
    uptime_s: u64,
    summary: Summary,
    /// Every configured server profile, including disabled and unused ones.
    /// Profiles come before sessions so a reader can resolve every profile
    /// name and session id in one pass.
    profiles: Vec<ProfileReport>,
    /// Every control session the client owns, whether or not it answered.
    sessions: Vec<SessionReport>,
    /// Every configured service, plus any service a session reports.
    services: Vec<ServiceReport>,
    /// Every live tunnel pool, with its configured width beside its actual
    /// utilization.
    pools: Vec<PoolReport>,
    /// The carrier decision of every data endpoint an answering session has
    /// dialed, one entry per endpoint and session.
    carriers: Vec<CarrierReport>,
    /// The transparent claims and their lanes, when this build and config
    /// carry any; absent (not empty) when there are none.
    #[serde(skip_serializing_if = "Option::is_none")]
    claims: Option<Vec<ClaimReport>>,
}

/// What one session was asked for and answered with, over the session's own
/// request channel.
///
/// The session task owns the pools, the service table and the lane pool; the
/// status task owns none of them. A snapshot is therefore a request the
/// session answers, not state the status task reads — the same direction the
/// register/deregister asks already travel, so no shared lock appears and the
/// write path is never contended by a reader.
pub(crate) enum SessionAsk {
    /// Ask for this session's own view.
    Snapshot(oneshot::Sender<SessionView>),
}

/// What the session task itself last knew about its connection.
///
/// This is deliberately separate from `connected` in the report: `connected`
/// says whether the session answered this status request's snapshot within
/// the shared budget, while this state is written by the session's own
/// reconnect loop and is readable even while that loop is between attempts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SessionState {
    /// Resolving, dialing or handshaking.
    Connecting,
    /// Handshake complete; the session is serving.
    Connected,
    /// A retryable failure happened and the session is waiting to retry.
    Backoff,
    /// A fatal error (an unanswered hello, a protocol dialect mismatch, or a
    /// heartbeat timeout the server's declared cadence cannot satisfy) ended
    /// the session task; a human must act.
    Failed,
}

impl SessionState {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Connecting => "connecting",
            Self::Connected => "connected",
            Self::Backoff => "backoff",
            Self::Failed => "failed",
        }
    }
}

#[derive(Debug)]
struct HealthState {
    state: SessionState,
    last_error: Option<String>,
    failures: u32,
    retry_at: Option<Instant>,
}

#[derive(Clone, Debug)]
pub(crate) struct SessionHealthSnapshot {
    pub(crate) state: &'static str,
    pub(crate) last_error: Option<String>,
    pub(crate) failures: u32,
    pub(crate) retry_in_ms: Option<u64>,
}

/// The shared, lock-brief session health a session task writes and the status
/// listener reads without asking the session itself.
#[derive(Clone, Debug)]
pub(crate) struct SessionHealth {
    inner: Arc<Mutex<HealthState>>,
}

impl Default for SessionHealth {
    fn default() -> Self {
        Self::new()
    }
}

impl SessionHealth {
    #[must_use]
    pub(crate) fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(HealthState {
                state: SessionState::Connecting,
                last_error: None,
                failures: 0,
                retry_at: None,
            })),
        }
    }

    fn update(&self, f: impl FnOnce(&mut HealthState)) {
        let mut state = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        f(&mut state);
    }

    /// A new attempt is in progress. The last error and failure count stay
    /// visible so a reader can see what the retry is about.
    pub(crate) fn attempting(&self) {
        self.update(|state| {
            state.state = SessionState::Connecting;
            state.retry_at = None;
        });
    }

    /// Handshake complete: clear the current outage's error and count.
    pub(crate) fn connected(&self) {
        self.update(|state| {
            *state = HealthState {
                state: SessionState::Connected,
                last_error: None,
                failures: 0,
                retry_at: None,
            };
        });
    }

    /// A retryable failure: record what failed and when the next attempt is
    /// due.
    pub(crate) fn backoff(&self, error: String, failures: u32, retry_at: Instant) {
        self.update(|state| {
            state.state = SessionState::Backoff;
            state.last_error = Some(error);
            state.failures = failures;
            state.retry_at = Some(retry_at);
        });
    }

    /// A fatal error: the session task stopped and will not retry.
    pub(crate) fn failed(&self, error: String, failures: u32) {
        self.update(|state| {
            state.state = SessionState::Failed;
            state.last_error = Some(error);
            state.failures = failures;
            state.retry_at = None;
        });
    }

    #[must_use]
    pub(crate) fn snapshot(&self) -> SessionHealthSnapshot {
        let now = Instant::now();
        let state = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let retry_in_ms = state.retry_at.map(|at| {
            let millis = at.saturating_duration_since(now).as_millis();
            u64::try_from(millis).unwrap_or(u64::MAX)
        });
        SessionHealthSnapshot {
            state: state.state.as_str(),
            last_error: state.last_error.clone(),
            failures: state.failures,
            retry_in_ms,
        }
    }
}

/// The local-backend health of one service, as its session's data path sees it:
/// how many times a visitor's connection could not reach `local_addr`, and the
/// most recent failure's sentence.
///
/// This is the missing half of `services[].actual.state`: a service is `active`
/// while it is registered, whether or not its backend answers, because there is
/// no health check and registration does not probe the backend. The counters
/// make a dead backend visible in `/status` without promoting each failed
/// request to a loud log line (the log contract keeps a failed request at
/// DEBUG). They are per service slot: a service placed on a session anew — a
/// restart or a hot reload that re-registers it — starts from zero.
#[derive(Debug, Default)]
pub(crate) struct ServiceHealth {
    inner: Mutex<ServiceHealthState>,
}

#[derive(Debug, Default)]
struct ServiceHealthState {
    failures: u64,
    last_error: Option<String>,
}

/// One service's forwarding-failure view at the moment a report is built.
#[derive(Clone, Debug)]
pub(crate) struct ServiceHealthSnapshot {
    pub(crate) failures: u64,
    pub(crate) last_error: Option<String>,
}

impl ServiceHealth {
    #[must_use]
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Record one failed connection to the service's local backend. The
    /// sentence is what the report shows; it names the address and cause the
    /// client tried, never key material.
    pub(crate) fn note_failure(&self, error: impl Into<String>) {
        let mut state = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.failures = state.failures.saturating_add(1);
        state.last_error = Some(error.into());
    }

    #[must_use]
    pub(crate) fn snapshot(&self) -> ServiceHealthSnapshot {
        let state = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        ServiceHealthSnapshot {
            failures: state.failures,
            last_error: state.last_error.clone(),
        }
    }
}

/// One live session as the status listener can reach it.
///
/// The listener receives a watch of these, so sessions added by hot reload are
/// visible and two sessions on one endpoint remain two entries.
#[derive(Clone)]
pub(crate) struct StatusSession {
    pub(crate) id: u64,
    pub(crate) endpoint: String,
    /// Profiles of the enabled services this session currently carries.
    pub(crate) profiles: Vec<String>,
    pub(crate) ask: mpsc::UnboundedSender<SessionAsk>,
    pub(crate) health: SessionHealth,
}

/// One session's answer: its services, and its transparent claims.
pub(crate) struct SessionView {
    pub(crate) services: Vec<ServiceSnapshot>,
    /// Empty on a build without the transparent client; the report then has
    /// no claims to show.
    pub(crate) claims: Vec<ClaimSnapshot>,
    /// One entry per data endpoint this session has a carrier decision for.
    pub(crate) carriers: Vec<CarrierSnapshot>,
    /// The keys of the tunnel pools the session owns
    /// (`session:<data endpoint>:<data transport>`). The status task uses them
    /// to tell a live pool from a registry entry whose session has stopped
    /// answering.
    pub(crate) pool_keys: Vec<String>,
}

/// Bind the status listener.
///
/// Separate from [`run`] so the client binds **before** it spawns the status
/// task and a bind failure fails startup: a `/status` flag cannot report a
/// listener that never bound, and an orchestrator otherwise sees a healthy
/// process with no metrics endpoint. The error names the key and the cause.
///
/// # Errors
///
/// Fails when `status.bind_addr` cannot be bound (in use, not an address on
/// this host, missing port, ...).
pub async fn bind(config: &StatusConfig) -> Result<TcpListener> {
    TcpListener::bind(&config.bind_addr).await.with_context(|| {
        format!(
            "status API: failed to listen at `client.status.bind_addr` (or \
             `transparent.status.bind_addr`) ({})",
            config.bind_addr
        )
    })
}

/// Run the status API until the process shuts down.
///
/// Called from the client's run loop once the sessions exist and the listener
/// was bound by [`bind`]; the ask channel is a fan the status task holds one
/// end of, with a sender per session (a session that is reconnecting simply
/// does not answer for a moment, and the report says so with what is still
/// known).
pub async fn run(
    config: StatusConfig,
    listener: TcpListener,
    mut shutdown_rx: tokio::sync::broadcast::Receiver<bool>,
    sessions: tokio::sync::watch::Receiver<Vec<StatusSession>>,
    configured: tokio::sync::watch::Receiver<Vec<ConfiguredService>>,
    profiles: tokio::sync::watch::Receiver<Vec<ConfiguredProfile>>,
) -> Result<()> {
    info!("status API listening on {} (GET {PATH})", config.bind_addr);

    let token = config.token;
    loop {
        tokio::select! {
            accepted = listener.accept() => {
                let (stream, peer) = match accepted {
                    Ok(pair) => pair,
                    Err(e) => {
                        warn!("status API accept failed: {e}");
                        continue;
                    }
                };
                debug!(%peer, "status API request");
                let token = token.clone();
                let sessions = sessions.clone();
                let configured = configured.clone();
                let profiles = profiles.clone();
                tokio::spawn(async move {
                    serve(stream, &token, &sessions, &configured, &profiles).await;
                });
            }
            _ = shutdown_rx.recv() => {
                info!("status API stopping");
                return Ok(());
            }
        }
    }
}

/// Serve one connection: one request, one answer, then close.
///
/// Sequential by design — a status reader is not a load the client needs to
/// parallelize, and a connection that wants more than one request is a
/// crawler, which `Connection: close` is the answer to.
///
/// `OPTIONS` is the browser's preflight and is answered before the credential
/// check (a preflight carries no `Authorization` by spec); `HEAD` mirrors `GET`
/// without a body; anything else is a `405` naming what does exist. Every
/// answer goes through [`answer`], so every one of them — the `401` included —
/// carries the CORS origin header a cross-origin panel needs.
async fn serve(
    mut stream: tokio::net::TcpStream,
    token: &str,
    sessions: &tokio::sync::watch::Receiver<Vec<StatusSession>>,
    configured: &tokio::sync::watch::Receiver<Vec<ConfiguredService>>,
    profiles: &tokio::sync::watch::Receiver<Vec<ConfiguredProfile>>,
) {
    let _ = tokio::time::timeout(REQUEST_BUDGET, async {
        // The request line plus its headers: a status request is small, and
        // a larger "request" is somebody else's protocol arriving here.
        let mut buf = vec![0u8; 4096];
        let mut read = 0usize;
        loop {
            let n = stream.read(&mut buf[read..]).await?;
            read += n;
            if n == 0 || buf[..read].windows(4).any(|w| w == b"\r\n\r\n") {
                break;
            }
            if read == buf.len() {
                return answer(&mut stream, 400, "request too large", "", false).await;
            }
        }
        let head = std::str::from_utf8(&buf[..read]).unwrap_or("");
        let mut lines = head.split("\r\n");
        let request_line = lines.next().unwrap_or("");
        let mut parts = request_line.split_whitespace();
        let method = parts.next().unwrap_or("");
        let path = parts.next().unwrap_or("");

        // A query string is not part of the path this API serves.
        let path = path.split('?').next().unwrap_or(path);
        if method == "OPTIONS" {
            if path != PATH {
                return answer(&mut stream, 404, "not found", "", true).await;
            }
            return answer(&mut stream, 204, "", PREFLIGHT_HEADERS, true).await;
        }
        let head_only = method == "HEAD";
        if method != "GET" && !head_only {
            return answer(
                &mut stream,
                405,
                "only GET, HEAD and OPTIONS are spoken here",
                ALLOW_HEADER,
                head_only,
            )
            .await;
        }
        if path != PATH {
            return answer(&mut stream, 404, "not found", "", head_only).await;
        }
        // The one credential check: the bearer token, compared by digest so
        // the comparison itself does not leak its length or its prefix.
        let authorized = lines.by_ref().take_while(|l| !l.is_empty()).any(|line| {
            let Some((name, value)) = line.split_once(':') else {
                return false;
            };
            let name = name.trim_ascii();
            if !name.eq_ignore_ascii_case("authorization") {
                return false;
            }
            let value = value.trim_ascii();
            match value.strip_prefix("Bearer ") {
                Some(presented) => {
                    protocol::digest(presented.as_bytes()) == protocol::digest(token.as_bytes())
                }
                None => false,
            }
        });
        if !authorized {
            // A plain 401 with the challenge header: the response a panel
            // needs to prompt for the token, and an attacker needs nothing
            // more from. It carries the CORS origin header like every other
            // answer, so the panel can read the refusal and prompt.
            return answer(
                &mut stream,
                401,
                "",
                "WWW-Authenticate: Bearer realm=\"molehill status\"\r\n",
                head_only,
            )
            .await;
        }

        // Take the configured list once per request; a hot reload during the
        // snapshot is the next request's business.
        let configured = configured.borrow().clone();
        let sessions = sessions.borrow().clone();
        let profiles = profiles.borrow().clone();
        match report(&sessions, &configured, &profiles).await {
            Ok(body) => answer(&mut stream, 200, &body, "", head_only).await,
            Err(e) => {
                debug!("status API report failed: {e}");
                answer(&mut stream, 503, "report unavailable", "", head_only).await
            }
        }
    })
    .await;
}

/// Build the report: what the pools registry knows, plus each session's own
/// answer, merged against the configured services and claims.
///
/// A session that is reconnecting (or was never started) is missing from its
/// part of the answer rather than failing the whole report: the configured
/// list fills the gap with `disconnected`, the pools are a process registry
/// that answers regardless, and a service whose session is between
/// connections is a real state an operator needs to see, not an error.
async fn report(
    sessions: &[StatusSession],
    configured: &[ConfiguredService],
    profiles: &[ConfiguredProfile],
) -> Result<String> {
    let mut observed_services: Vec<ServiceSnapshot> = Vec::new();
    let mut observed_claims: Vec<ClaimSnapshot> = Vec::new();
    let mut observed_carriers: Vec<CarrierReport> = Vec::new();
    let mut answered_pools: HashSet<String> = HashSet::new();
    // Send every ask before waiting for any answer: one slow session adds one
    // `ASK_BUDGET` in total, not one per session.
    let mut session_reports: Vec<SessionReport> = sessions
        .iter()
        .map(|session| {
            let health = session.health.snapshot();
            SessionReport {
                id: session.id,
                endpoint: session.endpoint.clone(),
                profiles: session.profiles.clone(),
                connected: false,
                state: health.state,
                failures: health.failures,
                last_error: health.last_error,
                retry_in_ms: health.retry_in_ms,
                services: 0,
                pools: 0,
            }
        })
        .collect();
    let deadline = tokio::time::Instant::now() + ASK_BUDGET;
    let mut pending = Vec::with_capacity(sessions.len());
    for (index, session) in sessions.iter().enumerate() {
        let (tx, rx) = oneshot::channel();
        if session.ask.send(SessionAsk::Snapshot(tx)).is_err() {
            continue; // the session is gone; its services are, too
        }
        pending.push((index, rx));
    }
    for (index, rx) in pending {
        let Ok(Ok(view)) = tokio::time::timeout_at(deadline, rx).await else {
            continue; // reconnecting: a gap in the answer, not a hung request
        };
        let report = &mut session_reports[index];
        report.connected = true;
        report.services = view.services.len();
        report.pools = view.pool_keys.len();
        answered_pools.extend(view.pool_keys);
        observed_services.extend(view.services);
        observed_claims.extend(view.claims);
        let session_id = report.id;
        observed_carriers.extend(view.carriers.into_iter().map(|carrier| CarrierReport {
            session_id,
            endpoint: carrier.endpoint,
            carrier: carrier.carrier,
            preference: carrier.preference,
            reason: carrier.reason,
            since_s: carrier.since_s,
            reconsider_in_ms: carrier.reconsider_in_ms,
        }));
    }

    let mut session_by_profile: HashMap<String, u64> = HashMap::new();
    for session in &session_reports {
        for profile in &session.profiles {
            session_by_profile
                .entry(profile.clone())
                .or_insert(session.id);
        }
    }
    let pools = pool_reports(&answered_pools);
    let services = service_reports(configured, &observed_services, &session_by_profile);
    let profiles = profile_reports(profiles, &session_by_profile);
    let claims = claim_reports(configured, &services, &observed_claims);
    let summary = summarize(&services, &claims, &pools, &session_reports);
    observed_carriers.sort_by(|a, b| (a.session_id, &a.endpoint).cmp(&(b.session_id, &b.endpoint)));
    let answer = StatusReport {
        schema_version: STATUS_SCHEMA_VERSION,
        version: env!("CARGO_PKG_VERSION"),
        commit: option_env!("VERGEN_GIT_DESCRIBE").unwrap_or("unknown"),
        protocol_version: crate::protocol::CURRENT_PROTO_VERSION.to_string(),
        uptime_s: crate::uptime_seconds(),
        summary,
        profiles,
        sessions: session_reports,
        services,
        pools,
        carriers: observed_carriers,
        claims: (!claims.is_empty()).then_some(claims),
    };
    serde_json::to_string(&answer).context("status API: serializing the report")
}

/// Merge configured services with what the sessions reported. A configured
/// service no session answers for is `disconnected`; a service a session
/// reports but the startup config did not list (a hot reload) is included with
/// its observed shape, so the answer never silently drops it.
fn service_reports(
    configured: &[ConfiguredService],
    observed: &[ServiceSnapshot],
    session_by_profile: &HashMap<String, u64>,
) -> Vec<ServiceReport> {
    let mut reports = Vec::with_capacity(configured.len() + observed.len());
    for service in configured {
        let snapshot = observed
            .iter()
            .find(|snapshot| snapshot.name == service.name);
        let state = if service.enabled {
            snapshot.map_or("disconnected", |snapshot| snapshot.state)
        } else {
            "disabled"
        };
        reports.push(ServiceReport {
            name: service.name.clone(),
            configured: ServiceConfigured {
                kind: service.kind,
                enabled: service.enabled,
                profile_enabled: service.profile_enabled,
                profile: service.profile.clone(),
                session: service.session.clone(),
                session_id: session_by_profile.get(&service.profile).copied(),
                data_transport: service.data_transport,
                remote_addr: service.remote_addr.clone(),
                local_addr: (service.kind != "transparent").then(|| service.local_addr.clone()),
            },
            actual: ServiceActual {
                state,
                error: snapshot.and_then(|snapshot| snapshot.error.clone()),
                local_failures: snapshot.map_or(0, |snapshot| snapshot.local_failures),
                last_local_error: snapshot.and_then(|snapshot| snapshot.last_local_error.clone()),
            },
        });
    }
    for snapshot in observed {
        if configured
            .iter()
            .any(|service| service.name == snapshot.name)
        {
            continue;
        }
        reports.push(ServiceReport {
            name: snapshot.name.clone(),
            configured: ServiceConfigured {
                kind: snapshot.kind,
                enabled: true,
                profile_enabled: true,
                profile: snapshot.profile.clone(),
                session: snapshot.session.clone(),
                session_id: session_by_profile.get(&snapshot.profile).copied(),
                data_transport: snapshot.data_transport,
                remote_addr: snapshot.remote_addr.clone(),
                local_addr: (snapshot.kind != "transparent").then(|| snapshot.local_addr.clone()),
            },
            actual: ServiceActual {
                state: snapshot.state,
                error: snapshot.error.clone(),
                local_failures: snapshot.local_failures,
                last_local_error: snapshot.last_local_error.clone(),
            },
        });
    }
    reports.sort_by(|a, b| a.name.cmp(&b.name));
    reports
}

/// Resolve the configured profiles against the sessions that are actually
/// carrying them. A profile with no enabled service (or one whose session has
/// not been created) has `session_id: null`; that is the state a disabled
/// profile is in.
fn profile_reports(
    profiles: &[ConfiguredProfile],
    session_by_profile: &HashMap<String, u64>,
) -> Vec<ProfileReport> {
    let mut reports: Vec<ProfileReport> = profiles
        .iter()
        .map(|profile| ProfileReport {
            name: profile.name.clone(),
            enabled: profile.enabled,
            identity: profile.identity.clone(),
            control_addr: profile.control_addr.clone(),
            data_addr: profile.data_addr.clone(),
            carrier: profile.carrier,
            tunnels: profile.tunnels,
            data_enable: profile.data_enable,
            session_id: session_by_profile.get(&profile.name).copied(),
        })
        .collect();
    reports.sort_by(|a, b| a.name.cmp(&b.name));
    reports
}

/// Merge configured claims with the lanes the sessions actually hold. A claim
/// no session answers for still appears, with its configured lane count and
/// zero live lanes, so "this claim is gone" is visible instead of implicit.
fn claim_reports(
    configured: &[ConfiguredService],
    services: &[ServiceReport],
    observed: &[ClaimSnapshot],
) -> Vec<ClaimReport> {
    let mut reports = Vec::new();
    for claim in configured.iter().filter(|service| service.lanes.is_some()) {
        let lanes = observed
            .iter()
            .find(|snapshot| snapshot.endpoint == claim.remote_addr)
            .map_or_else(Vec::new, |snapshot| snapshot.lanes.clone());
        let state = services
            .iter()
            .find(|service| service.name == claim.name)
            .map_or("disconnected", |service| service.actual.state);
        reports.push(ClaimReport {
            name: claim.name.clone(),
            endpoint: claim.remote_addr.clone(),
            configured: ClaimConfigured {
                lanes: claim.lanes.unwrap_or(0),
            },
            actual: ClaimActual {
                state,
                lanes_live: lanes.len(),
                flows: lanes.iter().map(|lane| lane.flows).sum(),
                lanes,
            },
        });
    }
    for snapshot in observed {
        if configured
            .iter()
            .any(|service| service.lanes.is_some() && service.remote_addr == snapshot.endpoint)
        {
            continue;
        }
        let state = services
            .iter()
            .find(|service| service.name == snapshot.name)
            .map_or("disconnected", |service| service.actual.state);
        let configured_lanes = snapshot
            .configured_lanes
            .unwrap_or_else(|| u16::try_from(snapshot.lanes.len()).unwrap_or(u16::MAX));
        reports.push(ClaimReport {
            name: snapshot.name.clone(),
            endpoint: snapshot.endpoint.clone(),
            configured: ClaimConfigured {
                lanes: configured_lanes,
            },
            actual: ClaimActual {
                state,
                lanes_live: snapshot.lanes.len(),
                flows: snapshot.lanes.iter().map(|lane| lane.flows).sum(),
                lanes: snapshot.lanes.clone(),
            },
        });
    }
    reports.sort_by(|a, b| {
        a.name
            .cmp(&b.name)
            .then_with(|| a.endpoint.cmp(&b.endpoint))
    });
    reports
}

/// The non-active states of one list, so `down` can be read apart from an
/// intentional disablement.
#[derive(Default)]
struct NonActiveStates {
    disabled: usize,
    registering: usize,
    rejected: usize,
    disconnected: usize,
}

impl NonActiveStates {
    fn count<'a>(states: impl Iterator<Item = &'a str>) -> Self {
        let mut counts = Self::default();
        for state in states {
            match state {
                "disabled" => counts.disabled += 1,
                "registering" => counts.registering += 1,
                "rejected" => counts.rejected += 1,
                "disconnected" => counts.disconnected += 1,
                // `active` is counted on its own; nothing else is a state this
                // API writes.
                _ => {}
            }
        }
        counts
    }
}

/// The counts a reader needs at a glance: how many services and claims are
/// configured, active and down (with the non-active states split out); how
/// many lanes and pool tunnels exist against how many were asked for.
fn summarize(
    services: &[ServiceReport],
    claims: &[ClaimReport],
    pools: &[PoolReport],
    sessions: &[SessionReport],
) -> Summary {
    let services_active = services
        .iter()
        .filter(|service| service.actual.state == "active")
        .count();
    let claims_active = claims
        .iter()
        .filter(|claim| claim.actual.state == "active" && claim.actual.lanes_live > 0)
        .count();
    let services_non_active =
        NonActiveStates::count(services.iter().map(|service| service.actual.state));
    let claims_non_active = NonActiveStates::count(claims.iter().map(|claim| claim.actual.state));
    Summary {
        services: ServiceSummary {
            configured: services.len(),
            active: services_active,
            down: services.len().saturating_sub(services_active),
            disabled: services_non_active.disabled,
            registering: services_non_active.registering,
            rejected: services_non_active.rejected,
            disconnected: services_non_active.disconnected,
        },
        claims: ClaimSummary {
            configured: claims.len(),
            active: claims_active,
            down: claims.len().saturating_sub(claims_active),
            disabled: claims_non_active.disabled,
            registering: claims_non_active.registering,
            rejected: claims_non_active.rejected,
            disconnected: claims_non_active.disconnected,
            lanes_configured: claims
                .iter()
                .map(|claim| usize::from(claim.configured.lanes))
                .sum(),
            lanes_live: claims.iter().map(|claim| claim.actual.lanes_live).sum(),
        },
        pools: PoolSummary {
            live: pools.iter().filter(|pool| pool.actual.session_up).count(),
            tunnels_configured: pools.iter().map(|pool| pool.configured.size).sum(),
            tunnels_live: pools.iter().map(|pool| pool.actual.size).sum(),
            streams: pools.iter().map(|pool| pool.actual.streams).sum(),
        },
        sessions: SessionSummary {
            configured: sessions.len(),
            connected: sessions.iter().filter(|session| session.connected).count(),
        },
    }
}

/// Snapshot every live pool. Without `multiplex` there are none.
#[cfg(feature = "multiplex")]
fn pool_reports(answered_pools: &HashSet<String>) -> Vec<PoolReport> {
    let mut pools: Vec<PoolReport> = multiplex::live_pools()
        .into_iter()
        .map(|snapshot| {
            // A `session:<data endpoint>:<data transport>` pool belongs to the
            // session that answered with this key. If that session did not
            // answer, the registry may still hold its last counters; report
            // the pool as down rather than as a healthy pool that happens to
            // be idle.
            let session_up = if snapshot.key.starts_with("session:") {
                answered_pools.contains(&snapshot.key)
            } else {
                true
            };
            let tunnels: Vec<TunnelStatus> = if session_up {
                snapshot
                    .tunnels
                    .iter()
                    .enumerate()
                    .map(
                        |(index, (streams, pending, _pinned, carrier))| TunnelStatus {
                            index,
                            streams: *streams,
                            pending: *pending,
                            accepting: !snapshot.draining.get(index).copied().unwrap_or(false),
                            carrier: carrier.as_str().to_owned(),
                            delivered_bytes: snapshot.bytes.get(index).map_or(0, |b| b.0),
                            written_bytes: snapshot.bytes.get(index).map_or(0, |b| b.1),
                            mhd_datagrams_out: snapshot
                                .mhd_health
                                .get(index)
                                .and_then(Option::as_ref)
                                .map(|h| h.0),
                            mhd_retransmits: snapshot
                                .mhd_health
                                .get(index)
                                .and_then(Option::as_ref)
                                .map(|h| h.1),
                        },
                    )
                    .collect()
            } else {
                Vec::new()
            };
            let size = if session_up { snapshot.size } else { 0 };
            let streams = tunnels.iter().map(|tunnel| tunnel.streams).sum();
            let pending = tunnels.iter().map(|tunnel| tunnel.pending).sum();
            let idle_tunnels = tunnels.iter().filter(|tunnel| tunnel.streams == 0).count();
            let busiest_streams = tunnels
                .iter()
                .map(|tunnel| tunnel.streams)
                .max()
                .unwrap_or(0);
            let accepting_tunnels = tunnels.iter().filter(|tunnel| tunnel.accepting).count();
            PoolReport {
                key: snapshot.key.clone(),
                configured: PoolConfigured {
                    size: snapshot.count,
                },
                actual: PoolActual {
                    session_up,
                    size,
                    streams,
                    pending,
                    idle_tunnels,
                    busiest_streams,
                    accepting_tunnels,
                    grows: if session_up { snapshot.grows } else { 0 },
                    shrinks: if session_up { snapshot.shrinks } else { 0 },
                    handover: if session_up {
                        snapshot.handover.map(|(tunnel, carrier, phase)| {
                            format!("tunnel {tunnel} to {}: {phase}", carrier.as_str())
                        })
                    } else {
                        None
                    },
                    tunnels,
                },
            }
        })
        .collect();
    pools.sort_by(|a, b| a.key.cmp(&b.key));
    pools
}

#[cfg(not(feature = "multiplex"))]
fn pool_reports(_answered_pools: &HashSet<String>) -> Vec<PoolReport> {
    Vec::new()
}

/// The head of one fixed-shape HTTP response: status line, content headers and
/// the headers every response carries.
///
/// `Access-Control-Allow-Origin` is on **every** response, the `401` and the
/// `405` included, because the consumer this endpoint exists for is a browser
/// panel that is not this origin: a panel cannot prompt for the token if it
/// cannot read the refusal. `204` carries no content headers at all (a 204 has
/// no body by definition).
fn response_head(code: u16, body_len: usize, extra: &str) -> String {
    let reason = match code {
        200 => "OK",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        405 => "Method Not Allowed",
        _ => "Service Unavailable",
    };
    let content = if code == 204 {
        String::new()
    } else {
        let content_type = if code == 200 {
            "application/json"
        } else {
            "text/plain"
        };
        format!("Content-Type: {content_type}\r\nContent-Length: {body_len}\r\n")
    };
    format!(
        "HTTP/1.1 {code} {reason}\r\n\
         {content}\
         {extra}\
         Cache-Control: no-store\r\n\
         X-Content-Type-Options: nosniff\r\n\
         Access-Control-Allow-Origin: *\r\n\
         Connection: close\r\n\r\n"
    )
}

/// Write one response. `head_only` is a `HEAD` request: the headers (including
/// the length the body would have had) are written and the body is not.
async fn answer(
    stream: &mut tokio::net::TcpStream,
    code: u16,
    body: &str,
    extra: &str,
    head_only: bool,
) -> std::io::Result<()> {
    let head = response_head(code, body.len(), extra);
    stream.write_all(head.as_bytes()).await?;
    if !head_only && code != 204 && !body.is_empty() {
        stream.write_all(body.as_bytes()).await?;
    }
    stream.shutdown().await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn configured(name: &str, kind: &'static str, lanes: Option<u16>) -> ConfiguredService {
        ConfiguredService {
            name: name.to_owned(),
            kind,
            enabled: true,
            profile_enabled: true,
            profile: "default".to_owned(),
            session: "server:2333".to_owned(),
            data_transport: "noise",
            remote_addr: format!("{name}:8443"),
            local_addr: format!("{name}:8443"),
            lanes,
        }
    }

    fn snapshot(name: &str, state: &'static str) -> ServiceSnapshot {
        ServiceSnapshot {
            name: name.to_owned(),
            kind: "tcp",
            profile: "default".to_owned(),
            session: "server:2333".to_owned(),
            data_transport: "noise",
            remote_addr: format!("{name}:8443"),
            local_addr: format!("{name}:8443"),
            state,
            error: None,
            local_failures: 0,
            last_local_error: None,
        }
    }

    /// The health a reconnecting session writes is readable without asking the
    /// session itself, and the error/failures survive an attempt while the
    /// retry countdown is only present in backoff.
    #[test]
    fn a_session_health_records_the_current_outage() {
        let health = SessionHealth::new();
        let initial = health.snapshot();
        assert_eq!(initial.state, "connecting");
        assert_eq!(initial.failures, 0);
        assert!(initial.last_error.is_none());
        assert!(initial.retry_in_ms.is_none());

        health.backoff(
            "Failed to connect to eu:2333".to_owned(),
            3,
            std::time::Instant::now() + std::time::Duration::from_secs(2),
        );
        let backoff = health.snapshot();
        assert_eq!(backoff.state, "backoff");
        assert_eq!(backoff.failures, 3);
        assert_eq!(
            backoff.last_error.as_deref(),
            Some("Failed to connect to eu:2333")
        );
        assert!(backoff.retry_in_ms.is_some());

        health.attempting();
        let retrying = health.snapshot();
        assert_eq!(retrying.state, "connecting");
        assert!(
            retrying.last_error.is_some(),
            "the last error stays visible while the retry runs"
        );
        assert!(retrying.retry_in_ms.is_none());

        health.connected();
        let connected = health.snapshot();
        assert_eq!(connected.state, "connected");
        assert_eq!(connected.failures, 0);
        assert!(connected.last_error.is_none());
        assert!(connected.retry_in_ms.is_none());

        health.failed("Protocol version mismatched".to_owned(), 1);
        let failed = health.snapshot();
        assert_eq!(failed.state, "failed");
        assert_eq!(failed.failures, 1);
        assert_eq!(
            failed.last_error.as_deref(),
            Some("Protocol version mismatched")
        );
        assert!(failed.retry_in_ms.is_none());
    }

    #[test]
    fn profiles_and_services_join_on_the_session_id() {
        let profiles = vec![
            ConfiguredProfile {
                name: "down".to_owned(),
                enabled: true,
                identity: "host".to_owned(),
                control_addr: "127.0.0.1:2394".to_owned(),
                data_addr: "127.0.0.1:2394".to_owned(),
                carrier: "mhd",
                tunnels: Some(4),
                data_enable: true,
            },
            ConfiguredProfile {
                name: "off".to_owned(),
                enabled: false,
                identity: "host".to_owned(),
                control_addr: "127.0.0.1:2397".to_owned(),
                data_addr: "127.0.0.1:2397".to_owned(),
                carrier: "tcp",
                tunnels: Some(6),
                data_enable: false,
            },
        ];
        let mut session_by_profile = HashMap::new();
        session_by_profile.insert("down".to_owned(), 7_u64);
        let reports = profile_reports(&profiles, &session_by_profile);
        assert_eq!(reports[0].name, "down");
        assert_eq!(reports[0].carrier, "mhd");
        assert_eq!(reports[0].session_id, Some(7));
        assert_eq!(reports[1].name, "off");
        assert!(!reports[1].enabled);
        assert_eq!(reports[1].carrier, "tcp");
        assert_eq!(reports[1].session_id, None);

        let mut echo = configured("echo", "tcp", None);
        echo.profile = "down".to_owned();
        let mut off = configured("off-service", "tcp", None);
        off.profile = "off".to_owned();
        off.enabled = false;
        off.profile_enabled = false;
        let services = service_reports(&[echo, off], &[], &session_by_profile);
        assert_eq!(services[0].configured.session_id, Some(7));
        assert!(services[0].configured.profile_enabled);
        assert_eq!(services[1].configured.session_id, None);
        assert!(!services[1].configured.profile_enabled);
        assert_eq!(services[1].actual.state, "disabled");
    }

    #[test]
    fn a_configured_service_no_session_answers_for_is_disconnected() {
        let configured = vec![
            configured("db", "tcp", None),
            configured("web", "tcp", None),
        ];
        let observed = vec![snapshot("web", "active")];
        let reports = service_reports(&configured, &observed, &HashMap::new());
        assert_eq!(reports.len(), 2);
        assert_eq!(reports[0].name, "db");
        assert_eq!(reports[0].actual.state, "disconnected");
        assert_eq!(reports[1].name, "web");
        assert_eq!(reports[1].actual.state, "active");
    }

    #[test]
    fn a_disabled_service_is_listed_as_disabled() {
        let mut service = configured("off", "tcp", None);
        service.enabled = false;
        let reports = service_reports(&[service], &[], &HashMap::new());
        assert!(!reports[0].configured.enabled);
        assert!(
            reports[0].configured.profile_enabled,
            "the service's own switch is the one that is off"
        );
        assert_eq!(reports[0].actual.state, "disabled");
    }

    #[test]
    fn a_claim_shows_configured_and_live_lanes() {
        let configured = vec![configured("web", "transparent", Some(2))];
        let observed_service = ServiceSnapshot {
            name: "web".to_owned(),
            kind: "transparent",
            profile: "default".to_owned(),
            session: "server:2333".to_owned(),
            data_transport: "noise",
            remote_addr: "web:8443".to_owned(),
            local_addr: "web:8443".to_owned(),
            state: "active",
            error: None,
            local_failures: 0,
            last_local_error: None,
        };
        let services = service_reports(&configured, &[observed_service], &HashMap::new());
        assert!(
            services[0].configured.local_addr.is_none(),
            "a claim has no local backend to state"
        );
        let observed_claim = ClaimSnapshot {
            name: "web".to_owned(),
            endpoint: "web:8443".to_owned(),
            configured_lanes: Some(2),
            lanes: vec![LaneStatus {
                slot: 0,
                flows: 3,
                handover: false,
            }],
        };
        let claims = claim_reports(&configured, &services, &[observed_claim]);
        assert_eq!(claims.len(), 1);
        assert_eq!(claims[0].configured.lanes, 2);
        assert_eq!(claims[0].actual.lanes_live, 1);
        assert_eq!(claims[0].actual.flows, 3);
        assert_eq!(claims[0].actual.state, "active");

        let missing = claim_reports(&configured, &[], &[]);
        assert_eq!(missing[0].actual.state, "disconnected");
        assert_eq!(missing[0].actual.lanes_live, 0);
        assert_eq!(missing[0].configured.lanes, 2);
    }

    /// One service report for the summary test: `enabled` decides the two
    /// switch fields and whether a session is joined; `error` is the refusal
    /// sentence a rejected service carries.
    fn report(
        name: &str,
        state: &'static str,
        enabled: bool,
        error: Option<&str>,
    ) -> ServiceReport {
        ServiceReport {
            name: name.to_owned(),
            configured: ServiceConfigured {
                kind: "tcp",
                enabled,
                profile_enabled: enabled,
                profile: "default".to_owned(),
                session: "server:2333".to_owned(),
                session_id: enabled.then_some(0),
                data_transport: "noise",
                remote_addr: format!("{name}:8443"),
                local_addr: Some(format!("{name}:8443")),
            },
            actual: ServiceActual {
                state,
                error: error.map(str::to_owned),
                local_failures: 0,
                last_local_error: None,
            },
        }
    }

    /// One claim report for the summary test.
    fn claim_report(
        name: &str,
        state: &'static str,
        configured: u16,
        lanes_live: usize,
        flows: usize,
    ) -> ClaimReport {
        ClaimReport {
            name: name.to_owned(),
            endpoint: format!("{name}:8443"),
            configured: ClaimConfigured { lanes: configured },
            actual: ClaimActual {
                state,
                lanes_live,
                flows,
                lanes: Vec::new(),
            },
        }
    }

    #[test]
    fn the_summary_counts_down_services_and_pool_utilization() {
        let services = vec![
            report("up", "active", true, None),
            report("down", "disconnected", true, None),
            report("off", "disabled", false, None),
            report("pending", "registering", true, None),
            report(
                "refused",
                "rejected",
                true,
                Some("Port 8443 is already in use"),
            ),
        ];
        let claims = vec![
            claim_report("claim", "active", 2, 1, 4),
            claim_report("off-claim", "disabled", 2, 0, 0),
        ];
        let pools = vec![PoolReport {
            key: "session:server:2333".to_owned(),
            configured: PoolConfigured { size: 4 },
            actual: PoolActual {
                session_up: true,
                size: 3,
                streams: 5,
                pending: 1,
                idle_tunnels: 1,
                busiest_streams: 3,
                accepting_tunnels: 2,
                grows: 2,
                shrinks: 1,
                handover: None,
                tunnels: Vec::new(),
            },
        }];
        let sessions = vec![SessionReport {
            id: 0,
            endpoint: "server:2333".to_owned(),
            profiles: vec!["default".to_owned()],
            connected: true,
            state: "connected",
            failures: 0,
            last_error: None,
            retry_in_ms: None,
            services: 2,
            pools: 1,
        }];
        let summary = summarize(&services, &claims, &pools, &sessions);
        assert_eq!(summary.services.configured, 5);
        assert_eq!(summary.services.active, 1);
        assert_eq!(summary.services.down, 4);
        assert_eq!(summary.services.disabled, 1);
        assert_eq!(summary.services.registering, 1);
        assert_eq!(summary.services.rejected, 1);
        assert_eq!(summary.services.disconnected, 1);
        assert_eq!(summary.claims.configured, 2);
        assert_eq!(summary.claims.active, 1);
        assert_eq!(summary.claims.down, 1);
        assert_eq!(summary.claims.disabled, 1);
        assert_eq!(summary.claims.lanes_configured, 4);
        assert_eq!(summary.claims.lanes_live, 1);
        assert_eq!(summary.pools.live, 1);
        assert_eq!(summary.pools.tunnels_configured, 4);
        assert_eq!(summary.pools.tunnels_live, 3);
        assert_eq!(summary.pools.streams, 5);
        assert_eq!(summary.sessions.configured, 1);
        assert_eq!(summary.sessions.connected, 1);
    }

    #[test]
    fn a_pool_whose_session_is_gone_is_not_live() {
        let pools = vec![PoolReport {
            key: "session:server:2333".to_owned(),
            configured: PoolConfigured { size: 4 },
            actual: PoolActual {
                session_up: false,
                size: 0,
                streams: 0,
                pending: 0,
                idle_tunnels: 0,
                busiest_streams: 0,
                accepting_tunnels: 0,
                grows: 1,
                shrinks: 0,
                handover: None,
                tunnels: Vec::new(),
            },
        }];
        let summary = summarize(&[], &[], &pools, &[]);
        assert_eq!(summary.pools.live, 0);
        assert_eq!(summary.pools.tunnels_configured, 4);
        assert_eq!(summary.pools.tunnels_live, 0);
        assert_eq!(summary.pools.streams, 0);
    }

    /// A service's local-backend failures are counted and the latest sentence
    /// is kept, so a dead backend that the visitor sees as an empty reply is
    /// readable in `/status` while the service still says `active`.
    #[test]
    fn a_service_health_counts_failures_and_keeps_the_last_error() {
        let health = ServiceHealth::new();
        assert_eq!(health.snapshot().failures, 0);
        assert!(health.snapshot().last_error.is_none());

        health.note_failure("Failed to connect to 127.0.0.1:8080: Connection refused");
        health.note_failure("Failed to connect to 127.0.0.1:8080: Connection refused");
        let observed_health = health.snapshot();
        assert_eq!(observed_health.failures, 2);
        assert_eq!(
            observed_health.last_error.as_deref(),
            Some("Failed to connect to 127.0.0.1:8080: Connection refused")
        );

        let mut observed = snapshot("echo", "active");
        observed.local_failures = observed_health.failures;
        observed.last_local_error = observed_health.last_error;
        let reports = service_reports(
            &[configured("echo", "tcp", None)],
            &[observed],
            &HashMap::new(),
        );
        let actual = &reports[0].actual;
        assert_eq!(actual.state, "active", "registration state is unchanged");
        assert_eq!(actual.local_failures, 2);
        assert_eq!(
            actual.last_local_error.as_deref(),
            Some("Failed to connect to 127.0.0.1:8080: Connection refused")
        );
    }

    /// Every response carries the CORS origin header — the `401` and the `405`
    /// included — the preflight names the methods and header a browser may
    /// send, and a `204` carries no content headers.
    #[test]
    fn response_headers_cover_preflight_and_refusals() {
        let report = response_head(200, 42, "");
        assert!(report.starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(report.contains("Content-Type: application/json\r\n"));
        assert!(report.contains("Content-Length: 42\r\n"));
        assert!(report.contains("Access-Control-Allow-Origin: *\r\n"));
        assert!(report.contains("Cache-Control: no-store\r\n"));
        assert!(report.contains("X-Content-Type-Options: nosniff\r\n"));

        let unauthorized = response_head(
            401,
            0,
            "WWW-Authenticate: Bearer realm=\"molehill status\"\r\n",
        );
        assert!(unauthorized.starts_with("HTTP/1.1 401 Unauthorized\r\n"));
        assert!(unauthorized.contains("WWW-Authenticate: Bearer"));
        assert!(
            unauthorized.contains("Access-Control-Allow-Origin: *\r\n"),
            "a panel must be able to read the refusal: {unauthorized}"
        );

        let refused = response_head(405, 0, ALLOW_HEADER);
        assert!(refused.starts_with("HTTP/1.1 405 Method Not Allowed\r\n"));
        assert!(refused.contains("Allow: GET, HEAD, OPTIONS\r\n"));
        assert!(refused.contains("Access-Control-Allow-Origin: *\r\n"));

        let preflight = response_head(204, 0, PREFLIGHT_HEADERS);
        assert!(preflight.starts_with("HTTP/1.1 204 No Content\r\n"));
        assert!(preflight.contains("Access-Control-Allow-Methods: GET, HEAD, OPTIONS\r\n"));
        assert!(preflight.contains("Access-Control-Allow-Headers: Authorization\r\n"));
        assert!(preflight.contains("Access-Control-Max-Age: 600\r\n"));
        assert!(preflight.contains("Access-Control-Allow-Origin: *\r\n"));
        assert!(
            !preflight.contains("\r\nContent-Length:") && !preflight.contains("\r\nContent-Type:"),
            "a 204 has no body, so no content headers: {preflight}"
        );
    }
}
