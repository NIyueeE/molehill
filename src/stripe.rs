//! Data-channel striping: one logical connection spread over K parallel
//! data channels.
//!
//! A striped visitor connection is carried by `count` independent data
//! channels (a *stripe group*): each direction numbers its chunks
//! sequentially and spreads them round-robin over the group, and the
//! receiver reassembles them in sequence order, so the pair behaves like
//! one connection whose ceiling and window are the sum of its stripes.
//!
//! ```text
//!   sender                                   receiver
//!   chunk 0 ── stripe 0 ══► ─┐
//!   chunk 1 ── stripe 1 ══► ─┼─ reorder by seq ─► destination
//!   chunk 2 ── stripe 2 ══► ─┤   (BTreeMap<seq, chunk>,
//!   chunk 3 ── stripe 3 ══► ─┘    deliver while contiguous)
//! ```
//!
//! How wide a new group is comes from the server's [`StripePlan`]: one target
//! shared by every pairing of that server. The width is decided at pairing and
//! never adapts (see [`StripePlan`]). A group that ends has to take its channels
//! with it — the receive direction owns its readers, and a group the server
//! abandoned before forwarding is released on the client (`StripeGroups::release`)
//! — because the channels are pool capacity either way.
//!
//! Wire format, after the [`DataChannelCmd::StartForwardStripedTcp`]
//! command that announces the group: every chunk is one frame
//! `[u64 seq][u16 len][payload]` on whichever stripe the round-robin
//! picks. `seq` counts frames per direction from zero; a frame travels
//! whole on one stripe (a stripe that stalls mid-frame holds it — moving
//! a half-written frame would truncate the stream's framing). `len` is
//! bounded by [`STRIPE_CHUNK_SIZE`], which matches the engine's yamux
//! frame split size, so one chunk is one frame on the wire.
//!
//! The layer sits *above* the data channel protocol and *below* the
//! copy loops: it works over plain transport connections and yamux
//! streams alike, and it keeps the yamux wire format untouched — the
//! striping is molehill's own data-channel framing, so a 0.8.x peer's
//! yamux framing is unaffected. Channels that do not carry the striped
//! command are byte-identical to the unstriped path.
//!
//! [`DataChannelCmd::StartForwardStripedTcp`]: crate::protocol::DataChannelCmd::StartForwardStripedTcp

use std::collections::BTreeMap;
use std::collections::HashMap;
use std::io;
use std::pin::Pin;
use std::sync::Mutex;
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use bytes::{Bytes, BytesMut};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::mpsc;
use tracing::debug;

/// Payload bytes per stripe frame.
///
/// Matches the framing engine's split size (`DEFAULT_SPLIT_SEND_SIZE`), so
/// one chunk becomes exactly one yamux frame and the framing counters of a
/// striped arm stay comparable with an unstriped one.
pub const STRIPE_CHUNK_SIZE: usize = crate::common::constants::TCP_COPY_BUFFER_SIZE;

/// Frame header length: a big-endian `u64` sequence number followed by a
/// big-endian `u16` payload length.
pub const STRIPE_HEADER_LEN: usize = 10;

/// Upper bound for a group's stripe count. A stripe is a full data channel
/// (a yamux stream in multiplex mode), so this mirrors the per-tunnel
/// stream budget rather than inventing a new scale.
pub const MAX_STRIPES: usize = 64;

/// How long a parked reorder buffer waits before it declares the group broken.
///
/// `recv_loop` writes only when `seq == next`, so one frame that never arrives
/// stops the destination for as long as the stripes stay open — which in a bulk
/// transfer is the whole transfer. Two seconds is far longer than any frame on any
/// condition this harness applies (a 32 KiB frame at the 20 Mbit/s cell is 13 ms)
/// and far shorter than a visitor's patience.
/// How often a receive loop wakes itself when it has nothing to do.
///
/// The cheap half of the liveness bound: a loop woken only by its channel cannot
/// tell a late frame from a task that was never polled again.
const STRIPE_REORDER_KICK: std::time::Duration = std::time::Duration::from_millis(40);

/// How long a group waits for a frame that is overdue before giving up.
///
/// **It has to outlast the carrier's own recovery, not race it.** The deadline was
/// two seconds, and two seconds is *shorter than a carrier stall*: measured, a
/// writer parked 11.9 s waiting for a window that a pinned acknowledgement held
/// shut, and then delivered. The group therefore failed at two seconds — every
/// time — on a transfer the transport would have finished, and the failure looked
/// like a proof that the transport could not finish it.
///
/// Thirty seconds is chosen against the transport's own bounds: the keepalive is
/// two seconds, [`crate::transport::mhd::recovery`]'s dead-path floor is five, and
/// the longest stall this carrier has been measured to recover from is twelve. The
/// layer that can still make progress should be the one that decides a transfer has
/// failed.
///
/// Twelve runs of the sealed striped integration test: **eleven complete**, against
/// a baseline of thirteen in twenty-four (seven and six in the two batches that
/// make it up). The one failure before this change that motivated the search is
/// also its explanation: the reader was not waiting for ever, it was giving up
/// first.
const STRIPE_REORDER_DEADLINE: std::time::Duration = std::time::Duration::from_secs(30);

/// Frames one receive direction may hold out of order before its readers
/// stall on the queue (the engine's per-stripe window is the real in-flight
/// bound; this queue is the *reorder* allowance on top of it).
const STRIPE_REORDER_QUEUE: usize = 32;

/// How long a group must stay parked — every stripe refusing the frame, or its
/// only writable stripe parked mid-frame — before its path counts as
/// backpressured.
///
/// A group that moves frames inside this window is merely windowed: the
/// receiver's per-stream window opened and closed again, which is normal on a
/// fast path. A group that cannot move a single frame for longer than this is
/// waiting on the path, and one more stripe would add one more window to it.
pub const STRIPE_BACKPRESSURE: Duration = Duration::from_millis(250);

/// The width the next visitor's group gets.
///
/// One plan is shared by every pairing of one server. Only the server holds
/// one: the client's side of a group has no say in how wide the next group
/// should be, because it does not pair visitors.
///
/// **The width is decided at pairing and never adapts**, and that is a
/// decision rather than an omission. A group that grows a stripe mid-transfer
/// would have to move frames between channels, which reorders them; and the
/// measurement that set the starting width (§4.19: four channels instead of one
/// cost 8× the arrival latency with no bulk traffic in the run) is about the
/// width a *visitor* needs, which its own traffic answers within one transfer.
/// What used to live here — a target that grew one stripe per stalled group —
/// is gone: its only reader was a `Debug` impl and a log line that said "the
/// target grew" while no code consumed the value (`HANDOFF-archive.md` §4.529).
pub struct StripePlan {
    target: std::sync::atomic::AtomicUsize,
}

impl StripePlan {
    /// A plan whose first visitors get `target` stripes (clamped to
    /// `1..=MAX_STRIPES`).
    #[must_use]
    pub fn new(target: usize) -> Self {
        StripePlan {
            target: std::sync::atomic::AtomicUsize::new(target.clamp(1, MAX_STRIPES)),
        }
    }

    /// The width for the next visitor's group.
    #[must_use]
    pub fn target(&self) -> usize {
        self.target
            .load(std::sync::atomic::Ordering::Relaxed)
            .clamp(1, MAX_STRIPES)
    }
}

impl std::fmt::Debug for StripePlan {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StripePlan")
            .field("target", &self.target())
            .finish_non_exhaustive()
    }
}

/// How long an incomplete group's stripes are parked before the registry
/// drops them. A completed gather takes milliseconds; an entry that stays
/// incomplete this long belongs to a server-side gather that was abandoned
/// (its control channel died), and its parked channels would otherwise
/// never be reaped.
const STRIPE_GROUP_TTL: Duration = Duration::from_secs(60);

/// Environment override for the server's stripe count (multiplex builds
/// only).
///
/// An opt-in switch for measurements (the bench sets it per arm) that never
/// enters the config surface. An unparsable or out-of-range value is ignored
/// with a warning, so a typo degrades to the configured count instead of the
/// data path.
pub const STRIPE_COUNT_ENV: &str = "MOLEHILL_STRIPE_COUNT";

/// The initial stripe target, settable by an in-process test before it starts
/// a server. Production starts at one and the width never adapts; this hook is
/// how the striped tests keep a known group width without a configuration key.
static INITIAL_STRIPES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(1);

/// Set the initial stripe target (clamped to 1..=MAX_STRIPES).
#[doc(hidden)]
pub fn set_initial_stripes(n: usize) {
    INITIAL_STRIPES.store(
        n.clamp(1, MAX_STRIPES),
        std::sync::atomic::Ordering::Relaxed,
    );
}

/// Whether a running connection may move to the other carrier.
///
/// **On by default**, `MOLEHILL_STREAM_MIGRATION=0` to turn it off on both ends. It was
/// made opt-in for one round after the integration suite closed a visitor connection
/// part way through a transfer — and five consecutive full-suite runs with the move on
/// could not reproduce it, while the same runs' logs showed the fixed-port reuse the
/// suite is known to trip over ("Failed to connect to 127.0.0.1:2333 ... Retry"). The
/// **assertion in the striped scenario** is what makes this default accountable: that
/// test now fails unless a move actually happened during its transfer, so CI exercises
/// the drain, the re-pair and the byte-for-byte check together.
pub(crate) fn stream_migration_enabled() -> bool {
    migration_enabled_for(std::env::var("MOLEHILL_STREAM_MIGRATION").ok().as_deref())
}

/// The same decision, on the value rather than on the environment, so the default is
/// testable without a process-wide write (the crate denies `unsafe`, and
/// `std::env::set_var` is unsafe in edition 2024).
fn migration_enabled_for(value: Option<&str>) -> bool {
    value.is_none_or(|v| v.trim() != "0")
}

/// The initial stripe target for a new server.
pub(crate) fn initial_stripes() -> usize {
    let from_env = std::env::var(STRIPE_COUNT_ENV)
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .filter(|n| (1..=MAX_STRIPES).contains(n));
    from_env.unwrap_or_else(|| INITIAL_STRIPES.load(std::sync::atomic::Ordering::Relaxed))
}

/// Encode one stripe frame header into `buf` (`[u64 seq][u16 len]`, both
/// big-endian) and return the payload length it announces.
///
/// Kept as a free function so the sender and the tests share the exact
/// wire format.
fn encode_header(buf: &mut [u8; STRIPE_HEADER_LEN], seq: u64, len: usize) -> io::Result<u16> {
    let len = u16::try_from(len).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("stripe frame payload of {len} bytes exceeds the u16 wire length"),
        )
    })?;
    buf[..8].copy_from_slice(&seq.to_be_bytes());
    buf[8..].copy_from_slice(&len.to_be_bytes());
    Ok(len)
}

/// Parse one stripe frame header.
fn decode_header(buf: &[u8; STRIPE_HEADER_LEN]) -> (u64, usize) {
    // Slicing a fixed-size array by compile-time indices cannot fail.
    let seq = u64::from_be_bytes(buf[..8].try_into().unwrap_or([0; 8]));
    let len = u16::from_be_bytes([buf[8], buf[9]]) as usize;
    (seq, len)
}

/// Round-robin writer over one stripe group's channels.
///
/// Each `send` completes one whole frame on one stripe. A stripe that
/// cannot take the frame *before any byte of it has been committed* is
/// skipped (the round-robin moves on), which is what keeps one stalled
/// stripe from stalling the group; once bytes are committed the frame can
/// only finish on that stripe.
pub struct StripeSender<W> {
    streams: Vec<W>,
    /// Index the next frame starts from.
    next: usize,
    /// Bytes of the in-flight frame already committed per stripe.
    committed: Vec<usize>,
    /// The server-wide plan this group reports backpressure to. `None` on the
    /// client's side of a group (and in unit tests): a client does not decide
    /// how wide the next group should be.
    plan: Option<std::sync::Arc<StripePlan>>,
    /// When this group first parked with a frame unfinished, if it is still
    /// parked; cleared whenever a whole frame completes. The reported stall is
    /// therefore one contiguous wait on the path, not the sum of many short
    /// window waits.
    stalled_since: Option<Instant>,
}

impl<W: AsyncWrite + Unpin> StripeSender<W> {
    pub fn new(streams: Vec<W>, plan: Option<std::sync::Arc<StripePlan>>) -> Self {
        let committed = vec![0; streams.len()];
        StripeSender {
            streams,
            next: 0,
            committed,
            plan,
            stalled_since: None,
        }
    }

    /// Remember when the group first found itself unable to move a frame.
    fn mark_stalled(&mut self) {
        if self.stalled_since.is_none() {
            self.stalled_since = Some(Instant::now());
        }
    }

    /// A whole frame just completed: one stall, if this group had one, is over.
    ///
    /// The stall is reported, not acted on: a group that could not move a frame
    /// for `STRIPE_BACKPRESSURE` and then could is what a path that needs more
    /// room looks like, and the line is the evidence a future width policy would
    /// be built from. It is deliberately **not** wired to the plan's width — see
    /// [`StripePlan`]. Reporting only on completion keeps a dead peer out of the
    /// measurement: no frame ever completes, so nothing is reported.
    fn note_progress(&mut self) {
        let Some(since) = self.stalled_since.take() else {
            return;
        };
        let Some(plan) = &self.plan else {
            return;
        };
        let _ = plan;
        let stalled = since.elapsed();
        if stalled >= STRIPE_BACKPRESSURE
            && let Ok(ms) = u64::try_from(stalled.as_millis())
        {
            debug!(stalled_ms = ms, "stripe group parked and then moved");
        }
    }

    /// Write one framed chunk, completing the whole frame before returning.
    ///
    /// The frame (header + payload, the sequence number inside the header)
    /// is handed over by ownership: the read buffer became the frame, so
    /// the send direction copies nothing on its own account (link S1).
    pub async fn send_owned(&mut self, frame: Bytes) -> io::Result<()> {
        std::future::poll_fn(|cx| self.poll_send(cx, &frame)).await
    }

    fn poll_send(&mut self, cx: &mut Context<'_>, frame: &Bytes) -> Poll<io::Result<()>> {
        let k = self.streams.len();
        loop {
            let idx = self.next % k;
            let off = self.committed[idx];
            match Pin::new(&mut self.streams[idx]).poll_write(cx, &frame[off..]) {
                Poll::Ready(Ok(0)) => {
                    return Poll::Ready(Err(io::Error::new(
                        io::ErrorKind::WriteZero,
                        "a stripe data channel accepted a zero-length write",
                    )));
                }
                Poll::Ready(Ok(n)) => {
                    let end = off + n;
                    if end == frame.len() {
                        self.committed[idx] = 0;
                        self.next = idx + 1;
                        self.note_progress();
                        return Poll::Ready(Ok(()));
                    }
                    // Partial commit: the frame can only finish on this
                    // stripe, but `poll_write` does not register a waker on
                    // a partial write (only on `Pending`), so keep polling
                    // this stripe until it finishes or parks. Every
                    // iteration makes progress, so this cannot spin.
                    self.committed[idx] = end;
                }
                Poll::Ready(Err(e)) => return Poll::Ready(Err(e)),
                Poll::Pending => {
                    // The group cannot move this frame right now: time the wait
                    // for the plan, and hand the waker back to the caller.
                    //
                    // The frame stays with this stripe even when not one byte of
                    // it has been committed. Rotating it to another stripe on a
                    // `Pending` looks like a free win and is a trap: `poll_write`
                    // is allowed to have consumed the bytes already — a record
                    // layer encrypts them into a record and then parks on the
                    // transport — so a second stripe would carry the frame again
                    // while the first one finishes the record it already holds.
                    // The receiver then reads a frame header followed by a
                    // different frame's payload, and the group dies on a torn
                    // frame. One stalled stripe for one frame is the price of
                    // that being impossible.
                    self.mark_stalled();
                    return Poll::Pending;
                }
            }
        }
    }

    /// Half-close every stripe's write side (FIN), after the source ended.
    /// Flush every stripe, and say whether a frame was left half-written.
    ///
    /// **A frame the sender counted but did not complete is the one way a peer
    /// can receive fewer frames than `send direction finished … frames=N`
    /// claims**: the stripes are ordered, so a FIN cannot overtake a frame, but
    /// a frame whose bytes were split across stripes and then abandoned writes
    /// nothing at all — the others carry a short tail and the peer sees a
    /// truncated frame. Returning the per-stripe offsets lets the caller say
    /// which happened instead of inferring it from byte counts.
    pub async fn finish(&mut self) -> Vec<usize> {
        let partial = self.committed.clone();
        for s in &mut self.streams {
            let _ = s.shutdown().await;
        }
        partial
    }
}

/// Send direction: copy `src` into the group, chunk by chunk.
///
/// Each chunk is read directly into the payload region of its frame
/// buffer — behind the 10-byte header, which is written in front once
/// the read length is known — so the frame crosses to the stripe by
/// ownership and the payload is copied zero times (link S1).
/// Note the first read from a group's source: the echo, on the far side.
///
/// Its distance from the request's arrival is the one part of a visitor's round
/// trip that includes the destination's own processing, and the only part the
/// near side cannot see.
fn note_first_source(frames: &Frames, first: bool) {
    if !first {
        return;
    }
    // How long this group waited for its first byte after it existed. A group is
    // created when a visitor's pairing finishes, and the visitor's request is
    // already in its socket by then, so this should be microseconds — anything
    // larger is the request waiting on something other than this carrier.
    if frames.spawned_us != 0 {
        crate::transport::stats::note_preflow(
            crate::transport::stats::epoch_us().saturating_sub(frames.spawned_us),
        );
    }
    let arrived = frames.got_ms.load(std::sync::atomic::Ordering::Relaxed);
    if arrived == 0 {
        return;
    }
    crate::transport::stats::note_roundtrip_leg(
        "echo",
        std::time::Duration::from_millis(epoch_millis().saturating_sub(arrived)),
    );
    log_group_roundtrip(frames, frames.group, "echo");
}

/// One line per group with **every** stamp this end holds, as absolute times.
///
/// Durations from two processes cannot be cross-checked; timestamps can. The four
/// events of one round trip are: the request handed to the carrier (near side), the
/// request arriving from it (far side), the echo handed back (far side), the reply
/// arriving from it (near side). Two ends that log the same events in absolute
/// epoch milliseconds can be joined on the group id and the arithmetic checked —
/// which is what the previous round's five-times disagreement needed.
fn log_group_roundtrip(frames: &Frames, group: u64, end: &'static str) {
    if !crate::transport::stats::enabled() {
        return;
    }
    let load = |a: &std::sync::atomic::AtomicU64| a.load(std::sync::atomic::Ordering::Relaxed);
    tracing::info!(
        group,
        end,
        first_in_ms = load(&frames.first_in_ms),
        sent_ms = load(&frames.sent_ms),
        got_ms = load(&frames.got_ms),
        now_ms = epoch_millis(),
        "mhd group roundtrip stamps"
    );
}

/// Anchor a per-request turnaround: this group now has bytes to carry.
///
/// Only the first read of an outstanding request is kept, so a burst of reads does
/// not keep pushing the start forward. Its own function because `send_loop` is at
/// its line budget.
fn anchor_turnaround(frames: &Frames, n: usize) {
    if n == 0 || !crate::transport::stats::enabled() {
        return;
    }
    let _ = frames.pending_us.compare_exchange(
        0,
        crate::transport::stats::epoch_us(),
        std::sync::atomic::Ordering::Relaxed,
        std::sync::atomic::Ordering::Relaxed,
    );
}

/// The controls a **managed** group hands back to whoever started it.
///
/// A group is otherwise fire-and-forget: it ends when its visitor does. A
/// managed group can be told to stop, and hands its socket back when it has —
/// which is what makes a carrier move possible without moving a byte between
/// channels: the caller stops the group, gets the same visitor connection back,
/// and pairs it again over the other carrier.
impl Frames {
    /// Bytes this group has carried, both directions:
    /// what its source gave it plus what it wrote to its destination.
    ///
    /// This is the number a caller reads to decide whether a connection is
    /// bulk — the one property of a visitor that is visible on the server's side
    /// of the carrier, where the service class is not.
    #[cfg(test)]
    pub(crate) fn moved(&self) -> u64 {
        self.carried.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Count bytes this connection carried, waking the one waiter whose
    /// threshold they crossed.
    ///
    /// The waiter is the bulk-class reader: the client's group keeper and the
    /// server's move offer. It used to poll `moved()` every 100 ms for the
    /// whole life of the connection, so an idle long-lived connection held two
    /// ten-hertz timers for a threshold it might never reach. The counter now
    /// wakes that reader exactly when it reaches the target.
    ///
    /// **Order matters.** The counter is incremented before the target is
    /// loaded: a reader stores its target first and then re-checks the
    /// counter, so an increment that lands after the check must load the new
    /// target here (both are sequentially consistent). Looking at the target
    /// before the increment would leave a window in which neither side sees
    /// the other's write, and the reader would sleep forever.
    fn note_carried(&self, bytes: u64) {
        if bytes == 0 {
            return;
        }
        let before = self
            .carried
            .fetch_add(bytes, std::sync::atomic::Ordering::SeqCst);
        let after = before.saturating_add(bytes);
        let target = self.bulk_at.load(std::sync::atomic::Ordering::SeqCst);
        if target != 0 && before < target && after >= target {
            self.bulk.notify_one();
        }
    }

    /// Wait until this connection has carried at least `target` bytes.
    ///
    /// Event-driven rather than polled: a connection that stays below the
    /// threshold (an idle SSH session, a long-lived control connection) costs
    /// no timer wake-ups at all.
    pub(crate) async fn wait_for_bytes(&self, target: u64) {
        self.bulk_at
            .store(target, std::sync::atomic::Ordering::SeqCst);
        loop {
            if self.carried.load(std::sync::atomic::Ordering::SeqCst) >= target {
                return;
            }
            self.bulk.notified().await;
        }
    }
}

pub struct GroupControl<R, D> {
    /// Set to stop the group. It takes effect at a frame boundary; the send
    /// direction then records the last sequence number it produced, and the
    /// receive direction ends only after delivering every frame up to it.
    pub stop: tokio::sync::watch::Sender<bool>,
    /// The group's source half, handed back **as soon as its send direction
    /// ends** — before the receive direction has finished, and deliberately so.
    ///
    /// The two halves are a full-duplex connection, and a mover that took them
    /// together would deadlock on exactly the connections a move is for. See
    /// [`GroupControl::dest_back`].
    pub src_back: tokio::sync::oneshot::Receiver<R>,
    /// The group's destination half, handed back once its receive direction has
    /// ended, with every frame delivered and nothing half written.
    ///
    /// **Why the source comes back first.** The destination's write can only
    /// drain while the *peer* of that connection reads what was written — and for
    /// a request/response service (an echo, a proxy, anything that answers what it
    /// receives) that peer stops reading the moment its own write cannot proceed,
    /// which it cannot while nobody reads *this* group's source. So a stop that
    /// ended both directions at once could hold the destination's write here for
    /// ever: measured on CI, the receive direction was still parked on a full
    /// backend connection two seconds after the send direction had ended, the move
    /// found no continuation, and the visitor was truncated at 3 432 448 of
    /// 8 388 608 bytes (`HANDOFF-archive.md` §4.558). Handing the source half over the
    /// moment it is free is what lets the re-paired group start reading, which
    /// unblocks that write and lets the destination half follow.
    pub dest_back: tokio::sync::oneshot::Receiver<D>,
    /// The group's own counters, for a caller watching how much the connection
    /// has carried (see [`Frames::moved`]).
    pub frames: std::sync::Arc<Frames>,
    /// Resolves when the group's **receive** direction ended cleanly.
    ///
    /// This is the only thing that tells a caller its *peer* has stopped: the
    /// receive direction ends when the peer's channels close, so a carrier move
    /// asks the peer first and waits here for the answer. A peer that declines
    /// leaves this pending, which is what makes a declined move leave the
    /// visitor running instead of stopping it half way.
    pub peer_done: tokio::sync::oneshot::Receiver<()>,
    /// Whether this group's destination is to be **handed back open** when the
    /// receive direction ends, instead of half-closed with a FIN.
    ///
    /// A group that ends normally has finished its visitor's connection, and the
    /// FIN is how it says so. A group being moved has not: the same visitor
    /// continues on another channel, so the FIN would end it at the drain point
    /// (measured: the transfer stopped at the last byte the group wrote, and the
    /// client lost the backend connection the move exists to keep).
    ///
    /// It is a flag of its own, rather than a read of `stop`, because the *peer*
    /// closes first in a consented move: this end's receive direction ends before
    /// this end has been told to stop, so a decision taken at that moment has to
    /// have been taken earlier — before the move was offered.
    pub hand_back: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

#[expect(
    clippy::too_many_arguments,
    reason = "the send direction's whole state: source, group, stop signal, \n              final sequence, activity and source counters, frames, group id"
)]
#[expect(
    clippy::too_many_lines,
    reason = "one direction's whole loop: read, frame, send, and the stop check that \n              makes a carrier move truncate nothing; the diagnostics are half of it"
)]
async fn send_loop<R: AsyncRead + Unpin, W: AsyncWrite + Unpin>(
    mut src: R,
    mut sender: StripeSender<W>,
    mut stop: tokio::sync::watch::Receiver<bool>,
    final_seq: std::sync::Arc<std::sync::atomic::AtomicU64>,
    activity: std::sync::Arc<std::sync::atomic::AtomicU64>,
    sourced: std::sync::Arc<std::sync::atomic::AtomicU64>,
    frames: std::sync::Arc<Frames>,
    group: u64,
) -> anyhow::Result<R> {
    let started = std::time::Instant::now();
    let mut sent = 0u64;
    let mut seq = 0u64;
    // The two halves of a forwarded chunk, timed only while the switch is on.
    // They answer a question no carrier counter can: a stalled tunnel stream may
    // be waiting for its visitor (this end's read) or for the tunnel to take what
    // was read (the write) — and the carrier's own instruments say the stream
    // received nothing, so the difference is upstream of it.
    let sampled = crate::transport::stats::enabled();
    loop {
        // **A stop takes effect at a frame boundary and nowhere else.** A frame
        // that has begun on a channel finishes on it, so `final_seq` always counts
        // whole frames — which is what lets the caller move the visitor to another
        // group without a byte of it being truncated or repeated.
        if *stop.borrow_and_update() {
            break;
        }
        let mut frame = BytesMut::with_capacity(STRIPE_HEADER_LEN + STRIPE_CHUNK_SIZE);
        // Reserve the header room; the read appends behind it.
        frame.resize(STRIPE_HEADER_LEN, 0);
        let reading = std::time::Instant::now();
        // A read that never returns is the one failure that logs nothing: every
        // "read waited" line is written *after* the call comes back. A deadline turns
        // silence into a sentence — which flow, how long, how far it had got.
        // **The stop races the read**, or a group whose source is quiet would take
        // up to the read's own deadline to notice — and a carrier move that waits
        // two seconds to begin is not a move, it is an outage. `biased` checks the
        // stop first so a stop that arrives with a byte is honoured.
        let reading_fut =
            tokio::time::timeout(std::time::Duration::from_secs(2), src.read_buf(&mut frame));
        tokio::pin!(reading_fut);
        let n = tokio::select! {
            biased;
            _ = stop.changed() => break,
            outcome = &mut reading_fut => match outcome {
                Err(_) => {
                    crate::transport::stats::note_group_park(reading.elapsed());
                    debug!(
                        group,
                        frames = seq,
                        bytes = sent,
                        "stripe source read has not returned for two seconds"
                    );
                    continue;
                }
                Ok(got) => match got {
                    // **Why** the source ended is the whole question when a transfer
                    // truncates: an EOF from the visitor or the backend is the peer
                    // closing, an error is a broken socket, and the visitor's byte count
                    // cannot tell them apart. One line, on the group it belongs to.
                    Ok(0) => {
                        debug!(
                            group,
                            born = frames.spawned_us,
                            frames = seq,
                            "stripe source ended: eof"
                        );
                        break;
                    }
                    Ok(n) => n,
                    Err(e) => {
                        debug!(
                            group,
                            born = frames.spawned_us,
                            frames = seq,
                            "stripe source ended: {e}"
                        );
                        anyhow::bail!("stripe source read failed: {e}");
                    }
                },
            },
        };
        // What the source has given this group, which is the number that says
        // whether a stalled group stopped because its source stopped producing.
        sourced.fetch_add(
            u64::try_from(n).unwrap_or(0),
            std::sync::atomic::Ordering::Relaxed,
        );
        // The other half of what this connection carried: a trigger that read only
        // the receive direction was blind to every workload whose bytes arrive on
        // this one (see [`Frames::carried`]).
        frames.note_carried(u64::try_from(n).unwrap_or(u64::MAX));
        anchor_turnaround(&frames, n);
        note_first_source(
            &frames,
            frames
                .first_in_ms
                .compare_exchange(
                    0,
                    epoch_millis(),
                    std::sync::atomic::Ordering::Relaxed,
                    std::sync::atomic::Ordering::Relaxed,
                )
                .is_ok(),
        );
        if sampled {
            let waited = reading.elapsed();
            if waited >= std::time::Duration::from_millis(20) {
                debug!(
                    seq,
                    read_us = u64::try_from(waited.as_micros()).unwrap_or(u64::MAX),
                    bytes = n,
                    "stripe source read waited"
                );
            }
        }
        encode_header(
            (&mut frame[..STRIPE_HEADER_LEN])
                .try_into()
                .map_err(|_| anyhow::anyhow!("stripe frame header slice"))?,
            seq,
            n,
        )
        .map_err(|e| anyhow::anyhow!("stripe frame header: {e}"))?;
        let writing = std::time::Instant::now();
        note_handoff(&frames, &mut sender, frame.freeze()).await?;
        if sampled {
            let waited = writing.elapsed();
            if waited >= std::time::Duration::from_millis(20) {
                debug!(
                    seq,
                    write_us = u64::try_from(waited.as_micros()).unwrap_or(u64::MAX),
                    "stripe write waited"
                );
            }
        }
        activity.store(epoch_millis(), std::sync::atomic::Ordering::Relaxed);
        seq += 1;
        sent += n as u64;
    }
    // What the receive direction must deliver before the group may end: every
    // frame this direction produced, and not one more.
    final_seq.store(seq, std::sync::atomic::Ordering::Release);
    let partial = sender.finish().await;
    if partial.iter().any(|&off| off > 0) {
        debug!(
            group,
            born = frames.spawned_us,
            ?partial,
            "stripe send ended with a frame half written"
        );
    }
    // The group's own tally, then one line that says which direction ended and
    // how much it carried. Both survive the merge of the parked sealing patch:
    // that patch's version of this line predates `note_group` and the group id,
    // and dropping them to take its text would have cost the sealed path the
    // one instrument that names a direction at all.
    crate::transport::stats::note_group(sent, started.elapsed());
    debug!(
        group,
        born = frames.spawned_us,
        frames = seq,
        bytes = sent,
        "stripe send direction finished"
    );
    Ok(src)
}

/// One frame from one stripe, or the news that the stripe broke.
enum StripeEvent {
    Frame { seq: u64, bytes: Bytes },
    Broken(String),
}

/// Read frames off one stripe and feed them to the group's reorder loop.
///
/// A clean EOF at a frame boundary ends the stripe silently; anything else
/// (a truncated frame, a read error) reports `Broken`, which makes the
/// receive direction abandon the group instead of waiting forever for a
/// sequence number that will never arrive.
async fn stripe_reader<R: AsyncRead + Unpin>(mut r: R, tx: mpsc::Sender<StripeEvent>) {
    let mut header = [0u8; STRIPE_HEADER_LEN];
    let mut last: Option<u64> = None;
    loop {
        // The first byte alone: a clean end between frames is a normal
        // half-close, a partial header is a broken frame.
        match r.read_u8().await {
            Ok(b) => header[0] = b,
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => {
                debug!(last_seq = ?last, "stripe reader ended at a frame boundary");
                return;
            }
            Err(e) => {
                let _ = tx
                    .send(StripeEvent::Broken(format!("stripe read failed: {e}")))
                    .await;
                return;
            }
        }
        if let Err(e) = r.read_exact(&mut header[1..]).await {
            let _ = tx
                .send(StripeEvent::Broken(format!(
                    "stripe frame header truncated: {e}"
                )))
                .await;
            return;
        }
        let (seq, len) = decode_header(&header);
        last = Some(seq);
        let mut payload = BytesMut::zeroed(len);
        if let Err(e) = r.read_exact(&mut payload).await {
            let _ = tx
                .send(StripeEvent::Broken(format!(
                    "stripe frame payload truncated: {e}"
                )))
                .await;
            return;
        }
        if tx
            .send(StripeEvent::Frame {
                seq,
                bytes: payload.freeze(),
            })
            .await
            .is_err()
        {
            return; // the receive direction is gone; this stripe is over
        }
    }
}

/// The receive direction's reader tasks, aborted when the direction ends.
///
/// The readers are spawned tasks rather than futures polled by `recv_loop`
/// (each stripe must be drained while the others wait), which is exactly why
/// they need an owner: dropping the future that spawned them would otherwise
/// leave them running.
struct ReaderTasks(Vec<tokio::task::JoinHandle<()>>);

impl ReaderTasks {
    fn with_capacity(capacity: usize) -> Self {
        ReaderTasks(Vec::with_capacity(capacity))
    }

    fn push(&mut self, task: tokio::task::JoinHandle<()>) {
        self.0.push(task);
    }
}

impl Drop for ReaderTasks {
    fn drop(&mut self) {
        // An abort is only observable at an await point, and these tasks are
        // either parked in a read or finished; both are fine — what matters is
        // that their read halves (and the lease behind them) are dropped here.
        for task in &self.0 {
            task.abort();
        }
    }
}

/// Receive direction: reassemble every stripe's frames in sequence order
/// and write them to `dest`.
///
/// The id printed on a group's lifecycle lines.
///
/// The send and receive directions log separately and neither knew which group it was
/// in, so a run that lost a transfer could not say *which* direction was short on
/// *which* group: the visitor's byte count cannot be tied to a line. This is a
/// per-process counter, enough to pair the two lines of one group.
static GROUP_IDS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// Frames seen, and frames delivered in order, for one group's receive direction.
#[derive(Default)]
pub(crate) struct Frames {
    highest: std::sync::atomic::AtomicU64,
    delivered: std::sync::atomic::AtomicU64,
    /// Bytes handed to the destination, which is the number the peer can check.
    written: std::sync::atomic::AtomicU64,
    /// Bytes this connection carried **in both directions**: what its source
    /// gave the group plus what the group delivered to its destination.
    ///
    /// The move's trigger reads this, not `written`: "how much has this
    /// connection carried" is a property of both directions, and a trigger that
    /// reads one of them is blind to half the workloads — measured on the bench's
    /// `cost` stage, where the bulk spine ran in the direction the receiving end
    /// does not count, 2 569 managed groups crossed a megabyte and the trigger
    /// never saw it (0 `proved this service bulk`, 0 offers, 0 moves).
    carried: std::sync::atomic::AtomicU64,
    /// Bytes at which the bulk waiter asked to be woken; zero when none asked.
    bulk_at: std::sync::atomic::AtomicU64,
    /// Wakes the waiter when `carried` reaches `bulk_at`.
    bulk: tokio::sync::Notify,
    /// Epoch milliseconds when this group first read a byte from its source, and
    /// whether the first byte has been written back since — together they are the
    /// visitor's first round trip, which is what the churn cell prices.
    /// This group's layer id, so both ends' stamp lines can be joined on it.
    group: u64,
    /// When this group was created, in epoch microseconds: the anchor for the
    /// pre-flow interval — how long after a group exists its first byte arrives.
    spawned_us: u64,
    /// When this group read the bytes a reply will answer, in epoch microseconds.
    ///
    /// Zero when nothing is outstanding. See `note_turnaround_release`: the read
    /// that carries a request sets it, the write of the answer clears it, and the
    /// difference is a **per-request** interval rather than the per-group ones
    /// above — which, under a long-lived stage, span the whole connection.
    pending_us: std::sync::atomic::AtomicU64,
    first_in_ms: std::sync::atomic::AtomicU64,
    /// Epoch milliseconds when the first frame was handed to the carrier and when
    /// the first reply frame came back. With `first_in_ms` and the reply's own
    /// write they split the visitor's first round trip into its three legs.
    sent_ms: std::sync::atomic::AtomicU64,
    got_ms: std::sync::atomic::AtomicU64,
    replied: std::sync::atomic::AtomicBool,
}

/// Hand one frame to the carrier, stamping the first handoff.
///
/// A separate function because `send_loop` is at its line budget and because the
/// stamp belongs beside the call it measures: from the moment this returns, any
/// delay in the round trip is the far side's.
async fn note_handoff<W: AsyncWrite + Unpin>(
    frames: &Frames,
    sender: &mut StripeSender<W>,
    frame: Bytes,
) -> anyhow::Result<()> {
    sender
        .send_owned(frame)
        .await
        .map_err(|e| anyhow::anyhow!("stripe write failed: {e}"))?;
    let _ = frames.sent_ms.compare_exchange(
        0,
        epoch_millis(),
        std::sync::atomic::Ordering::Relaxed,
        std::sync::atomic::Ordering::Relaxed,
    );
    // The other far-side leg: the source's bytes reached the carrier. Noted here
    // because on that side of a group it also happens before any reply arrives.
    let first_in = frames
        .first_in_ms
        .load(std::sync::atomic::Ordering::Relaxed);
    if first_in != 0 {
        crate::transport::stats::note_roundtrip_leg(
            "from_src",
            std::time::Duration::from_millis(epoch_millis().saturating_sub(first_in)),
        );
    }
    Ok(())
}

/// Note the visitor's first round trip, once, when the first reply is written.
///
/// `first_in_ms` is stamped by the send loop when it first reads the visitor;
/// this fires on the first write back. Both are epoch milliseconds, so the delta
/// is comparable across the two tasks without a shared clock read.
fn note_first_reply(frames: &Frames) {
    let started = frames
        .first_in_ms
        .load(std::sync::atomic::Ordering::Relaxed);
    if started == 0
        || frames
            .replied
            .swap(true, std::sync::atomic::Ordering::Relaxed)
    {
        return;
    }
    // The leg this write ends: a frame that arrived from the carrier and is now
    // in the destination. On the far side of a group this fires *before* any read
    // from the source, which is why it is noted here and not in the pairing below.
    let got_at = frames.got_ms.load(std::sync::atomic::Ordering::Relaxed);
    if got_at != 0 {
        crate::transport::stats::note_roundtrip_leg(
            "to_dest",
            std::time::Duration::from_millis(epoch_millis().saturating_sub(got_at)),
        );
    }
    let sent = frames.sent_ms.load(std::sync::atomic::Ordering::Relaxed);
    let got = frames.got_ms.load(std::sync::atomic::Ordering::Relaxed);
    let now = epoch_millis();
    let millis = |from: u64, to: u64| std::time::Duration::from_millis(to.saturating_sub(from));
    crate::transport::stats::note_first_roundtrip(millis(started, now));
    log_group_roundtrip(frames, frames.group, "reply");
    // The three legs, each only when both of its ends exist: a missing stamp is a
    // frame that never crossed that boundary, and reporting it as zero would be a
    // fabricated measurement.
    if sent >= started {
        crate::transport::stats::note_roundtrip_leg("up", millis(started, sent));
        if got >= sent {
            crate::transport::stats::note_roundtrip_leg("wire", millis(sent, got));
            crate::transport::stats::note_roundtrip_leg("down", millis(got, now));
        }
    }
}

/// Frames are held in a `BTreeMap` keyed by sequence number while an earlier
/// one is missing, and released as soon as the gap fills. Out-of-order
/// buffering is bounded by [`STRIPE_REORDER_QUEUE`]: when the queue is full
/// the readers stall, which propagates through the stripes' windows as
/// backpressure to the peer's sender.
/// Watch one group: report its state once a second with the stats switch on, and
/// close both directions when nothing has moved for the idle timeout.
///
/// Its own function because `spawn_inner` is at the line budget and because this is
/// the only place that knows a group's *live* reorder state. The line at the end of
/// a group cannot describe a stall: a stalled group never reaches its end, which is
/// why the sealed striped failure went several rounds without one.
fn spawn_group_monitor(
    group_id: u64,
    frames: std::sync::Arc<Frames>,
    activity: std::sync::Arc<std::sync::atomic::AtomicU64>,
    sourced: std::sync::Arc<std::sync::atomic::AtomicU64>,
    send: tokio::task::AbortHandle,
    recv: tokio::task::AbortHandle,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            // A second at a time while the stats switch is on, so a group that stops
            // moving reports where it stopped: `highest` is the frame the readers
            // have seen, `delivered` the one the reorder loop released, and
            // `written` the bytes handed to the destination.
            let stats = crate::transport::stats::enabled();
            let nap = if stats { 1 } else { 30 };
            tokio::time::sleep(std::time::Duration::from_secs(nap)).await;
            let last = activity.load(std::sync::atomic::Ordering::Relaxed);
            if stats {
                let load = |counter: &std::sync::atomic::AtomicU64| {
                    counter.load(std::sync::atomic::Ordering::Relaxed)
                };
                tracing::debug!(
                    target: "molehill::stripe",
                    group = group_id,
                    highest = load(&frames.highest),
                    delivered = load(&frames.delivered),
                    written = load(&frames.written),
                    sourced = sourced.load(std::sync::atomic::Ordering::Relaxed),
                    idle_ms = epoch_millis().saturating_sub(last),
                    "stripe group state"
                );
            }
            if epoch_millis().saturating_sub(last)
                >= u64::try_from(crate::common::constants::FORWARD_IDLE_TIMEOUT.as_millis())
                    .unwrap_or(u64::MAX)
            {
                send.abort();
                recv.abort();
                return;
            }
        }
    })
}

/// One receive direction: reassemble its stripes into the destination, and choose
/// how the destination ends.
///
/// `hand_back` is whether the socket continues on another channel, in which case
/// it is not half-closed here (see [`GroupControl::hand_back`]). The direction's
/// *end* is its peer closing the channels, not this end's own stop: the stop only
/// decides what to do with the destination when that happens.
async fn recv_loop<R: AsyncRead + Unpin + Send + 'static, W: AsyncWrite + Unpin>(
    reads: Vec<R>,
    mut dest: W,
    hand_back: std::sync::Arc<std::sync::atomic::AtomicBool>,
    final_seq: std::sync::Arc<std::sync::atomic::AtomicU64>,
    activity: std::sync::Arc<std::sync::atomic::AtomicU64>,
    frames: std::sync::Arc<Frames>,
    group: u64,
) -> anyhow::Result<W> {
    let (tx, mut rx) = mpsc::channel::<StripeEvent>(STRIPE_REORDER_QUEUE);
    // The readers are owned by a guard for this direction's whole life. An
    // abort (the send direction failed, or the half-close grace expired) drops
    // this future without unwinding through the readers, so without the guard
    // they would stay parked on their stripes — and the stream lease inside
    // each one would keep the group's channel out of the pool for good. A peer
    // never closes a stream it still holds, so nothing else would ever wake
    // them.
    let mut readers = ReaderTasks::with_capacity(reads.len());
    for r in reads {
        let tx = tx.clone();
        crate::transport::stats::note_task_spawned();
        readers.push(tokio::spawn(stripe_reader(r, tx)));
    }
    drop(tx); // only the readers hold senders now: their exit closes the channel

    let mut next = 0u64;
    let mut pending: BTreeMap<u64, Bytes> = BTreeMap::new();
    loop {
        // **The receive direction ends when its peer closes the channels *and*
        // everything the readers had already read has been delivered** — which is
        // exactly what `rx.recv()` returning `None` below means, since the channel
        // yields its queue before it reports closed.
        //
        // It is deliberately **not** ended on `stop` plus "the readers are gone":
        // `rx.is_closed()` says every sender is dropped, not that the queue is
        // empty, so ending there drops the frames the readers had handed over but
        // the destination had not taken yet. Measured in CI as the last 65 536
        // bytes of a backed-up uplink vanishing at a move, with every reader
        // ending at a frame boundary and no gap (`HANDOFF-archive.md` §4.559). The two
        // directions have independent sequence spaces, so `final_seq` — this
        // end's own last frame — is not that condition either: gating on it ended
        // the direction mid-transfer and lost those bytes (an 11 264-byte
        // shortfall in a 16 MB move).
        //
        // While frames are parked, the wait gets a deadline. A sequence number
        // that has not arrived cannot arrive later if the stripe that owed it is
        // gone, and without this the loop waits for ever: everything behind the
        // missing number piles into `pending`, the bounded channel to the readers
        // fills, the readers stop draining their carrier streams, and the carrier
        // reports — correctly — that it has nothing to do. Measured as an arrival
        // stalled 0.85-4.1 s with `unsent_ms=0` and a megabyte of `recv.held()` on
        // a stream nobody was reading.
        let event = if pending.is_empty() {
            // A **periodic wake** even when nothing is parked. Twenty-five times a
            // second is nothing next to a copy loop, and it is the difference
            // between "the frame is late" and "this task was never polled again": a
            // loop woken only by its channel cannot distinguish those, and neither
            // could the earlier measurement — the carrier kept reporting it had
            // nothing to do while a reader sat parked. Measured on the capacity
            // cell: three runs in six now read p99 7.7, 9.5 and 49.2 ms where none
            // did before, and one climbs the ramp to level five. It does not remove
            // the stalls (four runs in six still show one), so it is a liveness
            // bound and not the fix.
            if let Ok(event) = tokio::time::timeout(STRIPE_REORDER_KICK, rx.recv()).await {
                event
            } else {
                continue;
            }
        } else {
            let waited = tokio::time::timeout(STRIPE_REORDER_DEADLINE, rx.recv()).await;
            if let Ok(event) = waited {
                event
            } else {
                debug!(
                    next,
                    parked = pending.len(),
                    "stripe receive stalled behind a missing sequence"
                );
                anyhow::bail!(
                    "stripe group stalled behind sequence {next} with {} frame(s) parked",
                    pending.len()
                );
            }
        };
        let Some(event) = event else { break };
        match event {
            StripeEvent::Frame { seq, bytes } => {
                let _ = frames.got_ms.compare_exchange(
                    0,
                    epoch_millis(),
                    std::sync::atomic::Ordering::Relaxed,
                    std::sync::atomic::Ordering::Relaxed,
                );
                frames
                    .highest
                    .fetch_max(seq + 1, std::sync::atomic::Ordering::Relaxed);
                if seq == next {
                    write_dest(&mut dest, &bytes).await?;
                    note_turnaround_release(&frames);
                    note_first_reply(&frames);
                    note_delivered(&frames, bytes.len());
                    activity.store(epoch_millis(), std::sync::atomic::Ordering::Relaxed);
                    next += 1;
                    while let Some(bytes) = pending.remove(&next) {
                        write_dest(&mut dest, &bytes).await?;
                        note_first_reply(&frames);
                        note_delivered(&frames, bytes.len());
                        activity.store(epoch_millis(), std::sync::atomic::Ordering::Relaxed);
                        next += 1;
                    }
                    frames
                        .delivered
                        .store(next, std::sync::atomic::Ordering::Relaxed);
                } else if seq > next {
                    pending.insert(seq, bytes);
                }
                // seq < next: a duplicated frame (the sender re-sent after
                // a rotate); already delivered, so drop it.
            }
            StripeEvent::Broken(reason) => {
                let _ = dest.shutdown().await;
                anyhow::bail!("stripe group broke: {reason}");
            }
        }
    }
    if !pending.is_empty() {
        // Every stripe ended while frames were still parked behind a missing
        // sequence number: the destination is about to be truncated at `next`,
        // and the count says how much the group lost.
        debug!(
            "stripe receive ended with {} frames parked behind sequence {next}",
            pending.len()
        );
    }
    // **A moved group hands its destination back open.** This shutdown is the FIN
    // that tells a visitor its reply is complete — right for a group whose peer
    // finished, wrong for one being moved: half-closing it here ends the connection
    // the move exists to keep. Measured, the drain point itself truncated the
    // transfer, and the visitor read EOF at the last frame the group wrote.
    if hand_back.load(std::sync::atomic::Ordering::Acquire) {
        debug!(
            group,
            born = frames.spawned_us,
            "stripe receive ended on a move: the destination stays open"
        );
    } else {
        dest.shutdown().await?;
    }
    note_recv_finished(group, next, &frames, &final_seq);
    Ok(dest)
}

/// Count one delivered chunk into the group's own tallies.
fn note_delivered(frames: &Frames, bytes: usize) {
    let bytes = bytes as u64;
    frames
        .written
        .fetch_add(bytes, std::sync::atomic::Ordering::Relaxed);
    frames.note_carried(bytes);
}

/// One line per receive direction that ended, with what it delivered.
fn note_recv_finished(
    group: u64,
    next: u64,
    frames: &Frames,
    final_seq: &std::sync::atomic::AtomicU64,
) {
    debug!(
        group,
        born = frames.spawned_us,
        frames = next,
        seen = frames.highest.load(std::sync::atomic::Ordering::Relaxed),
        written = frames.written.load(std::sync::atomic::Ordering::Relaxed),
        final_seq = final_seq.load(std::sync::atomic::Ordering::Acquire),
        "stripe receive direction finished"
    );
}

async fn write_dest<W: AsyncWrite + Unpin>(dest: &mut W, bytes: &[u8]) -> anyhow::Result<()> {
    dest.write_all(bytes)
        .await
        .map_err(|e| anyhow::anyhow!("stripe destination write failed: {e}"))
}

/// Close one per-request turnaround: the reply has reached the visitor.
///
/// The anchor is the read that carried the request (`pending_us`), so this is the
/// interval a `timeline` visitor's latency is actually made of inside the carrier
/// — every other leg in this file starts at the group's first frame and therefore
/// spans the whole connection under a long-lived stage.
fn note_turnaround_release(frames: &Frames) {
    let started = frames
        .pending_us
        .swap(0, std::sync::atomic::Ordering::Relaxed);
    if started != 0 {
        crate::transport::stats::note_turnaround(
            crate::transport::stats::epoch_us().saturating_sub(started),
        );
    }
}

/// Forward one stripe group: the send direction copies `src` into the
/// group's stripes, the receive direction reassembles them back into
/// `dest`.
///
/// The two directions are independent (like `copy_bidirectional`'s); a
/// failure in either aborts the other and ends the group, because a broken
/// stripe can never deliver the missing sequence numbers. `plan` is the
/// server's striping plan when this is the server's side of a group (the
/// client passes `None`): the sender reports a parked group's contiguous
/// stall there.
/// Spawn a group whose lines carry `tag` instead of a fresh id.
///
/// The server's pairing knows the group it asked the client for, and the layer's own
/// counter knows nothing about it: without this the log of a lost transfer says which
/// *layer* group carried what, and the pairing's log says which *visitor* group was
/// built, and nothing ties the two together.
pub fn spawn_group_tagged<R, D, S>(
    src: R,
    dest: D,
    streams: Vec<S>,
    plan: Option<std::sync::Arc<StripePlan>>,
    tag: u64,
) -> tokio::task::JoinHandle<()>
where
    R: AsyncRead + Unpin + Send + 'static,
    D: AsyncWrite + Unpin + Send + 'static,
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    spawn_inner(src, dest, streams, plan, Some(tag))
}

/// A group with no tag, which numbers itself.
///
/// Test-only since the client started tagging its groups with the protocol's id:
/// production always knows which group it is building, and the tag is what lets
/// the two ends' stamp lines be joined (see `log_group_roundtrip`).
#[cfg(test)]
pub fn spawn_group<R, D, S>(
    src: R,
    dest: D,
    streams: Vec<S>,
    plan: Option<std::sync::Arc<StripePlan>>,
) -> tokio::task::JoinHandle<()>
where
    R: AsyncRead + Unpin + Send + 'static,
    D: AsyncWrite + Unpin + Send + 'static,
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    spawn_inner(src, dest, streams, plan, None)
}

/// The half-close grace: cut the surviving direction once the group has stopped.
fn spawn_grace(
    other: tokio::task::AbortHandle,
    frames: std::sync::Arc<Frames>,
    alive: std::sync::Arc<std::sync::atomic::AtomicU64>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let last = alive.load(std::sync::atomic::Ordering::Relaxed);
        wait_until_idle(alive, last).await;
        let highest = frames.highest.load(std::sync::atomic::Ordering::Relaxed);
        let delivered = frames.delivered.load(std::sync::atomic::Ordering::Relaxed);
        debug!(
            highest,
            delivered,
            missing = highest.saturating_sub(delivered),
            "stripe half-close grace: what the receive direction had left"
        );
        debug!("stripe half-close grace expired; cutting the other direction");
        other.abort();
    })
}

/// Wait until a group has made **no progress** for ten seconds.
///
/// The grace is for a direction that has stopped, not for one that is working: a fixed
/// wait after the other direction ended cut a receive direction that was still
/// delivering frames, and the visitors' bytes were then dropped at close with nothing
/// counted as lost. `activity` is where progress is already recorded.
async fn wait_until_idle(alive: std::sync::Arc<std::sync::atomic::AtomicU64>, mut last: u64) {
    let mut idle = 0u8;
    loop {
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        let now = alive.load(std::sync::atomic::Ordering::Relaxed);
        if now != last {
            last = now;
            idle = 0;
            continue;
        }
        idle += 1;
        if idle >= 10 {
            return;
        }
    }
}

fn spawn_inner<R, D, S>(
    src: R,
    dest: D,
    streams: Vec<S>,
    plan: Option<std::sync::Arc<StripePlan>>,
    tag: Option<u64>,
) -> tokio::task::JoinHandle<()>
where
    R: AsyncRead + Unpin + Send + 'static,
    D: AsyncWrite + Unpin + Send + 'static,
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    spawn_managed(src, dest, streams, plan, tag).0
}

/// The same, handing back the controls that let the caller **stop the group and
/// take its socket back** (see [`GroupControl`]).
#[expect(
    clippy::too_many_lines,
    reason = "one group's whole life: spawn, join both directions, grace, telemetry, \n              and the drain that hands its socket back. Splitting it is a refactor for \n              its own commit."
)]
pub(crate) fn spawn_managed<R, D, S>(
    src: R,
    dest: D,
    streams: Vec<S>,
    plan: Option<std::sync::Arc<StripePlan>>,
    tag: Option<u64>,
) -> (tokio::task::JoinHandle<()>, GroupControl<R, D>)
where
    R: AsyncRead + Unpin + Send + 'static,
    D: AsyncWrite + Unpin + Send + 'static,
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
    // Two channels, not one pair: the source half is free the moment its
    // direction ends, and the mover is entitled to it then (see
    // [`GroupControl::dest_back`] for the deadlock that makes this necessary).
    let (src_back_tx, src_back) = tokio::sync::oneshot::channel();
    let (dest_back_tx, dest_back) = tokio::sync::oneshot::channel();
    // Held in an `Option` inside the task, like `peer_done_tx` below: a
    // direction's end is reached from inside a loop and sending consumes the
    // sender.
    let mut src_back_tx = Some(src_back_tx);
    // Held in an `Option` inside the task: `oneshot::Sender::send` consumes the
    // sender, and the receive direction's end is reached from inside a loop.
    let (peer_done_tx, peer_done_rx) = tokio::sync::oneshot::channel();
    let mut peer_done_tx = Some(peer_done_tx);
    let hand_back = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let hand_back_for_recv = std::sync::Arc::clone(&hand_back);
    let hand_back_for_task = std::sync::Arc::clone(&hand_back);
    let final_seq = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
    let stop_seen = stop_tx.clone();
    // The group's counters are created here, not inside the task, so the caller's
    // control can read them: how much a connection has carried is the one property
    // of a visitor the server can see, and it is what decides whether moving it is
    // worth anything.
    let group_id =
        tag.unwrap_or_else(|| GROUP_IDS.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    let frames = std::sync::Arc::new(Frames {
        group: group_id,
        spawned_us: crate::transport::stats::epoch_us(),
        ..Frames::default()
    });
    let frames_for_control = std::sync::Arc::clone(&frames);
    let task = tokio::spawn(async move {
        let started = std::time::Instant::now();
        let mut reads = Vec::with_capacity(streams.len());
        let mut writes = Vec::with_capacity(streams.len());
        for s in streams {
            let (r, w) = tokio::io::split(s);
            reads.push(r);
            writes.push(w);
        }
        let stripes = writes.len();
        debug!(
            group = group_id,
            born = frames.spawned_us,
            "stripe group started with {stripes} stripes"
        );

        // One clock for both directions: a connection that moves nothing in
        // EITHER direction for FORWARD_IDLE_TIMEOUT is closed, exactly like
        // the unstriped copy's watchdog. A slow trickle keeps it alive.
        let activity = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(epoch_millis()));
        let sourced = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
        let sourced_for_monitor = std::sync::Arc::clone(&sourced);
        // Created before either loop: the send loop stamps the visitor's first
        // byte and the receive loop notes the first reply, so the two share one
        // set of counters (see `note_first_reply`).

        crate::transport::stats::note_task_spawned();
        let mut send = tokio::spawn(send_loop(
            src,
            StripeSender::new(writes, plan),
            stop_rx.clone(),
            std::sync::Arc::clone(&final_seq),
            activity.clone(),
            sourced,
            std::sync::Arc::clone(&frames),
            group_id,
        ));
        // What the receive direction has seen and what it has delivered, shared
        // with the half-close grace below. A grace that fires while `delivered`
        // trails `highest` is cutting a direction that still had frames to write;
        // a grace that fires with a *gap* (`highest + 1 > delivered` and no reader
        // left to fill it) is a frame that never arrived. The visitor's byte count
        // cannot tell those apart.
        crate::transport::stats::note_task_spawned();
        let mut recv = tokio::spawn(recv_loop(
            reads,
            dest,
            hand_back_for_recv,
            std::sync::Arc::clone(&final_seq),
            activity.clone(),
            std::sync::Arc::clone(&frames),
            group_id,
        ));
        let activity_for_grace = std::sync::Arc::clone(&activity);
        // Diagnostics only: with the switch off a group spawns three tasks, not
        // four, and four thousand visitors is four thousand fewer idle timers on
        // a runtime that is already the bottleneck (§4.34).
        let monitor = if crate::transport::stats::enabled() {
            crate::transport::stats::note_task_spawned();
            Some(spawn_group_monitor(
                group_id,
                std::sync::Arc::clone(&frames),
                std::sync::Arc::clone(&activity),
                sourced_for_monitor,
                send.abort_handle(),
                recv.abort_handle(),
            ))
        } else {
            None
        };
        // Wait for both directions. A failure in either aborts the other
        // (the group is broken and its missing sequence numbers will never
        // arrive); a direction that ended cleanly lets the other run to its
        // own end. Each handle is polled exactly once per select! arm and
        // never again afterwards — polling a finished JoinHandle twice is a
        // panic.
        let mut send_res = None;
        let mut recv_res = None;
        // Whether each direction has been joined. Kept apart from the results above
        // because the source half leaves its result behind the moment it is handed
        // over, and a `None` result would then look like a direction still running —
        // and polling a finished `JoinHandle` again is a panic.
        let (mut send_done, mut recv_done) = (false, false);
        // Recorded where the direction ends, because its half may have left the
        // result behind by the time the group asks whether the move may have it.
        let mut send_was_clean = false;
        // One direction ending is a half-close; the other may have a reply
        // still draining, so give it a grace period and then cut it. Without
        // the bound a peer that never closes its read side holds every stream
        // of the group — and the tunnel's capacity — indefinitely.
        let mut grace: Option<tokio::task::JoinHandle<()>> = None;
        let (mut send_ms, mut recv_ms): (Option<u64>, Option<u64>) = (None, None);
        while !send_done || !recv_done {
            tokio::select! {
                res = &mut send, if !send_done => {
                    if let Ok(Err(e)) = &res {
                        debug!("stripe send direction failed: {e:#}");
                        recv.abort();
                    }
                    send_ms = Some(u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX));
                    send_was_clean = matches!(&res, Ok(Ok(_)));
                    send_done = true;
                    send_res = Some(res);
                }
                res = &mut recv, if !recv_done => {
                    if let Ok(Err(e)) = &res {
                        debug!("stripe receive direction failed: {e:#}");
                        send.abort();
                    }
                    // The peer's side of this group is finished: every channel it
                    // held has closed and every frame it sent has been delivered.
                    // A caller waiting to start a carrier move takes this as the
                    // peer's consent; a caller whose peer never closes sees nothing.
                    if matches!(&res, Ok(Ok(_)))
                        && let Some(tx) = peer_done_tx.take()
                    {
                        let _ = tx.send(());
                    }
                    recv_ms = Some(u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX));
                    recv_done = true;
                    recv_res = Some(res);
                }
            }
            if grace.is_none() && (send_done || recv_done) {
                let other = if send_done {
                    recv.abort_handle()
                } else {
                    send.abort_handle()
                };
                grace = Some(spawn_grace(
                    other,
                    std::sync::Arc::clone(&frames),
                    std::sync::Arc::clone(&activity_for_grace),
                ));
            }
            // **The source half goes back the moment its direction ends**, not
            // when the group is over: a re-paired group must be able to read this
            // connection while the receive direction still owes it a write, or
            // that write can never finish (see [`GroupControl::dest_back`]).
            if src_back_tx.is_some()
                && hand_back_for_task.load(std::sync::atomic::Ordering::Acquire)
                && matches!(&send_res, Some(Ok(Ok(_))))
                && let (Some(tx), Some(Ok(Ok(src)))) = (src_back_tx.take(), send_res.take())
            {
                let _ = tx.send(src);
            }
        }
        if let Some(grace) = grace {
            grace.abort();
        }
        if let Some(monitor) = monitor {
            monitor.abort();
        }
        // A group that lived a long time and then ended is a *visitor's connection*
        // ending, and which side ended it is otherwise invisible: the release run's
        // records show `control socket has closed` from the probe's side with nothing
        // on the tool's. `INFO` only for a long-lived group, so a healthy run's
        // thousands of short visitors stay silent.
        let lived = started.elapsed();
        if lived >= std::time::Duration::from_secs(60) {
            tracing::info!(lived_s = lived.as_secs(), "a long-lived stripe group ended");
        }
        debug!(
            group = group_id,
            born = frames.spawned_us,
            send_ms = send_ms.unwrap_or(0),
            recv_ms = recv_ms.unwrap_or(0),
            "stripe group directions ended"
        );
        debug!(
            group = group_id,
            born = frames.spawned_us,
            lived_ms = u64::try_from(lived.as_millis()).unwrap_or(u64::MAX),
            "stripe group finished"
        );
        // **The halves go back only when they are wanted and their direction
        // ended cleanly.** A group that ended because a channel broke has no
        // socket worth re-pairing: its last frames may be missing, and handing it
        // back would move a truncated visitor to a new carrier rather than
        // leaving it where it was.
        //
        // `hand_back` rather than `stopped` is the condition, because in a
        // consented move the *peer* stops first: this end's group can end, both
        // directions clean, before the caller has been told to stop — and with
        // the stop as the gate that socket was dropped here, which is a move that
        // neither completed nor left the visitor running.
        let stopped = *stop_seen.borrow();
        let send_clean = send_was_clean;
        let recv_clean = matches!(&recv_res, Some(Ok(Ok(_))));
        // **Why a move did or did not hand its socket back.** A direction that ended
        // in an error, or that the half-close grace aborted, cannot return its half;
        // the caller then has nothing to continue on. Without this line the failure is
        // invisible on the end that never received the halves.
        debug!(
            group = group_id,
            born = frames.spawned_us,
            stopped,
            send_clean,
            recv_clean,
            "stripe group ended"
        );
        if hand_back_for_task.load(std::sync::atomic::Ordering::Acquire) {
            // A source that was still here when the loop ended — the hand-back flag
            // went up after the send direction had already finished — goes back now,
            // so a move never loses the socket to the order of those two events.
            if let (Some(tx), Some(Ok(Ok(src)))) = (src_back_tx.take(), send_res.take()) {
                let _ = tx.send(src);
            }
            // The destination only goes back once *both* directions are clean: a
            // half-written destination is a corrupt stream, and a receive direction
            // that broke may be missing the frames that were owed it.
            if send_clean
                && recv_clean
                && let Some(Ok(Ok(dest))) = recv_res.take()
            {
                let _ = dest_back_tx.send(dest);
            }
        }
    });
    let control = GroupControl {
        stop: stop_tx,
        src_back,
        dest_back,
        frames: std::sync::Arc::clone(&frames_for_control),
        peer_done: peer_done_rx,
        hand_back,
    };
    (task, control)
}

/// Wall-clock milliseconds, the stripe group's activity clock.
fn epoch_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// Client-side registry of stripe groups.
///
/// The stripes of one group arrive as independent data channels (the server
/// requests them one by one), so the first arrivals park their stream here
/// until the group is complete; the registrar then takes the group out and
/// forwards it. Entries that never complete (an abandoned server-side
/// gather) are dropped after [`STRIPE_GROUP_TTL`], which also closes their
/// parked channels.
///
/// The registry is transport-agnostic: a stripe may be a yamux stream or a
/// direct data channel (a no-multiplex build forwards a group of one over the
/// channel the server opened).
pub struct StripeGroups<S> {
    state: Mutex<RegistryState<S>>,
}

/// The registry's two tables under one lock: the partial groups and the
/// tombstones of the groups the server released.
///
/// One lock, not two: `register` has to look at both, and a release that took
/// the other lock first could otherwise deadlock against it.
struct RegistryState<S> {
    groups: HashMap<u32, PartialGroup<S>>,
    /// Group ids the server released, oldest first. A stripe that was already
    /// in flight when the release was sent must not park again and wait out
    /// the TTL; it is dropped on arrival instead.
    released: std::collections::VecDeque<(u32, Instant)>,
}

/// How many released group ids the client remembers.
///
/// A tombstone only has to outlive the stripes that were in flight when the
/// release was sent. The cap keeps a flood of abandoned gathers from growing
/// the queue without bound; forgetting one early costs at most one parked
/// channel until the TTL reaps it.
const MAX_RELEASED_GROUPS: usize = 512;

/// One stripe parked while its group is still incomplete.
struct PartialGroup<S> {
    /// How many stripes the group has (from each stripe's command).
    count: u8,
    /// Parked streams by stripe index; `None` until that stripe arrives.
    streams: Vec<Option<S>>,
    /// Local endpoint the complete group forwards to.
    local_addr: String,
    /// Socket options for the local connection.
    sock_opts: crate::transport::SocketOpts,
    started: Instant,
}

/// A complete stripe group, ready to be forwarded.
pub struct CompleteGroup<S> {
    pub streams: Vec<S>,
    pub local_addr: String,
    pub sock_opts: crate::transport::SocketOpts,
}

impl<S> Default for StripeGroups<S> {
    fn default() -> Self {
        StripeGroups {
            state: Mutex::new(RegistryState {
                groups: HashMap::new(),
                released: std::collections::VecDeque::new(),
            }),
        }
    }
}

impl<S> StripeGroups<S> {
    pub fn new() -> Self {
        StripeGroups::default()
    }

    /// Park one stripe's stream in its group.
    ///
    /// Returns the group once its last stripe arrives (the registrar then
    /// dials the local service and forwards it). A command whose metadata
    /// contradicts an already-parked stripe is a wire error and fails that
    /// channel instead of silently splitting the group.
    pub fn register(
        &self,
        group: u32,
        index: u8,
        count: u8,
        stream: S,
        local_addr: &str,
        sock_opts: crate::transport::SocketOpts,
    ) -> anyhow::Result<Option<CompleteGroup<S>>> {
        anyhow::ensure!(
            count >= 1 && index < count,
            "striped command claims stripe {index} of {count}"
        );
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // Reap groups the server abandoned: their parked channels are
        // closed here, which ends any wait the server still holds on them.
        let now = Instant::now();
        let before = state.groups.len();
        state
            .groups
            .retain(|_, g| now.duration_since(g.started) < STRIPE_GROUP_TTL);
        for _ in state.groups.len()..before {
            crate::transport::stats::note_stripe_reaped();
        }
        while let Some((_, released_at)) = state.released.front() {
            if now.duration_since(*released_at) < STRIPE_GROUP_TTL {
                break;
            }
            state.released.pop_front();
        }
        // A stripe that was in flight when the server released its group is
        // dropped here: parking it would hold its channel until the TTL, and
        // nobody is going to complete the group.
        if state.released.iter().any(|(id, _)| *id == group) {
            // **A stripe for a group the server released is dropped**, and it never
            // completes: nobody is going to fill the rest. Logged because a re-pair
            // that reuses an id the server once released dies exactly here, silently.
            debug!(
                group,
                index, count, "stripe dropped: the group is tombstoned"
            );
            return Ok(None);
        }
        let entry = state.groups.entry(group).or_insert_with(|| PartialGroup {
            count,
            streams: (0..count).map(|_| None).collect(),
            local_addr: local_addr.to_owned(),
            sock_opts,
            started: now,
        });
        anyhow::ensure!(
            entry.count == count,
            "stripe group {group} mixes {count} and {} stripes",
            entry.count
        );
        let slot = entry
            .streams
            .get_mut(index as usize)
            .ok_or_else(|| anyhow::anyhow!("stripe index {index} out of range"))?;
        anyhow::ensure!(
            slot.is_none(),
            "stripe group {group} received a second stripe {index}"
        );
        *slot = Some(stream);
        if entry.streams.iter().all(Option::is_some) {
            // The completeness check above guarantees the entry is still
            // parked; take it out and hand its stripes to the caller.
            let Some(entry) = state.groups.remove(&group) else {
                return Ok(None);
            };
            let streams = entry.streams.into_iter().flatten().collect();
            return Ok(Some(CompleteGroup {
                streams,
                local_addr: entry.local_addr,
                sock_opts: entry.sock_opts,
            }));
        }
        Ok(None)
    }

    /// Drop every parked stripe of `group` and forget the group: the server
    /// abandoned the gather (its visitor went away, or a channel broke), so
    /// nobody will complete it.
    ///
    /// The group's id is remembered as a tombstone, because a stripe the
    /// client was already opening when the release was written can land
    /// *after* it: without the tombstone that stripe would park again and hold
    /// its channel until the TTL. Returns whether a partial group was actually
    /// parked.
    pub fn release(&self, group: u32) -> bool {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let now = Instant::now();
        state
            .released
            .retain(|(_, at)| now.duration_since(*at) < STRIPE_GROUP_TTL);
        state.released.push_back((group, now));
        while state.released.len() > MAX_RELEASED_GROUPS {
            state.released.pop_front();
        }
        // Dropping the entry drops its parked streams, and with them their
        // tunnel leases — the capacity returns here, not at the next pairing.
        state.groups.remove(&group).is_some()
    }
}

#[cfg(test)]
mod tests {
    #![expect(
        clippy::unwrap_used,
        clippy::expect_used,
        reason = "tests unwrap values they just constructed"
    )]
    use super::*;
    use std::time::Duration;
    use tokio::io::duplex;
    use tokio::time::{sleep, timeout};

    fn frame_bytes(seq: u64, payload: &[u8]) -> Bytes {
        let mut header = [0u8; STRIPE_HEADER_LEN];
        encode_header(&mut header, seq, payload.len()).unwrap();
        let mut frame = BytesMut::with_capacity(STRIPE_HEADER_LEN + payload.len());
        frame.extend_from_slice(&header);
        frame.extend_from_slice(payload);
        frame.freeze()
    }

    #[test]
    fn header_roundtrip() {
        let mut header = [0u8; STRIPE_HEADER_LEN];
        assert_eq!(encode_header(&mut header, 42, 0x1234).unwrap(), 0x1234);
        assert_eq!(decode_header(&header), (42, 0x1234));

        // The wire length is a u16: anything larger is refused rather than
        // silently truncated.
        let mut header = [0u8; STRIPE_HEADER_LEN];
        assert!(encode_header(&mut header, 1, u16::MAX as usize + 1).is_err());
    }

    #[tokio::test]
    async fn out_of_order_frames_are_reordered() {
        // Three stripes; the peer writes seq 0 and 2 before seq 1, so the
        // receiver must hold 2 back until 1 arrives and emit 0,1,2.
        let (mut w0, r0) = duplex(64 * 1024);
        let (mut w1, r1) = duplex(64 * 1024);
        let (mut w2, r2) = duplex(64 * 1024);
        // The send direction's source: EOF immediately (the peer below is
        // the direct writer of the stripe pipes, not this group).
        let (src_w, src_r) = duplex(16);
        let (dest_w, mut dest_r) = duplex(256 * 1024);
        drop(src_w);

        let group = spawn_group(src_r, dest_w, vec![r0, r1, r2], None);

        let p0 = b"aaaa".to_vec();
        let p1 = b"bbbb".to_vec();
        let p2 = b"cccc".to_vec();
        w0.write_all(&frame_bytes(0, &p0)).await.unwrap();
        w1.write_all(&frame_bytes(2, &p2)).await.unwrap();
        sleep(Duration::from_millis(50)).await; // let 0 and 2 land first
        w2.write_all(&frame_bytes(1, &p1)).await.unwrap();
        sleep(Duration::from_millis(50)).await;
        drop(w0);
        drop(w1);
        drop(w2);

        let mut got = Vec::new();
        timeout(Duration::from_secs(5), dest_r.read_to_end(&mut got))
            .await
            .expect("receive direction did not finish")
            .unwrap();
        assert_eq!(got, [p0, p1, p2].concat());
        timeout(Duration::from_secs(5), group)
            .await
            .expect("group task did not finish")
            .unwrap();
    }

    /// A writer that accepts a fixed number of bytes per ready poll and
    /// records everything written, so the round-robin's stripe choice is
    /// observable without real sockets. `accept: None` refuses every write
    /// (the stand-in for a backpressured socket that has room for nothing).
    struct MockWriter {
        accept: Option<usize>,
        written: Vec<u8>,
    }

    impl MockWriter {
        fn accepting(accept: usize) -> Self {
            MockWriter {
                accept: Some(accept),
                written: Vec::new(),
            }
        }

        fn refusing() -> Self {
            MockWriter {
                accept: None,
                written: Vec::new(),
            }
        }
    }

    impl tokio::io::AsyncWrite for MockWriter {
        fn poll_write(
            mut self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
            buf: &[u8],
        ) -> std::task::Poll<std::io::Result<usize>> {
            match self.accept {
                None => std::task::Poll::Pending,
                Some(accept) => {
                    let n = buf.len().min(accept);
                    self.written.extend_from_slice(&buf[..n]);
                    std::task::Poll::Ready(Ok(n))
                }
            }
        }

        fn poll_flush(
            self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            std::task::Poll::Ready(Ok(()))
        }

        fn poll_shutdown(
            self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            std::task::Poll::Ready(Ok(()))
        }
    }

    fn noop_waker() -> std::task::Waker {
        std::task::Waker::noop().clone()
    }

    #[test]
    fn a_refused_frame_waits_for_its_own_stripe() {
        // A stripe that answers `Pending` may nevertheless have consumed the
        // bytes: a record layer encrypts them into a record and parks on the
        // transport. Handing the same frame to another stripe would put its bytes
        // on two streams at once, and the receiver would read the first stream's
        // frame header followed by the second stream's payload. So the frame stays
        // where it was first offered, even though the second stripe is idle and
        // writable.
        let mut sender = StripeSender::new(
            vec![MockWriter::refusing(), MockWriter::accepting(4096)],
            None,
        );
        let payload = [0xAB; 100];
        let frame = frame_bytes(7, &payload);
        let waker = noop_waker();
        let mut cx = std::task::Context::from_waker(&waker);
        assert!(
            sender.poll_send(&mut cx, &frame).is_pending(),
            "a refused frame parks rather than moving to another stripe"
        );
        assert!(
            sender.streams[1].written.is_empty(),
            "the idle stripe must not be handed a frame another stripe may hold"
        );
        // The stripe that holds the frame becomes writable: the frame completes on
        // it, and the other stripe still never saw it.
        sender.streams[0].accept = Some(4096);
        assert!(
            sender.poll_send(&mut cx, &frame).is_ready(),
            "the frame completes on the stripe it was offered to"
        );
        assert_eq!(sender.streams[0].written, frame.to_vec());
        assert!(
            sender.streams[1].written.is_empty(),
            "the idle stripe was written to"
        );
    }

    #[test]
    fn a_committed_frame_finishes_on_its_own_stripe() {
        // A stripe that accepted half a frame must finish it: moving the
        // remainder to another stripe would corrupt that stream's framing.
        let mut sender = StripeSender::new(
            vec![
                MockWriter::accepting(50), // halves every write
                MockWriter::accepting(4096),
            ],
            None,
        );
        let payload = [0xCD; 200];
        let waker = noop_waker();
        let mut cx = std::task::Context::from_waker(&waker);
        let mut fut = Box::pin(sender.send_owned(frame_bytes(3, &payload)));
        let mut polls = 0;
        loop {
            polls += 1;
            if fut.as_mut().poll(&mut cx).is_ready() {
                break;
            }
            assert!(polls < 20, "the committed frame never completed");
        }
        drop(fut);
        assert!(
            sender.streams[1].written.is_empty(),
            "the frame was moved mid-commit"
        );
        assert_eq!(sender.streams[0].written, frame_bytes(3, &payload).to_vec());
    }

    #[tokio::test]
    async fn a_stalled_stripe_never_loses_a_frame() {
        // Stripe 1's pipe is too small for the transfer, so it stalls and
        // resumes repeatedly while stripe 0 keeps flowing. Every frame must
        // arrive exactly once — the regression this guards is a partial
        // write suspending the sender without a registered waker, which
        // froze the group after its first frame.
        const FRAMES: usize = 16; // 16 x 32 KiB = the whole source
        let payload = vec![0x5Au8; STRIPE_CHUNK_SIZE];

        let (a0, b0) = duplex(4 * 1024 * 1024);
        let (a1, b1) = duplex(48 * 1024); // holds barely one frame
        let (mut src_w, src_r) = duplex(4 * 1024 * 1024);
        let (dest_w, dest_r) = duplex(4 * 1024 * 1024);

        let group = spawn_group(src_r, dest_w, vec![a0, a1], None);

        // Drain both stripes concurrently: stripe 1 parks its sender every
        // time its pipe fills, and a parked frame must resume on its own.
        let drain = |mut b: tokio::io::DuplexStream| {
            tokio::spawn(async move {
                let mut seqs = Vec::new();
                let mut header = [0u8; STRIPE_HEADER_LEN];
                loop {
                    match b.read_u8().await {
                        Ok(byte) => header[0] = byte,
                        Err(_) => return seqs,
                    }
                    b.read_exact(&mut header[1..]).await.unwrap();
                    let (seq, len) = decode_header(&header);
                    let mut payload = vec![0u8; len];
                    b.read_exact(&mut payload).await.unwrap();
                    seqs.push(seq);
                }
            })
        };
        let drains = vec![drain(b0), drain(b1)];

        for _ in 0..FRAMES {
            src_w.write_all(&payload).await.unwrap();
        }
        drop(src_w); // EOF: the sender shuts its stripes down afterwards

        let mut all: Vec<u64> = Vec::new();
        for d in drains {
            let seqs = timeout(Duration::from_secs(10), d)
                .await
                .expect("a stripe drain did not finish: the sender lost a wakeup")
                .unwrap();
            all.extend(seqs);
        }
        all.sort_unstable();
        assert_eq!(all, (0..FRAMES as u64).collect::<Vec<_>>());

        // The receive direction reads the other side of each pipe, which
        // this test never wrote; the drains dropping their ends on EOF is
        // what ends its readers.
        drop(dest_r);
        timeout(Duration::from_secs(5), group)
            .await
            .expect("group task did not finish")
            .unwrap();
    }

    #[tokio::test]
    async fn a_truncated_frame_breaks_the_group() {
        // A stripe that ends mid-frame is not a clean half-close: the
        // receive direction must abandon the group and close the
        // destination instead of waiting for a sequence number that will
        // never arrive.
        let (mut w0, r0) = duplex(64 * 1024);
        let (w1, r1) = duplex(64 * 1024);
        let (src_w, src_r) = duplex(16);
        let (dest_w, mut dest_r) = duplex(64 * 1024);
        drop(src_w);

        let group = spawn_group(src_r, dest_w, vec![r0, r1], None);

        w0.write_all(&frame_bytes(0, b"first")).await.unwrap();
        let mut truncated = frame_bytes(1, b"second").to_vec();
        truncated.truncate(12); // header + 2 of 6 payload bytes
        w0.write_all(&truncated).await.unwrap();
        sleep(Duration::from_millis(50)).await;
        drop(w0);
        drop(w1);

        let mut got = Vec::new();
        timeout(Duration::from_secs(5), dest_r.read_to_end(&mut got))
            .await
            .expect("destination was not closed when the group broke")
            .unwrap();
        assert_eq!(got, b"first"); // the in-order frame before the break
        timeout(Duration::from_secs(5), group)
            .await
            .expect("group task did not finish")
            .unwrap();
    }

    #[tokio::test]
    async fn duplicated_frames_are_dropped() {
        // A frame that was already delivered (seq below the next
        // expected) must not be written twice.
        let (mut w0, r0) = duplex(64 * 1024);
        let (w1, r1) = duplex(64 * 1024);
        let (src_w, src_r) = duplex(16);
        let (dest_w, mut dest_r) = duplex(64 * 1024);
        drop(src_w);

        let group = spawn_group(src_r, dest_w, vec![r0, r1], None);
        w0.write_all(&frame_bytes(0, b"ab")).await.unwrap();
        w0.write_all(&frame_bytes(1, b"cd")).await.unwrap();
        w0.write_all(&frame_bytes(0, b"ab")).await.unwrap(); // stale duplicate
        sleep(Duration::from_millis(50)).await;
        drop(w0);
        drop(w1);

        let mut got = Vec::new();
        timeout(Duration::from_secs(5), dest_r.read_to_end(&mut got))
            .await
            .expect("receive direction did not finish")
            .unwrap();
        assert_eq!(got, b"abcd");
        timeout(Duration::from_secs(5), group)
            .await
            .expect("group task did not finish")
            .unwrap();
    }

    #[test]
    fn registry_completes_a_group_and_validates_stripes() {
        let mut parked = (0..4).map(|_| duplex(16).0).collect::<Vec<_>>();
        let groups = StripeGroups::new();

        let opts = crate::transport::SocketOpts::none();
        for (i, ch) in parked.drain(..3).enumerate() {
            let done = groups
                .register(7, u8::try_from(i).unwrap(), 4, ch, "127.0.0.1:9", opts)
                .unwrap();
            assert!(done.is_none(), "group completed before its last stripe");
        }
        let last = parked.pop().unwrap();
        let done = groups.register(7, 3, 4, last, "127.0.0.1:9", opts).unwrap();
        assert_eq!(done.unwrap().streams.len(), 4);

        // A stripe whose index is out of range is a wire error.
        let ch = duplex(16).0;
        assert!(groups.register(8, 4, 4, ch, "127.0.0.1:9", opts).is_err());

        // A second stripe with an index already parked is a wire error.
        let ch = duplex(16).0;
        groups.register(9, 1, 2, ch, "127.0.0.1:9", opts).unwrap();
        let ch = duplex(16).0;
        assert!(groups.register(9, 1, 2, ch, "127.0.0.1:9", opts).is_err());

        // A stripe whose count contradicts the parked ones is a wire error.
        let ch = duplex(16).0;
        groups.register(10, 0, 4, ch, "127.0.0.1:9", opts).unwrap();
        let ch = duplex(16).0;
        assert!(groups.register(10, 1, 3, ch, "127.0.0.1:9", opts).is_err());
    }

    /// A writer that refuses every poll until it is opened, then accepts
    /// everything: a path that is congested for a while and then moves.
    struct GatedWriter {
        open: std::sync::Arc<std::sync::atomic::AtomicBool>,
        written: Vec<u8>,
    }

    impl tokio::io::AsyncWrite for GatedWriter {
        fn poll_write(
            mut self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
            buf: &[u8],
        ) -> std::task::Poll<std::io::Result<usize>> {
            if self.open.load(std::sync::atomic::Ordering::Relaxed) {
                self.written.extend_from_slice(buf);
                std::task::Poll::Ready(Ok(buf.len()))
            } else {
                std::task::Poll::Pending
            }
        }

        fn poll_flush(
            self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            std::task::Poll::Ready(Ok(()))
        }

        fn poll_shutdown(
            self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            std::task::Poll::Ready(Ok(()))
        }
    }

    /// **A move frees the source half while the receive direction still owes the
    /// destination a write.**
    ///
    /// This is the ordering a request/response service needs, and the one that was
    /// missing: a destination whose peer reads only what it has already answered
    /// cannot take the rest of a frame until someone reads this group's source, so
    /// a mover that waited for both halves at once waited for ever — and the
    /// visitor was truncated when the re-pair gave up and opened a second backend
    /// connection (`HANDOFF-archive.md` §4.558). The source half must come back the moment
    /// its direction ends; the destination only once its own write has completed.
    #[tokio::test]
    async fn a_move_frees_the_source_before_the_destination_has_drained() {
        let (src_w, src_r) = tokio::io::duplex(4096);
        // Small enough that no delivered frame fits: the receive direction stays
        // parked inside `write_all` for as long as nobody reads the far end.
        let (dest_w, mut dest_r) = tokio::io::duplex(64);
        let (channel, mut peer) = tokio::io::duplex(1 << 16);
        let (task, mut control) = spawn_managed(src_r, dest_w, vec![channel], None, Some(12));
        control
            .hand_back
            .store(true, std::sync::atomic::Ordering::Release);

        // One frame arrives and the receive direction starts writing it into a
        // destination with no room for it.
        peer.write_all(&frame_bytes(0, &[9u8; 4096]))
            .await
            .expect("frame");

        // The source ends: the send direction is over, the destination's write is not.
        drop(src_w);
        let src = tokio::time::timeout(std::time::Duration::from_secs(1), control.src_back)
            .await
            .expect("the source half was held until the destination drained")
            .expect("the group handed its source half back");
        assert!(
            tokio::time::timeout(
                std::time::Duration::from_millis(200),
                &mut control.dest_back
            )
            .await
            .is_err(),
            "the destination half came back while its write was still parked"
        );

        // Reading the destination is what lets the parked write finish; the peer's
        // close then ends the receive direction.
        let mut got = vec![0u8; 4096];
        tokio::time::timeout(
            std::time::Duration::from_secs(5),
            dest_r.read_exact(&mut got),
        )
        .await
        .expect("the parked write never finished")
        .expect("destination read");
        assert_eq!(got, vec![9u8; 4096]);
        drop(peer);
        drop(src);
        task.abort();
    }

    /// **A group that ends delivers what its readers had already read.**
    ///
    /// The frames a stripe reader has handed over sit in the reorder channel until
    /// the receive direction writes them; closing the peers does not empty that
    /// channel, and `rx.is_closed()` turning true is the readers being *gone*, not
    /// the queue being *drained*. Ending on the former drops whatever was still
    /// queued — measured in CI as the last 65 536 bytes of a backed-up uplink
    /// (`HANDOFF-archive.md` §4.559), with every reader ending at a frame boundary and no
    /// gap, which is what made it look like a carrier fault.
    #[tokio::test]
    async fn a_group_that_ends_delivers_the_frames_its_readers_already_read() {
        let (_src_w, src_r) = tokio::io::duplex(4096);
        // No room for one frame: the first write parks, so the frames behind it stay
        // in the channel — which is the state a move finds a backed-up group in.
        let (dest_w, mut dest_r) = tokio::io::duplex(64);
        let (channel, mut peer) = tokio::io::duplex(1 << 16);
        let (task, control) = spawn_managed(src_r, dest_w, vec![channel], None, Some(13));
        control
            .hand_back
            .store(true, std::sync::atomic::Ordering::Release);
        for seq in 0u64..3 {
            peer.write_all(&frame_bytes(seq, &[7u8; 4096]))
                .await
                .expect("frame");
        }
        // Let the first frame's write commit and park, then end the peer's side and
        // stop the group: the readers are gone while two frames are still queued.
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        drop(peer);
        control.stop.send(true).expect("stop sent");

        let mut got = vec![0u8; 3 * 4096];
        tokio::time::timeout(
            std::time::Duration::from_secs(5),
            dest_r.read_exact(&mut got),
        )
        .await
        .expect("the group ended without delivering the frames its readers had read")
        .expect("destination read");
        assert_eq!(
            got,
            vec![7u8; 3 * 4096],
            "a frame its readers had already read was dropped"
        );
        task.abort();
    }

    /// **A group that is told to stop hands its socket back, and it has not lost a
    /// byte.**
    ///
    /// This is the invariant a carrier move rests on: the caller stops the group,
    /// takes the same visitor connection back, and pairs it again over the other
    /// carrier. If the stop could truncate a frame, or the halves could come back
    /// with frames still parked in the reorder buffer, the move would corrupt the
    /// visitor's stream — which is why this is a test and not a comment.
    #[tokio::test]
    async fn a_stopped_group_hands_its_socket_back_with_nothing_in_flight() {
        let (mut src_w, src_r) = tokio::io::duplex(4096);
        let (dest_w, mut dest_r) = tokio::io::duplex(4096);
        let (channel, mut peer) = tokio::io::duplex(4096);
        let (task, control) = spawn_managed(src_r, dest_w, vec![channel], None, Some(7));

        // One frame in each direction: the send loop frames whatever the source
        // gives it, and the receive loop delivers whatever the peer sends.
        src_w.write_all(b"hello").await.expect("source write");
        let mut header = [0u8; STRIPE_HEADER_LEN];
        peer.read_exact(&mut header).await.expect("frame header");
        let seq = u64::from_be_bytes(header[..8].try_into().expect("seq"));
        let len = usize::from(u16::from_be_bytes(header[8..10].try_into().expect("len")));
        let mut payload = vec![0u8; len];
        peer.read_exact(&mut payload).await.expect("frame payload");
        assert_eq!((seq, payload.as_slice()), (0, b"hello".as_slice()));

        let back = frame_bytes(0, b"reply");
        peer.write_all(&back).await.expect("reply");
        let mut echoed = [0u8; 5];
        dest_r
            .read_exact(&mut echoed)
            .await
            .expect("reply delivered");
        assert_eq!(&echoed, b"reply");

        // **Stop, and close the peer.** The receive direction now ends when its peer
        // closes the channels — the two directions' sequence spaces are independent,
        // so only the peer's close says it has nothing left in flight.
        control
            .hand_back
            .store(true, std::sync::atomic::Ordering::Release);
        control.stop.send(true).expect("stop sent");
        drop(peer);
        let src = tokio::time::timeout(std::time::Duration::from_secs(5), control.src_back)
            .await
            .expect("the group stopped inside the budget")
            .expect("the group handed its source half back");
        let dest = tokio::time::timeout(std::time::Duration::from_secs(5), control.dest_back)
            .await
            .expect("the group drained inside the budget")
            .expect("the group handed its destination half back");
        drop(src);
        drop(dest);
        task.await.expect("the supervisor ended");
    }

    /// **The peer closing first is the consent a carrier move waits for.**
    ///
    /// A consented move reverses the order: the peer stops its own direction
    /// first, so this end's receive direction ends before the caller has been
    /// told to stop. Two things have to hold for that to be a move rather than a
    /// truncation — the caller is told (`peer_done`), and the socket comes back
    /// (`hand_back`) even though `stop` was never sent.
    #[tokio::test]
    async fn a_peer_that_closes_first_reports_consent_and_keeps_the_socket() {
        let (src_w, src_r) = tokio::io::duplex(4096);
        let (dest_w, mut dest_r) = tokio::io::duplex(4096);
        let (channel, mut peer) = tokio::io::duplex(4096);
        let (task, control) = spawn_managed(src_r, dest_w, vec![channel], None, Some(8));
        control
            .hand_back
            .store(true, std::sync::atomic::Ordering::Release);

        // The peer says one thing and then closes its side.
        peer.write_all(&frame_bytes(0, b"reply"))
            .await
            .expect("reply");
        let mut echoed = [0u8; 5];
        dest_r
            .read_exact(&mut echoed)
            .await
            .expect("reply delivered");
        assert_eq!(&echoed, b"reply");
        drop(peer);

        tokio::time::timeout(std::time::Duration::from_secs(5), control.peer_done)
            .await
            .expect("the peer's close was not reported")
            .expect("the consent sender was dropped");

        // The source then ends, and the group ends on its own: no stop was ever
        // sent, and the socket still comes back.
        drop(src_w);
        let src = tokio::time::timeout(std::time::Duration::from_secs(5), control.src_back)
            .await
            .expect("the group ended inside the budget")
            .expect("the group handed its source half back");
        let dest = tokio::time::timeout(std::time::Duration::from_secs(5), control.dest_back)
            .await
            .expect("the group drained inside the budget")
            .expect("the group handed its destination half back");
        drop(src);
        drop(dest);
        task.await.expect("the supervisor ended");
    }

    /// **What a connection carried is both directions, not one.**
    ///
    /// The move's trigger reads `Frames::moved`. Reading only the receive
    /// direction made it blind to every workload whose bytes arrive on the send
    /// one — measured on the bench's `cost` stage, where 2 569 managed groups
    /// crossed a megabyte and the trigger saw none of it (0 offers, 0 moves).
    #[tokio::test]
    async fn the_move_trigger_counts_both_directions() {
        let (mut src_w, src_r) = tokio::io::duplex(1 << 16);
        let (dest_w, _dest_r) = tokio::io::duplex(1 << 16);
        let (channel, mut peer) = tokio::io::duplex(1 << 16);
        let (task, control) = spawn_managed(src_r, dest_w, vec![channel], None, Some(11));

        // Only the source produces: nothing is ever delivered to the destination.
        src_w
            .write_all(&vec![7u8; 65_536])
            .await
            .expect("source write");
        let mut header = [0u8; STRIPE_HEADER_LEN];
        peer.read_exact(&mut header).await.expect("frame header");
        let len = usize::from(u16::from_be_bytes(header[8..10].try_into().expect("len")));
        let mut payload = vec![0u8; len];
        peer.read_exact(&mut payload).await.expect("frame payload");
        assert!(
            control.frames.moved() >= u64::try_from(STRIPE_CHUNK_SIZE).unwrap(),
            "the trigger did not count the bytes the send direction carried: {}",
            control.frames.moved()
        );
        let _ = &mut peer;
        task.abort();
    }

    /// **The move ships on, and `=0` is the switch.** One round of this branch shipped
    /// it opt-in after an unreproducible truncation in the suite; five runs with the
    /// move on did not reproduce it and the logs pointed at the suite's fixed-port
    /// reuse instead. This pins the contract that made it shippable: on unless the
    /// environment says otherwise.
    #[test]
    fn the_drain_point_move_ships_on() {
        assert!(migration_enabled_for(None), "unset must leave the move on");
        assert!(migration_enabled_for(Some("1")));
        assert!(migration_enabled_for(Some(" 1 ")));
        assert!(!migration_enabled_for(Some("0")), "`=0` is the switch");
        assert!(!migration_enabled_for(Some(" 0 ")));
    }

    /// **A drain that cannot empty is not a move.**
    ///
    /// The caller waits for the destination half, and what hands it over is a receive
    /// direction its peer's close ends. A peer that keeps its channels open after the
    /// stop never delivers it, so the move is abandoned and the visitor stays where it
    /// is. This is the safe direction: a move that *reported* success without the bytes
    /// would re-pair a truncated visitor.
    #[tokio::test]
    async fn a_drain_that_cannot_empty_hands_back_nothing() {
        let (_src_w, src_r) = tokio::io::duplex(4096);
        let (dest_w, _dest_r) = tokio::io::duplex(4096);
        let (channel, _peer) = tokio::io::duplex(4096);
        let (task, control) = spawn_managed(src_r, dest_w, vec![channel], None, Some(10));
        control
            .hand_back
            .store(true, std::sync::atomic::Ordering::Release);
        control.stop.send(true).expect("stop sent");

        // The peer never closes its side, so the receive direction cannot end and
        // the destination cannot come back.
        let dest =
            tokio::time::timeout(std::time::Duration::from_millis(300), control.dest_back).await;
        assert!(
            dest.is_err(),
            "a group that could not drain handed its halves back"
        );
        // The source half, by contrast, is already back: the stop ended that
        // direction, and the mover is entitled to it before the drain finishes.
        assert!(
            tokio::time::timeout(std::time::Duration::from_secs(1), control.src_back)
                .await
                .is_ok_and(|half| half.is_ok()),
            "the source half is still held after its direction ended"
        );
        task.abort();
    }

    /// **Losing a channel during the drain hands back nothing.**
    ///
    /// A truncated visitor on another carrier is worse than the carrier it was
    /// already on, so a group whose receive direction broke must not offer its
    /// socket for a re-pair.
    #[tokio::test]
    async fn a_channel_lost_mid_drain_hands_back_nothing() {
        let (_src_w, src_r) = tokio::io::duplex(4096);
        let (dest_w, _dest_r) = tokio::io::duplex(4096);
        let (channel, mut peer) = tokio::io::duplex(4096);
        let (task, control) = spawn_managed(src_r, dest_w, vec![channel], None, Some(9));
        control
            .hand_back
            .store(true, std::sync::atomic::Ordering::Release);

        // A frame header promising 32 bytes, three of them, and then the channel
        // dies: the reader's early EOF is the frame the move would have lost.
        peer.write_all(&[0, 0, 0, 0, 0, 0, 0, 0, 0, 32, 1, 2, 3])
            .await
            .expect("partial frame");
        drop(peer);

        let dest = tokio::time::timeout(std::time::Duration::from_secs(5), control.dest_back).await;
        assert!(
            matches!(dest, Ok(Err(_))),
            "a broken drain handed its socket back"
        );
        // And the source half is not a socket to continue on either: the direction
        // that would have freed it was aborted with the break.
        let src = tokio::time::timeout(std::time::Duration::from_secs(5), control.src_back).await;
        assert!(
            matches!(src, Ok(Err(_))),
            "a broken group handed its source half back"
        );
        task.await.expect("the supervisor ended");
    }

    /// The width a visitor gets is decided at pairing and never adapts, however
    /// long its group stalls.
    ///
    /// This is a guard on a *removal*: the plan used to grow one stripe per
    /// stalled group, and nothing read the value it grew (`HANDOFF-archive.md` §4.529).
    /// A future adaptive width would have to move frames between channels, which
    /// reorders them — so if someone wires growth back in, this test fails and
    /// the reordering question has to be answered first.
    #[test]
    fn the_width_never_adapts_to_a_stalled_group() {
        let open = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let plan = std::sync::Arc::new(StripePlan::new(1));
        let mut sender = StripeSender::new(
            vec![GatedWriter {
                open: std::sync::Arc::clone(&open),
                written: Vec::new(),
            }],
            Some(std::sync::Arc::clone(&plan)),
        );
        let waker = noop_waker();
        let mut cx = std::task::Context::from_waker(&waker);
        let mut fut = std::pin::pin!(sender.send_owned(frame_bytes(0, b"hi")));
        assert!(
            fut.as_mut().poll(&mut cx).is_pending(),
            "the gated stripe accepted a frame"
        );
        std::thread::sleep(STRIPE_BACKPRESSURE + Duration::from_millis(50));
        open.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(
            fut.as_mut().poll(&mut cx).is_ready(),
            "the frame did not finish after the path opened"
        );
        assert_eq!(
            plan.target(),
            1,
            "a parked group changed the width: growth was removed on purpose"
        );
    }

    #[tokio::test]
    async fn releasing_a_group_drops_its_parked_stripes() {
        let (mut peer, parked) = duplex(16);
        let groups = StripeGroups::new();
        let opts = crate::transport::SocketOpts::none();
        let done = groups
            .register(3, 0, 2, parked, "127.0.0.1:9", opts)
            .unwrap();
        assert!(
            done.is_none(),
            "the group completed before its second stripe"
        );
        assert!(groups.release(3), "a parked group released nothing");
        let mut buf = [0u8; 1];
        let n = timeout(Duration::from_secs(1), peer.read(&mut buf))
            .await
            .expect("the parked stripe stayed open")
            .unwrap();
        assert_eq!(n, 0, "the parked stripe was not closed");
        assert!(
            !groups.release(3),
            "an already released group was reported as parked"
        );
    }

    #[tokio::test]
    async fn a_stripe_that_arrives_after_its_release_is_dropped() {
        let groups = StripeGroups::new();
        let opts = crate::transport::SocketOpts::none();
        assert!(!groups.release(11), "nothing was parked yet");
        let (mut peer, late) = duplex(16);
        let done = groups
            .register(11, 1, 2, late, "127.0.0.1:9", opts)
            .unwrap();
        assert!(done.is_none(), "a released group completed");
        let mut buf = [0u8; 1];
        let n = timeout(Duration::from_secs(1), peer.read(&mut buf))
            .await
            .expect("the late stripe stayed open")
            .unwrap();
        assert_eq!(n, 0, "the late stripe was parked instead of dropped");
    }

    /// One stripe wrapper that records its own drop.
    struct DropFlag {
        inner: tokio::io::DuplexStream,
        dropped: std::sync::Arc<std::sync::atomic::AtomicBool>,
    }

    impl Drop for DropFlag {
        fn drop(&mut self) {
            self.dropped
                .store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }

    impl tokio::io::AsyncRead for DropFlag {
        fn poll_read(
            mut self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
            buf: &mut tokio::io::ReadBuf<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            std::pin::Pin::new(&mut self.inner).poll_read(cx, buf)
        }
    }

    impl tokio::io::AsyncWrite for DropFlag {
        fn poll_write(
            mut self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
            buf: &[u8],
        ) -> std::task::Poll<std::io::Result<usize>> {
            std::pin::Pin::new(&mut self.inner).poll_write(cx, buf)
        }

        fn poll_flush(
            mut self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            std::pin::Pin::new(&mut self.inner).poll_flush(cx)
        }

        fn poll_shutdown(
            mut self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            std::pin::Pin::new(&mut self.inner).poll_shutdown(cx)
        }
    }

    /// A destination that fails every write: it ends the receive direction
    /// with an error, which aborts the send direction.
    struct FailingWriter;

    impl tokio::io::AsyncWrite for FailingWriter {
        fn poll_write(
            self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
            _buf: &[u8],
        ) -> std::task::Poll<std::io::Result<usize>> {
            std::task::Poll::Ready(Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "the destination refused the frame",
            )))
        }

        fn poll_flush(
            self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            std::task::Poll::Ready(Ok(()))
        }

        fn poll_shutdown(
            self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            std::task::Poll::Ready(Ok(()))
        }
    }

    #[tokio::test]
    async fn an_aborted_group_drops_every_stripe() {
        // The regression: a group that ends by aborting a direction used to
        // leave its readers parked on the stripes, so neither stripe was ever
        // dropped — and on a real group that means its pool slots never come
        // back. The source stays open, so only the abort can end the send
        // direction; the destination fails, so the receive direction errors.
        let (mut w0, r0) = duplex(16 * 1024);
        let (_w1, r1) = duplex(16 * 1024);
        let dropped0 = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let dropped1 = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (_src_w, src_r) = duplex(16);
        let group = spawn_group(
            src_r,
            FailingWriter,
            vec![
                DropFlag {
                    inner: r0,
                    dropped: std::sync::Arc::clone(&dropped0),
                },
                DropFlag {
                    inner: r1,
                    dropped: std::sync::Arc::clone(&dropped1),
                },
            ],
            None,
        );
        w0.write_all(&frame_bytes(0, b"x")).await.unwrap();
        timeout(Duration::from_secs(5), group)
            .await
            .expect("the group did not end after the destination failed")
            .unwrap();
        for _ in 0..50 {
            if dropped0.load(std::sync::atomic::Ordering::Relaxed)
                && dropped1.load(std::sync::atomic::Ordering::Relaxed)
            {
                break;
            }
            sleep(Duration::from_millis(20)).await;
        }
        assert!(
            dropped0.load(std::sync::atomic::Ordering::Relaxed),
            "stripe 0 survived the group"
        );
        assert!(
            dropped1.load(std::sync::atomic::Ordering::Relaxed),
            "stripe 1 survived the group"
        );
    }

    /// The bulk-class threshold is event-driven: waiting for it costs no timer,
    /// and crossing it wakes the waiter exactly once.
    #[tokio::test]
    async fn a_bulk_threshold_wakes_its_waiter() {
        let frames = std::sync::Arc::new(Frames::default());
        let waiter = {
            let frames = std::sync::Arc::clone(&frames);
            tokio::spawn(async move { frames.wait_for_bytes(1024).await })
        };
        // Below the threshold the waiter stays parked.
        frames.note_carried(1023);
        tokio::task::yield_now().await;
        assert!(!waiter.is_finished(), "the waiter woke below its threshold");
        frames.note_carried(1);
        timeout(Duration::from_secs(1), waiter)
            .await
            .expect("crossing the threshold must wake the waiter")
            .expect("the waiter task must not panic");
    }

    #[tokio::test]
    async fn a_threshold_already_crossed_returns_without_waiting() {
        let frames = Frames::default();
        frames.note_carried(2048);
        timeout(Duration::from_secs(1), frames.wait_for_bytes(1024))
            .await
            .expect("an already-crossed threshold must return at once");
    }
}
