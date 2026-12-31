//! yamux-based data channel multiplexing (`multiplex` feature).
//!
//! One extra physical connection ("tunnel") is dialed by the client right
//! after its registration succeeds. Both ends upgrade it to a yamux session;
//! afterwards every forwarded data channel is a cheap stream instead of a
//! full TCP + crypto handshake:
//!
//! ```text
//! client                          server
//!   │ DataChannelTunnelHello(nonce) ►   validated like a plain data channel
//!   │ ◄────────── Ack::Ok ──────────
//!   ╞══ yamux session (Mode::Client / Mode::Server) ══╗
//!   │ ── open_stream ──►  stream accepted ────────────┤ … pooled/paired
//! ```
//!
//! The decision belongs to the client alone (`[client].mux`): the server
//! adapts per connection based on which hello variant arrives, so mixed
//! deployments work without any coordination.

use std::future::poll_fn;
use std::pin::Pin;
use std::task::Poll;

use crate::mux::{Config, Connection, Mode};
use crate::transport::carrier::Carrier;
use tokio::sync::{mpsc, oneshot};
use tracing::{debug, info};

/// A multiplexed stream adapted to tokio's IO traits.
pub type MuxStream = crate::mux::Stream;

/// One carrier stream, whichever carrier produced it.
///
/// The pool places streams and charges them to a lane; what a stream *is* —
/// a yamux stream over TCP, or the datagram carrier's own — is the lane's
/// business. Boxing is what keeps that sentence true in the type system.
pub(crate) trait CarrierIo:
    tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static
{
}

impl<T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static> CarrierIo for T {}

pub(crate) type CarrierStream = Box<dyn CarrierIo>;

/// A boxed stream takes owned writes through the borrowed path.
///
/// The owned-write trait carries an associated constant, so a trait object
/// cannot implement it; the box can, by delegating. The cost is one copy per
/// record at the boundary above, which is the price of a carrier-neutral stream
/// until the carrier implements the owned path on its own type.
impl crate::common::owned_write::AsyncWriteOwned for CarrierStream {
    fn poll_write_owned(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: bytes::Bytes,
    ) -> std::task::Poll<std::io::Result<usize>> {
        let inner: &mut dyn CarrierIo = self.get_mut().as_mut();
        std::pin::Pin::new(inner).poll_write(cx, &buf)
    }
}

/// Why a lane refused to open a stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LaneError {
    /// The lane is gone; the pool repairs it.
    Closed,
    /// The lane is at its stream ceiling right now.
    Busy,
}

impl From<crate::mux::ConnectionError> for LaneError {
    fn from(error: crate::mux::ConnectionError) -> Self {
        match error {
            crate::mux::ConnectionError::TooManyStreams => Self::Busy,
            _ => Self::Closed,
        }
    }
}

impl std::fmt::Display for LaneError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Closed => f.write_str("the lane is gone"),
            Self::Busy => f.write_str("the lane is at its stream ceiling"),
        }
    }
}

/// Announce a freshly opened outbound stream, then deliver it to the caller.
///
/// rust-yamux opens outbound streams lazily: the SYN flag is piggybacked on
/// the first outbound frame, and a read-only consumer never produces one.
/// Our data-channel protocol is server-speaks-first (`StartForward*`), so a
/// freshly pooled stream starts by reading — without this zero-length write
/// it would never be announced to the server and both ends would wait for
/// each other forever.
///
/// This is a *future* rather than an await inside the driver loop: the
/// driver polls it alongside the connection state machine, so a
/// backpressured socket completes the announcement whenever it becomes
/// writable without ever stalling the tunnel's inbound processing.
struct SynAnnounce {
    stream: Option<MuxStream>,
    reply: Option<oneshot::Sender<Result<MuxStream, crate::mux::ConnectionError>>>,
}

impl std::future::Future for SynAnnounce {
    type Output = ();

    fn poll(self: std::pin::Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> Poll<()> {
        let this = self.get_mut();
        // Take the stream out; when it is already gone the announcement was
        // delivered, so stay total for a misused second poll.
        let Some(mut stream) = this.stream.take() else {
            return Poll::Ready(());
        };
        match tokio::io::AsyncWrite::poll_write(Pin::new(&mut stream), cx, &[]) {
            Poll::Ready(Ok(_)) => {
                if let Some(reply) = this.reply.take() {
                    let _ = reply.send(Ok(stream));
                }
                Poll::Ready(())
            }
            Poll::Ready(Err(e)) => {
                debug!(error = %e, "Failed to announce outbound multiplexed stream");
                if let Some(reply) = this.reply.take() {
                    let _ = reply.send(Err(crate::mux::ConnectionError::Closed));
                }
                Poll::Ready(())
            }
            Poll::Pending => {
                // Park the stream again for the next poll.
                this.stream = Some(stream);
                Poll::Pending
            }
        }
    }
}

/// Build the session configuration for every tunnel: a 32 MiB total
/// receive window (bounded loss backlog — yamux's own 1 GiB default
/// accumulates without bound under loss) with 64 streams, each guaranteed
/// the 256 KiB default credit, leaving 16 MiB for the auto-tuner.
///
/// The two values are coupled by an upstream invariant (`window >=
/// streams * 256 KiB` asserted on every setter), so they are fixed internal
/// constants rather than config knobs: tuning them independently measured
/// 30x regressions (streams that swallow the window pin every stream at
/// 256 KiB) and 30-65% throughput drops on delayed links (windows too
/// small for the auto-tuner). The frame split size stays at yamux's
/// 16 KiB default: larger frames (64 KiB) measured faster on loopback but
/// 30-60% slower under round-trip delay.
pub(crate) fn mux_config() -> Config {
    use crate::common::constants::{DEFAULT_MUX_MAX_STREAMS, DEFAULT_MUX_RECEIVE_WINDOW};

    let mut config = Config::default();
    // Setter order keeps the upstream assertion (`window >= 256 KiB *
    // streams`) satisfied at every step: lower the stream count under the
    // default 1 GiB window first, then bound the window under the final
    // stream count.
    config.set_max_num_streams(DEFAULT_MUX_MAX_STREAMS);
    config.set_max_connection_receive_window(Some(DEFAULT_MUX_RECEIVE_WINDOW));
    config
}

/// Periodically log the framing counters when `MOLEHILL_MUX_STATS=1`.
///
/// A diagnostic facility for attributing cost to the framing path: the
/// lines carry cumulative frame counts, so a reader that knows the window
/// (or takes the first and last line of a run) gets frames/s, and beside
/// the measured CPU that becomes CPU-per-frame. Off by default so normal
/// operation is silent.
fn spawn_framing_stats() {
    if std::env::var_os("MOLEHILL_MUX_STATS").is_none() {
        return;
    }
    tokio::spawn(async {
        let mut tick = tokio::time::interval(std::time::Duration::from_secs(1));
        // A missed tick is not worth catching up on: the counters are
        // cumulative, so a late line still reports the true totals.
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            let (written, read, bytes) = crate::mux::framing_stats();
            info!(
                written,
                read, bytes, "mux-stats: cumulative framing counters"
            );
        }
    });
}
/// The stream cap of one tunnel, from the same constant `mux_config` sets: the
/// placement ceiling derives from it to keep every tunnel strictly below the
/// cap, because a cap hit makes the vendored engine log an unguarded `error!`.
pub(crate) fn stream_cap() -> usize {
    crate::common::constants::DEFAULT_MUX_MAX_STREAMS
}

/// The next tunnel id: unique per process, so two pools' tunnels can never be
/// confused in the client's pin accounting.
pub(crate) fn next_tunnel_id() -> usize {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// Spawn the driver task for a server-mode session, forwarding every inbound
/// stream (i.e. every requested data channel) into `tx`.
pub async fn run_server_tunnel<I>(io: I, config: Config, tx: mpsc::Sender<MuxStream>)
where
    I: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    debug!("server tunnel driver started");
    spawn_framing_stats();
    let mut conn = Connection::new(io, config, Mode::Server);
    while let Some(result) = poll_fn(|cx| conn.poll_next_inbound(cx)).await {
        match result {
            Ok(stream) => {
                debug!("server tunnel accepted an inbound stream");
                if tx.send(stream).await.is_err() {
                    break;
                }
            }
            Err(_) => break,
        }
    }
}

// ---------------------------------------------------------------------------
// The pinned tunnel pool: bookkeeping, placement and repair.
// ---------------------------------------------------------------------------
use crate::transport::pool::{
    GrowReason, MIX_SETTLE, MixGate, Placement, ShrinkReason, TunnelLoad,
};

/// One tunnel's bookkeeping counters, shared by the pool's placement and
/// telemetry code.
///
/// All of them are atomics because placement reads them while it holds only a
/// shared borrow of the tunnel list: inserting an entry would otherwise need a
/// write lock on the hot path of every data channel.
#[derive(Debug, Default)]
pub(crate) struct TunnelCounters {
    /// Established streams. Incremented when an open completes, decremented
    /// when the caller drops the stream ([`StreamLease`]).
    streams: std::sync::atomic::AtomicUsize,
    /// How many of those streams belong to a service the pool has read as **bulk**.
    ///
    /// This is what isolates a conversational flow: placement sends one to a
    /// tunnel that no bulk stream occupies, so an interactive request is never
    /// queued behind a backup's bytes *on its own lane*. Measured both ways — an
    /// isolation keyed on the **carrier** cost the long-lived cell 2 → 18.5 ms and
    /// bought the capacity ramp 69 → 2 ms, because the carrier was only ever a
    /// proxy for what actually shares a tunnel (§4.509).
    bulk: std::sync::atomic::AtomicUsize,
    /// Opens requested but not yet completed on this tunnel.
    pending: std::sync::atomic::AtomicUsize,
    /// Stream slots returned since the last telemetry window, and how long they
    /// were held in total, and the longest single hold.
    ///
    /// A count alone cannot tell "the workload is wide" from "slots are held and
    /// never returned": the soak hit the ceiling at 224 slots and again at 448,
    /// which is a count that grows with the space given to it. These three say
    /// whether the slots that *do* come back were held for milliseconds or for
    /// minutes.
    held_count: std::sync::atomic::AtomicU64,
    held_nanos: std::sync::atomic::AtomicU64,
    held_max_nanos: std::sync::atomic::AtomicU64,
    /// Bytes delivered from this tunnel's streams to the forwarding code.
    ///
    /// Counted per IO poll by [`crate::core::client::ClientDataChannel::Mux`]
    /// through a relaxed add — the predecessor of this pair was a process-wide
    /// `Mutex<HashMap>` the *same* poll took, which serialized every
    /// multiplexed byte behind one lock for an opt-in diagnostic.
    delivered: std::sync::atomic::AtomicU64,
    /// Bytes the forwarding code handed to this tunnel's streams.
    written: std::sync::atomic::AtomicU64,
    /// The mhd session's own ARQ counters, when this tunnel rides mhd (see
    /// [`crate::transport::health::SessionHealth`]): the retransmit share of the pair is
    /// the per-tunnel signal a carrier policy judges. `None` on a TCP tunnel
    /// — the kernel's TCP has no userspace retransmit counter to offer, which
    /// is also why the carrier rule is one-sided by construction.
    health: Option<std::sync::Arc<crate::transport::health::SessionHealth>>,
    /// What the **peer's** session for this tunnel has emitted and re-sent, as
    /// the peer reports it (`ControlChannelCmd::TunnelHealth`).
    ///
    /// One session has an engine at each end, so a tunnel's real ARQ share is
    /// both ends' counters together: a path that polices UDP destroys the
    /// *sender's* datagrams, and on a downstream workload that sender is the
    /// peer — measured at 22.9 % re-sent there against 0.04 % here. Each report
    /// is a **delta** since the peer's previous one, so a report that overtook
    /// a newer one in flight still counts.
    peer: std::sync::Mutex<PeerHealth>,
}

/// The peer's totals for one tunnel, as its reports added up, or nothing until
/// the first one arrives.
#[derive(Debug, Default, Clone, Copy)]
struct PeerHealth {
    counters: Option<(u64, u64)>,
    /// Bytes the peer's application *handed* this tunnel, cumulative. The
    /// delivery ratio's numerator is this end's received bytes and its
    /// denominator is this, so the pair says what fraction of what was offered
    /// actually arrived — the distinction the ARQ share could not make.
    handed: u64,
}

impl TunnelCounters {
    /// The tunnel's counters, with the mhd session's health when it rides mhd.
    fn with_health(
        health: Option<std::sync::Arc<crate::transport::health::SessionHealth>>,
    ) -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self {
            streams: std::sync::atomic::AtomicUsize::new(0),
            bulk: std::sync::atomic::AtomicUsize::new(0),
            pending: std::sync::atomic::AtomicUsize::new(0),
            held_count: std::sync::atomic::AtomicU64::new(0),
            held_nanos: std::sync::atomic::AtomicU64::new(0),
            held_max_nanos: std::sync::atomic::AtomicU64::new(0),
            delivered: std::sync::atomic::AtomicU64::new(0),
            written: std::sync::atomic::AtomicU64::new(0),
            health,
            peer: std::sync::Mutex::new(PeerHealth::default()),
        })
    }

    /// The counters a lane that is not a yamux session owns.
    ///
    /// Same bookkeeping, built by the carrier rather than by the yamux driver:
    /// the pool charges streams and bytes to a lane whoever produced them.
    pub(crate) fn for_lane_with(
        health: Option<std::sync::Arc<crate::transport::health::SessionHealth>>,
    ) -> std::sync::Arc<Self> {
        Self::with_health(health)
    }

    /// Bytes this end delivered off the tunnel to the forwarding code.
    pub(crate) fn received(&self) -> u64 {
        self.delivered.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Bytes the peer's application has handed this tunnel, as it reports them.
    pub(crate) fn peer_handed(&self) -> u64 {
        self.peer.lock().map_or(0, |peer| peer.handed)
    }

    /// The tunnel's ARQ counters **from both ends**, summed: what this end's
    /// session emitted and re-sent, plus what the peer reports for the same
    /// session. `None` on a TCP tunnel (no userspace ARQ at all).
    ///
    /// Summing is what makes the signal direction-independent, which is the
    /// whole point of the peer's report: one session carries both directions,
    /// and the loss that matters may be entirely on the other one.
    pub(crate) fn health_counts(&self) -> Option<(u64, u64)> {
        let local = self.health.as_ref()?.counts();
        let peer = self
            .peer
            .lock()
            .map_or_default(|peer| peer.counters)
            .unwrap_or((0, 0));
        Some((
            local.0.saturating_add(peer.0),
            local.1.saturating_add(peer.1),
        ))
    }

    /// The peer's own ARQ counters for this tunnel: what its session emitted and
    /// re-sent, as it reported them.
    ///
    /// Separate from [`Self::health_counts`] because the two legs are not the same
    /// measurement: on a downstream workload this end emits almost nothing (ACKs),
    /// and a share computed from the sum is then dominated by whichever leg has
    /// volume. Measured on `loss1`: the client's own tunnels had emitted under a
    /// megabyte when the move was offered, so a gate that required that volume
    /// read `None` and stayed inert while the peer had carried gigabytes.
    pub(crate) fn peer_health_counts(&self) -> Option<(u64, u64)> {
        self.peer.lock().map_or_default(|peer| peer.counters)
    }

    /// Add the peer's report for this tunnel to this end's totals.
    ///
    /// The three numbers are **deltas** since the peer's previous report: the
    /// frame's fields are 32 bits wide, and a cumulative byte count saturates
    /// them in seconds on a busy lane (4 GiB at 1 Gbit/s is 34 s), after which
    /// every window reads zero and a rule that divides by them goes blind. Added
    /// to 64-bit totals, a report that arrives out of order still counts, which
    /// is why the frame's sequence is not consulted.
    pub(crate) fn note_peer_health(&self, counters: (u64, u64), handed: u64, _seq: u8) {
        let Ok(mut peer) = self.peer.lock() else {
            return;
        };
        let (out, resent) = peer.counters.unwrap_or((0, 0));
        peer.counters = Some((
            out.saturating_add(counters.0),
            resent.saturating_add(counters.1),
        ));
        peer.handed = peer.handed.saturating_add(handed);
    }

    fn load(&self) -> TunnelLoad {
        use std::sync::atomic::Ordering;
        TunnelLoad {
            streams: self.streams.load(Ordering::Relaxed),
            pending: self.pending.load(Ordering::Relaxed),
            // The client's pin count lives in the `PinRegistry` (keyed by
            // tunnel id, not by index); placement does not read it.
            pinned: 0,
        }
    }

    /// Charge one open to this tunnel before it is awaited.
    fn reserve(&self) {
        use std::sync::atomic::Ordering;
        self.pending.fetch_add(1, Ordering::Relaxed);
    }

    /// One bulk-class stream now lives on this tunnel (`delta` is +1 or -1).
    fn note_bulk(&self, delta: isize) {
        use std::sync::atomic::Ordering;
        if delta >= 0 {
            self.bulk.fetch_add(delta.unsigned_abs(), Ordering::Relaxed);
        } else {
            self.bulk.fetch_sub(delta.unsigned_abs(), Ordering::Relaxed);
        }
    }

    /// How many bulk-class streams this tunnel holds — what a conversational
    /// open avoids.
    fn bulk_streams(&self) -> usize {
        self.bulk.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// The open failed or was abandoned: the reservation comes back.
    fn release(&self) {
        use std::sync::atomic::Ordering;
        self.pending.fetch_sub(1, Ordering::Relaxed);
    }

    /// Record one slot's whole life, from the open that charged it to the drop
    /// that returned it.
    fn note_held(&self, held: std::time::Duration) {
        use std::sync::atomic::Ordering;
        let nanos = u64::try_from(held.as_nanos()).unwrap_or(u64::MAX);
        self.held_count.fetch_add(1, Ordering::Relaxed);
        self.held_nanos.fetch_add(nanos, Ordering::Relaxed);
        self.held_max_nanos.fetch_max(nanos, Ordering::Relaxed);
    }

    /// Take the window's held-time readings: `(count, mean ms, max ms)`.
    /// The same three readings **without clearing them**, for a line that repeats.
    fn held_peek(&self) -> (u64, f64, f64) {
        use std::sync::atomic::Ordering;
        let count = self.held_count.load(Ordering::Relaxed);
        let nanos = self.held_nanos.load(Ordering::Relaxed);
        let max = self.held_max_nanos.load(Ordering::Relaxed);
        #[expect(
            clippy::cast_precision_loss,
            reason = "nanosecond counts over a second of window are far below 2^53"
        )]
        let mean_ms = if count == 0 {
            0.0
        } else {
            (nanos as f64 / count as f64) / 1e6
        };
        #[expect(
            clippy::cast_precision_loss,
            reason = "the same bound applies: a hold of hours is still below 2^53 nanoseconds"
        )]
        let max_ms = max as f64 / 1e6;
        (count, mean_ms, max_ms)
    }

    fn take_held(&self) -> (u64, f64, f64) {
        use std::sync::atomic::Ordering;
        let count = self.held_count.swap(0, Ordering::Relaxed);
        let nanos = self.held_nanos.swap(0, Ordering::Relaxed);
        let max = self.held_max_nanos.swap(0, Ordering::Relaxed);
        #[expect(
            clippy::cast_precision_loss,
            reason = "nanosecond counts over a second of window are far below 2^53"
        )]
        let mean_ms = if count == 0 {
            0.0
        } else {
            (nanos as f64 / count as f64) / 1e6
        };
        #[expect(
            clippy::cast_precision_loss,
            reason = "the same bound applies: a hold of hours is still below 2^53 nanoseconds"
        )]
        let max_ms = max as f64 / 1e6;
        (count, mean_ms, max_ms)
    }

    /// The open completed: the reservation becomes a live stream.
    fn charge(&self) {
        use std::sync::atomic::Ordering;
        self.streams.fetch_add(1, Ordering::Relaxed);
        self.pending.fetch_sub(1, Ordering::Relaxed);
    }

    /// Record what one IO poll moved across this tunnel (see the field docs).
    fn count_bytes(&self, delivered: u64, written: u64) {
        use std::sync::atomic::Ordering;
        self.delivered.fetch_add(delivered, Ordering::Relaxed);
        self.written.fetch_add(written, Ordering::Relaxed);
    }

    /// The cumulative `(delivered, written)` pair, for the tunnel-stats line
    /// and the pool snapshot's per-tunnel window.
    fn bytes(&self) -> (u64, u64) {
        use std::sync::atomic::Ordering;
        (
            self.delivered.load(Ordering::Relaxed),
            self.written.load(Ordering::Relaxed),
        )
    }
}

/// One opened stream, charged to its tunnel for exactly as long as it lives.
///
/// `ClientTunnel::open_stream` hands the raw stream back already charged;
/// wrapping it keeps the charge exact, because the stream is a `Drop` point no
/// matter which task ends up holding it (a forwarded visitor, a stripe group,
/// a pre-opened channel). A tunnel's stream count can therefore never leak past
/// the stream's life, which is what the placement ceiling reads.
///
/// The lease *is* the stream the client's forwarding code carries (it
/// implements both IO traits), so the charge lives exactly as long as the data
/// channel does.
pub(crate) struct StreamLease {
    /// A process-wide number, so one lease's life can be followed from open to drop:
    /// counting opens against drops says how many are outstanding, and the number
    /// says **which** (§4.485).
    id: u64,
    stream: CarrierStream,
    /// When the slot was charged, so its whole life can be recorded on drop.
    charged_at: std::time::Instant,
    /// The id of the tunnel this stream is charged to (unique per process).
    tunnel_id: usize,
    counters: std::sync::Arc<TunnelCounters>,
    /// Whether this channel's service is **bulk**, so its drop returns the lane's
    /// bulk count as well as its stream count.
    bulk: bool,
    /// The service this channel carries.
    ///
    /// The pool's carrier policy reads a service's traffic class from what its
    /// channels carried (see [`crate::transport::pool::TrafficProfile`]), and a
    /// channel is the only place that traffic is visible — so the lease carries
    /// the key and reports the two observations a channel can make: it crossed
    /// [`crate::transport::pool::BULK_BYTES`], or it ended below
    /// [`crate::transport::pool::SMALL_BYTES`].
    service: Option<crate::protocol::ServiceId>,
    /// Bytes this channel has carried, both directions together.
    bytes: std::sync::atomic::AtomicU64,
    /// The next byte count at which this channel reports another megabyte.
    ///
    /// Per megabyte rather than per channel: a bulk service's channel is one
    /// long transfer, so a rule that waited for it to *end* would learn nothing
    /// until the transfer it was supposed to place was already over.
    next_bulk_mark: std::sync::atomic::AtomicU64,
    /// The pool this stream came from, for the capacity wake-up: an open that
    /// found every tunnel at its ceiling is waiting for exactly this drop, and
    /// a weak reference cannot keep a dead pool alive.
    pool: std::sync::Weak<PoolShared>,
}

/// Stamp a lease: the stream, the slot it was charged to, and the service whose
/// traffic it will report.
///
/// One constructor for both arms of an open's fall-through — the reserved tunnel
/// and the next candidate — so a lease cannot be built with one field set and
/// another forgotten.
fn stamp_lease(
    service: Option<crate::protocol::ServiceId>,
    bulk: bool,
    charged_at: std::time::Instant,
    stream: CarrierStream,
    tunnel_id: usize,
    counters: std::sync::Arc<TunnelCounters>,
    pool: std::sync::Weak<PoolShared>,
) -> StreamLease {
    if bulk {
        counters.note_bulk(1);
    }
    StreamLease {
        bulk,
        id: StreamLease::next_id(),
        charged_at,
        stream,
        tunnel_id,
        counters,
        service,
        bytes: std::sync::atomic::AtomicU64::new(0),
        next_bulk_mark: std::sync::atomic::AtomicU64::new(crate::transport::pool::BULK_BYTES),
        pool,
    }
}

/// The next lease number.
static NEXT_LEASE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

impl StreamLease {
    /// Stamp a lease, once per stream.
    fn next_id() -> u64 {
        let id = NEXT_LEASE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if crate::transport::stats::enabled() {
            tracing::debug!(lease = id, "mhd lease opened");
        }
        id
    }

    /// The tunnel this stream is charged to (the pin accounting's key).
    pub(crate) fn tunnel_id(&self) -> usize {
        self.tunnel_id
    }

    /// Record what one IO poll moved across the stream's tunnel: the
    /// forwarding wrapper ([`crate::core::client::ClientDataChannel::Mux`])
    /// calls this instead of the global registry its predecessor kept — see
    /// [`TunnelCounters::count_bytes`].
    ///
    /// The same call is where a channel tells the pool what its service carries:
    /// the first megabyte is the observation that this service moves bulk, and
    /// it is reported once (`bulk_reported`), so a hundred-megabyte transfer
    /// costs the pool one lock and not a hundred.
    pub(crate) fn count_bytes(&self, delivered: u64, written: u64) {
        self.counters.count_bytes(delivered, written);
        let moved = delivered.saturating_add(written);
        if moved == 0 {
            return;
        }
        let total = self
            .bytes
            .fetch_add(moved, std::sync::atomic::Ordering::Relaxed)
            .saturating_add(moved);
        let mark = self
            .next_bulk_mark
            .load(std::sync::atomic::Ordering::Relaxed);
        // One report per megabyte, and at most one per call: a poll never moves
        // more than a copy buffer, so the exchange cannot lose a crossing and the
        // loop cannot run away.
        if total >= mark
            && self
                .next_bulk_mark
                .compare_exchange(
                    mark,
                    total.saturating_add(crate::transport::pool::BULK_BYTES),
                    std::sync::atomic::Ordering::Relaxed,
                    std::sync::atomic::Ordering::Relaxed,
                )
                .is_ok()
            && let (Some(pool), Some(service)) = (self.pool.upgrade(), self.service)
        {
            pool.note_observation(service, crate::transport::pool::Observation::Bulk);
        }
    }
}

impl Drop for StreamLease {
    fn drop(&mut self) {
        if crate::transport::stats::enabled() {
            tracing::debug!(
                lease = self.id,
                tunnel = self.tunnel_id,
                age_ms = u64::try_from(self.charged_at.elapsed().as_millis()).unwrap_or(u64::MAX),
                "mhd lease dropped"
            );
        }
        self.counters
            .streams
            .fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
        if self.bulk {
            self.counters.note_bulk(-1);
        }
        self.counters.note_held(self.charged_at.elapsed());
        if let Some(pool) = self.pool.upgrade() {
            // Client-only: the field feeds the rate rule, and a build without
            // the client side does not have one (`feature powerset` caught this
            // as an unconditional field access).
            #[cfg(feature = "client")]
            pool.done_streams
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            // **What a small channel proves.** A channel that never reached the
            // bulk mark and ended below the small mark is one exchange: it is the
            // evidence that this service is conversational, and it is the only
            // observation a request/response flow ever produces. A channel between
            // the two marks leaves none, which is the conservative answer for a
            // rule that only ever moves *new* channels.
            if self.bytes.load(std::sync::atomic::Ordering::Relaxed)
                < crate::transport::pool::SMALL_BYTES
                && let Some(service) = self.service
            {
                pool.note_observation(service, crate::transport::pool::Observation::Small);
            }
            // One stream of capacity came back. `notify_waiters` (not
            // `notify_one`) because every waiter re-reads the whole pool: the
            // wake-up is a hint that the state changed, not a hand-off of one
            // slot.
            pool.capacity_freed.notify_waiters();
        }
    }
}

impl tokio::io::AsyncRead for StreamLease {
    fn poll_read(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        let this = self.get_mut();
        std::pin::Pin::new(&mut this.stream).poll_read(cx, buf)
    }
}

impl tokio::io::AsyncWrite for StreamLease {
    fn poll_write(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        let this = self.get_mut();
        std::pin::Pin::new(&mut this.stream).poll_write(cx, buf)
    }

    fn poll_flush(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        let this = self.get_mut();
        std::pin::Pin::new(&mut this.stream).poll_flush(cx)
    }

    fn poll_shutdown(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        let this = self.get_mut();
        std::pin::Pin::new(&mut this.stream).poll_shutdown(cx)
    }
}

/// One pool timeline entry: a size change and the reason for it.
#[derive(Debug, Clone, Copy)]
struct PoolEvent {
    /// `true` for a repair, `false` for a death.
    grow: bool,
    /// `GrowReason::as_str` / `ShrinkReason::as_str`.
    reason: &'static str,
    from: usize,
    to: usize,
}

/// A snapshot of one live pool: the `MOLEHILL_POOL_STATS` line's content, and
/// what the integration suite asserts on.
#[derive(Debug, Clone)]
pub struct PoolSnapshot {
    /// The pool's key in its session:
    /// `session:<data endpoint>:<data transport>`.
    pub key: String,
    /// Stream slots returned since the last read, their mean and worst lifetime
    /// in milliseconds.
    ///
    /// The count alone cannot separate "the workload is wide" from "slots are
    /// held and not returned" — the soak hit its ceiling at 224 slots and again
    /// at 448, which is a count that grows with the space given to it. These say
    /// how long the slots that *do* come back were held.
    pub held: (u64, f64, f64),
    /// `Carrier::as_str`.
    pub carrier: &'static str,
    /// The number of live tunnels.
    pub size: usize,
    /// How many tunnels the pool establishes (the server profile's `tunnels`).
    /// A pool at this size is complete; one below it is repairing.
    pub count: usize,
    /// Cumulative establishments since the pool was created.
    pub grows: u64,
    /// Cumulative removals since the pool was created: dead tunnels and
    /// completed carrier handovers. Dead entries are repaired; handovers retire
    /// and replace exactly one old-carrier tunnel.
    pub shrinks: u64,
    /// Per-tunnel `(streams, pending, pinned, carrier)`, in pool order.
    pub tunnels: Vec<(usize, usize, usize, Carrier)>,
    /// Per-tunnel cumulative `(delivered, written)` bytes, in the same order as
    /// [`PoolSnapshot::tunnels`]: the `MOLEHILL_TUNNEL_STATS` line's source and
    /// the windowed per-tunnel evidence a carrier policy differences.
    pub bytes: Vec<(u64, u64)>,
    /// Per-tunnel mhd ARQ health, cumulative `(datagrams_out, retransmits)`,
    /// in the same order — `None` where the tunnel does not ride mhd (a TCP
    /// tunnel's retransmit state stays in the kernel). The carrier rule's
    /// degradation signal: a healthy session re-sends ~nothing, a carrier
    /// losing its traffic re-sends segments by the thousands (S1, round 37).
    pub mhd_health: Vec<Option<(u64, u64)>>,
    /// Whether each entry in `tunnels` accepts new streams.
    pub draining: Vec<bool>,
    /// Active handover as `(old tunnel id, target carrier, phase)`.
    pub handover: Option<(usize, Carrier, &'static str)>,
}

impl PoolSnapshot {
    /// Established streams anywhere in the pool.
    #[must_use]
    pub fn streams(&self) -> usize {
        self.tunnels.iter().map(|(s, _, _, _)| *s).sum()
    }

    /// The pool's pinned peers, summed over its tunnels.
    #[must_use]
    pub fn pinned(&self) -> usize {
        self.tunnels.iter().map(|(_, _, p, _)| *p).sum()
    }
}

/// The established tunnels of one pool plus the placement bookkeeping.
struct PoolState {
    /// The live tunnels, in pool order. An index is stable between removals
    /// and names the tunnel in the telemetry.
    entries: Vec<PoolEntry>,
    /// Round-robin cursor: the tie-break of the least-loaded rule.
    next_cursor: usize,
    /// The count this pool establishes and keeps. `entries.len() < count` means
    /// a tunnel is missing and the repair tick will dial one; nothing else moves
    /// this number.
    count: usize,
    /// At most one tunnel is drained for a carrier move at a time.
    handover: Option<PoolHandover>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TunnelPhase {
    Serving,
    Draining,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HandoverPhase {
    Draining,
    Dialing,
}

struct PoolHandover {
    tunnel_id: usize,
    target: Carrier,
    phase: HandoverPhase,
    /// When the current phase began: each phase has its own budget.
    phase_since: std::time::Instant,
}

/// What the pool needs from one carrier connection, whichever carrier it
/// rides.
///
/// The pool places streams, charges them to a lane and repairs what dies; it
/// must not care whether the lane is a yamux session over a byte stream or the
/// datagram carrier's own streams. Anything a carrier-specific handle can do
/// beyond this stays behind the implementation.
#[async_trait::async_trait]
pub(crate) trait PoolLane: Send + Sync {
    /// The lane's process-unique id: the pin-accounting key and the
    /// telemetry label.
    fn id(&self) -> usize;
    /// The lane's bookkeeping, as the pool and the status API read it.
    fn counters(&self) -> &std::sync::Arc<TunnelCounters>;
    /// Whether the driver is still running. The pool polls it: a lane whose
    /// connection died must leave the pool even if it still holds streams, or
    /// every later placement lands on a corpse.
    fn is_alive(&self) -> bool;
    /// Stop placing anything on this lane: its connection is gone.
    fn mark_dead(&self);
    /// Open one stream, charged to this lane.
    async fn open_stream(&self) -> Result<CarrierStream, LaneError>;
}

/// One live tunnel of a pool.
struct PoolEntry {
    /// The carrier this tunnel was established on. Per entry, not per pool: a
    /// repair may ride a different one than the tunnels around it, and the
    /// telemetry has to say what is true rather than what the pool was born as.
    carrier: Carrier,
    /// Draining entries keep established streams but receive no new opens.
    phase: TunnelPhase,
    tunnel: std::sync::Arc<dyn PoolLane>,
    /// Dropping this ends the driver; the pool holds it for the tunnel's whole
    /// life, so removal actually releases the connection.
    _shutdown: tokio::sync::watch::Sender<bool>,
}

/// Wrap a yamux-backed tunnel handle as the pool's carrier-neutral lane.
///
/// The pool stores `Arc<dyn PoolLane>` so a second carrier can hand it lanes of
/// its own without the pool knowing what either one is.
pub(crate) fn as_lane(tunnel: ClientTunnel) -> std::sync::Arc<dyn PoolLane> {
    std::sync::Arc::new(tunnel)
}

impl PoolEntry {
    fn load(&self) -> TunnelLoad {
        self.tunnel.counters().load()
    }
}

/// One reserved (not yet completed) open: the tunnel it is charged to and the
/// placement data S1 records for it.
struct Reservation {
    /// The tunnel's index in the pool.
    index: usize,
    /// The pool the reservation was taken from, handed to the lease it becomes
    /// (see [`StreamLease::pool`]).
    pool: std::sync::Weak<PoolShared>,
    placement: Placement,
    tunnel: std::sync::Arc<dyn PoolLane>,
}

/// What one pool needs to create a new tunnel: the dialer, plus the shutdown
/// sender of the driver it started.
pub type DialResult = Result<
    (
        std::sync::Arc<dyn PoolLane>,
        tokio::sync::watch::Sender<bool>,
    ),
    String,
>;

/// The pool's way to add a tunnel. `ClientTunnel`s carry no index; the pool
/// assigns one when it inserts the tunnel.
pub type Dialer = std::sync::Arc<
    dyn Fn(Carrier) -> std::pin::Pin<Box<dyn std::future::Future<Output = DialResult> + Send>>
        + Send
        + Sync,
>;

/// Which carrier the pool should establish **next**.
///
/// A function rather than a value: the answer changes while the pool lives (the
/// client's carrier choice falls back, and a quality decision can move it), and
/// a pool that captured one carrier at birth kept repairing into a path that had
/// stopped working — the defect this parameter exists to fix. The pool does not
/// learn *why* the answer changed, only what it is.
pub type PreferredCarrier = std::sync::Arc<dyn Fn() -> Carrier + Send + Sync>;

/// Why an open failed.
#[derive(Debug)]
pub(crate) enum OpenError {
    /// The pool has no tunnel at all (nothing established, no dialer).
    NoTunnel,
    /// Every candidate tunnel refused the stream.
    Refused(LaneError),
    /// Every tunnel is at [`crate::transport::pool::TUNNEL_STREAM_CEILING`] and
    /// the pool could not reach its count (its own `tunnels`, or the server's
    /// `max_tunnels` valve), or the carrier's dial failed.
    ///
    /// A typed refusal rather than a queued open: the engine's cap is *fatal*
    /// to a tunnel, so the pool refuses one visitor instead of risking every
    /// other visitor on that tunnel. The alternative — waiting for a stream to
    /// retire — is what the caller does first (`CAPACITY_WAIT`); this is what
    /// it reports when the wait ran out.
    AtCapacity,
}

impl std::fmt::Display for OpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoTunnel => write!(f, "the pool has no tunnel"),
            Self::Refused(e) => write!(f, "every tunnel refused the stream: {e}"),
            Self::AtCapacity => write!(
                f,
                "every tunnel is at its stream ceiling; this pool is at its configured tunnel \
                 count (`tunnels`)"
            ),
        }
    }
}

/// The pool's shared state: what placement, the maintenance tick and the
/// opt-in telemetry tasks read.
/// One health sample: every tunnel's cumulative counters, keyed by tunnel id, in
/// pool order — `(datagrams_out, retransmits, delivered, handed)`.
///
/// The first pair is this end's own ARQ (plus the peer's, summed) and the second
/// is the **delivery pair**: what this end received off the tunnel against what
/// the peer's application handed it. The rule judges on the second; the first is
/// kept because it is what the telemetry shows and what the misfire was measured
/// against.
#[cfg(feature = "client")]
type HealthSample = Vec<(usize, (u64, u64, u64, u64))>;

/// The carrier rule's probe state: one at a time, or the backoff after one.
///
/// A probe is a tunnel handed to the carrier the pool is *not* riding, so the
/// two carriers can be compared on the path they actually share — no local
/// threshold separates a policed carrier from a merely lossy one (measured:
/// the re-send share fires on both classes, the delivery ratio on neither,
/// because a reliable ARQ turns a policed path into throughput). The only way
/// to learn what the other carrier would do is to put a tunnel on it and
/// compare what the two carry.
#[cfg(feature = "client")]
#[derive(Default)]
struct ProbeState {
    /// The carrier a probe tunnel was handed to, and when: `None` when no
    /// probe is running. The probe's tunnel is whatever entry of the pool
    /// rides this carrier — there is exactly one while a probe runs, and the
    /// handover that created it is the pool's own mechanism.
    active: Option<(Carrier, std::time::Instant)>,
    /// No probe before this instant (`CARRIER_RULE_PROBE_BACKOFF` after one
    /// came back empty).
    backoff_until: Option<std::time::Instant>,
}

/// The last stable carrier mix and the candidate currently being measured.
struct MixSample {
    stable: Option<(usize, usize)>,
    candidate: Option<(usize, usize)>,
    since: std::time::Instant,
    sampled: bool,
    seen_mix: bool,
}

impl MixSample {
    fn new(now: std::time::Instant) -> Self {
        Self {
            stable: None,
            candidate: None,
            since: now,
            sampled: false,
            seen_mix: false,
        }
    }

    fn update(
        &mut self,
        raw: Option<(usize, usize)>,
        now: std::time::Instant,
    ) -> Option<(usize, usize)> {
        if !self.sampled || !self.seen_mix {
            self.stable = raw;
            self.candidate = raw;
            self.since = now;
            self.sampled = true;
            self.seen_mix |= raw.is_some();
            return raw;
        }
        if self.candidate != raw {
            self.candidate = raw;
            self.since = now;
        }
        if now.saturating_duration_since(self.since) >= MIX_SETTLE {
            self.stable = raw;
        }
        self.stable
    }
}

struct PoolShared {
    carrier: Carrier,
    started: std::time::Instant,
    /// The debounced carrier mix (see [`MIX_SETTLE`]).
    mix_sample: std::sync::Mutex<MixSample>,
    /// When a *successful* mix reshape may act (see [`MixGate`]): the target
    /// dwell and the reshape cooldown that keep ordinary mixed traffic from
    /// cycling the pool (issue #13). Failure repair never consults it.
    mix_gate: std::sync::Mutex<MixGate>,
    diagnostic_handover_fired: std::sync::atomic::AtomicBool,
    /// When this pool's diagnostic handover fires, read from the environment
    /// **at pool creation**: the switch is documented as "that many seconds
    /// after the pool starts", so each pool answers for itself. (A process
    /// wide read would let whichever pool was created first consume the value
    /// for every pool created after it — and a test binary that creates
    /// several pools would hand the hatch to the first one only.)
    hatch_at: Option<std::time::Duration>,

    /// The pool's key within its session:
    /// `session:<data endpoint>:<data transport>`.
    key: String,
    /// Streams per tunnel (`DEFAULT_MUX_MAX_STREAMS`): the engine cap the
    /// placement ceiling leaves headroom below.
    stream_cap: usize,
    /// When a repair attempt last failed: the pool stops dialing until
    /// `GROW_FAILURE_COOLDOWN` has passed, or a tunnel dies (D14).
    grow_failed_at: std::sync::Mutex<Option<std::time::Instant>>,
    /// Counters for the opt-in telemetry line.
    grows: std::sync::atomic::AtomicU64,
    shrinks: std::sync::atomic::AtomicU64,
    /// What each service of this session has carried, and the traffic class the
    /// pool reads from it.
    ///
    /// One map per pool, keyed by service, because that is the granularity the
    /// decision has: a session carries several services and the channels of one
    /// service are what share a workload. It lives on the shared half rather than
    /// with the entries so a channel's own drop can report into it — a lease holds
    /// a `Weak<PoolShared>` and nothing else.
    ///
    /// Empty until a channel ends or crosses a megabyte, and the placement rule
    /// answers "no evidence" the same way it answers "conversational", so an
    /// unclassified service is placed exactly as it was before this existed.
    profiles: std::sync::Mutex<
        std::collections::HashMap<
            crate::protocol::ServiceId,
            crate::transport::pool::TrafficProfile,
        >,
    >,
    /// The pool timeline, drained once per second by the telemetry task.
    events: std::sync::Mutex<Vec<PoolEvent>>,
    /// Set while the pool is establishing a tunnel, so two repair dials cannot
    /// overlap.
    resizing: std::sync::atomic::AtomicBool,
    /// Signalled when one repair attempt ends, worked or not. An open that
    /// found the pool empty waits on it for the tunnel the winner is dialing,
    /// instead of reserving against an empty pool.
    grown: tokio::sync::Notify,
    /// Signalled when a tunnel's stream count drops, so an open that found
    /// every tunnel at its ceiling can re-read the pool instead of failing
    /// while capacity is about to come back. Only ever waited on with a
    /// timeout (`CAPACITY_WAIT`).
    capacity_freed: tokio::sync::Notify,
    /// Dropped with the last real user of the pool: the maintenance and
    /// telemetry tasks hold only a `Weak` and exit on it.
    alive: std::sync::Arc<()>,
    /// Whether the pool has been shut down: its session ended, so it keeps no
    /// tunnels, refuses opens and repairs, and is no longer reported. A
    /// reconnect builds a new pool for the new session; a data-channel task or
    /// a keeper still holding a clone of the old one must not keep its tunnels
    /// (their streams, fds and repair dials) alive (HANDOFF §4, "reconnect
    /// leaves old tunnel pools alive").
    closed: std::sync::atomic::AtomicBool,
    /// The carrier rule's previous health sample (see `carrier_rule_step`):
    /// `None` until the first tick, and replaced every tick after. A window
    /// is this minus the previous — the same difference-two-snapshots shape
    /// the lane policy keeps.
    #[cfg(feature = "client")]
    health_sample: std::sync::Mutex<Option<HealthSample>>,
    /// How many consecutive ticks the carrier rule has held its verdict
    /// (see [`CARRIER_RULE_CONFIRM_TICKS`]).
    #[cfg(feature = "client")]
    rule_streak: std::sync::Mutex<u32>,
    /// The carrier rule's probe: which carrier a probe tunnel was handed to
    /// and when, or the backoff that follows one that came back empty.
    #[cfg(feature = "client")]
    probe: std::sync::Mutex<ProbeState>,
    /// Maintenance ticks since the pool started, so the rule can judge once per
    /// [`CARRIER_RULE_WINDOW_TICKS`] rather than once per tick.
    #[cfg(feature = "client")]
    rule_tick: std::sync::atomic::AtomicU32,
    /// The delivery guard's previous health sample: the default-on safety net
    /// for a tunnel that is *alive but delivering badly*. Its own state, not
    /// the carrier rule's: the two run independently (the carrier rule
    /// supersedes it when enabled, see [`TunnelPool::delivery_guard_step`]).
    #[cfg(feature = "client")]
    guard_sample: std::sync::Mutex<Option<HealthSample>>,
    /// Consecutive windows the delivery guard has judged a tunnel losing
    /// (see [`CARRIER_RULE_CONFIRM_TICKS`]).
    #[cfg(feature = "client")]
    guard_streak: std::sync::Mutex<u32>,
    /// Maintenance ticks since the pool started, so the guard judges once per
    /// [`CARRIER_RULE_WINDOW_TICKS`] rather than once per tick.
    #[cfg(feature = "client")]
    guard_tick: std::sync::atomic::AtomicU32,
    /// When the delivery guard last acted: at most one bounded action per
    /// `SWITCH_COOLDOWN`, so a carrier that stays bad is not handed over tunnel
    /// after tunnel once the endpoint's choice has already moved.
    #[cfg(feature = "client")]
    guard_acted_at: std::sync::Mutex<Option<std::time::Instant>>,
    /// When this pool's tunnels died **while carrying traffic**, for as long as
    /// they are judged ([`CARRIER_DEATH_WINDOW`]).
    #[cfg(feature = "client")]
    deaths: std::sync::Mutex<Vec<std::time::Instant>>,
    /// Whether the death rule runs for this pool
    /// ([`CARRIER_DEATH_RULE_ENV`], read at creation).
    #[cfg(feature = "client")]
    death_rule_enabled: bool,
    /// Whether the rate rule runs for this pool
    /// ([`CARRIER_RATE_RULE_ENV`], read at creation).
    #[cfg(feature = "client")]
    rate_rule_enabled: bool,
    /// The rate rule's own bookkeeping: how many streams the pool had finished
    /// at the last window, the window rates behind it, and the streak.
    #[cfg(feature = "client")]
    rate: std::sync::Mutex<RateState>,
    /// Maintenance ticks, so the rate is judged once per window rather than
    /// once per tick.
    #[cfg(feature = "client")]
    rate_tick: std::sync::atomic::AtomicU32,
    /// Streams this pool has finished, **cumulative and pool-level**.
    ///
    /// Not the sum of the tunnels' own counters: those are per tunnel, so a
    /// tunnel that dies and is replaced restarts at zero and the pool's total
    /// goes *backwards* — measured on the `udp_shaped` policer, where the rate
    /// rule read every window as zero on a path that was losing eight tunnels
    /// (`HANDOFF.md`, "the rate rule"). A pool-level counter cannot be reset by
    /// a repair.
    #[cfg(feature = "client")]
    done_streams: std::sync::atomic::AtomicU64,
    /// Whether this pool's carrier rule runs at all, read from the
    /// environment **at pool creation** (the hatch's pattern): a test builds
    /// the rule on without touching process state.
    #[cfg(feature = "client")]
    rule_enabled: bool,
    /// The data endpoint's carrier decision, when the pool's owner handed one
    /// over: the authority a rule's move goes through, so a handover respects
    /// the same switch cooldown every other switch does. `None` on pools
    /// built without one (tests) — those move on the rule's own word.
    #[cfg(feature = "client")]
    carrier_choice: Option<std::sync::Arc<crate::transport::carrier::CarrierChoice>>,
}

impl PoolShared {
    /// Record one size change for the telemetry timeline. Bounded: a pool
    /// that flaps cannot grow the buffer without bound.
    fn push_event(&self, event: PoolEvent) {
        const MAX_EVENTS: usize = 64;
        let mut events = self
            .events
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if events.len() == MAX_EVENTS {
            events.remove(0);
        }
        events.push(event);
    }

    /// Record what one channel proved about its service.
    ///
    /// Called from a channel's own byte counter and from its drop (see
    /// [`StreamLease`]), so it must stay cheap: one lock, one profile, and the
    /// profile's own arithmetic — which decides the class only when a window of
    /// [`crate::transport::pool::CLASS_WINDOW`] observations completes.
    fn note_observation(
        &self,
        service: crate::protocol::ServiceId,
        observation: crate::transport::pool::Observation,
    ) {
        let mut profiles = self
            .profiles
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let profile = profiles.entry(service).or_default();
        let before = profile.class();
        profile.observe(observation);
        let after = profile.class();
        drop(profiles);
        if before != after {
            // A class change is what moves a service's *new* channels to another
            // carrier, so an operator who watches a pool split needs to see why.
            // Once per change, and a change needs two agreeing windows of
            // evidence, so this cannot repeat.
            tracing::info!(
                pool = %self.key,
                service = ?service,
                from = before.as_str(),
                to = after.as_str(),
                "pool-stats: a service's traffic class changed"
            );
        }
    }

    /// The traffic class this session has earned for one service.
    ///
    /// `None` when the service has produced no evidence: a service nobody has
    /// watched is placed exactly as it was before the policy existed, which is
    /// what keeps this rule invisible on a deployment that carries one kind of
    /// traffic.
    fn class_of(
        &self,
        service: crate::protocol::ServiceId,
    ) -> crate::transport::pool::ServiceClass {
        self.profiles
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&service)
            .map_or(
                crate::transport::pool::ServiceClass::Conversational,
                crate::transport::pool::TrafficProfile::class,
            )
    }

    /// Record megabytes one connection carried as proof of the service's traffic.
    ///
    /// A service already read as bulk is left alone: the weights would only
    /// repeat what the class already says.
    fn note_proven_bulk(&self, service: crate::protocol::ServiceId, units: u64) {
        let mut profiles = self
            .profiles
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let profile = profiles.entry(service).or_default();
        if profile.class() == crate::transport::pool::ServiceClass::Bulk {
            return;
        }
        profile.record_proof(units);
        drop(profiles);
        tracing::info!(
            pool = %self.key,
            service = ?service,
            units,
            "pool-stats: one connection proved this service bulk"
        );
    }

    /// Whether any service this session has watched is **not** bulk.
    ///
    /// It is what makes the pool keep one tunnel free of bulk streams: a
    /// conversational open already prefers a tunnel no bulk stream occupies
    /// (`prefer_quiet`), and that is only worth anything if such a tunnel exists.
    /// Measured with the pool on the kernel carrier: every tunnel carried bulk,
    /// the placement line read `mean_spread=0` (the choice was degenerate), and
    /// the interactive tail was 8-13 ms p99 with a 67-80 ms maximum — one
    /// saturated TCP tunnel's queue in front of a small flow (`HANDOFF.md` §C).
    fn carries_conversational(&self) -> bool {
        self.profiles
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .values()
            .any(|profile| profile.class() != crate::transport::pool::ServiceClass::Bulk)
    }
}

/// The client's UDP pin accounting, shared by every hub of the pools a
/// session owns.
///
/// A peer is *pinned* to the data channel its route currently sends through,
/// which is a stream of one tunnel: `bind` maps a channel to that tunnel the
/// first time it carries a peer's traffic, and `update` moves the tunnel's
/// count up or down. The pool reads the counts through
/// [`TunnelPool::pinned_peers`], so a tunnel carrying a live UDP peer is never
/// shrunk (D30) — the client knows this locally, from its own route table, and
/// needs no reverse channel from the server.
#[derive(Debug, Default)]
pub struct PinRegistry {
    /// Channel id -> tunnel id, for the channels currently carrying peers.
    bound: std::sync::Mutex<std::collections::HashMap<u64, usize>>,
    /// How many channels a given tunnel currently carries.
    counts: std::sync::Mutex<std::collections::HashMap<usize, usize>>,
}

impl PinRegistry {
    /// A fresh, empty registry.
    #[must_use]
    pub fn new() -> PinRegistry {
        PinRegistry::default()
    }

    /// Record that channel `channel` is a stream of tunnel `tunnel`. Idempotent
    /// while the channel keeps its tunnel; a different tunnel re-binds it.
    pub(crate) fn bind(&self, channel: u64, tunnel: usize) {
        self.bound
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(channel, tunnel);
    }

    /// Forget a channel (its data channel ended).
    pub(crate) fn unbind(&self, channel: u64) {
        self.bound
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&channel);
    }

    /// Move one channel's pin up (`true`) or down (`false`).
    pub(crate) fn update(&self, channel: u64, pinned: bool) {
        let Some(tunnel) = self
            .bound
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&channel)
            .copied()
        else {
            return;
        };
        let mut counts = self
            .counts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let entry = counts.entry(tunnel).or_insert(0);
        if pinned {
            *entry = entry.saturating_add(1);
        } else {
            *entry = entry.saturating_sub(1);
        }
        if *entry == 0 {
            counts.remove(&tunnel);
        }
    }

    /// How many peers currently end on tunnel `tunnel`.
    #[must_use]
    pub fn pinned_on(&self, tunnel: usize) -> usize {
        self.counts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&tunnel)
            .copied()
            .unwrap_or(0)
    }

    fn counts(&self) -> std::collections::HashMap<usize, usize> {
        self.counts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

/// A pool of parallel client tunnels (arm 1 of the transport comparison:
/// N physical connections instead of one), pinned at its configured count.
///
/// `open_stream` picks the least-loaded tunnel (by `streams + pending`), with
/// the round-robin cursor as the tie-break; a tunnel whose driver died returns
/// `Closed` immediately and the placement falls through to the next candidate,
/// so only a pool where every tunnel is dead fails an open (the control
/// channel's heartbeat then triggers the usual full reconnect, which
/// re-establishes the tunnels).
///
/// `open_streams(n)` reserves all `n` before awaiting any, so a stripe group
/// of K lands on K distinct tunnels whenever the pool has K and shares them
/// when it has fewer (D24).
///
/// Clones share one state, so placement and repair see every service that uses
/// the pool — which is the whole point of a shared pool.
#[derive(Clone)]
pub struct TunnelPool {
    inner: std::sync::Arc<TunnelPoolInner>,
}

struct TunnelPoolInner {
    shared: std::sync::Arc<PoolShared>,
    state: parking_lot::Mutex<PoolState>,
    /// Creates a new tunnel for a repair. `None` on a pool built without one.
    dial: Option<Dialer>,
    /// The carrier a repair should establish now (see [`PreferredCarrier`]).
    preferred: PreferredCarrier,
    /// The client's UDP pin accounting: which peers end on which tunnel (D30).
    pins: std::sync::Arc<PinRegistry>,
}

impl TunnelPoolInner {
    /// The extra tunnel the mix may hold while it converges on the short
    /// carrier, if it is owed one.
    ///
    /// **Why a spare and not a drain.** A pinned pool dials its whole count
    /// before any service has carried a byte, so a mix is never reachable by
    /// dialling and always needs a slot. Handing one over — stop placing, wait
    /// for the tunnel to empty, dial its replacement — is the cheap route and the
    /// one the carrier rule uses, but it needs the tunnel to *empty*, and a cell
    /// whose every tunnel holds a long-lived stream never gives one back: measured
    /// on the mixed `cost` cell, the move was requested 30 ms after the class
    /// flipped and then hit its drain budget with the tunnel still busy
    /// (§4.504). A spare has no such precondition: the second carrier
    /// exists immediately, and the over-represented tunnel is removed when it
    /// empties on its own.
    ///
    /// Bounded by construction: at most `SPARE_MAX` (two), only while the mix
    /// is unsatisfied, and given back by [`TunnelPool::trim_step`] as soon as
    /// a tunnel of the over-represented carrier is idle.
    ///
    /// This answers *whether* the split is short, not whether the pool may act
    /// on it now: [`Self::spare_owed_now`] is the action form, behind the
    /// [`MixGate`]. The plain form is what `grow_locked` reads when it sizes
    /// the limit of a dial already decided on.
    fn spare_owed(&self, entries: &[PoolEntry], count: usize) -> Option<Carrier> {
        let target = self.stable_target_mix(count);
        Self::spare_for_target(entries, count, target)
    }

    /// The spare owed for an already-computed target: the arithmetic alone.
    fn spare_for_target(
        entries: &[PoolEntry],
        count: usize,
        target: Option<(usize, usize)>,
    ) -> Option<Carrier> {
        if entries.len() >= count.saturating_add(crate::transport::pool::SPARE_MAX) {
            return None;
        }
        let (mhd_target, tcp_target) = target?;
        let mhd = entries
            .iter()
            .filter(|entry| entry.carrier == Carrier::Mhd)
            .count();
        let tcp = entries.len().saturating_sub(mhd);
        if mhd > mhd_target && tcp < tcp_target {
            Some(Carrier::Tcp)
        } else if tcp > tcp_target && mhd < mhd_target {
            Some(Carrier::Mhd)
        } else {
            None
        }
    }

    /// The spare the pool may add **now**: the mix's arithmetic behind the
    /// reshape gate (target dwell + reshape cooldown).
    ///
    /// A spare is optimisation convergence, not repair: a dead tunnel is
    /// replaced by repair at once (it never goes through this). The gate is
    /// fed on every call, so the dwell is measured on the same raw target the
    /// trim step reads.
    fn spare_owed_now(&self, entries: &[PoolEntry], count: usize) -> Option<Carrier> {
        let target = self.reshape_target(count);
        Self::spare_for_target(entries, count, target)
    }

    /// The mix target a *successful* reshape may act on now, after the
    /// [`MixGate`] has seen it: `None` when there is no mix to converge on or
    /// the gate is damping it.
    ///
    /// The gate is fed the **raw** target ([`Self::target_mix`]), not the
    /// debounced one: [`Self::stable_target_mix`] keeps its last value while
    /// the raw target churns faster than [`MIX_SETTLE`], so a dwell measured
    /// on the debounced value would accept a target that has not been observed
    /// for two seconds in a row — exactly the mixed-HTTP flicker the dwell
    /// exists to refuse. A target the gate accepts has by construction held
    /// longer than `MIX_SETTLE`, so the debounced target agrees with it.
    fn reshape_target(&self, count: usize) -> Option<(usize, usize)> {
        let target = self.target_mix(count);
        let now = std::time::Instant::now();
        let mut gate = self
            .shared
            .mix_gate
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if gate.allows(target, now) {
            target
        } else {
            None
        }
    }

    /// How many of the pool's tunnels each carrier should hold.
    ///
    /// Three answers, in the order they are decided:
    ///
    /// - **A session that carries only bulk services** puts the pool on the
    ///   kernel carrier, one tunnel short of all of it. Nothing in such a session
    ///   is conversational, so there is no tail to protect, and the kernel carrier
    ///   is the faster of the two for bulk on every path this repository has
    ///   measured. The one tunnel left on the datagram carrier is the lane a
    ///   service would land on if it turned out to be conversational after all —
    ///   keeping it costs one idle lane, and its absence would cost the first
    ///   interactive flow a cold grow on the visitor's path.
    /// - **A session that carries one kind and not the other** answers `None`,
    ///   which means "nothing to rebalance": the pool rides the endpoint's
    ///   preferred carrier exactly as it did before this policy existed. That is
    ///   every session before its first megabyte, and every conversation-only
    ///   session — the datagram carrier is already where the preference points.
    /// - **A session that carries both** splits the pool by how much each kind
    ///   carried, which is where the trade the policy exists for is real.
    ///
    /// The bulk-only answer is not taken when the carrier is **forced**
    /// (`MOLEHILL_DATA_CARRIER`): that switch is a measurement arm or an
    /// operator's answer, and a policy that overrode it would make both lies.
    ///
    /// A quarter of a mixed pool goes to the kernel carrier, at least one and
    /// never all of it: one is where the bulk traffic lands (placement sends it
    /// there), and keeping one on the datagram carrier is what leaves the
    /// conversational services their tail even while bulk is being carried.
    fn target_mix(&self, total: usize) -> Option<(usize, usize)> {
        // **A forced carrier stands the whole policy down.** The switch means one
        // carrier for the process — it is how a measurement arm names the path it
        // measures and how an operator deliberately accepts mhd's failure instead
        // of a silent downgrade — so a pool that dialled the other carrier anyway
        // would make both the arm's name and its numbers false. That it *did* was a
        // measurement defect: a run pinned to mhd still grew kernel-carrier spares
        // as soon as a second service's class appeared (§4.514).
        if crate::transport::carrier::forced_carrier().is_some() {
            return None;
        }
        // A profile pinned to `carrier = "tcp"` is the same kind of answer for
        // one server: its pool stays on the kernel carrier and never grows a
        // datagram spare. `auto` and `mhd` both permit the class policy.
        #[cfg(feature = "client")]
        if self
            .shared
            .carrier_choice
            .as_deref()
            .is_some_and(|choice| !choice.permits_mhd())
        {
            return None;
        }
        let (bulk, conversational, every_service_bulk) = {
            let profiles = self
                .shared
                .profiles
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            // The weight of a class is what its services have carried: a bulk
            // observation is a megabyte, a small one is the top of its range, so
            // this is a byte share and not a channel count — a chat service that
            // opens a thousand small channels must not outvote the backup that
            // moves a gigabyte through one.
            let mut bulk: u64 = 0;
            let mut conversational: u64 = 0;
            // Whether *every* service this session has watched is bulk. Counted
            // separately from the weights because a service with no evidence yet
            // weighs nothing: a session carrying one measured bulk service and one
            // service nobody has classified would otherwise look bulk-only, and
            // move a chat service's lane to the kernel carrier on the strength of
            // its neighbour's traffic.
            let mut any = false;
            let mut every_service_bulk = true;
            for profile in profiles.values() {
                any = true;
                let class = profile.class();
                if class != crate::transport::pool::ServiceClass::Bulk {
                    every_service_bulk = false;
                }
                let (bulk_units, small_units) = profile.weights();
                match class {
                    crate::transport::pool::ServiceClass::Bulk => {
                        bulk = bulk.saturating_add(bulk_units.max(small_units));
                    }
                    crate::transport::pool::ServiceClass::Conversational => {
                        conversational = conversational.saturating_add(small_units);
                    }
                }
            }
            (bulk, conversational, any && every_service_bulk)
        };
        if total < 2 {
            return None;
        }
        if every_service_bulk {
            // Only from the datagram carrier: a pool whose preference is already
            // the kernel carrier has nothing to move, and one that fell back to it
            // must not be dragged back.
            return ((self.preferred)() == Carrier::Mhd).then_some((1, total - 1));
        }
        if bulk == 0 || conversational == 0 {
            return None;
        }
        // The kernel carrier takes the bulk's share of the pool, and never all of
        // it: a session with both kinds keeps at least one tunnel on the datagram
        // carrier, which is where the conversational services' tail comes from.
        // Integer arithmetic, rounded: the quantities are tunnel counts and
        // megabyte marks, and a float here would be a rounding rule nobody can
        // read back from the number.
        let units = bulk.saturating_add(conversational);
        let scaled = u128::from(bulk)
            .saturating_mul(u128::try_from(total).unwrap_or(u128::MAX))
            .saturating_add(u128::from(units) / 2);
        let tcp = usize::try_from(scaled / u128::from(units))
            .unwrap_or(total)
            .clamp(1, total - 1);
        Some((total - tcp, tcp))
    }

    /// The carrier mix the pool may act on, with stage-boundary hysteresis.
    ///
    /// The first mix applies immediately, so a cold session still grows on its
    /// first bulk observation. After that, a changed target must persist for
    /// [`MIX_SETTLE`] before resizing follows it. Without this, a stage boundary
    /// could trim one carrier and dial the other fifty milliseconds later,
    /// stalling the interactive pairings the stage was about to measure.
    fn stable_target_mix(&self, total: usize) -> Option<(usize, usize)> {
        if total < 2 || crate::transport::carrier::forced_carrier().is_some() {
            return None;
        }
        let raw = self.target_mix(total);
        let now = std::time::Instant::now();
        self.shared
            .mix_sample
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .update(raw, now)
    }

    /// The carrier the next dial should establish.
    ///
    /// Three answers in order: the endpoint's own preference (which is what the
    /// fallback moves and every pool rode before this policy), then whichever
    /// carrier the mix is short of. A pool that is at its count in total but
    /// short of one carrier is the handover's business, not a dial's.
    fn wanted_carrier(&self, entries: &[PoolEntry], total: usize) -> Carrier {
        let preferred = (self.preferred)();
        let Some((mhd_target, tcp_target)) = self.stable_target_mix(total) else {
            return preferred;
        };
        let mhd = entries
            .iter()
            .filter(|entry| entry.carrier == Carrier::Mhd)
            .count();
        let tcp = entries.len().saturating_sub(mhd);
        if mhd < mhd_target {
            Carrier::Mhd
        } else if tcp < tcp_target {
            Carrier::Tcp
        } else {
            preferred
        }
    }
}

impl TunnelPool {
    /// Wrap the tunnels an establishment pass already produced, on a pool that
    /// cannot repair (no dialer).
    #[cfg(test)]
    #[must_use]
    pub(crate) fn new(
        carrier: Carrier,
        key: String,
        initial: Vec<(
            std::sync::Arc<dyn PoolLane>,
            tokio::sync::watch::Sender<bool>,
        )>,
        tunnels: usize,
    ) -> TunnelPool {
        Self::with_dialer(
            carrier,
            key,
            initial,
            tunnels,
            None,
            std::sync::Arc::new(PinRegistry::new()),
        )
    }

    /// The same, with the dialer a repair uses (`None` on a pool that cannot
    /// replace a dead tunnel) and the client's UDP pin registry.
    #[cfg(test)]
    pub(crate) fn with_dialer(
        carrier: Carrier,
        key: String,
        initial: Vec<(
            std::sync::Arc<dyn PoolLane>,
            tokio::sync::watch::Sender<bool>,
        )>,
        tunnels: usize,
        dial: Option<Dialer>,
        pins: std::sync::Arc<PinRegistry>,
    ) -> TunnelPool {
        Self::with_preference(
            carrier,
            key,
            initial,
            tunnels,
            dial,
            std::sync::Arc::new(move || carrier),
            pins,
        )
    }

    /// The same, with the carrier a repair should establish decided at dial time
    /// rather than fixed at pool creation.
    ///
    /// This is the seam the resilience defect needed: a pool whose dialer is
    /// pinned to the carrier it was born on keeps repairing into a path that has
    /// stopped carrying it, while the client's own carrier choice has already
    /// fallen back.
    #[cfg(test)]
    pub(crate) fn with_preference(
        carrier: Carrier,
        key: String,
        initial: Vec<(
            std::sync::Arc<dyn PoolLane>,
            tokio::sync::watch::Sender<bool>,
        )>,
        tunnels: usize,
        dial: Option<Dialer>,
        preferred: PreferredCarrier,
        pins: std::sync::Arc<PinRegistry>,
    ) -> TunnelPool {
        Self::with_choice(
            carrier,
            key,
            initial,
            tunnels,
            dial,
            preferred,
            pins,
            PoolOptions::from_env(),
        )
    }

    /// The same, and everything else a pool reads once at creation:
    /// [`PoolOptions`] carries the endpoint's carrier decision beside the
    /// operator switches.
    #[expect(
        clippy::too_many_arguments,
        reason = "the pool constructor is the one seam every caller builds a pool \
                  through; its eight arguments are the pool's own parts, and the policy \
                  that varies is grouped into `PoolOptions` rather than added as a ninth"
    )]
    pub(crate) fn with_choice(
        carrier: Carrier,
        key: String,
        initial: Vec<(
            std::sync::Arc<dyn PoolLane>,
            tokio::sync::watch::Sender<bool>,
        )>,
        tunnels: usize,
        dial: Option<Dialer>,
        preferred: PreferredCarrier,
        pins: std::sync::Arc<PinRegistry>,
        options: PoolOptions,
    ) -> TunnelPool {
        let rule_enabled = options.carrier_rule;
        let now = std::time::Instant::now();
        let shared = std::sync::Arc::new(PoolShared {
            carrier,
            started: now,
            mix_sample: std::sync::Mutex::new(MixSample::new(now)),
            mix_gate: std::sync::Mutex::new(MixGate::new()),
            diagnostic_handover_fired: std::sync::atomic::AtomicBool::new(false),
            hatch_at: options.hatch_at,
            key,
            stream_cap: stream_cap(),
            grow_failed_at: std::sync::Mutex::new(None),
            grows: std::sync::atomic::AtomicU64::new(0),
            shrinks: std::sync::atomic::AtomicU64::new(0),
            profiles: std::sync::Mutex::new(std::collections::HashMap::new()),
            events: std::sync::Mutex::new(Vec::new()),
            resizing: std::sync::atomic::AtomicBool::new(false),
            grown: tokio::sync::Notify::new(),
            capacity_freed: tokio::sync::Notify::new(),
            alive: std::sync::Arc::new(()),
            closed: std::sync::atomic::AtomicBool::new(false),
            #[cfg(feature = "client")]
            health_sample: std::sync::Mutex::new(None),
            #[cfg(feature = "client")]
            rule_streak: std::sync::Mutex::new(0),
            #[cfg(feature = "client")]
            probe: std::sync::Mutex::new(ProbeState::default()),
            #[cfg(feature = "client")]
            rule_tick: std::sync::atomic::AtomicU32::new(0),
            #[cfg(feature = "client")]
            guard_sample: std::sync::Mutex::new(None),
            #[cfg(feature = "client")]
            guard_streak: std::sync::Mutex::new(0),
            #[cfg(feature = "client")]
            guard_tick: std::sync::atomic::AtomicU32::new(0),
            #[cfg(feature = "client")]
            guard_acted_at: std::sync::Mutex::new(None),
            #[cfg(feature = "client")]
            deaths: std::sync::Mutex::new(Vec::new()),
            #[cfg(feature = "client")]
            death_rule_enabled: options.death_rule,
            #[cfg(feature = "client")]
            rate_rule_enabled: options.rate_rule,
            #[cfg(feature = "client")]
            rate: std::sync::Mutex::new(RateState::default()),
            #[cfg(feature = "client")]
            rate_tick: std::sync::atomic::AtomicU32::new(0),
            #[cfg(feature = "client")]
            done_streams: std::sync::atomic::AtomicU64::new(0),
            #[cfg(feature = "client")]
            rule_enabled,
            #[cfg(feature = "client")]
            carrier_choice: options.carrier_choice,
        });
        let mut state = PoolState {
            entries: Vec::new(),
            next_cursor: 0,
            count: tunnels.max(1),
            handover: None,
        };
        for (tunnel, shutdown) in initial {
            state.entries.push(PoolEntry {
                carrier,
                phase: TunnelPhase::Serving,
                tunnel,
                _shutdown: shutdown,
            });
        }
        let pool = TunnelPool {
            inner: std::sync::Arc::new(TunnelPoolInner {
                shared,
                state: parking_lot::Mutex::new(state),
                dial,
                preferred,
                pins,
            }),
        };
        // The repair tick has to run even when nothing else happens, so a
        // missing tunnel is dialed without a visitor arriving first: one task
        // per pool, exiting when the pool drops.
        pool.spawn_maintenance();
        pool_stats::register(&pool.inner);
        LIVE_POOLS
            .get_or_init(|| std::sync::Mutex::new(Vec::new()))
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(std::sync::Arc::downgrade(&pool.inner));
        pool
    }

    #[cfg(feature = "client")]
    fn diagnostic_handover(&self) {
        let Some(at) = self.inner.shared.hatch_at else {
            return;
        }; // Once per pool: the hatch measures *one* switch. The flag is set when
        // a handover starts, so a completed or timed-out one is never repeated;
        // it is deliberately NOT consumed on a tick that finds no eligible
        // candidate — a visitor mid-open or both tunnels busy is a moment's
        // transient state, and burning the hatch on it would measure nothing.
        if self.inner.shared.started.elapsed() < at
            || self
                .inner
                .shared
                .diagnostic_handover_fired
                .load(std::sync::atomic::Ordering::Relaxed)
        {
            return;
        }
        // `from` is the carrier the pool's tunnels actually ride — after a
        // fallback a pool born on mhd may hold only TCP entries, and the hatch
        // has to move one of *those* — and the target is the other one.
        let state = self.inner.state.lock();
        let Some(&from) = state
            .entries
            .iter()
            .filter(|entry| entry.phase == TunnelPhase::Serving)
            .map(|entry| &entry.carrier)
            .next()
        else {
            return;
        };
        drop(state);
        let target = match from {
            Carrier::Mhd => Carrier::Tcp,
            Carrier::Tcp => Carrier::Mhd,
        };
        if self.begin_handover(from, target) {
            self.inner
                .shared
                .diagnostic_handover_fired
                .store(true, std::sync::atomic::Ordering::Relaxed);
            info!(
                pool = %self.inner.shared.key,
                from = from.as_str(),
                to = target.as_str(),
                "pool-stats: diagnostic tunnel carrier handover requested"
            );
        }
    }

    /// Log one judgement window: every tunnel's emitted/re-sent pair and its
    /// share, whether or not the window produced a verdict.
    ///
    /// **Every** window, not only the ones that fire: the distribution of the
    /// share across windows is what a detector has to survive, and a rule that
    /// speaks only when it fires cannot show why it stayed silent — or how
    /// close it came. One line per window per pool, at debug.
    #[cfg(feature = "client")]
    fn log_window(
        &self,
        last: &HealthSample,
        now: &HealthSample,
        firing: bool,
        suspicion: Option<f64>,
    ) {
        // This runs every maintenance tick of every pool, and its body
        // allocates (a Vec plus two Strings per tunnel) only to feed a DEBUG
        // event: when the level is filtered out the event is dropped whole,
        // strings and all. The gate makes the filtered case free, the same
        // discipline `note_gauges` and `PhaseTimer` follow — the diagnostic
        // costs nothing unless someone asked for it.
        if !tracing::enabled!(tracing::Level::DEBUG) {
            return;
        }
        let window: Vec<(usize, u64, String, String)> = now
            .iter()
            .map(|(id, (out, ret, delivered, handed))| {
                let before = last
                    .iter()
                    .find(|(p, _)| p == id)
                    .map_or((*out, *ret, *delivered, *handed), |(_, quad)| *quad);
                let emitted = out.saturating_sub(before.0);
                let resent = ret.saturating_sub(before.1);
                let share = window_share_pct(emitted, resent)
                    .map_or_else(|| "-".to_owned(), |s| format!("{s:.2}"));
                let got = delivered.saturating_sub(before.2);
                let offered = handed.saturating_sub(before.3);
                (
                    *id,
                    offered,
                    share,
                    format!("{:.1}", delivery_pct(got, offered)),
                )
            })
            .collect();
        debug!(
            pool = %self.inner.shared.key,
            firing,
            suspicion = ?suspicion,
            window = ?window,
            "carrier rule window: (tunnel, handed, re-sent share%, delivered%)"
        );
    }

    /// The quality rule the handover mechanism was built for: hand one mhd
    /// tunnel over to TCP when its session is measurably losing traffic.
    ///
    /// The signal is the tunnel's own ARQ counters (see
    /// [`crate::transport::health::SessionHealth`]): the retransmit share of what the
    /// session emits. Measured before this existed (S1, round 37): a healthy
    /// carrier re-sends ~nothing (`retransmits` 1 against `datagrams_out` in
    /// the hundreds of thousands per cell), a carrier losing its traffic
    /// re-sends by the thousands — a separation orders of magnitude wide, so
    /// the floors below sit far inside it and far above scatter. TCP has no
    /// userspace equivalent, so the rule is **one-sided by construction**: it
    /// moves mhd → TCP on mhd's own evidence, and never judges a TCP tunnel
    /// (the kernel keeps its retransmit state where userspace cannot read
    /// it); a move back is the L3 policy's business, driven by that rule's
    /// evidence chain.
    ///
    /// The window is `carrier_health_window()`'s last sample minus this one,
    /// per tunnel — the same difference-two-snapshots shape the lane policy
    /// uses. [`CARRIER_RULE_MIN_DATAGRAMS`] keeps a quiet session from being
    /// judged on one stray retransmit; [`CARRIER_RULE_RETRANSMIT_SHARE_PCT`]
    /// is the share at which the cell the S1 ran on says the carrier is
    /// losing (1 % loss path, mhd re-sending 5.7 % at its ceiling); a
    /// retransmitting tunnel is preferred for the move over a clean one of
    /// the same carrier (the worst lane leaves first, as the lane policy
    /// retires its worst).
    ///
    /// The pool keeps the verdict for [`CARRIER_RULE_CONFIRM_TICKS`]
    /// maintenance ticks (one per 50 ms tick here, unlike the lane policy's
    /// one-second ticks — a burst of loss is minutes long by these units
    /// before anything moves) before asking [`Self::begin_handover`], and the
    /// endpoint's [`crate::transport::carrier::CarrierChoice::prefer`] is the
    /// authority: the pool itself only moves a tunnel, the *choice* moves
    /// when the policy says so, under the same 120 s cooldown every other
    /// switch respects. `MOLEHILL_TUNNEL_CARRIER_RULE=0` switches the whole
    /// rule off (the hatch's `MOLEHILL_TUNNEL_SWITCH_AT` stays independent of
    /// it — one is a measurement instrument, the other a policy).
    #[cfg(feature = "client")]
    fn carrier_rule_step(&self) {
        if !self.inner.shared.rule_enabled {
            return;
        }
        // A forced carrier is the run's answer, not a preference to be argued
        // with (the same guard the lane policy's carrier_step keeps): the
        // environment pinned the carrier for a measurement, and moving
        // tunnels against it would poison the arm.
        if crate::transport::carrier::forced_carrier().is_some() {
            return;
        }
        // Judge once per window, not once per tick: the volume floor is a
        // *window* floor, and a 50 ms window cannot hold enough datagrams to
        // meet it on a slow path (see `CARRIER_RULE_MIN_DATAGRAMS`).
        let tick = self
            .inner
            .shared
            .rule_tick
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            .wrapping_add(1);
        if !tick.is_multiple_of(CARRIER_RULE_WINDOW_TICKS) {
            return;
        }
        let now = self.health_sample();
        let mut previous = self
            .inner
            .shared
            .health_sample
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(last) = previous.replace(now.clone()) else {
            return; // a first sample is a baseline, not a window
        };
        let stopped = carrier_rule_verdict(&last, &now);
        // The suspicion half: the worst re-sent share on any tunnel carrying
        // material traffic. The verdicts above name a tunnel that is *losing*;
        // the share names a sender that is *fighting* the path, and it fires on
        // a merely lossy path too, which is why what it earns is a probe rather
        // than a move.
        let share = carrier_rule_suspicion(&last, &now);
        let starved = carrier_rule_starved(&last, &now);
        let degraded = carrier_rule_degraded(&last, &now);
        self.log_window(&last, &now, stopped.is_some() || degraded.is_some(), share);
        // An active probe is judged on every window, whether or not a
        // suspicion fired in it: the probe's verdict comes from the two
        // carriers' carried bytes, and gating it on the sender would gate the
        // answer on the metric measured to be the wrong shape.
        let concluded = self.probe_judge(&last, &now);
        drop(previous);
        if concluded {
            // This window *was* the probe's evidence, and its verdict has been
            // acted on. Reading the same window again as a suspicion would start
            // the next probe at once — on the carrier the pool has just been
            // moved to.
            return;
        }
        // A tunnel that stopped delivering, or one that is both re-sending and
        // delivering less than it was handed, is losing: the carrier is the
        // problem, and the answer is the other one.
        let losing = match (stopped, degraded) {
            (Some((id, pct)), _) => Some((
                id,
                format!("tunnel {id} delivered {pct:.1}% of what the peer handed it"),
            )),
            (None, Some((id, share_pct, delivery_pct))) => Some((
                id,
                format!(
                    "tunnel {id} re-sent {share_pct:.1}% of its datagrams and delivered \
                     {delivery_pct:.1}% of what the peer handed it"
                ),
            )),
            (None, None) => None,
        };
        let Some((tunnel_id, why)) = losing else {
            // Nothing is losing: the streak resets (one clean tick is enough —
            // the confirm ticks exist to ride out bursts, not to require a
            // unanimous history). A share suspicion on a tunnel that still
            // delivers starts a probe directly: it needs no confirm streak,
            // because nothing moves on it — the probe measures and the
            // comparison decides.
            // **A suspicion alone does not pay for a probe.** The share says the
            // sender is fighting the path; only a delivery deficit says the path
            // is winning, and the probe is what a *comparison* costs (one
            // tunnel, up to thirty seconds). See `carrier_rule_starved`.
            if share.is_some() && starved && self.probe_step() {
                return;
            }
            *self
                .inner
                .shared
                .rule_streak
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = 0;
            return;
        };
        let mut streak = self
            .inner
            .shared
            .rule_streak
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *streak += 1;
        if *streak < CARRIER_RULE_CONFIRM_TICKS {
            return;
        }
        *streak = 0;
        drop(streak);
        // The move. **The endpoint's choice first**, so every later repair dials
        // the other carrier: that is the fallback's own mechanism, on measured
        // evidence instead of on a dial that happened to fail. The convicted
        // tunnel's handover follows and is best effort — on the path that armed
        // the verdict a tunnel can die while it drains, and the ordinary repair
        // then refills the pool on the carrier the choice now names. The first
        // cut probed first, and the probe could not finish on the very path it
        // was built for: its handover drained a tunnel the policer killed, the
        // pool stayed on the losing carrier, and the service did not come back
        // (`HANDOFF.md`, "the rule fires — and cannot finish").
        let choice = self.inner.shared.carrier_choice.as_deref();
        let switched = choice.is_none_or(|choice| choice.prefer(Carrier::Tcp, &why));
        if !switched && choice.is_some_and(|choice| choice.carrier() != Carrier::Tcp) {
            debug!(
                pool = %self.inner.shared.key,
                "carrier rule: move to tcp deferred by the switch cooldown"
            );
            return;
        }
        self.move_convicted_tunnel(tunnel_id, &why, "carrier rule");
    }

    /// The default-on safety net for a tunnel that is **alive but delivering
    /// badly**: no tunnel died, no dial failed, and the stream never reached
    /// the 4 MiB drain-point trigger — the carrier is up and losing what the
    /// peer hands it.
    ///
    /// The verdicts are the carrier rule's *measured* ones, reused unchanged
    /// rather than re-tuned: a tunnel that delivered under 60 % of what the
    /// peer handed it, or that re-sent at least 4 % while delivering under
    /// 90 %, for [`CARRIER_RULE_CONFIRM_TICKS`] consecutive windows. The
    /// action is bounded three ways: it moves the endpoint's carrier decision
    /// to TCP through [`crate::transport::carrier::CarrierChoice::prefer`]
    /// (held for `SWITCH_COOLDOWN`), hands **one** tunnel over through the
    /// no-disruption handover, and does nothing further for a
    /// `SWITCH_COOLDOWN` — a carrier that stays bad is not drained tunnel by
    /// tunnel after the decision has already moved.
    ///
    /// It never probes and never moves a TCP tunnel back: the probe is what
    /// costs a tunnel for up to thirty seconds, which is exactly why the
    /// carrier rule (verdict + probe) is off by default.
    /// `MOLEHILL_TUNNEL_CARRIER_RULE=1` supersedes this guard — the rule
    /// already runs these verdicts plus the probe, and two rules acting on one
    /// window would double the move. A forced carrier and a pool already on
    /// TCP stand it down like every other carrier policy.
    #[cfg(feature = "client")]
    fn delivery_guard_step(&self) {
        if self.inner.shared.rule_enabled
            || self.inner.shared.carrier != Carrier::Mhd
            || crate::transport::carrier::forced_carrier().is_some()
        {
            return;
        }
        let tick = self
            .inner
            .shared
            .guard_tick
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            .wrapping_add(1);
        if !tick.is_multiple_of(CARRIER_RULE_WINDOW_TICKS) {
            return;
        }
        let now = self.health_sample();
        let mut previous = self
            .inner
            .shared
            .guard_sample
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(last) = previous.replace(now.clone()) else {
            return; // a first sample is a baseline, not a window
        };
        drop(previous);
        let stopped = carrier_rule_verdict(&last, &now);
        let degraded = carrier_rule_degraded(&last, &now);
        let losing = match (stopped, degraded) {
            (Some((id, pct)), _) => Some((
                id,
                format!(
                    "tunnel {id} is alive but delivered only {pct:.1}% of what the peer handed it"
                ),
            )),
            (None, Some((id, share_pct, delivery_pct))) => Some((
                id,
                format!(
                    "tunnel {id} is alive but re-sent {share_pct:.1}% of its datagrams and \
                     delivered only {delivery_pct:.1}% of what the peer handed it"
                ),
            )),
            (None, None) => None,
        };
        let Some((tunnel_id, why)) = losing else {
            *self
                .inner
                .shared
                .guard_streak
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = 0;
            return;
        };
        let mut streak = self
            .inner
            .shared
            .guard_streak
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *streak += 1;
        if *streak < CARRIER_RULE_CONFIRM_TICKS {
            return;
        }
        *streak = 0;
        drop(streak);
        // One bounded action per switch cooldown: once the decision has moved,
        // the handover is not a licence to drain the pool tunnel by tunnel on
        // a path that stays bad.
        let at = std::time::Instant::now();
        {
            let mut acted = self
                .inner
                .shared
                .guard_acted_at
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if acted.is_some_and(|when| {
                at.saturating_duration_since(when) < crate::transport::carrier::SWITCH_COOLDOWN
            }) {
                return;
            }
            *acted = Some(at);
        }
        let choice = self.inner.shared.carrier_choice.as_deref();
        let switched = choice.is_none_or(|choice| choice.prefer(Carrier::Tcp, &why));
        if !switched && choice.is_some_and(|choice| choice.carrier() != Carrier::Tcp) {
            debug!(
                pool = %self.inner.shared.key,
                "delivery guard: move to tcp deferred by the switch cooldown"
            );
            return;
        }
        info!(
            pool = %self.inner.shared.key,
            tunnel = tunnel_id,
            "delivery guard: {why}; choosing tcp for the session and handing the tunnel over"
        );
        self.move_convicted_tunnel(tunnel_id, &why, "delivery guard");
    }

    /// The move a confirmed losing verdict earns: hand the convicted tunnel
    /// to TCP through the handover, preferring it over the emptiest member.
    ///
    /// The verdict names a tunnel, but the handover's own selection is
    /// least-loaded-first; asking for the convicted id is what makes the log's
    /// "handing it over" describe the tunnel that actually left. Best effort by
    /// design: the endpoint's choice has already moved, so a tunnel that dies
    /// instead of draining is replaced on the other carrier.
    fn move_convicted_tunnel(&self, convicted: usize, why: &str, label: &str) {
        if let Some(moved) = self.begin_handover_on(Carrier::Mhd, Carrier::Tcp, Some(convicted)) {
            if moved == convicted {
                info!(
                    pool = %self.inner.shared.key,
                    tunnel = moved,
                    "{label}: {why}; handing it over to tcp"
                );
            } else {
                info!(
                    pool = %self.inner.shared.key,
                    tunnel = moved,
                    convicted,
                    "{label}: {why}, and the convicted tunnel cannot drain right now; \
                     handing over the least-loaded one"
                );
            }
        } else {
            debug!(
                pool = %self.inner.shared.key,
                tunnel = convicted,
                "{label}: no eligible tunnel to hand over"
            );
        }
    }

    /// One sample of every tunnel's mhd health, keyed by tunnel id, in pool
    /// order — the rule's window input.
    #[cfg(feature = "client")]
    fn health_sample(&self) -> HealthSample {
        // The rule's own tick may block briefly on the state lock (a
        // placement holding it): a skipped sample would widen the next
        // window's baseline instead of the window, so the rule waits rather
        // than skips. The telemetry path keeps its `try_lock`.
        let state = self.inner.state.lock();
        state
            .entries
            .iter()
            .map(|e| {
                (
                    e.tunnel.id(),
                    // The ARQ pair (both ends summed — the peer's report is what
                    // makes it direction-independent) and the delivery pair: what
                    // this end received off the tunnel against what the peer's
                    // application handed it. The rule judges on the second.
                    {
                        let arq = e.tunnel.counters().health_counts().unwrap_or((0, 0));
                        (
                            arq.0,
                            arq.1,
                            e.tunnel.counters().received(),
                            e.tunnel.counters().peer_handed(),
                        )
                    },
                )
            })
            .collect()
    }

    /// Record one tunnel's peer-side health report.
    ///
    /// The client is the deciding end and the tunnels are named by the id it
    /// assigned them (`next_tunnel_id`), so a report is routed by that id alone —
    /// there is no per-service ambiguity to resolve, and a tunnel the pool no
    /// longer holds (a report in flight when it was repaired) is simply dropped.
    /// Returns the tunnel's counters **after** recording the report — both ends
    /// summed — so the caller can see the value it just contributed to, or
    /// `None` when this pool does not hold that tunnel.
    pub fn note_peer_health(
        &self,
        tunnel: crate::protocol::TunnelId,
        counters: (u64, u64),
        handed: u64,
        seq: u8,
    ) -> Option<(u64, u64)> {
        let wanted = usize::try_from(u32::from_be_bytes(tunnel.0)).unwrap_or(usize::MAX);
        let state = self.inner.state.lock();
        let Some(entry) = state
            .entries
            .iter()
            .find(|entry| entry.tunnel.id() == wanted)
        else {
            debug!(
                pool = %self.inner.shared.key,
                tunnel = wanted,
                held = ?state.entries.iter().map(|e| e.tunnel.id()).collect::<Vec<_>>(),
                "peer health report for a tunnel this pool does not hold"
            );
            return None;
        };
        entry
            .tunnel
            .counters()
            .note_peer_health(counters, handed, seq);
        entry.tunnel.counters().health_counts()
    }

    /// Start the rule's probe, or report that one is already running: `true`
    /// means a probe is now active (the caller's flip waits for its verdict),
    /// `false` that none was possible and the caller should act on its own
    /// suspicion.
    ///
    /// A probe is one tunnel of the pool handed to the carrier the pool is
    /// not riding — the same `begin_handover` every move uses, the difference
    /// is intent: the pool's own carrier choice stays where it is and the
    /// probe is *measured* (per-window carried bytes, from the same health
    /// sample the rule already takes) until the two carriers separate or the
    /// budget runs out. A probe that came back empty parks the pool in
    /// [`CARRIER_RULE_PROBE_BACKOFF`] instead of being retried at the next
    /// window.
    #[cfg(feature = "client")]
    fn probe_step(&self) -> bool {
        let mut probe = self
            .inner
            .shared
            .probe
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if probe.active.is_some() {
            return true; // already running; `probe_judge` owns its verdict
        }
        if probe
            .backoff_until
            .is_some_and(|until| std::time::Instant::now() < until)
        {
            return false;
        }
        // The probe rides the carrier the pool is NOT on: a Mhd pool probes
        // tcp, and a Tcp pool probes mhd (the shape the lane policy's
        // suspicion-driven probe takes on its own scale).
        let probed = match self.inner.shared.carrier {
            Carrier::Mhd => Carrier::Tcp,
            Carrier::Tcp => Carrier::Mhd,
        };
        if self.begin_handover(self.inner.shared.carrier, probed) {
            probe.active = Some((probed, std::time::Instant::now()));
            info!(
                pool = %self.inner.shared.key,
                probe = probed.as_str(),
                "carrier rule: suspicion confirmed; probing the other carrier \
                 with one tunnel"
            );
            true
        } else {
            // Nothing to probe with (a one-tunnel pool, or a handover already
            // in flight): the ordinary flip is the only move available.
            false
        }
    }

    /// Judge the running probe on one window: the pool carrier's per-tunnel
    /// carried bytes against the probe tunnel's, acted on when they separate.
    /// Answers whether this window **concluded** a probe (a verdict acted on,
    /// or the budget expiring), which the caller must not read again as a
    /// suspicion.
    ///
    /// A probe that stays inconclusive for [`CARRIER_RULE_PROBE_MAX`] is
    /// given back (and its backoff starts) here rather than by `probe_step`,
    /// because this is where the windows are — the caller already took the
    /// health sample the verdict reads.
    #[cfg(feature = "client")]
    fn probe_judge(&self, last: &HealthSample, now: &HealthSample) -> bool {
        let seconds = f64::from(CARRIER_RULE_WINDOW_TICKS) * 0.05;
        let probe_tunnel = {
            let probe = self
                .inner
                .shared
                .probe
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            match probe.active {
                Some((probed, started)) if started.elapsed() <= CARRIER_RULE_PROBE_MAX => probed,
                Some((probed, _)) => {
                    // Inconclusive for the whole budget: the probe comes back
                    // and the pool pays its backoff before suspecting again.
                    let mut probe = self
                        .inner
                        .shared
                        .probe
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    if probe.active.is_some() {
                        probe.active = None;
                        probe.backoff_until =
                            Some(std::time::Instant::now() + CARRIER_RULE_PROBE_BACKOFF);
                        drop(probe);
                        info!(
                            pool = %self.inner.shared.key,
                            "carrier rule: probe inconclusive for its whole budget; \
                             giving the tunnel back and backing off"
                        );
                        self.begin_handover(probed, self.inner.shared.carrier);
                    }
                    return true;
                }
                None => return false,
            }
        };
        let Some(probe_id) = self.probe_tunnel_of(probe_tunnel) else {
            // The probe's tunnel is gone (a repair removed it, or the handover
            // that dialled it has not completed): there is nothing to compare.
            return false;
        };
        let (chosen_bytes, probe_bytes) = probe_carried_bytes(last, now, probe_id);
        #[expect(
            clippy::cast_precision_loss,
            reason = "a window's byte counts are far below 2^53, the point where an f64 stops \
                      counting integers exactly"
        )]
        let (chosen_per_s, probe_per_s) =
            (chosen_bytes as f64 / seconds, probe_bytes as f64 / seconds);
        // A probe whose window carried (near) nothing has not been measured:
        // it is placed like any other tunnel, so a window can close before an
        // open lands on it. Judging an idle tunnel against a busy
        // incumbent reads "carries less" on zero evidence and gives the probe
        // back — measured, four probes in a row reverted on exactly that
        // artifact. Hold until the probed carrier has carried material
        // traffic; the budget expires it if the routing never fills it.
        if probe_per_s < CARRIER_RULE_PROBE_MIN_BYTES_PER_S {
            return false;
        }
        match probe_verdict(chosen_per_s, probe_per_s) {
            ProbeVerdict::Hold => false,
            ProbeVerdict::Move => self.probe_move(probe_tunnel, chosen_per_s, probe_per_s),
            ProbeVerdict::Revert => self.probe_revert(probe_tunnel, chosen_per_s, probe_per_s),
        }
    }

    /// The probe's Move verdict: the probed carrier carried materially more.
    /// Closes the probe, moves the endpoint's decision under the switch
    /// cooldown, and hands the pool's tunnels over to the probed carrier — the
    /// probe's own tunnel is the seed of the new carrier. `false` when another
    /// path closed the probe first.
    #[cfg(feature = "client")]
    fn probe_move(&self, probed: Carrier, chosen_per_s: f64, probe_per_s: f64) -> bool {
        if !self.probe_conclude(probed) {
            return false;
        }
        info!(
            pool = %self.inner.shared.key,
            probe_bytes_per_s = format!("{probe_per_s:.0}"),
            chosen_bytes_per_s = format!("{chosen_per_s:.0}"),
            "carrier rule: the probe's carrier carries materially more; \
             moving the pool to it"
        );
        let switched = self
            .inner
            .shared
            .carrier_choice
            .as_deref()
            .is_none_or(|choice| {
                choice.prefer(
                    probed,
                    &format!(
                        "probe tunnel carried {probe_per_s:.0} B/s against \
                         {chosen_per_s:.0} B/s on the pool's carrier"
                    ),
                )
            });
        if switched {
            // The probe's tunnel is the seed of the new carrier: the move hands
            // a tunnel of the *old* carrier to the probed one, which is what
            // flips the pool's entries over.
            self.begin_handover(self.inner.shared.carrier, probed);
        }
        true
    }

    /// The probe's Revert verdict: the probed carrier carried materially less.
    /// The suspicion was a lossy path, not a policed one, and probing again at
    /// the next window would be churn; the backoff is what makes a healthy path
    /// pay one split tunnel for half a minute and nothing after
    /// ([`CARRIER_RULE_PROBE_BACKOFF`]).
    #[cfg(feature = "client")]
    fn probe_revert(&self, probed: Carrier, chosen_per_s: f64, probe_per_s: f64) -> bool {
        if !self.probe_conclude(probed) {
            return false;
        }
        self.inner
            .shared
            .probe
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .backoff_until = Some(std::time::Instant::now() + CARRIER_RULE_PROBE_BACKOFF);
        info!(
            pool = %self.inner.shared.key,
            probe_bytes_per_s = format!("{probe_per_s:.0}"),
            chosen_bytes_per_s = format!("{chosen_per_s:.0}"),
            "carrier rule: the probe's carrier carries materially less; \
             giving the tunnel back and backing off"
        );
        self.begin_handover(probed, self.inner.shared.carrier);
        true
    }

    /// Close out a probe whose verdict has been acted on, or `false` when
    /// another path (the budget expiring mid-window) closed it first.
    #[cfg(feature = "client")]
    fn probe_conclude(&self, probed: Carrier) -> bool {
        let mut probe = self
            .inner
            .shared
            .probe
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if probe.active.as_ref().is_none_or(|(p, _)| *p != probed) {
            return false;
        }
        probe.active = None;
        true
    }

    /// The pool's probe tunnel: the one entry riding `carrier` that the rest
    /// of the pool does not. There is exactly one while a probe runs — the
    /// handover that created it removed its old-carrier twin — and `None`
    /// when the handover is still dialling (no entry rides the probed carrier
    /// yet).
    #[cfg(feature = "client")]
    fn probe_tunnel_of(&self, probed: Carrier) -> Option<usize> {
        let state = self.inner.state.lock();
        let candidates: Vec<usize> = state
            .entries
            .iter()
            .filter(|entry| entry.phase == TunnelPhase::Serving && entry.carrier == probed)
            .map(|entry| entry.tunnel.id())
            .collect();
        match candidates.as_slice() {
            [id] => Some(*id),
            // Zero: the probe's replacement is still dialling. More than one:
            // a repair raced the probe and dialled onto the probed carrier
            // too — the comparison is ambiguous, so it waits for the pool to
            // settle rather than read two tunnels as one probe.
            _ => None,
        }
    }

    /// Begin a no-disruption carrier handover: exclude one unpinned tunnel of
    /// `from` from future placement. Its live streams stay on it; the repair
    /// dials its replacement on `target` once the entry drains to zero.
    fn begin_handover(&self, from: Carrier, target: Carrier) -> bool {
        // The single choke point every move goes through, so the forced-carrier
        // rule cannot be bypassed by a path added later: the environment pinned
        // the carrier for a measurement, and moving a tunnel against it would
        // poison the arm. The callers each kept their own guard and one of them
        // was missing — measured as a *pinned* pool shrinking and dialing mhd
        // with `MOLEHILL_DATA_CARRIER=tcp` set, which failed three integration
        // tests that had never been run under a forced carrier.
        if crate::transport::carrier::forced_carrier().is_some() {
            return false;
        }
        self.begin_handover_on(from, target, None).is_some()
    }

    /// The same, preferring `preferred` when it is an eligible serving tunnel of
    /// `from`; returns the id of the tunnel now draining.
    ///
    /// A move that names the tunnel its evidence convicted must drain *that*
    /// tunnel: draining the least-loaded one instead would leave the degrading
    /// tunnel in service and make the rule's "handing it over" log a lie. A
    /// caller with no conviction (the diagnostic hatch, a probe returning a
    /// tunnel) passes `None`, and a conviction that cannot drain right now — the
    /// tunnel is pinned to a UDP peer, or it died between the sample and the
    /// move — falls back to the least-loaded eligible tunnel rather than
    /// stalling the move.
    fn begin_handover_on(
        &self,
        from: Carrier,
        target: Carrier,
        preferred: Option<usize>,
    ) -> Option<usize> {
        if from == target {
            return None;
        }
        let mut state = self.inner.state.lock();
        if state.handover.is_some()
            || state
                .entries
                .iter()
                .filter(|entry| entry.phase == TunnelPhase::Serving)
                .count()
                <= 1
        {
            return None;
        }
        let pin_counts = self.inner.pins.counts();
        let index = state
            .entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| {
                entry.phase == TunnelPhase::Serving
                    && entry.carrier == from
                    && pin_counts.get(&entry.tunnel.id()).copied().unwrap_or(0) == 0
            })
            .min_by_key(|(_, entry)| (Some(entry.tunnel.id()) != preferred, entry.load().total()))
            .map(|(index, _)| index)?;
        let entry = &mut state.entries[index];
        let tunnel_id = entry.tunnel.id();
        entry.phase = TunnelPhase::Draining;
        let now = std::time::Instant::now();
        state.handover = Some(PoolHandover {
            tunnel_id,
            target,
            phase: HandoverPhase::Draining,
            phase_since: now,
        });
        Some(tunnel_id)
    }

    fn handover_step(&self) {
        let mut state = self.inner.state.lock();
        let Some(handover) = state.handover.as_ref() else {
            return;
        };
        // Every phase is bounded, for the reason the lane drain has a budget:
        // a pool one tunnel short for ever is worse than the carrier the
        // handover was trying to leave.
        let elapsed = handover.phase_since.elapsed();
        let budget = match handover.phase {
            // Draining waits for live streams to end on their own — a long
            // flow finishes where it is. Past the budget the move is called
            // off and the tunnel returns to service.
            HandoverPhase::Draining => crate::transport::carrier::SWITCH_COOLDOWN,
            // Dialing waits for one replacement, which a healthy dial answers
            // well inside the slowest carrier's own establish timeout; a
            // target that cannot be established (UDP blocked, server down)
            // releases the record so repair dials the live preference instead.
            HandoverPhase::Dialing => crate::transport::pool::COLD_GROW_WAIT,
        };
        let tunnel_id = handover.tunnel_id;
        let phase = handover.phase;
        if elapsed < budget {
            if phase == HandoverPhase::Dialing {
                return;
            }
        } else {
            state.handover = None;
            if phase == HandoverPhase::Draining
                && let Some(entry) = state
                    .entries
                    .iter_mut()
                    .find(|entry| entry.tunnel.id() == tunnel_id)
            {
                entry.phase = TunnelPhase::Serving;
            }
            debug!(
                pool = %self.inner.shared.key,
                phase = match phase {
                    HandoverPhase::Draining => "draining",
                    HandoverPhase::Dialing => "dialing",
                },
                "carrier handover timed out; pool resumes its ordinary repair"
            );
            return;
        }
        let Some(index) = state
            .entries
            .iter()
            .position(|entry| entry.tunnel.id() == tunnel_id)
        else {
            state.handover = None;
            return;
        };
        if !state.entries[index].tunnel.is_alive() {
            state.entries.remove(index);
            state.handover = None;
            drop(state);
            self.release_growth_hold();
            return;
        }
        let load = state.entries[index].load();
        let pinned = self.inner.pins.pinned_on(handover.tunnel_id);
        if load.streams == 0 && load.pending == 0 && pinned == 0 {
            if let Some(handover) = state.handover.as_mut() {
                handover.phase = HandoverPhase::Dialing;
                handover.phase_since = std::time::Instant::now();
            }
            let entry = state.entries.remove(index);
            drop(entry);
            let from = state.entries.len() + 1;
            let to = state.entries.len();
            drop(state);
            self.inner
                .shared
                .shrinks
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            self.inner.shared.push_event(PoolEvent {
                grow: false,
                reason: "handover",
                from,
                to,
            });
            info!(
                pool = %self.inner.shared.key,
                waited_ms = elapsed.as_millis(),
                "pool-stats: carrier handover drained tunnel"
            );
            self.release_growth_hold();
        }
    }

    /// The pool's key within its session
    /// (`session:<data endpoint>:<data transport>`, or `service:<name>`).
    #[must_use]
    pub fn key(&self) -> &str {
        &self.inner.shared.key
    }

    /// The carrier this pool's tunnels are established over.
    #[cfg(test)]
    #[must_use]
    pub fn carrier(&self) -> Carrier {
        self.inner.shared.carrier
    }

    /// The pool's size: the number of live tunnels.
    #[must_use]
    pub fn size(&self) -> usize {
        self.inner.state.lock().entries.len()
    }

    /// Shut the pool down: the session that owned it has ended, so it releases
    /// every tunnel it holds, wakes any open waiting on a repair, and refuses
    /// every later open or repair. Idempotent.
    ///
    /// The client calls this before it drops a session's pools: a reconnect
    /// builds a new pool for the new session, and a data-channel task or a
    /// group keeper still holding a clone of the old one must not keep its
    /// tunnels — and their streams, sockets and repair dials — alive, nor show
    /// the old pool in [`live_pools`] (HANDOFF §4, "reconnect leaves old tunnel
    /// pools alive"). Dropping the entries drops each tunnel's shutdown sender,
    /// which is what ends its driver task.
    pub(crate) fn shutdown(&self) {
        use std::sync::atomic::Ordering;
        if self.inner.shared.closed.swap(true, Ordering::AcqRel) {
            return;
        }
        // Move the entries out of the lock and drop them outside it: an entry
        // owns the tunnel handle and its driver's shutdown sender.
        let entries = {
            let mut state = self.inner.state.lock();
            let entries = std::mem::take(&mut state.entries);
            // Clearing the handover (a plain, Copy record) is all it needs:
            // it holds nothing that has to be released.
            state.handover = None;
            entries
        };
        drop(entries);
        // Every waiter re-reads the pool on wake-up. It is empty and closed
        // now, so an open reports `NoTunnel` instead of sleeping out its
        // budget and a repair dial never starts.
        self.inner.shared.grown.notify_waiters();
        self.inner.shared.capacity_freed.notify_waiters();
        info!(
            pool = %self.inner.shared.key,
            "pool-stats: tunnel pool shut down"
        );
    }

    /// Whether the pool currently holds a tunnel on `carrier`.
    ///
    /// This is what a carrier move is worth checking before it is taken: the
    /// placement rule can only *ask* for a carrier, and a pool that holds none
    /// of them answers by putting the stream back where it came from. A move
    /// taken in that state stops a visitor, re-pairs it on the same carrier and
    /// spends the one move its connection has.
    #[must_use]
    pub(crate) fn carries(&self, carrier: Carrier) -> bool {
        self.inner
            .state
            .lock()
            .entries
            .iter()
            .any(|entry| entry.carrier == carrier)
    }

    /// The share of the datagram carrier's emissions this path had to **re-send**,
    /// in percent, over the pool's mhd tunnels; `None` until they have carried
    /// enough to mean anything.
    ///
    /// This is what a carrier move should read before it sends bulk traffic to the
    /// kernel: the path is the same for both carriers, and the kernel's TCP
    /// collapses under loss while the datagram carrier's ARQ holds. Measured on
    /// `loss1`: bulk on the datagram carrier 8.623 Gbit/s, the same traffic moved
    /// onto the kernel carrier 6.073, with the default arm's own A/A twin at
    /// 8.623. A clean path reads a fraction of a percent here; one percent of loss
    /// is an order of magnitude above it.
    pub(crate) fn path_resent_pct(&self) -> Option<f64> {
        const MIN_EMITTED: u64 = 1024 * 1024;
        let state = self.inner.state.lock();
        let (mut out, mut resent) = (0u64, 0u64);
        for entry in &state.entries {
            if entry.carrier != Carrier::Mhd {
                continue;
            }
            // **The peer's leg, not the sum.** The end that carries the bytes is
            // the end that sees the path's loss; this end's tiny emission volume
            // (ACKs on a downstream workload) made a summed share read `None`.
            if let Some((o, r)) = entry.tunnel.counters().peer_health_counts() {
                out = out.saturating_add(o);
                resent = resent.saturating_add(r);
            }
        }
        drop(state);
        if out < MIN_EMITTED {
            return None;
        }
        #[expect(
            clippy::cast_precision_loss,
            reason = "a window's datagram counts are far below 2^53, the point where an f64 stops counting integers exactly"
        )]
        Some(100.0 * resent as f64 / out as f64)
    }

    /// Record megabytes a **single connection** carried, as proof of what the
    /// service's traffic is (see [`crate::transport::pool::TrafficProfile::record_proof`]).
    ///
    /// The carrier move is what asks: its offer arrives only after one
    /// connection has carried megabytes, which is evidence the window rule would
    /// otherwise need two windows of. Without this the class lags the offer, the
    /// pool has not grown the carrier the class asks for, and the move is
    /// declined — measured on the integration suite, where the class changed
    /// 200 ms after the offer and the pool's first kernel tunnel arrived 250 ms
    /// after that.
    pub(crate) fn note_proven_bulk(&self, service: crate::protocol::ServiceId, units: u64) {
        self.inner.shared.note_proven_bulk(service, units);
    }

    /// A consistent view of the pool: the telemetry line's content, and what
    /// the integration suite asserts on.
    #[cfg(test)]
    #[must_use]
    pub fn snapshot(&self) -> PoolSnapshot {
        self.snapshot_wait()
    }

    /// The same, without waiting for the pool lock: the per-second telemetry
    /// task skips a second rather than block behind a placement.
    fn try_snapshot(&self) -> Option<PoolSnapshot> {
        let state = self.inner.state.try_lock()?;
        Some(self.snapshot_locked(&state))
    }

    /// The snapshot a status query can rely on: it waits for the pool lock
    /// rather than dropping the whole pool from the answer.
    fn snapshot_wait(&self) -> PoolSnapshot {
        let state = self.inner.state.lock();
        self.snapshot_locked(&state)
    }

    fn snapshot_locked(&self, state: &PoolState) -> PoolSnapshot {
        use std::sync::atomic::Ordering;
        // Summed across the pool's tunnels: one figure for the whole pool, which
        // is the unit a reader compares against `streams`.
        let mut held = (0u64, 0.0f64, 0.0f64);
        for entry in &state.entries {
            let (count, mean, max) = entry.tunnel.counters().take_held();
            held.0 += count;
            held.1 = held.1.max(mean);
            held.2 = held.2.max(max);
        }
        PoolSnapshot {
            held,
            key: self.inner.shared.key.clone(),
            carrier: self.inner.shared.carrier.as_str(),
            size: state.entries.len(),
            count: state.count,
            grows: self.inner.shared.grows.load(Ordering::Relaxed),
            shrinks: self.inner.shared.shrinks.load(Ordering::Relaxed),
            tunnels: state
                .entries
                .iter()
                .map(|e| {
                    let load = e.load();
                    (
                        load.streams,
                        load.pending,
                        self.inner.pins.pinned_on(e.tunnel.id()),
                        e.carrier,
                    )
                })
                .collect(),
            bytes: state
                .entries
                .iter()
                .map(|e| e.tunnel.counters().bytes())
                .collect(),
            // The rule's own reading — both ends summed — rather than this
            // end's half: an operator watching the line sees what the policy
            // acts on, and the peer's half is where a policed path shows up.
            mhd_health: state
                .entries
                .iter()
                .map(|e| e.tunnel.counters().health_counts())
                .collect(),
            draining: state
                .entries
                .iter()
                .map(|entry| entry.phase == TunnelPhase::Draining)
                .collect(),
            handover: state.handover.as_ref().map(|handover| {
                let phase = match handover.phase {
                    HandoverPhase::Draining => "draining",
                    HandoverPhase::Dialing => "dialing",
                };
                (handover.tunnel_id, handover.target, phase)
            }),
        }
    }

    /// The client's pin accounting, shared with every UDP hub of the session.
    #[cfg(test)]
    #[must_use]
    pub fn pins(&self) -> std::sync::Arc<PinRegistry> {
        std::sync::Arc::clone(&self.inner.pins)
    }

    /// How many UDP peers currently end on the tunnel at `index` (D30).
    #[cfg(test)]
    #[must_use]
    pub fn pinned_peers(&self, index: usize) -> usize {
        let Some(id) = self
            .inner
            .state
            .lock()
            .entries
            .get(index)
            .map(|e| e.tunnel.id())
        else {
            return 0;
        };
        self.inner.pins.pinned_on(id)
    }

    /// Open one stream, on the least-loaded tunnel.
    ///
    /// An empty pool repairs synchronously here — the state a start whose
    /// establishment dials all failed leaves — so the first open answers with a
    /// fresh tunnel instead of failing; every other repair happens on the
    /// maintenance tick. The reservation is charged before the first `await`,
    /// which is what makes back-to-back opens land on distinct tunnels while the
    /// pool has them.
    /// The same open for a channel whose service is known, so the pool can place
    /// it on the carrier that service's traffic has earned.
    ///
    /// A service with no evidence is placed exactly as [`Self::open_stream`]
    /// places it: the class is a *preference* handed to the placement rule, and a
    /// pool riding one carrier cannot satisfy any preference, so this parameter
    /// changes nothing until the pool holds both carriers.
    pub(crate) async fn open_stream_for(
        &self,
        service: crate::protocol::ServiceId,
    ) -> Result<StreamLease, OpenError> {
        self.open_avoiding(Some(service), &[]).await
    }

    /// Open one stream for a stripe of a group, on a tunnel the group does not
    /// already occupy *while one is left* (D24 structural).
    ///
    /// `used` are the process-unique tunnel ids the group's earlier stripes
    /// took and `stripes` is the group's K — the server names the group before
    /// its channels are opened, which is what lets the client do what the
    /// placement rule alone never could.
    ///
    /// A pinned pool cannot dial a tunnel per stripe. The exclusion is a
    /// preference with a floor: the group spreads over the tunnels that exist
    /// and, when it has more stripes than the pool has members, its extra
    /// stripes share them rather than failing.
    pub(crate) async fn open_stream_on_distinct(
        &self,
        service: crate::protocol::ServiceId,
        used: &[usize],
        stripes: usize,
    ) -> Result<StreamLease, OpenError> {
        // `stripes` stays in the signature because the caller still sizes the
        // request by it; placement reads only the group's occupied tunnels.
        let _ = stripes;
        self.open_avoiding(Some(service), used).await
    }

    /// The body of every open: `avoid` names tunnels this request must not
    /// take while it can take another (only a stripe group passes a non-empty
    /// list — see [`Self::open_stream_on_distinct`]).
    async fn open_avoiding(
        &self,
        service: Option<crate::protocol::ServiceId>,
        avoid: &[usize],
    ) -> Result<StreamLease, OpenError> {
        // A shut-down pool has nothing to place on and never will: fail fast
        // rather than dial or wait for a repair that is not coming.
        if self
            .inner
            .shared
            .closed
            .load(std::sync::atomic::Ordering::Relaxed)
        {
            return Err(OpenError::NoTunnel);
        }
        // Where a visitor's five to eight milliseconds actually go. The stream
        // open itself is measured on the lane (`hs_us`) and stays under five; this
        // interval is everything **in front of** it — reserving a slot in the pool,
        // and waiting for one to retire when every tunnel is at its ceiling.
        let placing = std::time::Instant::now();
        let mut waited = std::time::Duration::ZERO;
        if self.size() == 0 {
            self.grow(GrowReason::Repair).await;
            // The repair above is a no-op when another task already holds the
            // resize flag, so a *concurrent* first open would reserve against
            // a still-empty pool and fail (`NoTunnel`) while the winner is
            // dialing the very tunnel it needs. Wait for that attempt instead;
            // the timeout is only a backstop for a dialer that never returns.
            let _ =
                tokio::time::timeout(crate::transport::pool::COLD_GROW_WAIT, self.await_growth(1))
                    .await;
        }
        let ceiling = self.ceiling();
        let avoid = self.indices_of(avoid);
        // **What this service's traffic has earned.** The class is read once per
        // open, from the pool's own record of what the service carried; a service
        // with no evidence, or one that reads conversational, asks for no carrier
        // at all and is placed exactly as it was before this rule existed.
        let class = service.map(|service| self.inner.shared.class_of(service));
        let prefer = class.and_then(crate::transport::pool::carrier_for);
        // **A conversational flow asks for a lane no bulk stream occupies**, which
        // is what isolates it: the carrier was only ever a proxy for that, and
        // isolation keyed on the carrier alone cost the long-lived cell 2 → 18.5 ms
        // while buying the capacity ramp 69 → 2 ms (§4.509).
        let prefer_quiet = class == Some(crate::transport::pool::ServiceClass::Conversational);
        let bulk = class == Some(crate::transport::pool::ServiceClass::Bulk);
        let Some(reservation) = self.reserve(prefer, prefer_quiet, bulk, &[], &avoid, ceiling)
        else {
            // Nothing under the ceiling. An empty pool is a different failure
            // from a full one — the dialer could not bring a tunnel up — and
            // reporting it as `AtCapacity` would blame the load for the
            // network.
            if self.size() == 0 {
                return Err(OpenError::NoTunnel);
            }
            // Every tunnel carries as many streams as it may, and a pinned pool
            // cannot dial its way out: give a retiring stream a moment before
            // refusing this visitor, so a burst that meets a full pool is
            // served by the streams retiring under it.
            let freed = self.inner.shared.capacity_freed.notified();
            tokio::pin!(freed);
            // Register before the second look, or a retirement landing in
            // between would be lost and this open would sleep out the budget.
            freed.as_mut().enable();
            if self
                .reserve(prefer, prefer_quiet, bulk, &[], &avoid, ceiling)
                .is_none()
            {
                let before = std::time::Instant::now();
                let _ = tokio::time::timeout(crate::transport::pool::CAPACITY_WAIT, freed).await;
                waited = before.elapsed();
            }
            let Some(reservation) = self.reserve(prefer, prefer_quiet, bulk, &[], &avoid, ceiling)
            else {
                // The final refusal: every serving tunnel is at the ceiling,
                // and no stream retired inside the budget. During a handover,
                // this is short-lived placement pressure, not pool saturation.
                if self.inner.state.lock().handover.is_none() {
                    self.report_saturation();
                }
                return Err(OpenError::AtCapacity);
            };
            return self
                .place(
                    service,
                    prefer,
                    prefer_quiet,
                    bulk,
                    placing,
                    waited,
                    reservation,
                    &avoid,
                )
                .await;
        };
        self.place(
            service,
            prefer,
            prefer_quiet,
            bulk,
            placing,
            waited,
            reservation,
            &avoid,
        )
        .await
    }

    /// Complete one placement, reporting it when it was slow.
    ///
    /// `wait_us` is time spent waiting for a stream to retire because every tunnel
    /// was at its ceiling; `place_us` is the whole reservation. Both are evidence
    /// for the one question the visitor's setup asks — is the cost in front of the
    /// stream open or inside it — and neither is read on a healthy open.
    #[expect(
        clippy::too_many_arguments,
        reason = "one open's whole context, read once: what it is for, what it prefers, and
                  what it may not take — a struct here would be built per open to be
                  destructured on the next line"
    )]
    async fn place(
        &self,
        service: Option<crate::protocol::ServiceId>,
        prefer: Option<Carrier>,
        prefer_quiet: bool,
        bulk: bool,
        placing: std::time::Instant,
        waited: std::time::Duration,
        reservation: Reservation,
        avoid: &[usize],
    ) -> Result<StreamLease, OpenError> {
        let elapsed = placing.elapsed();
        if elapsed >= std::time::Duration::from_millis(1) && crate::transport::stats::enabled() {
            tracing::info!(
                pool = %self.inner.shared.key,
                place_us = u64::try_from(elapsed.as_micros()).unwrap_or(u64::MAX),
                wait_us = u64::try_from(waited.as_micros()).unwrap_or(u64::MAX),
                "mhd pool placement"
            );
        }
        self.complete(service, prefer, prefer_quiet, bulk, reservation, avoid)
            .await
    }

    /// The concurrent streams one tunnel of this pool may carry.
    ///
    /// Always strictly below the engine's cap (see
    /// [`crate::transport::pool::TUNNEL_STREAM_CEILING`]): the pool's whole
    /// reason to exist is that a cap hit is fatal to a tunnel, so placement
    /// must make it unreachable.
    fn ceiling(&self) -> usize {
        crate::transport::pool::tunnel_ceiling(self.inner.shared.stream_cap)
    }

    /// Say once, per process, that placement is what refused a visitor: a
    /// pinned pool cannot dial its way out, so the fix is a wider
    /// `[client.data.<carrier>].tunnels`.
    ///
    /// INFO on the first report and DEBUG afterwards — a saturated pool under
    /// load would otherwise repeat the line for every refused visitor — and the
    /// line names the configured count, the ceiling and the key to raise.
    /// Returns which of the two this call was, so a test can pin the once-only
    /// semantics.
    fn report_saturation(&self) -> bool {
        let count = self.inner.state.lock().count;
        let ceiling = self.ceiling();
        let carrier = self.inner.shared.carrier.as_str();
        POOL_SATURATED.report(
            || {
                info!(
                    pool = %self.inner.shared.key,
                    carrier,
                    count,
                    ceiling,
                    "pool-stats: pool at its stream ceiling; raise [client.data.{carrier}].tunnels"
                );
                true
            },
            || {
                // **How long the streams it holds have been held.** `note_held` has
                // accumulated this since the pool existed and no line printed it
                // (`HANDOFF.md` §0): milliseconds means the ceiling is a rate problem,
                // seconds means something holds streams past their request.
                #[expect(
                    clippy::cast_precision_loss,
                    reason = "stream counts are far below 2^53; the same bound as the hold times"
                )]
                let (held_count, held_mean_ms, held_max_ms) = {
                    let state = self.inner.state.lock();
                    let (mut n, mut sum, mut max) = (0u64, 0f64, 0f64);
                    for entry in &state.entries {
                        let (c, mean, hi) = entry.tunnel.counters().held_peek();
                        n += c;
                        sum += mean * c as f64;
                        max = max.max(hi);
                    }
                    (n, if n == 0 { 0.0 } else { sum / n as f64 }, max)
                };
                debug!(
                    pool = %self.inner.shared.key,
                    carrier,
                    count,
                    ceiling,
                    held_count,
                    held_mean_ms,
                    held_max_ms,
                    "pool-stats: pool still at its stream ceiling"
                );
                false
            },
        )
    }

    /// The pool indices of the tunnels named by `ids`, as of now.
    ///
    /// Ids are process-unique and survive a removal while indices shift with
    /// one, so the mapping is taken fresh for every placement rather than
    /// cached. An id whose tunnel is gone simply drops out.
    fn indices_of(&self, ids: &[usize]) -> Vec<usize> {
        if ids.is_empty() {
            return Vec::new();
        }
        let state = self.inner.state.lock();
        state
            .entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| ids.contains(&entry.tunnel.id()))
            .map(|(index, _)| index)
            .collect()
    }

    /// Wait for the growth in flight to end, or for the pool to reach `target`.
    ///
    /// Raced deliberately: the caller re-reads the size after every wake-up,
    /// and a growth that finished between the check and the registration is
    /// caught by the second check (`Notify::notify_waiters` does not remember
    /// a signal).
    async fn await_growth(&self, target: usize) {
        use std::sync::atomic::Ordering;
        let resizing = &self.inner.shared.resizing;
        // The budget is a backstop: a growth either finishes or fails, and a
        // `resizing` flag some panicked task left set must not park an open for
        // ever. On timeout the caller sees the pool's real state.
        let _ = tokio::time::timeout(crate::transport::pool::GROW_WAIT_BUDGET, async {
            loop {
                if self.size() >= target
                    || !resizing.load(Ordering::Acquire)
                    || self
                        .inner
                        .shared
                        .closed
                        .load(std::sync::atomic::Ordering::Relaxed)
                {
                    return;
                }
                let grown = self.inner.shared.grown.notified();
                tokio::pin!(grown);
                // Register *before* the last check: `notify_waiters` remembers
                // nothing, so a wake-up landing between the check and the first
                // poll would otherwise be lost and the caller would sleep until
                // some later resize happened to notify.
                grown.as_mut().enable();
                if self.size() >= target
                    || !resizing.load(Ordering::Acquire)
                    || self
                        .inner
                        .shared
                        .closed
                        .load(std::sync::atomic::Ordering::Relaxed)
                {
                    return;
                }
                grown.await;
            }
        })
        .await;
    }

    /// Reserve the least-loaded tunnel for one open, skipping the tunnels this
    /// request has already tried (the fall-through after a refusal) and — for a
    /// stripe — the ones its group already occupies.
    ///
    /// Synchronous, and the only place placement reads the tunnel list: the
    /// reservation is charged before the first `await` of an open, which is
    /// what makes back-to-back opens land on distinct tunnels — and what makes
    /// a stripe group's concurrent placements spread even when a sibling has
    /// not recorded its tunnel yet.
    fn reserve(
        &self,
        prefer: Option<Carrier>,
        prefer_quiet: bool,
        bulk: bool,
        tried: &[usize],
        avoid: &[usize],
        ceiling: usize,
    ) -> Option<Reservation> {
        let mut state = self.inner.state.lock();
        let loads: Vec<TunnelLoad> = state.entries.iter().map(PoolEntry::load).collect();
        let cursor = state.next_cursor;
        state.next_cursor = cursor.wrapping_add(1);
        let mut order: Vec<usize> = crate::transport::pool::order_candidates(&loads, cursor)
            .into_iter()
            .filter(|index| {
                state
                    .entries
                    .get(*index)
                    .is_some_and(|entry| entry.phase == TunnelPhase::Serving)
            })
            .collect();
        // **The carrier this service's traffic asked for.** A preference, never a
        // constraint: `prefer_carrier` only reorders, and the walk below still
        // falls through every tunnel in turn — so a pool that cannot satisfy it (it
        // rides one carrier, or its member refuses) serves the open exactly as it
        // did before this rule existed.
        // **A probe is one tunnel among the pool's, and placement treats it
        // like any other.** The first cut routed every new stream to the probe
        // tunnel first, so that the probed carrier would carry something; on
        // short-lived traffic that made the comparison a statement about
        // placement rather than about carriers — the incumbents drained while
        // the probe took every new stream, and any probe read "materially
        // more". A probe that carries nothing is now handled where it belongs,
        // by the verdict: below its bytes floor the window holds rather than
        // reverts, and the budget gives the tunnel back.
        // The group's own tunnels first: a stripe takes one its siblings do not
        // have yet, and only when every tunnel is already part of the group (a
        // pool the group cannot spread over) does the exclusion give way — the
        // group must still forward, exactly as it did before it had a name.
        // **A conversational flow's own lane first.** The tunnels no bulk-class
        // stream occupies come before the rest, so an interactive request is queued
        // behind nothing but its own service's traffic. Every other tunnel stays
        // behind them, so the walk still falls through when they are busy, which is
        // what makes this an isolation rather than a constraint.
        if prefer_quiet {
            let (quiet, busy): (Vec<usize>, Vec<usize>) = order.into_iter().partition(|index| {
                state
                    .entries
                    .get(*index)
                    .is_some_and(|entry| entry.tunnel.counters().bulk_streams() == 0)
            });
            order = quiet;
            order.extend(busy);
        }
        // **A bulk open leaves one tunnel free of bulk.** The conversational
        // preference above is only worth something if a bulk-free tunnel exists,
        // and bulk is what takes them all: measured with the pool on the kernel
        // carrier, every tunnel held a bulk stream, placement read
        // `mean_spread=0` (the choice was degenerate), and the interactive tail
        // was 8-13 ms p99 with a 67-80 ms maximum — one TCP tunnel's queue in
        // front of a small flow. So when the session carries something
        // conversational and exactly one serving tunnel is still bulk-free, a
        // bulk open does not take it; with two or more free it may, and a pool of
        // one tunnel is never constrained.
        if bulk && !prefer_quiet && self.inner.shared.carries_conversational() {
            let serving: Vec<usize> = (0..state.entries.len())
                .filter(|index| {
                    state
                        .entries
                        .get(*index)
                        .is_some_and(|entry| entry.phase == TunnelPhase::Serving)
                })
                .collect();
            let free: Vec<usize> = serving
                .iter()
                .copied()
                .filter(|index| {
                    state
                        .entries
                        .get(*index)
                        .is_some_and(|entry| entry.tunnel.counters().bulk_streams() == 0)
                })
                .collect();
            if serving.len() >= 2 && free.len() == 1 {
                let keep = free[0];
                order.retain(|index| *index != keep);
            }
        }
        let carriers: Vec<Carrier> = state.entries.iter().map(|entry| entry.carrier).collect();
        let candidates =
            crate::transport::pool::order_placement(&order, &carriers, tried, avoid, prefer);
        // The least-loaded untried tunnel with pending budget left; when every
        // candidate is at its budget, the least-loaded untried one still takes
        // the open — refusing a visitor outright is worse than queueing it
        // behind the driver's own bounded request queue.
        //
        // The stream ceiling is a hard bound, unlike the pending budget, and it
        // has no fallback: a tunnel at the ceiling is *never* given another
        // stream, however empty the contender list looks. The engine's own cap
        // would take the whole tunnel down, so the pool's answer to a full pool
        // is `open_stream`'s bounded wait and then a typed refusal — not one
        // more stream, which is the mistake that cost a tunnel in the v0.10.0
        // sweep.
        let mut over_budget = None;
        let mut chosen = None;
        for index in candidates.iter().copied() {
            let Some(load) = state.entries.get(index).map(PoolEntry::load) else {
                continue;
            };
            if load.total() >= ceiling {
                continue;
            }
            if load.pending < crate::transport::pool::OPEN_BUDGET {
                chosen = Some(index);
                break;
            }
            over_budget.get_or_insert(index);
        }
        let fallback = chosen.is_none();
        let index = chosen.or(over_budget)?;
        let entry = state.entries.get(index)?;
        entry.tunnel.counters().reserve();
        let load = entry.load();
        // The worst eligible candidate: what the placement rule gave up by not
        // picking it. S1's spread is `worst - best`.
        let worst = order
            .last()
            .and_then(|i| state.entries.get(*i))
            .map_or_else(TunnelLoad::default, PoolEntry::load);
        Some(Reservation {
            index,
            pool: std::sync::Arc::downgrade(&self.inner.shared),
            placement: Placement {
                chosen: index,
                candidates: order.len(),
                best: load,
                worst,
                chosen_load: load,
                fallback,
            },
            tunnel: entry.tunnel.clone(),
        })
    }

    /// Complete one reserved open: the actual `open_stream` on the reserved
    /// tunnel, with the pool's fall-through when it refuses.
    ///
    /// `avoid` is the caller's stripe exclusion, carried into the fall-through
    /// so a refused stripe still prefers a tunnel its group does not have (see
    /// [`Self::open_stream_on_distinct`]).
    ///
    /// `TooManyStreams` means "this tunnel is full", never "the tunnel is
    /// dead": it is counted as a refusal and the open falls through to the
    /// next candidate. The placement ceiling keeps every tunnel strictly below
    /// the engine's cap precisely so this path stays rare — the vendored engine
    /// logs an unguarded `error!` on a cap hit, and `tests/log_budget_test.rs`
    /// fails a healthy run with one ERROR.
    async fn complete(
        &self,
        service: Option<crate::protocol::ServiceId>,
        prefer: Option<Carrier>,
        prefer_quiet: bool,
        bulk: bool,
        reservation: Reservation,
        avoid: &[usize],
    ) -> Result<StreamLease, OpenError> {
        let started = std::time::Instant::now();
        let Reservation {
            index,
            pool,
            mut placement,
            tunnel,
        } = reservation;
        let counters = std::sync::Arc::clone(tunnel.counters());
        let opening = std::time::Instant::now();
        let opened = tunnel.open_stream().await;
        // **The last unsplit interval on a visitor's arrival.** Placement, the
        // pool's reservation and the carrier's own write are each measured and each
        // read fast; what is left is this call, and a round trip hiding inside it
        // would explain a pairing that costs two of them (`HANDOFF-archive.md` §4.303).
        if crate::transport::stats::enabled()
            && let Ok(_) = &opened
            && opening.elapsed() >= std::time::Duration::from_millis(1)
        {
            tracing::info!(
                pool = %self.inner.shared.key,
                tunnel = index,
                open_us = u64::try_from(opening.elapsed().as_micros()).unwrap_or(u64::MAX),
                "mhd tunnel open_stream took a millisecond or more"
            );
        }
        match opened {
            Ok(stream) => {
                counters.charge();
                // `chosen_load` is what the tunnel looks like *after* its open;
                // `best` stays the candidate snapshot the placement compared
                // against `worst`, or the spread `worst - best` would be
                // measured against a value the open itself changed (it went
                // negative on a single-tunnel pool, which is what caught this).
                placement.chosen_load = counters.load();
                PlacementStats::record(placement, started.elapsed(), None);
                Ok(stamp_lease(
                    service,
                    bulk,
                    started,
                    stream,
                    tunnel.id(),
                    counters,
                    pool,
                ))
            }
            Err(e) => {
                counters.release();
                debug!(
                    pool = %self.inner.shared.key,
                    tunnel = index,
                    "pool-stats: tunnel refused an open: {e}"
                );
                let note = if matches!(e, LaneError::Busy) {
                    // A cap hit is a refusal of this open, never a death:
                    // record it and report it back to the caller.
                    PlacementStats::record(placement, started.elapsed(), Some("too_many_streams"));
                    return Err(OpenError::Refused(e));
                } else {
                    if matches!(e, LaneError::Closed) {
                        // A tunnel died, so a retried growth is meaningful
                        // again: cut the failed-growth hold short (D14). The
                        // tunnel itself is marked dead here rather than left
                        // for the maintenance tick: the driver task may be
                        // parked on a socket that will never wake, and until
                        // the reap runs, placement keeps choosing it.
                        tunnel.mark_dead();
                        self.release_growth_hold();
                    }
                    "fallback"
                };
                // Fall through to the next candidate: a dead driver returns
                // `Closed` immediately, so this is a bounded scan.
                let mut last = e;
                let mut tried = vec![index];
                let ceiling = self.ceiling();
                while let Some(mut next) =
                    self.reserve(prefer, prefer_quiet, bulk, &tried, avoid, ceiling)
                {
                    tried.push(next.index);
                    next.placement.fallback = true;
                    match next.tunnel.open_stream().await {
                        Ok(stream) => {
                            let counters = std::sync::Arc::clone(next.tunnel.counters());
                            counters.charge();
                            next.placement.chosen_load = counters.load();
                            PlacementStats::record(
                                next.placement,
                                started.elapsed(),
                                Some("fallback"),
                            );
                            return Ok(stamp_lease(
                                service,
                                bulk,
                                started,
                                stream,
                                next.tunnel.id(),
                                counters,
                                next.pool,
                            ));
                        }
                        Err(e) => {
                            next.tunnel.counters().release();
                            if matches!(e, LaneError::Closed) {
                                // Another dead tunnel: same as above (D14).
                                next.tunnel.mark_dead();
                                self.release_growth_hold();
                            }
                            last = e;
                        }
                    }
                }
                PlacementStats::record(placement, started.elapsed(), Some(note));
                Err(OpenError::Refused(last))
            }
        }
    }

    /// Add one tunnel.
    async fn grow(&self, reason: GrowReason) {
        use std::sync::atomic::Ordering;
        if self.inner.shared.resizing.swap(true, Ordering::AcqRel) {
            return;
        }
        // **A growth is the one part of a fresh connection that happens once per
        // burst, not once per connection.** If a visitor's p99 is wide only when
        // sixteen arrive at once, this is where it comes from: the pool dialling a
        // tunnel while opens wait on the empty-pool path. Timed so the claim can be
        // checked instead of assumed.
        let growing = std::time::Instant::now();
        let size_before = self.size();
        let result = self.grow_locked(reason).await;
        let took = growing.elapsed();
        crate::transport::stats::note_pool_grow(took);
        if crate::transport::stats::enabled() {
            info!(
                pool = %self.inner.shared.key,
                size_before,
                size_after = self.size(),
                grow_us = u64::try_from(took.as_micros()).unwrap_or(u64::MAX),
                "mhd pool growth"
            );
        }
        self.inner.shared.resizing.store(false, Ordering::Release);
        // Whoever waited on an empty pool re-reads the size here and either
        // places its open or fails on its own.
        self.inner.shared.grown.notify_waiters();
        match result {
            Ok(()) => {
                if reason == GrowReason::Mix {
                    self.inner
                        .shared
                        .mix_gate
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .note_reshape(std::time::Instant::now());
                }
                *self.lock_grow_failure() = None;
                GROW_REFUSED.clear();
            }
            Err(e) => {
                // D14: a refusal stops growth. Without the stamp below the
                // maintenance tick would retry every 50 ms — a dial storm
                // against the server's accept path, which is what the
                // `max_tunnels` valve exists to prevent.
                *self.lock_grow_failure() = Some(std::time::Instant::now());
                // One line the first time (an operator who set the valve wants
                // to know it is biting, and a server-side outage is visible on
                // the control channel), then DEBUG: this can repeat per attempt.
                let pool = self.inner.shared.key.clone();
                GROW_REFUSED.report(
                    || info!(pool = %pool, "pool-stats: growth refused, holding off: {e}"),
                    || debug!(pool = %pool, "pool-stats: could not grow the tunnel pool: {e}"),
                );
            }
        }
    }

    /// The failed-growth stamp, with a poisoned lock treated as "no stamp"
    /// (the pool's own state is what matters; a panic elsewhere must not turn
    /// a policy into a panic).
    fn lock_grow_failure(&self) -> std::sync::MutexGuard<'_, Option<std::time::Instant>> {
        self.inner
            .shared
            .grow_failed_at
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Whether a failed growth still holds the pool back (D14).
    fn growth_held_off(&self) -> bool {
        self.lock_grow_failure()
            .is_some_and(|at| at.elapsed() < crate::transport::pool::GROW_FAILURE_COOLDOWN)
    }

    /// A tunnel died (or one was removed): a retry is meaningful again, so the
    /// failed-growth hold is cut short (D14).
    fn release_growth_hold(&self) {
        *self.lock_grow_failure() = None;
    }

    async fn grow_locked(&self, reason: GrowReason) -> Result<(), String> {
        use std::sync::atomic::Ordering;
        if self.inner.shared.closed.load(Ordering::Relaxed) {
            return Err("the pool is closed".to_owned());
        }
        let Some(dial) = self.inner.dial.clone() else {
            return Err("the pool has no dialer".to_owned());
        };
        // The configured count is a promise: ordinary repair stops there, and only
        // a mix that is owed a second carrier raises the ceiling, by at most
        // `SPARE_MAX`.
        let (size, count, spare) = {
            let state = self.inner.state.lock();
            // A spare is only added on the gate's terms; a repair dial (the
            // pool short of its count) is never held back by the dampers.
            let spare = match reason {
                GrowReason::Mix => self.inner.spare_owed_now(&state.entries, state.count),
                GrowReason::Repair => self.inner.spare_owed(&state.entries, state.count),
            };
            (state.entries.len(), state.count, spare)
        };
        let limit = if spare.is_some() {
            count.saturating_add(crate::transport::pool::SPARE_MAX)
        } else {
            count
        };
        if size >= limit {
            return Err(format!("already at the configured tunnel count ({count})"));
        }
        // A deliberate replacement follows the requested target even when the
        // endpoint choice has not committed yet; ordinary repairs follow the
        // current preference, including a fallback that happened mid-dial — and,
        // when this session carries both kinds of service, the carrier the mix is
        // short of rather than the endpoint's one answer for both.
        let wanted = {
            let state = self.inner.state.lock();
            let total = state.count;
            state
                .handover
                .as_ref()
                .filter(|handover| handover.phase == HandoverPhase::Dialing)
                .map_or_else(
                    || self.inner.wanted_carrier(&state.entries, total),
                    |handover| handover.target,
                )
        };
        let (tunnel, shutdown) = dial(wanted).await?;
        let mut state = self.inner.state.lock();
        let limit = if spare.is_some() {
            state
                .count
                .saturating_add(crate::transport::pool::SPARE_MAX)
        } else {
            state.count
        };
        if state.entries.len() >= limit {
            return Err("the pool reached its configured tunnel count while dialing".to_owned());
        }
        let from = state.entries.len();
        state.entries.push(PoolEntry {
            carrier: wanted,
            phase: TunnelPhase::Serving,
            tunnel,
            _shutdown: shutdown,
        });
        if state.handover.as_ref().is_some_and(|handover| {
            handover.phase == HandoverPhase::Dialing
                && state
                    .entries
                    .iter()
                    .filter(|entry| entry.carrier == handover.target)
                    .count()
                    >= 1
        }) {
            state.handover = None;
        }
        let to = state.entries.len();
        drop(state);
        self.inner.shared.grows.fetch_add(1, Ordering::Relaxed);
        self.inner.shared.push_event(PoolEvent {
            grow: true,
            reason: reason.as_str(),
            from,
            to,
        });
        // A repair is a lifecycle event: one INFO line per size change. The
        // carrier named is the one the new tunnel actually rides (`wanted`) —
        // the pool's birth carrier would hide a handover's replacement (and
        // did: a switched run read `carrier="mhd"` for every repair while the
        // truth lived only in the pool-stats timeline).
        // The two causes are different news and different timeline entries:
        // `repair` is a failure (a tunnel was lost), `mix` is optimisation
        // convergence (the split moved and the pool followed). The reasons
        // are what separates them in the `+repair` / `+mix` timeline.
        match reason {
            GrowReason::Repair => info!(
                pool = %self.inner.shared.key,
                carrier = wanted.as_str(),
                reason = reason.as_str(),
                from,
                to,
                "pool-stats: tunnel pool repaired"
            ),
            GrowReason::Mix => info!(
                pool = %self.inner.shared.key,
                carrier = wanted.as_str(),
                reason = reason.as_str(),
                from,
                to,
                "pool-stats: the carrier mix added a tunnel on the short carrier"
            ),
        }
        Ok(())
    }

    /// Remove every tunnel whose driver has ended.
    ///
    /// A dead tunnel is removed whatever it carries: the alternative (a
    /// removal gated on the whole pool being quiet) keeps a corpse — and its
    /// slot against the configured count — in the pool for as long as one
    /// stream outlives its connection, while placement keeps handing the
    /// corpse new opens, every one of which fails with `Closed`.
    ///
    /// Reaping is therefore not policy: it has no idle or cooldown gate
    /// and the dead tunnel's load is irrelevant (those streams are already
    /// broken). What it owes the pool afterwards is a replacement — the repair
    /// tick dials one for every missing member, whether or not the corpse was
    /// carrying — and D14's dial hold is released, because a death is the event
    /// that makes a retry meaningful.
    fn reap_dead(&self) -> bool {
        let (from, to, died_carrying) = {
            let mut state = self.inner.state.lock();
            if state.entries.iter().all(|e| e.tunnel.is_alive()) {
                return false;
            }
            let from = state.entries.len();
            let mut died_carrying = 0usize;
            let mut index = 0;
            while index < state.entries.len() {
                if state.entries[index].tunnel.is_alive() {
                    index += 1;
                } else {
                    // A death while it was *carrying* is evidence about the
                    // path; one that never moved a byte is a connection that
                    // went away before it was asked to do anything. **Both
                    // counters, not the stream count**: a stream that breaks
                    // with its tunnel is dropped by its caller, so by the time
                    // the tick reaps the corpse the slot count is usually back
                    // to zero — measured, the first version of this rule read
                    // 13 deaths as zero and never fired (HANDOFF.md, "the
                    // carrier-policy validation").
                    let counters = state.entries[index].tunnel.counters();
                    let relaxed = std::sync::atomic::Ordering::Relaxed;
                    if counters.delivered.load(relaxed) > 0 || counters.written.load(relaxed) > 0 {
                        died_carrying += 1;
                    }
                    // Dropping the entry drops the driver's shutdown sender:
                    // whatever the task was still doing ends here.
                    state.entries.remove(index);
                }
            }
            (from, state.entries.len(), died_carrying)
        };
        #[cfg(feature = "client")]
        if died_carrying > 0 && self.inner.shared.death_rule_enabled {
            let mut deaths = self
                .inner
                .shared
                .deaths
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            for _ in 0..died_carrying {
                deaths.push(std::time::Instant::now());
            }
        }
        self.release_growth_hold();
        if to < from {
            self.inner
                .shared
                .shrinks
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        self.inner.shared.push_event(PoolEvent {
            grow: false,
            reason: ShrinkReason::Dead.as_str(),
            from,
            to,
        });
        // A death is a lifecycle event: one INFO line per size change. It is
        // not a shrink — a pinned pool replaces what it lost, and the repair
        // that follows is logged as the establishment it is.
        info!(
            pool = %self.inner.shared.key,
            carrier = self.inner.shared.carrier.as_str(),
            reason = ShrinkReason::Dead.as_str(),
            from,
            to,
            "pool-stats: tunnel pool reaped dead tunnels"
        );
        true
    }

    /// Judge the tunnels that died carrying traffic: a carrier whose tunnels
    /// keep dying under a load it accepted is the wrong carrier **for this
    /// path**, and the pool leaves it.
    ///
    /// This is the one part of the carrier policy that needs no volume, no
    /// window of peer reports and no probe: a death is a fact the pool already
    /// records, and the measurement says it separates the two classes cleanly
    /// — 2-6 deaths per stage on the policed path, none at all on the 5 %-loss
    /// path or on the clean path either side
    /// ([`CARRIER_DEATH_THRESHOLD`]). It is also what the *fallback* would
    /// eventually do — every repair dials the carrier the endpoint chose — but
    /// the fallback waits for a dial to fail, and the service is broken for as
    /// long as that takes. Moving the choice here means the repair that follows
    /// the next death dials the other carrier.
    ///
    /// **It costs no handover.** The tunnels it convicts are already gone, so
    /// there is nothing to drain and nothing to probe: the next dial simply
    /// rides the other carrier.
    #[cfg(feature = "client")]
    fn carrier_death_step(&self) {
        if !self.inner.shared.death_rule_enabled {
            return;
        }
        // One-sided by construction: the pool rides mhd (a TCP pool has no
        // other carrier to try), and a forced carrier is the run's answer.
        if self.inner.shared.carrier != Carrier::Mhd
            || crate::transport::carrier::forced_carrier().is_some()
        {
            return;
        }
        let (burst, drift) = {
            let mut deaths = self
                .inner
                .shared
                .deaths
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            // The longer window keeps the shorter one's evidence: a burst is a
            // subset of a drift, and pruning to thirty seconds first would make
            // the two-minute count unable to see its own first death.
            deaths.retain(|at| at.elapsed() <= CARRIER_DEATH_DRIFT_WINDOW);
            let burst = deaths
                .iter()
                .filter(|at| at.elapsed() <= CARRIER_DEATH_WINDOW)
                .count();
            (burst, deaths.len())
        };
        // A burst is the carrier failing outright; a drift is the same verdict
        // at a rate a path that works never reaches.
        let (deaths, window) = if burst >= CARRIER_DEATH_THRESHOLD {
            (burst, CARRIER_DEATH_WINDOW)
        } else if drift >= CARRIER_DEATH_DRIFT {
            (drift, CARRIER_DEATH_DRIFT_WINDOW)
        } else {
            return;
        };
        let Some(choice) = self.inner.shared.carrier_choice.as_deref() else {
            return;
        };
        let why = format!("{deaths} of its tunnels died while carrying traffic within {window:?}");
        // `prefer` refuses inside the switch cooldown and when the choice has
        // already moved; both are answers, so the window is closed either way —
        // keeping the deaths would only make every later tick ask again.
        choice.prefer(Carrier::Tcp, &why);
        self.inner
            .shared
            .deaths
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
    }

    /// Judge the carrier on **how many streams it finishes**: the one signal
    /// both carriers produce (see [`CARRIER_RATE_DEGRADED_PCT`]).
    ///
    /// mhd's own counters describe mhd; a TCP tunnel's retransmits stay in the
    /// kernel; the least-loaded placement equalises carried bytes, so a pool's
    /// per-tunnel bytes cannot say which carrier is better. What both carriers
    /// do report is the streams they finished — and on the `udp_shaped` policer
    /// that figure separates them cleanly (234.7 a second clean against 176.0
    /// under the policer for mhd, 234.8 against 235.0 for TCP).
    ///
    /// The comparison is against this pool's **own** recent best, not against
    /// the other carrier, because a pool rides one carrier: the other carrier's
    /// rate is not available to compare with at the moment the decision has to
    /// be made.
    #[cfg(feature = "client")]
    fn carrier_rate_step(&self) {
        if !self.inner.shared.rate_rule_enabled {
            return;
        }
        if self.inner.shared.carrier != Carrier::Mhd
            || crate::transport::carrier::forced_carrier().is_some()
        {
            return;
        }
        let tick = self
            .inner
            .shared
            .rate_tick
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            .wrapping_add(1);
        if !tick.is_multiple_of(CARRIER_RULE_WINDOW_TICKS) {
            return;
        }
        // The pool's own cumulative total, not its tunnels' sum: a repair
        // resets a tunnel's counter, and that made every window on a path that
        // loses tunnels read as zero.
        let finished = self
            .inner
            .shared
            .done_streams
            .load(std::sync::atomic::Ordering::Relaxed);
        let verdict = {
            let mut rate = self
                .inner
                .shared
                .rate
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let window = finished.saturating_sub(rate.finished);
            rate.finished = finished;
            if window < CARRIER_RATE_MIN_PER_WINDOW {
                // Too few completions to judge: neither the baseline nor the
                // streak moves, because a quiet second says nothing about the
                // carrier.
                return;
            }
            rate.recent.push_back(window);
            while rate.recent.len() > CARRIER_RATE_BASELINE_WINDOWS {
                rate.recent.pop_front();
            }
            let best = rate.recent.iter().copied().max().unwrap_or(window);
            #[expect(
                clippy::cast_precision_loss,
                reason = "a window's stream count is far below 2^53"
            )]
            let floor = best as f64 * CARRIER_RATE_DEGRADED_PCT / 100.0;
            #[expect(
                clippy::cast_precision_loss,
                reason = "a window's stream count is far below 2^53"
            )]
            let losing = (window as f64) < floor;
            if !losing {
                rate.streak = 0;
                return;
            }
            rate.streak += 1;
            if rate.streak < CARRIER_RATE_CONFIRM {
                return;
            }
            rate.streak = 0;
            Some((window, best))
        };
        let Some((window, best)) = verdict else {
            return;
        };
        let Some(choice) = self.inner.shared.carrier_choice.as_deref() else {
            return;
        };
        let why = format!(
            "it finished {window} streams in a window against its own {best} a moment before"
        );
        if choice.prefer(Carrier::Tcp, &why) {
            // The baseline belonged to the carrier that was losing.
            self.inner
                .shared
                .rate
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .recent
                .clear();
        }
    }

    /// The maintenance tick, in repair form.
    ///
    /// A pinned pool has exactly one thing to reconcile: how many tunnels it
    /// holds against how many it was configured to hold. A dead one is reaped
    /// and replaced in the same tick — that is *repair*, not growth, and it is
    /// the only establishment that happens after service start. Everything
    /// else that used to live here (grow on load, grow for a stripe group,
    /// grow to the UDP floor, shrink when idle) is gone: capacity is a function
    /// of configuration, so it cannot depend on what the pool was doing a
    /// minute ago.
    async fn maintain(&self) {
        if self
            .inner
            .shared
            .closed
            .load(std::sync::atomic::Ordering::Relaxed)
        {
            return;
        }
        #[cfg(feature = "client")]
        self.diagnostic_handover();
        #[cfg(feature = "client")]
        self.carrier_rule_step();
        #[cfg(feature = "client")]
        self.delivery_guard_step();
        self.reap_dead();
        #[cfg(feature = "client")]
        self.carrier_death_step();
        #[cfg(feature = "client")]
        self.carrier_rate_step();
        // **One pool-size change per tick.** A convergence step is a trim and a
        // dial, and doing both in the same tick makes the pool bounce between two
        // sizes while the split moves — visible in `size` against `count` and
        // worth nothing. The next tick is 50 ms away.
        let trimmed = self.trim_step();
        self.handover_step();
        if !trimmed {
            self.repair().await;
        }
    }

    /// Give the mix's spare tunnel back once the over-represented carrier has
    /// one to spare.
    ///
    /// The spare is taken by [`Self::repair`] and this is its only way home: a
    /// tunnel of the carrier the mix has too many of is removed when it holds no
    /// stream, no reserved open and no pinned UDP peer, which is the same
    /// emptiness test every other move uses. Nothing that is carrying traffic is
    /// ever removed — a live stream finishes on the tunnel it started on.
    ///
    /// If no such tunnel is idle the pool keeps the spare and stays wide: a
    /// pool up to `SPARE_MAX` over its configured count is bounded, visible in
    /// `size` against `count`, and strictly better than a mix that can never be
    /// reached.
    ///
    /// A trim is optimisation convergence, so the [`MixGate`] decides when the
    /// target may be acted on: an idle over-represented tunnel is given back at
    /// most once per reshape cooldown, and only for a target that held through
    /// its dwell. Failure repair (a dead tunnel) never comes through here.
    fn trim_step(&self) -> bool {
        let mut state = self.inner.state.lock();
        let count = state.count;
        if state.entries.len() <= count {
            return false;
        }
        let Some((mhd_target, tcp_target)) = self.inner.reshape_target(count) else {
            return false;
        };
        // While the mix is still owed a tunnel on the short carrier, keep the
        // spare: giving an over-represented tunnel back before the short side
        // has caught up is what made a converging pool bounce `7 -> 8 -> 7`
        // (issue #13). At the `SPARE_MAX` ceiling no spare is owed either, so
        // the idle over-represented tunnels are given back there and the pool
        // stays wide until the target is reached, then settles to its count.
        if TunnelPoolInner::spare_for_target(&state.entries, count, Some((mhd_target, tcp_target)))
            .is_some()
        {
            return false;
        }
        let mhd = state
            .entries
            .iter()
            .filter(|entry| entry.carrier == Carrier::Mhd)
            .count();
        let tcp = state.entries.len().saturating_sub(mhd);
        let over = if mhd > mhd_target {
            Carrier::Mhd
        } else if tcp > tcp_target {
            Carrier::Tcp
        } else {
            return false;
        };
        let pins = self.inner.pins.counts();
        let Some(index) = state.entries.iter().position(|entry| {
            entry.carrier == over
                && entry.phase == TunnelPhase::Serving
                && entry.load().streams == 0
                && entry.load().pending == 0
                && pins.get(&entry.tunnel.id()).copied().unwrap_or(0) == 0
        }) else {
            return false;
        };
        let from = state.entries.len();
        let entry = state.entries.remove(index);
        let to = state.entries.len();
        drop(entry);
        drop(state);
        self.inner
            .shared
            .mix_gate
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .note_reshape(std::time::Instant::now());
        self.inner
            .shared
            .shrinks
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.inner.shared.push_event(PoolEvent {
            grow: false,
            reason: ShrinkReason::Mix.as_str(),
            from,
            to,
        });
        info!(
            pool = %self.inner.shared.key,
            carrier = over.as_str(),
            reason = ShrinkReason::Mix.as_str(),
            from, to,
            "pool-stats: the mix converged; giving the spare tunnel back"
        );
        true
    }

    /// Dial until the pool holds its configured count again.
    ///
    /// One dial per call, guarded by the same resize flag a cold open used: the
    /// next tick continues where this one stopped, and a refusal (the server's
    /// valve, an unreachable endpoint) holds the pool back for
    /// [`crate::transport::pool::GROW_FAILURE_COOLDOWN`] rather than letting a
    /// 50 ms tick become a dial storm.
    async fn repair(&self) {
        let (size, count, spare) = {
            let state = self.inner.state.lock();
            // Only a spare the reshape gate allows can raise the ceiling; a
            // pool short of its count is repaired at once either way.
            let spare = self.inner.spare_owed_now(&state.entries, state.count);
            (state.entries.len(), state.count, spare)
        };
        let limit = if spare.is_some() {
            count.saturating_add(crate::transport::pool::SPARE_MAX)
        } else {
            count
        };
        if size >= limit || self.growth_held_off() {
            return;
        }
        // The cause is the reason the identity is: a pool short of its count
        // is repairing a failure; a pool at its count that adds a spare is
        // converging on a carrier mix. The two must not be conflated in the
        // logs or the +repair / +mix timeline (issue #13).
        let reason = if size < count {
            GrowReason::Repair
        } else {
            GrowReason::Mix
        };
        self.grow(reason).await;
    }

    /// Start the per-pool maintenance task; it exits with the pool.
    fn spawn_maintenance(&self) {
        let weak = std::sync::Arc::downgrade(&self.inner);
        // The pool's own `alive` handle, held weakly: this task is one of the
        // two references, so `strong_count == 1` means the session (and every
        // service) has let the pool go.
        let alive = std::sync::Arc::downgrade(&self.inner.shared.alive);
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(crate::transport::pool::MAINTAIN_INTERVAL);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tick.tick().await;
                let Some(inner) = weak.upgrade() else { break };
                let Some(_alive) = alive.upgrade() else { break };
                if inner
                    .shared
                    .closed
                    .load(std::sync::atomic::Ordering::Relaxed)
                {
                    break;
                }
                let pool = TunnelPool { inner };
                pool.maintain().await;
            }
        });
    }
}

/// A refused growth: INFO once per process, DEBUG after (the maintenance tick
/// re-attempts it, so it can repeat — see `GROW_FAILURE_COOLDOWN`).
static GROW_REFUSED: crate::logging::RepeatNotice = crate::logging::RepeatNotice::new();

/// A pool whose every tunnel is at its stream ceiling and whose count is
/// already established: the one refusal a pinned pool cannot dial its way out
/// of, so it is worth one INFO line naming the key to raise. INFO once per
/// process, DEBUG afterwards — see [`TunnelPool::report_saturation`].
static POOL_SATURATED: crate::logging::RepeatNotice = crate::logging::RepeatNotice::new();

/// Every live pool of this process, weak: the integration suite reads the
/// pool's own state here instead of guessing it from the telemetry text, and
/// the registry itself never keeps a pool alive.
static LIVE_POOLS: std::sync::OnceLock<std::sync::Mutex<Vec<std::sync::Weak<TunnelPoolInner>>>> =
    std::sync::OnceLock::new();

/// A snapshot of every live pool, for tests and diagnostics.
#[doc(hidden)]
#[must_use]
pub fn live_pools() -> Vec<PoolSnapshot> {
    let registry = LIVE_POOLS.get_or_init(|| std::sync::Mutex::new(Vec::new()));
    let mut guard = registry
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    guard.retain(|w| {
        w.upgrade().is_some_and(|inner| {
            !inner
                .shared
                .closed
                .load(std::sync::atomic::Ordering::Relaxed)
        })
    });
    guard
        .iter()
        .filter_map(std::sync::Weak::upgrade)
        .map(|inner| TunnelPool { inner }.snapshot_wait())
        .collect()
}

/// The S1 placement observation: `MOLEHILL_PLACEMENT_STATS=1`.
///
/// Aggregated, once-guarded and one DEBUG line per second per process. A
/// per-placement line would be one syscall per data channel and, at INFO,
/// would break the log-budget gate (zero WARN/ERROR, a bounded number of INFO
/// lines and at most three repeats of any message shape on a healthy run).
mod placement_stats {
    use std::sync::atomic::{AtomicU64, Ordering};

    /// One placement, as it happened.
    #[derive(Debug, Clone, Copy)]
    pub(super) struct Record {
        pub(super) candidates: usize,
        pub(super) chosen_streams: usize,
        pub(super) chosen_pending: usize,
        pub(super) best_total: usize,
        pub(super) worst_total: usize,
        pub(super) fallback: bool,
        pub(super) micros: u64,
    }

    /// The process-wide accumulator.
    struct Accumulator {
        placements: AtomicU64,
        fallbacks: AtomicU64,
        candidates: AtomicU64,
        chosen_streams: AtomicU64,
        chosen_pending: AtomicU64,
        best_total: AtomicU64,
        worst_total: AtomicU64,
        micros: AtomicU64,
        max_micros: AtomicU64,
    }

    impl Accumulator {
        const fn new() -> Self {
            Self {
                placements: AtomicU64::new(0),
                fallbacks: AtomicU64::new(0),
                candidates: AtomicU64::new(0),
                chosen_streams: AtomicU64::new(0),
                chosen_pending: AtomicU64::new(0),
                best_total: AtomicU64::new(0),
                worst_total: AtomicU64::new(0),
                micros: AtomicU64::new(0),
                max_micros: AtomicU64::new(0),
            }
        }

        fn record(&self, r: Record) {
            self.placements.fetch_add(1, Ordering::Relaxed);
            if r.fallback {
                self.fallbacks.fetch_add(1, Ordering::Relaxed);
            }
            self.candidates
                .fetch_add(r.candidates as u64, Ordering::Relaxed);
            self.chosen_streams
                .fetch_add(r.chosen_streams as u64, Ordering::Relaxed);
            self.chosen_pending
                .fetch_add(r.chosen_pending as u64, Ordering::Relaxed);
            self.best_total
                .fetch_add(r.best_total as u64, Ordering::Relaxed);
            self.worst_total
                .fetch_add(r.worst_total as u64, Ordering::Relaxed);
            self.micros.fetch_add(r.micros, Ordering::Relaxed);
            self.max_micros.fetch_max(r.micros, Ordering::Relaxed);
        }

        /// Take the interval's aggregates (all but the two cumulative
        /// counters, which the caller diffs).
        fn drain(&self) -> Record {
            // The interval's aggregates are small (at most one second of
            // placements), so narrowing is total in practice; `try_from` keeps
            // it honest on a 32-bit target instead of truncating silently.
            fn narrow(v: u64) -> usize {
                usize::try_from(v).unwrap_or(usize::MAX)
            }
            Record {
                candidates: narrow(self.candidates.swap(0, Ordering::Relaxed)),
                chosen_streams: narrow(self.chosen_streams.swap(0, Ordering::Relaxed)),
                chosen_pending: narrow(self.chosen_pending.swap(0, Ordering::Relaxed)),
                best_total: narrow(self.best_total.swap(0, Ordering::Relaxed)),
                worst_total: narrow(self.worst_total.swap(0, Ordering::Relaxed)),
                fallback: false,
                micros: self.micros.swap(0, Ordering::Relaxed),
            }
        }

        fn totals(&self) -> (u64, u64, u64) {
            (
                self.placements.load(Ordering::Relaxed),
                self.fallbacks.load(Ordering::Relaxed),
                self.max_micros.load(Ordering::Relaxed),
            )
        }
    }

    static ACC: Accumulator = Accumulator::new();

    /// `true` when `MOLEHILL_PLACEMENT_STATS=1` is set in the environment.
    pub(super) fn enabled() -> bool {
        static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *ON.get_or_init(|| crate::logging::env_switch("MOLEHILL_PLACEMENT_STATS"))
    }

    /// Record one placement, spawning the reporter on first use.
    pub(super) fn record(r: Record) {
        static SPAWNED: std::sync::Once = std::sync::Once::new();
        ACC.record(r);
        SPAWNED.call_once(|| {
            tokio::spawn(async {
                let mut tick = tokio::time::interval(std::time::Duration::from_secs(1));
                tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                let mut seen_placements = 0u64;
                let mut seen_fallbacks = 0u64;
                loop {
                    tick.tick().await;
                    let (placements, fallbacks, max_micros) = ACC.totals();
                    let interval = placements.saturating_sub(seen_placements);
                    if interval == 0 {
                        continue;
                    }
                    let interval_fallbacks = fallbacks.saturating_sub(seen_fallbacks);
                    seen_placements = placements;
                    seen_fallbacks = fallbacks;
                    let r = ACC.drain();
                    // The spread is the S1 question: what a placement rule can
                    // win. `mean_spread` is the average gap, in stream slots,
                    // between the best and the worst candidate at the instant a
                    // placement was made — near zero means the choice is worth
                    // nothing and no smarter rule should be written.
                    let mean_spread =
                        (r.worst_total.saturating_sub(r.best_total)) as u64 / interval.max(1);
                    // INFO, like every other opt-in telemetry switch: enabling
                    // the switch is the consent, and a line an operator has to
                    // raise `RUST_LOG` to see never reaches a results file.
                    tracing::info!(
                        placements = interval,
                        fallbacks = interval_fallbacks,
                        candidates = r.candidates,
                        chosen_streams = r.chosen_streams,
                        chosen_pending = r.chosen_pending,
                        best_total = r.best_total,
                        worst_total = r.worst_total,
                        mean_spread,
                        mean_us = r.micros / interval,
                        max_us = max_micros,
                        "placement-stats: aggregate of the last interval"
                    );
                }
            });
        });
    }
}

/// The placement recorder: a zero-sized handle (the state is process-wide and
/// the whole path short-circuits when the switch is off).
#[derive(Clone, Copy, Default)]
struct PlacementStats;

impl PlacementStats {
    fn record(placement: Placement, elapsed: std::time::Duration, note: Option<&'static str>) {
        if !placement_stats::enabled() {
            return;
        }
        let micros = u64::try_from(elapsed.as_micros()).unwrap_or(u64::MAX);
        placement_stats::record(placement_stats::Record {
            candidates: placement.candidates,
            chosen_streams: placement.chosen_load.streams,
            chosen_pending: placement.chosen_load.pending,
            best_total: placement.best.total(),
            worst_total: placement.worst.total(),
            fallback: note.is_some() || placement.fallback,
            micros,
        });
    }
}

/// The S1 pool observation: `MOLEHILL_POOL_STATS=1`.
///
/// One INFO line per live pool per second, plus the timeline of size changes.
/// Once-guarded and session-owned: the reporter holds `Weak` references, so it
/// reports every pool this process creates and exits when they are gone — the
/// mistake `spawn_framing_stats` makes (one line per tunnel per process) is not
/// repeated here.
mod pool_stats {
    use super::{TunnelPool, TunnelPoolInner};
    use std::sync::{Arc, Mutex, OnceLock, Weak};

    static REGISTRY: OnceLock<Mutex<Vec<Weak<TunnelPoolInner>>>> = OnceLock::new();

    /// Whether the reporter task is running. A `Mutex<bool>` rather than a
    /// `Once`: a process can close every pool and then open a new one (a
    /// session reconnect shuts the old pool down), and the reporter has to
    /// come back for it.
    static RUNNING: Mutex<bool> = Mutex::new(false);

    /// `true` when `MOLEHILL_POOL_STATS=1` is set in the environment.
    pub(super) fn enabled() -> bool {
        static ON: OnceLock<bool> = OnceLock::new();
        *ON.get_or_init(|| crate::logging::env_switch("MOLEHILL_POOL_STATS"))
    }

    fn registry() -> &'static Mutex<Vec<Weak<TunnelPoolInner>>> {
        REGISTRY.get_or_init(|| Mutex::new(Vec::new()))
    }

    /// Register one pool, spawning the reporter on the first registration.
    pub(super) fn register(inner: &Arc<TunnelPoolInner>) {
        if !enabled() {
            return;
        }
        // The flag is taken before the pool is published and held across the
        // push: the reporter clears it under the same lock only after seeing
        // the registry empty, so a pool that arrives in between is either
        // seen by the running reporter or starts a new one — never missed.
        let mut running = RUNNING
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let spawn = !*running;
        if spawn {
            *running = true;
        }
        registry()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(Arc::downgrade(inner));
        drop(running);
        if spawn {
            tokio::spawn(async {
                let mut tick = tokio::time::interval(std::time::Duration::from_secs(1));
                tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                loop {
                    tick.tick().await;
                    let pools: Vec<Arc<TunnelPoolInner>> = {
                        let mut guard = registry()
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        // A shut-down pool is not reported: its session is
                        // gone and a live task holding its clone is exactly
                        // the ghost the shutdown exists to retire.
                        guard.retain(|w| {
                            w.upgrade().is_some_and(|inner| {
                                !inner
                                    .shared
                                    .closed
                                    .load(std::sync::atomic::Ordering::Relaxed)
                            })
                        });
                        guard.iter().filter_map(Weak::upgrade).collect()
                    };
                    if pools.is_empty() {
                        // Every pool of this process is gone or shut down.
                        // Take the flag under the same lock a registration
                        // takes; only an empty registry lets the reporter end.
                        let mut running = RUNNING
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        let empty = registry()
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .iter()
                            .all(|w| w.strong_count() == 0);
                        if empty {
                            *running = false;
                            break;
                        }
                        // A pool arrived in between: report it next tick.
                        continue;
                    }
                    for inner in pools {
                        let pool = TunnelPool { inner };
                        pool.report();
                    }
                }
            });
        }
    }
}

/// The least the **peer** must have handed a tunnel in one window for the window
/// to be judged at all.
///
/// A quiet tunnel's ratio is noise (one byte delivered of two is 50 %), so the
/// verdict needs a volume behind it: 64 KiB per window is a couple of
/// milliseconds of even a policed path's traffic and orders of magnitude above a
/// keepalive-only session.
const CARRIER_RULE_MIN_HANDED_BYTES: u64 = 64 * 1024;

/// The delivery ratio below which a tunnel is judged to be losing its traffic,
/// in percent: what this end received against what the peer handed over.
///
/// **It fires on neither class, and that is measured rather than assumed.** On
/// the policed path this end receives *everything* the peer hands over — 100.0 %
/// with the tunnel's `handed` sitting at the policer's own ceiling — because mhd
/// is reliable: a dropped datagram is re-sent until it arrives, so a policed
/// carrier surfaces as **throughput**, not as a delivery gap. A threshold on any
/// local quantity therefore cannot separate the classes (the re-send share fires
/// on both, this ratio on neither), and the rule's next form is the comparison
/// the L3 lane policy already makes: put a tunnel on the other carrier and see
/// which one carries more (HANDOFF.md, round 7).
///
/// The historical calibration, kept because the constant still bounds the
/// verdict: measured on the two
/// classes (HANDOFF.md, round 6-7): a UDP-policed path — where the handover to
/// TCP is worth 10-13x — delivers ~10-20 % of what the server hands it, while the
/// healthy lossy class, where mhd is the carrier to keep, delivers ~95-100 %.
/// The two do not overlap, which is why a floor here can be both sensitive and
/// safe; 60 % sits between them with a 3x margin below and a 1.6x margin above.
/// The residues that keep a healthy tunnel below 100 % (the multiplexer's own
/// framing, a stream retiring mid-window) are a few percent, not tens.
const CARRIER_RULE_MIN_DELIVERY_PCT: f64 = 60.0;

/// The delivery ratio below which a tunnel that is *also* re-sending is judged
/// to be losing, in percent — the degraded verdict's ceiling.
///
/// 90 % is the measured gap, not a guess: the loaded tunnel under the `chatty`
/// workload's policer read 81 % delivered with a 16 % re-sent share, and the
/// same tunnels read 96-100 % with 0 % on the clean path either side. The
/// stopped verdict's 60 % stays where it is; this one exists because a reliable
/// carrier only shows a delivery gap once its ARQ cannot keep up, and by then a
/// fifth of the traffic is already late.
const CARRIER_RULE_DEGRADED_DELIVERY_PCT: f64 = 90.0;

/// The delivery share below which a **probe** is worth its cost.
///
/// The probe exists for a path that is *merely lossy*: the ARQ re-sends until a
/// datagram arrives, so delivery reads about 99 % on a slow-but-working path and
/// the resend share is the only local signal that fires — which is why the
/// share starts a comparison rather than a move. But the share also fires on a
/// path that is **clean and merely busy** (a full socket queue is a re-send
/// too), and there delivery stays at 100 %. Measured on the model's clean `cost`
/// cell: the rule's probe read **7.46 Gbit/s against 9.20** for the same pool
/// with its carrier pinned — the comparison spent 19 % of the throughput it
/// exists to defend, and bought nothing (`HANDOFF.md` §C).
///
/// So the probe now needs both halves of the evidence: a suspicion *and* a
/// delivery share under this. 99 % is where the documented healthy figure sits;
/// a path that reaches it is delivering what the peer handed over, and no
/// comparison can improve on that.
const CARRIER_RULE_PROBE_DELIVERY_PCT: f64 = 99.0;

/// How many maintenance ticks make one judgement window (50 ms each: a second).
///
/// Lengthening the window is what lets a *slow* carrier be judged at all; the
/// share is a ratio, so a longer window costs nothing but the time to fill it,
/// and the confirm count below is then counted in windows rather than ticks.
const CARRIER_RULE_WINDOW_TICKS: u32 = 20;

/// How many consecutive **windows** the verdict must hold before the move.
/// With the window at [`CARRIER_RULE_WINDOW_TICKS`], three of them are three
/// seconds of sustained degradation — a loss event that lasts longer than an RTO
/// cycle is a path property, not a burst, which is the same judgment the lane
/// policy's three one-second ticks make at its scale.
const CARRIER_RULE_CONFIRM_TICKS: u32 = 3;

/// How much more one carrier's tunnels must carry before the pool moves a
/// tunnel to it (or gives a probe back).
///
/// A ratio, not a margin, and the same 1.5 the lane policy uses: the measured
/// separation on the cells where the carriers diverge is 1.9x and up (and
/// 10-13x on the policed one), while the cells where they are level sit near
/// 1.0.
const CARRIER_RULE_PROBE_EDGE: f64 = 1.5;

/// How long a probe runs before it is given back if the comparison stays
/// inconclusive.
///
/// A probe splits the pool's tunnels between the carriers, so an inconclusive
/// one is a cost paid for nothing: 30 s is far longer than the seconds a
/// divergent cell needs to separate and short enough not to hold a split for
/// a whole run.
const CARRIER_RULE_PROBE_MAX: std::time::Duration = std::time::Duration::from_secs(30);

/// How long a pool waits before probing again after one came back empty.
///
/// The suspicion that starts a probe fires on a merely lossy path too — that
/// is measured (round 6) and unavoidable, because a lossy path re-sends
/// heavily whether or not it is the right carrier. What keeps that from
/// becoming churn is this backoff: a probe that came back does not go out
/// again for ten minutes, so a healthy path pays one split tunnel for half a
/// minute and then nothing for the rest of it.
const CARRIER_RULE_PROBE_BACKOFF: std::time::Duration = std::time::Duration::from_secs(600);

/// The re-sent share above which a window *suspects* the carrier and starts a
/// probe — the share floor the S1 cells calibrated (5.7 % at a saturated
/// ceiling) and the wiring run re-measured at the other extreme (0.6 % where
/// traffic merely flows), kept here not as a verdict but as the trigger of
/// the comparison that decides. Measured on the policed condition the share
/// is the only local signal that fires at all (27 % there, 3.5 % median
/// healthy — delivery stays at 99 % because the ARQ re-sends until it
/// arrives), and it also fires on a merely lossy path, which is exactly why
/// it starts a probe rather than a move: the share says the sender is
/// fighting the path, the probe says which carrier is winning.
const CARRIER_RULE_SUSPICION_SHARE_PCT: f64 = 4.0;

/// The least the probe tunnel must carry in one window before its window is
/// a measurement: below it the comparison holds rather than reverts, because
/// an idle tunnel against a busy incumbent reads "carries less" on zero
/// evidence. Half the window's share floor, rounded to the byte — enough to
/// prove traffic was routed, far below anything worth calling a rate.
const CARRIER_RULE_PROBE_MIN_BYTES_PER_S: f64 = 8_192.0;

/// What the rate rule remembers between windows.
///
/// `finished` is the pool's *cumulative* finished-stream count at the last
/// window (the per-tunnel counters are monotonic, and the pool's total is their
/// sum), `recent` the window rates that make the baseline, and `streak` the
/// consecutive windows the floor has held.
#[cfg(feature = "client")]
#[derive(Debug, Default)]
struct RateState {
    finished: u64,
    recent: std::collections::VecDeque<u64>,
    streak: u32,
}

/// How many tunnels must die **while carrying traffic** inside one
/// [`CARRIER_DEATH_WINDOW`] before the pool reads it as the carrier's own
/// failure rather than one connection's bad luck.
///
/// Two, and the measurement is what picks it: on the `chatty` workload the
/// policed path lost 2-6 tunnels per stage in every run, while the 5 %-loss path
/// lost **none** in either run and the clean path either side lost none
/// (`benches/records`, HANDOFF.md "the carrier-policy validation"). A lossy path
/// is where mhd is the carrier to *keep*, and it keeps its tunnels; a path that
/// kills them is a path mhd cannot work on.
const CARRIER_DEATH_THRESHOLD: usize = 2;

/// The window the burst is counted over: [`CARRIER_DEATH_THRESHOLD`] deaths
/// inside it, and the pool leaves the carrier.
///
/// Thirty seconds: long enough that one recovery (a server restart, a dial
/// storm) does not read as a path property, short enough that a pool under a
/// policer is not left re-dialing a losing carrier for a stage.
const CARRIER_DEATH_WINDOW: std::time::Duration = std::time::Duration::from_secs(30);

/// How many deaths inside [`CARRIER_DEATH_DRIFT_WINDOW`] are a *drift* rather
/// than a burst — the same verdict, reached from the other side.
///
/// The measurement that picked the burst was a policer: tunnels died two and
/// four at a time. Real paths degrade more gently than that, and a pool that
/// loses one tunnel every forty seconds is never going to see two inside
/// thirty — it would re-dial a losing carrier for as long as the condition
/// lasts, which is exactly the failure the burst threshold exists to stop.
/// Three inside two minutes is one every forty seconds: already far above the
/// rate a healthy path loses a tunnel at (measured: zero on both the clean and
/// the 5 %-loss timelines), and slow enough that a single restart cannot reach
/// it.
const CARRIER_DEATH_DRIFT: usize = 3;

/// The window the drift is counted over (see [`CARRIER_DEATH_DRIFT`]).
const CARRIER_DEATH_DRIFT_WINDOW: std::time::Duration = std::time::Duration::from_secs(120);

/// The death rule's switch: `MOLEHILL_TUNNEL_DEATH_RULE=0` turns it **off**.
///
/// On by default, unlike the quality rule beside it, because it needs no volume
/// and no window of traffic to be right about what it sees: a tunnel that dies
/// while it carries traffic is dead, and a path that does that twice in thirty
/// seconds is a path to leave. The switch is for a measurement arm and for an
/// operator whose path has a cause this rule cannot know.
const CARRIER_DEATH_RULE_ENV: &str = "MOLEHILL_TUNNEL_DEATH_RULE";

/// The rate rule's switch: `MOLEHILL_TUNNEL_RATE_RULE=1` turns it on.
///
/// **Off by default.** It is the first candidate built on the one signal that is
/// comparable across both carriers — how many streams each finished per second —
/// and until it has an A/B that shows it beating the death rule beside it, it is
/// a measurement arm rather than a policy.
const CARRIER_RATE_RULE_ENV: &str = "MOLEHILL_TUNNEL_RATE_RULE";

/// How many windows of finished-stream rates make the baseline the rule
/// compares against.
///
/// Half a minute: long enough to hold a clean stage's own rate while a
/// condition bites, short enough that a path which improves for good is not
/// judged against a rate it cannot reach any more.
const CARRIER_RATE_BASELINE_WINDOWS: usize = 30;

/// The share of its own recent best below which a carrier is losing, in percent.
///
/// Measured, and stated before the run it was tested on: the `udp_shaped`
/// policer costs the datagram carrier a quarter of its completions (234.7
/// streams a second clean, 176.0 under the policer), and the kernel carrier,
/// which the policer does not touch, does not move (234.8 against 235.0). A
/// fifth off is a loss no steady path produces.
const CARRIER_RATE_DEGRADED_PCT: f64 = 80.0;

/// How many consecutive windows the floor must hold before the move.
const CARRIER_RATE_CONFIRM: u32 = 3;

/// The least a window may finish and still be judged, in streams.
///
/// A handful of completions a second is noise: one long-lived flow starting or
/// ending moves it by more than the floor does.
const CARRIER_RATE_MIN_PER_WINDOW: u64 = 20;

/// The carrier rule's switch: `MOLEHILL_TUNNEL_CARRIER_RULE=1` turns it on.
const CARRIER_RULE_ENV: &str = "MOLEHILL_TUNNEL_CARRIER_RULE";

/// What a pool reads once, at creation, about the policy it runs and the
/// switches an operator has set — the whole of it, so a test can state the
/// rule it exercises instead of mutating process-wide state.
///
/// Production reads the switches from the environment once per pool
/// ([`Self::from_env`]) rather than caching them: a long-lived process builds
/// pools over time, and the documented contract is "the value when *this* pool
/// begins". The unit tests beside this file build the same value by hand, which
/// is why this crate's only `unsafe` is in two integration-test calls that
/// name the environment they mutate.
pub(crate) struct PoolOptions {
    /// Whether the death rule runs. `MOLEHILL_TUNNEL_DEATH_RULE=0` turns it
    /// **off**; on by default, unlike the quality rule beside it, because it
    /// needs no volume and no window of traffic to be right about what it sees:
    /// a tunnel that dies while it carries traffic is dead, and a path that
    /// does that twice in thirty seconds is a path to leave.
    #[cfg(feature = "client")]
    death_rule: bool,
    /// Whether the rate rule runs: `MOLEHILL_TUNNEL_RATE_RULE=1`, **off by
    /// default**. It is the first candidate built on the one signal comparable
    /// across both carriers — how many streams each finished per second — and
    /// until it has an A/B that shows it beating the death rule beside it, it
    /// is a measurement arm rather than a policy.
    #[cfg(feature = "client")]
    rate_rule: bool,
    /// Whether the carrier rule runs: `MOLEHILL_TUNNEL_CARRIER_RULE=1`.
    /// **Off by default**, deliberately, and the first wiring run is the
    /// measurement that decided it: the only signal the rule can read — the
    /// sender's own retransmit share — is *rate-dependent*. On the S1 cells that
    /// saturated into the lossy path the share was 5.7 %; on the paced cell
    /// where traffic actually flowed at that same 1 % loss, the probed reading
    /// was **0.6 %** — under the floor, so the rule sat silent while the
    /// carriers still diverged in delivered loss. The reason is the same
    /// asymmetry the L3 evidence chain was built around: the loss that matters
    /// happens at the *peer's* queue, and a sender's ARQ counters only see the
    /// part the path itself dropped. A floor calibrated on the saturated cells
    /// cannot fire on the others, and lowering it without a measurement behind
    /// the new number would be guessing. The rule, its floors and its plumbing
    /// stay; turning it on is an operator's (or a measurement's) decision, and
    /// the peer-side report that would make the sender's signal honest — the L4
    /// analogue of the lane `CarrierReport` — is the recorded next instrument.
    carrier_rule: bool,
    /// The diagnostic hatch's offset, from `MOLEHILL_TUNNEL_SWITCH_AT=<secs>`.
    hatch_at: Option<std::time::Duration>,
    /// The endpoint's carrier decision, when the caller has one: the carrier
    /// rule's moves go through its `prefer`, so a handover respects the switch
    /// cooldown the endpoint's other switches do. `None` (tests, tooling)
    /// leaves the rule answering only to its own floors.
    carrier_choice: Option<std::sync::Arc<crate::transport::carrier::CarrierChoice>>,
}

impl PoolOptions {
    /// Read the switches from the environment, once per pool.
    pub(crate) fn from_env() -> Self {
        Self {
            #[cfg(feature = "client")]
            death_rule: !matches!(
                std::env::var(CARRIER_DEATH_RULE_ENV).as_deref(),
                Ok("0" | "false" | "off" | "no")
            ),
            #[cfg(feature = "client")]
            rate_rule: std::env::var(CARRIER_RATE_RULE_ENV).is_ok_and(|v| v.trim() == "1"),
            // Read at pool creation, uncached: the hatch's round-36 lesson
            // applies verbatim (a process-wide cache would let whichever pool
            // was created first pin the answer onto every pool after it).
            carrier_rule: std::env::var(CARRIER_RULE_ENV).is_ok_and(|v| v.trim() == "1"),
            hatch_at: diagnostic_handover_at(),
            carrier_choice: None,
        }
    }

    /// The same switches, with the endpoint's carrier decision beside them.
    pub(crate) fn with_carrier_choice(
        mut self,
        choice: Option<std::sync::Arc<crate::transport::carrier::CarrierChoice>>,
    ) -> Self {
        self.carrier_choice = choice;
        self
    }
}

/// One window's verdict: the tunnel id to hand over and the retransmit share
/// that justified it, when any tunnel of the pool is measurably losing.
///
/// The window is `previous` minus `now`, per tunnel id (tunnels that joined
/// between the samples have no window and are not evidence — the safe
/// direction, as the lane policy puts it). The worst *retransmitting* tunnel
/// wins: the move retires the one whose loss the replacement has to beat.
#[must_use]
/// One window's re-sent share, in percent, or `None` when nothing was emitted
/// (a quiet tunnel's share is not zero, it is undefined).
fn window_share_pct(emitted: u64, resent: u64) -> Option<f64> {
    if emitted == 0 {
        return None;
    }
    #[expect(
        clippy::cast_precision_loss,
        reason = "the window's datagram counts are far below 2^53, the point where an f64 \
                  stops counting integers exactly"
    )]
    let share = 100.0 * resent as f64 / emitted as f64;
    Some(share)
}

/// The verdict: a tunnel that delivered **a fraction of what the peer handed
/// it** is a carrier losing traffic.
///
/// This replaces the re-sent share, which was measured not to discriminate: a
/// lossy-but-viable path re-sends heavily and is still the carrier to keep
/// (healthy median 3.5 % share, policed 28.7 %, overlapping around any floor),
/// while the delivery ratio separates them by a wide margin because it measures
/// the *path*, not the protocol's own recovery behaviour. A tunnel needs enough
/// handed over in the window to be judged at all; the worst ratio wins, ties to
/// the lower tunnel id so the confirm streak keeps meaning one tunnel.
/// What one comparison window decided about the probe tunnel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProbeVerdict {
    /// The probed carrier carries materially more: move the pool to it.
    Move,
    /// The probed carrier carries materially less: give the probe back.
    Revert,
    /// No separation: keep the probe and look again next window.
    Hold,
}

/// Compare what the two carriers carried, in bytes per second per tunnel.
///
/// This is the L4 half of the shape the L3 lane policy already uses: no local
/// threshold can separate a policed carrier from a merely lossy one — measured,
/// the re-send share fires on both classes and the delivery ratio on neither,
/// because a reliable ARQ turns a policed path into *throughput* (HANDOFF.md,
/// rounds 6-7). The only way to learn what the other carrier would do is to put
/// a tunnel on it and compare what the two carry.
///
/// Both inputs are the window's carried bytes **per second** (the window's
/// bytes over the window's seconds), so the comparison survives windows of
/// different lengths. `probe_bytes_per_s` is judged against the pool's own
/// carrier's *average* tunnel (`chosen_bytes_per_s`): the probe is one tunnel,
/// the incumbent is several, and a raw byte total would let the incumbent win
/// by counting, not by carrying.
#[must_use]
pub fn probe_verdict(chosen_bytes_per_s: f64, probe_bytes_per_s: f64) -> ProbeVerdict {
    if chosen_bytes_per_s <= 0.0 && probe_bytes_per_s <= 0.0 {
        // Nothing moved through either side: there is nothing to compare, and
        // calling it here is how a probe would flunk an idle path.
        return ProbeVerdict::Hold;
    }
    if probe_bytes_per_s > chosen_bytes_per_s * CARRIER_RULE_PROBE_EDGE {
        ProbeVerdict::Move
    } else if chosen_bytes_per_s > probe_bytes_per_s * CARRIER_RULE_PROBE_EDGE {
        ProbeVerdict::Revert
    } else {
        ProbeVerdict::Hold
    }
}

/// The bytes the two sides carried in one window: the pool carrier's tunnels
/// (every tunnel but the probe's, averaged — see [`probe_verdict`]) against
/// the probe tunnel's own.
///
/// A tunnel that joined between the samples has no window and contributes
/// nothing — the same safe direction the verdict takes: absence is not
/// evidence. The probe tunnel is excluded from the average even if it is the
/// only tunnel on the probed carrier (its twin on the pool's carrier was
/// removed by the handover).
#[cfg(feature = "client")]
fn probe_carried_bytes(last: &HealthSample, now: &HealthSample, probe_tunnel: usize) -> (u64, u64) {
    let window = |sample: &HealthSample| -> Vec<(usize, u64)> {
        sample
            .iter()
            .map(|(id, (_, _, delivered, _))| {
                let before = last
                    .iter()
                    .find(|(p, _)| p == id)
                    .map_or(0u64, |(_, quad)| quad.2);
                (*id, delivered.saturating_sub(before))
            })
            .collect()
    };
    let deltas = window(now);
    let mut chosen: Vec<u64> = Vec::new();
    let mut probe = 0u64;
    for (id, delivered) in deltas {
        if id == probe_tunnel {
            probe = delivered;
        } else {
            chosen.push(delivered);
        }
    }
    let chosen_avg = if chosen.is_empty() {
        0
    } else {
        // The average of byte counts rounds down to the byte, which is the
        // convention the verdict has always used; integer division keeps it
        // exact instead of routing the counts through an f64.
        let sum: u64 = chosen.iter().sum();
        let n = u64::try_from(chosen.len()).unwrap_or(1).max(1);
        sum / n
    };
    (chosen_avg, probe)
}

/// The rule's suspicion: the worst re-sent share on any tunnel that carried
/// material traffic in the window, or `None` when no tunnel crossed
/// [`CARRIER_RULE_SUSPICION_SHARE_PCT`]. `Some` starts a probe — never a
/// move — because the share cannot tell a policed carrier from a merely
/// lossy one (measured, rounds 6-7): the comparison can.
#[cfg(feature = "client")]
fn carrier_rule_suspicion(previous: &HealthSample, now: &HealthSample) -> Option<f64> {
    let mut worst: Option<f64> = None;
    for (id, (emitted_now, resent_now, _, handed_now)) in now {
        let Some((_, (out_prev, ret_prev, _, handed_prev))) =
            previous.iter().find(|(p, _)| p == id)
        else {
            continue;
        };
        let handed = handed_now.saturating_sub(*handed_prev);
        if handed < CARRIER_RULE_MIN_HANDED_BYTES {
            continue;
        }
        let emitted = emitted_now.saturating_sub(*out_prev);
        let resent = resent_now.saturating_sub(*ret_prev);
        let Some(share) = window_share_pct(emitted, resent) else {
            continue;
        };
        if share >= CARRIER_RULE_SUSPICION_SHARE_PCT && worst.is_none_or(|best| share > best) {
            worst = Some(share);
        }
    }
    worst
}

/// The tunnel that is both fighting the path and delivering less than it was
/// handed: `(tunnel id, re-sent share, delivery percent)`, worst delivery
/// first.
///
/// The stopped verdict ([`carrier_rule_verdict`]) waits for a tunnel to deliver
/// under 60 %, which on a reliable carrier means waiting for it to *stop*: mhd
/// re-sends until the bytes arrive, so a policed path surfaces as a delivery
/// gap only once the ARQ cannot keep up. The pair measured on the `chatty`
/// workload under a 1 250 packets/s policer is 16 % re-sent with 81 % delivered,
/// against 0 % and 96-100 % on the same tunnels before the policer — a tunnel
/// losing a fifth of what it was handed while re-sending a sixth of what it
/// sends is not a path to measure, it is a carrier to leave. Requiring *both*
/// signals keeps a merely lossy path (re-sending, delivering) a probe's
/// subject.
/// Whether any tunnel carrying material traffic delivered materially less than
/// the peer handed it.
///
/// This is the half of the evidence a **probe** needs, and the half it was
/// started without: the resend share fires on any busy path — a clean one
/// re-sends when its own queue overflows, and the ARQ still delivers — while a
/// probe costs the pool one of its tunnels for up to
/// [`CARRIER_RULE_PROBE_MAX`]. Measured on the model's clean `cost` cell, the
/// rule's probe read **7.46 Gbit/s against 9.20** for the same pool with the
/// carrier pinned, i.e. the comparison spent 19 % of the throughput it exists to
/// defend (`HANDOFF.md` §C). A path that is actually losing something shows it
/// here: delivery stays at 99 % on a healthy one however much it re-sends.
#[cfg(feature = "client")]
fn carrier_rule_starved(previous: &HealthSample, now: &HealthSample) -> bool {
    now.iter().any(|(id, (_, _, delivered_now, handed_now))| {
        let Some((_, (_, _, delivered_prev, handed_prev))) = previous.iter().find(|(p, _)| p == id)
        else {
            return false;
        };
        let handed = handed_now.saturating_sub(*handed_prev);
        if handed < CARRIER_RULE_MIN_HANDED_BYTES {
            return false;
        }
        delivery_pct(delivered_now.saturating_sub(*delivered_prev), handed)
            < CARRIER_RULE_PROBE_DELIVERY_PCT
    })
}

#[cfg(feature = "client")]
fn carrier_rule_degraded(previous: &HealthSample, now: &HealthSample) -> Option<(usize, f64, f64)> {
    let mut worst: Option<(usize, f64, f64)> = None;
    for (id, (emitted_now, resent_now, delivered_now, handed_now)) in now {
        let Some((_, (out_prev, resent_prev, delivered_prev, handed_prev))) =
            previous.iter().find(|(p, _)| p == id)
        else {
            continue;
        };
        let handed = handed_now.saturating_sub(*handed_prev);
        if handed < CARRIER_RULE_MIN_HANDED_BYTES {
            continue;
        }
        let Some(share) = window_share_pct(
            emitted_now.saturating_sub(*out_prev),
            resent_now.saturating_sub(*resent_prev),
        ) else {
            continue;
        };
        if share < CARRIER_RULE_SUSPICION_SHARE_PCT {
            continue;
        }
        let delivery = delivery_pct(delivered_now.saturating_sub(*delivered_prev), handed);
        if delivery >= CARRIER_RULE_DEGRADED_DELIVERY_PCT {
            continue;
        }
        if worst.is_none_or(|(_, _, best)| delivery < best) {
            worst = Some((*id, share, delivery));
        }
    }
    worst
}

#[cfg(feature = "client")]
fn carrier_rule_verdict(previous: &HealthSample, now: &HealthSample) -> Option<(usize, f64)> {
    let mut worst: Option<(usize, f64)> = None;
    for (id, (_, _, delivered_now, handed_now)) in now {
        let Some((_, (_, _, delivered_prev, handed_prev))) = previous.iter().find(|(p, _)| p == id)
        else {
            continue;
        };
        let delivered = delivered_now.saturating_sub(*delivered_prev);
        let handed = handed_now.saturating_sub(*handed_prev);
        if handed < CARRIER_RULE_MIN_HANDED_BYTES {
            continue;
        }
        let delivered_ratio_pct = delivery_pct(delivered, handed);
        if delivered_ratio_pct >= CARRIER_RULE_MIN_DELIVERY_PCT {
            continue;
        }
        // Lowest ratio first; ties to the lower tunnel id (see above).
        if worst.is_none_or(|(_, best)| delivered_ratio_pct < best) {
            worst = Some((*id, delivered_ratio_pct));
        }
    }
    worst
}

/// What fraction of what the peer handed a tunnel this end received, in percent.
fn delivery_pct(delivered: u64, handed: u64) -> f64 {
    if handed == 0 {
        return 100.0;
    }
    #[expect(
        clippy::cast_precision_loss,
        reason = "a window's byte counts are far below 2^53, the point where an f64 stops \
                  counting integers exactly"
    )]
    let pct = 100.0 * delivered.min(handed) as f64 / handed as f64;
    pct
}

/// The hatch's offset, read **per pool** at the moment the pool is created:
/// the documented contract is "at that many seconds after a multiplexed pool
/// starts", so every pool must see the value that is set when *it* begins —
/// a process-wide cache would pin the first pool's answer onto every pool a
/// long-lived process builds after it. A value that is not a whole number of
/// seconds is reported once per process (the condition can repeat at every
/// pool creation) and ignored.
fn diagnostic_handover_at() -> Option<std::time::Duration> {
    static INVALID: crate::logging::RepeatNotice = crate::logging::RepeatNotice::new();
    let raw = std::env::var("MOLEHILL_TUNNEL_SWITCH_AT").ok()?;
    let Ok(secs) = raw.trim().parse::<u64>() else {
        INVALID.report(
            || {
                tracing::warn!(
                    "MOLEHILL_TUNNEL_SWITCH_AT={raw:?} is not a whole number of seconds; ignoring it"
                );
            },
            || {
                tracing::debug!(
                    "MOLEHILL_TUNNEL_SWITCH_AT={raw:?} is not a whole number of seconds; ignoring it"
                );
            },
        );
        return None;
    };
    Some(std::time::Duration::from_secs(secs))
}

impl TunnelPool {
    /// Emit the pool's line, with the timeline of the changes since the last
    /// one. Called once per second by the `MOLEHILL_POOL_STATS` reporter.
    fn report(&self) {
        let Some(snapshot) = self.try_snapshot() else {
            // The pool lock is held by a placement: report it next second
            // rather than block a data channel.
            return;
        };
        let events: Vec<PoolEvent> = {
            let mut guard = self
                .inner
                .shared
                .events
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            std::mem::take(&mut *guard)
        };
        let tunnels: Vec<String> = snapshot
            .tunnels
            .iter()
            .zip(&snapshot.draining)
            .map(|((streams, pending, pinned, carrier), draining)| {
                format!(
                    "{streams}/{pending}/{pinned}/{}/{}",
                    carrier.as_str(),
                    if *draining { "draining" } else { "serving" }
                )
            })
            .collect();
        let handover = snapshot.handover.map_or_else(
            || "-".to_owned(),
            |(tunnel, target, phase)| format!("{tunnel}/{}:{phase}", target.as_str()),
        );
        // The mhd half of the carrier rule's evidence, on the same line:
        // per-tunnel cumulative `(datagrams_out, retransmits)` — `-` where the
        // tunnel does not ride mhd. A reader that differences two lines per
        // tunnel sees exactly the window the rule judges.
        let health: Vec<String> = snapshot
            .mhd_health
            .iter()
            .map(|h| h.map_or_else(|| "-".to_owned(), |(out, ret)| format!("{out}/{ret}")))
            .collect();
        let timeline: Vec<String> = events
            .iter()
            .map(|e| {
                format!(
                    "{}{}:{}->{}",
                    if e.grow { "+" } else { "-" },
                    e.reason,
                    e.from,
                    e.to
                )
            })
            .collect();
        info!(
            pool = %snapshot.key,
            carrier = snapshot.carrier,
            size = snapshot.size,
            count = snapshot.count,
            streams = snapshot.streams(),
            pinned = snapshot.pinned(),
            tunnels = %tunnels.join(","),
            timeline = %if timeline.is_empty() { "-".to_owned() } else { timeline.join(" ") },
            grows = snapshot.grows,
            shrinks = snapshot.shrinks,
            handover = %handover,
            mhd_health = %health.join(","),
            returned = snapshot.held.0,
            held_mean_ms = format!("{:.1}", snapshot.held.1),
            held_max_ms = format!("{:.1}", snapshot.held.2),
            "pool-stats: tunnel pool timeline"
        );
    }
}

/// Clears a tunnel's `alive` flag when its driver task ends, however it ends.
///
/// A guard rather than a trailing store: the driver loop has several exits
/// (shutdown, EOF, error) and a panic must clear the flag too, or the pool
/// would keep a tunnel whose task has already unwound.
struct AliveGuard(std::sync::Arc<std::sync::atomic::AtomicBool>);

impl Drop for AliveGuard {
    fn drop(&mut self) {
        self.0.store(false, std::sync::atomic::Ordering::Release);
    }
}

/// Handle to a client-side tunnel: opens data channels as streams of one
/// yamux session, and carries the tunnel's own bookkeeping.
#[derive(Clone)]
pub struct ClientTunnel {
    /// The tunnel's process-unique id: the key of the client's pin accounting
    /// (UDP affinity, D30) and the label the telemetry uses.
    id: usize,
    /// The tunnel's bookkeeping, reached through this handle by the pool.
    pub(crate) counters: std::sync::Arc<TunnelCounters>,
    /// True while the driver task is still running. The pool polls it: a
    /// tunnel whose connection died must leave the pool even if it still
    /// "holds" streams, or every later placement lands on a corpse.
    alive: std::sync::Arc<std::sync::atomic::AtomicBool>,
    open_tx: mpsc::Sender<oneshot::Sender<Result<MuxStream, crate::mux::ConnectionError>>>,
}

impl ClientTunnel {
    /// Spawn the driver task for a client-mode session.
    ///
    /// The returned handle stays valid until `shutdown` is dropped; the
    /// driver also exits when the underlying connection dies.
    pub fn start<I>(
        io: I,
        config: Config,
        shutdown: tokio::sync::watch::Receiver<bool>,
    ) -> ClientTunnel
    where
        I: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
    {
        Self::start_with_health(io, None, config, shutdown)
    }

    /// The same, carrying the mhd session's ARQ health when the tunnel's
    /// connection is an mhd session (see [`crate::transport::health::SessionHealth`]): the
    /// counters live on the tunnel's own bookkeeping, so the pool reads this
    /// tunnel's retransmit share apart from every other tunnel's. A TCP
    /// tunnel passes `None` — the kernel keeps its retransmit state where
    /// userspace cannot read it.
    pub fn start_with_health<I>(
        io: I,
        health: Option<std::sync::Arc<crate::transport::health::SessionHealth>>,
        config: Config,
        mut shutdown: tokio::sync::watch::Receiver<bool>,
    ) -> ClientTunnel
    where
        I: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
    {
        let (open_tx, mut open_rx) =
            mpsc::channel::<oneshot::Sender<Result<MuxStream, crate::mux::ConnectionError>>>(16);

        let alive = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        let guard = AliveGuard(std::sync::Arc::clone(&alive));

        spawn_framing_stats();
        tokio::spawn(async move {
            let _guard = guard;
            let mut conn = Connection::new(io, config, Mode::Client);
            let mut waiting: Option<
                oneshot::Sender<Result<MuxStream, crate::mux::ConnectionError>>,
            > = None;
            // A freshly opened stream whose SYN announcement is in flight.
            // The announcement is driven inside the poll closure (via the
            // shared mutex, so the closure never captures it mutably),
            // keeping the driver event-driven: a backpressured socket must
            // not stall inbound frame processing for the whole tunnel. The
            // lock is only ever held by this one driver task, so it never
            // contends.
            let announce: std::sync::Mutex<Option<SynAnnounce>> = std::sync::Mutex::new(None);

            loop {
                enum Step {
                    /// The pending announcement settled; its reply was
                    /// already delivered to the waiting caller.
                    Announced,
                    Opened(Result<crate::mux::Stream, crate::mux::ConnectionError>),
                    Inbound(Option<Result<crate::mux::Stream, crate::mux::ConnectionError>>),
                }

                let step = poll_fn(|cx| {
                    // 1. Drive the pending SYN announcement first; while it
                    //    stays pending the inbound poll below keeps
                    //    registering wakers, so data keeps flowing under
                    //    socket backpressure.
                    {
                        let mut slot = announce
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        if let Some(f) = slot.as_mut()
                            && let Poll::Ready(()) = std::pin::Pin::new(&mut *f).poll(cx)
                        {
                            *slot = None;
                            return Poll::Ready(Step::Announced);
                        }
                    }
                    // 2. Serve the next outbound open — one at a time, like
                    //    before: only when a request is pending and no
                    //    announcement is in flight.
                    if waiting.is_some()
                        && announce
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .is_none()
                        && let Poll::Ready(r) = conn.poll_new_outbound(cx)
                    {
                        return Poll::Ready(Step::Opened(r));
                    }
                    // 3. Inbound flows in every state: the server never
                    //    opens streams toward us, so drop any that appear;
                    //    errors and end of stream close the tunnel.
                    match conn.poll_next_inbound(cx) {
                        Poll::Ready(v) => Poll::Ready(Step::Inbound(v)),
                        Poll::Pending => Poll::Pending,
                    }
                });

                tokio::select! {
                    _ = shutdown.changed() => break,
                    step = step => match step {
                        Step::Announced => {}
                        Step::Opened(result) => {
                            if let Some(reply) = waiting.take() {
                                match result {
                                    Ok(stream) => {
                                        *announce
                                            .lock()
                                            .unwrap_or_else(std::sync::PoisonError::into_inner) =
                                            Some(SynAnnounce {
                                                stream: Some(stream),
                                                reply: Some(reply),
                                            });
                                    }
                                    Err(e) => {
                                        let _ = reply.send(Err(e));
                                    }
                                }
                            }
                        }
                        Step::Inbound(Some(Ok(_stream))) => {}
                        Step::Inbound(_) => break,
                    },
                    req = open_rx.recv(),
                    if waiting.is_none()
                        && announce
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .is_none() =>
                    {
                        match req {
                            Some(reply) => waiting = Some(reply),
                            None => break, // all handles dropped
                        }
                    }
                }
            }
        });

        ClientTunnel {
            id: next_tunnel_id(),
            counters: TunnelCounters::with_health(health),
            alive,
            open_tx,
        }
    }

    /// The tunnel's process-unique id (the client's pin accounting key).
    pub(crate) fn id(&self) -> usize {
        self.id
    }

    /// Whether the driver task is still running.
    ///
    /// A tunnel whose connection died answers `Closed` to every open and is
    /// removed by `TunnelPool::reap_dead`; this is what "died" means, as
    /// opposed to "has no streams right now".
    pub(crate) fn is_alive(&self) -> bool {
        self.alive.load(std::sync::atomic::Ordering::Acquire)
    }

    /// Mark the tunnel dead from the pool's side. An open that already saw
    /// `Closed` is proof the connection is gone, and waiting for the driver
    /// task to notice would leave the corpse placeable for a whole tick.
    pub(crate) fn mark_dead(&self) {
        self.alive
            .store(false, std::sync::atomic::Ordering::Release);
    }

    /// Open a new data channel as a multiplexed stream.
    pub async fn open_stream(&self) -> Result<MuxStream, crate::mux::ConnectionError> {
        let (tx, rx) = oneshot::channel();
        self.open_tx
            .send(tx)
            .await
            .map_err(|_| crate::mux::ConnectionError::Closed)?;
        rx.await.map_err(|_| crate::mux::ConnectionError::Closed)?
    }
}

#[async_trait::async_trait]
impl PoolLane for ClientTunnel {
    fn id(&self) -> usize {
        Self::id(self)
    }

    fn counters(&self) -> &std::sync::Arc<TunnelCounters> {
        &self.counters
    }

    fn is_alive(&self) -> bool {
        Self::is_alive(self)
    }

    fn mark_dead(&self) {
        Self::mark_dead(self);
    }

    async fn open_stream(&self) -> Result<CarrierStream, LaneError> {
        let stream = Self::open_stream(self).await.map_err(LaneError::from)?;
        Ok(Box::new(stream))
    }
}

#[cfg(all(test, feature = "client", feature = "server"))]
mod tests {
    #![expect(
        clippy::unwrap_used,
        clippy::expect_used,
        reason = "tests unwrap values they just constructed"
    )]
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// A stage boundary may flip the observed mix twice in fifty milliseconds.
    /// The pool keeps the last stable target until the new one has persisted,
    /// instead of trimming one carrier and dialing the other around the same
    /// interactive pairing.
    #[test]
    fn a_changing_carrier_mix_waits_for_a_stable_window() {
        let now = std::time::Instant::now();
        let mut mix = MixSample::new(now);
        assert_eq!(mix.update(None, now), None);
        assert_eq!(mix.update(Some((2, 2)), now), Some((2, 2)));
        assert_eq!(
            mix.update(Some((1, 3)), now),
            Some((2, 2)),
            "the first change is only a candidate"
        );
        assert_eq!(
            mix.update(Some((1, 3)), now + MIX_SETTLE),
            Some((1, 3)),
            "a persistent change becomes the target"
        );
        assert_eq!(
            mix.update(Some((3, 1)), now + 2 * MIX_SETTLE),
            Some((1, 3)),
            "the next transient change does not resize the pool"
        );
        assert_eq!(
            mix.update(Some((3, 1)), now + 3 * MIX_SETTLE),
            Some((3, 1)),
            "and applies once it persists"
        );
        assert_eq!(
            mix.update(None, now + 4 * MIX_SETTLE),
            Some((3, 1)),
            "a quiet stage does not stand the mix down immediately"
        );
        assert_eq!(
            mix.update(None, now + 5 * MIX_SETTLE),
            None,
            "but a sustained one-class period does"
        );
    }

    /// The carrier rule's verdict: a tunnel that delivered a fraction of what
    /// the peer handed it is named; a merely lossy-but-delivering window is not
    /// (that was the old signal's misfire), nor is a window with too little
    /// handed over, nor a tunnel that joined between the samples.
    #[test]
    fn the_carrier_rule_judges_a_tunnel_that_stops_delivering() {
        const MIB: u64 = 1 << 20;
        // A baseline window: some traffic, some re-sends, and the peer handing
        // the tunnel 8 MiB more.
        let before = vec![(7usize, (100_000u64, 1u64, 5 * MIB, 5 * MIB))];
        // Healthy-but-lossy: 11.4 % re-sent share (the old signal would have
        // fired) and 94 % delivered (the carrier is doing its job).
        let delivering = vec![(7, (200_000, 11_401, 5 * MIB + 7_900_000, 13 * MIB))];
        assert_eq!(
            carrier_rule_verdict(&before, &delivering),
            None,
            "re-sending is not the signal"
        );

        // Policed: the same handed over, 1.2 MiB delivered — 14 %.
        let policed = vec![(7, (200_000, 11_401, 5 * MIB + 1_200_000, 13 * MIB))];
        let (id, pct) = carrier_rule_verdict(&before, &policed)
            .expect("a tunnel that stops delivering is the signal");
        assert_eq!(id, 7);
        assert!((pct - 14.3).abs() < 0.5, "{pct}");

        // Too little handed over in the window to judge anything.
        let tiny = vec![(7, (100, 0, 5 * MIB + 4, 5 * MIB + 4_096))];
        assert_eq!(carrier_rule_verdict(&before, &tiny), None);

        // A tunnel that joined between the samples has no window.
        let joined = vec![(9, (100, 0, 1, MIB))];
        assert_eq!(carrier_rule_verdict(&before, &joined), None);
    }

    /// Two tunnels dying **under traffic** inside one window is the carrier
    /// failing on this path, and the pool leaves it — no probe, no handover,
    /// no peer report: the tunnels are already gone, so the next repair simply
    /// dials the other carrier. One death is not a verdict (a server restart,
    /// one connection's bad luck).
    #[cfg(all(feature = "mhd", feature = "client"))]
    #[tokio::test]
    async fn tunnels_dying_under_traffic_move_the_endpoint_off_the_carrier() {
        let choice = crate::transport::carrier::CarrierChoice::new("death-test:1");
        let (pool, servers, _rxs) = killable_pool(2, 2, &choice);
        let mut streams = Vec::new();
        for _ in 0..2 {
            streams.push(
                pool.open_stream_for(crate::protocol::ServiceId::new(1))
                    .await
                    .expect("an open"),
            );
        }
        assert_eq!(choice.carrier(), Carrier::Mhd);
        // Payload stands in as counters: the rule reads the byte counters, and a
        // tunnel that never carried anything is not evidence about the path.
        {
            let state = pool.inner.state.lock();
            for entry in &state.entries {
                entry
                    .tunnel
                    .counters()
                    .delivered
                    .fetch_add(4096, std::sync::atomic::Ordering::Relaxed);
            }
        }

        // One death while carrying: below the threshold, and the pool stays.
        servers[0].abort();
        for _ in 0..200 {
            pool.maintain().await;
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert_eq!(
            pool.inner.shared.deaths.lock().unwrap().len(),
            1,
            "the death was recorded as one that happened under traffic"
        );
        assert_eq!(
            choice.carrier(),
            Carrier::Mhd,
            "one death is not a path property"
        );

        // The second one, while the survivors are carrying: the carrier is the
        // problem.
        servers[1].abort();
        let both = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while std::time::Instant::now() < both && choice.carrier() == Carrier::Mhd {
            pool.maintain().await;
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert_eq!(
            choice.carrier(),
            Carrier::Tcp,
            "two tunnels died under traffic within the window: the pool leaves mhd"
        );
        drop(streams);
    }

    /// A path that loses a tunnel every forty seconds never shows a burst, and
    /// the drift threshold is what catches it: three deaths inside two minutes
    /// is the same verdict as two inside thirty, reached from the other side.
    #[cfg(all(feature = "mhd", feature = "client"))]
    #[tokio::test]
    async fn a_carrier_that_kills_one_tunnel_every_forty_seconds_loses_the_endpoint() {
        let choice = crate::transport::carrier::CarrierChoice::new("death-test:3");
        let (pool, _servers, _rxs) = killable_pool(2, 2, &choice);
        let now = std::time::Instant::now();
        let age = |secs: u64| {
            now.checked_sub(std::time::Duration::from_secs(secs))
                .expect("the test clock starts far from the monotonic origin")
        };
        let record = |deaths: &[std::time::Instant]| {
            let mut slot = pool.inner.shared.deaths.lock().unwrap();
            slot.clear();
            slot.extend_from_slice(deaths);
        };

        // Two, a minute apart: inside the drift window, outside the burst, and
        // below the drift count.
        record(&[age(60), age(20)]);
        pool.carrier_death_step();
        assert_eq!(choice.carrier(), Carrier::Mhd, "two deaths are not a drift");

        // The third, forty seconds after the first: the verdict.
        record(&[age(80), age(40), age(0)]);
        pool.carrier_death_step();
        assert_eq!(
            choice.carrier(),
            Carrier::Tcp,
            "one tunnel lost every forty seconds is a path that cannot carry mhd"
        );

        // And a burst still answers on its own, without needing the third.
        let choice = crate::transport::carrier::CarrierChoice::new("death-test:4");
        let (pool, _servers, _rxs) = killable_pool(2, 2, &choice);
        pool.inner
            .shared
            .deaths
            .lock()
            .unwrap()
            .extend([age(1), age(0)]);
        pool.carrier_death_step();
        assert_eq!(choice.carrier(), Carrier::Tcp, "a burst is still a verdict");
    }

    /// The rate rule: a carrier that starts finishing materially fewer streams
    /// than it did a moment ago is losing, and the pool leaves it — the one
    /// signal both carriers produce, since mhd's counters describe mhd and a TCP
    /// tunnel's retransmits stay in the kernel.
    #[cfg(all(feature = "mhd", feature = "client"))]
    #[tokio::test]
    async fn a_carrier_that_finishes_fewer_streams_loses_the_endpoint() {
        let choice = crate::transport::carrier::CarrierChoice::new("rate-test:1");
        let (pool, _servers, _rxs) = killable_pool_rules(2, 2, &choice, rules(false, true));
        // One window of completions, recorded the way `StreamLease::drop` does:
        // the pool's own counter, which a repair cannot reset.
        let finish = |count: u64| {
            pool.inner
                .shared
                .done_streams
                .fetch_add(count, std::sync::atomic::Ordering::Relaxed);
        };
        let window = || {
            for _ in 0..CARRIER_RULE_WINDOW_TICKS {
                pool.carrier_rate_step();
            }
        };
        // Two steady windows: 100 completions a window across the pool.
        for _ in 0..2 {
            finish(100);
            window();
        }
        assert_eq!(
            choice.carrier(),
            Carrier::Mhd,
            "a steady rate moves nothing"
        );

        // Then half the rate, for as many windows as the rule confirms over.
        for _ in 0..CARRIER_RATE_CONFIRM {
            finish(50);
            window();
        }
        assert_eq!(
            choice.carrier(),
            Carrier::Tcp,
            "half the streams a second is a carrier that is losing"
        );
    }

    /// The death rule is refused where it cannot apply: a pool already on TCP
    /// has no other carrier to try (and the rule is one-sided by construction),
    /// so a burst of deaths must not spend the switch cooldown on nothing.
    #[cfg(all(feature = "mhd", feature = "client"))]
    #[tokio::test]
    async fn a_tcp_pool_does_not_convict_itself_of_a_carrier_it_does_not_ride() {
        let choice = crate::transport::carrier::CarrierChoice::new("death-test:2");
        // Move the endpoint to TCP first, then build the pool that rides it.
        assert!(choice.prefer(Carrier::Tcp, "test: the endpoint is already on tcp"));
        let (pool, _rxs) = duplex_pool_on(Carrier::Tcp, 2, 2);
        pool.inner
            .shared
            .deaths
            .lock()
            .unwrap()
            .extend([std::time::Instant::now(); CARRIER_DEATH_THRESHOLD]);
        for _ in 0..10 {
            pool.carrier_death_step();
        }
        assert_eq!(choice.carrier(), Carrier::Tcp);
        assert_eq!(
            pool.inner.shared.deaths.lock().unwrap().len(),
            CARRIER_DEATH_THRESHOLD,
            "a pool that cannot act keeps the evidence instead of spending it"
        );
    }

    /// The degraded verdict: a tunnel that is both re-sending and delivering
    /// less than it was handed. Re-sending alone is a probe's subject and
    /// delivering badly alone is the stopped verdict's; the pair is the shape
    /// measured under the `chatty` profile's policer (16 % re-sent, 81 %
    /// delivered) against the clean path's (0 %, 96-100 %).
    #[test]
    fn the_carrier_rule_judges_a_tunnel_that_is_fighting_and_losing() {
        const MIB: u64 = 1 << 20;
        let before = vec![(7usize, (100_000u64, 1u64, 5 * MIB, 5 * MIB))];
        // 11.4 % re-sent, 98.75 % delivered: a path to measure, not a verdict.
        let fighting = vec![(7, (200_000, 11_401, 5 * MIB + 7_900_000, 13 * MIB))];
        assert_eq!(
            carrier_rule_degraded(&before, &fighting),
            None,
            "re-sending while delivering is a probe's subject"
        );
        // The same re-sends with 81 % of the 8 MiB delivered: both signals.
        let losing = vec![(7, (200_000, 11_401, 5 * MIB + 6_815_744, 13 * MIB))];
        let (id, share, delivery) =
            carrier_rule_degraded(&before, &losing).expect("both signals are the verdict");
        assert_eq!(id, 7);
        assert!((share - 11.4).abs() < 0.5, "{share}");
        assert!((delivery - 81.3).abs() < 0.5, "{delivery}");
        // Delivering badly without re-sending is the stopped verdict's.
        let silent = vec![(7, (200_000, 1, 5 * MIB + 1_200_000, 13 * MIB))];
        assert_eq!(carrier_rule_degraded(&before, &silent), None);
    }

    /// A confirmed losing verdict moves the **endpoint's choice**, so every
    /// later repair dials the other carrier — the fallback's own mechanism, on
    /// measured evidence instead of on a dial that happened to fail — and hands
    /// the convicted tunnel over without probing first. The first cut probed
    /// first, and the probe could not finish on the path that armed it.
    #[cfg(feature = "mhd")]
    #[tokio::test]
    async fn a_confirmed_losing_verdict_moves_the_endpoints_choice() {
        let (pool, _rxs, choice) =
            duplex_pool_with_choice_rules(Carrier::Mhd, 2, 2, rules(true, false));
        let counters: Vec<std::sync::Arc<TunnelCounters>> = {
            let state = pool.inner.state.lock();
            state
                .entries
                .iter()
                .map(|e| std::sync::Arc::clone(e.tunnel.counters()))
                .collect()
        };
        let mut seq = 0u8;
        let mut window = |delivered: u64, handed: u64, arq: (u64, u64)| {
            seq = seq.wrapping_add(1);
            for counters in &counters {
                counters
                    .delivered
                    .fetch_add(delivered, std::sync::atomic::Ordering::Relaxed);
                counters.note_peer_health(arq, handed, seq);
            }
        };
        window(7 << 20, 8 << 20, (100_000, 1_000));
        for _ in 0..20 {
            pool.carrier_rule_step();
        }
        assert_eq!(
            choice.carrier(),
            Carrier::Mhd,
            "a healthy window moves nothing"
        );

        // The degraded pair — a tenth re-sent, 81 % delivered — for the three
        // windows the rule confirms over.
        for _ in 0..3 {
            window(6_500_000, 8 << 20, (100_000, 10_000));
            for _ in 0..20 {
                pool.carrier_rule_step();
            }
        }
        assert_eq!(
            choice.carrier(),
            Carrier::Tcp,
            "the verdict moved the endpoint: {:?}",
            pool.snapshot()
        );
        assert!(
            pool.inner.shared.probe.lock().unwrap().active.is_none(),
            "a losing verdict does not probe"
        );
        assert!(
            pool.snapshot().handover.is_some(),
            "and it hands the convicted tunnel over: {:?}",
            pool.snapshot()
        );
        drop(pool);
        tokio::time::sleep(std::time::Duration::from_millis(1)).await;
    }

    /// A probe is one tunnel among the pool's: new streams are spread over all
    /// of them, not routed to the probe first. The first cut put the probe
    /// first in every placement, which on short-lived traffic made the
    /// incumbents drain and every probe read "materially more" — a statement
    /// about placement rather than about carriers.
    #[cfg(all(feature = "mhd", feature = "client"))]
    #[tokio::test]
    async fn a_probe_tunnel_is_placed_like_any_other() {
        let (pool, _rxs) = duplex_pool_on(Carrier::Mhd, 3, 3);
        {
            let mut state = pool.inner.state.lock();
            state.entries.push(PoolEntry {
                carrier: Carrier::Tcp,
                phase: TunnelPhase::Serving,
                tunnel: as_lane(duplex_tunnel()),
                _shutdown: tokio::sync::watch::channel(false).0,
            });
        }
        pool.inner.shared.probe.lock().unwrap().active =
            Some((Carrier::Tcp, std::time::Instant::now()));
        let mut streams = Vec::new();
        for _ in 0..8 {
            streams.push(
                pool.open_stream_for(crate::protocol::ServiceId::new(1))
                    .await
                    .expect("an open"),
            );
        }
        let per_tunnel: Vec<(usize, Carrier)> = pool
            .snapshot()
            .tunnels
            .iter()
            .map(|(streams, _, _, carrier)| (*streams, *carrier))
            .collect();
        let probe_streams: usize = per_tunnel
            .iter()
            .filter(|(_, carrier)| *carrier == Carrier::Tcp)
            .map(|(streams, _)| *streams)
            .sum();
        let incumbent_streams: usize = per_tunnel
            .iter()
            .filter(|(_, carrier)| *carrier == Carrier::Mhd)
            .map(|(streams, _)| *streams)
            .sum();
        assert!(
            probe_streams > 0 && incumbent_streams > 0,
            "eight opens over three mhd tunnels and one probe use both: {per_tunnel:?}"
        );
        assert!(
            probe_streams <= 3,
            "the probe takes a share, not every stream: {per_tunnel:?}"
        );
    }

    /// The probe lifecycle on a real pool: the delivery signal confirms, a
    /// tunnel is handed to the other carrier, and the *carried bytes* decide —
    /// more, and the endpoint's choice moves (`prefer` is the authority, the
    /// switch cooldown included); less, and the tunnel comes back with a
    /// backoff. The verdicts are driven by the same per-tunnel byte counters
    /// the pool snapshot exposes, exactly as production feeds them.
    #[tokio::test]
    async fn the_probe_moves_the_pool_when_the_probed_carrier_carries_more() {
        // A Mhd-carrier pool with a live choice: the probe hands a tunnel to
        // tcp, and a Move verdict goes through the choice's `prefer`.
        let (pool, _rxs, choice) =
            duplex_pool_with_choice_rules(Carrier::Mhd, 2, 2, rules(true, false));
        let counters: Vec<std::sync::Arc<TunnelCounters>> = {
            let state = pool.inner.state.lock();
            state
                .entries
                .iter()
                .map(|e| std::sync::Arc::clone(e.tunnel.counters()))
                .collect()
        };

        // Baseline window: the peer hands both tunnels 8 MiB and this end
        // delivers nearly all of it — then the losing windows the rule reads.
        let mut seq = 0u8;
        // Deltas in: the peer's report is a delta since its last one, and this
        // end's own counter is cumulative for the connection's life.
        let mut window = |delivered: u64, handed: u64, arq: (u64, u64)| {
            seq = seq.wrapping_add(1);
            for counters in &counters {
                counters
                    .delivered
                    .fetch_add(delivered, std::sync::atomic::Ordering::Relaxed);
                counters.note_peer_health(arq, handed, seq);
            }
        };
        window(7 << 20, 8 << 20, (100_000, 1_000));
        for _ in 0..20 {
            pool.carrier_rule_step();
        }
        assert!(
            pool.inner.shared.probe.lock().unwrap().active.is_none(),
            "a delivering window starts nothing"
        );

        // Suspicious windows until the probe starts: the peer keeps handing
        // 8 MiB and this end delivers 95 % of it while re-sending a tenth of
        // its datagrams — the shape a merely lossy path has, which is what a
        // probe is for. A tunnel that is *losing* does not probe any more: it
        // moves the endpoint's choice (see the verdict tests below).
        for _ in 0..200 {
            window(7_600_000, 8 << 20, (100_000, 10_000));
            for _ in 0..20 {
                pool.carrier_rule_step();
            }
            if pool.inner.shared.probe.lock().unwrap().active.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let probed = pool
            .inner
            .shared
            .probe
            .lock()
            .unwrap()
            .active
            .as_ref()
            .map(|(carrier, _)| *carrier)
            .expect("the confirmed suspicion starts a probe");
        assert_eq!(probed, Carrier::Tcp, "a Mhd pool probes tcp");
        assert!(
            pool.snapshot().handover.is_some(),
            "the probe is a real handover: {snap:?}",
            snap = pool.snapshot()
        );

        // Wait for the handover to dial the probe's replacement, then let the
        // probe tunnel carry materially more than the incumbent tunnels: the
        // written half of the byte counters is what `probe_carried_bytes`
        // differences, and the window below is 16 MiB against 8.6 — 1.86x,
        // past the 1.5x edge with the measured 1.9x+ of the divergent cells to
        // spare.
        for _ in 0..400 {
            pool.maintain().await;
            if pool.probe_tunnel_of(probed).is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let probe_id = pool
            .probe_tunnel_of(probed)
            .expect("the probe's tunnel arrives with the handover's dial");
        // One more suspicious window so the suspicion's health sample has a
        // baseline, then the probe's carrying window.
        window(7_600_000, 8 << 20, (100_000, 10_000));
        let probe_counters: std::sync::Arc<TunnelCounters> = {
            let state = pool.inner.state.lock();
            state
                .entries
                .iter()
                .find(|e| e.tunnel.id() == probe_id)
                .map(|e| std::sync::Arc::clone(e.tunnel.counters()))
                .expect("the probe tunnel is held")
        };
        // 16 MiB on the probe against the 8.6 MiB the incumbent carried in the
        // same window: 1.86x, past the 1.5x edge.
        probe_counters
            .delivered
            .fetch_add(16 << 20, std::sync::atomic::Ordering::Relaxed);
        for counters in &counters {
            if !std::sync::Arc::ptr_eq(counters, &probe_counters) {
                counters
                    .delivered
                    .fetch_add(1 << 20, std::sync::atomic::Ordering::Relaxed);
            }
        }
        for _ in 0..20 {
            pool.carrier_rule_step();
        }
        assert!(
            choice.carrier() == Carrier::Tcp,
            "a Move verdict moves the endpoint's choice: {snap:?}",
            snap = pool.snapshot()
        );
        assert!(
            pool.inner.shared.probe.lock().unwrap().active.is_none(),
            "the verdict closes the probe"
        );
    }

    /// The other half of the same lifecycle: a probe whose carrier carries
    /// clearly less gives the tunnel back and parks the pool in its backoff,
    /// so a merely lossy path pays one split tunnel and then nothing.
    /// Needs both carriers: a probe hands a tunnel to the carrier the pool is
    /// not riding, and a build without `mhd` has only one to ride.
    #[cfg(feature = "mhd")]
    #[tokio::test]
    async fn the_probe_gives_the_tunnel_back_when_the_probed_carrier_carries_less() {
        let (pool, _rxs, choice) =
            duplex_pool_with_choice_rules(Carrier::Mhd, 2, 2, rules(true, false));
        let counters: Vec<std::sync::Arc<TunnelCounters>> = {
            let state = pool.inner.state.lock();
            state
                .entries
                .iter()
                .map(|e| std::sync::Arc::clone(e.tunnel.counters()))
                .collect()
        };
        let mut seq = 0u8;
        // Deltas in: the peer's report is a delta since its last one, and this
        // end's own counter is cumulative for the connection's life.
        let mut window = |delivered: u64, handed: u64, arq: (u64, u64)| {
            seq = seq.wrapping_add(1);
            for counters in &counters {
                counters
                    .delivered
                    .fetch_add(delivered, std::sync::atomic::Ordering::Relaxed);
                counters.note_peer_health(arq, handed, seq);
            }
        };
        window(7 << 20, 8 << 20, (100_000, 1_000));
        for _ in 0..20 {
            pool.carrier_rule_step();
        }
        for _ in 0..200 {
            window(7_600_000, 8 << 20, (100_000, 10_000));
            for _ in 0..20 {
                pool.carrier_rule_step();
            }
            if pool.inner.shared.probe.lock().unwrap().active.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let probed = pool
            .inner
            .shared
            .probe
            .lock()
            .unwrap()
            .active
            .as_ref()
            .map(|(carrier, _)| *carrier)
            .expect("the suspicion starts a probe");
        for _ in 0..400 {
            pool.maintain().await;
            if pool.probe_tunnel_of(probed).is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let probe_id = pool
            .probe_tunnel_of(probed)
            .expect("the probe's tunnel arrives");
        window(7_600_000, 8 << 20, (100_000, 10_000));
        // The probe carries a *tenth* of the incumbent average: a clear
        // Revert — and above the idle-window floor, so the comparison is a
        // measurement and not the routing artifact the floor exists to hold.
        let probe_counters: std::sync::Arc<TunnelCounters> = {
            let state = pool.inner.state.lock();
            state
                .entries
                .iter()
                .find(|e| e.tunnel.id() == probe_id)
                .map(|e| std::sync::Arc::clone(e.tunnel.counters()))
                .expect("the probe tunnel is held")
        };
        probe_counters
            .delivered
            .fetch_add(8_192 * 20, std::sync::atomic::Ordering::Relaxed);
        for counters in &counters {
            if !std::sync::Arc::ptr_eq(counters, &probe_counters) {
                counters
                    .delivered
                    .fetch_add(1 << 20, std::sync::atomic::Ordering::Relaxed);
            }
        }
        for _ in 0..20 {
            pool.maintain().await;
        }
        {
            // Scoped: the guard must not cross the `await` below (clippy's
            // await-holding check, and the right discipline anyway).
            let probe = pool.inner.shared.probe.lock().unwrap();
            assert!(probe.active.is_none(), "a Revert verdict closes the probe");
            assert!(
                probe
                    .backoff_until
                    .is_some_and(|until| until > std::time::Instant::now()),
                "a probe that came back parks the pool in its backoff"
            );
        }
        assert_eq!(
            choice.carrier(),
            Carrier::Mhd,
            "a Revert verdict leaves the endpoint's choice alone"
        );
        // Same reason as the Move test: the registry entry must expire before
        // the parallel byte-sum test reads it.
        drop(pool);
        tokio::time::sleep(std::time::Duration::from_millis(1)).await;
    }

    /// The whole chain, not just the verdict: the rule reads the pool's own
    /// counters, confirms over windows, and hands a tunnel over to TCP — with
    /// the replacement dialed by the repair path exactly as in production.
    #[tokio::test]
    async fn the_carrier_rule_hands_a_tunnel_over_after_its_ticks() {
        // A Mhd-carrier pool: the rule's move is Mhd → Tcp, and a handover
        // looks for Mhd entries in the pool it runs on.
        let (pool, _rxs) = duplex_pool_on_rules(Carrier::Mhd, 2, 2, rules(true, false));
        let counters: Vec<std::sync::Arc<TunnelCounters>> = {
            let state = pool.inner.state.lock();
            state
                .entries
                .iter()
                .map(|e| std::sync::Arc::clone(e.tunnel.counters()))
                .collect()
        };

        // A baseline window: the peer hands each tunnel 8 MiB and this end
        // delivers nearly all of it — the healthy-lossy shape the old re-send
        // share misfired on.
        let mut seq = 0u8;
        let mut handed_total: u64 = 0;
        // Deltas in, cumulative counters out: the peer's report and this end's
        // own counter are both cumulative for the connection's life, and the rule
        // is what differences them.
        let mut window = |delivered: u64, handed: u64| {
            seq = seq.wrapping_add(1);
            handed_total = handed_total.saturating_add(handed);
            for counters in &counters {
                counters
                    .delivered
                    .fetch_add(delivered, std::sync::atomic::Ordering::Relaxed);
                counters.note_peer_health((100_000, 1_000), handed, seq);
            }
        };
        window(7 << 20, 8 << 20);
        // One window is 20 maintenance ticks; the pool's own task shares this
        // rule, so the test drives enough ticks and asserts the *outcome*.
        for _ in 0..20 {
            pool.carrier_rule_step();
        }
        assert!(pool.snapshot().handover.is_none());

        // Losing windows until the handover fires: the peer keeps handing over
        // 8 MiB and this end delivers 1 MiB of it — 12.5 %.
        for _ in 0..200 {
            window(1 << 20, 8 << 20);
            for _ in 0..20 {
                pool.carrier_rule_step();
            }
            if pool.snapshot().handover.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let snap = pool.snapshot();
        assert!(
            snap.handover.is_some(),
            "a tunnel that stops delivering hands over: {snap:?}"
        );
        assert_eq!(
            snap.handover.as_ref().map(|(_, to, _)| *to),
            Some(Carrier::Tcp),
            "the replacement rides tcp: {snap:?}"
        );

        // After the fire, a window that delivers again resets the streak: the
        // rule waits for a fresh verdict before it can move another tunnel.
        window(8 << 20, 8 << 20);
        for _ in 0..20 {
            pool.carrier_rule_step();
        }
        assert_eq!(
            *pool.inner.shared.rule_streak.lock().unwrap(),
            0,
            "a delivering window resets the streak after the move"
        );
    }

    /// The suspicion: a tunnel re-sending a share of its window *suspects*
    /// the carrier and starts the probe — measured on the policed condition
    /// (27 % share, delivery pinned at 99 %) this is the only local signal
    /// that fires at all; a healthy sender (3.5 % median) suspects nothing.
    #[test]
    fn the_share_suspicion_starts_what_the_probe_decides() {
        const MIB: u64 = 1 << 20;
        let before = vec![(7usize, (100_000u64, 1u64, 5 * MIB, 5 * MIB))];
        // Policed-shaped: 27 % re-sent, everything delivered — the delivery
        // verdict reads nothing here and the share must.
        let policed = vec![(7, (200_000, 27_000, 5 * MIB + 8 * MIB, 13 * MIB))];
        assert_eq!(carrier_rule_verdict(&before, &policed), None);
        let share = carrier_rule_suspicion(&before, &policed).expect("27 % suspects");
        assert!(share > 20.0, "{share}");

        // Healthy: 3.5 % re-sent — no suspicion.
        let healthy = vec![(7, (200_000, 3_500, 5 * MIB + 8 * MIB, 13 * MIB))];
        assert_eq!(carrier_rule_suspicion(&before, &healthy), None);

        // A tunnel carrying too little to judge suspects nothing: one stray
        // re-send must not start a probe.
        let tiny = vec![(7, (100, 20, 5 * MIB + 4_096, 5 * MIB + 4_096))];
        assert_eq!(carrier_rule_suspicion(&before, &tiny), None);

        // A tunnel that joined between the samples has no window.
        let joined = vec![(9, (100_000, 50_000, 1, MIB))];
        assert_eq!(carrier_rule_suspicion(&before, &joined), None);
    }

    /// The probe's verdict: the two carriers' carried bytes per second per
    /// tunnel, separated by the same 1.5x edge the lane policy uses. An idle
    /// path is held, not failed — calling it is how a probe would flunk a
    /// quiet tunnel.
    #[test]
    fn the_probe_verdict_separates_the_carriers() {
        use ProbeVerdict::{Hold, Move, Revert};

        // Level: within the edge either way — hold, and look again.
        assert_eq!(probe_verdict(100.0, 120.0), Hold);
        assert_eq!(probe_verdict(100.0, 150.0), Hold, "1.5x is the edge itself");
        assert_eq!(probe_verdict(150.0, 100.0), Hold);

        // The measured separation on the divergent cells is 1.9x and up, so
        // the probe has room: a probed carrier carrying half again or more
        // than the incumbent's average tunnel moves the pool, and carrying
        // clearly less gives the tunnel back.
        assert_eq!(probe_verdict(100.0, 151.0), Move);
        assert_eq!(probe_verdict(100.0, 20.0), Revert);
        assert_eq!(
            probe_verdict(0.0, 1.0),
            Move,
            "an idle incumbent loses to anything"
        );

        // Nothing moved through either side: nothing to compare, and a probe
        // that called it here would flunk an idle path.
        assert_eq!(probe_verdict(0.0, 0.0), Hold);
    }

    /// The probe's window arithmetic: the pool carrier's tunnels average
    /// (a probe is one tunnel, the incumbent several), the probe tunnel is
    /// excluded from that average, and a tunnel with no previous sample
    /// contributes nothing.
    #[test]
    fn probe_carried_bytes_averages_the_incumbent_tunnels() {
        const MIB: u64 = 1 << 20;
        // Cumulative delivered bytes: two incumbent tunnels and the probe.
        let last = vec![
            (1usize, (0u64, 0, MIB, MIB)),
            (2, (0, 0, MIB, MIB)),
            (9, (0, 0, 0, MIB)),
        ];
        let now = vec![
            (1, (0, 0, 3 * MIB, MIB)),
            (2, (0, 0, MIB + MIB / 2, MIB)),
            (9, (0, 0, 3 * MIB, MIB)),
        ];
        let (chosen, probe) = probe_carried_bytes(&last, &now, 9);
        // Incumbents moved 2 MiB and 0.5 MiB; their average is 1.25 MiB.
        assert_eq!(chosen, MIB + MIB / 4, "the incumbent tunnels average");
        assert_eq!(probe, 3 * MIB, "the probe tunnel's own window");

        // A tunnel that joined between the samples has no window.
        let joined_last = vec![(7usize, (0, 0, MIB, MIB))];
        let joined_now = vec![(7, (0, 0, MIB + 1, MIB))];
        let (chosen, probe) = probe_carried_bytes(&joined_last, &joined_now, 7);
        assert_eq!(probe, 1, "the probe's own window is counted");
        assert_eq!(chosen, 0, "an incumbent with no window contributes nothing");
    }

    /// A tunnel's byte counts accumulate per tunnel, and the pool snapshot
    /// exposes them cumulatively so a policy can difference two snapshots into
    /// a window.
    ///
    /// This tests the accumulator; the *wiring* (counting every read and write
    /// of a mux channel) is exercised by the mux end-to-end suites, which
    /// carry traffic through the forwarding wrapper that calls it.
    #[tokio::test]
    async fn tunnel_byte_counts_accumulate_per_tunnel() {
        let (pool, _rxs) = duplex_pool(2, 2);
        let mut streams = Vec::new();
        for _ in 0..2 {
            streams.push(
                pool.open_stream_for(crate::protocol::ServiceId::new(1))
                    .await
                    .expect("an open"),
            );
        }
        // Two polls on the first tunnel, one on the second, on both sides of
        // the counter: the pairs add up apart, never mixed.
        streams[0].count_bytes(100, 10);
        streams[1].count_bytes(7, 0);
        streams[0].count_bytes(50, 5);

        let snap = pool.snapshot();
        // The snapshot carries one pair per tunnel, in pool order; the
        // counting itself is verified by summing: 150/15 on the tunnel that
        // took both polls, 7/0 on the other.
        let total_delivered: u64 = snap.bytes.iter().map(|(d, _)| *d).sum();
        let total_written: u64 = snap.bytes.iter().map(|(_, w)| *w).sum();
        assert_eq!(total_delivered, 157, "delivered adds up across tunnels");
        assert_eq!(total_written, 15, "written adds up across tunnels");
        assert_eq!(snap.bytes.len(), 2, "one pair per tunnel: {snap:?}");
        // The client's own read of the same counters (the tunnel-stats line's
        // source) sees this pool's pair among the process's live pools. The
        // process total is asserted as a *superset*, not an equality: the
        // suite runs its pools in parallel, and another test's pool carrying
        // its own bytes is not this test's subject.
        let seen = crate::core::client::tunnel_bytes();
        assert!(
            seen.iter().any(|(d, w)| *d >= 150 && *w >= 15),
            "tunnel_bytes carries this pool's counted pair: {seen:?}"
        );
        let seen_delivered: u64 = seen.iter().map(|(d, _)| *d).sum();
        let seen_written: u64 = seen.iter().map(|(_, w)| *w).sum();
        assert!(
            seen_delivered >= 157 && seen_written >= 15,
            "{seen_delivered} {seen_written}"
        );
    }

    #[tokio::test]
    async fn client_opens_streams_server_receives() {
        let (client_io, server_io) = tokio::io::duplex(64 * 1024);

        let (inbound_tx, mut inbound_rx) = mpsc::channel(4);
        let server_task = tokio::spawn(run_server_tunnel(server_io, mux_config(), inbound_tx));

        let (_shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
        let tunnel = ClientTunnel::start(client_io, mux_config(), shutdown_rx);

        // Open a stream and push some bytes through
        let mut stream = tunnel.open_stream().await.unwrap();
        stream.write_all(b"ping").await.unwrap();
        stream.flush().await.unwrap();

        let mut server_stream = inbound_rx.recv().await.unwrap();
        let mut buf = [0u8; 4];
        server_stream.read_exact(&mut buf).await.unwrap();
        assert_eq!(&buf, b"ping");

        // Reply on the same stream: full duplex
        server_stream.write_all(b"pong").await.unwrap();
        let mut buf = [0u8; 4];
        stream.read_exact(&mut buf).await.unwrap();
        assert_eq!(&buf, b"pong");

        drop(tunnel);
        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn read_first_stream_is_announced_to_the_server() {
        // Regression test for the 0.7.0 data-path stall: production data
        // channels are server-speaks-first, so the client starts by READING
        // the freshly opened stream. yamux attaches the stream's SYN flag to
        // its first outbound frame; without an explicit empty-write kick the
        // SYN is never emitted and neither peer ever sees the stream.
        let (client_io, server_io) = tokio::io::duplex(64 * 1024);

        let (inbound_tx, mut inbound_rx) = mpsc::channel(4);
        let server_task = tokio::spawn(run_server_tunnel(server_io, mux_config(), inbound_tx));

        let (_shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
        let tunnel = ClientTunnel::start(client_io, mux_config(), shutdown_rx);

        let mut stream = tunnel.open_stream().await.unwrap();

        // The server receives the stream even though the client has not
        // written any payload, then speaks first like the pool pairing code.
        let server_side = tokio::spawn(async move {
            let mut server_stream =
                tokio::time::timeout(std::time::Duration::from_secs(2), inbound_rx.recv())
                    .await
                    .expect("server did not receive the read-only stream")
                    .expect("server tunnel closed");
            server_stream.write_all(b"go").await.unwrap();
            let mut buf = [0u8; 4];
            server_stream.read_exact(&mut buf).await.unwrap();
            assert_eq!(&buf, b"ping");
        });

        let mut cmd = [0u8; 2];
        tokio::time::timeout(
            std::time::Duration::from_secs(2),
            stream.read_exact(&mut cmd),
        )
        .await
        .expect("server command never arrived")
        .unwrap();
        assert_eq!(&cmd, b"go");

        stream.write_all(b"ping").await.unwrap();
        server_side.await.unwrap();

        drop(tunnel);
        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn client_opens_streams_over_real_tcp() {
        use tokio::net::{TcpListener, TcpStream};

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (inbound_tx, mut inbound_rx) = mpsc::channel(4);

        let server = tokio::spawn(async move {
            let (sock, _) = listener.accept().await.unwrap();
            run_server_tunnel(sock, mux_config(), inbound_tx).await;
        });

        let client_sock = TcpStream::connect(addr).await.unwrap();
        let (_shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
        let tunnel = ClientTunnel::start(client_sock, mux_config(), shutdown_rx);

        // Open several streams back-to-back before reading anything
        let mut streams = Vec::new();
        for i in 0..4 {
            let mut s = tunnel.open_stream().await.unwrap();
            s.write_all(format!("msg{i}").as_bytes()).await.unwrap();
            streams.push(s);
        }

        // Server side mirrors production pooling: write a command INTO each
        // accepted stream (like StartForwardTcp) BEFORE the client reads it.
        for i in 0..4 {
            let mut s = inbound_rx.recv().await.unwrap();
            s.write_all(format!("cmd{i}").as_bytes()).await.unwrap();
            // hold the stream alive like the pool pairing task would
            tokio::spawn(async move {
                let mut echo = [0u8; 8];
                // keep reading so window updates flow
                loop {
                    match s.read(&mut echo).await {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {}
                    }
                }
            });
        }

        // Client reads the commands back: each stream must carry exactly the
        // command the server wrote into it, which is what a read-only pooled
        // stream's SYN announcement buys.
        for (i, stream) in streams.iter_mut().enumerate() {
            let mut buf = [0u8; 5];
            let read =
                tokio::time::timeout(std::time::Duration::from_secs(2), stream.read(&mut buf))
                    .await
                    .expect("stream {i}: the command never arrived")
                    .expect("stream {i}: the stream read failed");
            assert!(read > 0, "stream {i}: the server closed it with no command");
            assert_eq!(
                &buf[..read],
                format!("cmd{i}").as_bytes(),
                "stream {i} carried the wrong command"
            );
        }
        drop(streams);
        drop(tunnel);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn rapid_opens_without_immediate_consumer() {
        // Mimic production pool pre-creation: many open requests arrive
        // back-to-back while the server-side consumer has not read anything.
        use tokio::net::{TcpListener, TcpStream};

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (inbound_tx, inbound_rx) = mpsc::channel(4);

        let server = tokio::spawn(async move {
            let (sock, _) = listener.accept().await.unwrap();
            run_server_tunnel(sock, mux_config(), inbound_tx).await;
        });

        let client_sock = TcpStream::connect(addr).await.unwrap();
        let (_shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
        let tunnel = ClientTunnel::start(client_sock, mux_config(), shutdown_rx);

        // Fire 12 opens concurrently without awaiting them in order.
        let mut handles = Vec::new();
        for i in 0..12 {
            let t = tunnel.clone();
            handles.push(tokio::spawn(async move {
                let mut s =
                    tokio::time::timeout(std::time::Duration::from_secs(3), t.open_stream())
                        .await
                        .expect("open_stream timed out")
                        .expect("open failed");
                s.write_all(format!("m{i}").as_bytes()).await.unwrap();
            }));
        }
        // Give the client driver time to wedge if it is going to: every open
        // must complete inside two seconds even though the server side reads
        // none of them yet.
        for _ in 0..10 {
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            if handles.iter().all(tokio::task::JoinHandle::is_finished) {
                break;
            }
        }
        let done = handles.iter().filter(|h| h.is_finished()).count();
        assert_eq!(done, 12, "driver wedged");

        // Dropping the receiver closes the tunnel from the consumer side;
        // the server driver must then exit cleanly.
        drop(inbound_rx);
        let _ = tokio::time::timeout(std::time::Duration::from_secs(3), server)
            .await
            .expect("server driver did not exit after consumer dropped");
    }

    #[tokio::test]
    async fn open_after_idle_period() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        use tokio::net::{TcpListener, TcpStream};

        // Production failure signature: initial pooled opens succeed, then
        // after an idle period a NEW open never completes.
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (inbound_tx, mut inbound_rx) = mpsc::channel(64);

        let mut client_sock = TcpStream::connect(addr).await.unwrap();
        let mut server_sock = {
            let (s, _) = listener.accept().await.unwrap();
            s
        };
        // Mimic production: hello + ack bytes flow on the socket BEFORE the
        // yamux sessions are constructed.
        client_sock.write_all(&[0u8; 34]).await.unwrap();
        let mut hello = [0u8; 34];
        server_sock.read_exact(&mut hello).await.unwrap();
        let mut ack = [0u8; 1];
        server_sock.write_all(&ack).await.unwrap();
        client_sock.read_exact(&mut ack).await.unwrap();

        let (_shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
        let server = tokio::spawn(async move {
            run_server_tunnel(server_sock, mux_config(), inbound_tx).await;
        });

        let tunnel = ClientTunnel::start(client_sock, mux_config(), shutdown_rx);

        // Phase 1: burst of 8 opens like the pool pre-creation
        let mut first = Vec::new();
        for i in 0..8 {
            let mut s = tunnel.open_stream().await.expect("phase1 open failed");
            s.write_all(format!("msg{i}").as_bytes()).await.unwrap();
            first.push(s);
        }
        // Drain server side fully
        for i in 0..8 {
            let mut srv_stream =
                tokio::time::timeout(std::time::Duration::from_secs(3), inbound_rx.recv())
                    .await
                    .expect("recv timed out")
                    .unwrap();
            let mut buf = [0u8; 4];
            tokio::time::timeout(
                std::time::Duration::from_secs(3),
                srv_stream.read_exact(&mut buf),
            )
            .await
            .expect("read_exact timed out")
            .unwrap();
            assert_eq!(&buf, format!("msg{i}").as_bytes());
        }

        // Phase 2: go idle, then try one more open
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        let mut s = tokio::time::timeout(std::time::Duration::from_secs(2), tunnel.open_stream())
            .await
            .expect("open after idle TIMED OUT")
            .expect("open failed");
        s.write_all(b"late").await.unwrap();
        let mut srv_stream = inbound_rx.recv().await.unwrap();
        let mut buf = [0u8; 4];
        srv_stream.read_exact(&mut buf).await.unwrap();
        assert_eq!(&buf, b"late");

        drop(first);
        drop(tunnel);
        server.await.unwrap();
    }

    /// A pool over `n` in-memory tunnels, pinned at its configured `count`.
    /// The caller keeps the shutdown senders; the pool drops its own copy of
    /// each tunnel's when it removes the tunnel.
    fn duplex_pool(n: usize, count: usize) -> (TunnelPool, Vec<mpsc::Receiver<MuxStream>>) {
        duplex_pool_on(Carrier::Tcp, n, count)
    }

    /// The same, on the named carrier: the carrier rule's tests need a pool
    /// whose entries ride Mhd, because its move is `Mhd → Tcp` and a
    /// `begin_handover` refuses to look for Mhd entries in a Tcp pool.
    fn duplex_pool_on(
        carrier: Carrier,
        n: usize,
        count: usize,
    ) -> (TunnelPool, Vec<mpsc::Receiver<MuxStream>>) {
        duplex_pool_on_rules(carrier, n, count, PoolOptions::from_env())
    }

    /// The same, with the pool's switches stated by the fixture instead of
    /// read from the environment: the rule tests set one rule and leave the
    /// rest at their production defaults.
    fn duplex_pool_on_rules(
        carrier: Carrier,
        n: usize,
        count: usize,
        options: PoolOptions,
    ) -> (TunnelPool, Vec<mpsc::Receiver<MuxStream>>) {
        let mut tunnels = Vec::new();
        let mut rxs = Vec::new();
        for _ in 0..n {
            let (client_io, server_io) = tokio::io::duplex(64 * 1024);
            let (tx, rx) = mpsc::channel(8);
            let server = tokio::spawn(run_server_tunnel(server_io, mux_config(), tx));
            std::mem::forget(server);
            let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
            std::mem::forget(shutdown_tx);
            tunnels.push((
                as_lane(ClientTunnel::start_with_health(
                    client_io,
                    Some(crate::transport::health::SessionHealth::new()),
                    mux_config(),
                    shutdown_rx,
                )),
                tokio::sync::watch::channel(false).0,
            ));
            rxs.push(rx);
        }
        let pool = TunnelPool::with_choice(
            carrier,
            "test".to_owned(),
            tunnels,
            count,
            None,
            std::sync::Arc::new(move || carrier),
            std::sync::Arc::new(PinRegistry::new()),
            options,
        );
        (pool, rxs)
    }

    /// The switches a fixture turns on, everything else at its production
    /// default: a test states the rule it exercises instead of mutating
    /// process-wide state, so one test's switch cannot leak into the next test
    /// in the same binary.
    fn rules(carrier_rule: bool, rate_rule: bool) -> PoolOptions {
        PoolOptions {
            carrier_rule,
            rate_rule,
            death_rule: true,
            hatch_at: None,
            carrier_choice: None,
        }
    }

    /// The mhd pool whose tunnels the test can take down: each one's server
    /// task is kept, so a death happens the way a path makes it happen rather
    /// than by editing the entries behind the pool's back.
    #[cfg(all(feature = "mhd", feature = "client"))]
    fn killable_pool(
        n: usize,
        count: usize,
        choice: &std::sync::Arc<crate::transport::carrier::CarrierChoice>,
    ) -> (
        TunnelPool,
        Vec<tokio::task::JoinHandle<()>>,
        Vec<mpsc::Receiver<MuxStream>>,
    ) {
        killable_pool_rules(n, count, choice, PoolOptions::from_env())
    }

    /// The same, with the pool's switches stated by the fixture.
    #[cfg(all(feature = "mhd", feature = "client"))]
    fn killable_pool_rules(
        n: usize,
        count: usize,
        choice: &std::sync::Arc<crate::transport::carrier::CarrierChoice>,
        options: PoolOptions,
    ) -> (
        TunnelPool,
        Vec<tokio::task::JoinHandle<()>>,
        Vec<mpsc::Receiver<MuxStream>>,
    ) {
        let mut tunnels = Vec::new();
        let mut servers = Vec::new();
        let mut rxs = Vec::new();
        for _ in 0..n {
            let (client_io, server_io) = tokio::io::duplex(64 * 1024);
            let (tx, rx) = mpsc::channel(8);
            servers.push(tokio::spawn(run_server_tunnel(server_io, mux_config(), tx)));
            let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
            std::mem::forget(shutdown_tx);
            tunnels.push((
                as_lane(ClientTunnel::start_with_health(
                    client_io,
                    Some(crate::transport::health::SessionHealth::new()),
                    mux_config(),
                    shutdown_rx,
                )),
                tokio::sync::watch::channel(false).0,
            ));
            rxs.push(rx);
        }
        let pool = TunnelPool::with_choice(
            Carrier::Mhd,
            "test".to_owned(),
            tunnels,
            count,
            None,
            std::sync::Arc::new(|| Carrier::Mhd),
            std::sync::Arc::new(PinRegistry::new()),
            options.with_carrier_choice(Some(std::sync::Arc::clone(choice))),
        );
        (pool, servers, rxs)
    }

    /// The duplex pool with a live `CarrierChoice` installed, so a probe's
    /// `Move` verdict has the authority to act on: the rule's moves go through
    /// `prefer`, and a pool without a choice can still hand a tunnel over but
    /// cannot move the endpoint.
    fn duplex_pool_with_choice_rules(
        carrier: Carrier,
        n: usize,
        count: usize,
        options: PoolOptions,
    ) -> (
        TunnelPool,
        Vec<mpsc::Receiver<MuxStream>>,
        std::sync::Arc<crate::transport::carrier::CarrierChoice>,
    ) {
        // `CarrierChoice::new` already returns an `Arc<Self>`.
        let choice = crate::transport::carrier::CarrierChoice::new("probe-test:1");
        let (pool, rxs) = {
            let mut tunnels = Vec::new();
            let mut rxs = Vec::new();
            for _ in 0..n {
                let (client_io, server_io) = tokio::io::duplex(64 * 1024);
                let (tx, rx) = mpsc::channel(8);
                tokio::spawn(run_server_tunnel(server_io, mux_config(), tx));
                let (_shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
                tunnels.push((
                    as_lane(ClientTunnel::start_with_health(
                        client_io,
                        Some(crate::transport::health::SessionHealth::new()),
                        mux_config(),
                        shutdown_rx,
                    )),
                    tokio::sync::watch::channel(false).0,
                ));
                rxs.push(rx);
            }
            let pins = std::sync::Arc::new(PinRegistry::new());
            // A dialer is part of the probe's own mechanics: the handover's
            // Dialing phase dials the probe's replacement through it, so a
            // fixture without one can never produce the tunnel the probe is
            // supposed to measure.
            let dial: Dialer = std::sync::Arc::new(|_: Carrier| {
                Box::pin(async move {
                    Ok((
                        as_lane(duplex_tunnel()),
                        tokio::sync::watch::channel(false).0,
                    ))
                })
            });
            (
                TunnelPool::with_choice(
                    carrier,
                    "test".to_owned(),
                    tunnels,
                    count,
                    Some(dial),
                    std::sync::Arc::new(move || carrier),
                    pins,
                    options.with_carrier_choice(Some(std::sync::Arc::clone(&choice))),
                ),
                rxs,
            )
        };
        (pool, rxs, choice)
    }

    /// One in-memory tunnel whose server side drains every stream it is sent:
    /// the unit these pool fixtures are built from, and the unit a *repair*
    /// dials.
    fn duplex_tunnel() -> ClientTunnel {
        let (client_io, server_io) = tokio::io::duplex(64 * 1024);
        let (tx, mut rx) = mpsc::channel::<MuxStream>(8);
        tokio::spawn(async move { while rx.recv().await.is_some() {} });
        std::mem::forget(tokio::spawn(run_server_tunnel(server_io, mux_config(), tx)));
        let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
        std::mem::forget(shutdown_tx);
        ClientTunnel::start(client_io, mux_config(), shutdown_rx)
    }

    /// A pool that starts with `n` in-memory tunnels and is configured for
    /// `count`: every repair dials one more, until the count is reached.
    /// The split follows what each kind of traffic carried, not a fixed quarter:
    /// a session whose bulk dominates gives the kernel carrier most of the pool,
    /// and one that carries equal parts splits it evenly — either way the datagram
    /// carrier keeps at least one tunnel.
    #[tokio::test]
    async fn a_mixed_session_splits_the_pool_by_what_each_kind_carried() {
        use crate::transport::pool::{Observation, ServiceClass};
        let pool = growable_pool(4, 4);
        let bulk = crate::protocol::ServiceId::new(1);
        let chat = crate::protocol::ServiceId::new(2);
        // One class only — here bulk — is one answer for the whole session: there
        // is nothing to split against. This fixture rides the kernel carrier
        // already, so the bulk-only answer has nothing to move either (the move
        // itself is its own test below).
        for _ in 0..8 {
            pool.inner.shared.note_observation(bulk, Observation::Bulk);
        }
        assert_eq!(pool.inner.target_mix(4), None);
        assert_eq!(
            pool.inner.shared.class_of(bulk),
            ServiceClass::Conversational
        );
        for _ in 0..8 {
            pool.inner.shared.note_observation(bulk, Observation::Bulk);
        }
        assert_eq!(pool.inner.shared.class_of(bulk), ServiceClass::Bulk);
        assert_eq!(pool.inner.target_mix(4), None, "still one kind");
        // The other kind appears with the same weight: half the pool each.
        for _ in 0..16 {
            pool.inner.shared.note_observation(chat, Observation::Small);
        }
        assert_eq!(pool.inner.target_mix(4), Some((2, 2)));
        // More bulk volume moves the split towards the kernel carrier, and the
        // datagram carrier keeps one tunnel to itself.
        for _ in 0..56 {
            pool.inner.shared.note_observation(bulk, Observation::Bulk);
        }
        assert_eq!(pool.inner.target_mix(4), Some((1, 3)));
        assert_eq!(pool.inner.target_mix(8), Some((1, 7)));
        assert_eq!(pool.inner.target_mix(2), Some((1, 1)));
        // A pool of one cannot hold two carriers.
        assert_eq!(pool.inner.target_mix(1), None);
    }

    /// A session whose only service is bulk moves the pool to the kernel
    /// carrier, one tunnel short of all of it — and a session that rides the
    /// kernel carrier already has nothing to move.
    ///
    /// This is the conservatism of §11.4(b) of `MHD-FINALIZATION-PLAN.md`
    /// removed: the class was only ever read for *placement*, so a bulk-only
    /// session kept every tunnel on the datagram carrier and the bulk traffic
    /// with it, at the carrier gap the same plan records. The datagram carrier
    /// keeps one tunnel because the class is a measurement and can be revised —
    /// a service that turns out conversational lands on a warm lane instead of
    /// paying a cold grow.
    #[tokio::test]
    async fn a_bulk_only_session_moves_the_pool_to_the_kernel_carrier() {
        use crate::transport::pool::Observation;
        let bulk = crate::protocol::ServiceId::new(1);
        let pool = growable_pool_on(Carrier::Mhd, 4, 4);
        for _ in 0..16 {
            pool.inner.shared.note_observation(bulk, Observation::Bulk);
        }
        assert_eq!(
            pool.inner.shared.class_of(bulk),
            crate::transport::pool::ServiceClass::Bulk
        );
        assert_eq!(
            pool.inner.target_mix(4),
            Some((1, 3)),
            "bulk-only: the pool moves, and one datagram lane stays warm"
        );
        assert_eq!(pool.inner.target_mix(8), Some((1, 7)));
        assert_eq!(pool.inner.target_mix(2), Some((1, 1)));
        assert_eq!(
            pool.inner.target_mix(1),
            None,
            "a pool of one cannot hold two carriers"
        );
        // The next dial is the carrier the move asked for, and the surplus
        // datagram tunnels are the ones given back — never a carrying one.
        {
            let state = pool.inner.state.lock();
            assert_eq!(
                pool.inner.wanted_carrier(&state.entries, 4),
                Carrier::Tcp,
                "a bulk-only session dials the kernel carrier"
            );
            assert_eq!(
                pool.inner.spare_owed(&state.entries, state.count),
                Some(Carrier::Tcp),
                "and the pool is owed a tunnel on it"
            );
        }
        // A pool that already rides the kernel carrier is not moved anywhere:
        // the bulk-only answer is about the datagram carrier, not about bulk.
        let on_tcp = growable_pool_on(Carrier::Tcp, 4, 4);
        for _ in 0..16 {
            on_tcp
                .inner
                .shared
                .note_observation(bulk, Observation::Bulk);
        }
        assert_eq!(on_tcp.inner.target_mix(4), None);
    }

    /// A full pool on one carrier, with both kinds of service in the session,
    /// takes **one** extra tunnel on the short carrier and gives it back as soon
    /// as a tunnel of the over-represented carrier is idle.
    ///
    /// This is the mix end to end without a socket: the class, the spare, the
    /// dial, and the trim.
    #[tokio::test]
    async fn a_mixed_session_adds_one_tunnel_on_the_short_carrier_and_gives_it_back() {
        use crate::transport::pool::{CLASS_WINDOW, Observation};
        let pool = growable_pool_on(Carrier::Mhd, 4, 4);
        let bulk = crate::protocol::ServiceId::new(1);
        let chat = crate::protocol::ServiceId::new(2);
        let spare = || {
            let state = pool.inner.state.lock();
            pool.inner.spare_owed(&state.entries, state.count)
        };
        // One kind of service only: nothing to converge on. The *conversational*
        // kind, because a session whose only service is bulk is the one case that
        // does move the pool — it has its own test below.
        for _ in 0..(CLASS_WINDOW * 2) {
            pool.inner.shared.note_observation(chat, Observation::Small);
        }
        assert_eq!(spare(), None);
        // The second kind appears, and the pool owes the kernel carrier one
        // tunnel.
        for _ in 0..(CLASS_WINDOW * 2) {
            pool.inner.shared.note_observation(bulk, Observation::Bulk);
        }
        assert_eq!(spare(), Some(Carrier::Tcp));
        // The dwell is `MixGate`'s business and has its own tests; let the gate
        // accept the target here so this test stays about the spare dial and the
        // trim instead of waiting two seconds for the clock.
        {
            let target = pool.inner.target_mix(4);
            let now = std::time::Instant::now();
            let mut gate = pool.inner.shared.mix_gate.lock().unwrap();
            assert!(
                !gate.allows(target, now),
                "the first sighting of a target is only a candidate"
            );
            assert!(
                gate.allows(target, now + crate::transport::pool::MIX_DWELL),
                "the gate accepts a target that held for the dwell"
            );
        }
        // The repair dials it: one more tunnel, riding the short carrier.
        pool.repair().await;
        {
            let state = pool.inner.state.lock();
            assert_eq!(
                state.entries.len(),
                5,
                "the spare is one tunnel, not a resize"
            );
            assert_eq!(
                state
                    .entries
                    .iter()
                    .filter(|entry| entry.carrier == Carrier::Tcp)
                    .count(),
                1,
                "the spare rides the carrier the mix was short of"
            );
        }
        // A second spare is still owed while the split is short — two, so that a
        // move of several tunnels costs fewer rounds of waiting for one to empty.
        assert_eq!(spare(), Some(Carrier::Tcp), "the split is still short");
        pool.repair().await;
        {
            let state = pool.inner.state.lock();
            assert_eq!(state.entries.len(), 6, "at most two spares, never more");
        }
        // Two is the ceiling: the pool does not grow a third time.
        assert_eq!(spare(), None);
        // Every tunnel is idle, so the over-represented carrier gives one back per
        // tick until the pool is at its configured count again.
        pool.trim_step();
        assert_eq!(pool.inner.state.lock().entries.len(), 5);
        pool.trim_step();
        {
            let state = pool.inner.state.lock();
            assert_eq!(
                state.entries.len(),
                4,
                "the pool returns to its configured count"
            );
            assert_eq!(
                state
                    .entries
                    .iter()
                    .filter(|entry| entry.carrier == Carrier::Tcp)
                    .count(),
                2,
                "and keeps the tunnels the mix bought"
            );
        }
    }

    /// A short pool is the repair's business, and the repair dials the carrier
    /// the mix is short of — so the mix is reachable without a spare whenever a
    /// tunnel dies.
    #[tokio::test]
    async fn a_repair_dials_the_carrier_the_mix_is_short_of() {
        use crate::transport::pool::Observation;
        let pool = growable_pool(4, 4);
        for _ in 0..16 {
            pool.inner
                .shared
                .note_observation(crate::protocol::ServiceId::new(1), Observation::Bulk);
        }
        for _ in 0..16 {
            pool.inner
                .shared
                .note_observation(crate::protocol::ServiceId::new(2), Observation::Small);
        }
        let (wanted, uniform, targets) = {
            let state = pool.inner.state.lock();
            let wanted = pool.inner.wanted_carrier(&state.entries, 4);
            let uniform = state
                .entries
                .first()
                .map(|entry| entry.carrier)
                .expect("the fixture has tunnels");
            assert!(
                state.entries.iter().all(|entry| entry.carrier == uniform),
                "the fixture is uniform, so the short carrier is the other one"
            );
            (wanted, uniform, pool.inner.target_mix(4))
        };
        assert_ne!(
            wanted, uniform,
            "a uniform pool is short of the carrier the mix wants, so that is the one dialled"
        );
        let (mhd_target, tcp_target) = targets.expect("a mixed session owes a split");
        let short = match wanted {
            Carrier::Mhd => mhd_target,
            Carrier::Tcp => tcp_target,
        };
        assert!(short >= 1, "the carrier it dials is one the mix asked for");
    }

    /// A profile pinned to `carrier = "tcp"` is an operator's decision for that
    /// server, not a starting point the class policy can override: a mixed
    /// session on it must not grow datagram spares.
    #[cfg(feature = "client")]
    #[tokio::test]
    async fn a_tcp_profile_does_not_let_the_class_policy_add_mhd() {
        use crate::config::CarrierPreference;
        use crate::transport::carrier::CarrierChoice;
        use crate::transport::pool::{CLASS_WINDOW, Observation};

        let choice = CarrierChoice::with_preference("tcp-profile:1", CarrierPreference::Tcp);
        let preferred_choice = std::sync::Arc::clone(&choice);
        let carrier = choice.carrier();
        let pool = TunnelPool::with_choice(
            carrier,
            "tcp-profile".to_owned(),
            Vec::new(),
            4,
            None,
            std::sync::Arc::new(move || preferred_choice.carrier()),
            std::sync::Arc::new(PinRegistry::new()),
            PoolOptions::from_env().with_carrier_choice(Some(choice)),
        );
        let bulk = crate::protocol::ServiceId::new(1);
        let chat = crate::protocol::ServiceId::new(2);
        for _ in 0..(CLASS_WINDOW * 2) {
            pool.inner.shared.note_observation(bulk, Observation::Bulk);
            pool.inner.shared.note_observation(chat, Observation::Small);
        }
        assert_eq!(
            pool.inner.target_mix(4),
            None,
            "a profile pinned to tcp must not ask the class policy for mhd spares"
        );
    }

    /// The damping in the pool itself: a target change right after a
    /// successful reshape does not move the pool, while a lost tunnel is still
    /// repaired at once. This is issue #13's 7 -> 8 -> 7 bounded to one change
    /// per reshape cooldown, without touching failure repair.
    #[tokio::test]
    async fn a_mix_reshape_is_damped_but_a_lost_tunnel_is_still_repaired() {
        use crate::transport::pool::{CLASS_WINDOW, Observation};
        let pool = growable_pool_on(Carrier::Mhd, 4, 4);
        let bulk = crate::protocol::ServiceId::new(1);
        let chat = crate::protocol::ServiceId::new(2);
        for _ in 0..(CLASS_WINDOW * 2) {
            pool.inner.shared.note_observation(chat, Observation::Small);
            pool.inner.shared.note_observation(bulk, Observation::Bulk);
        }
        // Half the traffic each: the mix wants two kernel and two datagram
        // tunnels, and the first target applies at once.
        assert_eq!(pool.inner.target_mix(4), Some((2, 2)));
        let layouts = || {
            let state = pool.inner.state.lock();
            let mhd = state
                .entries
                .iter()
                .filter(|entry| entry.carrier == Carrier::Mhd)
                .count();
            (mhd, state.entries.len() - mhd, state.entries.len())
        };
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while layouts() != (2, 2, 4) && std::time::Instant::now() < deadline {
            pool.maintain().await;
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert_eq!(
            layouts(),
            (2, 2, 4),
            "the accepted target converges (spares added, old carriers trimmed)"
        );
        // The traffic shifts conversational: the mix now wants three datagram
        // tunnels and one kernel one, so it would add a datagram spare and give
        // a kernel tunnel back. The target has changed, and the pool's reshape
        // cooldown is running: neither may happen yet.
        for _ in 0..(CLASS_WINDOW * 4) {
            pool.inner.shared.note_observation(chat, Observation::Small);
        }
        assert_eq!(pool.inner.target_mix(4), Some((3, 1)));
        // Let the 500 ms debounce pass so the *changed* target is the stable
        // one the policy would act on; the gate still refuses it.
        tokio::time::sleep(std::time::Duration::from_millis(600)).await;
        assert!(
            !pool.trim_step(),
            "a changed target must not reshape the pool at once"
        );
        pool.repair().await;
        assert_eq!(
            layouts(),
            (2, 2, 4),
            "the pool stays where the accepted target left it"
        );
        // A dead tunnel is failure repair, not optimisation: the pool short of
        // its count refills at once, gate or no gate. Kill both datagram
        // tunnels so the refill cannot be mistaken for a mix spare.
        {
            let state = pool.inner.state.lock();
            for entry in state
                .entries
                .iter()
                .filter(|entry| entry.carrier == Carrier::Mhd)
            {
                entry.tunnel.mark_dead();
            }
        }
        pool.reap_dead();
        assert_eq!(pool.size(), 2);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while pool.size() < 4 && std::time::Instant::now() < deadline {
            pool.repair().await;
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert_eq!(
            pool.size(),
            4,
            "a pool short of its count is repaired at once, cooldown or not"
        );
        // The timeline says which cause each change was: the spares and trims
        // `mix`, the deaths `dead`, the refill `repair`.
        let events: Vec<(bool, &str)> = pool
            .inner
            .shared
            .events
            .lock()
            .unwrap()
            .iter()
            .map(|e| (e.grow, e.reason))
            .collect();
        assert!(
            events
                .iter()
                .any(|(grow, reason)| *grow && *reason == "mix"),
            "the mix's size changes read `mix`: {events:?}"
        );
        assert!(
            events
                .iter()
                .any(|(grow, reason)| !*grow && *reason == "mix"),
            "a mix trim reads `mix`: {events:?}"
        );
        assert!(
            events
                .iter()
                .any(|(grow, reason)| *grow && *reason == "repair"),
            "the refill of a dead tunnel reads `repair`: {events:?}"
        );
        assert_eq!(
            events.iter().rev().find(|(grow, _)| *grow).map(|(_, r)| *r),
            Some("repair"),
            "the last growth was failure repair, not a mix spare: {events:?}"
        );
    }

    /// A trim is optimisation convergence too, and the timeline says `mix` —
    /// never `repair`, whose meaning is a failure.
    #[tokio::test]
    async fn a_mix_trim_is_logged_as_optimisation_not_repair() {
        use crate::transport::pool::{CLASS_WINDOW, Observation};
        // One tunnel over its count, with a mixed target and no reshape yet:
        // the first target applies at once and gives the spare back.
        let pool = growable_pool_on(Carrier::Mhd, 5, 4);
        let bulk = crate::protocol::ServiceId::new(1);
        let chat = crate::protocol::ServiceId::new(2);
        for _ in 0..(CLASS_WINDOW * 2) {
            pool.inner.shared.note_observation(chat, Observation::Small);
            pool.inner.shared.note_observation(bulk, Observation::Bulk);
        }
        assert_eq!(pool.inner.target_mix(4), Some((2, 2)));
        // The first target must hold for the dwell before the trim acts.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while pool.size() > 4 && std::time::Instant::now() < deadline {
            pool.maintain().await;
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert_eq!(pool.size(), 4, "the accepted target gives the spare back");
        let last = pool
            .inner
            .shared
            .events
            .lock()
            .unwrap()
            .last()
            .map(|e| (e.grow, e.reason));
        assert_eq!(
            last,
            Some((false, "mix")),
            "a trim is mix convergence, not a repair"
        );
    }

    /// The delivery guard: a tunnel that is **alive but delivering badly** —
    /// no death, no failed dial, and a stream far below the 4 MiB drain-point
    /// threshold — moves the endpoint's decision to TCP and hands one tunnel
    /// over; a merely busy sender that still delivers does not.
    #[cfg(feature = "mhd")]
    #[tokio::test]
    async fn the_delivery_guard_moves_a_tunnel_that_is_alive_but_undelivering() {
        let (pool, _rxs, choice) =
            duplex_pool_with_choice_rules(Carrier::Mhd, 2, 2, rules(false, false));
        let counters: Vec<std::sync::Arc<TunnelCounters>> = {
            let state = pool.inner.state.lock();
            state
                .entries
                .iter()
                .map(|e| std::sync::Arc::clone(e.tunnel.counters()))
                .collect()
        };
        let mut seq = 0u8;
        let mut window = |delivered: u64, handed: u64, arq: (u64, u64)| {
            seq = seq.wrapping_add(1);
            for counters in &counters {
                counters
                    .delivered
                    .fetch_add(delivered, std::sync::atomic::Ordering::Relaxed);
                counters.note_peer_health(arq, handed, seq);
            }
        };
        // A healthy baseline window, then healthy-but-lossy ones: re-sending is
        // a probe's subject (the off-by-default carrier rule), not the guard's.
        window(7 << 20, 8 << 20, (100_000, 1_000));
        for _ in 0..20 {
            pool.delivery_guard_step();
        }
        for _ in 0..CARRIER_RULE_CONFIRM_TICKS {
            window(7_900_000, 8 << 20, (100_000, 11_401));
            for _ in 0..20 {
                pool.delivery_guard_step();
            }
        }
        assert_eq!(
            choice.carrier(),
            Carrier::Mhd,
            "a merely re-sending path that still delivers is not the guard's verdict"
        );
        assert!(pool.snapshot().handover.is_none());
        // Now the tunnel stays up but delivers a tenth of a short stream: 256
        // KiB handed a second — nowhere near the 4 MiB the drain-point move
        // needs — and 25 KiB arrives.
        for _ in 0..CARRIER_RULE_CONFIRM_TICKS {
            window(25 * 1024, 256 * 1024, (100_000, 1_000));
            for _ in 0..20 {
                pool.delivery_guard_step();
            }
        }
        assert_eq!(
            choice.carrier(),
            Carrier::Tcp,
            "alive but undelivering moves the endpoint's decision"
        );
        assert!(
            pool.snapshot().handover.is_some(),
            "and it hands one tunnel over"
        );
        // The action is bounded: a further burst of losing windows inside the
        // switch cooldown does not drain another tunnel.
        pool.inner.state.lock().handover = None;
        for _ in 0..CARRIER_RULE_CONFIRM_TICKS {
            window(25 * 1024, 256 * 1024, (100_000, 1_000));
            for _ in 0..20 {
                pool.delivery_guard_step();
            }
        }
        assert!(
            pool.snapshot().handover.is_none(),
            "at most one bounded action per switch cooldown"
        );
    }

    /// `MOLEHILL_TUNNEL_CARRIER_RULE=1` supersedes the delivery guard: the rule
    /// already runs these verdicts plus the probe, so the guard stands down
    /// rather than acting twice on one window.
    #[cfg(feature = "mhd")]
    #[tokio::test]
    async fn the_delivery_guard_stands_down_when_the_carrier_rule_is_on() {
        let (pool, _rxs, choice) =
            duplex_pool_with_choice_rules(Carrier::Mhd, 2, 2, rules(true, false));
        let counters: Vec<std::sync::Arc<TunnelCounters>> = {
            let state = pool.inner.state.lock();
            state
                .entries
                .iter()
                .map(|e| std::sync::Arc::clone(e.tunnel.counters()))
                .collect()
        };
        let mut seq = 0u8;
        for _ in 0..CARRIER_RULE_CONFIRM_TICKS {
            seq = seq.wrapping_add(1);
            for counters in &counters {
                counters
                    .delivered
                    .fetch_add(25 * 1024, std::sync::atomic::Ordering::Relaxed);
                counters.note_peer_health((100_000, 1_000), 256 * 1024, seq);
            }
            for _ in 0..20 {
                pool.delivery_guard_step();
            }
        }
        assert_eq!(
            choice.carrier(),
            Carrier::Mhd,
            "the opt-in carrier rule owns this evidence when it is enabled"
        );
        assert!(pool.snapshot().handover.is_none());
    }

    fn growable_pool(n: usize, count: usize) -> TunnelPool {
        growable_pool_on(Carrier::Tcp, n, count)
    }

    /// The same fixture, riding the carrier the test needs: the mix policy is
    /// about which carrier a pool holds, so a test that shows it moving one has to
    /// start from a pool that rides the other.
    fn growable_pool_on(carrier: Carrier, n: usize, count: usize) -> TunnelPool {
        let dial: Dialer = std::sync::Arc::new(|_: Carrier| {
            Box::pin(async move {
                Ok((
                    as_lane(duplex_tunnel()),
                    tokio::sync::watch::channel(false).0,
                ))
            })
        });
        let initial: Vec<(
            std::sync::Arc<dyn PoolLane>,
            tokio::sync::watch::Sender<bool>,
        )> = (0..n)
            .map(|_| {
                (
                    as_lane(duplex_tunnel()),
                    tokio::sync::watch::channel(false).0,
                )
            })
            .collect();
        TunnelPool::with_dialer(
            carrier,
            "stripes".to_owned(),
            initial,
            count,
            Some(dial),
            std::sync::Arc::new(PinRegistry::new()),
        )
    }

    /// The same, with the dialer counted: how many times the pool repaired, as
    /// a number a test can assert on.
    fn counting_pool(
        n: usize,
        count: usize,
        dials: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    ) -> TunnelPool {
        let dial: Dialer = std::sync::Arc::new(move |_: Carrier| {
            let dials = std::sync::Arc::clone(&dials);
            Box::pin(async move {
                dials.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Ok((
                    as_lane(duplex_tunnel()),
                    tokio::sync::watch::channel(false).0,
                ))
            })
        });
        let initial: Vec<(
            std::sync::Arc<dyn PoolLane>,
            tokio::sync::watch::Sender<bool>,
        )> = (0..n)
            .map(|_| {
                (
                    as_lane(duplex_tunnel()),
                    tokio::sync::watch::channel(false).0,
                )
            })
            .collect();
        TunnelPool::with_dialer(
            Carrier::Tcp,
            "stripes".to_owned(),
            initial,
            count,
            Some(dial),
            std::sync::Arc::new(PinRegistry::new()),
        )
    }

    /// Open one stripe group of `stripes` streams the way the client does —
    /// each stripe avoiding the tunnels the group already holds — and return
    /// the tunnel ids the group landed on.
    async fn open_one_stripe_group(pool: &TunnelPool, stripes: usize) -> Vec<usize> {
        let mut used = Vec::with_capacity(stripes);
        let mut streams = Vec::with_capacity(stripes);
        for _ in 0..stripes {
            let stream = pool
                .open_stream_on_distinct(crate::protocol::ServiceId::new(1), &used, stripes)
                .await
                .expect("a stripe of the group must open");
            used.push(stream.tunnel_id());
            streams.push(stream);
        }
        // Hold the streams until the whole group is placed, so a lease cannot
        // retire mid-group and change what the next stripe avoids.
        drop(streams);
        used
    }

    /// A stripe group larger than its pool shares the tunnels that exist
    /// instead of dialing: `k > count` distinct-stripe opens all succeed, the
    /// pool stays exactly `count`, and the dialer is never called.
    ///
    /// The group's exclusion is a preference, not a constraint (D24), and a
    /// pinned pool cannot dial a tunnel per stripe: capacity is what the
    /// configuration says, so the extra stripes ride the tunnels the group
    /// already has.
    #[tokio::test]
    async fn a_stripe_group_larger_than_the_pool_shares_it_without_dialing() {
        use std::sync::Arc;
        use std::sync::atomic::AtomicUsize;

        const COUNT: usize = 2;
        const STRIPES: usize = 5;
        let dials = Arc::new(AtomicUsize::new(0));
        let pool = counting_pool(COUNT, COUNT, Arc::clone(&dials));
        assert_eq!(
            pool.snapshot().count,
            COUNT,
            "the configured count is reported"
        );

        let used = open_one_stripe_group(&pool, STRIPES).await;
        assert_eq!(used.len(), STRIPES, "every stripe of the group opened");
        assert_eq!(
            dials.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "a pinned pool never dials for a stripe group"
        );
        assert_eq!(pool.size(), COUNT, "the pool stays at its configured count");
        assert_eq!(pool.snapshot().grows, 0, "no establishment was recorded");
        assert_eq!(
            used.iter().collect::<std::collections::HashSet<_>>().len(),
            COUNT,
            "the group spreads over the tunnels it has, sharing them: {used:?}"
        );
    }

    /// D14's other half: a refused repair *stops* the repair dials. The
    /// maintenance tick runs every 50 ms, so without the hold a client at the
    /// server's `max_tunnels` cap would dial-and-be-refused twenty
    /// times a second against the server's accept path.
    #[tokio::test]
    async fn a_refused_repair_holds_the_pool_back() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        // A dialer that always refuses, counted: the shape the server's
        // `max_tunnels` valve takes at the pool.
        let dials = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&dials);
        let dial: Dialer = Arc::new(move |_: Carrier| {
            let counter = Arc::clone(&counter);
            Box::pin(async move {
                counter.fetch_add(1, Ordering::SeqCst);
                Err("refused by the server's tunnel valve".to_owned())
            })
        });
        let pool = TunnelPool::with_dialer(
            Carrier::Tcp,
            "refused".to_owned(),
            Vec::new(),
            4,
            Some(dial),
            Arc::new(PinRegistry::new()),
        );
        assert!(!pool.growth_held_off(), "nothing has failed yet");

        pool.grow(GrowReason::Repair).await;
        assert!(
            pool.growth_held_off(),
            "a failed repair must hold the next one off"
        );

        // While the hold stands, no tick dials again.
        let attempts = dials.load(Ordering::SeqCst);
        assert!(attempts >= 1, "the refused repair was attempted");
        for _ in 0..5 {
            pool.maintain().await;
        }
        assert_eq!(
            dials.load(Ordering::SeqCst),
            attempts,
            "no dial while the repair is held off"
        );
        assert_eq!(pool.snapshot().size, 0, "no tunnel appeared while held");

        // A tunnel dying (or one being removed) is what makes a retry
        // meaningful again.
        pool.release_growth_hold();
        assert!(!pool.growth_held_off());
    }

    /// D24: a stripe group's channels arrive as back-to-back requests, and the
    /// reservation is charged before the first `await`, so back-to-back opens
    /// take back-to-back least-loaded places — a group of K lands on K
    /// **distinct** tunnels whenever the pool has K.
    #[tokio::test]
    async fn back_to_back_opens_land_on_distinct_tunnels() {
        let (pool, _rxs) = duplex_pool(4, 4);
        let mut streams = Vec::new();
        for _ in 0..3 {
            streams.push(
                pool.open_stream_for(crate::protocol::ServiceId::new(1))
                    .await
                    .expect("an open"),
            );
        }
        let used: Vec<usize> = pool
            .snapshot()
            .tunnels
            .iter()
            .map(|(streams, _, _, _)| *streams)
            .collect();
        assert_eq!(
            used.iter().filter(|n| **n > 0).count(),
            3,
            "three opens on a four-tunnel pool must use three tunnels: {used:?}"
        );
        assert_eq!(
            used.iter().filter(|n| **n == 1).count(),
            3,
            "one stream per tunnel, none doubled up: {used:?}"
        );
        assert_eq!(pool.size(), 4, "the pool is exactly its count: {used:?}");
        assert_eq!(pool.snapshot().count, 4);
        drop(streams);
    }

    /// More opens than tunnels still all produce a stream: a pinned pool
    /// reuses what it has instead of failing a visitor, and the extra opens
    /// never push it past its configured count.
    #[tokio::test]
    async fn more_opens_than_tunnels_still_answer_every_open() {
        let (pool, _rxs) = duplex_pool(2, 2);
        let mut streams = Vec::new();
        for _ in 0..4 {
            streams.push(
                pool.open_stream_for(crate::protocol::ServiceId::new(1))
                    .await
                    .expect("an open"),
            );
        }
        assert_eq!(streams.len(), 4, "every open still produced a stream");
        let used: Vec<usize> = pool
            .snapshot()
            .tunnels
            .iter()
            .map(|(streams, _, _, _)| *streams)
            .collect();
        assert_eq!(used, vec![2, 2], "the pool reuses both tunnels: {used:?}");
        assert_eq!(pool.size(), 2, "the pool never grows for load");
        drop(streams);
    }

    /// Correctness first: a group the pool cannot spread over still opens
    /// every stripe. `count` is the pool's width, so the third and fourth
    /// stripe reuse the two tunnels — exactly the behaviour a striped visitor
    /// had before the group had a name, and the reason the exclusion is a
    /// preference rather than a constraint.
    #[tokio::test]
    async fn a_stripe_group_the_pool_cannot_spread_over_still_opens() {
        let pool = growable_pool(2, 2);
        let mut used: Vec<usize> = Vec::new();
        let mut streams = Vec::new();
        for _ in 0..4 {
            let lease = pool
                .open_stream_on_distinct(crate::protocol::ServiceId::new(1), &used, 4)
                .await
                .expect("every stripe must still open");
            used.push(lease.tunnel_id());
            streams.push(lease);
        }
        assert_eq!(pool.size(), 2, "the count bounds the spread");
        assert_eq!(pool.snapshot().count, 2);
        let distinct: std::collections::HashSet<usize> = used.iter().copied().collect();
        assert_eq!(
            distinct.len(),
            2,
            "the group can only spread as far as the pool allows: {used:?}"
        );
        let per_tunnel: Vec<usize> = pool
            .snapshot()
            .tunnels
            .iter()
            .map(|(streams, _, _, _)| *streams)
            .collect();
        assert_eq!(
            per_tunnel,
            vec![2, 2],
            "both tunnels are reused, evenly: {per_tunnel:?}"
        );
        drop(streams);
    }

    /// The stream count is a `Drop` charge: it must come back when the
    /// consumer lets the stream go, or no pool would ever look idle.
    #[tokio::test]
    async fn a_closed_stream_leaves_the_tunnel_count() {
        let (pool, _rxs) = duplex_pool(1, 1);
        let stream = pool
            .open_stream_for(crate::protocol::ServiceId::new(1))
            .await
            .expect("one open");
        assert_eq!(pool.snapshot().streams(), 1);
        drop(stream);
        assert_eq!(pool.snapshot().streams(), 0);
    }

    /// The placement ceiling is the only oversubscription protection a pinned
    /// pool has: a pool at its count whose every tunnel sits at the ceiling
    /// waits [`crate::transport::pool::CAPACITY_WAIT`] out and then refuses the
    /// visitor — telling the operator once, at INFO, which key widens the pool
    /// — and a stream retiring under the wait lets the next one in.
    #[tokio::test]
    async fn a_pool_at_its_placement_ceiling_waits_then_refuses() {
        // The saturation notice is process-wide, and this is the only test that
        // drives a pool into saturation.
        POOL_SATURATED.clear();
        let (pool, _rxs) = duplex_pool(1, 1);
        let ceiling = pool.ceiling();
        assert_eq!(pool.size(), 1, "the pool is its configured count");

        let mut held = Vec::new();
        for _ in 0..ceiling {
            held.push(
                pool.open_stream_for(crate::protocol::ServiceId::new(1))
                    .await
                    .expect("an open under the ceiling"),
            );
        }
        assert_eq!(
            pool.snapshot()
                .tunnels
                .iter()
                .map(|(streams, _, _, _)| *streams)
                .sum::<usize>(),
            ceiling,
            "every stream slot this pool has is taken"
        );

        let refusal = pool
            .open_stream_for(crate::protocol::ServiceId::new(1))
            .await;
        assert!(
            matches!(&refusal, Err(OpenError::AtCapacity)),
            "a pool at its ceiling must refuse with AtCapacity after the wait: {:?}",
            refusal.map(|_| ())
        );

        // That refusal reported the saturation (INFO); the notice fires once
        // per process, so the next ones are DEBUG-only.
        assert!(
            !pool.report_saturation(),
            "the refusal above must have been the first report"
        );
        assert!(
            !pool.report_saturation(),
            "the notice must not fire twice per process"
        );
        POOL_SATURATED.clear();
        assert!(
            pool.report_saturation(),
            "a cleared notice reports the next saturation again"
        );
        assert!(!pool.report_saturation(), "and only once each time");

        // One stream retires: the next visitor is served by the pool that
        // exists, with no dial and no new tunnel.
        held.pop();
        let next = pool
            .open_stream_for(crate::protocol::ServiceId::new(1))
            .await
            .expect("a retiring stream must let the next visitor in");
        assert_eq!(pool.size(), 1, "the pool never dialed for the visitor");
        drop(next);
        drop(held);
    }

    /// A pool that came up short of its configured count repairs to it: the
    /// dialer is called once per missing tunnel and never past `count`.
    ///
    /// The pool starts with no tunnel at all — the state a service start whose
    /// establishment dials all failed leaves — so the open path dials one to
    /// answer its visitor and the maintenance tick finishes the repair.
    #[tokio::test]
    async fn a_pool_short_of_its_count_repairs_up_to_it() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        const COUNT: usize = 3;
        let calls = std::sync::Arc::new(AtomicUsize::new(0));
        let counter = std::sync::Arc::clone(&calls);
        let dial: Dialer = std::sync::Arc::new(move |_: Carrier| {
            let counter = std::sync::Arc::clone(&counter);
            Box::pin(async move {
                counter.fetch_add(1, Ordering::Relaxed);
                Ok((
                    as_lane(duplex_tunnel()),
                    tokio::sync::watch::channel(false).0,
                ))
            })
        });
        let pool = TunnelPool::with_dialer(
            Carrier::Tcp,
            "short".to_owned(),
            Vec::new(),
            COUNT,
            Some(dial),
            std::sync::Arc::new(PinRegistry::new()),
        );
        assert_eq!(pool.size(), 0, "the pool started with no tunnel");
        assert_eq!(
            pool.snapshot().count,
            COUNT,
            "but it is configured for its count"
        );

        let first = pool
            .open_stream_for(crate::protocol::ServiceId::new(1))
            .await
            .expect("the first open repairs a tunnel");
        assert_eq!(pool.size(), 1, "the open dialed exactly one tunnel");
        assert_eq!(pool.snapshot().grows, 1);
        drop(first);

        // The tick keeps repairing, one dial at a time, until the count.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while pool.size() < COUNT && std::time::Instant::now() < deadline {
            pool.maintain().await;
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert_eq!(pool.size(), COUNT, "the repair stopped at the count");
        assert_eq!(
            calls.load(Ordering::Relaxed),
            COUNT,
            "one dial per missing tunnel, never more"
        );

        // A complete pool has nothing to repair.
        for _ in 0..5 {
            pool.maintain().await;
        }
        assert_eq!(pool.size(), COUNT, "a complete pool stays at its count");
        assert_eq!(
            calls.load(Ordering::Relaxed),
            COUNT,
            "a complete pool dials nothing"
        );
    }

    /// The client's pin count is the UDP affinity accounting the hub and the
    /// snapshot read: a bound, active peer shows up against its tunnel, and
    /// releasing it takes the count back to zero.
    #[tokio::test]
    async fn pin_accounting_tracks_the_tunnels_peers() {
        let (pool, _rxs) = duplex_pool(2, 2);
        let id = pool
            .inner
            .state
            .lock()
            .entries
            .first()
            .map(|e| e.tunnel.id())
            .expect("two tunnels");
        assert_eq!(pool.pinned_peers(0), 0);
        pool.pins().bind(7, id);
        pool.pins().update(7, true);
        assert_eq!(pool.pinned_peers(0), 1);
        assert_eq!(pool.snapshot().pinned(), 1);
        pool.pins().update(7, false);
        assert_eq!(pool.pinned_peers(0), 0);
    }

    #[test]
    fn mux_config_is_total() {
        // The config is built from fixed internal constants; keep a guard
        // so a change to those constants cannot make the builder panic.
        let _ = mux_config();
    }

    #[test]
    fn default_window_keeps_auto_tunable_credit() {
        // Regression guard: yamux reserves `max_streams * 256 KiB` of the
        // connection window as guaranteed per-stream credit; the auto-tuner
        // may only allocate the remainder. A stream count that swallows the
        // whole window pins every stream at 256 KiB (measured: 0.1 Gbps at
        // 10 ms RTT, a ~30x drop from the tuned window).
        use crate::common::constants::{DEFAULT_MUX_MAX_STREAMS, DEFAULT_MUX_RECEIVE_WINDOW};

        const CREDIT: usize = 256 * 1024; // yamux DEFAULT_CREDIT
        let reserved = DEFAULT_MUX_MAX_STREAMS * CREDIT;
        assert!(
            DEFAULT_MUX_RECEIVE_WINDOW > reserved,
            "the credit reservation must not swallow the whole window"
        );
        assert!(
            DEFAULT_MUX_RECEIVE_WINDOW - reserved >= DEFAULT_MUX_RECEIVE_WINDOW / 2,
            "at least half the window must stay auto-tunable"
        );
        let _ = mux_config();
    }

    #[tokio::test]
    async fn pool_spreads_streams_over_tunnels() {
        // Two tunnels, four opens: the least-loaded rule must place two
        // streams on each tunnel, and every stream must survive a full round
        // trip. Each stream carries its own payload, so the assertions do not
        // depend on which tunnel the placement picked. A second burst then
        // takes the stream count past the pool's width: the extra streams
        // spread over the same two tunnels and the pool never grows.
        const TUNNELS: usize = 2;
        const OPENS: usize = 4;

        let mut tunnels = Vec::new();
        let mut per_tunnel_counts = Vec::new();
        // One shutdown sender per tunnel keeps every driver alive; the pool
        // holds it and dropping the pool stops all drivers.
        let mut shutdown_senders = Vec::new();

        for _ in 0..TUNNELS {
            let (client_io, server_io) = tokio::io::duplex(64 * 1024);
            let (inbound_tx, mut inbound_rx) = mpsc::channel::<MuxStream>(8);
            let counter = tokio::spawn(async move {
                let mut count = 0usize;
                while let Some(mut stream) = inbound_rx.recv().await {
                    count += 1;
                    let mut buf = [0u8; 8];
                    stream.read_exact(&mut buf).await.unwrap();
                    // Round trip: prove the stream is usable both ways before
                    // the client drops it.
                    stream.write_all(b"ok").await.unwrap();
                    stream.flush().await.unwrap();
                }
                count
            });
            let server = tokio::spawn(run_server_tunnel(server_io, mux_config(), inbound_tx));
            let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
            tunnels.push((
                as_lane(ClientTunnel::start(client_io, mux_config(), shutdown_rx)),
                shutdown_tx.clone(),
            ));
            shutdown_senders.push(shutdown_tx);
            per_tunnel_counts.push((counter, server));
        }

        let pool = TunnelPool::new(Carrier::Tcp, "test".to_owned(), tunnels, TUNNELS);
        assert_eq!(
            pool.snapshot().count,
            TUNNELS,
            "the pinned count is reported"
        );

        let mut live = Vec::new();
        for i in 0..OPENS {
            let mut s = pool
                .open_stream_for(crate::protocol::ServiceId::new(1))
                .await
                .unwrap();
            // Eight bytes, one payload per open: the receiving tunnel echoes
            // without needing to know its ordinal.
            s.write_all(format!("msg{i:05}").as_bytes()).await.unwrap();
            s.flush().await.unwrap();
            let mut ok = [0u8; 2];
            s.read_exact(&mut ok).await.unwrap();
            assert_eq!(&ok, b"ok");
            live.push(s);
        }
        // While the four streams are open, the least-loaded rule has put two
        // on each tunnel: that is the placement rule's observable outcome.
        assert_eq!(
            pool.snapshot()
                .tunnels
                .iter()
                .map(|(s, _, _, _)| *s)
                .collect::<Vec<_>>(),
            vec![OPENS / TUNNELS; TUNNELS],
            "the least-loaded rule must spread four opens evenly over two tunnels"
        );

        // More opens than the pool is wide: they are placed on the tunnels
        // that exist, and the pinned pool never dials a third.
        for i in 0..OPENS {
            let mut s = pool
                .open_stream_for(crate::protocol::ServiceId::new(1))
                .await
                .unwrap();
            s.write_all(format!("more{i:04}").as_bytes()).await.unwrap();
            s.flush().await.unwrap();
            let mut ok = [0u8; 2];
            s.read_exact(&mut ok).await.unwrap();
            assert_eq!(&ok, b"ok");
            live.push(s);
        }
        assert_eq!(pool.size(), TUNNELS, "the pool never grows for load");
        assert_eq!(
            pool.snapshot()
                .tunnels
                .iter()
                .map(|(s, _, _, _)| *s)
                .collect::<Vec<_>>(),
            vec![2 * OPENS / TUNNELS; TUNNELS],
            "the extra streams spread over the same tunnels"
        );
        drop(live);
        drop(pool);
        drop(shutdown_senders);

        for (counter, server) in per_tunnel_counts {
            let _ = tokio::time::timeout(std::time::Duration::from_secs(3), server).await;
            let count = tokio::time::timeout(std::time::Duration::from_secs(3), counter)
                .await
                .expect("tunnel counter did not finish")
                .unwrap();
            assert_eq!(count, 2 * OPENS / TUNNELS, "streams were not spread evenly");
        }
    }

    #[tokio::test]
    async fn pool_skips_dead_tunnel() {
        // Kill one tunnel's driver (drop its shutdown sender): opens must
        // fall through to the surviving tunnel instead of failing.
        let (client_io, server_io) = tokio::io::duplex(64 * 1024);
        let (client_io2, server_io2) = tokio::io::duplex(64 * 1024);

        let (tx1, mut rx1) = mpsc::channel(8);
        let (tx2, mut rx2) = mpsc::channel(8);
        let s1 = tokio::spawn(run_server_tunnel(server_io, mux_config(), tx1));
        let s2 = tokio::spawn(run_server_tunnel(server_io2, mux_config(), tx2));

        let (shutdown1, shutdown1_rx) = tokio::sync::watch::channel(false);
        let (shutdown2, shutdown2_rx) = tokio::sync::watch::channel(false);
        let t1 = ClientTunnel::start(client_io, mux_config(), shutdown1_rx);
        let t2 = ClientTunnel::start(client_io2, mux_config(), shutdown2_rx);
        let pool = TunnelPool::new(
            Carrier::Tcp,
            "test".to_owned(),
            vec![(as_lane(t1), shutdown1.clone()), (as_lane(t2), shutdown2)],
            2,
        );

        // Sanity: both tunnels work.
        let mut a = pool
            .open_stream_for(crate::protocol::ServiceId::new(1))
            .await
            .unwrap();
        a.write_all(b"aaaa").await.unwrap();
        let mut b = pool
            .open_stream_for(crate::protocol::ServiceId::new(1))
            .await
            .unwrap();
        b.write_all(b"bbbb").await.unwrap();
        let mut got = Vec::new();
        for rx in [&mut rx1, &mut rx2] {
            let mut s = rx.recv().await.unwrap();
            let mut buf = [0u8; 4];
            s.read_exact(&mut buf).await.unwrap();
            got.push(buf);
        }
        assert_eq!(got.len(), 2);

        // Shut tunnel 1 down; every subsequent open must still succeed on
        // tunnel 2 regardless of where the round-robin pointer stands.
        send_shutdown(&shutdown1);
        // Let the driver actually exit: an open that lands on the dying
        // driver while it is still draining its select loop would win the
        // race and return a stream that dies a moment later (WriteZero).
        // Once the driver is gone the pool's fall-through is deterministic.
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        for _ in 0..4 {
            let mut s = pool
                .open_stream_for(crate::protocol::ServiceId::new(1))
                .await
                .unwrap();
            s.write_all(b"cccc").await.unwrap();
        }
        for _ in 0..4 {
            let mut s = tokio::time::timeout(std::time::Duration::from_secs(3), rx2.recv())
                .await
                .expect("surviving tunnel stopped accepting streams")
                .unwrap();
            let mut buf = [0u8; 4];
            s.read_exact(&mut buf).await.unwrap();
            assert_eq!(&buf, b"cccc");
        }

        drop(a);
        drop(b);
        drop(pool);
        let _ = tokio::time::timeout(std::time::Duration::from_secs(3), s2).await;
        let _ = tokio::time::timeout(std::time::Duration::from_secs(3), s1).await;
    }

    fn send_shutdown(tx: &tokio::sync::watch::Sender<bool>) {
        tx.send(true).unwrap();
    }

    /// A two-tunnel mhd pool whose repairs record their dials and must ask for
    /// TCP: the fixture both handover tests start from.
    fn handover_pool(key: &str) -> (TunnelPool, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let dials = std::sync::Arc::new(AtomicUsize::new(0));
        let recorder = std::sync::Arc::clone(&dials);
        let dial: Dialer = std::sync::Arc::new(move |carrier| {
            let recorder = std::sync::Arc::clone(&recorder);
            Box::pin(async move {
                recorder.fetch_add(1, Ordering::SeqCst);
                assert_eq!(carrier, Carrier::Tcp);
                Ok((
                    as_lane(duplex_tunnel()),
                    tokio::sync::watch::channel(false).0,
                ))
            })
        });
        let initial = vec![
            (
                as_lane(duplex_tunnel()),
                tokio::sync::watch::channel(false).0,
            ),
            (
                as_lane(duplex_tunnel()),
                tokio::sync::watch::channel(false).0,
            ),
        ];
        let pool = TunnelPool::with_preference(
            Carrier::Mhd,
            key.to_owned(),
            initial,
            2,
            Some(dial),
            std::sync::Arc::new(|| Carrier::Tcp),
            std::sync::Arc::new(PinRegistry::new()),
        );
        (pool, dials)
    }

    /// A handover drains a tunnel with a live lease before replacing it, and
    /// places new streams on the tunnel that stays.
    ///
    /// The drain target is the least-loaded tunnel of the carrier, so the
    /// fixture puts a lease on *both* tunnels: with one open, the pool would
    /// (correctly) pick the idle tunnel and the maintenance tick would replace
    /// it before the test could see a lease holding anything. Two leases also
    /// make the assertion robust on a slow runner, where the 50 ms maintenance
    /// tick has long fired before the body finishes.
    #[tokio::test]
    async fn a_handover_excludes_new_streams_until_existing_lease_ends() {
        use std::sync::atomic::Ordering;

        let (pool, dials) = handover_pool("handover");
        let held = pool
            .open_stream_for(crate::protocol::ServiceId::new(1))
            .await
            .unwrap();
        let anchor = pool
            .open_stream_for(crate::protocol::ServiceId::new(1))
            .await
            .unwrap();
        assert_ne!(
            held.tunnel_id(),
            anchor.tunnel_id(),
            "back-to-back leases land on distinct tunnels"
        );
        assert!(pool.begin_handover(Carrier::Mhd, Carrier::Tcp));
        let snapshot = pool.snapshot();
        assert!(
            snapshot
                .draining
                .iter()
                .enumerate()
                .any(|(index, draining)| *draining && snapshot.tunnels[index].3 == Carrier::Mhd),
            "an mhd tunnel is unavailable to placement: {snapshot:?}"
        );
        assert!(
            snapshot.handover.is_some_and(|(_, carrier, phase)| {
                carrier == Carrier::Tcp && phase == "draining"
            }),
            "target carrier and phase are visible: {snapshot:?}"
        );
        let (draining_id, serving_id) = {
            let state = pool.inner.state.lock();
            let draining = state
                .entries
                .iter()
                .find(|entry| entry.phase == TunnelPhase::Draining)
                .expect("the handover drains one tunnel")
                .tunnel
                .id();
            let serving = state
                .entries
                .iter()
                .find(|entry| entry.phase == TunnelPhase::Serving)
                .expect("one tunnel keeps serving")
                .tunnel
                .id();
            (draining, serving)
        };
        // The drain must have landed on a tunnel that already carries a lease:
        // that lease is what keeps the tunnel alive across a maintenance tick,
        // and it is the state the assertions below are about.
        let (lease_on_draining, lease_elsewhere) = if held.tunnel_id() == draining_id {
            (held, anchor)
        } else {
            assert_eq!(
                anchor.tunnel_id(),
                draining_id,
                "the draining tunnel carries one of the two leases"
            );
            (anchor, held)
        };
        let replacement_stream = pool
            .open_stream_for(crate::protocol::ServiceId::new(1))
            .await
            .unwrap();
        assert_eq!(replacement_stream.tunnel_id(), serving_id);
        assert_eq!(
            dials.load(Ordering::SeqCst),
            0,
            "a lease on the draining tunnel keeps it intact"
        );
        drop(lease_on_draining);

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while (dials.load(Ordering::SeqCst) == 0
            || pool.size() < 2
            || pool.snapshot().handover.is_some())
            && std::time::Instant::now() < deadline
        {
            pool.maintain().await;
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert_eq!(
            dials.load(Ordering::SeqCst),
            1,
            "handover replaces one tunnel"
        );
        assert_eq!(pool.size(), 2, "pool count is preserved");
        assert!(
            pool.snapshot().handover.is_none(),
            "target tunnel completed handover"
        );
        assert!(
            pool.snapshot()
                .tunnels
                .iter()
                .any(|tunnel| tunnel.3 == Carrier::Tcp)
        );
        drop(lease_elsewhere);
        drop(replacement_stream);
        drop(pool);
    }

    /// A rule move drains the tunnel its evidence convicted, even when another
    /// tunnel of the carrier is emptier.
    ///
    /// The generic selection is least-loaded-first, which is right for the
    /// diagnostic hatch and for a probe returning its tunnel — neither has
    /// evidence naming a member. The rule does: draining the empty tunnel
    /// instead would leave the degrading carrier in service and log a tunnel
    /// that was not the one moved.
    #[tokio::test]
    async fn a_rule_move_drains_the_tunnel_its_evidence_convicted() {
        use std::sync::atomic::Ordering;

        let (pool, dials) = handover_pool("convicted");
        let mut leases = Vec::new();
        for _ in 0..3 {
            leases.push(
                pool.open_stream_for(crate::protocol::ServiceId::new(1))
                    .await
                    .unwrap(),
            );
        }
        // The busier tunnel is the one the evidence names: the generic
        // least-loaded selection would drain the other one, so this is what
        // makes the preference observable.
        let convicted = {
            let state = pool.inner.state.lock();
            let mut loads: Vec<(usize, usize)> = state
                .entries
                .iter()
                .map(|entry| (entry.tunnel.id(), entry.load().total()))
                .collect();
            loads.sort_unstable_by_key(|(_, load)| *load);
            assert_eq!(loads.len(), 2, "the fixture starts with two tunnels");
            assert!(
                loads[0].1 < loads[1].1,
                "one tunnel carries more streams: {loads:?}"
            );
            loads[1].0
        };
        assert_eq!(
            pool.begin_handover_on(Carrier::Mhd, Carrier::Tcp, Some(convicted)),
            Some(convicted),
            "the named tunnel is the one that drains"
        );
        {
            let state = pool.inner.state.lock();
            let drained = state
                .entries
                .iter()
                .find(|entry| entry.tunnel.id() == convicted)
                .expect("the convicted tunnel is still a pool member");
            assert_eq!(drained.phase, TunnelPhase::Draining);
            let serving = state
                .entries
                .iter()
                .filter(|entry| entry.phase == TunnelPhase::Serving)
                .count();
            assert_eq!(serving, 1, "the other tunnel stays serving");
        }
        assert_eq!(
            dials.load(Ordering::SeqCst),
            0,
            "a busy tunnel is not replaced before its leases end"
        );
        // The move waits for the convicted tunnel's streams; releasing them is
        // what lets the repair dial the replacement.
        leases.retain(|lease| lease.tunnel_id() != convicted);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while (dials.load(Ordering::SeqCst) == 0
            || pool.size() < 2
            || pool.snapshot().handover.is_some())
            && std::time::Instant::now() < deadline
        {
            pool.maintain().await;
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert_eq!(dials.load(Ordering::SeqCst), 1, "one replacement dial");
        assert_eq!(pool.size(), 2, "pool count is preserved");
        assert!(
            pool.snapshot().handover.is_none(),
            "the move completed through repair"
        );
    }

    /// **A repair asks for the carrier the endpoint prefers now, not the one the
    /// pool was born on.**
    ///
    /// The pool's carrier is part of its identity, and its dialer used to be
    /// built for that one carrier at pool creation — so a pool that came up on
    /// mhd kept repairing into mhd after UDP stopped working, which is the
    /// defect this seam exists for. The fixture makes the two answers differ on
    /// purpose: born on TCP, preferring mhd, and the *first* repair must ask for
    /// mhd.
    #[tokio::test]
    async fn a_repair_establishes_the_preferred_carrier() {
        let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let recorder = std::sync::Arc::clone(&asked);
        let dial: Dialer = std::sync::Arc::new(move |carrier: Carrier| {
            let recorder = std::sync::Arc::clone(&recorder);
            Box::pin(async move {
                recorder.lock().unwrap().push(carrier);
                Err("no server in this test".to_owned())
            })
        });
        let preferred: PreferredCarrier = std::sync::Arc::new(|| Carrier::Mhd);
        // Empty pool, count 1: the maintenance tick's first act is a repair.
        let _pool = TunnelPool::with_preference(
            Carrier::Tcp,
            "preferred".to_owned(),
            Vec::new(),
            1,
            Some(dial),
            preferred,
            std::sync::Arc::new(PinRegistry::new()),
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            if !asked.lock().unwrap().is_empty() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        let seen = asked.lock().unwrap().clone();
        assert_eq!(
            seen.first().copied(),
            Some(Carrier::Mhd),
            "the repair must ask for the preferred carrier, not the pool's birth one: {seen:?}"
        );
    }

    /// A tunnel whose connection dies leaves the pool even while it still
    /// "holds" a stream, and the pool dials its replacement.
    ///
    /// The old pool asked for a replacement only when the dead tunnel had
    /// carried something, and its idle shrink needed the *whole* pool quiet —
    /// so a stream that outlived its connection kept a corpse placeable for
    /// the session's life. Repair is by count alone. `count = 1` makes the
    /// assertion sharp: there is no room for the replacement until the corpse
    /// has actually been removed.
    #[tokio::test]
    async fn a_dead_tunnel_holding_a_stream_is_reaped_and_repaired() {
        use std::sync::atomic::Ordering;

        let dials = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));

        // The initial tunnel, plus the server task whose abort kills it.
        let (client_io, server_io) = tokio::io::duplex(64 * 1024);
        let (tx0, rx0) = mpsc::channel(8);
        // Keep the receiver alive: a dropped one ends the server task.
        std::mem::forget(rx0);
        let server0 = tokio::spawn(run_server_tunnel(server_io, mux_config(), tx0));
        let (shutdown0, shutdown0_rx) = tokio::sync::watch::channel(false);
        let t0 = ClientTunnel::start(client_io, mux_config(), shutdown0_rx);

        let dials_for_dialer = std::sync::Arc::clone(&dials);
        let dialer: Dialer = std::sync::Arc::new(move |_: Carrier| {
            let dials = std::sync::Arc::clone(&dials_for_dialer);
            Box::pin(async move {
                dials.fetch_add(1, Ordering::Relaxed);
                let (client_io, server_io) = tokio::io::duplex(64 * 1024);
                let (tx, rx) = mpsc::channel(8);
                // Keep the receiver: a dropped one ends the server task and
                // would make the fresh tunnel die too, which is not what this
                // test is about.
                std::mem::forget(rx);
                let server = tokio::spawn(run_server_tunnel(server_io, mux_config(), tx));
                std::mem::forget(server);
                let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
                let tunnel = ClientTunnel::start(client_io, mux_config(), shutdown_rx);
                Ok((as_lane(tunnel), shutdown_tx))
            })
        });

        let pool = TunnelPool::with_dialer(
            Carrier::Tcp,
            "test".to_owned(),
            vec![(as_lane(t0), shutdown0)],
            1,
            Some(dialer),
            std::sync::Arc::new(PinRegistry::new()),
        );

        // Hold a stream, so the tunnel is busy when its peer goes away: a
        // death is repaired whether or not the tunnel was carrying, and the
        // held stream must not keep the corpse in the pool.
        let held = pool
            .open_stream_for(crate::protocol::ServiceId::new(1))
            .await
            .unwrap();
        assert_eq!(pool.size(), 1);
        assert_eq!(dials.load(Ordering::Relaxed), 0);

        // The peer goes away: the driver observes the closed duplex and ends.
        // This loop is an observation, not the property under test — the
        // corpse-marking races the driver task, and the repair loop below
        // owns the deadline (a loaded CI runner, measured: the windows runner
        // under the full suite, can stall a timer far past any local
        // expectation, which is where that deadline failed at 5 s).
        server0.abort();
        // The tick reaps the corpse and dials exactly one replacement, whoever
        // gets there first (the pool's own task or this call). **One loop for
        // both halves**: a corpse the driver has not marked yet is still the
        // pool's one member, so a second loop keyed on `size` alone never ran
        // at all on a runner that was slow to mark it — the Windows leg of CI
        // failed exactly there, with "0 replacements dialed" for a repair that
        // had never been asked for. The deadline is the loaded-runner one (30 s).
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while std::time::Instant::now() < deadline {
            pool.maintain().await;
            let all_live = pool
                .inner
                .state
                .lock()
                .entries
                .iter()
                .all(|e| e.tunnel.is_alive());
            if all_live && dials.load(Ordering::Relaxed) >= 1 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert_eq!(pool.size(), 1, "the count is restored");
        assert_eq!(
            dials.load(Ordering::Relaxed),
            1,
            "exactly one replacement is dialed for one death"
        );
        assert!(
            pool.inner
                .state
                .lock()
                .entries
                .iter()
                .all(|e| e.tunnel.is_alive()),
            "the only member of the pool is the live replacement"
        );
        assert!(pool.snapshot().grows >= 1, "the repair is recorded");

        // The replacement serves visitors.
        let served = pool
            .open_stream_for(crate::protocol::ServiceId::new(1))
            .await
            .expect("the replacement must serve the next visitor");
        drop(served);

        drop(held);
        drop(pool);
    }

    /// A tunnel that never carried a stream is replaced just the same.
    ///
    /// The old pool only raised `demand` when the dead tunnel had carried
    /// something, so an idle corpse — the common case, a carrier connection
    /// that died between visitors — stayed in the pool. Repair is by count
    /// alone, so idleness changes nothing.
    #[tokio::test]
    async fn an_idle_dead_tunnel_is_replaced_too() {
        use std::sync::atomic::Ordering;

        const COUNT: usize = 2;
        let dials = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let pool = counting_pool(COUNT, COUNT, std::sync::Arc::clone(&dials));
        assert_eq!(pool.size(), COUNT);
        assert_eq!(pool.snapshot().streams(), 0, "both tunnels are idle");

        // Kill one from the pool's side: the state a peer that went away
        // leaves behind (an open that saw `Closed` marks it exactly so).
        let victim = pool
            .inner
            .state
            .lock()
            .entries
            .first()
            .map(|e| e.tunnel.clone())
            .expect("two tunnels");
        victim.mark_dead();

        // The tick reaps it and dials one replacement, up to the count.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            pool.maintain().await;
            if pool.size() >= COUNT && dials.load(Ordering::SeqCst) >= 1 {
                break;
            }
            if std::time::Instant::now() >= deadline {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert_eq!(pool.size(), COUNT, "the count is restored");
        assert_eq!(
            dials.load(Ordering::SeqCst),
            1,
            "one idle death, one replacement"
        );
        assert!(pool.snapshot().grows >= 1, "the repair is recorded");
        assert!(
            pool.inner
                .state
                .lock()
                .entries
                .iter()
                .all(|e| e.tunnel.is_alive()),
            "every member of the pool is live again"
        );
        assert_eq!(
            pool.snapshot().tunnels.len(),
            COUNT,
            "the replacement is a live member of the pool"
        );
    }

    /// **A bulk open leaves one tunnel free of bulk.**
    ///
    /// The conversational preference (`prefer_quiet`) is only worth something if a
    /// bulk-free tunnel exists, and bulk is what takes them all. With a session
    /// that carries both kinds, a bulk open must not take the last bulk-free
    /// serving tunnel.
    #[tokio::test]
    async fn a_bulk_open_leaves_one_tunnel_free_of_bulk() {
        let (pool, _rxs) = duplex_pool_on(Carrier::Mhd, 2, 2);
        let bulk = crate::protocol::ServiceId::new(1);
        let chat = crate::protocol::ServiceId::new(2);
        // The session carries both kinds: one service is watched as bulk, one as
        // small. A class reading needs a full window of observations, so feed
        // both enough of them to be classified.
        for _ in 0..crate::transport::pool::CLASS_WINDOW {
            pool.inner
                .shared
                .note_observation(bulk, crate::transport::pool::Observation::Bulk);
            pool.inner
                .shared
                .note_observation(chat, crate::transport::pool::Observation::Small);
        }
        assert!(
            pool.inner.shared.carries_conversational(),
            "the session carries a conversational service, which is what arms the rule"
        );
        let mut leases = Vec::new();
        for _ in 0..6 {
            leases.push(pool.open_stream_for(bulk).await.expect("a bulk open"));
        }
        let free = pool
            .inner
            .state
            .lock()
            .entries
            .iter()
            .filter(|entry| entry.tunnel.counters().bulk_streams() == 0)
            .count();
        assert!(
            free >= 1,
            "six bulk opens over two tunnels leave one of them bulk-free: {free} free"
        );
        drop(leases);
    }
}
