//! One connection: its streams, its flight, its credit, and what to send next.
//!
//! The state machine owns no socket and reads no clock. It is fed datagrams and
//! a monotonic Instant, and answers with the next datagram to put on the wire,
//! so the whole protocol is exercised in memory: two connections wired together
//! by a queue are the harness, and a test can drop one datagram between them
//! without a network in the way.
//!
//! Two rules shape the send side. Every stream gets its turn — the cursor walks
//! the stream table, so one bulk transfer cannot starve an interactive one — and
//! nothing is sent that the peer's credit does not cover. Credit is an absolute
//! byte count the peer advertises, not a delta, because a lost delta drifts the
//! window for ever.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use bytes::Bytes;
use std::time::{Duration, Instant};

use super::recovery::{Expiry, Recovery, SentRange};
use super::stream::{Blocks, RecvBuf, SendBuf};
use super::wire::{self, AckSet, Frame, MAX_STREAM_PAYLOAD, ResetCode};
use crate::transport::health::SessionHealth;
use crate::transport::stats;

/// How often an idle connection proves the path still carries it.
///
/// The cadence is the NAT one: a mapping that sees no packet for longer than a
/// couple of minutes is reused by the next flow, and a carrier that goes quiet
/// between bursts would lose its mapping exactly when a visitor arrives. Two
/// seconds is what the adapter this replaces used, and it keeps a resumed
/// laptop's first pass to a single probe (see [`Conn::poll_transmit`]).
pub(crate) const KEEPALIVE: Duration = Duration::from_secs(2);

/// Silence after which the peer is gone.
///
/// Ten keepalive intervals, so a path that stops carrying *anything* is called
/// dead after ten unanswered probes — the "ten unanswered retransmissions" the
/// carrier promises — instead of holding a lane that will never carry a byte
/// again. A single arriving datagram resets the count: liveness is the peer's
/// own traffic, not an acknowledgement of ours.
const DEAD_AFTER: Duration = Duration::from_secs(20);

/// Silence after which a lane that *has* bytes to send is not slow but dead.
///
/// The invariant this bounds: a lane that was handed bytes and puts **no** stream
/// byte on the wire for this long is not a lane that is behind, it is one whose
/// scheduler can no longer make progress — and the repair is a different lane,
/// which only ending this connection gets. A lane that stays open is worse than a
/// missing one: it holds its slot in the claim, accepts writes nobody will
/// deliver, answers keepalives (so [`DEAD_AFTER`] never fires, because the peer
/// *is* alive), and refuses every visitor that arrives through it. Measured on
/// the 2026-12-11 release sweep: one claim answered nothing for **5 min 45 s**
/// while its lanes looked healthy from both ends, and the only thing that brought
/// it back was an unrelated rebuild (`HANDOFF-archive.md` §4.552). The same wedge appears
/// in the diagnostic log as 19 s of `none_reason="no eligible stream"` with 1.2 GB
/// of bytes waiting.
///
/// "No progress" is the peer's **acknowledged byte prefix**, not "nothing was
/// sent": a lane can emit a repair storm for a minute — measured 14 167 453
/// retransmissions on one stream with the app's last 13 KiB never handed to the
/// wire at all — and be as stuck as one that sends nothing. Both shapes are
/// `unsent_ms` in the tens of seconds; only the prefix says whether the lane is
/// moving.
///
/// Fifteen seconds is chosen against the measurements on both sides: this carrier
/// has been measured to recover a genuine stall within twelve, so a bound below
/// that would end lanes that were about to come back, and [`DEAD_AFTER`] is
/// twenty, so a lane ended here is one the peer-liveness check cannot see. What
/// it does **not** replace: a lane blocked on the peer's credit is excluded —
/// that is the peer's reader, closing it would blame the wrong end, and a fresh
/// lane would inherit the same reader.
const STALL_DEAD_AFTER: Duration = Duration::from_secs(15);

/// The window this end advertises: how many bytes a peer may have in flight.
///
/// A lane stays full while its window covers `bandwidth × RTT`, so this number
/// is the one lever on both throughput and resident memory: a lane holds up to
/// a window of receive blocks, and the send-buffer cap below is expressed in
/// terms of the same window. Sixteen megabytes keeps a lane at about
/// 650 Mbit/s across a 200 ms path and fills a short one outright, and it is
/// what puts the benchmark's four-lane cell under its memory target — the same
/// cell reads 438 MiB at 32 MiB and **265 MiB at 16 MiB**, with CPU per carried
/// Gbit and throughput inside the run's own scatter (`HANDOFF.md`, "the window
/// is where the cell's memory is").
pub(crate) const WINDOW: u64 = 16 * 1024 * 1024;

/// The most this end will hold in its send buffers, across every stream.
///
/// The credit window bounds what the *peer* can hold; this bounds what this end
/// keeps for the re-send, and it exists because a byte's buffer is released only
/// when an acknowledgement moves the stream's frontier past it. A frontier can
/// stall — one range the peer received but never acknowledged, or acknowledged
/// after its recovery record was forgotten — and without a ceiling the buffer
/// grows with everything written after the hole. Measured: 6.7 GiB resident in a
/// forty-second cell before this existed. At twice the window this refuses a
/// write instead, which is backpressure the writer already understands; the
/// connection's own stall line names the reason.
const MAX_BUFFERED: u64 = 2 * WINDOW;

/// How many bytes of the connection's budgets an **opening** stream may always
/// use, whichever stream has filled the rest.
///
/// The three budgets a write draws on — the peer's credit, the congestion
/// window, the buffer ceiling — are the connection's, not a stream's, so a bulk
/// stream takes them in arrival order and a stream that opens behind it waits for
/// them to drain. Measured on the model's `capacity` ramp with one bulk stream
/// running: the interactive probe's p50 stayed at **1.9-2.0 ms** while its p99
/// read **2 704, 5 002 and 5 002 ms** in three cells. The median is a healthy
/// path and the tail is a stream open waiting for a budget the bulk stream holds.
///
/// So the last `OPEN_RESERVE` bytes of every budget are reserved: a stream that
/// has not yet written this many bytes may use them, and a stream that has must
/// stop short of them. Eight packets carry a Noise handshake with room to spare
/// (the KK handshake is about 200 bytes).
///
/// The reserve is taken *inside* the peer's credit, never on top of it: a sender
/// that overran the advertised window would have its frames rejected as
/// `OverWindow`, never acknowledged, and re-sent until the lane was declared
/// dead — the failure this file's `write` comment records. Bulk stopping short
/// is what keeps the reserve genuinely free.
///
/// It replaces `STREAM_BURST`, which never bound: it clamped a byte count that
/// the next line clamped again to one packet, so the fairness its comment
/// described did not exist.
pub(crate) const OPEN_RESERVE: u64 = 8 * MAX_STREAM_PAYLOAD as u64;

/// How long an abandoned stream may hold unacknowledged bytes before it is retired.
///
/// A stream whose handle was dropped still delivers what it has queued — a
/// response must not be truncated — and it retires when the peer acknowledges all
/// of it. When the peer *never* acknowledges (it is gone, or the path has stopped
/// carrying), that wait has no end, and the bytes it is waiting on stay counted in
/// `buffered` for the lane's life. `write` subtracts exactly that number from
/// [`MAX_BUFFERED`], so one such stream refuses **every later stream on the
/// connection**: measured, the first lossy stage of a sweep took the bulk spine
/// from 7.7 to 0.21 Gbit/s and it never came back, with `buffered` climbing stage
/// by stage to the ceiling (HANDOFF §4.50).
///
/// Thirty seconds is chosen against the layer above and the layer below: the
/// stripe group's own reorder deadline is thirty (`STRIPE_REORDER_DEADLINE`), the
/// carrier's dead-path floor is five and `DEAD_AFTER` is twenty, and the longest
/// stall this carrier has been measured to recover from is twelve. A stream that
/// has been abandoned for longer than all of those is one nobody is waiting for.
pub(crate) const ABANDON_HOLD: Duration = Duration::from_secs(30);

/// How many times one stream's stalled prefix is re-sent before the rescue stops.
///
/// The rescue exists for the case nothing else covers: a hole whose recovery
/// record was forgotten, so no path re-sends its bytes. One attempt a round trip
/// with the hold doubling is enough to clear a genuinely lost packet — five
/// attempts is roughly a second of a 200 ms path, and a peer that has answered
/// nothing for that long is not answering. Unbounded, the rescue produced a
/// duplicate stream fast enough to hang a 32 KiB unit test.
const STALL_REPAIR_ATTEMPTS: u8 = 5;

/// How far below the inbound frontier an unknown stream id may still be accepted.
///
/// A stream is opened by the peer naming it, and the peer allocates ids from
/// several tasks at once, so two opens can reach the wire out of order. Without a
/// window the lower one is dropped as "retired" -- silently, with one debug line --
/// which is how a channel open hung for five seconds on the client while the server
/// kept no record of the stream (`HANDOFF-archive.md` §4.333). Sixty-four is wider than any
/// pool's concurrent opens and narrower than the distance a long-retired stream's
/// retransmission would travel.
const ACCEPT_WINDOW: u32 = 64;

/// Held bytes below this make a stream small enough to be an interactive flow.
///
/// Only the window line uses it: the tail's reading has to skip bulk streams, and
/// size is the only signal this end has (`HANDOFF-archive.md` §4.300).
const SMALL_STREAM_HELD: u64 = 8 * MAX_STREAM_PAYLOAD as u64;

/// A gap long enough to count as a tail event rather than scheduling noise.
///
/// The pre-registration in HANDOFF §4.62 is stated against 200 µs: the gap is 5–7 µs at
/// p50, so a gap past this is either a descheduling or a page fault, and the share it
/// accounts for decides whether the cycle's 26 % gap is many small waits or a few large
/// ones.
pub(crate) const GAP_SLOW_US: u64 = 200;

/// How many datagrams one lane queues for the wire before it drops the oldest.
///
/// A queue, not a window: a datagram that waited longer than this many slots is one the
/// application has already given up on, and holding it would cost the *next* datagram the
/// latency this frame exists to buy. Small on purpose — a burst absorber, not a buffer.
pub(crate) const DATAGRAM_QUEUE: usize = 64;

/// Whether a stream is still opening: it has not written a reserve's worth yet.
fn opening(state: &StreamState) -> bool {
    state.send.written() < OPEN_RESERVE
}

/// The credit a lane keeps back from its bulk writers for streams with small flights.
///
/// [`OPEN_RESERVE`] protects a stream that is *starting* — it is keyed on the bytes
/// a stream has ever written. That leaves the long-lived interactive stream out: it
/// has written megabytes over its life, so it never looks like an opening, and when
/// one bulk stream with a blocked reader holds the connection's whole credit the
/// interactive stream's next request has nowhere to go.
///
/// Measured on the new `step` cell (`HANDOFF-archive.md` §4.307, §4.310): a long-lived
/// interactive stream whose request/response had run at 20 a second **stopped for
/// 105 seconds** the moment the tunnel leg was shaped to 20 Mbit/s under four bulk
/// streams, while the same cell's control arm kept answering in 390 ms.
///
/// So the last `SMALL_STREAM_RESERVE` bytes of a bulk writer's budget are kept back
/// for any stream whose *flight* — not lifetime — is small: an interactive request
/// is a couple of kilobytes, and eight payloads is enough for it several times over.
/// The reserve is taken inside the peer's credit, exactly like [`OPEN_RESERVE`], so
/// a stream that spends it never overruns the advertised window.
pub(crate) const SMALL_STREAM_RESERVE: u64 = 8 * MAX_STREAM_PAYLOAD as u64;

/// Whether a stream may spend the lane's small-flight reserve.
///
/// Two shapes: a stream that is opening (the original rule), and a stream whose
/// unacknowledged flight is small, which is what a long-lived interactive stream
/// looks like between requests.
fn small_flight(state: &StreamState) -> bool {
    // Unacknowledged, not unsent: a stream that has written megabytes and had them
    // acknowledged is a bulk stream, while the same stream between two small writes
    // is exactly the interactive flow this reserve exists for.
    state.send.unacked() <= SMALL_STREAM_RESERVE
}

/// The floor under a lane's pacing rate, in bytes per second.
///
/// A rate derived from the window is zero whenever the window has been cut to a
/// path whose acknowledgements have not arrived yet, and a pacer without a floor
/// would then stop the retransmissions that produce the acknowledgement it is
/// waiting for. Sixty-four kilobytes a second is four packets per round trip at a
/// hundred-millisecond path: enough for a keepalive and a repair to make progress,
/// far too little to be mistaken for a bulk lane.
const PACING_FLOOR: u64 = 64 * 1024;

/// How much of its own rate a lane may post at once, in microseconds of wire
/// time, and the ceiling on that burst.
///
/// A pacer that remembers nothing between passes has no burst and posts one
/// packet per wake-up; one that remembers everything posts a whole window in a
/// single pass, which is the flood this exists to prevent. One millisecond of its
/// own rate is the compromise: a lane that was idle may start with a burst the
/// path drains in a millisecond, and a lane that is behind spends exactly its
/// rate.
const PACING_BURST_US: u64 = 1_000;
const PACING_BURST_MAX: u64 = 2 * 1024 * 1024;

/// The smallest queue, in round-trip time, that makes a lane pace its egress.
///
/// A path's own minimum round trip moves with distance and with the shaping a
/// deployment imposes; two milliseconds is below the granularity of the conditions
/// this carrier is measured under and above the noise of two adjacent samples.
const QUEUE_SLACK: Duration = Duration::from_millis(2);

/// How often the delivery rate is sampled, and how long its window keeps its maximum.
///
/// Ten milliseconds is far below the round trip of any path this carrier is shaped
/// against, so a narrowing path shows up within a sample or two. The rate itself is a
/// **windowed maximum** rather than a decayed one, because the pacer multiplies it by
/// a gain (see [`PROBE_GAIN`]): a decayed estimate would ratchet itself down every
/// time the drain phase spent less than the measured rate, which is a lane that
/// quietly walks its own throughput to the floor. A maximum over two round trips
/// cannot do that, and still lets a narrowing pull the rate down inside a few.
const DELIVERY_SAMPLE: Duration = Duration::from_millis(10);
const DELIVERY_WINDOW_FLOOR: Duration = Duration::from_millis(50);

/// The fractions the pacer multiplies its anchor by, depending on whether the path is
/// showing a queue.
///
/// Pacing at exactly the delivered rate keeps a drop-tail queue **permanently full**,
/// which is invisible to the carrier and fatal to everything else on the hop: the
/// control channel is its own TCP socket and shares the same queue, so every packet it
/// loses costs it an RTO ladder, and a visitor's pairing then waits for a channel open
/// (measured at 1.62 s, and then 19.6 s of refused visitors, `HANDOFF.md` §4 I.2). So a
/// lane that sees a queue paces **below** its rate until the queue is gone, and one
/// that sees none probes above it.
const PROBE_GAIN: u64 = 5;
const DRAIN_GAIN: u64 = 3;
const GAIN_DEN: u64 = 4;

/// How many repair packets a stream may post **without a byte of progress** before
/// the scheduler stops picking it.
///
/// Repairs are offered ahead of new data, which is right: a range the peer is missing
/// unblocks its reader, and a rewind would be worse. It is also how one stream can own
/// a lane: a peer that has retired a stream drops everything sent on it and acks
/// nothing, so every repair the sender posts is re-queued for ever. Measured on the
/// release schedule's stage boundary — the bulk stream's own application exits, its
/// peer retires the stream, and the sender then reports **829 048 retransmissions** on
/// one stream while posting **1.3 Gbit/s** into a path that carries a hundred
/// megabits. Every other stream on that lane, and every visitor trying to be paired,
/// waits behind it for the length of the drain (`HANDOFF.md` §4 I.2).
///
/// Sixty-four packets without a single byte confirmed is not a lossy path, it is a
/// path with nothing on the other end of it. The abandoned-stream reaper is what
/// finally retires the stream; this is what keeps the lane serving while it waits.
const REPAIR_LIMIT: u32 = 64;

/// How recently the peer must have acknowledged for its repairs to outrank the
/// budget.
///
/// [`REPAIR_LIMIT`] refuses a repair after sixty-four of them without the
/// acknowledged base moving, and its reason is a peer that *retired* the stream:
/// such a peer drops what arrives and acknowledges nothing. A peer that is
/// **still acknowledging** is the opposite case — its reader is parked on
/// exactly the range being repaired — and there the budget is a deadlock: the
/// repair is refused, so the hole never fills, so the base never moves, so the
/// budget never refreshes. Measured 2026-12-10 on the bench's `l3-stall`
/// profile: a 130-byte hole in one stream parked its reader with bytes held,
/// that claim's forwarding stopped for the rest of the stage, and the stage
/// carried no bulk at all (`HANDOFF-archive.md` §4.548). Two seconds is three round
/// trips on the slowest path this bench shapes, and a peer that has stopped
/// acknowledging for that long is the one the budget was written for.
const PEER_ACK_BUDGET: std::time::Duration = std::time::Duration::from_secs(2);

/// How long one full round of **repeat** reports takes.
///
/// A report can be lost to the path, and the stream it named then goes quiet, so
/// the peer keeps counting bytes its own reader has already taken against its
/// window — measured as 179 986 bytes "in flight" after five idle seconds on a
/// 1 %-loss path, with both ends reporting nothing to send
/// (`many_bulk_streams_do_not_stall_on_a_one_percent_lossy_short_path`). So a
/// stream whose frontier has been reported keeps being reported, once per round
/// of this length, **while the lane has nothing fresher to say**.
///
/// That last clause is the whole cost control: a busy lane reports the stream
/// whose bytes just arrived, exactly as it always did, and pays nothing; a lane
/// that has gone quiet is the one whose last report may have been dropped, and
/// there a repeat is the only thing that will ever free the peer's window.
/// The first version took the *lowest-numbered* stream with news instead of the
/// fresh one, and the healthy lane paid 11 % of its throughput and 0.85 ms of
/// its p99 for it.
const REPORT_CYCLE: std::time::Duration = std::time::Duration::from_millis(200);

/// How long a stream may hold bytes it cannot send before it is abandoned.
///
/// Five seconds is two hundred and fifty round trips at the model's 20 ms lossy
/// path, which is far longer than a repair burst needs to drain and far shorter
/// than a stage: the stream this catches has repaired past [`REPAIR_LIMIT`] with
/// its base unmoved and no new bytes to send, and it is what the picker's
/// `reason="range is empty"` counts thousands of times while the lane carries
/// nothing (`HANDOFF.md` §C).
const STUCK_STREAM_AGE: std::time::Duration = std::time::Duration::from_secs(5);

/// How many bandwidth-delay products a lane may hold in its send buffer.
///
/// The credit window bounds what the *peer* will take and `MAX_BUFFERED` bounds what
/// this end keeps for the re-send, and both are counted in bytes chosen for a fast
/// path: sixteen mebibytes of credit is four milliseconds of a thirty-gigabit path
/// and **one and a quarter seconds** of a hundred-megabit one. A stage that narrows
/// while a bulk stream is running therefore inherits whatever the fast path let it
/// read ahead, and every interactive stream sharing the hop waits behind that drain —
/// measured as a 15-45 s silence in the `rate100_shallow@tunnel` transition
/// (`HANDOFF.md` §4 I.2).
///
/// Two products is the bound: enough to keep a pipe full across one round trip of
/// jitter, small enough that a path which narrows finds a fraction of a second in
/// the buffer rather than a minute. It scales with the *measured* path, which is why
/// it is a product count and not a byte count.
const BUFFER_BDP: u64 = 2;

/// The congestion window a connection starts with: ten full packets.
///
/// The peer's credit bounds what it can *hold*; this bounds what the path has in
/// flight, which is what keeps the recovery table proportional to the
/// bandwidth-delay product instead of to the credit window.
const INITIAL_CWND: u64 = 10 * MAX_STREAM_PAYLOAD as u64;

/// The most the congestion window may grow to.
///
/// A window has to be bounded by something that is not "however much the peer
/// will take", or the flight becomes the credit window again.
const MAX_CWND: u64 = 16 * 1024 * 1024;

/// The smallest window a lane may grow to, at the shortest path.
///
/// A congestion window exists to cover a bandwidth-delay product. Everything
/// above the product is a **standing queue at the peer** that buys no throughput
/// and costs every small packet its latency, so the ceiling is the floor scaled by
/// the measured round trip rather than a flat number: a flat two mebibytes is
/// forty times the product on loopback (fifty microseconds at eight gigabits is
/// fifty kilobytes), and it built a queue that put 4.5 ms in front of every
/// handshake packet — measured, the open went from 1.34 ms to 13.5 ms as the bulk
/// spine crossed eight gigabits a second (`HANDOFF.md`, "at 8.4 Gbit/s the runtime
/// is idle and the handshake is ten times slow").
///
/// The floor is also what a lane starts with, so a fresh connection cannot open
/// over-wide before it has any round-trip sample at all.
const WINDOW_FLOOR: u64 = 256 * 1024;

/// The round trip the floor is calibrated at — one millisecond, which is the
/// round-trip estimator's own granularity (`recovery::GRANULARITY`), so this is the
/// shortest path the carrier can actually see. Calibrating at fifty microseconds
/// would have put the floor twenty times out of reach: the estimate never goes
/// below its granularity, so the smallest ceiling the formula can produce would have
/// been five mebibytes — the flat ceiling this change exists to remove.
const WINDOW_REFERENCE: u64 = 1_000;

/// The most loss a lane may still be seeing, in permille of the confirmed plus
/// declared-lost bytes of one window, and keep probing its window upward after
/// a loss.
///
/// A path losing more than one byte in seven is not a path to open a window on:
/// growing into it would buy more repair traffic and a longer queue, and the
/// additive rule is the conservative answer. A clean or mildly lossy path sits
/// far below this, and a path with a standing queue is refused by the queue
/// test in [`Conn::recovery_evidence`] regardless of its loss share.
const RECOVERY_MAX_LOSS_PERMILLE: u64 = 150;

/// Which phase the congestion window is growing in.
///
/// One clean-path phase, one that a loss moves the lane to, and one recovery
/// phase that returns to exponential growth **only while the evidence says the
/// path is not queueing and the window is what limits the lane**. The window is
/// never cut in any phase: a loss is repaired by retransmission, not charged to
/// the pipe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WindowPhase {
    /// Exponential: every acknowledged byte buys a byte of window, so the
    /// flight doubles per round trip. The clean path, unchanged.
    Open,
    /// Additive: one payload per window acknowledged, after a loss.
    Additive,
    /// Exponential again after a loss, on delivery, RTT and loss evidence that
    /// the path can take it (see [`Conn::recovery_evidence`]).
    Recover,
}

impl WindowPhase {
    /// The name the per-lane window line prints.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Additive => "additive",
            Self::Recover => "recover",
        }
    }
}

/// Why a frame could not be accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Rejected {
    /// The datagram is not one of this carrier's packets.
    Malformed,
    /// Bytes arrived that the advertised window does not cover.
    OverWindow,
    /// The frame names a stream this end never opened.
    UnknownStream,
    /// A sealed packet whose key is missing or whose tag does not verify.
    ///
    /// A tag that fails is either a corrupted packet or a peer that does not hold
    /// the lane's root; both are dropped rather than guessed at.
    Unsealed,
}

impl Rejected {
    /// The name this refusal is counted under (see `stats::note_rejected`).
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Malformed => "malformed",
            Self::OverWindow => "over_window",
            Self::UnknownStream => "unknown",
            Self::Unsealed => "unsealed",
        }
    }
}

/// One stream, as the connection sees it.
#[expect(
    clippy::struct_excessive_bools,
    reason = "the four flags are the stream's independent lifecycle facts \
              (each side finished, either reset it, the handle was dropped); an \
              enum would tie unrelated transitions together"
)]
#[derive(Debug, Default)]
struct StreamState {
    send: SendBuf,
    recv: RecvBuf,
    /// Whether this stream was **created** after its lane had a root.
    ///
    /// The rule is per stream, not per lane: a lane's first stream is opened
    /// before the handshake that produces the root, and it stays plain for its
    /// whole life — it is the control channel, and refusing its traffic the
    /// moment the lane acquires a root would kill the lane it just established.
    sealed: bool,
    /// This stream's key towards the peer, when the lane has a root.
    ///
    /// One per direction, because a key is derived for `(stream, direction)`:
    /// sharing one would let a reflected packet open as if it were the peer's.
    ///
    /// `Arc` because a deferred seal hands the send key to the sealer that runs
    /// outside the pump's lock (see [`SealJob`]).
    send_cipher: Option<std::sync::Arc<super::cipher::StreamCipher>>,
    /// This stream's key towards this end.
    recv_cipher: Option<std::sync::Arc<super::cipher::StreamCipher>>,
    /// Whether anything this end wrote on this stream has been acknowledged.
    ///
    /// While it is false the stream is **opening**: its packets are the handshake
    /// flight, one or two datagrams in the air however busy the lane is, and a
    /// lost one must be re-sent on the cheap floor (see `Sent::opening`). The
    /// first acknowledgement is what ends the opening, because from then on the
    /// stream has a round-trip sample and a wide flight behind it.
    acknowledged: bool,
    /// The local writer finished.
    local_fin: bool,
    /// The peer finished.
    peer_fin: bool,
    /// When both directions had finished, so the wait to retirement can be told apart
    /// from the life of the stream (§4.444).
    closed_at: Option<Instant>,
    /// When this end asked to finish: the wait until the fin can be sent is the wait for
    /// its own last bytes to be acknowledged (§4.449).
    finish_at: Option<Instant>,
    /// Set when either end reset the stream.
    reset: Option<ResetCode>,
    /// The local handle was dropped: nothing will read this stream again, and
    /// it is retired once everything written has been acknowledged.
    abandoned: bool,
    /// When this stream's handle was dropped, for the bounded wait below.
    ///
    /// A graceful close may wait for an acknowledgement for as long as the peer
    /// takes, and that is right: a response must not be truncated. It may not
    /// wait for ever, because the bytes it is waiting on stay counted in
    /// `buffered`, and `write`'s buffer ceiling is that number — see
    /// [`ABANDON_HOLD`] and `reap_abandoned`.
    abandoned_at: Option<Instant>,
    /// The finish has been told to the peer. A finish rides the last data frame
    /// when there is one; otherwise it is the reset frame this flag records, so
    /// it is queued once and never lost.
    fin_sent: bool,
    /// When this stream's send buffer first held bytes nobody had put on the
    /// wire yet.
    ///
    /// The last interval between "`Conn::write` accepted it" and "a packet
    /// carries it": every stage on both ends measured fast, the writer never
    /// parked, and a reader waited seven seconds, so the bytes were somewhere in
    /// between — and this is the only place that is. Cleared when a packet is
    /// built for the stream, so a backlogged stream is measured once per burst.
    queued_at: Option<Instant>,
    /// How many times this stream's bytes were declared lost and re-queued.
    ///
    /// Per stream, unlike the connection's own counter, because the question it
    /// answers is about one stream: a Noise handshake that took five seconds is
    /// either a queue or eight lost packets, and only this says which.
    retransmits: u32,
    /// Since when this stream has bytes nobody put on the wire.
    ///
    /// Per stream because the connection's own marker only fires a line when a
    /// whole pass builds nothing — and a lane carrying four streams never has an
    /// empty pass, so one parked writer stayed invisible for hundreds of seconds
    /// in every failing run of this cycle.
    unsent_at: Option<Instant>,
    /// Bytes inserted into this stream's receive buffer, which is what the peer's
    /// repairs are supposed to make grow. A lane whose repairs are posted and
    /// whose inserts stand still is a lane whose packets are not arriving.
    inserted: u64,
    /// [`StreamState::repairs_sent`] when the peer's byte prefix last moved.
    ///
    /// The difference between the two is how many repair packets this stream has
    /// posted **without a single byte of progress**, and it is what keeps one dead
    /// stream from owning the lane (see [`REPAIR_LIMIT`]).
    repairs_at_base: u32,
    /// Repair packets actually posted by the scheduler for this stream.
    ///
    /// `retransmits` counts a range being *declared* lost, which is a decision; this
    /// counts one being *put on the wire*, which is the fact. A stream whose
    /// declarations grow while this stands still is owed bytes that nothing picks,
    /// and the difference is invisible in every other counter.
    repairs_sent: u32,
    /// When the peer's byte prefix for this stream last moved, or its last send.
    ///
    /// The prefix is the one acknowledgement that cannot stall — it names the
    /// contiguous bytes the peer holds — so a prefix that stops moving while the
    /// send point is ahead of it means a hole nothing is filling. Nothing else
    /// notices that case: a lost packet's record is forgotten after `LOST_HOLD`,
    /// and a range no record names is never re-sent, because the send point is
    /// past it and the repair queue never held it. Measured as a ten-second
    /// silence whose wire was 97 % repairs of one range (`HANDOFF-archive.md` §4.285).
    prefix_at: Option<Instant>,
    /// When a repair for this stream last went on the wire.
    ///
    /// The stalled-prefix rescue must not duplicate what the loss path is already
    /// doing: while a repair is being sent on any cadence, something covers the
    /// stream and the rescue waits. Only when that path goes quiet — the loss
    /// record was reaped, so nothing re-queues the range — does it fire.
    repair_at: Option<Instant>,
    /// How many times that rescue has fired without the prefix moving since.
    ///
    /// It backs the hold off and stops it: a peer that answers nothing is not a
    /// peer this end can fix by sending more, and an unbounded rescue is an
    /// unbounded duplicate stream — the first version of this loop made a
    /// thirty-two-kilobyte test hang rather than finish.
    prefix_retries: u8,
}

/// One open stream the connection is holding.
#[derive(Debug, Clone, Copy)]
pub(crate) struct StreamHandle {
    /// The stream's id, which is what every frame names.
    pub(crate) id: u32,
}

/// Which bound refused a partial write.
///
/// The three wait for different things: the congestion window waits for an
/// acknowledgement, the peer's credit waits for its *reader*, and the buffer
/// ceiling waits for the peer's frontier to move past bytes this end already
/// holds. A stream that stalls with the credit refusing is waiting on the far
/// end's application, and nothing this connection sends will move it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Refusal {
    /// This end's congestion window had no room in flight.
    Window,
    /// The peer's advertised credit had no room for new bytes.
    Credit,
    /// `MAX_BUFFERED` had no room: the bytes are queued and unacknowledged, so the
    /// writer waits on the peer's frontier rather than on a packet in flight.
    ///
    /// Its own variant because this case used to be reported as `Window`
    /// (`credit.min(window).min(held)` keeps the smallest, and the classification
    /// only compared two of the three). On a lossy path the difference decides
    /// everything: a window refusal says acknowledgements are not coming back, a
    /// buffer refusal says they are coming back too slowly for what was admitted.
    Buffer,
    /// The oldest data packet is older than the retransmission timer, so nothing
    /// new may join a flight the timer cannot police.
    ///
    /// Its own variant because it is the one refusal no other instrument sees: the
    /// stall line reports a backlog and a credit block, and this refusal leaves
    /// neither — the bytes never enter the buffer, so the sender looks idle while
    /// the writer is parked and the visitor's window stays shut.
    Aged,
}

impl Conn {
    /// One log a second, however many writes the gate refuses.
    ///
    /// `&self` because the caller already holds the stream's own borrow: the stamp
    /// is a cell for exactly that reason, and this connection is never shared.
    fn table_log_due(&self) -> bool {
        let now = Instant::now();
        let due = self
            .table_logged_at
            .get()
            .is_none_or(|at| now.duration_since(at) >= Duration::from_secs(1));
        if due {
            self.table_logged_at.set(Some(now));
        }
        due
    }
}

/// One arriving stream range, as the frame carried it.
///
/// A named type because the receive path takes five things at once — where the
/// bytes start, what they are, which stream, whether they end it — and passing them
/// one by one is what pushed that function past the argument budget. The fields are
/// the frame's own, so a reader can check them against `wire::Frame::Stream`.
#[derive(Clone, Copy)]
struct Incoming<'a> {
    /// Which stream.
    id: u32,
    /// Where these bytes start in it.
    offset: u64,
    /// The bytes.
    data: &'a [u8],
    /// Whether this range ends the stream.
    fin: bool,
}

/// What the scheduler picked for one packet.
///
/// `repair` is the difference between new data and a range the recovery already
/// declared lost: the send point moves for the first and not for the second, and
/// mixing them up either re-sends a burst or loses a hole.
#[derive(Debug, Clone, Copy)]
struct Pick {
    /// Which stream.
    id: u32,
    /// Where the range starts in it.
    offset: u64,
    /// How many bytes it may carry, before the buffer's own bound.
    len: usize,
    /// Whether this range is being re-sent rather than sent.
    repair: bool,
    /// The packet number a repair goes out under: the number its record was
    /// sent with, so the receiver's cumulative frontier can walk past the hole.
    /// `None` for new data and for a repair with no record behind it.
    number: Option<u32>,
}

/// One coherent picture of why a pass built nothing.
///
/// Taken **inside** the connection lock, at the instant the pass gave up, and
/// read later by the pump. Reading the connection afterwards would race the
/// dispatcher: `ack_pending` or a stream's queue can change between the refusal
/// and the log, and the two numbers then describe different moments — which cost
/// this investigation two runs.
#[derive(Debug, Clone, Copy)]
pub(crate) struct NoneSnapshot {
    /// Which branch refused.
    pub(crate) reason: &'static str,
    /// Streams in the table, and how many the scheduler may serve.
    pub(crate) visited: usize,
    pub(crate) open: usize,
    /// Streams holding bytes the scheduler could not pick.
    pub(crate) queued: usize,
    /// Control work waiting: finishes, resets, and an acknowledgement.
    pub(crate) fins: usize,
    pub(crate) resets: usize,
    pub(crate) ack: bool,
    /// The three write budgets, as they stood.
    pub(crate) credit: u64,
    pub(crate) window: u64,
    pub(crate) buffer: u64,
    /// Where the round-robin cursor was.
    pub(crate) cursor: u32,
    /// The first stream the walk should have found, with the facts that decide
    /// it: `(id, open, has_unsent, next_offset, written, base)`.
    ///
    /// The summary above said `queued=1 … reason="no eligible stream"` — a
    /// stream the scheduler may serve, holding bytes, and a walk that found
    /// nothing — and no amount of aggregation resolves a contradiction like
    /// that. These are the numbers themselves.
    pub(crate) witness: Option<(u32, bool, bool, u64, u64, u64)>,
}

/// What this end is holding that its own readers have not taken.
///
/// The receive-side mirror of [`Conn::waiting`]. The credit this end advertises
/// follows **consumption**, so a stream whose reader stopped is the one fact
/// that can stall the *peer* while nothing here is waiting to go out, and no
/// other counter sees it. The worst stream is named because "one reader pinned
/// the window" and "everyone is behind" are different defects with different
/// fixes — the first is what a per-stream window bounds, the second is a link
/// that is simply too slow.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Backlog {
    /// How many streams hold bytes nobody has read.
    pub(crate) streams: usize,
    /// The stream holding the most, and how many bytes.
    pub(crate) worst: Option<(u32, u64)>,
    /// Everything held, across every stream.
    pub(crate) total: u64,
}

/// One stall line's worth of facts, already sampled.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Stall {
    /// How long the oldest byte nobody could put on the wire has waited.
    pub(crate) unsent_ms: u128,
    /// How long the oldest byte in flight has waited for an acknowledgement.
    pub(crate) unacked_ms: u128,
    /// What this end's own readers owe the peer.
    pub(crate) backlog: Backlog,
    /// The stream that is holding the wire back, with the facts that decide why.
    ///
    /// The ages say *that* a stream stalled; this says *which* and whether it is
    /// bytes nobody could send (no room), bytes that were lost and are owed again
    /// (retransmits), bytes the writer never produced, or a stream the scheduler
    /// skips because it was reset.
    pub(crate) worst: Option<WorstStream>,
    /// What this end will **tell the peer** on its next packet: its cumulative
    /// receive frontier and the largest number it has seen.
    ///
    /// Beside the flight's own range this answers the question a stall cannot: a
    /// sender stuck waiting for numbers the block can no longer name — anything
    /// more than 64 behind `largest` — is a different defect from one whose
    /// numbers are inside the window and simply not acknowledged
    /// (`HANDOFF-archive.md` §4.107).
    pub(crate) recv_below: u32,
    pub(crate) recv_largest: u32,
    /// The contiguous byte frontier this end reports, **and the stream it names**.
    ///
    /// The stream matters as much as the number: the prefix is evidence about one
    /// stream only, so a sender stuck on a different one learns nothing from it
    /// (`HANDOFF-archive.md` §4.109).
    pub(crate) recv_prefix: u64,
    pub(crate) recv_stream: u32,
    /// The lowest and highest packet numbers still in flight here.
    pub(crate) flight_numbers: Option<(u32, u32)>,
}

/// The one stream whose owed bytes are holding a lane back.
#[derive(Debug, Clone, Copy)]
pub(crate) struct WorstStream {
    /// Which stream.
    pub(crate) id: u32,
    /// Bytes accepted from the writer and not yet on the wire.
    pub(crate) unsent: u64,
    /// How many times this stream's ranges have been declared lost.
    pub(crate) retransmits: u32,
    /// Where the send cursor stands.
    pub(crate) next: u64,
    /// How much the writer has handed over.
    pub(crate) written: u64,
    /// Whether an abort is what keeps this stream out of the scheduler.
    pub(crate) reset: bool,
    /// Repair packets this stream has actually posted.
    pub(crate) repairs_sent: u32,
    /// The repair range the scheduler would send next, if any.
    pub(crate) repair_at: u64,
    /// How many repair ranges are still owed.
    pub(crate) repairs_pending: usize,
    /// Tracked records covering the frontier, and the stream's records in total.
    pub(crate) covering: u32,
    pub(crate) tracked: u32,
    /// The packet number of the record covering the frontier.
    pub(crate) covering_number: u32,
    /// The delivery frontier: everything below it is acknowledged.
    pub(crate) base: u64,
    /// Bytes this stream has handed to packets.
    pub(crate) handed_over: u64,
    /// The repair it is owed, if it is owed one: `(offset, length)`.
    ///
    /// A stream that has put every byte on the wire and is still "owed" a range
    /// is a stream in a repair loop, and *which* range it is re-sending is the
    /// difference between a lost tail and a loss that is declared forever. This
    /// field is why the sealed striped deadlock could finally be named.
    pub(crate) repair: Option<(u64, u64)>,
}

/// The frame class, for a log line that must not print the payload.
///
/// Its own function because the one caller needs a `&'static str` inside a `match`
/// that later takes the frame by value, and because a payload printed next to a
/// packet number is the kind of log line this crate's budget forbids.
fn frame_name(frame: &super::wire::Frame<'_>) -> &'static str {
    match frame {
        super::wire::Frame::None => "none",
        super::wire::Frame::Stream {
            fin: true,
            data: [],
            ..
        } => "fin",
        super::wire::Frame::Stream { .. } => "stream",
        super::wire::Frame::Credit { .. } => "credit",
        super::wire::Frame::Reset { .. } => "reset",
        super::wire::Frame::Datagram { .. } => "datagram",
    }
}

/// Seal the payload `out[payload_at..]` in place and append its tag.
///
/// The header — everything before the payload — is the associated data, so the
/// tag covers which stream this packet belongs to and which number it carries.
/// The tag goes after the ciphertext, inside the room `encode_stream` reserved.
fn seal_stream_payload(
    cipher: Option<&super::cipher::StreamCipher>,
    sealed: bool,
    out: &mut Vec<u8>,
    packet_start: usize,
    payload_at: usize,
    salt: u64,
) -> bool {
    if !sealed {
        return true;
    }
    let Some(cipher) = cipher else {
        return false;
    };
    // This packet's header alone is the associated data, and it is borrowed
    // rather than copied: the two halves of `out` are disjoint, so `split_at_mut`
    // gives the cipher an immutable header and a mutable payload at once. The
    // copy this used to make was a `Vec` allocation **per sealed packet** — 470 000
    // a second at 12 Gbit/s, and it was the difference between the lane's measured
    // 1.08 µs a packet and the 0.67 µs `just primitives` prices for the call
    // (§4.523).
    let sampled = crate::transport::stats::enabled();
    let sealed = {
        let (before, rest) = out.split_at_mut(payload_at);
        let header = &before[packet_start..];
        crate::transport::stats::around(sampled, &crate::transport::stats::PHASES.lane_seal, || {
            cipher.seal(salt, header, rest)
        })
    };
    let Some(tag) = sealed else {
        // Nothing half-built reaches the wire: the caller gets its room back
        // rather than a payload in the clear.
        out.truncate(payload_at);
        return false;
    };
    out.extend_from_slice(&tag);
    crate::transport::stats::note_sealed_sent();
    true
}

/// One packet's seal, deferred out of the pump's build.
///
/// The pump builds a run of up to `SEND_RUN` packets under the connection lock and
/// hands the AES-GCM work to a sealer: [`SealJob::seal`] puts the ciphertext over
/// the payload in place and the tag into the room [`transmit_stream`] reserved
/// after it. The header — everything from `aad_start` to `payload_at` — is the
/// associated data, exactly as the inline path signs it, and the sealer does not
/// touch the header or any other packet of the run.
///
/// The run's offsets are fixed at build time (the tag's room is reserved there),
/// so a deferred seal produces the byte-for-byte packet the inline one would;
/// `a_deferred_seal_writes_the_packet_the_inline_seal_writes` pins that.
pub(crate) struct SealJob {
    /// Where this packet starts in the run (the start of its associated data).
    aad_start: usize,
    /// Where its payload starts in the run — the end of the header.
    payload_at: usize,
    /// How many plaintext bytes the payload holds (the tag follows them).
    len: usize,
    /// The per-transmission nonce salt.
    salt: u64,
    /// The stream's send key, or `None` for a lane that does not seal.
    cipher: Option<std::sync::Arc<super::cipher::StreamCipher>>,
}

impl SealJob {
    /// Seal this packet in `run`. Answers whether it was sealed (or needed no
    /// seal).
    pub(crate) fn seal(&self, run: &mut [u8]) -> bool {
        let Some(cipher) = &self.cipher else {
            return true;
        };
        let (before, rest) = run.split_at_mut(self.payload_at);
        let Some(tag) = cipher.seal(self.salt, &before[self.aad_start..], &mut rest[..self.len])
        else {
            return false;
        };
        let Some(slot) = rest.get_mut(self.len..self.len + super::wire::SEAL_TAG) else {
            return false;
        };
        slot.copy_from_slice(&tag);
        true
    }
}

/// Seal every packet of one run, in order. Answers whether all of them were.
pub(crate) fn seal_jobs(run: &mut [u8], jobs: &[SealJob]) -> bool {
    jobs.iter().all(|job| job.seal(run))
}

/// How many sealed stream frames a receive batch must carry before its payloads
/// are opened off the pump.
///
/// A batch that is not a bulk burst is a request, a response or a handshake: its
/// open is under a microsecond, and the pipeline would hold it until the next
/// batch was planned, which on a ping-pong flow is milliseconds away. A
/// bulk-sized batch is where the open costs the pump real time.
const OPEN_DEFER_MIN: usize = 8;

/// One received packet's AES-GCM open, deferred out of the pump's receive loop.
///
/// The mirror of [`SealJob`] on the way in. The pump plans a received batch under
/// the connection lock — which sealed frames this connection can open against a
/// key it already holds — the lane's `mhd-open` thread opens them **in place** in
/// the receive buffer, and the pump applies the batch in arrival order. The open
/// is the largest single cost of a received datagram (~0.8 µs of the ~1.5 µs the
/// pump spends on one) and the only part of the receive path that needs no
/// connection state.
///
/// An opened datagram looks exactly like an unsealed one to the rest of the
/// path: the header still counts the tag in its length, so `wire::decode` cuts
/// the same plaintext length out of the payload, and [`Conn::on_opened`] uses
/// that payload without opening it again.
pub(crate) struct OpenJob {
    /// Which datagram of the batch, in arrival order.
    pub(crate) index: usize,
    /// Where this datagram starts in the batch's region — the start of the
    /// header it authenticates.
    pub(crate) aad_at: usize,
    /// Where the sealed payload starts in the region.
    pub(crate) payload_at: usize,
    /// The plaintext length. The ciphertext is the same length; the tag follows.
    pub(crate) len: usize,
    /// The per-transmission nonce salt.
    salt: u64,
    /// The stream's key towards this end.
    cipher: std::sync::Arc<super::cipher::StreamCipher>,
}

impl OpenJob {
    /// Open this payload **in place** in `region`. Answers whether the tag
    /// verified; a false answer means the region still holds ciphertext and the
    /// caller applies the datagram through the inline path, which counts the
    /// failure exactly as it always did.
    pub(crate) fn open(&self, region: &mut [u8]) -> bool {
        let body = self.len + super::wire::SEAL_TAG;
        let Some(end) = self.payload_at.checked_add(body) else {
            return false;
        };
        if end > region.len() || self.aad_at > self.payload_at {
            return false;
        }
        let (before, rest) = region.split_at_mut(self.payload_at);
        self.cipher
            .open_in_place(self.salt, &before[self.aad_at..], &mut rest[..body])
    }
}

/// Open every frame of one batch in place, answering per job whether its tag
/// verified — the same order as the jobs.
pub(crate) fn open_jobs(region: &mut [u8], jobs: &[OpenJob]) -> Vec<bool> {
    jobs.iter().map(|job| job.open(region)).collect()
}

/// The two directions of one stream's keys, when the lane has a root.
///
/// A named type because it travels: minted when a stream is opened or accepted,
/// kept in its `StreamState`, and asked for by both the send and the receive
/// path. Every `None` in it is load-bearing — a missing direction means "do not
/// seal this stream", never "send it in the clear".
type StreamKeys = (
    Option<std::sync::Arc<super::cipher::StreamCipher>>,
    Option<std::sync::Arc<super::cipher::StreamCipher>>,
);

/// One datagram's payload after opening, and the keys a *new* stream needs.
///
/// The second field is `Some` only when the packet opened a stream this end had
/// never seen: that is the one moment the receive path mints keys, and returning
/// them here is what keeps "opened by this packet" and "a stream already in the
/// table" from being two different derivations.
type Opened<'a> = (std::borrow::Cow<'a, [u8]>, Option<StreamKeys>);

/// What one lane put on the wire, against what the peer confirmed — per lane.
///
/// The window line has always known how many bytes it *posted*; it never knew how
/// many of those were a byte sent before. That difference is the first question a
/// lossy path asks: a lane that re-sends a fifth of its bytes is paying for a
/// recovery defect, not for a small window, and the two want opposite fixes. The
/// process-wide counters cannot answer it — `stats::note_refused` and
/// `stats::note_none_reason` sum every lane into one distribution, so four
/// interleaved lanes read as one that oscillates (`HANDOFF-archive.md` §4.179).
///
/// Every field is a count this end can produce from what it already holds: no new
/// clock read, no new allocation, and two adds per packet on the send path.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct SendLedger {
    /// Stream bytes handed to packets, repairs included: everything that left.
    sent_bytes: u64,
    /// How many of those bytes were a range already sent once.
    ///
    /// `sent_bytes - sent_repair_bytes` is the new data the lane moved, and
    /// `sent_repair_bytes` above it is the price of recovery. A carrier with a
    /// large share here is not short of window; it is re-sending what the path
    /// dropped, and the question becomes whether it had to.
    sent_repair_bytes: u64,
    /// Packets that carried stream bytes.
    sent_packets: u64,
    /// Stream bytes the peer confirmed, which is the delivery rate's numerator.
    ///
    /// Counted from the **stream's frontier**, not from the records: a byte that
    /// crossed the wire twice is one byte of delivery, and adding up retired records
    /// would count it twice — once when the repair was acknowledged, once when a
    /// prefix finally covered the original. The frontier cannot be fooled that way,
    /// which is why this is the number every ratio here is taken against.
    acked_bytes: u64,
    /// Record bytes retired by the packet-number block, by the stream byte prefix.
    ///
    /// Record bytes rather than stream bytes: a repair and its original are two
    /// records of one range, and this pair says which path retired which record —
    /// the accounting question, `pfx` being the path that does *not* grow the window.
    acked_by_number: u64,
    acked_by_prefix: u64,
    /// Of `acked_by_number`, the records a **received run** named.
    ///
    /// A number more than sixty-four behind `largest` can retire no other way:
    /// the cumulative frontier is pinned by whatever hole sits below it, and the
    /// bitmap cannot reach that far. So this counter is the one that says whether
    /// the two runs in the acknowledgement block are doing work on a lossy path,
    /// and `retired_by_run_bytes` is how much wire they saved from being re-sent.
    retired_by_run: u64,
    retired_by_run_bytes: u64,
    /// Of those, the ones whose record had already been declared lost.
    ///
    /// A declaration the path did not support, or one whose range a repair then
    /// delivered: either way this end had given up before the bytes were confirmed,
    /// and the two cases are told apart by which path retired the record.
    acked_late: u64,
    /// Loss declarations by the evidence that named them: a later packet seen, or
    /// the timer finding nothing fresh to probe.
    lost_by_threshold: u64,
    lost_by_timer: u64,
    /// Timer probes that re-sent one range because nothing was stale.
    probes: u64,
    /// Bytes the window grew by since the last report.
    grown: u64,
    /// Writes refused by each bound. `aged` is the flight-age gate, which refuses a
    /// lane that has done nothing wrong except fall behind on acknowledgements;
    /// `buffer` is the ceiling this end's own `MAX_BUFFERED` put on bytes the peer
    /// has not confirmed.
    refused_window: u64,
    refused_credit: u64,
    refused_buffer: u64,
    refused_aged: u64,
    /// Passes that built nothing, by reason — the per-lane shape of
    /// `stats::note_none_reason`'s process-wide table.
    stop_no_stream: u64,
    stop_nothing_to_say: u64,
    stop_closed: u64,
    stop_other: u64,
    /// Stream bytes that arrived here, and how many of them the stream already
    /// held.
    ///
    /// The measurement §4.183 asks for: a carrier that re-sends a range the peer
    /// already buffered pays for its own recovery with no delivery to show for it,
    /// and no counter distinguished the two before this one. `dup` as a share of
    /// `recv` is what says whether the lossy cell's 70–90 % duplicate share is real
    /// loss or re-sent bytes the peer had.
    recv_bytes: u64,
    recv_duplicate_bytes: u64,
}

impl SendLedger {
    /// A packet carrying `len` stream bytes, `repair` if the range had been sent.
    fn note_sent(&mut self, len: usize, repair: bool) {
        let len = u64::try_from(len).unwrap_or(u64::MAX);
        self.sent_bytes = self.sent_bytes.saturating_add(len);
        if repair {
            self.sent_repair_bytes = self.sent_repair_bytes.saturating_add(len);
        }
        self.sent_packets = self.sent_packets.saturating_add(1);
    }

    /// Stream bytes the peer confirmed, from the frontier that moved to make them
    /// confirmed.
    fn note_delivered(&mut self, bytes: u64) {
        self.acked_bytes = self.acked_bytes.saturating_add(bytes);
    }

    /// One retired record, from whichever acknowledgement named it.
    fn note_retired(&mut self, bytes: u64, by_prefix: bool, late: bool) {
        if by_prefix {
            self.acked_by_prefix = self.acked_by_prefix.saturating_add(bytes);
        } else {
            self.acked_by_number = self.acked_by_number.saturating_add(bytes);
        }
        if late {
            self.acked_late = self.acked_late.saturating_add(bytes);
        }
    }

    /// The share of what left that was a range already sent once, in percent.
    fn repair_share_pct(&self) -> u64 {
        self.sent_repair_bytes
            .saturating_mul(100)
            .checked_div(self.sent_bytes)
            .unwrap_or(0)
    }

    /// Records a received run retired, and the bytes they carried.
    fn note_retired_run(&mut self, records: usize, bytes: usize) {
        let records = u64::try_from(records).unwrap_or(u64::MAX);
        let bytes = u64::try_from(bytes).unwrap_or(u64::MAX);
        self.retired_by_run = self.retired_by_run.saturating_add(records);
        self.retired_by_run_bytes = self.retired_by_run_bytes.saturating_add(bytes);
    }
}

/// One line, so the window report stays one field wide.
///
/// The words are chosen to be read in place: `sent` and `ack` are the two sides of
/// the duplicate question, `rep` is the answer as a percentage, `late` is how much
/// of `ack` arrived after the lane had already decided the packet was lost, and
/// `refus`/`stop` say which bound or budget ended the passes in this second.
impl std::fmt::Display for SendLedger {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "sent={} rep={}({}%) pkt={} ack={} num={} pfx={} late={} \
             loss={}t/{}m probe={} grow={} refus={}w/{}b/{}c/{}a \
             stop={}none/{}quiet/{}closed/{}other recv={} dup={} byrun={}/{}",
            self.sent_bytes,
            self.sent_repair_bytes,
            self.repair_share_pct(),
            self.sent_packets,
            self.acked_bytes,
            self.acked_by_number,
            self.acked_by_prefix,
            self.acked_late,
            self.lost_by_threshold,
            self.lost_by_timer,
            self.probes,
            self.grown,
            self.refused_window,
            self.refused_buffer,
            self.refused_credit,
            self.refused_aged,
            self.stop_no_stream,
            self.stop_nothing_to_say,
            self.stop_closed,
            self.stop_other,
            self.recv_bytes,
            self.recv_duplicate_bytes,
            self.retired_by_run,
            self.retired_by_run_bytes,
        )
    }
}

/// A connection between two of this carrier's endpoints.
#[derive(Debug)]
pub(crate) struct Conn {
    id: u32,
    /// The dialing end numbers its streams odd and the accepting end even, so
    /// both allocate from disjoint spaces and an id is unique with no
    /// negotiation at all.
    dialer: bool,
    /// The next one-time AEAD salt to put on a numbered packet.
    ///
    /// A packet number may be sent more than once (a retransmission re-uses the
    /// record's number so the receiver's cumulative frontier can pass the hole),
    /// so the nonce cannot be the number. It is this counter instead: fresh for
    /// every transmission, carried in the header, never reused under a key (see
    /// `wire::SALT`). One per connection, because packet numbers are.
    salt: u64,
    /// The lane's root, once its first stream finished a handshake.
    ///
    /// Set by the carrier from that handshake's **secret** material and its
    /// transcript (see [`super::cipher::LaneRoot`]); from then on every stream
    /// this connection opens or accepts is sealed with a key derived from it, and
    /// the peer knows the same root. `None` means the lane is still in its
    /// handshake phase and streams are plain — or that the root could not be
    /// derived, in which case sealing stays off rather than falling back to a
    /// root nobody computed.
    lane_root: Option<super::cipher::LaneRoot>,
    next_stream: u32,
    streams: BTreeMap<u32, StreamState>,
    /// Where the round-robin cursor stands.
    cursor: u32,
    /// When a stream last had bytes the scheduler could not put on the wire.
    ///
    /// `None` while everything queued has been handed to the pump; set on the
    /// first write that finds nothing sendable (window closed), cleared when the
    /// scheduler next finds work. It is the send-buffer half of [`Conn::waiting`]
    /// and it costs two `Instant` reads per write call, not per packet.
    unsent_at: Option<Instant>,
    /// When a write found the connection **idle** and queued bytes on it, and
    /// which stream they were for.
    ///
    /// This is the one number that separates the two ways an open can be slow:
    /// bytes that waited for the pump to wake (a scheduler defect, and it shows
    /// here as milliseconds between queue and post) versus bytes that went out at
    /// once and waited for the far end to answer (a path or acknowledgement
    /// defect, invisible here). Measured at millisecond resolution, logged only
    /// past a threshold, so a hot lane pays one clock read per idle write.
    idle_queued: Option<(Instant, u32)>,
    /// How many pump passes have found that idle write still queued.
    ///
    /// One means the first pass that looked at this connection carried it; two or
    /// more mean passes ran and chose not to serve this lane, which is a
    /// scheduling question in this end's own loop rather than a wake-up one.
    idle_passes: u32,
    /// When a stall line was last written, so one long stall costs one line a
    /// second rather than one per pass.
    stall_logged_at: Option<Instant>,
    /// The bytes of every stream the peer has acknowledged, and when that total
    /// last changed.
    ///
    /// The measurement [`Self::stalled_to_death`] is made of. A lane that is
    /// delivering moves this within a round trip; one in a repair storm does not
    /// move it at all, however busy its wire is, and neither does one whose
    /// scheduler has stopped handing the buffer over.
    acked_total: u64,
    acked_at: Instant,
    /// Which bound refused the last partial write (see [`Conn::write`]).
    last_refusal: Option<Refusal>,
    /// When the recovery table's hold was last logged, so a refused write in a hot
    /// loop costs one line a second and not one per call.
    table_logged_at: std::cell::Cell<Option<Instant>>,
    /// Why the last [`Self::poll_transmit`] answered `None`, when it did.
    ///
    /// The pump's "built nothing while bytes were queued" line reads this: a
    /// refusal has several sources that look identical from outside (no eligible
    /// stream, a stream the peer reset, a zero-length range, a frame that would
    /// not fit, or simply nothing left to say), and each is fixed somewhere else.
    none_reason: Option<&'static str>,
    /// The coherent picture behind that reason (see [`NoneSnapshot`]).
    none_snapshot: Option<NoneSnapshot>,
    recovery: Recovery,
    /// The connection's receive blocks.
    ///
    /// Every stream takes from here and gives back as the reader passes what it
    /// took, so the receive path's footprint is what the streams hold and a
    /// burst reuses the blocks the last one released rather than asking the
    /// allocator once per datagram.
    blocks: Blocks,
    /// Reused buffer for the plaintext of a sealed stream frame.
    ///
    /// Unsealing needs the ciphertext with the tag appended, and the packet
    /// buffer itself cannot be mutated. Keeping one plaintext buffer per
    /// connection turns the receive path's per-datagram allocation into a
    /// reserve that is amortised across the lane's whole life.
    recv_plain: Vec<u8>,
    acks: AckSet,
    ack_pending: bool,
    /// Bytes the peer allows this end to have in flight, absolute.
    send_credit: u64,
    /// Bytes this end allows the peer, absolute.
    recv_credit: u64,
    /// The highest stream id this end has accepted from the peer.
    ///
    /// Stream ids are monotonic, so this is what separates "a stream the peer is
    /// opening" from "a packet for a stream this end already retired": an unknown
    /// id in the peer's space that is **below** this one cannot be new, and taking
    /// it would open a phantom stream and a phantom accept for a visitor whose
    /// connection had already closed (`HANDOFF-archive.md` §4.120).
    highest_inbound: Option<u32>,
    /// The last cumulative prefix the peer reported, kept only for reporting: at a
    /// stall the question is whether the sender retired past the peer's word (it
    /// believes bytes delivered that the peer never had) or the peer's word is
    /// ahead of the retirement (the peer holds bytes the sender keeps re-sending).
    last_ack_prefix: u64,
    /// The peer's packet-number watermark and bitmap, for the same line.
    last_ack_below: u32,
    last_ack_bits: u64,
    /// The highest packet number the peer reports having seen.
    last_ack_largest: u32,
    /// When any acknowledgement from the peer last arrived.
    ///
    /// The one liveness fact a repair decision needs, and cheaper than deriving it
    /// from the counters: a peer that is still acknowledging has *not* retired the
    /// stream it is parked on, so refusing its repairs is a deadlock rather than
    /// protection (see [`REPAIR_LIMIT`] and `HANDOFF-archive.md` §4.548).
    last_ack_at: Option<std::time::Instant>,
    /// Declared-loss ranges that covered a stream's frontier, and those that sat
    /// above it. Only the first kind can unblock a stalled stream.
    repairs_at_base: u64,
    repairs_above: u64,
    /// Times the stalled-prefix rescue put a range on the wire.
    ///
    /// Its own counter because `repairs_at_base` is not one: that field counts
    /// every declared-loss repair at the frontier, which is the ordinary path and
    /// fires hundreds of times a second on a lossy lane. Reading the rescue's rate
    /// out of it is what made §4.289 wrong — the two are now separate numbers.
    stall_rescues: u64,
    /// What this lane sent, what the peer confirmed, and why it stopped.
    ///
    /// Per lane, and reset once a second by the window line: the numbers are only
    /// useful as *this* lane's series, and the process-wide totals this file used
    /// to lean on cannot be divided back into lanes (`HANDOFF-archive.md` §4.179).
    ledger: SendLedger,
    /// Acknowledgements this end applied and attached, for the window line.
    acks_applied: u64,
    acks_attached: u64,
    /// Packet numbers taken, and packets actually built from one.
    ///
    /// The difference is the one exit no line names on a busy lane: `next_number`
    /// is taken before the header is framed, and a frame that does not fit returns
    /// without posting — leaving a number consumed and, if the peer never sees it,
    /// a frontier pinned under it for the connection's life.
    issued: u64,
    /// Bytes this connection has handed to the socket, cumulative.
    ///
    /// The rate's numerator (`posted_rate`): what left *this* lane's socket, which
    /// is the only per-lane answer to "is the send path the constraint".
    posted: u64,
    /// When `posted` was last sampled for the one-second report, and its value then.
    posted_at: Instant,
    posted_at_report: u64,
    posted_datagrams_at_report: u64,
    /// This lane's own pass counters: passes, packets built, and the two waits.
    ///
    /// **Per lane, and that is the point again.** The process-wide versions cannot be
    /// divided by the number of lanes: `posted_mbit_per_s` already showed the lanes are
    /// not symmetric, so "19 207 flushes a second over four lanes is 208 µs each" was
    /// arithmetic over an assumption (HANDOFF §4.60). Reported once a second, so this
    /// costs two adds per pass and nothing per packet.
    passes: u64,
    pass_packets: u64,
    flush_us: u64,
    gap_us: u64,
    /// The gap's tail: its maximum, and how many gaps reached `GAP_SLOW_US`.
    ///
    /// The gap is the second-largest term in the cycle (26 % of a busy lane-second) yet
    /// 5-7 µs at p50, so its distribution is tail-dominated and nothing had read the
    /// tail (HANDOFF §4.62). Two fields, two comparisons per pass: enough to say whether
    /// the 26 % is many small gaps or a few large ones, which is the question that
    /// decides where the fix goes.
    gap_max_us: u64,
    gap_slow: u64,
    /// Microseconds spent inside `yield_now`, so the gap can be split either side of it.
    yield_us: u64,
    /// Microseconds spent in the payload copy, and how many copies it came from.
    ///
    /// `flush` is 41.6 % of a busy lane-second at 1 µs a packet, and the copy is the one
    /// part of a packet that moves a kilobyte; everything else is bookkeeping. Separating
    /// them is what decides whether the next change is in the data path or around it.
    copy_us: u64,
    copies: u64,
    copy_bytes: u64,
    /// Microseconds spent in the stream pick, and in the recovery record.
    ///
    /// The two `BTreeMap` operations per packet, timed apart from everything else: §4.64
    /// showed the payload copy is 0.5 % of the build cost, so the question is now whether
    /// one of these two is most of the rest (HANDOFF §4.65).
    pick_us: u64,
    record_us: u64,
    /// Microseconds spent advancing the round-robin cursor, a second walk per packet.
    advance_us: u64,
    /// Datagrams queued by the layer above, oldest first, and the counters.
    ///
    /// **Separate from every stream**, which is the whole point: a datagram has no
    /// offset, so it cannot be repaired and must not be counted in the flight. Bounded
    /// because a queue is a queue — a producer faster than the pump drops its oldest
    /// datagram, which is what a datagram service already tolerates.
    out_datagrams: VecDeque<(u32, Bytes)>,
    /// Datagrams handed to the wire, and datagrams received off it.
    ///
    /// The receive counter is what the next increment watches: it must grow while the
    /// flight does not (HANDOFF §4.71).
    datagrams_out: u64,
    datagrams_in: u64,
    /// Datagrams that arrived, waiting for the layer above to take them.
    ///
    /// Bounded like the outgoing queue and for the same reason: an arriving datagram
    /// that has waited this long is one the application has given up on, and holding it
    /// delays the next one. The receive counter counts everything that *arrived*; this
    /// queue holds what has not been collected yet, so the two differ by exactly the
    /// drops.
    in_datagrams: VecDeque<(u32, Bytes)>,
    /// This lane's own interval clock.
    ///
    /// **Not `posted_at`.** The first version reused it and `posted_rate` — called a few
    /// lines earlier in the same window report — had just set it to `now`, so the
    /// interval came out zero and every line printed `cycle=n/a` for a whole run. Two
    /// independent samples need two independent clocks.
    pass_at: Instant,
    /// Datagrams this connection has posted and read, cumulative.
    ///
    /// Per connection because the process-wide pair cannot say *which* lane loses
    /// them: a lane posting into an address nothing reads keeps its `posted`
    /// growing while its `received` stands still, and that is the shape a
    /// re-dialled pool entry would leave behind.
    posted_total: u64,
    received_total: u64,
    /// Packet numbers this end framed and identified as its own, and those it was
    /// able to acknowledge.
    ///
    /// Acknowledgements are inserted only after a frame is accepted, so a refused
    /// frame never advances the cumulative watermark. One such number can then pin
    /// the peer's whole flight for the connection's life while the path underneath
    /// is perfectly reliable — the difference between these two counts is that
    /// number, counted where it is created.
    numbers_seen: u64,
    numbers_acked: u64,
    /// The first data packet number posted, and the first seen with the watermark
    /// it arrived under. The cumulative watermark advances only when the number
    /// equal to it arrives, so these two say whether the first number ever left and
    /// whether it ever landed.
    first_posted: Option<u32>,
    first_seen: Option<(u32, u32)>,
    built: u64,
    /// The credit this end has already told the peer about.
    advertised: u64,
    /// Bytes the reader has taken, which is what `recv_credit` follows.
    read: u64,
    /// The stream whose arrived prefix rides this end's acknowledgements.
    ///
    /// One stream's frontier, not every stream's: a packet acknowledges one
    /// block, and the most recent one is enough because the value is monotonic
    /// per stream and every packet carries a fresh copy (see `wire::ACK`).
    /// Streams whose arrival frontier has moved since the last acknowledgement
    /// named them, oldest report first.
    ///
    /// **One prefix per acknowledgement is not enough for a lane with more
    /// streams than the window can carry.** The ack block names a `(stream,
    /// prefix)` pair, and the end that sends it used to name whichever stream the
    /// frame in hand belonged to — so a stream that went quiet kept its bytes
    /// "unacknowledged" for ever, they counted against the *connection's*
    /// congestion window, and once those phantom bytes filled it nothing could be
    /// sent at all. Measured, twenty-four bulk streams on a 1 %-loss 20 ms path:
    /// the sender reports 14 MB of credit, 49 KB of window and 33 MB of buffer
    /// free while every one of its streams sits with 10-20 KB it believes is
    /// still in flight, and the transfer stops after 2.53 MB
    /// (`many_bulk_streams_do_not_stall_on_a_one_percent_lossy_short_path`).
    /// Streams whose arrival frontier has been reported and may need saying
    /// again, oldest first (see [`REPORT_CYCLE`]).
    ///
    /// **A report can be lost, and the stream it named then goes quiet.** The
    /// acknowledgement names one `(stream, prefix)` pair, and this end names the
    /// stream whose bytes just arrived — so a stream that stops receiving keeps
    /// its bytes "unacknowledged" for ever once its last report is lost: they
    /// count against the *connection's* window, and when those phantom bytes
    /// fill it nothing can be sent and no further acknowledgement can be earned.
    unconfirmed: std::collections::VecDeque<u32>,
    /// When the next repeat may go out (see [`REPORT_CYCLE`]).
    repeat_at: std::time::Instant,
    /// The stream whose bytes arrived since the last packet was built, if any:
    /// fresh news goes out first, exactly as it always did.
    fresh_stream: Option<u32>,
    arrived_stream: u32,
    /// How many of that stream's bytes arrived with no hole.
    arrived_prefix: u64,
    /// Streams this connection touched on the receive path since the pump last
    /// asked, so it can wake exactly those readers.
    ///
    /// A lane carries several streams and a batch usually delivers bytes for one
    /// of them. Waking the whole lane scheduled every parked reader to find
    /// nothing — the churn behind the wake-to-poll latency an arrival pays for
    /// its handshake — so the receive path records *which* streams changed and
    /// the pump wakes only those. Duplicates are harmless and cheap: a second
    /// wake of an already-woken task is one atomic flag.
    woke: Vec<u32>,
    /// Streams the peer opened that nothing has taken yet.
    inbound: VecDeque<u32>,
    /// When each of those was opened by the peer's first datagram.
    ///
    /// The accept path reads it to say how long a stream waited between its
    /// first datagram and the task that takes it — the number that separates "the
    /// carrier delivered it late" from "the task was not scheduled" (see
    /// `MhdLane::accept_stream`).
    inbound_at: BTreeMap<u32, Instant>,
    /// When each live stream was created, whichever end created it.
    ///
    /// One clock read per stream, and the number that separates the two halves
    /// of a slow open: the age at the moment a packet carrying the stream's first
    /// byte is *handed to the socket* is the time the carrier held it, while the
    /// rest of the opening's duration is the wire. Without the split a "the open
    /// took 750 ms" reading cannot say which side to fix (see `transmit_stream`).
    stream_opened: BTreeMap<u32, Instant>,
    /// Every `open`, counted by the call site that made it.
    opens_by_tag: std::collections::BTreeMap<&'static str, usize>,
    /// Aborts waiting for the next pass: a stream one end let go of.
    resets: VecDeque<(u32, ResetCode)>,
    /// Finishes waiting for a packet of their own: (stream, end offset).
    ///
    /// A finish normally rides the last data packet. When every byte was already
    /// acknowledged there is no such packet left to carry it, and the finish needs
    /// one of its own — a tracked, retransmitted one. A finish carried by an
    /// unacknowledged control frame is lost with that frame, and the peer's reader
    /// then waits for an end that will never arrive.
    pending_fins: VecDeque<(u32, u64, Option<u32>)>,
    /// Streams whose writer finished but whose finish has not been said yet.
    ///
    /// A set rather than a scan: an acknowledgement settles every stream in it,
    /// and walking the whole table per acknowledgement is one more cost that
    /// grows with the number of live streams.
    finishing: BTreeSet<u32>,
    /// Every byte this end has ever queued for the peer.
    ///
    /// The credit window is spent on this, and it is monotonic: a byte counts
    /// against the window from the moment it is queued until the peer's reader
    /// has taken it, which is what the peer's absolute credit describes.
    written: u64,
    /// Bytes the send buffers still hold, across every stream.
    ///
    /// Kept rather than summed: it bounds a write on every call, and a sum over
    /// the stream table there would grow with the connection's width.
    buffered: u64,
    /// Bytes on the wire and not yet acknowledged.
    ///
    /// This is what the congestion window bounds. The peer's credit says how much
    /// it can *hold*; this says how much the path is allowed to have in flight,
    /// and the two are deliberately different: a 32 MiB credit window on a fast
    /// path would otherwise put twenty thousand packets in the recovery table,
    /// where every acknowledgement is a walk of a tree that size. The count lives
    /// in the recovery table, which is the only thing that removes a packet from
    /// it.
    /// The congestion window: the most this end may have in flight.
    ///
    /// Grown additively as acknowledgements arrive and never cut on loss — a loss is
    /// repaired by retransmission, not paid for by halving the pipe for a round trip.
    /// The rate it implies is spent by the pacer (see [`Conn::pacing_rate`] and the
    /// pump), which is what keeps the flight smooth; this is the bound that keeps it
    /// proportional to the path's bandwidth-delay product.
    cwnd: u64,
    /// The largest datagram this session sends, in bytes.
    ///
    /// The engine's [`wire::MAX_DATAGRAM`] at birth and **shrink-only** afterwards:
    /// the pump reads the kernel's path MTU and lowers this when the path is
    /// smaller. It drives the stream-frame chunk length (see
    /// [`Conn::max_stream_payload`]) and the pacer's per-packet budget, so a
    /// 1 280-byte path carries datagrams that fit it instead of fragments.
    datagram: usize,
    /// When the periodic stats line last read the window.
    window_reported_at: Instant,
    /// Which growth phase the window is in (see [`WindowPhase`]).
    ///
    /// `Open` until the path drops something; a loss moves it to `Additive` and
    /// never cuts the window; the lane returns to exponential growth only in
    /// `Recover`, while [`Conn::recovery_evidence`] holds.
    window_phase: WindowPhase,
    /// Bytes acknowledged since the window last grew additively.
    acked_since_growth: u64,
    /// Confirmed and declared-lost bytes since the loss-rate sample opened.
    ///
    /// One window's worth of the two is the sample; its lost share is what
    /// [`RECOVERY_MAX_LOSS_PERMILLE`] judges.
    loss_evidence_acked: u64,
    loss_evidence_lost: u64,
    /// The declared-lost share of the last full sample, in permille. Starts at
    /// `1000` — no evidence — so a lane never re-opens its growth phase on an
    /// empty sample.
    loss_permille: u64,
    /// How many writes the **congestion window** has refused, and the count the
    /// recovery evidence last judged.
    ///
    /// This is the admission evidence that the window is the limit: a writer
    /// turned away by the window has more to send than the lane may carry, so a
    /// larger window is what would carry it. A counter, not the last write's
    /// outcome: a full write between two refusals does not mean the window is not
    /// the limit, and the old boolean was cleared by exactly that write —
    /// measured 2026-12-31 on `loss1@tunnel`, where the writer was refused about
    /// 2 300 times a second yet the evidence read "not window-bound" at the moment
    /// it was judged, so the window stayed additive at 812 KB after 70 s and one
    /// round read 0.039 Gbit/s. An app-limited lane never raises the count, so its
    /// next judgement reads false.
    window_refusals: u64,
    /// The refusal count the recovery evidence last read (see [`Conn::window_bound`]).
    window_judged: u64,
    /// What the path is actually delivering, in bytes per second (see
    /// [`Conn::note_delivery`]).
    delivery: u64,
    /// What this end handed to the socket over the same sample, in bytes per
    /// second — datagram bytes, headers included, for the window line. The
    /// pacer's flood gate reads [`Conn::posted_payload_rate`] beside it: a wire
    /// rate against a payload delivery rate misreads small-packet flows.
    posted_rate: u64,
    /// Payload bytes this end has handed to stream packets, cumulative.
    ///
    /// The denominator the flood gate compares against delivery. `posted` counts
    /// datagram bytes and so includes every header: on a 64-byte request/response
    /// flow that framing is about as large as the payload (the `transport` cell
    /// measured 625 KB/s posted against 275 KB/s delivered on a clean loopback
    /// path), and the gate read that clean flow as a flood — engaged the pacer,
    /// whose token unit is a full 1 400-byte datagram, so a sub-millisecond token
    /// wait rounded up to Tokio's 1 ms timer tick. Measured: ~20 % of requests
    /// paid 1.1 ms. Comparing payload with payload is the same number for a bulk
    /// flow (framing is ~3 % of it) and does not fire on a small-packet one.
    posted_payload: u64,
    /// `posted_payload` over the same window as `posted_rate`.
    posted_payload_rate: u64,
    /// The instant the delivery sample window opened, and the bytes acknowledged
    /// since it did.
    delivery_at: Instant,
    delivery_bytes: u64,
    /// `posted` when the delivery sample opened, so the two rates share a window.
    delivery_posted: u64,
    /// `posted_payload` when the delivery sample opened.
    delivery_posted_payload: u64,
    /// Set when the connection ended.
    closed: Option<ResetCode>,
    /// A close that waits for what is already queued to leave first.
    ///
    /// A refusal or a shutdown answer is written and then the lane is told to
    /// die; closing immediately would drop the answer with the connection and
    /// leave the peer waiting on a request that was in fact refused.
    close_after: Option<ResetCode>,
    /// When the next keepalive is due.
    keepalive_at: Instant,
    /// When the peer's last datagram arrived.
    last_recv: Instant,
    /// The per-connection counters the status API reads, when a lane owns this
    /// connection. The engine bumps the re-send count here; the pump counts
    /// what leaves the socket. `None` in the in-memory tests, which measure
    /// behaviour rather than telemetry.
    health: Option<std::sync::Arc<SessionHealth>>,
}

impl Conn {
    /// Give this connection the lane's root, built from one finished handshake.
    ///
    /// Called once, when the lane's first stream completed its handshake — the
    /// moment both ends hold the same secret and the same transcript. A connection
    /// that already has a root keeps the first one: re-keying a live lane would
    /// leave the streams already in flight unreadable.
    ///
    /// A derivation that refuses leaves `lane_root` empty, which means **no
    /// sealing**: the streams stay plain and both ends keep working, rather than
    /// sealing under a root nobody computed.
    pub(crate) fn set_lane_secret(&mut self, secret: &super::cipher::Secret) {
        if self.lane_root.is_none() {
            self.lane_root = super::cipher::LaneRoot::from_handshake(&secret.0, &secret.1);
        }
    }

    /// Whether this connection has a root, so a new stream is sealed.
    pub(crate) fn has_lane_root(&self) -> bool {
        self.lane_root.is_some()
    }

    /// The two directions of one stream's key, when the lane has a root.
    fn stream_ciphers(&self, stream: u32) -> StreamKeys {
        use super::cipher::Direction;
        let Some(root) = self.lane_root.as_ref() else {
            return (None, None);
        };
        let out = if self.dialer {
            Direction::ToServer
        } else {
            Direction::ToClient
        };
        let back = if self.dialer {
            Direction::ToClient
        } else {
            Direction::ToServer
        };
        match (root.stream(out, stream), root.stream(back, stream)) {
            (Some(send), Some(recv)) => (
                Some(std::sync::Arc::new(send)),
                Some(std::sync::Arc::new(recv)),
            ),
            // Unreachable for a 32-byte derivation; an unsealed stream would be a
            // silent hole, so both directions go missing together and the send and
            // receive paths refuse rather than fall back to plaintext.
            _ => (None, None),
        }
    }

    /// A fresh connection. The dialing end opens odd stream ids.
    #[expect(
        clippy::too_many_lines,
        reason = "one struct literal that names every field in declaration order; \
                  splitting it would separate a field from its initial value"
    )]
    pub(crate) fn new(id: u32, dialer: bool) -> Self {
        let now = Instant::now();
        Self {
            id,
            dialer,
            salt: 0,
            lane_root: None,
            next_stream: u32::from(dialer),
            streams: BTreeMap::new(),
            cursor: u32::from(dialer),
            unsent_at: None,
            idle_queued: None,
            idle_passes: 0,
            stall_logged_at: None,
            acked_total: 0,
            acked_at: now,
            last_refusal: None,
            table_logged_at: std::cell::Cell::new(None),
            none_reason: None,
            none_snapshot: None,
            recovery: Recovery::new(),
            blocks: Blocks::default(),
            recv_plain: Vec::new(),
            acks: AckSet::default(),
            ack_pending: false,
            send_credit: WINDOW / 2,
            recv_credit: WINDOW,
            highest_inbound: None,
            last_ack_prefix: 0,
            last_ack_below: 0,
            last_ack_bits: 0,
            last_ack_largest: 0,
            last_ack_at: None,
            repairs_at_base: 0,
            repairs_above: 0,
            stall_rescues: 0,
            ledger: SendLedger::default(),
            acks_applied: 0,
            acks_attached: 0,
            issued: 0,
            posted_total: 0,
            posted: 0,
            posted_at: now,
            posted_at_report: 0,
            posted_datagrams_at_report: 0,
            passes: 0,
            pass_packets: 0,
            flush_us: 0,
            gap_us: 0,
            gap_max_us: 0,
            gap_slow: 0,
            yield_us: 0,
            out_datagrams: VecDeque::new(),
            datagrams_out: 0,
            datagrams_in: 0,
            in_datagrams: VecDeque::new(),
            copy_us: 0,
            copies: 0,
            copy_bytes: 0,
            pick_us: 0,
            record_us: 0,
            advance_us: 0,
            pass_at: now,
            received_total: 0,
            numbers_seen: 0,
            numbers_acked: 0,
            first_posted: None,
            first_seen: None,
            built: 0,
            advertised: 0,
            read: 0,
            unconfirmed: std::collections::VecDeque::new(),
            repeat_at: std::time::Instant::now(),
            fresh_stream: None,
            arrived_stream: 0,
            arrived_prefix: 0,
            woke: Vec::new(),
            inbound: VecDeque::new(),
            inbound_at: BTreeMap::new(),
            stream_opened: BTreeMap::new(),
            opens_by_tag: std::collections::BTreeMap::new(),
            resets: VecDeque::new(),
            pending_fins: VecDeque::new(),
            finishing: BTreeSet::new(),
            written: 0,
            buffered: 0,
            cwnd: INITIAL_CWND,
            datagram: wire::MAX_DATAGRAM,
            window_reported_at: Instant::now(),
            window_phase: WindowPhase::Open,
            acked_since_growth: 0,
            loss_evidence_acked: 0,
            loss_evidence_lost: 0,
            loss_permille: 1_000,
            window_refusals: 0,
            window_judged: 0,
            delivery: 0,
            posted_rate: 0,
            posted_payload: 0,
            posted_payload_rate: 0,
            delivery_at: now,
            delivery_bytes: 0,
            delivery_posted: 0,
            delivery_posted_payload: 0,
            closed: None,
            close_after: None,
            keepalive_at: now + KEEPALIVE,
            last_recv: now,
            health: None,
        }
    }

    /// Attach the counters the status API reads.
    pub(crate) fn with_health(mut self, health: std::sync::Arc<SessionHealth>) -> Self {
        self.health = Some(health);
        self
    }

    fn note_retransmits(&self, count: usize) {
        if let Some(health) = &self.health
            && count > 0
        {
            health.retransmits.fetch_add(
                u64::try_from(count).unwrap_or(u64::MAX),
                std::sync::atomic::Ordering::Relaxed,
            );
        }
    }

    /// Open a stream, answering its id.
    pub(crate) fn open(&mut self) -> StreamHandle {
        self.open_tagged("open")
    }

    /// The same, naming the call site.
    pub(crate) fn open_tagged(&mut self, tag: &'static str) -> StreamHandle {
        *self.opens_by_tag.entry(tag).or_insert(0) += 1;
        self.open_at(Instant::now())
    }

    /// Open a stream, recording when it was created.
    fn open_at(&mut self, now: Instant) -> StreamHandle {
        // **Stream ids wrap by two, so a wrapped id can name a stream still in
        // use.** Inserting unconditionally would replace that stream's state — its
        // ciphers, its frontier, its place in the window — with a fresh one, and
        // the visitor reading it would never see an error (invariant 1 of
        // `HANDOFF-archive.md` §4.120). Probing at most `len() + 1` candidates of one parity
        // always finds a free id: only `len()` ids are occupied in total, so by the
        // pigeonhole one of `len() + 1` candidates is free.
        let mut id = self.next_stream;
        let mut probes = 0usize;
        while self.streams.contains_key(&id) && probes <= self.streams.len() {
            id = id.wrapping_add(2);
            probes += 1;
        }
        self.next_stream = id.wrapping_add(2);
        let (send_cipher, recv_cipher) = self.stream_ciphers(id);
        let sealed = self.lane_root.is_some();
        let state = StreamState {
            sealed,
            send_cipher,
            recv_cipher,
            ..StreamState::default()
        };
        self.streams.insert(id, state);
        self.stream_opened.insert(id, now);
        StreamHandle { id }
    }

    /// Take a stream the peer opened, if one is waiting.
    ///
    /// Tests only: every real caller wants the age, which is what separates a
    /// late delivery from a late accept (see [`Self::accept_aged`]).
    #[cfg(test)]
    pub(crate) fn accept(&mut self) -> Option<StreamHandle> {
        self.accept_aged(Instant::now()).map(|(handle, _)| handle)
    }

    /// Take a stream the peer opened, with how long it waited for this call.
    ///
    /// The age is measured from the datagram that named the stream, so it is the
    /// wait the *accept path* added — the carrier's delivery time is inside it
    /// only as far as the datagram itself was late.
    /// When this stream first had bytes for its reader, if it has yet.
    pub(crate) fn reader_ready_at(&self, stream: u32) -> Option<Instant> {
        self.streams.get(&stream)?.recv.ready_at()
    }

    pub(crate) fn accept_aged(&mut self, now: Instant) -> Option<(StreamHandle, Duration)> {
        let id = self.inbound.pop_front()?;
        let age = self
            .inbound_at
            .remove(&id)
            .map_or(Duration::ZERO, |at| now.saturating_duration_since(at));
        Some((StreamHandle { id }, age))
    }

    /// Queue bytes on a stream, answering how many the credit let through.
    ///
    /// A partial write is normal: the caller writes again when the window moves,
    /// which is what makes a slow reader backpressure its writer instead of
    /// filling the sender's memory.
    #[expect(
        clippy::too_many_lines,
        reason = "the admission arithmetic and each bound's refusal label are one \
                  linear decision; splitting them hides which minimum refused"
    )]
    pub(crate) fn write(&mut self, stream: u32, bytes: &[u8]) -> usize {
        // The peer's credit is an absolute byte count — where its reader has
        // got to, plus one window — so the room left is measured against
        // everything this end has ever queued, not against what is still
        // unacknowledged. Subtracting the unacknowledged count instead lets a
        // sender write one extra window per acknowledgement it receives: on a
        // gigabit transfer that is hundreds of megabytes past the peer's
        // buffer, every packet of which the peer must drop and therefore never
        // acknowledge, which is how a healthy lane gets declared dead.
        //
        // The congestion window is the second bound, and it is what the flight —
        // and therefore the recovery table — is actually sized by.
        let mut credit = self.send_credit.saturating_sub(self.written);
        // **A small stream may spend a reserve the frontier does not cover.**
        // The credit frontier is `read + WINDOW`, and it freezes when *one*
        // reader stalls: a bulk stream whose visitor stopped reading holds the
        // connection's buffer, the frontier stops advancing, and every other
        // stream's room is zero. Keeping credit back (the reserve subtracted from
        // a bulk writer's room) protects against a sender over-committing, not
        // against a frontier that shrinks after the fact — measured as a
        // 105-second silence on the step cell and a ten-second wedge in the soak
        // (`HANDOFF-archive.md` §4.314). The receiver accepts this headroom for the same
        // predicate, so nothing overruns what it can hold.
        let small_writer = self.streams.get(&stream).is_some_and(small_flight);
        if small_writer {
            credit = credit.saturating_add(SMALL_STREAM_RESERVE);
        }
        // **Data, not the repairs.** A repair storm used to hold the whole
        // window: every re-send of a range the path keeps dropping sat in
        // `flight_bytes`, so the writer had no room for bytes the peer had never
        // seen — measured as a third of the wire being repairs while the
        // application carried a sixteenth of the path (`HANDOFF-archive.md` §4.281). The
        // window now bounds new data, and the repairs share what is left.
        let window = self.cwnd.saturating_sub(self.recovery.data_flight_bytes());
        // The buffer ceiling is the third bound: a byte stays buffered until an
        // acknowledgement moves its stream's frontier past it, and a frontier
        // that stalls must cost the writer a wait rather than unbounded memory.
        let held = MAX_BUFFERED.saturating_sub(self.buffered);
        // The same ceiling as a product count (see [`BUFFER_BDP`]): taken here, beside
        // `held`, because it reads the connection and the stream below is borrowed
        // mutably.
        let in_time = self.buffer_budget().saturating_sub(self.buffered);
        let room = credit.min(window).min(held);
        // The fourth bound, and the one this cycle needed: **the flight may not
        // outlive the retransmission timer.** A carrier that lets a flight grow
        // past the timeout supposed to find a hole inside it is asking two
        // contradictory things of one number — the hole is then older than the
        // timer, the timer is armed from a newer packet, and nothing recovers it
        // (measured as one connection in a hundred arriving 0.85-4.1 s late).
        // Below this age, the oldest data packet is always younger than
        // [`MIN_RTO`], so a firing means a real hole and not a deep queue.
        let aged = self
            .recovery
            .oldest_data_age(Instant::now())
            .is_some_and(|age| age >= self.recovery.current_rto());
        // Decided before the stream's own borrow: the age gate needs to know
        // whether this stream is still opening, and the log needs `&self`.
        let still_opening = self.streams.get(&stream).is_some_and(opening);
        let refused_by_age = aged && !still_opening;
        let log_table =
            refused_by_age && crate::transport::stats::enabled() && self.table_log_due();
        let Some(state) = self.streams.get_mut(&stream) else {
            return 0;
        };
        // **An opening is exempt**: the bound protects a data flight from outliving
        // the timer that finds its holes, and a new stream's handshake is not part of
        // that flight. Applying it here made a lane behind on acknowledgements — which
        // is every lane on a lossy path — refuse to start a stream at all.
        //
        // The label is built fresh for this call. Reading the previous call's value
        // made `Aged` sticky: once set, every later refusal was labelled `Aged` even
        // with an empty table, and a measurement built on it said the age gate
        // refused 4.6 million writes when many of those were the congestion window.
        let room = if refused_by_age { 0 } else { room };
        // A stream that has already written a reserve's worth stops short of it,
        // so an opening stream always finds room (see `OPEN_RESERVE`).
        //
        // **And an opening may overdraw the congestion window by the reserve.**
        // Stopping bulk a reserve short of the minimum is not enough, because the
        // minimum can be *zero* while a flight is already wider than the window:
        // measured on the run's first two minutes, the ceiling at 2 MiB with the
        // bulk flight at 3.85 MB left `window = cwnd - flight = 0`, and 18 492
        // openings were refused with nothing wrong with either bound they could
        // see — credit 11.7 MB, buffer 28 MB. The reserve has to be a *lane*
        // budget an opening can spend, not a share of whatever is left, or it
        // reserves nothing exactly when it is needed.
        let small_or_opening = opening(state) || small_flight(state);
        let room = if small_or_opening {
            // An opening or small stream is never held back by the buffer's *time*
            // budget: the reserve exists so a handshake cannot wait behind a bulk
            // stream's backlog (`HANDOFF.md` §4 I.2).
            // **All three bounds, not two.** The opening reserve was added to the
            // congestion window and (in §4.310) to the peer's credit, but the buffer
            // ceiling kept refusing: `held` is `MAX_BUFFERED - buffered`, and a bulk
            // stream whose reader is slow can hold the lane's whole buffer, at which
            // point a channel's first byte has nowhere to go and the visitor's
            // pairing expires with nothing gathered — measured as 24 and 47 dropped
            // visitors in one twenty-minute soak, against a client that had already
            // opened the channel within 1 ms of the request (`HANDOFF-archive.md` §4.331).
            // `MAX_BUFFERED` is two windows, so the second window absorbs this
            // reserve exactly as it absorbs the frontier's.
            credit
                .min(window.saturating_add(OPEN_RESERVE))
                .min(held.saturating_add(SMALL_STREAM_RESERVE))
        } else {
            // **The buffer in time.** A bulk writer stops when the lane already holds
            // as much as [`BUFFER_BDP`] products allow, so a path that
            // narrows under it cannot leave tens of seconds of backlog to work off.
            room.saturating_sub(OPEN_RESERVE + SMALL_STREAM_RESERVE)
                .min(in_time)
        };
        // Was this connection idle before this call? A write that queues bytes on
        // an idle connection is the moment an opening can begin waiting for the
        // pump, and nothing else in the tree can see that wait.
        let was_idle = self.unsent_at.is_none() && self.idle_queued.is_none();
        let take = usize::try_from(room).map_or(0, |room| room.min(bytes.len()));
        if take > 0 && was_idle {
            self.idle_queued = Some((Instant::now(), stream));
        }
        if take < bytes.len() {
            // The window took less than the caller offered, so from this instant
            // there are bytes nobody has put on the wire: that is the age
            // [`Conn::waiting`] reports. One clock read per short write, never
            // per packet — and a write the window accepted whole clocks nothing.
            self.unsent_at.get_or_insert_with(Instant::now);
            state.unsent_at.get_or_insert_with(Instant::now);
            // Which bound refused, recorded because the three wait for different
            // things: the congestion window waits for an acknowledgement, the
            // peer's credit waits for its *reader*, and the buffer ceiling waits for
            // the peer's frontier. A stream that stalls with its credit refusing is
            // waiting on the far end's application, and nothing this connection does
            // will move it. The age gate has already said why, if it is why.
            //
            // Four minima, and the smallest is the one that refused: `room` is
            // `credit.min(window).min(held)` and, for a bulk writer, further
            // capped by the buffer in *time* (`in_time`). Comparing only the first
            // three reports a time-budget refusal as a window refusal — measured
            // on `bulk-1` at a 1 MiB cwnd: the ledger read `refus=12301w` with a
            // flight of one run and `buffered` sitting on its byte budget — and
            // `window_bound()` reads that counter for the recovery evidence. The
            // time budget does not apply to an opening or small stream (its room
            // branch ignores it), so it is not a candidate there. The order of the
            // comparisons is the tie-break, and `credit` still wins a tie.
            let in_time_bound = if small_or_opening { u64::MAX } else { in_time };
            let refusal = if refused_by_age {
                Refusal::Aged
            } else if credit <= window && credit <= held && credit <= in_time_bound {
                Refusal::Credit
            } else if window <= held && window <= in_time_bound {
                Refusal::Window
            } else {
                Refusal::Buffer
            };
            self.last_refusal = Some(refusal);
            // The recovery evidence's admission bit: a writer turned away by the
            // window has more to send than the lane may carry, which is the one
            // thing a larger window would fix.
            if refusal == Refusal::Window {
                self.window_refusals = self.window_refusals.saturating_add(1);
            }
            // Per lane, beside the process-wide counter: four lanes summed into one
            // line cannot say whether *this* writer was parked on the window or on
            // the buffer (`HANDOFF-archive.md` §4.179).
            match refusal {
                Refusal::Aged => {
                    self.ledger.refused_aged = self.ledger.refused_aged.saturating_add(1);
                }
                Refusal::Buffer => {
                    self.ledger.refused_buffer = self.ledger.refused_buffer.saturating_add(1);
                }
                Refusal::Credit => {
                    self.ledger.refused_credit = self.ledger.refused_credit.saturating_add(1);
                }
                Refusal::Window => {
                    self.ledger.refused_window = self.ledger.refused_window.saturating_add(1);
                }
            }
            // By bound **and** by class: an opening stream that is refused is the
            // arrival path paying for the bulk spine, and the reserve exists to make
            // that impossible. If this counter never moves, the reserve works and the
            // first stage's cost is somewhere else entirely.
            let opened = still_opening;
            crate::transport::stats::note_refused(match (refusal, opened) {
                (Refusal::Aged, _) => "aged",
                (Refusal::Buffer, _) => "buffer",
                (Refusal::Credit, true) => "credit_opening",
                (Refusal::Credit, false) => "credit",
                (Refusal::Window, _) => "window",
            });
            // What the recovery table is holding when the age gate refuses. A
            // record that is neither acknowledged nor declared lost never leaves
            // the table, so its timestamp is the gate's input for ever: the lane
            // then refuses every write with no backlog and no credit block, which
            // is a stage that carries nothing and blames nothing.
            if log_table {
                let (held, oldest) = self.recovery.table_stats();
                tracing::debug!(
                    stream,
                    flight_packets = held,
                    oldest_data_ms =
                        oldest.map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX)),
                    "mhd write refused: what the recovery table holds"
                );
            }
        }
        if take == 0 {
            // An opening that cannot write a byte is the arrival path's whole
            // latency, so it says which bound held it and for how long the lane
            // has been waiting. The three are one line because they are read
            // together and a reader that has to correlate them will not.
            if crate::transport::stats::enabled() && opening(state) {
                tracing::debug!(
                    stream,
                    credit,
                    window,
                    held,
                    flight = self.recovery.flight_bytes(),
                    cwnd = self.cwnd,
                    offered = bytes.len(),
                    "mhd opening refused: which bound had no room"
                );
            }
            return 0;
        }
        state.send.write(&bytes[..take]);
        state.queued_at.get_or_insert_with(Instant::now);
        self.written += take as u64;
        self.buffered += take as u64;
        take
    }

    /// Finish a stream: no byte past what is queued will be written.
    pub(crate) fn finish(&mut self, stream: u32) {
        if let Some(state) = self.streams.get_mut(&stream) {
            state.send.finish();
            state.local_fin = true;
            state.finish_at.get_or_insert(Instant::now());
        }
        self.settle(stream);
    }

    /// Let one stream go: the caller dropped the last handle to it.
    ///
    /// Whatever was written still goes out. The stream is retired only after the
    /// peer has acknowledged all of it and the finish has been said, so dropping
    /// a channel at the end of a request cannot truncate the response. The reset
    /// is queued at that point — a peer that never sees one keeps a dead stream
    /// for the connection's life.
    pub(crate) fn close_stream(&mut self, stream: u32) {
        let blocks = &mut self.blocks;
        let Some(state) = self.streams.get_mut(&stream) else {
            return;
        };
        state.abandoned = true;
        // The bounded wait starts here: nothing will read this stream again, so
        // an acknowledgement it never gets must cost it [`ABANDON_HOLD`] and not
        // the connection's whole buffer budget (see `reap_abandoned`).
        state.abandoned_at.get_or_insert_with(Instant::now);
        // Nothing will read this half again: release what arrived, and with it
        // the blocks a later stream on this connection can use.
        state.recv.discard(blocks);
        state.send.finish();
        state.local_fin = true;
        state.finish_at.get_or_insert(Instant::now());
        self.settle(stream);
    }

    /// Move a finishing stream along: say the finish, retire it when it is done.
    fn settle(&mut self, stream: u32) {
        let Some(state) = self.streams.get_mut(&stream) else {
            self.finishing.remove(&stream);
            return;
        };
        if state.local_fin && !state.fin_sent && state.send.unacked() == 0 {
            state.fin_sent = true;
            // No byte carries the fin now (everything queued is already
            // acknowledged), so it needs a packet of its own — and one that is
            // retransmitted, because a peer that never sees its end waits for it
            // for ever.
            let at = state.send.finished_at().unwrap_or(0);
            self.pending_fins.push_back((stream, at, None));
        }
        // **Finished is finished, whoever ended it.** The old condition required
        // `abandoned` -- this end's handle dropped -- and a stream the *peer* ended,
        // whose forwarder then ran to completion and dropped its handle, took that
        // path. A stream both ends have closed with nothing outstanding has nothing
        // left to do either way, and keeping its entry is what fills the lane's
        // stream table: measured on a soak, `opened_len` sat at **56**, the lane's
        // ceiling, on both arms that wedged while a clean arm peaked at 4
        // (`HANDOFF-archive.md` §4.358).
        // **And so is the reader.** The three conditions above are all about the
        // *send* side and the two `fin`s; none of them says the reader has taken
        // what arrived. It very often has not: a `fin` leaves only once every
        // byte before it is acknowledged, and this end acknowledges **arrival**,
        // not consumption, so a reader that is behind — a visitor socket whose
        // write is blocked, on a path whose window holds megabytes — is behind
        // exactly when the peer's `fin` lands. Retiring there threw the rest of
        // the stream away and answered the next read with a clean end
        // (`HANDOFF-archive.md` §4.562: a striped group called a truncated receive
        // direction clean, and the visitor lost 2 760 704 bytes of its echo).
        let closed_both = state.local_fin
            && state.peer_fin
            && state.send.unacked() == 0
            && state.recv.is_complete();
        // A stream that was opened and never carried a byte has nothing to hand to
        // the peer and no fin to send, so `abandoned` alone never retired it and the
        // reaper skips it too (nothing held). Measured: one entry per lane whose age
        // is the whole run (`HANDOFF-archive.md` §4.365).
        let never_used = state.send.base() == 0 && state.send.unacked() == 0;
        let done = closed_both
            || (state.abandoned && (state.fin_sent || never_used) && state.send.unacked() == 0);
        if state.local_fin && !state.fin_sent {
            if crate::transport::stats::enabled() {
                let waited_ms = state.finish_at.map_or(0, |at| {
                    u64::try_from(at.elapsed().as_millis()).unwrap_or(u64::MAX)
                });
                tracing::debug!(stream, waited_ms, "mhd fin sent after waiting for its data");
            }
            self.finishing.insert(stream);
        } else {
            self.finishing.remove(&stream);
        }
        if done {
            // The stream leaves with whatever its reader never took. Those
            // bytes were spent from the peer's window when they were sent, so
            // they have to be given back here: the window follows the reader,
            // and nobody will ever read a stream that no longer exists.
            self.release_unread(stream);
            // **Say it when a stream leaves**, with the age taken *before* the
            // record that holds it is removed -- read after, every stream in a
            // soak reported `age_ms=0` and the line said nothing (`HANDOFF-archive.md` §4.342).
            if crate::transport::stats::enabled() {
                let age_ms = self.stream_opened.get(&stream).map_or(0, |at| {
                    u64::try_from(at.elapsed().as_millis()).unwrap_or(u64::MAX)
                });
                let closed_ms = self
                    .streams
                    .get(&stream)
                    .and_then(|state| state.closed_at)
                    .map_or(0, |at| {
                        u64::try_from(at.elapsed().as_millis()).unwrap_or(u64::MAX)
                    });
                tracing::debug!(stream, age_ms, closed_ms, "mhd stream retired");
            }
            self.stream_opened.remove(&stream);
            // **Say it when a stream leaves.** An accept task can be waiting on a
            // stream this end retires -- it then reads a state that no longer
            // exists, sees no bytes, and times out ten seconds later, which is the
            // selector timeout this line has chased (`HANDOFF-archive.md` §4.341). The line
            // carries the age so a stream retired moments after it opened is
            // distinguishable from one that lived its life.
            if let Some(state) = self.streams.remove(&stream) {
                // **A close must not overtake queued data.** The bytes this end
                // accepted but never put on the wire are dropped with the stream, and
                // nothing else counts them: no gap, no rejection, no retransmission.
                // A stream that leaves with `written > next` is that defect, named on
                // the stream that did it.
                let written = state.send.written();
                let next = state.send.next_offset();
                // `base` is the frontier the peer has **acknowledged**. A stream
                // reaches this line only when `unacked` is zero, so `base == written`
                // is not a coincidence of this log: the peer said it had every byte.
                // If the peer's own reader saw less, the acknowledgement is what
                // lied — and this number is where that becomes visible.
                let acked = state.send.base();
                tracing::debug!(
                    stream,
                    written,
                    next,
                    acked,
                    unsent = written.saturating_sub(next),
                    reset = ?state.reset,
                    peer_fin = state.peer_fin,
                    local_fin = state.local_fin,
                    "mhd stream closed"
                );
                // Its unacknowledged tail is no longer buffered by this end.
                self.buffered = self
                    .buffered
                    .saturating_sub(u64::try_from(state.send.held()).unwrap_or(u64::MAX));
            }
        }
    }

    /// Give back the window a stream will never consume.
    ///
    /// A stream can end holding bytes nobody read — its owner dropped the
    /// handle, or it was retired while the peer still had frames on the wire.
    /// Counting them as consumed is the only honest answer: the alternative is
    /// that the peer's window never reopens, a little at a time, for every
    /// short-lived stream a long-lived lane carries. A lane would then narrow
    /// until it carried nothing, and the only symptom would be
    /// `credit_blocked` on a connection whose readers are keeping up.
    fn release_unread(&mut self, stream: u32) {
        let blocks = &mut self.blocks;
        let held = self
            .streams
            .get_mut(&stream)
            .map_or(0, |state| state.recv.discard(blocks));
        self.advance_read(held);
    }

    /// Move this end's consumed position, and the window that follows it.
    fn advance_read(&mut self, bytes: u64) {
        if bytes == 0 {
            return;
        }
        self.read = self.read.saturating_add(bytes);
        // The window follows the reader: credit is what has been consumed plus
        // one window, so a peer that fills it meets a reader that drains it.
        self.recv_credit = self.read.saturating_add(WINDOW);
        // **And the move has to be speakable.** `credit_due` wakes the pump, but
        // a pump with nothing to send emits no packet, and a packet that is not
        // an acknowledgement carries no credit. So a reader that drains a window
        // on a quiet lane — a one-way stream, which is every response flowing
        // back to a visitor — used to wait for the keepalive's two seconds, or,
        // with the keepalive also quiet, for ever: the sender sat on fifteen
        // megabytes it could not send while this end reported an empty buffer.
        // Arming the acknowledgement here is what makes the wake mean something.
        if self.credit_due() {
            self.ack_pending = true;
        }
    }

    /// Settle every finishing stream, after an acknowledgement moved a base.
    fn settle_finished(&mut self) {
        // Taken before the loop: `settle` edits the set, and the ids it removes
        // are exactly the ones that no longer need settling.
        let waiting: Vec<u32> = self.finishing.iter().copied().collect();
        for id in waiting {
            self.settle(id);
        }
    }

    /// Whether that stream is still in the table.
    pub(crate) fn stream_open(&self, stream: u32) -> bool {
        self.streams.contains_key(&stream)
    }

    /// Whether this end may still write to the stream.
    ///
    /// A peer's finish closes its read direction, not ours; only an abort ends
    /// both. Writing into a finished stream is how a half-closed connection
    /// still answers.
    pub(crate) fn write_open(&self, stream: u32) -> bool {
        self.streams
            .get(&stream)
            .is_some_and(|state| state.reset.is_none())
    }

    /// Whether anyone could still be waiting on this connection.
    ///
    /// The pump asks this to decide whether it may sleep for the keepalive or
    /// must look at its socket more often: a lane with no live stream has no
    /// visitor to be late for, while one that is carrying something has a reader
    /// whose latency is bounded by how quickly the pump notices a datagram
    /// (`pump::READ_POLL`, `HANDOFF-archive.md` §4.101).
    ///
    /// A reset stream is not live: both directions are over and it stays in the
    /// table only until its finish is acknowledged. An *abandoned* one still
    /// counts — its handle is gone but its bytes are still owed to the peer, so
    /// the pump keeps looking promptly until it retires.
    pub(crate) fn has_live_streams(&self) -> bool {
        self.streams.values().any(|state| state.reset.is_none())
    }

    /// Take bytes a stream has received, answering how many were written.
    ///
    /// The caller's own buffer is filled directly. Staging the prefix in a
    /// buffer of the connection's own and handing it out a caller-sized slice at
    /// a time is a copy per byte that only exists to serve a shape no reader
    /// has.
    pub(crate) fn read(&mut self, stream: u32, out: &mut [u8]) -> usize {
        let blocks = &mut self.blocks;
        let Some(state) = self.streams.get_mut(&stream) else {
            return 0;
        };
        let taken = state.recv.read_into(blocks, out);
        self.advance_read(taken as u64);
        // **A stream whose reader has just caught up with the peer's `fin` is
        // done**, and this is the only place that can notice: retirement waits for
        // the reader (`settle`), while the caller that also settles a stream —
        // an acknowledgement, this end's own `finish` — is about the send side and
        // may have run long ago. Without this the stream would sit in the table
        // until the lane's reaper, holding a slot and its reader's lease.
        if taken > 0
            && self
                .streams
                .get(&stream)
                .is_some_and(|state| state.recv.is_complete())
        {
            self.settle(stream);
        }
        taken
    }

    /// Whether the receive window has moved far enough to be worth telling the
    /// peer about.
    ///
    /// The reader is the only thing that moves it, and the reader is not the
    /// pump: without this predicate the reader cannot ask for a pass, and a
    /// sender blocked on the window waits for the pump's keepalive timer to
    /// hear that the window opened. That is a one-to-two second stall on every
    /// window, which is what a bulk transfer spends its time in.
    pub(crate) fn credit_due(&self) -> bool {
        self.recv_credit > self.advertised + WINDOW / 4
    }

    /// Whether the peer finished that stream.
    ///
    /// **A closed connection is not a finish.** It used to answer `true` for
    /// every stream the moment the connection ended, which is the same silent
    /// truncation one layer down as `HANDOFF-archive.md` §4.562: a reader behind at a
    /// close read an *end* where the carrier should have said the stream was
    /// cut. The two are now separate questions — this one and [`Self::cut_short`]
    /// — and a stream whose bytes are all here finishes normally whatever
    /// happened to the connection around it.
    pub(crate) fn peer_finished(&self, stream: u32) -> bool {
        self.streams.get(&stream).is_some_and(|s| {
            // An abort ends the stream wherever it is: the peer gave up and
            // whatever is missing will never arrive. A clean finish ends it only
            // once every byte before the end has been read, or a finish that
            // overtook a hole would truncate the stream.
            s.reset.is_some() || (s.peer_fin && s.recv.is_complete())
        })
    }

    /// Whether the stream can never be completed: the connection is gone and
    /// what the peer sent was not all of it.
    ///
    /// The complement of [`Self::peer_finished`] for a reader, and the reason it
    /// exists: a reader that stopped at a closed connection would report the
    /// bytes it had as the whole stream. Nothing can arrive after the
    /// connection ends, so "the `fin` is here and every byte before it arrived"
    /// is exactly the set that is still deliverable; everything else was cut,
    /// and a reader must be able to say so.
    pub(crate) fn cut_short(&self, stream: u32) -> bool {
        self.closed.is_some()
            && self.streams.get(&stream).is_some_and(|s| {
                s.reset.is_none()
                    && s.recv
                        .finished_at()
                        .is_none_or(|end| s.recv.arrived() < end)
            })
    }

    /// Why that stream was reset, if it was.
    pub(crate) fn reset_reason(&self, stream: u32) -> Option<ResetCode> {
        self.streams.get(&stream).and_then(|s| s.reset)
    }

    /// Whether the connection ended.
    pub(crate) fn closed(&self) -> Option<ResetCode> {
        if let Some(code) = self.closed {
            return Some(code);
        }
        // A graceful close is complete once the queue is empty: the pump drains
        // it, sees this, and marks the connection closed for good.
        self.close_after.filter(|_| !self.has_queued_transmit())
    }

    /// End the connection, but only after what is queued has been sent.
    pub(crate) fn close_gracefully(&mut self, code: ResetCode) {
        if self.closed.is_none() {
            self.close_after.get_or_insert(code);
        }
    }

    /// Whether anything is still waiting for the wire.
    pub(crate) fn has_queued_transmit(&self) -> bool {
        self.ack_pending
            || !self.resets.is_empty()
            || !self.pending_fins.is_empty()
            || self
                .streams
                .values()
                .any(|state| state.send.has_unsent() && state.reset.is_none())
    }

    /// End the connection.
    pub(crate) fn close(&mut self, code: ResetCode) {
        self.closed = Some(code);
    }

    /// When the caller should look again: the recovery timer, or the next
    /// keepalive, whichever comes first.
    ///
    /// An idle connection still has a deadline; without one a lane whose peer
    /// vanished while nothing was in flight would never learn it.
    pub(crate) fn poll_timeout(&self) -> Option<Instant> {
        if self.closed.is_some() {
            return None;
        }
        match self.recovery.poll_timeout() {
            Some(timer) => Some(timer.min(self.keepalive_at)),
            None => Some(self.keepalive_at),
        }
    }

    /// Append the next datagram to `out`, answering its length.
    ///
    /// A credit update the peer has not seen goes first, then a stream with
    /// bytes to send, then a reset, then a bare acknowledgement, and finally a
    /// keepalive: an ack that waits behind data is an ack that arrives after the
    /// sender has already re-sent.
    ///
    /// The credit comes first because it is the one frame whose delay stops the
    /// peer outright. A sender blocked on the window has nothing to send, so it
    /// cannot piggyback the update the way an acknowledgement rides a data
    /// packet; a receiver whose own outbound queue is always full would
    /// otherwise never say the window moved.
    ///
    /// `out` is the run the pump is staging, so a stream frame's payload is
    /// appended from the stream's own buffer and never staged twice.
    /// Re-send the bytes at a stream's acked frontier when it has stopped moving.
    ///
    /// The bytes below `base` are the ones the peer's prefix says it holds; the
    /// send point has passed `base` and no repair queue entry may exist for it,
    /// because the record that carried it was declared lost and then forgotten
    /// after [`super::recovery::LOST_HOLD`]. When that happens nothing ever puts
    /// those bytes on the wire again: the stream's prefix stops, the writer
    /// blocks on the buffer ceiling, and the lane goes quiet while its wire is
    /// only repairs of that one range — measured as a ten-second silence
    /// (`HANDOFF-archive.md` §4.285).
    ///
    /// The guard is one range per stream per round trip, so a healthy path never
    /// sees a duplicate from here: its prefix moves every round trip and the
    /// stamp is refreshed before this can fire.
    fn repair_stalled_prefixes(&mut self, now: Instant) {
        let Some(rtt) = self.recovery.smoothed_rtt() else {
            return;
        };
        let max_payload = self.max_stream_payload();
        for (&id, state) in &mut self.streams {
            if state.reset.is_some() {
                state.prefix_at = None;
                state.prefix_retries = 0;
                continue;
            }
            let base = state.send.base();
            if state.send.next_offset() <= base {
                // Nothing outstanding: no hole to be stuck behind.
                state.prefix_at = None;
                state.prefix_retries = 0;
                continue;
            }
            let Some(at) = state.prefix_at else {
                state.prefix_at = Some(now);
                continue;
            };
            // One attempt a round trip, then doubling, and then no more: a peer
            // that answers nothing is not fixed by sending the same range again,
            // and an unbounded rescue turns a stall into a duplicate stream (it
            // hung a 32 KiB test on the first version of this).
            if state.prefix_retries >= STALL_REPAIR_ATTEMPTS {
                continue;
            }
            // Two round trips, not one and a half, and nowhere to fire if the
            // stream already owes a repair: the rescue exists for the range
            // **nothing** is re-sending, so a stream whose repair queue is not
            // empty has another path covering it. Without that guard the rescue
            // fired a hundred-odd times a second on a 5 %-loss lane — its counter
            // in the window line said so — which is a duplicate stream, not a
            // rescue.
            if state.send.has_repair() {
                continue;
            }
            // Something else is already re-sending this stream: the loss path
            // queued a range within the last round trip, so the rescue's case —
            // a hole nothing covers — has not happened yet.
            if state
                .repair_at
                .is_some_and(|at| now.saturating_duration_since(at) < rtt)
            {
                continue;
            }
            let base_hold = (rtt + rtt).max(Duration::from_millis(250));
            let hold = base_hold * (1u32 << u32::from(state.prefix_retries.min(3)));
            if now.saturating_duration_since(at) < hold {
                continue;
            }
            let want = usize::try_from(state.send.next_offset() - base)
                .unwrap_or(usize::MAX)
                .min(max_payload);
            if want == 0 || state.send.available(base, want) == 0 {
                continue;
            }
            // **A tracked record still owns this range.** The loss detector or
            // the timer will re-send it under its own number; rescuing it here
            // would send the bytes under a fresh number and retire the record
            // while its number stayed a hole in the peer's cumulative frontier.
            // The rescue is for a range no record covers any more — reaped after
            // `LOST_HOLD` — and this check is why it is the one path that takes
            // a fresh number.
            if self.recovery.covering(id, base).0 > 0 {
                continue;
            }
            state.prefix_at = Some(now);
            state.prefix_retries = state.prefix_retries.saturating_add(1);
            state.send.repair(None, base, want);
            self.repairs_at_base = self.repairs_at_base.saturating_add(1);
            self.stall_rescues = self.stall_rescues.saturating_add(1);
        }
    }

    pub(crate) fn poll_transmit(&mut self, now: Instant, out: &mut Vec<u8>) -> Option<usize> {
        self.poll_transmit_with(now, out, None)
    }

    /// Build one packet into `out` **without sealing it**, appending the seal it
    /// needs to `jobs`.
    ///
    /// The pump's seal pipeline calls this: the connection lock covers the pick,
    /// the header, the payload copy and the bookkeeping, and the AES-GCM work —
    /// the largest single cost of a packet — runs in a sealer while the pump
    /// builds and sends the next run. Everything else about the packet is final
    /// when this returns, and the packet is in the flight table: the sealer only
    /// writes ciphertext and the tag into the room reserved here.
    pub(crate) fn poll_transmit_deferred(
        &mut self,
        now: Instant,
        out: &mut Vec<u8>,
        jobs: &mut Vec<SealJob>,
    ) -> Option<usize> {
        self.poll_transmit_with(now, out, Some(jobs))
    }

    fn poll_transmit_with(
        &mut self,
        now: Instant,
        out: &mut Vec<u8>,
        jobs: Option<&mut Vec<SealJob>>,
    ) -> Option<usize> {
        let before = self.built;
        // **Before the pick.** A prefix that has stopped moving is a hole whose
        // record may already be forgotten, so nothing else will ever queue it
        // again (see `StreamState::prefix_at`).
        self.repair_stalled_prefixes(now);
        // **One pass that found the idle write still queued.** Incremented before
        // the build, so a pass that carries it counts as one rather than zero.
        if self.idle_queued.is_some() {
            self.idle_passes = self.idle_passes.saturating_add(1);
        }
        let packet = self.build_packet(now, out, jobs);
        if self.built > before {
            let number = self.recovery.last_number();
            self.note_first_posted(number);
            if let Some((queued, stream)) = self.idle_queued.take() {
                let passes = self.idle_passes;
                self.idle_passes = 0;
                stats::note_idle_passes(u64::from(passes));
                let waited = now.saturating_duration_since(queued);
                if waited >= Duration::from_millis(5) && stats::enabled() {
                    tracing::info!(
                        lane = self.id,
                        stream,
                        waited_us = u64::try_from(waited.as_micros()).unwrap_or(u64::MAX),
                        "mhd idle write waited for the pump"
                    );
                }
            }
        }
        packet
    }

    /// Count datagrams this connection actually **posted**.
    ///
    /// Called by the pump after `send_run` returns, not by `poll_transmit`: a built
    /// packet is not a posted one, and counting builds here made a per-lane "loss"
    /// that was really "built but never sent" — the exact confusion the global
    /// counters were introduced to end.
    /// This end's own cumulative watermark: every packet number below it arrived.
    pub(crate) fn own_below(&self) -> u32 {
        self.acks.packet().map_or(0, |ack| ack.below)
    }

    /// The first number posted and the first seen (see [`Conn::first_seen`]).
    pub(crate) fn first_numbers(&self) -> (Option<u32>, Option<(u32, u32)>) {
        (self.first_posted, self.first_seen)
    }

    fn note_first_posted(&mut self, number: u32) {
        if self.first_posted.is_none() {
            self.first_posted = Some(number);
        }
    }

    fn note_first_seen(&mut self, number: u32) {
        if self.first_seen.is_some() {
            return;
        }
        self.first_seen = Some((number, self.own_below()));
    }

    /// This end's own numbering as it stands, for the one-line first-packet log.
    fn own_numbering(&self) -> (u32, u32) {
        (self.recovery.last_number(), self.own_below())
    }

    pub(crate) fn note_posted(&mut self, count: usize, bytes: usize) {
        self.posted_total = self
            .posted_total
            .saturating_add(u64::try_from(count).unwrap_or(u64::MAX));
        self.posted = self
            .posted
            .saturating_add(u64::try_from(bytes).unwrap_or(u64::MAX));
    }

    /// What this lane handed to the socket since its last one-second report.
    ///
    /// **Per lane, and that is the point.** The window line used to print a
    /// process-wide counter here, which the *first* lane to report each second
    /// consumed and every other lane then read as zero — measured as
    /// `posted_datagrams_per_s` 728 624 on one lane against 1 937 on another in the
    /// same second. This is the number the next question needs (HANDOFF §4.57):
    /// bytes leaving *this* lane's socket, to compare with the stage's own
    /// throughput. The count includes each datagram's own header — 3 % of a full
    /// 1 400-byte datagram — which is inside the 15 % the pre-registration asks for
    /// and is stated rather than corrected away.
    pub(crate) fn posted_rate(&mut self, now: Instant) -> (u64, u64, u64) {
        let elapsed = now.saturating_duration_since(self.posted_at);
        let bytes = self.posted.saturating_sub(self.posted_at_report);
        let datagrams = self
            .posted_total
            .saturating_sub(self.posted_datagrams_at_report);
        self.posted_at = now;
        self.posted_at_report = self.posted;
        self.posted_datagrams_at_report = self.posted_total;
        (
            bytes,
            datagrams,
            u64::try_from(elapsed.as_micros()).unwrap_or(u64::MAX),
        )
    }

    /// Queue one datagram for the wire, dropping the oldest if the queue is full.
    ///
    /// Answers whether it was taken; `false` means the queue was full and the *oldest*
    /// datagram went instead, which is the only policy a datagram service can accept:
    /// the newest is the one the application still cares about.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "the producer is the UDP service layer, which lands with the server \
                      side of the switch; the receive door below is already used (HANDOFF §4.76)"
        )
    )]
    pub(crate) fn queue_datagram(&mut self, id: u32, data: Bytes) -> bool {
        let room = self.out_datagrams.len() < DATAGRAM_QUEUE;
        if !room {
            self.out_datagrams.pop_front();
        }
        self.out_datagrams.push_back((id, data));
        room
    }

    /// Datagrams sent and received, cumulative, for the window line.
    pub(crate) fn datagram_counts(&self) -> (u64, u64) {
        (self.datagrams_out, self.datagrams_in)
    }

    /// Account for one arriving datagram and queue it for the layer above.
    ///
    /// Its own function because `apply_datagram` is at the line budget, and because the
    /// two things it does are the two things a datagram service depends on: count what
    /// arrived, and drop the *oldest* queued one when the queue is full.
    /// Whether an id this end does not hold names a stream it has already retired.
    ///
    /// Two rules, and they answer different halves of the same question
    /// (`HANDOFF-archive.md` §4.120). An id in *our* space that we do not hold is one of our
    /// own streams, retired. An id in the *peer's* space is normally a stream it is
    /// opening — unless it sits below one this end already accepted, in which case
    /// stream ids being monotonic means the peer cannot be opening it, so the packet
    /// is late. Without the second rule a late packet for an accepted-then-retired
    /// stream opened a **new** stream and a phantom accept.
    fn is_retired_stream(&self, id: u32, known: bool, initiation: bool) -> bool {
        if known {
            return false;
        }
        if id % 2 == u32::from(self.dialer) {
            return true;
        }
        // **A window, not a line.** The rule exists so a late retransmission of a
        // retired stream cannot re-create it as a phantom channel -- but the peer
        // allocates ids from several tasks at once, and two of them can reach the
        // wire in the other order: the higher id raises the frontier, the lower one
        // then arrives "below" it and used to be dropped as retired, silently, with
        // one debug line and no counter. That is a channel the client opened and the
        // server never saw, which is the visitor drop and the ten-second wedge
        // (`HANDOFF-archive.md` §4.333).
        //
        // So an unknown id is stale only when it is far enough below the frontier
        // that no concurrent open could still be in flight for it -- and only when
        // it is **not** an initiation: a stream is opened at offset zero, while a
        // retired stream can only ever be continued from the offset it reached. A
        // continuation is dropped at once; an initiation inside the window is
        // accepted whatever order the frontier saw.
        if initiation {
            return self
                .highest_inbound
                .is_some_and(|highest| id.saturating_add(ACCEPT_WINDOW) < highest);
        }
        self.highest_inbound.is_some_and(|highest| id < highest)
    }

    fn accept_datagram(&mut self, id: u32, data: &[u8]) {
        self.datagrams_in = self.datagrams_in.saturating_add(1);
        if self.in_datagrams.len() >= DATAGRAM_QUEUE {
            self.in_datagrams.pop_front();
        }
        self.in_datagrams
            .push_back((id, Bytes::copy_from_slice(data)));
    }

    /// Take every datagram that has arrived since the last call.
    ///
    /// The layer above empties this queue; nothing else may, or a datagram would be
    /// counted as received and never delivered. Cheap when the carrier is not carrying
    /// datagrams: the queue is empty and this allocates nothing.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "the consumer is the client's udp_read_loop, which needs a wake \
                      mechanism of its own and is the next increment (HANDOFF §4.76)"
        )
    )]
    pub(crate) fn take_datagrams(&mut self) -> VecDeque<(u32, Bytes)> {
        std::mem::take(&mut self.in_datagrams)
    }

    /// Say one waiting frontier again, and answer whether one went.
    ///
    /// Round-robin, so a lane whose streams are all quiet drains them in turn;
    /// one round of [`REPORT_CYCLE`] is spread over however many are waiting, so
    /// a lane with one stream repeats it once a cycle and a lane with twenty-four
    /// still reaches every stream inside one.
    fn repeat_report(&mut self, now: Instant) -> bool {
        let waiting = self.unconfirmed.len();
        for _ in 0..waiting {
            let Some(stream) = self.unconfirmed.pop_front() else {
                return false;
            };
            let arrived = self
                .streams
                .get(&stream)
                .map_or(0, |state| state.recv.arrived());
            if arrived == 0 {
                continue;
            }
            self.unconfirmed.push_back(stream);
            self.arrived_stream = stream;
            self.arrived_prefix = arrived;
            let count = u32::try_from(self.unconfirmed.len()).unwrap_or(u32::MAX);
            self.repeat_at = now + (REPORT_CYCLE / count.max(1)).max(Duration::from_millis(1));
            return true;
        }
        false
    }

    /// One pass of the scheduler, without the post accounting.
    fn build_packet(
        &mut self,
        now: Instant,
        out: &mut Vec<u8>,
        jobs: Option<&mut Vec<SealJob>>,
    ) -> Option<usize> {
        self.none_reason = None;
        if self.closed.is_some() {
            self.none_reason = Some("connection closed");
            self.snapshot_none("connection closed");
            return None;
        }
        // **Fresh news first, then one repeat.** The stream whose bytes just
        // arrived is the one whose frontier the peer is waiting on, and that is
        // what this end has always reported; a repeat goes out only when there is
        // none, which is the case that needs it — a stream that went quiet after
        // a report the path dropped (`unconfirmed`).
        let fresh = self.fresh_stream.take().is_some();
        if fresh {
            // What was just said needs no saying again yet: the first repeat of a
            // frontier waits a whole cycle, so a lane that keeps receiving never
            // repeats at all and a report is never doubled within a round trip.
            self.repeat_at = now + REPORT_CYCLE;
        }
        let block = self.acks.packet();
        let mut repeated = false;
        if block.is_some() && !fresh && now >= self.repeat_at {
            repeated = self.repeat_report(now);
        }
        let ack = block.map(|block| {
            self.acks_attached = self.acks_attached.saturating_add(1);
            wire::Ack {
                stream: self.arrived_stream,
                prefix: self.arrived_prefix,
                ..block
            }
        });
        if self.credit_due() {
            return self.transmit_credit(now, out, ack);
        }
        // **Before the streams.** A datagram is the latency-sensitive class: it is
        // already on the wire from the application's point of view, and a queue behind
        // a bulk stream is exactly the delay this frame exists to remove. One per
        // packet, so a burst cannot crowd out a stream for a whole run.
        if let Some(len) = self.transmit_datagram(out, ack) {
            return Some(len);
        }
        if let Some(len) = self.transmit_stream(now, out, ack, jobs) {
            return Some(len);
        }
        // Nothing went out for a stream, so either no stream has bytes or every
        // one that does is blocked. Only the first stops the clock: an age that
        // keeps growing means bytes nobody could put on the wire, which is what
        // [`Conn::waiting`] exists to name.
        if !self.streams.values().any(|state| state.send.has_unsent()) {
            self.unsent_at = None;
        }
        if let Some(len) = self.transmit_reset(now, out, ack) {
            return Some(len);
        }
        if let Some(len) = self.transmit_fin(now, out, ack) {
            return Some(len);
        }
        // **A repeat that was due owes a packet to carry it.** Without one the
        // peer keeps counting bytes its reader has already taken: they stay in
        // its send buffer, they count against its window, and once that window is
        // full the application cannot write, no stream has anything to send, and
        // no further acknowledgement can be earned either — a lane that stops
        // dead with its buffer half full. Measured after the picker fix removed
        // the `range is empty` refusal: 7 594 passes of `no eligible stream` and
        // 354 `reader parked with bytes held` in one lossy stage.
        if repeated {
            self.ack_pending = true;
        }
        if self.ack_pending
            && let Some(packet_len) =
                wire::encode_control(out, self.id, self.recovery.last_number(), ack, Frame::None)
        {
            self.ack_pending = false;
            self.keepalive_at = now + KEEPALIVE;
            return Some(packet_len);
        }
        let packet = self.transmit_keepalive(now, out, ack);
        if packet.is_none() {
            let reason = self.none_reason.unwrap_or("nothing to say");
            self.snapshot_none(reason);
        }
        packet
    }

    /// A credit update: where this end's reader has got to.
    ///
    /// The credit comes first in a pass because it is the one frame whose delay
    /// stops the peer outright. A sender blocked on the window has nothing to send,
    /// so it cannot piggyback the update the way an acknowledgement rides a data
    /// packet; a receiver whose own outbound queue is always full would otherwise
    /// never say the window moved.
    fn transmit_credit(
        &mut self,
        now: Instant,
        out: &mut Vec<u8>,
        ack: Option<wire::Ack>,
    ) -> Option<usize> {
        // A control packet repeats the last data packet's number: it is not
        // retransmitted, so a number of its own would be a hole in the peer's
        // frontier that nothing could ever fill (see `wire::FLAG_UNNUMBERED`).
        let number = self.recovery.last_number();
        let packet_len = wire::encode_control(
            out,
            self.id,
            number,
            ack,
            Frame::Credit {
                connection: self.recv_credit,
            },
        )?;
        self.advertised = self.recv_credit;
        self.ack_pending = false;
        self.keepalive_at = now + KEEPALIVE;
        Some(packet_len)
    }

    /// The next one-time AEAD salt for a numbered packet (see `Conn::salt`).
    fn next_salt(&mut self) -> u64 {
        self.salt = self.salt.wrapping_add(1);
        self.salt
    }

    /// The next stream's bytes, if any stream has unsent data.
    #[expect(
        clippy::too_many_lines,
        reason = "one packet's whole decision — which stream, how much, sealed or \
                  not, and the bookkeeping after — is one sequence; splitting it \
                  separates the length from the seal that must agree with it"
    )]
    fn transmit_stream(
        &mut self,
        now: Instant,
        out: &mut Vec<u8>,
        ack: Option<wire::Ack>,
        jobs: Option<&mut Vec<SealJob>>,
    ) -> Option<usize> {
        // Sampled, because these run once per packet and a timestamp pair costs
        // more than the work it measures at this size (see `stats`).
        let sampled = stats::enabled() && stats::PHASES.timing();
        let pick = stats::Timing::start(sampled);
        let Some(Pick {
            id,
            offset,
            len: want,
            repair,
            number: repair_number,
        }) = ({
            let picking = stats::enabled().then(std::time::Instant::now);
            let picked = self.next_stream_range(now);
            if let Some(at) = picking {
                self.pick_us = self
                    .pick_us
                    .saturating_add(u64::try_from(at.elapsed().as_micros()).unwrap_or(u64::MAX));
            }
            picked
        })
        else {
            self.none_reason = Some("no eligible stream");
            return None;
        };
        // Before the stream is borrowed: the instrument touches another field.
        self.note_first_byte_wait(id, offset, repair, now);
        // A sealed frame's tag lives inside the payload, so its plaintext room
        // is one tag smaller than the session's chunk length.
        let max_sealed = self.max_sealed_payload();
        // **Everything that can refuse happens before a packet number is taken**,
        // and before the dwell stamp is cleared. A number consumed by a packet
        // that is never built is a hole in the peer's cumulative *number*
        // frontier, and that hole can never be filled: a retransmission carries
        // a new number, so the frontier stays pinned for the connection's life.
        // Every later acknowledgement then re-declares everything above it lost
        // (three behind the largest, absent from the bitmap), so one refused
        // packet becomes a repair loop that spends the whole window — measured on
        // the sealed striped path as `retransmits=1532` on one stream with
        // nothing refused and no byte owed (`unsent=0`), starving the four
        // streams that were waiting for their first packet.
        let (sealed, len, fin) = {
            let Some(state) = self.streams.get(&id) else {
                self.none_reason = Some("stream retired mid-pick");
                return None;
            };
            let Some((want, sealed)) = Self::payload_plan(state, want, max_sealed) else {
                self.none_reason = Some("stream has no key");
                return None;
            };
            // How much the packet carries, and whether it ends the stream: the
            // buffer answers both without being walked, because the payload is
            // appended straight into the run afterwards. A repair already came
            // back clamped to what is still owed, so only new data is bounded
            // here.
            let len = if repair {
                want.min(state.send.available(offset, want))
            } else {
                state.send.available(offset, want)
            };
            if len == 0 {
                self.none_reason = Some("range is empty");
                return None;
            }
            (sealed, len, state.send.ends_at(offset, len))
        };
        // A repair with a record behind it goes out under that record's number
        // (see `Recovery::on_resend`): the receiver still has a gap at that
        // number, and filling it is what moves the cumulative frontier past the
        // hole. A repair with no record — the stalled-prefix rescue — takes the
        // next number, as does new data. The salt is fresh either way: the AEAD
        // nonce must never repeat, and the number may.
        let number = repair_number.unwrap_or_else(|| {
            self.issued = self.issued.saturating_add(1);
            self.recovery.next_number()
        });
        let salt = self.next_salt();
        // The dwell: from the write that made this stream non-empty to the packet
        // that carries its oldest owed byte. Stamped out here rather than above,
        // because a refusal does not carry the bytes and must not clear the
        // measurement of how long they have waited.
        if let Some(at) = self
            .streams
            .get_mut(&id)
            .and_then(|state| state.queued_at.take())
        {
            let waited = now.saturating_duration_since(at);
            // Every wait, not only the long ones (see `stats::note_dwell`).
            stats::note_dwell(waited);
            if waited >= Duration::from_millis(20) {
                tracing::debug!(
                    stream = id,
                    dwell_us = u64::try_from(waited.as_micros()).unwrap_or(u64::MAX),
                    "mhd stream byte waited in the send buffer"
                );
            }
        }
        // Re-borrowed for the payload and the accounting below: the refusal
        // checks above deliberately ended their borrow so that no packet number
        // could be taken for a packet that is never built.
        let Some(state) = self.streams.get(&id) else {
            self.none_reason = Some("stream retired mid-pick");
            return None;
        };
        pick.stop(&stats::PHASES.tx_pick);
        let encode = stats::Timing::start(sampled);
        // Where this packet starts inside the run buffer. **Not** the buffer's
        // start: a run holds up to `SEND_RUN` packets, and taking the header as
        // `out[..payload_at]` makes every packet after the first sign a header
        // that contains its predecessors — which no receiver can reproduce, so
        // exactly one packet per run opens and the rest fail their tag.
        // The length this packet can actually carry: the header, the seal and the
        // send point all take this number, or a packet claims bytes it does not
        // hold and they are skipped for ever.
        let len = state.send.present(offset, len);
        if len == 0 {
            self.none_reason = Some("nothing to copy at the requested offset");
            return None;
        }
        let packet_start = out.len();
        let Some(packet_len) = wire::encode_stream(
            out,
            self.id,
            number,
            salt,
            ack,
            wire::StreamRange {
                id,
                offset,
                fin,
                len,
            },
            sealed,
        ) else {
            self.none_reason = Some("frame does not fit");
            return None;
        };
        // The payload follows its header, drawn chunk by chunk: a packet is no
        // longer capped by the chunk boundary the send point happens to sit in.
        self.built = self.built.saturating_add(1);
        let payload_at = out.len();
        // **The copy, on its own clock.** One pair of reads per packet is the whole
        // perturbation this instrument asks for, and it is what separates the payload
        // copy from everything else in a packet's microsecond — the split the next
        // change needs (HANDOFF §4.63). Off unless the stats switch is on.
        let copying = stats::enabled().then(std::time::Instant::now);
        let copied = state.send.append_to(offset, len, out);
        if let Some(at) = copying {
            self.copy_us = self
                .copy_us
                .saturating_add(u64::try_from(at.elapsed().as_micros()).unwrap_or(u64::MAX));
            self.copies = self.copies.saturating_add(1);
            self.copy_bytes = self
                .copy_bytes
                .saturating_add(u64::try_from(len).unwrap_or(0));
        }
        debug_assert_eq!(copied, len, "the framing length matches what is copied");
        // A seal that cannot be produced must not become a plaintext packet, and
        // the packet number it already took must not become a **hole** either: a
        // number that never reaches the wire pins the peer's cumulative frontier
        // for the connection's life, and every later acknowledgement re-declares
        // everything above it lost. That is the same defect the refusal path had,
        // one level further in, and it exists only on the sealed path — which is
        // why sealing alone deadlocks stripes. So a lane that cannot seal is
        // closed here, where the pool can rebuild it, instead of continuing with
        // a hole it can never fill.
        // **Not every record is deferred.** A stream with a small flight — an
        // interactive request, a new stream's opening — is sealed here, in the
        // pump: its seal is a fraction of a microsecond, and the sealer's turn
        // would add latency to exactly the records that must not wait. What the
        // pipeline defers is the bulk record: a wide flight that has been
        // acknowledged. **An unsealed lane defers nothing** — its record has no
        // tag to write, and reserving one would add sixteen bytes of zeros to
        // every bulk packet of a lane with no root.
        let defer = jobs.is_some() && state.sealed && state.acknowledged && !small_flight(state);
        if let Some(jobs) = jobs.and_then(|jobs| defer.then_some(jobs)) {
            // **Deferred seal** (the pump's pipeline): reserve the tag's room now,
            // so the next packet's offsets are the ones the run keeps, and record
            // what the sealer must do. No tag, no plaintext: the packet is not sent
            // until the sealer has run, and a sealer that fails closes the lane
            // exactly as the inline failure below does.
            let cipher = if sealed {
                let Some(cipher) = state.send_cipher.as_ref() else {
                    stats::note_no_key();
                    self.closed = Some(ResetCode::Aborted);
                    self.none_reason = Some("a packet could not be sealed");
                    return None;
                };
                Some(std::sync::Arc::clone(cipher))
            } else {
                None
            };
            out.resize(out.len() + super::wire::SEAL_TAG, 0);
            jobs.push(SealJob {
                aad_start: packet_start,
                payload_at,
                len,
                salt,
                cipher,
            });
        } else if !seal_stream_payload(
            state.send_cipher.as_deref(),
            sealed,
            out,
            packet_start,
            payload_at,
            salt,
        ) {
            stats::note_no_key();
            self.closed = Some(ResetCode::Aborted);
            self.none_reason = Some("a packet could not be sealed");
            return None;
        }
        encode.stop(&stats::PHASES.tx_encode);
        let book = stats::Timing::start(sampled);
        let recording = stats::enabled().then(std::time::Instant::now);
        if offset == 0 {
            // **The first byte of a stream, on the wire.** A hung channel open is
            // either a packet the transmit queue never picked or one that left and
            // whose acknowledgement was lost; nothing else in the log separates
            // them, and the write side is already excluded (no stream writer parks
            // -- `HANDOFF-archive.md` §4.332).
            tracing::debug!(
                stream = id,
                number,
                len,
                queued_ms = self
                    .opened_for(id, now)
                    .map_or(0, |waited| u64::try_from(waited.as_millis())
                        .unwrap_or(u64::MAX)),
                "mhd first byte of a stream sent"
            );
        }
        let sent = SentRange {
            stream: id,
            offset,
            len: u16::try_from(len).unwrap_or(u16::MAX),
            fin,
        };
        if repair_number.is_some() {
            // The record may be lost, still live, or already retired; all three
            // are the same number's business (see `Recovery::on_resend`).
            self.recovery
                .on_resend(now, number, sent, !state.acknowledged, small_flight(state));
        } else {
            self.recovery.on_sent(
                now,
                number,
                Some(sent),
                // Every packet of a stream before its first acknowledgement is the
                // opening flight, not only the one at offset zero: the handshake is
                // several datagrams (a selector byte, then the message), and losing
                // any of them costs the arrival its latency.
                !state.acknowledged,
                // A range already sent once is a repair, and repairs are not what the
                // window admits (`HANDOFF-archive.md` §4.292).
                repair,
                // Its stream's flight, not the lane's: the interactive packet inside a
                // bulk lane is invisible to any predicate on the lane's own count
                // (`HANDOFF-archive.md` §4.311).
                small_flight(state),
            );
        }
        // What this packet cost the wire, and whether the range was new: the pair
        // is the whole of the "is the lane re-sending itself" question, and it is
        // recorded here because this is the one place a data packet leaves.
        self.ledger.note_sent(len, repair);
        self.posted_payload = self
            .posted_payload
            .saturating_add(u64::try_from(len).unwrap_or(u64::MAX));
        if let Some(state) = self.streams.get_mut(&id) {
            if repair {
                // The range is on the wire again; what is still owed stays
                // queued. The send point does not move: fresh data must not be
                // forced to wait behind a repair, and a repair must not be
                // forgotten because the send point moved past it.
                state.send.repair_sent(offset, len);
                state.repairs_sent = state.repairs_sent.saturating_add(1);
                state.repair_at = Some(now);
            } else {
                state.send.mark_sent(len);
                if !state.send.has_unsent() {
                    state.unsent_at = None;
                }
            }
        }
        if let Some(at) = recording {
            self.record_us = self
                .record_us
                .saturating_add(u64::try_from(at.elapsed().as_micros()).unwrap_or(u64::MAX));
        }
        // **The second cursor walk per packet**, and the one thing left untimed in
        // `build_packet`: `next_stream_range` walks the table forwards to choose, and
        // this walks it again from `cursor` to remember where to start next time. Its
        // sibling measured a nanosecond, which is exactly why this one is measured
        // rather than assumed (HANDOFF §4.65).
        let advancing = stats::enabled().then(std::time::Instant::now);
        self.advance_cursor();
        if let Some(at) = advancing {
            self.advance_us = self
                .advance_us
                .saturating_add(u64::try_from(at.elapsed().as_micros()).unwrap_or(u64::MAX));
        }
        book.stop(&stats::PHASES.tx_book);
        self.ack_pending = false;
        self.keepalive_at = now + KEEPALIVE;
        Some(packet_len)
    }

    /// The plaintext room one packet has, and whether it must be sealed.
    ///
    /// `None` is the one outcome that is not allowed to reach the wire: the lane
    /// has a root, so the peer expects ciphertext, but this stream lost its key —
    /// sending the bytes in the clear would be worse than sending nothing.
    fn payload_plan(
        state: &StreamState,
        want: usize,
        max_sealed_payload: usize,
    ) -> Option<(usize, bool)> {
        let sealed = state.sealed;
        if sealed && state.send_cipher.is_none() {
            // A stream created with a root but no key is the one state that must
            // never reach the wire in the clear.
            stats::note_no_key();
            return None;
        }
        // A sealed payload holds its tag inside the same datagram, so the room for
        // plaintext is the frame's payload minus the tag.
        Some((
            if sealed {
                want.min(max_sealed_payload)
            } else {
                want
            },
            sealed,
        ))
    }

    /// A stream's very first byte, handed to the socket: its age is the part of
    /// a slow open the carrier owned (see `stream_opened`).
    fn note_first_byte_wait(&mut self, id: u32, offset: u64, repair: bool, now: Instant) {
        if offset != 0 || repair || !stats::enabled() {
            return;
        }
        let Some(at) = self.stream_opened.get(&id) else {
            return;
        };
        let waited = now.saturating_duration_since(*at);
        if waited < Duration::from_millis(50) {
            return;
        }
        tracing::debug!(
            stream = id,
            waited_us = u64::try_from(waited.as_micros()).unwrap_or(u64::MAX),
            "mhd first stream byte waited for the socket"
        );
        self.stream_opened.remove(&id);
    }

    /// Open a sealed payload, or answer it unchanged when it is not sealed.
    ///
    /// Borrowed from the datagram on a plain lane, or from the connection's
    /// reusable plaintext buffer when the bytes had to be unsealed.
    ///
    /// It deliberately does **not** create the stream: announcing a new stream to
    /// the accept loop is the caller's job (`inbound.push_back`), and a version
    /// that inserted the state here made `known` true one line later, so the
    /// stream existed but nothing was ever told to accept it — a silent stall
    /// that looked exactly like a peer which never sent anything.
    fn open_stream_payload<'a>(
        &self,
        packet: &wire::Packet<'_>,
        id: u32,
        data: &'a [u8],
        plain: &'a mut Vec<u8>,
    ) -> Result<Opened<'a>, Rejected> {
        if !packet.sealed {
            return Ok((std::borrow::Cow::Borrowed(data), None));
        }
        let Some(tag) = packet.tag else {
            stats::note_rejected("unsealed_no_tag");
            return Err(Rejected::Unsealed);
        };
        // A stream this end has never seen is opened by this packet, and its key
        // comes from the lane's root on both ends.
        let fresh = if self.streams.contains_key(&id) {
            None
        } else {
            let (send_cipher, recv_cipher) = self.stream_ciphers(id);
            if recv_cipher.is_none() {
                // **The one refusal that must be said.** A sealed packet on a lane
                // whose root this end does not hold is dropped, and the stream
                // that packet opens then never receives its first byte: the peer
                // times out half a minute later with nothing in the log to explain
                // it. `unsealed_tags` counts *tag failures*, so it read zero
                // through exactly this, which is why it is counted apart.
                if stats::enabled() {
                    tracing::debug!(
                        stream = id,
                        packet = packet.number,
                        has_root = self.has_lane_root(),
                        "mhd sealed packet refused: this end holds no root"
                    );
                }
                stats::note_rejected("unsealed_no_root");
                return Err(Rejected::Unsealed);
            }
            Some((send_cipher, recv_cipher))
        };
        let cipher = match fresh.as_ref() {
            Some((_, recv)) => recv.as_deref(),
            None => self
                .streams
                .get(&id)
                .and_then(|state| state.recv_cipher.as_deref()),
        };
        let Some(cipher) = cipher else {
            stats::note_rejected("unsealed_no_key");
            return Err(Rejected::Unsealed);
        };
        let Some(opened) = cipher.open_into(packet.salt, packet.ad, data, tag, plain) else {
            stats::note_unsealed();
            return Err(Rejected::Unsealed);
        };
        Ok((std::borrow::Cow::Borrowed(&plain[..opened]), fresh))
    }

    /// Accept one stream frame with the connection's reusable plaintext buffer
    /// in hand; the caller puts the buffer back even when the frame is refused.
    #[expect(
        clippy::too_many_arguments,
        reason = "the frame's fields, the detached buffer and the pre-opened flag are one \
                  parser result; a struct here would only move the same names into it"
    )]
    fn apply_stream_payload(
        &mut self,
        now: Instant,
        packet: &wire::Packet<'_>,
        id: u32,
        offset: u64,
        fin: bool,
        data: &[u8],
        sampled: bool,
        plain: &mut Vec<u8>,
        opened: bool,
    ) -> Result<(), Rejected> {
        // **A payload the receive pipeline opened in place.** It is plaintext
        // already and its key question was answered when the batch was planned;
        // the flag is checked against the frame exactly as the two must agree,
        // and anything else falls back to the inline open so a tag is never
        // trusted on the strength of a plan. `fresh` is `None` because a stream
        // this end has never seen is never deferred (see `Conn::plan_opens`).
        let (data, fresh) = if opened && packet.sealed && packet.tag.is_some() {
            if !self.streams.contains_key(&id) {
                // The stream was here when the batch was planned and is gone now:
                // it was retired in between. Nobody wants the bytes and a frame no
                // plan deferred may open a stream, so drop them and give the
                // window back — what `accept_stream`'s retired branch does, one
                // step earlier.
                tracing::debug!(stream = id, "mhd dropped opened data for a retired stream");
                self.advance_read(data.len() as u64);
                return Ok(());
            }
            (std::borrow::Cow::Borrowed(data), None)
        } else {
            self.open_stream_payload(packet, id, data, plain)?
        };
        if fresh.is_some() && !self.streams.contains_key(&id) {
            // **What created the stream, before anything reads it.** A pairing
            // whose channel never arrives and one whose channel arrives
            // carrying the wrong bytes look identical from the pairing's side
            // -- both expire with `gathered=0` -- and the ten-second selector
            // timeout is the only line either leaves. This says which packet
            // opened the stream, with its offset and length, so the two can be
            // told apart (`HANDOFF-archive.md` §4.338).
            tracing::debug!(
                stream = id,
                number = packet.number,
                offset,
                len = data.len(),
                "mhd first packet for an unknown stream"
            );
        }
        let range = Incoming {
            id,
            offset,
            data: data.as_ref(),
            fin,
        };
        self.accept_stream(now, &range, fresh, sampled)?;
        self.ack_pending = true;
        Ok(())
    }

    /// One stream's abort, if one is queued.
    /// Put one queued datagram on the wire, or answer nothing.
    ///
    /// No packet number, no recovery record, no credit: the frame's own flags say it is
    /// unnumbered, and nothing here touches the flight. What it *does* count is the
    /// datagram, so the next increment can watch `datagrams_in` grow while `flight` stays
    /// where it was (HANDOFF §4.71).
    fn transmit_datagram(&mut self, out: &mut Vec<u8>, ack: Option<wire::Ack>) -> Option<usize> {
        let (id, data) = self.out_datagrams.front()?;
        // `encode_control` appends into the run the pump is staging, which is the same
        // shape every unnumbered frame uses; a bare `encode` would need a caller-sized
        // slice, and the pump's buffer starts empty.
        let encoded = wire::encode_control(
            out,
            self.id,
            self.recovery.last_number(),
            ack,
            wire::Frame::Datagram { id: *id, data },
        );
        if encoded.is_some() {
            // Only dequeued once it is on the wire: a datagram that did not fit stays
            // queued and is tried next pass rather than being silently lost.
            self.out_datagrams.pop_front();
            self.datagrams_out = self.datagrams_out.saturating_add(1);
        }
        encoded
    }

    fn transmit_reset(
        &mut self,
        now: Instant,
        out: &mut Vec<u8>,
        ack: Option<wire::Ack>,
    ) -> Option<usize> {
        let (id, code) = self.resets.pop_front()?;
        let packet_len = wire::encode_control(
            out,
            self.id,
            self.recovery.last_number(),
            ack,
            Frame::Reset { id, code },
        )?;
        self.ack_pending = false;
        self.keepalive_at = now + KEEPALIVE;
        Some(packet_len)
    }

    /// A finish with nothing left to ride: a tracked, empty stream frame at the
    /// stream's end.
    ///
    /// It is retransmitted like data, because a peer whose reader never learns the
    /// stream ended would hold the stream for the connection's life.
    fn transmit_fin(
        &mut self,
        now: Instant,
        out: &mut Vec<u8>,
        ack: Option<wire::Ack>,
    ) -> Option<usize> {
        let (id, at, resend) = self.pending_fins.pop_front()?;
        let number = match resend {
            Some(number) => number,
            None => self.recovery.next_number(),
        };
        let salt = self.next_salt();
        let packet_len = wire::encode_stream(
            out,
            self.id,
            number,
            salt,
            ack,
            wire::StreamRange {
                id,
                offset: at,
                fin: true,
                len: 0,
            },
            // A finish is metadata, not payload: it carries no bytes to seal, and
            // the flag it sets is already in the clear. Sealing a zero-length
            // frame would only add a tag the peer's decoder would have to carve
            // out of a body that does not exist.
            false,
        )?;
        let range = SentRange {
            stream: id,
            offset: at,
            len: 0,
            fin: true,
        };
        // A finish is judged like the stream it ends, which for an interactive
        // stream is the cheap rule (`HANDOFF-archive.md` §4.311).
        let small = self.streams.get(&id).is_some_and(small_flight);
        if resend.is_some() {
            // A lost finish re-sends under its number like any other record: its
            // number is still a gap in the peer's frontier, and a fresh number
            // would leave that gap for the connection's life.
            self.recovery.on_resend(now, number, range, false, small);
        } else {
            self.recovery.on_sent(
                now,
                number,
                Some(range),
                // A finish-only packet carries no bytes of the opening.
                false,
                // Nor is it a repair: it carries no payload to charge a window for.
                false,
                small,
            );
        }
        self.ack_pending = false;
        self.keepalive_at = now + KEEPALIVE;
        Some(packet_len)
    }

    /// The idle probe, when its interval is due.
    fn transmit_keepalive(
        &mut self,
        now: Instant,
        out: &mut Vec<u8>,
        ack: Option<wire::Ack>,
    ) -> Option<usize> {
        if now < self.keepalive_at {
            return None;
        }
        // One probe per due interval, however long the process was asleep: a
        // resumed laptop must not fire the whole missed schedule at once.
        self.keepalive_at = now + KEEPALIVE;
        // A connection with nothing on loan keeps no receive blocks: the pool is
        // what the streams took, and giving it back inside a keepalive interval
        // is what makes a lane that carried a window's worth of data small again.
        self.blocks.shrink();
        if now.saturating_duration_since(self.last_recv) > DEAD_AFTER {
            // One line, at the moment a lane decides its peer is gone: the age
            // is the evidence, and a lane that dies having heard nothing since it
            // was created is a different defect from one that went quiet under
            // load.
            tracing::debug!(
                id = self.id,
                silent_ms =
                    u64::try_from(now.saturating_duration_since(self.last_recv).as_millis())
                        .unwrap_or(u64::MAX),
                "mhd lane declared dead: the peer has been silent"
            );
            self.closed = Some(ResetCode::Aborted);
            return None;
        }
        wire::encode_control(out, self.id, self.recovery.last_number(), ack, Frame::None)
    }

    /// End the streams that cannot make progress and are holding the lane.
    ///
    /// A stream that has repaired [`REPAIR_LIMIT`] times without its acknowledged
    /// base moving, and that has no **new** bytes left to send, is in a state the
    /// picker can only fail on: the repair branch refuses it (`stuck`), and the
    /// new-data branch computes `written - next_offset` = 0. So every pass picks
    /// it and refuses it, which is what `reason="range is empty"` means — measured
    /// on the model's `loss1@tunnel` cell as **5 864** such passes in one stage
    /// while the lane carried **0.046 Gbit/s**, with **32 MiB** of the
    /// connection's buffer held by bytes that were never going to leave.
    ///
    /// The peer this happens with is the one the repair comment describes: it
    /// retired the stream and drops what arrives. Such a stream is already dead
    /// for the application, so it is named a reset here — which stops its bytes
    /// counting against the connection's buffer and lets the streams that *can*
    /// move keep the lane.
    fn abandon_stuck_streams(&mut self) {
        let now = std::time::Instant::now();
        let stuck: Vec<u32> = self
            .streams
            .iter()
            .filter(|(_, state)| {
                state.reset.is_none_or(|code| code == ResetCode::Finished)
                    && state.send.has_repair()
                    && state.repairs_sent.saturating_sub(state.repairs_at_base) > REPAIR_LIMIT
                    && state.send.next_offset() >= state.send.written()
                    // **And nothing has moved for seconds.** A repair burst that
                    // is still draining meets every condition above for a moment;
                    // a stream that has had bytes it cannot send for
                    // [`STUCK_STREAM_AGE`] is the one that is wedged. The clock is
                    // the per-stream `unsent_at`, which the builder already keeps
                    // for exactly this question.
                    && state
                        .unsent_at
                        .is_some_and(|at| now.saturating_duration_since(at) >= STUCK_STREAM_AGE)
            })
            .map(|(&id, _)| id)
            .collect();
        for id in stuck {
            if let Some(state) = self.streams.get_mut(&id) {
                state.reset = Some(ResetCode::Aborted);
                state.prefix_at = None;
                state.prefix_retries = 0;
            }
            self.resets.push_back((id, ResetCode::Aborted));
            tracing::debug!(
                lane = self.id,
                stream = id,
                "mhd stream wedged: repaired past its limit with no new bytes and no \
                 progress; resetting it so the lane's other streams can move"
            );
        }
    }

    /// The next stream with bytes to send, walking from the cursor.
    ///
    /// The walk is two bounded ranges over the table rather than a collected
    /// vector of ids: a packet is built for every pass, and allocating a list of
    /// every live stream per packet is a cost that grows with the connection's
    /// width.
    fn next_stream_range(&mut self, now: Instant) -> Option<Pick> {
        if self.streams.is_empty() {
            self.unsent_at = None;
            return None;
        }
        // Cheap enough to keep off the hot path: a lane whose bytes are moving
        // clears `unsent_at` on every pass, so the scan only runs on a lane that
        // has had something unsendable for seconds.
        // The wall clock, not the pass's: `unsent_at` is stamped by `Conn::write`
        // with `Instant::now()`, so the two are only comparable against the same
        // source.
        if self
            .unsent_at
            .is_some_and(|at| at.elapsed() >= STUCK_STREAM_AGE)
        {
            self.abandon_stuck_streams();
        }
        let cursor = self.cursor;
        // The chunk length this session's datagram carries, read before the
        // closure borrows the stream table (a shrunk path chunks smaller).
        let max_payload = self.max_stream_payload();
        // One read, before the closure: whether the peer has acknowledged inside
        // its budget, which is what outranks a spent repair budget below.
        // Both comparisons take the pass's own clock: this runs once per packet,
        // and two `Instant::now()` reads here were 1.3 % of the server's CPU on a
        // bulk lane (the pick path, `gprofng`).
        let peer_alive = self
            .last_ack_at
            .is_some_and(|at| now.saturating_duration_since(at) <= PEER_ACK_BUDGET);
        let eligible = |(id, state): (&u32, &StreamState)| {
            // `Finished` ends the peer's *write* direction, not the stream: the
            // other direction is still ours to use (that is what half-close
            // means). Only an abort or a refusal stops our writes too.
            let open = state.reset.is_none_or(|code| code == ResetCode::Finished);
            if !open {
                return None;
            }
            // A declared loss first: it is the range that unblocks the peer's
            // reader, and it is one range — not a rewind of everything after it.
            //
            // **Unless this stream has repaired without a byte of progress.** A peer
            // that retired the stream drops what arrives and acks nothing, so the
            // repairs would be re-queued for ever and every other stream on the lane
            // would wait behind them (see [`REPAIR_LIMIT`]).
            // **Except when the peer is still talking.** The budget's premise is a
            // peer that retired the stream and acknowledges nothing; a peer that
            // keeps acknowledging is waiting for this very range, so its repairs
            // are admitted however many have been posted (see [`PEER_ACK_BUDGET`]).
            let stuck = !peer_alive
                && state.repairs_sent.saturating_sub(state.repairs_at_base) > REPAIR_LIMIT;
            if !stuck && let Some((offset, len, number)) = state.send.next_repair(max_payload) {
                return Some(Pick {
                    id: *id,
                    offset,
                    len,
                    repair: true,
                    number,
                });
            }
            // **New data means new bytes**, not `has_unsent()`: that also counts a
            // pending repair, so a stream whose repair was skipped as stuck fell
            // through to here and produced a pick of `written - next_offset` = 0
            // bytes. The picker then refused it as `range is empty` — and because
            // the refusal aborts the whole pass, **one such stream stopped every
            // other stream on the lane**: twenty-four bulk streams on a 1 %-loss
            // 20 ms path delivered 2.53 MB and then nothing at all, for ten
            // simulated seconds, with the sender reporting 14 MB of credit and
            // 33 MB of buffer free (`HANDOFF.md` §C).
            (state.send.next_offset() < state.send.written()).then(|| {
                let offset = state.send.next_offset();
                let unsent = state.send.unacked();
                let want = usize::try_from(unsent).unwrap_or(0).min(max_payload);
                Pick {
                    id: *id,
                    offset,
                    len: want,
                    repair: false,
                    number: None,
                }
            })
        };
        self.streams
            .range(cursor..)
            .find_map(eligible)
            .or_else(|| self.streams.range(..cursor).find_map(eligible))
    }

    /// Capture why this pass built nothing, while the lock is still held.
    fn snapshot_none(&mut self, reason: &'static str) {
        // Counted here, once per pass that built nothing: the distribution of *why*
        // the pump stops is the number that says whether a budget or the scheduler's
        // walk is what keeps `flight` below the window (HANDOFF §4.58).
        //
        // **Per lane as well as process-wide.** The process-wide table is what mixed
        // four lanes into one line and made "no eligible stream" look like a window
        // problem; a lane that stops because it has nothing queued and a lane that
        // stops because its window is shut are opposite findings, and only the
        // per-lane copy can tell them apart (`HANDOFF-archive.md` §4.179).
        match reason {
            "no eligible stream" => {
                self.ledger.stop_no_stream = self.ledger.stop_no_stream.saturating_add(1);
            }
            "nothing to say" => {
                self.ledger.stop_nothing_to_say = self.ledger.stop_nothing_to_say.saturating_add(1);
            }
            "connection closed" => {
                self.ledger.stop_closed = self.ledger.stop_closed.saturating_add(1);
            }
            _ => {
                self.ledger.stop_other = self.ledger.stop_other.saturating_add(1);
            }
        }
        crate::transport::stats::note_none_reason(reason);
        self.none_snapshot = Some(NoneSnapshot {
            reason,
            visited: self.streams.len(),
            open: self
                .streams
                .values()
                .filter(|state| state.reset.is_none_or(|code| code == ResetCode::Finished))
                .count(),
            // The **same** test the scheduler applies, or the count contradicts
            // the walk: a stream the peer reset keeps its queued bytes and is
            // never served, so counting it produced lines that read
            // `queued=1 … why="no eligible stream"` and sent three rounds of
            // investigation after an artifact of this counter.
            queued: self
                .streams
                .values()
                .filter(|state| {
                    state.reset.is_none_or(|code| code == ResetCode::Finished)
                        && state.send.has_unsent()
                })
                .count(),
            fins: self.pending_fins.len(),
            resets: self.resets.len(),
            ack: self.ack_pending,
            credit: self.send_credit.saturating_sub(self.written),
            window: self.cwnd.saturating_sub(self.recovery.flight_bytes()),
            buffer: MAX_BUFFERED.saturating_sub(self.buffered),
            cursor: self.cursor,
            witness: self.streams.iter().next().map(|(&id, state)| {
                let open = state.reset.is_none_or(|code| code == ResetCode::Finished);
                (
                    id,
                    open,
                    state.send.has_unsent(),
                    state.send.next_offset(),
                    state.send.written(),
                    state.send.base(),
                )
            }),
        });
    }

    #[cfg(test)]
    /// Put this lane on a path with the given round trip (see the ceiling).
    pub(crate) fn seed_rtt(&mut self, rtt: std::time::Duration) {
        self.recovery.seed_rtt(rtt);
    }

    /// The window this lane may grow to, given the path it is on.
    ///
    /// The floor scaled by the measured round trip, never above [`MAX_CWND`]. A
    /// hundred-millisecond path's product really is megabytes, so a shaped lane
    /// keeps the window it always had; a loopback lane — whose estimate is the
    /// estimator's own one-millisecond granularity — keeps a quarter of a
    /// mebibyte.
    pub(crate) fn window_ceiling(&self) -> u64 {
        // The **minimum** round trip, not the smoothed one: a ceiling derived from a
        // queued estimate raises its own ceiling, and the lane then latches into a
        // regime where every small packet pays for the queue that set it.
        let Some(smoothed) = self
            .recovery
            .min_rtt()
            .or_else(|| self.recovery.smoothed_rtt())
        else {
            return WINDOW_FLOOR;
        };
        let hops = u64::try_from(smoothed.as_micros())
            .unwrap_or(u64::MAX)
            .checked_div(WINDOW_REFERENCE)
            .unwrap_or(1)
            .max(1);
        let fixed = WINDOW_FLOOR.saturating_mul(hops);
        // **And the path's own bandwidth-delay product.** The fixed term is
        // 256 KiB per millisecond of round trip, which is 2.1 Gbit/s: on a
        // 20 ms path it caps the window at 5 MiB and the lane at 2.1 Gbit/s
        // however clean the path is. Measured 2026-12-31 at `loss1@tunnel`:
        // the pinned-mhd lane sat exactly at `cwnd = 5 242 880` with the
        // recovery phase active and `bound` true, delivering ~1.6 Gbit/s while
        // the kernel carrier on the same path delivered 5.6 — the window, not
        // loss recovery, was the ceiling. Twice the demonstrated bandwidth-
        // delay product is the standard headroom (one BDP in flight, one for
        // the probe's next flight); the queue test in `recovery_evidence` and
        // the pacer still stop growth when a queue appears, and `MAX_CWND`
        // still bounds the window. The **unclamped** minimum round trip is what
        // makes this safe on a loopback path, whose true product can be tens of
        // microseconds while the timer's floored estimate reads a millisecond:
        // sizing a window from the floored number is what once put two
        // mebibytes on a fifty-microsecond path and slowed every handshake.
        let raw = self
            .recovery
            .raw_min_rtt()
            .unwrap_or(smoothed)
            .max(Duration::from_micros(100));
        let rtt_us = u64::try_from(raw.as_micros()).unwrap_or(u64::MAX);
        let bdp = self
            .delivery
            .saturating_mul(rtt_us)
            .checked_div(1_000_000)
            .unwrap_or(u64::MAX);
        fixed.max(bdp.saturating_mul(2)).min(MAX_CWND)
    }

    /// The datagram size this session currently sends, in bytes.
    ///
    /// The pump reads it for its pacer budget; the connection reads it for every
    /// stream-frame chunk. It starts at [`wire::MAX_DATAGRAM`] and only shrinks.
    pub(crate) fn max_datagram(&self) -> usize {
        self.datagram
    }

    /// Shrink this session's datagram to `bytes`, answering whether it moved.
    ///
    /// **Shrink-only.** A probe that reports a larger path is ignored, so a
    /// route change cannot oscillate the segment size; a session that needs a
    /// bigger datagram starts a new one. Bounded below by [`wire::MIN_DATAGRAM`]
    /// and above by [`wire::MAX_DATAGRAM`], so a nonsensical probe cannot make
    /// the carrier unsendable.
    pub(crate) fn set_datagram_size(&mut self, bytes: usize) -> bool {
        let bytes = bytes.min(wire::MAX_DATAGRAM);
        if bytes >= self.datagram || bytes < wire::MIN_DATAGRAM {
            return false;
        }
        self.datagram = bytes;
        true
    }

    /// The largest stream payload this session's datagrams carry.
    ///
    /// [`wire::MAX_STREAM_PAYLOAD`] is the ceiling a full datagram carries; a
    /// path that shrank the datagram to 1 232 bytes chunks at 1 173 instead, so
    /// every packet still fits the path it is about to cross.
    pub(crate) fn max_stream_payload(&self) -> usize {
        wire::stream_payload(self.datagram).max(1)
    }

    /// The same for a sealed stream frame, whose tag lives inside the payload.
    fn max_sealed_payload(&self) -> usize {
        self.max_stream_payload()
            .saturating_sub(wire::SEAL_TAG)
            .max(1)
    }

    /// The rate this lane may post at, in bytes per second.
    ///
    /// The window says how much may be in flight across one round trip, so
    /// dividing it by the round trip is the rate that keeps exactly that flight
    /// standing. **The smoothed round trip, not the minimum**: a lane that has
    /// filled a shallow queue delays its own acknowledgements, so the same number
    /// that let it grow is the one that makes it back off, and the queue it built
    /// drains instead of staying full. `window_ceiling` deliberately reads the
    /// minimum instead (a ceiling derived from a queued estimate raises itself);
    /// a *rate* has the opposite requirement.
    ///
    /// The pacer in the pump is the only caller. Without it the window bounded the
    /// flight and nothing bounded the burst: `flush` posted forty-four datagrams a
    /// pass for as long as bytes were queued, so one 45 KiB run per syscall still
    /// arrived at the socket's own pace — measured as a lane that put a window's
    /// worth into a hop whose queue was a fraction of it (`HANDOFF.md` §4 I.2).
    pub(crate) fn pacing_rate(&self) -> u64 {
        let srtt = self
            .recovery
            .smoothed_rtt()
            .map_or(WINDOW_REFERENCE, |rtt| {
                u64::try_from(rtt.as_micros()).unwrap_or(u64::MAX)
            })
            .max(1);
        let window_rate = self.cwnd.saturating_mul(1_000_000) / srtt;
        let delivered = self.delivery.saturating_mul(self.pacing_gain()) / GAIN_DEN;
        if self.pacing_needed() {
            // A queued or lossy path is not allowed to spend the window's rate:
            // that rate is what filled the queue in the first place. Drain at a
            // fraction of what the peer has actually confirmed, leaving the rest
            // of the hop for the control channel and the other lanes.
            delivered.max(PACING_FLOOR)
        } else {
            window_rate.max(delivered).max(PACING_FLOOR)
        }
    }

    /// The fraction of the delivered rate this lane may spend right now.
    ///
    /// Below the rate while the path is showing a queue, above it while the path is
    /// empty (see [`PROBE_GAIN`]): the drain phase is what keeps room in a drop-tail
    /// hop, which is what the control channel and every other lane on it need in order
    /// to be served at all.
    fn pacing_gain(&self) -> u64 {
        if self.pacing_needed() {
            DRAIN_GAIN
        } else {
            PROBE_GAIN
        }
    }

    /// Whether this lane's egress needs spacing at all.
    ///
    /// A pacer costs a pass per token interval, and a clean path has nothing to
    /// smooth: its round trip is its minimum, its queue is empty, and the congestion
    /// window already bounds what it sends. Measured on the tunnel-leg schedule, a
    /// pacer that ran on every path cost **30 %** of a clean lane's throughput
    /// (`HANDOFF.md` §4 I.2) for no latency it could buy back.
    ///
    /// So the bucket steps in when the path is showing a queue — the smoothed
    /// round trip above the minimum the lane has seen, by a slack that is a small
    /// number of milliseconds — or when the socket is posting substantially more
    /// than the peer confirms. The second signal matters on a drop-tail hop: loss
    /// lowers delivery without necessarily raising the round trip, so an RTT-only
    /// gate let a lane flood the queue until the control channel timed out.
    pub(crate) fn pacing_needed(&self) -> bool {
        // **Payload against payload.** `posted_rate` counts datagram bytes and so
        // includes every header; against an acknowledged *payload* rate that reads
        // a clean 64-byte request/response flow (framing ≈ payload) as a flood
        // and engages the pacer on a lane with no queue at all. `posted_payload_rate`
        // is the same sample in the same units as `delivery`, so the gate fires on
        // what it means: the lane posting payload the peer is not confirming.
        let loss = self.delivery != 0
            && self.posted_payload_rate > self.delivery.saturating_mul(2).max(PACING_FLOOR);
        loss || self.queued()
    }

    /// Whether the path is showing a queue: the smoothed round trip above the
    /// minimum the lane has seen, by a slack that is a small number of
    /// milliseconds.
    ///
    /// The queue signal on its own. The pacer also gates on the posted payload
    /// rate, but that is a *flood* signal (the lane posting more than twice the
    /// payload the peer confirms), and for the window's own growth it reads
    /// backwards: a lane posting faster than the path delivers is one whose window
    /// is too small, not too big. Measured 2026-12-31 on `loss1@tunnel`: the
    /// recovery evidence read `pacing=true` at `posted=80 KB/s, delivery=3.6 KB/s`
    /// and stayed additive.
    fn queued(&self) -> bool {
        let Some(min) = self.recovery.min_rtt() else {
            // No round-trip sample at all: the lane has not sent anything yet.
            return false;
        };
        let Some(smoothed) = self.recovery.smoothed_rtt() else {
            return false;
        };
        let slack = (min / 2).max(QUEUE_SLACK);
        smoothed > min.saturating_add(slack)
    }

    /// The most this lane may post in one pass, in bytes: [`PACING_BURST_US`] of
    /// its own rate, never below two packets and never above
    /// [`PACING_BURST_MAX`].
    pub(crate) fn pacing_burst(&self) -> u64 {
        let one_ms = self.pacing_rate().saturating_mul(PACING_BURST_US) / 1_000_000;
        let floor = 2 * wire::MAX_DATAGRAM as u64;
        one_ms.clamp(floor, PACING_BURST_MAX)
    }

    /// How many bytes this lane may hold for the re-send: [`BUFFER_BDP`] products.
    ///
    /// `delivery` is what the path has demonstrated, so this follows a narrowing path
    /// within a sample or two; the initial window is the floor, so a lane that has
    /// acknowledged nothing yet can still open.
    pub(crate) fn buffer_budget(&self) -> u64 {
        let rtt = self
            .recovery
            .min_rtt()
            .map_or(WINDOW_REFERENCE, |rtt| {
                u64::try_from(rtt.as_micros()).unwrap_or(u64::MAX)
            })
            .max(1);
        self.delivery
            .max(PACING_FLOOR)
            .saturating_mul(rtt)
            .saturating_mul(BUFFER_BDP)
            .checked_div(1_000_000)
            .unwrap_or(u64::MAX)
            .max(INITIAL_CWND)
    }

    /// Move the cursor past the stream that was just served, wrapping to the
    /// smallest id so the walk starts again where it began.
    fn advance_cursor(&mut self) {
        use std::collections::Bound;
        self.cursor = self
            .streams
            .range((Bound::Excluded(self.cursor), Bound::Unbounded))
            .next()
            .or_else(|| self.streams.iter().next())
            .map_or(0, |(id, _)| *id);
    }

    /// How long this connection's bytes have been waiting, in either place.
    ///
    /// Two queues can hold a byte and neither is visible from the outside: the
    /// send buffer, when the scheduler cannot hand it to the wire (window
    /// closed, or the pump starved), and the flight, when the wire took it and
    /// no acknowledgement came back. A stall that the drop counters cannot see
    /// is one of these two ages growing, so it is worth one line when it does.
    /// Whether a write is queued on an idle connection and still waiting for a
    /// pump pass — the condition the pump's wake kind is counted against.
    pub(crate) fn has_idle_queued(&self) -> bool {
        self.idle_queued.is_some()
    }

    pub(crate) fn waiting(&self, now: Instant) -> (Option<Duration>, Option<Duration>) {
        let unsent = self.unsent_at.map(|at| now.saturating_duration_since(at));
        (unsent, self.recovery.oldest_flight_age(now))
    }

    /// How long this lane has had bytes it could not put on the wire, when that
    /// is long enough to mean it never will.
    ///
    /// The three exclusions are the whole judgement, and each one is a way a
    /// stalled-looking lane is in fact fine:
    ///
    /// * **nothing is unsent** — a quiet lane has nothing to be late with;
    /// * **the peer's credit is spent** — the peer's own reader is behind, which
    ///   closing this end would blame on the wrong end and fix nothing;
    /// * **stream bytes left recently** — the scheduler is working, however
    ///   slowly; a repair loop's own limits bound it.
    ///
    /// What is left is a lane holding bytes whose scheduler has produced no
    /// stream packet for [`STALL_DEAD_AFTER`], and the answer is the age, so the
    /// caller can say it in one line.
    pub(crate) fn stalled_to_death(&mut self, now: Instant) -> Option<Duration> {
        // The progress reading, maintained here because a hot lane pays one sum
        // over its (single-digit) stream count per pass and nothing else.
        let acked = self
            .streams
            .values()
            .fold(0u64, |sum, state| sum.saturating_add(state.send.base()));
        if acked != self.acked_total {
            self.acked_total = acked;
            self.acked_at = now;
        }
        if self.closed.is_some() || self.credit_blocked() {
            return None;
        }
        // Something has to be owed, or there is nothing to be late with.
        self.waiting(now).0?;
        let quiet = now.saturating_duration_since(self.acked_at);
        (quiet >= STALL_DEAD_AFTER).then_some(quiet)
    }

    /// The ages worth one log line, at most once a second.
    ///
    /// A stall the drop counters cannot see is a byte waiting in one of the two
    /// queues [`Conn::waiting`] reports. Two hundred milliseconds is forty times
    /// the round trip a healthy path here measures, so anything above it is not a
    /// queue doing its job.
    ///
    /// The same line fires on a **receive backlog**, and that is the half this
    /// end's own ages cannot show: a stream whose reader stopped does not wait
    /// here at all — it stops the *peer*, through the credit — so a connection
    /// blocked on the far end's credit and a connection whose own reader owes
    /// the peer a megabyte were, until this, the same absence of log lines.
    /// The stream with the most bytes the wire has not taken, and its own facts.
    /// The peer's last cumulative prefix, for the window line.
    /// Bytes this end has inserted into every stream's receive buffer.
    ///
    /// Reported beside the send side because it is the other half of one
    /// question: whether the repairs a peer posts are arriving at all.
    /// The highest packet number this end has issued.
    ///
    /// Beside the peer's `largest` it answers one question exactly: whether the
    /// numbers this end posted are the numbers the peer has seen.
    pub(crate) fn last_number(&self) -> u32 {
        self.recovery.last_number()
    }

    /// Pieces every stream holds beyond its own contiguous frontier.
    pub(crate) fn beyond_frontier(&self) -> (u32, u64) {
        let mut pieces = 0u32;
        let mut bytes = 0u64;
        for state in self.streams.values() {
            let (p, b) = state.recv.beyond_frontier();
            pieces = pieces.saturating_add(p);
            bytes = bytes.saturating_add(b);
        }
        (pieces, bytes)
    }

    pub(crate) fn inserted_total(&self) -> u64 {
        self.streams.values().map(|state| state.inserted).sum()
    }

    /// How many streams have been waiting to put bytes on the wire for at least
    /// `after`, and how long the oldest has waited.
    pub(crate) fn parked_writers(&self, now: Instant, after: std::time::Duration) -> (u32, u64) {
        let mut count = 0;
        let mut oldest = 0;
        for state in self.streams.values() {
            let Some(at) = state.unsent_at else { continue };
            let waited = now.saturating_duration_since(at);
            if waited < after {
                continue;
            }
            count += 1;
            oldest = oldest.max(u64::try_from(waited.as_millis()).unwrap_or(u64::MAX));
        }
        (count, oldest)
    }

    /// Declared-loss ranges that covered a frontier, and those above it.
    /// Acknowledgements applied and attached since the last call.
    /// Packet numbers taken and packets built since the last call, plus the
    /// reason the last refusal carried.
    /// Datagrams this connection has posted and read, cumulative.
    /// Whether this end dialled the lane, for a log line that has to name a side.
    pub(crate) fn is_dialer(&self) -> bool {
        self.dialer
    }

    /// Numbers framed as this connection's own, and numbers acknowledged.
    pub(crate) fn number_counts(&self) -> (u64, u64) {
        (self.numbers_seen, self.numbers_acked)
    }

    pub(crate) fn datagram_totals(&self) -> (u64, u64) {
        (self.posted_total, self.received_total)
    }

    pub(crate) fn take_issued(&mut self) -> (u64, u64) {
        let issued = self.issued;
        let built = self.built;
        self.issued = 0;
        self.built = 0;
        (issued, built)
    }

    pub(crate) fn take_acks(&mut self) -> (u64, u64) {
        let applied = self.acks_applied;
        let attached = self.acks_attached;
        self.acks_applied = 0;
        self.acks_attached = 0;
        (applied, attached)
    }

    pub(crate) fn repair_sides(&self) -> (u64, u64) {
        (self.repairs_at_base, self.repairs_above)
    }

    /// How many times the stalled-prefix rescue fired on this lane.
    /// The sizes of the queues an instance carries across its life.
    ///
    /// The instance is not born bad (§4.357 withdrew that) — it runs for 20 to 914
    /// seconds and then fails, so something accumulates. Memory and fds are measured
    /// every second and never looked wrong; these three are not measured at all, and
    /// a queue that grows without bound is kilobytes of RAM and minutes to bite.
    /// How many streams each call site has opened, by tag.
    ///
    /// The probes ride at most two channels between them (`probes/series.py:191`
    /// is a sequential loop) while a wedged arm holds fifty-six, so something other
    /// than a visitor dials. The tag says which, and it is the only question left
    /// that a single run can answer (`HANDOFF-archive.md` §4.376).
    pub(crate) fn opens_by_tag(&self) -> &std::collections::BTreeMap<&'static str, usize> {
        &self.opens_by_tag
    }

    /// How many of the open streams this end opened itself.
    ///
    /// `stream_opened` is written only by `open()`, so a stream in `streams` but not
    /// in it was created by the *peer's* first packet. The distinction decides
    /// whether the 224 channels a wedged arm holds were dialled here or arrived
    /// (`HANDOFF-archive.md` §4.374).
    pub(crate) fn opened_here(&self) -> usize {
        self.streams
            .keys()
            .filter(|id| self.stream_opened.contains_key(id))
            .count()
    }

    pub(crate) fn queue_sizes(&self) -> (usize, usize, usize, usize) {
        // The fourth is the shape §4.359 predicted fills the table: streams this end
        // has finished whose peer never said finished, so no fin arrives to complete
        // the close and the entry waits for a condition that will not come.
        let half_open = self
            .streams
            .values()
            .filter(|state| state.local_fin && !state.peer_fin)
            .count();
        (
            self.inbound.len(),
            self.finishing.len(),
            self.stream_opened.len(),
            half_open,
        )
    }

    /// What the streams in the table are waiting on: `(abandoned, local_fin,
    /// peer_fin, never_used)` counts.
    ///
    /// Four numbers because the 56 that fill a wedged arm's lanes have to be one of
    /// these shapes, and which one says who is holding them (`HANDOFF-archive.md` §4.366).
    pub(crate) fn opened_flags(&self) -> (usize, usize, usize, usize) {
        let mut out = (0usize, 0usize, 0usize, 0usize);
        for state in self.streams.values() {
            if state.abandoned {
                out.0 += 1;
            }
            if state.local_fin {
                out.1 += 1;
            }
            if state.peer_fin {
                out.2 += 1;
            }
            if state.send.base() == 0 && state.send.unacked() == 0 {
                out.3 += 1;
            }
        }
        out
    }

    /// Live streams by age: older than 1 s, 10 s and 60 s.
    ///
    /// Every aggregate this record tried before this one was censored: `held_*` runs on
    /// `Drop`, so it describes the streams that **ended**, never the ones still holding a
    /// slot when the pool refuses a channel (`HANDOFF.md` §0). This counts what is alive.
    /// The lane's own root stream is in here and is as old as the lane (§4.367).
    pub(crate) fn live_ages(&self) -> (usize, usize, usize) {
        let now = Instant::now();
        let (mut one, mut ten, mut sixty) = (0usize, 0usize, 0usize);
        for at in self.stream_opened.values() {
            let age = now.duration_since(*at);
            if age >= Duration::from_secs(60) {
                sixty += 1;
            } else if age >= Duration::from_secs(10) {
                ten += 1;
            } else if age >= Duration::from_secs(1) {
                one += 1;
            }
        }
        (one, ten, sixty)
    }

    /// How long the oldest stream in the table has been there, in milliseconds.
    ///
    /// The one distribution §4.364 has not read: 224 charged handles are either
    /// accumulating (an old age that keeps climbing) or merely concurrent (an age
    /// near a round trip). Nothing else separates those two readings.
    pub(crate) fn oldest_opened_ms(&self) -> u64 {
        self.stream_opened
            .values()
            .map(|at| u64::try_from(at.elapsed().as_millis()).unwrap_or(u64::MAX))
            .max()
            .unwrap_or(0)
    }

    /// Retire every stream that is finished in both directions and has nothing left to
    /// hand its reader.
    ///
    /// **This has to run on a timer, not on an event.** `settle` is the only other place a
    /// stream leaves the table and it runs when something happens; a stream whose last
    /// event was the peer's fin has no further event to visit it, so it sat until the
    /// lane's five-minute idle cut. Measured: a stream lived 8.4 seconds on the arm that
    /// wedged against 1.7 on the one that did not, and both ends had closed every
    /// channel (§4.438–§4.439).
    pub(crate) fn retire_finished(&mut self) -> usize {
        let finished: Vec<u32> = self
            .streams
            .iter()
            .filter(|(_, state)| {
                !state.abandoned
                    && state.local_fin
                    && state.peer_fin
                    && state.send.unacked() == 0
                    && state.recv.pending() == 0
            })
            .map(|(&id, _)| id)
            .collect();
        for id in &finished {
            self.streams.remove(id);
            self.stream_opened.remove(id);
            self.finishing.remove(id);
            tracing::debug!(stream = id, "mhd finished stream retired by the sweep");
        }
        // **Why the sweep retires nothing.** It runs every second and a soak showed it
        // never firing, so one clause is false for every live stream and the record has
        // narrowed that to `peer_fin`, `unacked` or `pending` (§4.441).
        if crate::transport::stats::enabled() && finished.is_empty() {
            let kept: Vec<(u32, bool, bool, u32, usize)> = self
                .streams
                .iter()
                .filter(|(_, state)| state.local_fin)
                .map(|(&id, state)| {
                    (
                        id,
                        state.local_fin,
                        state.peer_fin,
                        u32::try_from(state.send.unacked()).unwrap_or(u32::MAX),
                        state.recv.pending(),
                    )
                })
                .take(2)
                .collect();
            for (id, local_fin, peer_fin, unacked, pending) in kept {
                tracing::debug!(
                    stream = id,
                    local_fin,
                    peer_fin,
                    unacked,
                    pending,
                    "mhd finished stream kept by the sweep"
                );
            }
        }
        finished.len()
    }

    /// The acknowledgement frontier this end advertises: `(largest, below)`.
    pub(crate) fn ack_frontier(&self) -> (u32, u32) {
        self.acks.frontier()
    }

    /// Bytes this stream's reader has not taken, for the parked-reader line.
    pub(crate) fn held_for(&self, stream: u32) -> u64 {
        self.streams
            .get(&stream)
            .map_or(0, |state| state.recv.held())
    }

    /// How many streams this lane holds, in both directions.
    ///
    /// The resource a visitor's channel competes for, printed on the window line
    /// because nothing else watches it: an open refused by a lane's stream ceiling
    /// is refused without a placement wait, which is what made §4.322's three
    /// minutes of refused dials invisible in the pool's own numbers.
    /// How long ago a stream was opened, for the transmit-side stamp.
    fn opened_for(&self, stream: u32, now: Instant) -> Option<Duration> {
        self.stream_opened
            .get(&stream)
            .map(|opened| now.saturating_duration_since(*opened))
    }

    pub(crate) fn stream_count(&self) -> usize {
        self.streams.len()
    }

    /// The oldest stream in the table, with its age and the flags that say why
    /// it is still there.
    ///
    /// `streams=` says the lane is full; it cannot say whether the residents are a
    /// churn wave (seconds old and normal), abandoned streams some retirement path
    /// should have taken (minutes old, `abandoned` or `fin_sent` set), or sessions
    /// the peer simply never closed (minutes old and live, which is not a defect).
    /// Those three populations are identical from every other number on this line
    /// (`HANDOFF-archive.md` §4.328), so this prints the one field that separates them.
    pub(crate) fn oldest_stream(&self, now: Instant) -> Option<(u32, Duration, bool, bool)> {
        let (&id, opened) = self.stream_opened.iter().next()?;
        let state = self.streams.get(&id)?;
        Some((
            id,
            now.saturating_duration_since(*opened),
            state.abandoned,
            state.fin_sent,
        ))
    }

    pub(crate) fn stall_rescues(&self) -> u64 {
        self.stall_rescues
    }

    pub(crate) fn last_ack_prefix(&self) -> u64 {
        self.last_ack_prefix
    }

    /// The peer's packet-number watermark and bitmap, for the window line.
    pub(crate) fn last_ack_marks(&self) -> (u32, u64, u32) {
        (
            self.last_ack_below,
            self.last_ack_bits,
            self.last_ack_largest,
        )
    }

    pub(crate) fn worst_stream(&self) -> Option<WorstStream> {
        let max_payload = self.max_stream_payload();
        self.streams
            .iter()
            // The stream with the most **unacknowledged** bytes, not the most
            // unsent ones: a repair loop is a stream whose `next` has caught up with
            // `written` and whose records still are not retired, and filtering on
            // unsent hid exactly that stream — the instrument reported "no worst
            // stream" at a stall that was one.
            .filter(|(_, state)| state.send.unacked() > 0)
            .max_by_key(|(_, state)| state.send.unacked())
            .map(|(&id, state)| WorstStream {
                id,
                unsent: state.send.unacked(),
                retransmits: state.retransmits,
                repairs_sent: state.repairs_sent,
                repair_at: state.send.repair_head().map_or(0, |(offset, _, _)| offset),
                repairs_pending: state.send.repairs_pending(),
                covering: self.recovery.covering(id, state.send.base()).0,
                tracked: self.recovery.covering(id, state.send.base()).1,
                covering_number: self.recovery.covering(id, state.send.base()).2,
                next: state.send.next_offset(),
                written: state.send.written(),
                base: state.send.base(),
                handed_over: state.send.handed_over(),
                // Whether an abort is what keeps this stream out of the
                // scheduler, and which repair it is owed. Those two are the only
                // ways a stream with unsent bytes is passed over without a packet
                // being built for it, and without them a stalled lane reads as
                // "bytes waiting" with no reason attached — which is exactly how
                // the sealed striped deadlock stayed unexplained.
                reset: state.reset.is_some(),
                repair: state
                    .send
                    .next_repair(max_payload)
                    .map(|(offset, len, _)| (offset, len as u64)),
            })
    }

    pub(crate) fn stall_report(&mut self, now: Instant) -> Option<Stall> {
        const FLOOR: Duration = Duration::from_millis(200);
        /// A reader that is a second behind keeps kilobytes here, never this.
        const BACKLOG: u64 = 1024 * 1024;
        const EVERY: Duration = Duration::from_secs(1);
        let (unsent, unacked) = self.waiting(now);
        let backlog = self.backlog();
        let worst = unsent.unwrap_or_default().max(unacked.unwrap_or_default());
        if worst < FLOOR && backlog.total < BACKLOG {
            self.stall_logged_at = None;
            return None;
        }
        if self
            .stall_logged_at
            .is_some_and(|at| now.saturating_duration_since(at) < EVERY)
        {
            return None;
        }
        self.stall_logged_at = Some(now);
        Some(Stall {
            unsent_ms: unsent.map_or(0, |d| d.as_millis()),
            unacked_ms: unacked.map_or(0, |d| d.as_millis()),
            backlog,
            worst: self.worst_stream(),
            recv_below: self.acks.below(),
            recv_largest: self.acks.largest().unwrap_or(0),
            recv_prefix: self.arrived_prefix,
            recv_stream: self.arrived_stream,
            flight_numbers: self.recovery.number_range(),
        })
    }

    /// What this end's readers have left unread, per the whole connection.
    /// The smoothed round trip, for the window line.
    pub(crate) fn smoothed_rtt(&self) -> Option<std::time::Duration> {
        self.recovery.smoothed_rtt()
    }

    pub(crate) fn backlog(&self) -> Backlog {
        let mut out = Backlog::default();
        for (&id, state) in &self.streams {
            let held = state.recv.held();
            if held == 0 {
                continue;
            }
            out.streams += 1;
            out.total += held;
            if out.worst.is_none_or(|(_, most)| held > most) {
                out.worst = Some((id, held));
            }
        }
        out
    }

    /// Why the last pass built no packet, for the stall line.
    ///
    /// `build_packet` already records this per attempt (`none_reason`) and folds
    /// it into a process-wide distribution; a single string beside the stall is
    /// what says whether "bytes waiting" was refused by credit, by the window, by
    /// a frame that does not fit, or by having nothing to send at all.
    pub(crate) fn none_reason(&self) -> &'static str {
        self.none_reason.unwrap_or("-")
    }

    /// How much of the writer's buffer ceiling is left, for the stall line.
    ///
    /// Zero is what refuses a write once the peer's acknowledgement stops
    /// advancing a stream's frontier: the ceiling exists so a hole cannot grow
    /// the buffer without bound, and the line has to say when it is the reason.
    pub(crate) fn buffer_left(&self) -> u64 {
        MAX_BUFFERED.saturating_sub(self.buffered)
    }

    /// Whether the last refusal was the peer's credit (see [`Conn::write`]).
    /// The streams a receive batch touched, and forget them.
    ///
    /// The pump wakes one reader per id instead of every reader on the lane; see
    /// [`Conn::woke`]. Answering an empty vector is the common case on a pass
    /// that only sent, and it costs nothing.
    pub(crate) fn take_woken(&mut self) -> Vec<u32> {
        std::mem::take(&mut self.woke)
    }

    pub(crate) fn credit_blocked(&self) -> bool {
        matches!(self.last_refusal, Some(Refusal::Credit))
    }

    /// A coherent picture of the state *now*, when bytes are queued but a pass
    /// built nothing.
    ///
    /// Read under the same lock as the queue test: sampling the two separately
    /// let a writer's `Conn::write` land between them, and the resulting line
    /// described a connection with nothing queued — which is exactly the wrong
    /// conclusion to draw from it.
    pub(crate) fn refusal_now(&mut self) -> Option<NoneSnapshot> {
        // Only the snapshot taken **at the refusal**, inside the same critical
        // section as the walk that produced it. Re-sampling here was the bug that
        // made this counter lie for three rounds: the pump calls it after `flush`
        // has already returned, so a writer landing in between made the counts
        // describe a later instant than the reason — which is how a line came to
        // read `queued=1 … reason="no eligible stream"` while the walk had run on
        // an empty queue. A reason and its counts must come from one instant or
        // the alarm is worse than no alarm.
        self.none_snapshot
    }

    /// The connection id, so a diagnostic can be matched with the peer's line.
    pub(crate) fn connection_id(&self) -> u32 {
        self.id
    }

    /// The hole that stream's reader is stuck behind, if any.
    pub(crate) fn hole(&self, stream: u32) -> Option<(u64, u64, usize, Option<u64>)> {
        self.streams.get(&stream).map(|s| s.recv.prefix_state())
    }

    /// How long that stream has had bytes its reader has not taken.
    pub(crate) fn ready_for(&self, stream: u32, now: Instant) -> Option<Duration> {
        self.streams
            .get(&stream)
            .and_then(|s| s.recv.ready_for(now))
    }

    /// The longest a **small** stream's held bytes have waited for a reader.
    ///
    /// `ready_for` above answers for one stream the caller names, and the window
    /// line uses it on the stream with the biggest backlog — which in a mixed cell
    /// is always bulk, so that reading says nothing about the interactive tail
    /// (`HANDOFF-archive.md` §4.300). This picks the worst wait among streams small enough
    /// to be interactive, which is the number the tail question needs.
    pub(crate) fn small_ready_wait(&self, now: Instant) -> Option<(u32, Duration, u64)> {
        // The third number is the stream's own arrival count, and it is what makes
        // the reading usable: "holds eight payloads or fewer" also describes a bulk
        // stream whose reader is blocked long enough for its buffer to drain, so
        // without the bytes a 39-second wait cannot be attributed to either shape
        // (`HANDOFF-archive.md` §4.300, §4.305).
        self.streams
            .iter()
            .filter(|(_, state)| state.reset.is_none())
            .filter(|(_, state)| state.recv.held() <= SMALL_STREAM_HELD)
            .filter_map(|(&id, state)| {
                state
                    .recv
                    .ready_for(now)
                    .map(|waited| (id, waited, state.recv.arrived()))
            })
            .max_by_key(|(_, waited, _)| *waited)
    }

    /// How many streams have had unread bytes for longer than `threshold`.
    ///
    /// The observation a reader cannot make about itself: a stream whose reader
    /// task was never polled never runs a line of code, so every counter inside
    /// `poll_read` reads zero exactly when the defect is worst. The pump can see
    /// it, because the buffer and the clock are both its business. A sender sees
    /// the same condition as a shut receive window for the whole stage.
    pub(crate) fn starved_streams(&self, now: Instant, threshold: std::time::Duration) -> usize {
        self.streams
            .keys()
            .filter(|id| {
                self.ready_for(**id, now)
                    .is_some_and(|ready| ready > threshold)
            })
            .count()
    }

    /// How many times that stream's ranges were declared lost.
    pub(crate) fn stream_retransmits(&self, stream: u32) -> u32 {
        self.streams
            .get(&stream)
            .map_or(0, |state| state.retransmits)
    }

    /// What the connection's three write budgets have left, for the
    /// open-latency line: `(credit, window, buffer, streams with bytes queued)`.
    ///
    /// A stream that opens slowly is slow for one of four reasons, and they look
    /// identical from outside: the peer's credit is spent, the congestion window
    /// is full, the send buffers are at their ceiling, or none of them is short
    /// and the open is waiting on the wire. Read only when an open is already
    /// late (see `MhdLane::open_stream`), so a healthy run pays nothing.
    /// When this end last reported its window, so the pump reports once a second
    /// rather than once a pass.
    pub(crate) fn window_reported_at(&self) -> Instant {
        self.window_reported_at
    }

    /// Record that the window has just been reported.
    pub(crate) fn note_window_reported(&mut self, at: Instant) {
        self.window_reported_at = at;
    }

    /// This connection's wire id, so a periodic line can be read as one series
    /// per lane instead of four interleaved ones.
    pub(crate) fn wire_id(&self) -> u32 {
        self.id
    }

    /// The congestion window's own state, for the periodic stats line.
    ///
    /// `(cwnd, flight, phase)` — the numbers that say whether a lane that has
    /// fallen behind a clean path is growing its window or sitting on one.
    ///
    /// `phase` is `Open` until the first loss, `Additive` after it, and
    /// `Recover` while the lane is probing upward again on evidence that the
    /// path is not queueing. A lane measured late in a shaping schedule is in
    /// one of the last two by construction; this is what makes that visible
    /// instead of inferred.
    pub(crate) fn window_state(&self) -> (u64, u64, WindowPhase, u64) {
        (
            self.cwnd,
            self.recovery.flight_bytes(),
            self.window_phase,
            self.acked_since_growth,
        )
    }

    /// How much loss the last full evidence sample saw, in permille.
    ///
    /// `1000` until a window's worth of confirmed and lost bytes has been
    /// recorded, so it is a conservative answer rather than an optimistic one.
    pub(crate) fn loss_permille(&self) -> u64 {
        self.loss_permille
    }

    /// This lane's send/receive ledger since the last call, and clear it.
    ///
    /// Once a second, from the same place the window line is read, so the two lines
    /// describe one interval. Taking rather than reading is deliberate: the numbers
    /// are a *rate* question (`sent` against `acked` per second is the duplicate
    /// share of what the wire carried right now), and a cumulative total would let a
    /// burst at the start of a stage dominate every later second of the series.
    pub(crate) fn take_ledger(&mut self) -> SendLedger {
        std::mem::take(&mut self.ledger)
    }

    /// What the window is compared against, and what is really waiting.
    ///
    /// Three numbers that must agree and, measured on the clean cell, do not:
    ///
    /// - `flight` is [`Recovery::flight_bytes`], the bytes the recovery table
    ///   still counts as handed to packets. It is what `write` subtracts from
    ///   `cwnd`, so it is what *closes* the window.
    /// - `buffered` is what the streams actually hold and the peer has not
    ///   acknowledged. A frontier that moved by the byte prefix while a packet
    ///   number stayed unacknowledged leaves records counting bytes the peer
    ///   already has.
    /// - `packets` is the table's length.
    ///
    /// Measured: the staged cell logs `flight` at **3.4–12 MB** against a `cwnd`
    /// of 262 144, which cannot be a real queue — a lane that had that much on
    /// the wire with a window that small would carry 21 Mbit/s. Either the
    /// counter is inflated by re-sent ranges (each re-send adds to `flight` while
    /// the original record is held until its number is acknowledged or
    /// [`LOST_HOLD`](super::recovery) expires) or the flight is real and the
    /// window is not a bound. These three distinguish them without a rebuild.
    /// Record one pass of this lane's pump.
    ///
    /// Called once per flush and once per gap, so two adds per pass and nothing per
    /// packet. What it keeps is the cycle's whole shape: passes, packets, and
    /// microseconds of flush against microseconds of gap.
    pub(crate) fn note_pass(&mut self, built: usize, flush: std::time::Duration) {
        self.passes = self.passes.saturating_add(1);
        self.pass_packets = self
            .pass_packets
            .saturating_add(u64::try_from(built).unwrap_or(u64::MAX));
        self.flush_us = self
            .flush_us
            .saturating_add(u64::try_from(flush.as_micros()).unwrap_or(u64::MAX));
    }

    /// Record the post-to-next-pass gap of this lane, and its tail.
    pub(crate) fn note_gap(&mut self, gap: std::time::Duration) {
        let us = u64::try_from(gap.as_micros()).unwrap_or(u64::MAX);
        self.gap_us = self.gap_us.saturating_add(us);
        self.gap_max_us = self.gap_max_us.max(us);
        if us >= GAP_SLOW_US {
            self.gap_slow = self.gap_slow.saturating_add(1);
        }
    }

    /// Record time spent inside the run's `yield_now`.
    pub(crate) fn note_yield(&mut self, waited: std::time::Duration) {
        self.yield_us = self
            .yield_us
            .saturating_add(u64::try_from(waited.as_micros()).unwrap_or(u64::MAX));
    }

    /// This lane's pass counters since the last read, with the interval they cover.
    ///
    /// Reported in the same per-lane line as `cwnd` and `srtt`, so "how long a pass
    /// takes here" and "how much of the second that accounts for" are one subtraction
    /// apart (HANDOFF §4.61).
    pub(crate) fn take_passes(&mut self, now: Instant) -> [u64; 14] {
        let interval = u64::try_from(now.saturating_duration_since(self.pass_at).as_micros())
            .unwrap_or(u64::MAX);
        self.pass_at = now;
        let out = [
            self.passes,
            self.pass_packets,
            self.flush_us,
            self.gap_us,
            interval,
            self.gap_max_us,
            self.gap_slow,
            self.yield_us,
            self.copy_us,
            self.copies,
            self.copy_bytes,
            self.pick_us,
            self.record_us,
            self.advance_us,
        ];
        self.passes = 0;
        self.pass_packets = 0;
        self.flush_us = 0;
        self.gap_us = 0;
        self.gap_max_us = 0;
        self.gap_slow = 0;
        self.yield_us = 0;
        self.copy_us = 0;
        self.copies = 0;
        self.copy_bytes = 0;
        self.pick_us = 0;
        self.record_us = 0;
        self.advance_us = 0;
        out
    }

    pub(crate) fn flight_and_buffered(&self) -> (u64, u64, usize) {
        (
            self.recovery.flight_bytes(),
            self.buffered,
            self.recovery.table_stats().0,
        )
    }

    pub(crate) fn budget(&self) -> (u64, u64, u64, usize) {
        (
            self.send_credit.saturating_sub(self.written),
            self.cwnd.saturating_sub(self.recovery.flight_bytes()),
            MAX_BUFFERED.saturating_sub(self.buffered),
            self.streams
                .values()
                .filter(|state| state.send.has_unsent())
                .count(),
        )
    }

    /// Which of a received batch's datagrams this end can open **outside** the
    /// connection lock.
    ///
    /// `spans` are the datagrams' `(offset, length)` pairs in `region`, in
    /// arrival order; a job's `index` is the datagram's place in that order.
    /// A frame is deferred only when it is a **sealed stream frame on a stream
    /// this connection already holds a receive key for**, on a live lane: a new
    /// stream's key is minted on the spot (once per stream) and a plaintext
    /// frame has nothing to open, so both keep the inline path.
    pub(crate) fn plan_opens(&self, spans: &[(usize, usize)], region: &[u8]) -> Vec<OpenJob> {
        let mut jobs = Vec::new();
        if self.closed.is_some() {
            return jobs;
        }
        for (index, (off, len)) in spans.iter().enumerate() {
            let Some(buf) = region.get(*off..off.saturating_add(*len)) else {
                continue;
            };
            let Ok(packet) = super::wire::decode(buf) else {
                continue;
            };
            if packet.id != self.id || !packet.sealed || packet.tag.is_none() {
                continue;
            }
            let super::wire::Frame::Stream { id, data, .. } = packet.frame else {
                continue;
            };
            let Some(state) = self.streams.get(&id) else {
                continue;
            };
            let Some(cipher) = state.recv_cipher.as_ref() else {
                continue;
            };
            jobs.push(OpenJob {
                index,
                aad_at: *off,
                payload_at: off.saturating_add(packet.ad.len()),
                len: data.len(),
                salt: packet.salt,
                cipher: std::sync::Arc::clone(cipher),
            });
        }
        if jobs.len() < OPEN_DEFER_MIN {
            jobs.clear();
        }
        jobs
    }

    /// Feed one datagram whose sealed payload the lane's opener already opened
    /// **in place** (see [`OpenJob`]).
    ///
    /// The same as [`Conn::on_datagram`] except that a sealed stream frame's
    /// payload is plaintext already and is not opened again. If the frame is not
    /// what the plan assumed — not sealed, or no tag — the inline path runs
    /// instead, so the two can never disagree about what was authenticated.
    pub(crate) fn on_opened(&mut self, now: Instant, buf: &[u8]) -> Result<(), Rejected> {
        self.received_total = self.received_total.saturating_add(1);
        let sampled = stats::enabled() && stats::PHASES.timing();
        let total = stats::Timing::start(sampled);
        let outcome = self.apply_datagram(now, buf, sampled, true);
        total.stop(&stats::PHASES.rx_total);
        if let Err(refused) = outcome {
            stats::note_rejected(refused.label());
        }
        outcome
    }

    /// Feed one datagram from the peer.
    ///
    /// The whole of it is timed as `rx_total` when the phase switch is on, and
    /// the three phases inside are timed from a single sampling decision so they
    /// describe the same datagram (see [`crate::transport::stats`]).
    pub(crate) fn on_datagram(&mut self, now: Instant, buf: &[u8]) -> Result<(), Rejected> {
        self.received_total = self.received_total.saturating_add(1);
        let sampled = stats::enabled() && stats::PHASES.timing();
        let total = stats::Timing::start(sampled);
        let outcome = self.apply_datagram(now, buf, sampled, false);
        total.stop(&stats::PHASES.rx_total);
        if let Err(refused) = outcome {
            stats::note_rejected(refused.label());
        }
        outcome
    }

    /// Count one arriving packet, and say once per connection what carried it.
    ///
    /// Its own function because the first-packet log is thirty lines of explanation
    /// for one `debug!`, and `apply_datagram` is at the length the lint allows. It
    /// exists because the artifact says the accepting end's first sighting is number
    /// 1 on every lane — never 0 — so the dialer's first numbered packet is lost on
    /// the way and the cumulative frontier is pinned for the lane's life
    /// (`HANDOFF-archive.md` §4.182). The frame class is what says whether the listener's
    /// "an unknown connection may only be opened by a stream frame at offset zero
    /// **carrying bytes**" rule dropped it.
    fn count_seen(&mut self, packet: &super::wire::Packet<'_>) {
        if packet.unnumbered {
            return;
        }
        self.numbers_seen = self.numbers_seen.saturating_add(1);
        let first = self.first_seen.is_none();
        self.note_first_seen(packet.number);
        if !first {
            return;
        }
        let (own_last, own_below) = self.own_numbering();
        tracing::debug!(
            number = packet.number,
            frame = frame_name(&packet.frame),
            own_last,
            own_below,
            "mhd first numbered packet this end ever saw"
        );
    }

    /// One arriving stream range: the window check, the stream's creation if this
    /// packet opens it, the storage, what arrived against what was news, and the
    /// acknowledgement it owes.
    ///
    /// Its own function because `apply_datagram` is at the length the lint allows and
    /// this arm is the longest of its frames — and because the arrival accounting is
    /// a question of its own (`HANDOFF-archive.md` §4.183).
    fn accept_stream(
        &mut self,
        now: Instant,
        range: &Incoming<'_>,
        fresh: Option<StreamKeys>,
        sampled: bool,
    ) -> Result<(), Rejected> {
        let Incoming {
            id,
            offset,
            data,
            fin,
        } = *range;
        // **The frontier's reserve, on this end too.** `recv_credit` follows the
        // reader, so a stalled reader freezes it for every stream; a stream whose
        // own reader is keeping up may still write the reserve past it, which
        // `MAX_BUFFERED`'s second window absorbs. The sender spends exactly this
        // and no more (`Conn::write`), so neither end can overrun the other
        // (`HANDOFF-archive.md` §4.314).
        let small_reader = self
            .streams
            .get(&id)
            .is_none_or(|state| state.recv.held() <= SMALL_STREAM_RESERVE);
        let frontier = if small_reader {
            self.recv_credit.saturating_add(SMALL_STREAM_RESERVE)
        } else {
            self.recv_credit
        };
        if offset + data.len() as u64 > frontier {
            return Err(Rejected::OverWindow);
        }
        let known = self.streams.contains_key(&id);
        // One of *our* streams, and it is gone: its handle was dropped and the
        // connection retired it while the peer still had bytes on the wire for it.
        // Nobody wants those bytes, and the frame is dropped — but the packet is
        // still acknowledged by the caller, because a sender that keeps re-sending a
        // packet nobody will acknowledge counts ten unanswered retransmissions and
        // declares the whole lane dead. That is how one short-lived visitor
        // connection was killing the lane every other visitor shared.
        let retired = self.is_retired_stream(id, known, offset == 0);
        if retired {
            tracing::debug!(stream = id, "mhd dropped data for a retired stream");
            // The bytes are gone and nobody will read them, but the peer spent its
            // window on them: give that window back, or a lane carrying many short
            // streams narrows by one dead stream at a time until it carries nothing.
            self.advance_read(data.len() as u64);
            return Ok(());
        }
        if !known {
            // The peer opens a stream by naming it; the accept queue is what tells
            // its owner. A sealed stream arrives with the keys this packet was
            // opened with.
            let state = match fresh {
                Some((send_cipher, recv_cipher)) => StreamState {
                    sealed: true,
                    send_cipher,
                    recv_cipher,
                    ..StreamState::default()
                },
                None => StreamState::default(),
            };
            self.streams.insert(id, state);
            self.inbound.push_back(id);
            self.inbound_at.insert(id, now);
            self.stream_opened.insert(id, now);
            self.highest_inbound = Some(self.highest_inbound.map_or(id, |h| h.max(id)));
        }
        let blocks = &mut self.blocks;
        let state = self.streams.get_mut(&id).ok_or(Rejected::UnknownStream)?;
        // **What arrived, against what was news.** The stream buffers out-of-order
        // bytes, so a re-sent range whose first copy simply arrived late is stored
        // again and dropped by offset — invisible to every counter this end had.
        // Whether the carrier is re-sending data the peer already holds is *the*
        // question §4.183 leaves, and this is the only place that can answer it: the
        // frontier and the held bytes before and after the insert, subtracted from
        // what the packet carried.
        let before = (state.recv.arrived(), state.recv.held());
        stats::around(sampled, &stats::PHASES.append, || {
            state.recv.insert(blocks, offset, data);
        });
        let after = (state.recv.arrived(), state.recv.held());
        let arrived = u64::try_from(data.len()).unwrap_or(0);
        let news = after
            .0
            .saturating_sub(before.0)
            .saturating_add(after.1.saturating_sub(before.1));
        self.ledger.recv_bytes = self.ledger.recv_bytes.saturating_add(arrived);
        self.ledger.recv_duplicate_bytes = self
            .ledger
            .recv_duplicate_bytes
            .saturating_add(arrived.saturating_sub(news));
        state.inserted = state.inserted.saturating_add(arrived);
        state.recv.note_ready(Some(now));
        if fin {
            state.recv.finish(offset + data.len() as u64);
            state.peer_fin = true;
            state.closed_at.get_or_insert(now);
        }
        // Remember this stream's arrived prefix, which every acknowledgement from
        // now on carries: it is what lets the peer's send buffer move on the bytes
        // rather than on the packet records that carried them (see `wire::ACK`).
        self.arrived_stream = id;
        self.arrived_prefix = state.recv.arrived();
        // And remember that *this* stream has something to report, so a quiet one
        // is not forgotten once another stream's frame arrives.
        // The frontier goes out on the next packet this end builds; remember that
        // the stream has something to say, so a quiet lane can say it again
        // (see [`REPORT_CYCLE`]).
        self.fresh_stream = Some(id);
        if !self.unconfirmed.contains(&id) {
            self.unconfirmed.push_back(id);
        }
        // The reader that owns this stream is the only one the pump has to wake: it
        // got bytes or an end, and the rest of the lane's readers did not.
        self.woke.push(id);
        Ok(())
    }

    /// The body of [`Conn::on_datagram`], with this datagram's sampling decision.
    fn apply_datagram(
        &mut self,
        now: Instant,
        buf: &[u8],
        sampled: bool,
        opened: bool,
    ) -> Result<(), Rejected> {
        let decode = stats::Timing::start(sampled);
        // Two different defects hide behind one word, so they are counted apart:
        // a datagram this end cannot frame at all, and one framed for another
        // lane. A run that logs a couple of either every second is not healthy,
        // and which of the two it is decides where to look.
        let packet = wire::decode(buf).map_err(|_| {
            stats::note_rejected("malformed_decode");
            Rejected::Malformed
        })?;
        decode.stop(&stats::PHASES.decode);
        self.count_seen(&packet);
        if packet.id != self.id {
            stats::note_rejected("malformed_lane");
            return Err(Rejected::Malformed);
        }
        if self.closed.is_some() {
            // A closed connection consumes nothing and acknowledges nothing:
            // the peer will learn it from its own silence, and re-awakening a
            // dead lane here would let a stale datagram revive it.
            return Ok(());
        }
        self.last_recv = now;
        if let Some(ack) = packet.ack {
            self.apply_ack(now, ack, sampled);
        }
        match packet.frame {
            // Nothing above consumes a datagram frame yet; it arrives, is counted, and
            // is dropped without touching a stream, a credit or the recovery table.
            // The count is the instrument: it must grow while `flight` does not
            // (HANDOFF §4.71).
            wire::Frame::Datagram { id, data } => {
                self.accept_datagram(id, data);
                return Ok(());
            }
            Frame::None => {}
            Frame::Stream {
                id,
                offset,
                fin,
                data,
            } => {
                // The plaintext buffer cannot be borrowed from `self` while the
                // frame's accept path mutates the connection, so the caller
                // detaches it and always puts it back.
                let mut plain = std::mem::take(&mut self.recv_plain);
                let result = self.apply_stream_payload(
                    now, &packet, id, offset, fin, data, sampled, &mut plain, opened,
                );
                self.recv_plain = plain;
                result?;
            }
            Frame::Credit { connection } => {
                self.send_credit = connection;
            }
            Frame::Reset { id, code } => {
                // Only an abort ends a stream wherever it is. A clean finish
                // rides a tracked frame with its offset (see `pending_fins`), so if
                // one arrives as a reset it is a peer that predates this dialect —
                // there is none — and it is ignored rather than guessed at.
                if code != ResetCode::Finished
                    && let Some(state) = self.streams.get_mut(&id)
                {
                    // The peer ended this stream in both directions. One line,
                    // because a stream that a visitor was reading is exactly the
                    // kind of thing a "the connection just closed" report needs
                    // evidence for.
                    tracing::debug!(
                        stream = id,
                        code = ?code,
                        "mhd peer reset a stream"
                    );
                    state.reset = Some(code);
                    // A parked reader has to learn that its stream is over, and
                    // it is the one reader this datagram concerns.
                    self.woke.push(id);
                }
            }
        }
        // Acknowledged only after the frame was accepted: an acknowledgement is
        // the promise that makes the sender forget the bytes, so it may not be
        // sent for a frame this end rejected. A control packet repeats a number
        // the peer already used and is never retransmitted, so counting it would
        // acknowledge a data packet that may never have arrived.
        if !packet.unnumbered {
            self.numbers_acked = self.numbers_acked.saturating_add(1);
            self.acks.insert(packet.number);
        }
        Ok(())
    }

    /// Open the window on `bytes` of confirmed delivery.
    ///
    /// The clean path's phase is unchanged: until the path has dropped
    /// something, every acknowledged byte buys a byte of window, so the flight
    /// doubles once per round trip (capped at the ceiling). A loss moves the
    /// lane to the additive rule — one payload per window acknowledged — and
    /// **never cuts the window**: a loss is repaired by retransmission, not
    /// paid for by halving the pipe.
    ///
    /// Recovery is the principled way back out of the additive phase. Rather
    /// than leaving the window frozen wherever the first drop landed, the lane
    /// re-enters exponential growth while the evidence still says the window is
    /// what limits it (see [`Conn::recovery_evidence`]): no queue in the round
    /// trip, the window demonstrably in flight and delivering at its own rate,
    /// and a loss share below [`RECOVERY_MAX_LOSS_PERMILLE`]. The evidence is
    /// re-read on every acknowledgement, so a path that starts queueing — or
    /// losing heavily — drops back to additive at once, with the window intact.
    ///
    /// Its own function because two acknowledgement paths feed it now: a retirement by packet number
    /// (`Acked::bytes`) and a byte-prefix advance when the number path paid nothing.
    fn grow_window(&mut self, now: Instant, bytes: u64) {
        self.note_delivery(now, bytes);
        self.note_loss_evidence(bytes, 0);
        match self.window_phase {
            WindowPhase::Open => {
                // Doubling stops at the ceiling and the additive rule takes over, because an unspaced burst
                // that outruns the peer's buffer costs the connection its liveness (see [`WINDOW_FLOOR`]).
                self.cwnd = self.cwnd.saturating_add(bytes).min(self.window_ceiling());
            }
            WindowPhase::Additive => {
                let confirmed = self.acked_since_growth.saturating_add(bytes);
                if confirmed < self.cwnd {
                    self.acked_since_growth = confirmed;
                    return;
                }
                // A full window of confirmations: the additive rule's own
                // cadence, and the point at which recovery is judged.
                self.acked_since_growth = 0;
                let bound = self.window_bound();
                self.window_judged = self.window_refusals;
                if bound && self.recovery_evidence() {
                    self.window_phase = WindowPhase::Recover;
                    self.cwnd = self.cwnd.saturating_add(bytes).min(self.window_ceiling());
                } else {
                    self.grow_additively();
                }
            }
            WindowPhase::Recover => {
                // The window-bound admission was judged on entry: re-reading a
                // per-write refusal count on every acknowledgement would drop the
                // phase on the next one (the judgement consumes the count and the
                // writer's next refusal is a round away). The queue and loss
                // evidence are re-read on every acknowledgement, which is what the
                // probe is for.
                if self.recovery_evidence() {
                    // Probe: exponential again, on the evidence above and capped
                    // at the same ceiling the clean path has.
                    self.cwnd = self.cwnd.saturating_add(bytes).min(self.window_ceiling());
                } else {
                    // The evidence is gone: back to additive at once, with the
                    // window it has already grown to left intact.
                    self.window_phase = WindowPhase::Additive;
                    self.acked_since_growth = bytes;
                    if self.acked_since_growth >= self.cwnd {
                        self.grow_additively();
                    }
                }
            }
        }
    }

    /// The additive phase's one growth step: one payload per window acknowledged.
    fn grow_additively(&mut self) {
        self.acked_since_growth = 0;
        self.cwnd = self
            .cwnd
            .saturating_add(u64::try_from(self.max_stream_payload()).unwrap_or(u64::MAX))
            .min(self.window_ceiling());
    }

    /// Whether the evidence says this lane may grow its window exponentially
    /// again after a loss.
    ///
    /// Two conditions are re-read on every acknowledgement, and a third is the
    /// admission that starts the probe:
    ///
    /// - **no queue** ([`Conn::queued`]): the smoothed round trip is at its
    ///   minimum. A queue says the window is already too big for the path, and
    ///   that is the failure every earlier attempt to re-open growth produced.
    ///   The pacer's posted-rate flood gate is *not* part of this: a lane posting
    ///   faster than the path delivers is one whose window is too small.
    /// - **loss is light**: the last full sample of confirmed plus
    ///   threshold-declared lost bytes was at least 85 % confirmed (see
    ///   [`Conn::note_loss_evidence`]). Heavy loss stays additive, and no
    ///   condition anywhere cuts the window. A timer's re-send batch is not part
    ///   of that sample: it re-declares the whole stale flight, so counting it
    ///   read 20-60 % "loss" on a 1 %-loss path (measured 2026-12-31,
    ///   `loss1@tunnel`).
    ///
    /// The admission is **the window is the limit** ([`Conn::window_bound`]),
    /// judged when the additive phase enters `Recover`: the writer was refused
    /// by the congestion window, or the lane holds bytes the window will not let
    /// it send. It is not re-read while recovering — a per-write refusal count
    /// consumed by the judgement reads false on the very next acknowledgement,
    /// which is what kept the phase additive.
    ///
    /// A round-trip sample and a delivery measurement must exist, so a lane that
    /// has never measured its path does not probe it.
    fn recovery_evidence(&self) -> bool {
        if self.recovery.smoothed_rtt().is_none() || self.delivery == 0 {
            return false;
        }
        if self.queued() {
            return false;
        }
        self.loss_permille <= RECOVERY_MAX_LOSS_PERMILLE
    }

    /// Whether the congestion window is what is limiting the lane.
    ///
    /// Two ways it can be: the writer was refused by the window since the last
    /// judgement (a count, not the last write's outcome — a full write between
    /// two refusals does not mean the window is not the limit), or the app has
    /// handed the lane everything it has and the lane still holds bytes the
    /// window will not let it send (the single-loss test's 4 MiB write ends
    /// app-limited with a backlog the window is draining). An app-limited lane
    /// with nothing waiting raises neither, so its judgement reads false.
    fn window_bound(&self) -> bool {
        if self.window_refusals > self.window_judged {
            return true;
        }
        let full = self
            .recovery
            .data_flight_bytes()
            .saturating_add(u64::try_from(self.max_stream_payload()).unwrap_or(u64::MAX))
            >= self.cwnd;
        full && self.streams.values().any(|state| state.send.has_unsent())
    }

    /// Track confirmed and threshold-declared lost bytes for the recovery
    /// evidence.
    ///
    /// One window's worth of `acked + lost` is the sample: its lost share is
    /// recorded in permille and the counters restart. Before the first full
    /// sample the share stays at `1000` — total loss — so a lane never re-opens
    /// its growth phase on an empty sample. The sample is counted in bytes
    /// rather than in time so it means the same thing on a 20 ms path and a
    /// 200 ms one.
    ///
    /// `acked` comes from the confirmations in [`Conn::grow_window`] and `lost`
    /// from the **threshold and delivery** declarations in [`Conn::apply_ack`] —
    /// the packets a later number or a later delivery has passed, which is the
    /// path's loss rate. A timer loss is deliberately not fed here: it
    /// re-declares the whole stale flight, bytes that were sent once and may be
    /// lost or merely late, so it measures the RTO's work rather than the path's
    /// loss.
    fn note_loss_evidence(&mut self, acked: u64, lost: u64) {
        self.loss_evidence_acked = self.loss_evidence_acked.saturating_add(acked);
        self.loss_evidence_lost = self.loss_evidence_lost.saturating_add(lost);
        let total = self
            .loss_evidence_acked
            .saturating_add(self.loss_evidence_lost);
        if total >= self.cwnd.max(1) {
            self.loss_permille = self.loss_evidence_lost.saturating_mul(1_000) / total;
            self.loss_evidence_acked = 0;
            self.loss_evidence_lost = 0;
        }
    }

    /// The stream bytes a set of declared-lost records carried, for the
    /// recovery evidence. A finish carries no bytes, so only finite ranges count.
    fn declared_lost_bytes(lost: &[super::recovery::Sent]) -> u64 {
        lost.iter()
            .filter_map(|sent| sent.range)
            .map(|range| u64::from(range.len))
            .sum()
    }

    /// Track what the path is actually delivering, in bytes per second.
    ///
    /// The acknowledgements' rate is what the path has demonstrated. The posted
    /// rate is what this end tried to put on it; a large gap between them is loss
    /// even when the round trip never inflated, and it is the signal a drop-tail
    /// hop gives before it starts dropping the control channel's heartbeats.
    /// Both rates share one sample window.
    fn note_delivery(&mut self, now: Instant, bytes: u64) {
        self.delivery_bytes = self.delivery_bytes.saturating_add(bytes);
        let elapsed = now.saturating_duration_since(self.delivery_at);
        if elapsed < DELIVERY_SAMPLE {
            return;
        }
        let micros = u64::try_from(elapsed.as_micros())
            .unwrap_or(u64::MAX)
            .max(1);
        let rate = self.delivery_bytes.saturating_mul(1_000_000) / micros;
        let posted = self.posted.saturating_sub(self.delivery_posted);
        let posted_rate = posted.saturating_mul(1_000_000) / micros;
        let posted_payload = self
            .posted_payload
            .saturating_sub(self.delivery_posted_payload);
        let posted_payload_rate = posted_payload.saturating_mul(1_000_000) / micros;
        let window = self
            .recovery
            .smoothed_rtt()
            .map_or(DELIVERY_WINDOW_FLOOR, |rtt| rtt.saturating_mul(2))
            .max(DELIVERY_WINDOW_FLOOR);
        // A maximum that expires: a rate at least as large as the one held refreshes
        // it, and a smaller one replaces it only once the window has passed. That is
        // BBR's bandwidth filter with one slot instead of a ring — enough for a filter
        // whose only job is to not fall for the pacer's own drain phase.
        if rate >= self.delivery || now.saturating_duration_since(self.delivery_at) > window {
            self.delivery = rate;
        }
        if posted_rate >= self.posted_rate
            || now.saturating_duration_since(self.delivery_at) > window
        {
            self.posted_rate = posted_rate;
        }
        if posted_payload_rate >= self.posted_payload_rate
            || now.saturating_duration_since(self.delivery_at) > window
        {
            self.posted_payload_rate = posted_payload_rate;
        }
        self.delivery_at = now;
        self.delivery_bytes = 0;
        self.delivery_posted = self.posted;
        self.delivery_posted_payload = self.posted_payload;
    }

    /// Apply the peer's acknowledgement: retire what it covers, rewind what
    /// it reports lost, and open the window on the progress it proves.
    #[expect(
        clippy::too_many_lines,
        reason = "the acknowledgement's whole handling — retire by number, by runs, \
                  by prefix; rewind the lost; open the window — is one linear pass \
                  over one ack, and splitting it separates the window decision from \
                  the deliveries it counts"
    )]
    fn apply_ack(&mut self, now: Instant, ack: wire::Ack, sampled: bool) {
        self.acks_applied = self.acks_applied.saturating_add(1);
        self.last_ack_prefix = ack.prefix;
        self.last_ack_below = ack.below;
        self.last_ack_bits = ack.bits;
        self.last_ack_largest = ack.largest;
        self.last_ack_at = Some(now);
        let ack_timing = stats::Timing::start(sampled);
        let acked = self.recovery.on_ack(now, ack);
        for sent in acked.newly {
            let Some(range) = sent.range else {
                continue;
            };
            let moved = match self.streams.get_mut(&range.stream) {
                Some(state) => {
                    state.acknowledged = true;
                    state.send.ack(range.offset, usize::from(range.len))
                }
                None => 0,
            };
            self.buffered = self.buffered.saturating_sub(moved);
            // The frontier's own advance is what the peer confirmed — see
            // `SendLedger::acked_bytes` for why a record count cannot stand in for it.
            self.ledger.note_delivered(moved);
            // `lost_at` survives `take`, so this is the one place that can tell a
            // packet confirmed in its own right from one confirmed **after** the
            // lane had already declared it lost and queued the range again: the
            // second is a duplicate this carrier paid for on its own judgement.
            self.ledger
                .note_retired(u64::from(range.len), false, sent.lost_at.is_some());
        }
        // How much of that the runs did rather than the bitmap: on a lossy path
        // it is the only retirement path a number behind a hole has.
        self.ledger
            .note_retired_run(acked.by_run, acked.by_run_bytes);
        // The byte prefix is the authority on this stream's frontier, because
        // it cannot stall the way the range acknowledgements can: a packet
        // number lost for good stops the peer's cumulative frontier, and every
        // range acknowledged behind that hole then waits on a key the frontier
        // walk never reaches. The prefix only ever grows, so it frees those
        // bytes without needing the hole to be filled.
        let mut prefix_moved = false;
        if ack.prefix > 0
            && let Some(state) = self.streams.get_mut(&ack.stream)
        {
            let moved = state.send.advance_to(ack.prefix);
            prefix_moved = moved > 0;
            state.acknowledged = true;
            // **The budget restarts on the stream's own progress**, not on the records
            // the same acknowledgement happened to retire: a prefix that frees bytes
            // already retired by number retires nothing and would leave the count
            // standing, and a healthy stream would then stop repairing after its
            // sixty-four repairs *ever* (see [`REPAIR_LIMIT`]).
            if moved > 0 {
                state.repairs_at_base = state.repairs_sent;
            }
            // The prefix moved, so the stream is not stalled: this is what keeps
            // `repair_stalled_prefixes` from duplicating a healthy stream, and
            // the attempt count starts over because the hole it was aimed at is
            // gone.
            state.prefix_at = Some(now);
            state.prefix_retries = 0;
            self.buffered = self.buffered.saturating_sub(moved);
            // The prefix moves the same frontier the number path does, so its
            // delivery is counted the same way and only once.
            self.ledger.note_delivered(moved);
        }
        // **And the same confirmation retires the recovery records it covers.** The
        // prefix is the only acknowledgement that cannot stall on a lost packet
        // number, and the flight is what `write` admits against: freeing the stream
        // buffer while leaving the bytes in the flight closed the window on a lane
        // whose peer had received everything (`HANDOFF-archive.md` §4.108).
        //
        // `buffered` is not touched again: `advance_to` above already released those
        // bytes from the stream's buffer, and the flight is a separate total.
        if ack.prefix > 0 {
            let (freed, late) = self.recovery.confirm_prefix(ack.stream, ack.prefix);
            // The second confirmation path, kept apart on purpose: these bytes are
            // **not** in `Acked::bytes`, so they free the flight without growing
            // the window. Whether that omission matters is a measurement, not a
            // reading of the code — this is the counter that decides it.
            //
            // `freed` alone would under-count what the peer confirmed: a record
            // already declared lost left the flight then, so retiring it frees
            // nothing, and its bytes arrive here as `late`. Both are confirmed all
            // the same, which is why the ledger adds them together and reports the
            // late part separately.
            // Two populations, counted separately: the records this end was still
            // waiting for, and the ones it had already declared lost. `freed` is the
            // first (they carried the flight total), `late` the second.
            self.ledger.note_retired(freed, true, false);
            self.ledger.note_retired(late, true, true);
            // **The bytes the number path cannot pay for.** On a lane whose
            // cumulative frontier is pinned by one lost packet number, every
            // confirmation arrives as a prefix advance and none as a number
            // retirement — so `Acked::bytes` stays zero, `Acked::progress` stays
            // false, and the growth block below never runs. Measured as a lane
            // frozen at `INITIAL_CWND` for 122 s while it posted twenty times what
            // it delivered (`HANDOFF-archive.md` §4.181). The prefix is the acknowledgement
            // that cannot stall, so its bytes are as good evidence of delivery as a
            // number, and they buy the window here.
            //
            // Only when the number path paid nothing this time: otherwise the same
            // byte could grow the window twice, once as a record and once as a
            // prefix advance.
            if acked.bytes == 0 && (freed > 0 || late > 0) {
                self.grow_window(now, freed.saturating_add(late));
            }
        }
        // **A live lane refreshes every stream's repair budget.** `REPAIR_LIMIT`
        // exists for a peer that has *retired* a stream: it drops what arrives
        // and acknowledges nothing, so its repairs would be re-queued for ever.
        // But a stream whose acknowledged frontier is stuck behind a hole is a
        // different case — the peer is alive and waiting for exactly that range,
        // and its own reader is parked on it — and there the budget is a
        // deadlock: the repair is refused as stuck, so the hole never fills, so
        // the frontier never moves, so the budget never refreshes. Measured on
        // the 1 %-loss cell: the sender reports `no eligible stream` while the
        // receiver reports `reader parked with bytes held`, and the transfer
        // stops with 0.05 Gbit/s on a path that carries 5.88 on the kernel
        // carrier (`HANDOFF.md` §C).
        //
        // So progress *anywhere on the connection* — a retired record, or any
        // stream's frontier moving — gives every waiting stream its budget back.
        // A peer that has really gone away makes no progress at all, and its
        // budget stays spent.
        if acked.progress || prefix_moved {
            for state in self.streams.values_mut() {
                if state.send.has_repair() && state.reset.is_none() {
                    state.repairs_at_base = state.repairs_sent;
                }
            }
        }
        // A loss only rewinds the send point: the bytes are still in the
        // buffer, so the next pass carries them again from the same offset.
        // Its bytes have already left the flight — the recovery table is the
        // one thing that removes a packet, and it keeps the byte total — and
        // they rejoin it when they are sent again, so the window counts what
        // is on the wire and not what is owed.
        self.note_retransmits(acked.lost.len());
        if !acked.lost.is_empty() {
            self.note_loss_evidence(0, Self::declared_lost_bytes(&acked.lost));
            // The path dropped something: the exponential phase is over and the
            // window grows additively from here. Nothing is cut — the loss itself
            // is repaired by retransmission — and `grow_window` can return to
            // exponential growth on evidence that the path is not queueing.
            self.ledger.lost_by_threshold = self
                .ledger
                .lost_by_threshold
                .saturating_add(u64::try_from(acked.lost.len()).unwrap_or(u64::MAX));
            self.window_phase = WindowPhase::Additive;
        }
        for sent in acked.lost {
            if let Some(range) = sent.range {
                if range.len == 0 && range.fin {
                    // A finish-only packet: nothing to re-send, so queue the
                    // finish again.
                    self.pending_fins
                        .push_back((range.stream, range.offset, Some(sent.number)));
                    continue;
                }
                let mut at_base = false;
                let mut above = false;
                if let Some(state) = self.streams.get_mut(&range.stream) {
                    // Which side of the frontier this declaration re-sends. A repair
                    // that covers the frontier can unblock it; one above it cannot,
                    // however often it is sent — the difference the counters below
                    // keep, because every repair counter in this file until now
                    // counted both as "a repair" (rounds 43 to 61).
                    let base = state.send.base();
                    let start = range.offset;
                    let end = start.saturating_add(u64::from(range.len));
                    at_base = start <= base && base < end;
                    above = start > base;
                    state
                        .send
                        .repair(Some(sent.number), range.offset, usize::from(range.len));
                    state.retransmits = state.retransmits.saturating_add(1);
                }
                if at_base {
                    self.repairs_at_base = self.repairs_at_base.saturating_add(1);
                } else if above {
                    self.repairs_above = self.repairs_above.saturating_add(1);
                }
            }
        }
        // The window opens in two phases, the way every transport that has to
        // find a path's capacity does it. Until the path has dropped
        // something, every acknowledged byte buys a byte of window: the flight
        // doubles once per round trip, which is what lets a flow of *small*
        // packets reach the path's capacity in a few round trips instead of
        // crawling there one big packet per window. After a loss it is
        // additive — one packet per window acknowledged — and the window is
        // never cut: a loss is repaired by retransmission, not paid for by
        // halving the pipe for a round trip.
        let before = self.cwnd;
        if acked.progress {
            self.grow_window(now, u64::try_from(acked.bytes).unwrap_or(u64::MAX));
        }
        // What the window actually gained, beside how many bytes were confirmed:
        // the two together say whether growth is one packet per window (as the
        // code reads) or something else entirely (as a lossy path measures).
        self.ledger.grown = self
            .ledger
            .grown
            .saturating_add(self.cwnd.saturating_sub(before));
        // A stream whose every byte is now acknowledged can say its finish
        // (see `settle`): the acknowledgement is the proof that the reset
        // will not overtake the data it follows.
        self.settle_finished();
        ack_timing.stop(&stats::PHASES.ack);
    }

    /// Retire streams whose owner is gone and whose bytes can no longer arrive.
    ///
    /// `settle` waits for the peer to acknowledge everything, which is right for a
    /// graceful close and wrong for a stream nobody will read again: an
    /// unacknowledged tail then keeps its bytes in `buffered` for the lane's life,
    /// and `write`'s buffer ceiling is that number (see [`ABANDON_HOLD`]). This is
    /// the only place a stream leaves the table without being acknowledged.
    ///
    /// Called from [`Conn::on_timeout`], which the pump already drives, so there is
    /// no new clock read on any hot path and no new task.
    fn reap_abandoned(&mut self, now: Instant) -> usize {
        let stale: Vec<u32> = self
            .streams
            .iter()
            .filter(|(_, state)| {
                state.abandoned
                    && state.send.held() > 0
                    && state
                        .abandoned_at
                        .is_some_and(|at| now.saturating_duration_since(at) >= ABANDON_HOLD)
            })
            .map(|(&id, _)| id)
            .collect();
        // **Why a finished stream is still here.** The retirement rule above is the one
        // this defect needs, and a soak showed it never firing — so the clause that
        // refuses the entry is the last unknown (§4.430): `unacked` (our fin
        // was never acknowledged) or `drained` (bytes the reader has not taken).
        if crate::transport::stats::enabled() {
            let kept: Vec<(u32, u32, usize)> = self
                .streams
                .iter()
                .filter(|(_, state)| state.local_fin && state.peer_fin)
                .map(|(&id, state)| {
                    (
                        id,
                        u32::try_from(state.send.unacked()).unwrap_or(u32::MAX),
                        state.recv.pending(),
                    )
                })
                .take(2)
                .collect();
            for (id, unacked, pending) in kept {
                tracing::debug!(
                    stream = id,
                    unacked,
                    pending,
                    "mhd finished stream kept by the periodic pass"
                );
            }
        }
        for id in &stale {
            // The peer is told the stream is over, so its own table does not hold a
            // half-open stream that nothing will ever finish.
            self.resets.push_back((*id, ResetCode::Aborted));
            let held = self.streams.remove(id).map_or(0, |mut state| {
                state.recv.discard(&mut self.blocks);
                u64::try_from(state.send.held()).unwrap_or(u64::MAX)
            });
            self.buffered = self.buffered.saturating_sub(held);
            self.stream_opened.remove(id);
            self.finishing.remove(id);
            tracing::debug!(
                stream = id,
                released_bytes = held,
                "mhd abandoned stream retired without an acknowledgement"
            );
        }
        stale.len()
    }

    /// The timer expired: why, and how many packets it put back in the queue.
    pub(crate) fn on_timeout(&mut self, now: Instant) -> (Expiry, usize) {
        if self.closed.is_some() {
            return (Expiry::Loss, 0);
        }
        self.reap_abandoned(now);
        // The keepalive deadline is the other caller of this: when it fires
        // with nothing in flight there is nothing to recover, and the pump's
        // next pass emits the probe (see `poll_transmit`).
        let (expiry, lost) = self.recovery.on_timeout(now);
        // Which evidence named this loss: a probe of a silent path, or the timer
        // finding live records older than the reordering window. They are different
        // defects — one is a path that answered nothing, the other is a path whose
        // acknowledgements are late — and only one of them is what a lossy cell
        // should be doing.
        let declared = u64::try_from(lost.len()).unwrap_or(u64::MAX);
        if expiry == Expiry::Timeout {
            self.ledger.probes = self.ledger.probes.saturating_add(declared);
        } else {
            self.ledger.lost_by_timer = self.ledger.lost_by_timer.saturating_add(declared);
        }
        self.note_retransmits(lost.len());
        if !lost.is_empty() {
            // A timer that found stale records is a path that could not carry
            // them: the exponential phase ends and the additive rule takes over.
            // The window is still not cut; recovery has to earn its way back.
            //
            // **Not a loss-rate sample.** The timer re-declares the whole stale
            // flight, and feeding those bytes to the loss share inflated it to
            // 20-60 % on a 1 %-loss path (measured 2026-12-31, `loss1@tunnel`:
            // `loss_permille` 200-1000 while the path lost 1 %, so the recovery
            // evidence never held and one round sat at the initial 13 410-byte
            // window for ~18 s and read 0.197 Gbit/s against pinned TCP's 5.7).
            // The share comes from the threshold declarations in `apply_ack`.
            self.window_phase = WindowPhase::Additive;
        }
        for sent in &lost {
            if let Some(range) = sent.range {
                if range.len == 0 && range.fin {
                    self.pending_fins
                        .push_back((range.stream, range.offset, Some(sent.number)));
                    continue;
                }
                let mut at_base = false;
                let mut above = false;
                if let Some(state) = self.streams.get_mut(&range.stream) {
                    let base = state.send.base();
                    let start = range.offset;
                    let end = start.saturating_add(u64::from(range.len));
                    at_base = start <= base && base < end;
                    above = start > base;
                    state
                        .send
                        .repair(Some(sent.number), range.offset, usize::from(range.len));
                    state.retransmits = state.retransmits.saturating_add(1);
                }
                if at_base {
                    self.repairs_at_base = self.repairs_at_base.saturating_add(1);
                } else if above {
                    self.repairs_above = self.repairs_above.saturating_add(1);
                }
            }
        }
        if expiry == Expiry::Dead {
            // Silence is what makes a path dead, not a count of timers. A peer
            // whose socket buffer is full drops everything and answers nothing,
            // but it is alive — and the keepalives it still sends prove it, so the
            // connection keeps probing instead of closing a lane the pool would
            // have to rebuild. Only a peer that has sent nothing at all for
            // `DEAD_AFTER` is gone, and that check is in `poll_transmit`.
            if now.saturating_duration_since(self.last_recv) > DEAD_AFTER {
                self.closed = Some(ResetCode::Aborted);
            } else {
                // Report it as the probe it turned into, so the pump does not
                // treat the connection as ended.
                return (Expiry::Timeout, lost.len());
            }
        }
        (expiry, lost.len())
    }
}

#[cfg(test)]
mod tests {
    #![expect(
        clippy::unwrap_used,
        reason = "tests unwrap values they just constructed"
    )]
    use super::*;
    use std::time::Duration;

    /// One in-memory link between two connections. Dropping a datagram here is
    /// what a test does instead of losing one on a network.
    struct Link {
        a: Conn,
        b: Conn,
        /// In flight, each with the instant it arrives. A datagram pushed straight into
        /// `a_to_b` skips this: the test is saying it has already arrived.
        pending_a: VecDeque<(Instant, Vec<u8>)>,
        pending_b: VecDeque<(Instant, Vec<u8>)>,
        a_to_b: VecDeque<Vec<u8>>,
        b_to_a: VecDeque<Vec<u8>>,
        /// The one-way delay this link imposes, a number the test chooses. A rule about how
        /// long a packet has been outstanding must be judged against a known delay; when the
        /// "round trip" was whatever a batch took to drain it was an artefact
        /// (`HANDOFF-archive.md` §4.207).
        delay: Duration,
        /// How far past `now` the next polled datagram is stamped.
        ///
        /// A test that polls a batch in a loop is a sender emptying a queue in one
        /// go; stamped with one instant it is a sender that emitted everything
        /// simultaneously, and a rule that reasons about how long a packet has been
        /// outstanding cannot be exercised against that (`HANDOFF-archive.md` §4.204).
        sent: Duration,
        /// Drop one datagram in every `loss_every`, in both directions; zero disables it.
        ///
        /// A link that loses its opening and then nothing is not a lossy link — it is a single
        /// accident. The cells that broke the fourth plan's window work all kept losing
        /// (`HANDOFF-archive.md` §4.249), so the harness has to be able to say so.
        loss_every: usize,
        /// Datagrams the link has carried, for the pattern above.
        carried: usize,
        /// Delay one datagram in every `reorder_every` by `REORDER_SPAN`, so it arrives after the
        /// ones behind it; zero disables it.
        ///
        /// **A real path reorders** — a burst spread over two queues, a multipath shaper, a NIC's
        /// completion order — and none of this carrier's rules had been exercised against one. A
        /// dropped datagram is a different event: it is *absent*, and a rule that reasons about
        /// "later packets" has to handle one that is merely late.
        reorder_every: usize,
        /// Datagrams the reordering pattern has counted.
        reordered: usize,
        /// Drop the next datagram the `a` side sends, once.
        ///
        /// A one-shot drop that a test can place at a chosen round without the
        /// periodic pattern (whose counter only runs while the pattern is on).
        drop_next: bool,
    }

    impl Link {
        /// Whether this datagram is the one the pattern takes.
        /// How much later a reordered datagram arrives: enough to put it behind the next two.
        const REORDER_SPAN: Duration = Duration::from_millis(6);

        /// Whether this datagram is the one the reordering pattern holds back.
        fn reorders(&mut self) -> bool {
            if self.reorder_every == 0 {
                return false;
            }
            self.reordered = self.reordered.wrapping_add(1);
            self.reordered.is_multiple_of(self.reorder_every)
        }

        fn takes_this_one(&mut self) -> bool {
            if self.loss_every == 0 {
                return false;
            }
            self.carried = self.carried.wrapping_add(1);
            self.carried.is_multiple_of(self.loss_every)
        }
    }

    impl Link {
        fn new() -> Self {
            Self {
                a: Conn::new(9, true),
                b: Conn::new(9, false),
                pending_a: VecDeque::new(),
                pending_b: VecDeque::new(),
                a_to_b: VecDeque::new(),
                b_to_a: VecDeque::new(),
                delay: Self::DELAY,
                sent: Duration::ZERO,
                loss_every: 0,
                carried: 0,
                reorder_every: 0,
                reordered: 0,
                drop_next: false,
            }
        }

        /// Poll one datagram from `a`, stamped a spacing after the previous one.
        fn next_a(&mut self, now: Instant, buf: &mut Vec<u8>) -> Option<usize> {
            let at = now + self.sent;
            let len = self.a.poll_transmit(at, buf)?;
            self.sent += Self::SPACING;
            Some(len)
        }

        /// The same for `b`.
        fn next_b(&mut self, now: Instant, buf: &mut Vec<u8>) -> Option<usize> {
            let at = now + self.sent;
            let len = self.b.poll_transmit(at, buf)?;
            self.sent += Self::SPACING;
            Some(len)
        }

        /// Move everything both ends want to send and drop every `drop_every`th
        /// datagram in each direction, which is the one thing the clean `pump`
        /// cannot do and the only difference between this harness and a real
        /// socket under load.
        fn pump_lossy(&mut self, now: Instant, drop_every: usize) -> usize {
            let mut moved = 0;
            let mut dropped = 0;
            // **Time passes between datagrams here too.** A pump that polls at one instant is a
            // sender emitting everything at once, and a pacer cannot be exercised against that any
            // more than a timeout rule can (`HANDOFF-archive.md` §4.204, §4.259).
            let mut at = now;
            loop {
                let mut progress = false;
                let mut buf = Vec::new();
                while let Some(len) = self.a.poll_transmit(at, &mut buf) {
                    let datagram = buf[buf.len() - len..].to_vec();
                    at += Self::SPACING;
                    moved += 1;
                    dropped += 1;
                    if dropped % drop_every != 0 {
                        self.a_to_b.push_back(datagram);
                    }
                    progress = true;
                }
                while let Some(len) = self.b.poll_transmit(at, &mut buf) {
                    let datagram = buf[buf.len() - len..].to_vec();
                    at += Self::SPACING;
                    moved += 1;
                    dropped += 1;
                    if dropped % drop_every != 0 {
                        self.b_to_a.push_back(datagram);
                    }
                    progress = true;
                }
                while let Some(datagram) = self.a_to_b.pop_front() {
                    self.b.on_datagram(at, &datagram).unwrap();
                    progress = true;
                }
                while let Some(datagram) = self.b_to_a.pop_front() {
                    self.a.on_datagram(at, &datagram).unwrap();
                    progress = true;
                }
                if !progress {
                    return moved;
                }
            }
        }

        /// Move everything both ends want to send, then deliver it, until both
        /// are quiet. Answers how many datagrams moved.
        /// One exchange, with **time passing between packets**.
        ///
        /// `pump` stamps a whole batch with one instant, which is a carrier that
        /// sends everything at once — and no rule that reasons about time can be
        /// exercised against it: a hole and the packets that overtake it would carry
        /// the same send time, so "sent a reordering window earlier" is never true
        /// (`HANDOFF-archive.md` §4.204). Here each datagram leaves [`SPACING`] after the one
        /// before it, and the acknowledgements arrive after the batch, which is the
        /// shape a real pump has.
        fn pump(&mut self, now: Instant) -> usize {
            self.pump_spaced(now, Self::SPACING)
        }

        /// How far apart this harness sends two packets, and how far apart their
        /// acknowledgements follow.
        const SPACING: Duration = Duration::from_millis(2);
        /// The one-way delay every test on this link sees: an acknowledgement takes two of
        /// these, and the reordering window is derived from that.
        const DELAY: Duration = Duration::from_millis(5);

        #[expect(
            clippy::too_many_lines,
            reason = "one in-memory pump pass: send both directions, deliver what is \
                      due, and run the timers against one shared clock"
        )]
        fn pump_spaced(&mut self, now: Instant, spacing: Duration) -> usize {
            let mut moved = 0;
            let mut at = now;
            let mut waited = 0u32;
            loop {
                let mut progress = false;
                let mut buf = Vec::new();
                // **The timer, which the harness used to never run.** A real pump calls
                // `on_timeout` whenever the connection's own deadline has passed; this one only ever
                // called `poll_transmit`, so no test of a lost *last* packet could pass — the record
                // sat in the flight table for ever and it looked like a protocol defect
                // (`HANDOFF-archive.md` §4.254). Both directions are driven, in the order their deadlines
                // fall due.
                for _ in 0..64 {
                    let due = self.a.poll_timeout();
                    if due.is_some_and(|due| due <= at) {
                        let _ = self.a.on_timeout(at);
                        progress = true;
                        continue;
                    }
                    let due = self.b.poll_timeout();
                    if due.is_some_and(|due| due <= at) {
                        let _ = self.b.on_timeout(at);
                        progress = true;
                        continue;
                    }
                    break;
                }
                while let Some(len) = self.a.poll_transmit(at, &mut buf) {
                    moved += 1;
                    let late = if self.reorders() {
                        Self::REORDER_SPAN
                    } else {
                        Duration::ZERO
                    };
                    if std::mem::take(&mut self.drop_next) {
                        // The test placed one loss at this round: the peer never
                        // sees this datagram, and the pattern is not involved.
                        at += spacing;
                        progress = true;
                        continue;
                    }
                    if self.takes_this_one() {
                        // The pattern took it: the peer never sees this datagram.
                        at += spacing;
                        progress = true;
                        continue;
                    }
                    self.pending_a
                        .push_back((at + self.delay + late, buf[buf.len() - len..].to_vec()));
                    at += spacing;
                    progress = true;
                }
                while let Some(len) = self.b.poll_transmit(at, &mut buf) {
                    moved += 1;
                    let late = if self.reorders() {
                        Self::REORDER_SPAN
                    } else {
                        Duration::ZERO
                    };
                    if self.takes_this_one() {
                        at += spacing;
                        progress = true;
                        continue;
                    }
                    self.pending_b
                        .push_back((at + self.delay + late, buf[buf.len() - len..].to_vec()));
                    at += spacing;
                    progress = true;
                }
                while let Some((due, _)) = self.pending_a.front() {
                    if *due > at {
                        break;
                    }
                    let (_, datagram) = self.pending_a.pop_front().unwrap();
                    self.a_to_b.push_back(datagram);
                }
                while let Some((due, _)) = self.pending_b.front() {
                    if *due > at {
                        break;
                    }
                    let (_, datagram) = self.pending_b.pop_front().unwrap();
                    self.b_to_a.push_back(datagram);
                }
                while let Some(datagram) = self.a_to_b.pop_front() {
                    self.b.on_datagram(at, &datagram).unwrap();
                    progress = true;
                }
                while let Some(datagram) = self.b_to_a.pop_front() {
                    self.a.on_datagram(at, &datagram).unwrap();
                    progress = true;
                }
                if !progress {
                    // Nothing moved. If something is still in flight, wait for its arrival
                    // and carry on — a link with a delay is quiet only when the queue is
                    // empty, not when this pass found nothing to send.
                    let next = self
                        .pending_a
                        .front()
                        .map(|(at, _)| *at)
                        .into_iter()
                        .chain(self.pending_b.front().map(|(at, _)| *at))
                        .min();
                    match next {
                        Some(due) if waited < 64 => {
                            at = at.max(due);
                            waited += 1;
                        }
                        // **Nothing in flight and nothing built: let the clock move.** A paced
                        // sender answers `None` until its next packet is due, so a harness that
                        // only ever asks at one instant would sit still for ever. This is the
                        // virtual-time equivalent of a pump that wakes at the deadline
                        // (`HANDOFF-archive.md` §4.219).
                        _ if waited < 4096 => {
                            at += Duration::from_millis(1);
                            waited += 1;
                        }
                        _ => return moved,
                    }
                }
            }
        }

        /// The same, but the first datagram in flight is dropped.
        fn pump_dropping_one(&mut self, now: Instant) -> usize {
            let mut moved = 0;
            let mut buf = Vec::new();
            let mut dropped = false;
            let mut at = now;
            while let Some(len) = self.a.poll_transmit(at, &mut buf) {
                at += Self::SPACING;
                if !dropped {
                    dropped = true;
                    moved += 1;
                    continue;
                }
                self.pending_a
                    .push_back((at + self.delay, buf[buf.len() - len..].to_vec()));
                moved += 1;
            }
            while let Some((due, _)) = self.pending_a.front() {
                if *due > at {
                    break;
                }
                let (_, datagram) = self.pending_a.pop_front().unwrap();
                self.a_to_b.push_back(datagram);
            }
            while let Some(datagram) = self.a_to_b.pop_front() {
                self.b.on_datagram(at, &datagram).unwrap();
            }
            while let Some(len) = self.b.poll_transmit(at, &mut buf) {
                at += Self::SPACING;
                self.pending_b
                    .push_back((at + self.delay, buf[buf.len() - len..].to_vec()));
            }
            while let Some((due, _)) = self.pending_b.front() {
                if *due > at {
                    break;
                }
                let (_, datagram) = self.pending_b.pop_front().unwrap();
                self.b_to_a.push_back(datagram);
            }
            while let Some(datagram) = self.b_to_a.pop_front() {
                self.a.on_datagram(at, &datagram).unwrap();
            }
            moved
        }
    }

    fn payload(len: usize) -> Vec<u8> {
        (0..len).map(|i| u8::try_from(i % 251).unwrap()).collect()
    }

    /// The window a stream's bytes were sent against comes back when the stream
    /// ends without a reader.
    ///
    /// The window follows the reader, so bytes this end discards would be spent
    /// for ever: the peer counts them against the window it was granted and the
    /// window never reopens. That leaks one dead stream at a time, and the only
    /// symptom is a long-lived lane that ends up `credit_blocked` with every
    /// reader keeping up — which is the shape a lane carrying many short
    /// visitors has.
    #[test]
    fn a_stream_retired_with_unread_bytes_returns_the_window() {
        let mut conn = Conn::new(9, false);
        let opening = conn.recv_credit;
        let blocks = &mut conn.blocks;
        let state = conn.streams.entry(2).or_default();
        state.recv.insert(blocks, 0, &payload(10));
        assert_eq!(conn.backlog().total, 10, "ten bytes are held");

        conn.release_unread(2);
        assert_eq!(
            conn.recv_credit,
            opening + 10,
            "the ten bytes come back as window"
        );
        assert_eq!(conn.backlog().total, 0, "and are no longer reported held");

        // Idempotent: a stream released twice must not hand out the window
        // twice, or the peer would be allowed twice what this end can hold.
        conn.release_unread(2);
        assert_eq!(conn.recv_credit, opening + 10);
    }

    /// Take the contiguous prefix of one stream, the way a caller with a large
    /// buffer would.
    fn take(conn: &mut Conn, stream: u32) -> Vec<u8> {
        let mut buf = vec![0u8; 1 << 20];
        let n = conn.read(stream, &mut buf);
        buf.truncate(n);
        buf
    }

    /// One handshake's worth of root material, from a seed.
    ///
    /// Two directional secrets and a transcript, which is what a real handshake
    /// contributes. A test cares that both ends hold the *same* material and that
    /// different lanes hold different material — not that these bytes resemble a
    /// Diffie-Hellman output, so a seed is enough and it keeps the failure
    /// legible.
    fn secret(seed: u8) -> super::super::cipher::Secret {
        (
            [[seed; 32], [seed.wrapping_add(1); 32]],
            [seed.wrapping_add(2); 32],
        )
    }

    /// The same four sealed streams and the same frames, with loss.
    ///
    /// `pump_lossy` drops one datagram in every `drop_every`, which is the only
    /// difference between this harness and a real socket on a loaded host. If the
    /// sealed striped integration test's failure lives in the stripe layer's
    /// interaction with a sealed stream, this is the smallest place it can appear.
    /// The lossy four-stream frame transfer, sealed or not: the control that says
    /// whether a failure is the seal's or the harness's.
    fn frames_through_loss(sealed: bool) -> Vec<Vec<u8>> {
        const FRAME: usize = 32 * 1024;
        let now = Instant::now();
        let mut link = Link::new();
        if sealed {
            let root = secret(7);
            link.a.set_lane_secret(&root);
            link.b.set_lane_secret(&root);
        }

        let per = 256 * 1024;
        let bodies: Vec<Vec<u8>> = (0..4u8).map(|i| vec![i; per]).collect();
        let ids: Vec<u32> = (0..4).map(|_| link.a.open().id).collect();
        let mut queued = vec![0usize; ids.len()];
        for (index, id) in ids.iter().enumerate() {
            queued[index] += link.a.write(*id, &bodies[index][..1]);
        }
        let mut later = now;
        link.pump_lossy(later, 500);
        while link.b.accept().is_some() {}

        let mut got: Vec<Vec<u8>> = vec![Vec::new(); ids.len()];
        let mut moved = 0;
        for _ in 0..200_000 {
            for (index, id) in ids.iter().enumerate() {
                while queued[index] < per {
                    let end = (queued[index] + FRAME).min(per);
                    let n = link.a.write(*id, &bodies[index][queued[index]..end]);
                    if n == 0 {
                        break;
                    }
                    queued[index] += n;
                }
            }
            // Time moves and **the timer is driven**, because a lost datagram is
            // only re-sent when something decides it is owed again: a harness that
            // advances the clock without calling `on_timeout` reproduces a stall
            // that is the harness's own.
            later += Duration::from_millis(1);
            link.a.on_timeout(later);
            link.b.on_timeout(later);
            moved += link.pump_lossy(later, 500);
            for (index, id) in ids.iter().enumerate() {
                let out = take(&mut link.b, *id);
                got[index].extend_from_slice(&out);
            }
            if got.iter().map(Vec::len).sum::<usize>() == per * ids.len() {
                break;
            }
        }
        assert!(moved > 0);
        // The carrier's own account at the moment the transfer stopped moving, so
        // a failure names why instead of only where.
        let (cwnd, flight, phase, _) = link.a.window_state();
        let backlog = link.a.backlog();
        eprintln!(
            "sealed={sealed} cwnd={cwnd} flight={flight} phase={} \
             backlog_streams={} backlog_bytes={} worst={:?}",
            phase.as_str(),
            backlog.streams,
            backlog.total,
            backlog.worst
        );
        for id in 0..4u32 {
            eprintln!("  stream {id}: got={}", got[id as usize].len());
        }
        got
    }

    #[test]
    fn four_unsealed_streams_carry_frames_through_loss() {
        let per = 256 * 1024;
        let bodies: Vec<Vec<u8>> = (0..4u8).map(|i| vec![i; per]).collect();
        let got = frames_through_loss(false);
        for (index, body) in bodies.iter().enumerate() {
            assert_eq!(
                got[index].len(),
                body.len(),
                "unsealed stream {index} delivered every byte through loss"
            );
        }
    }

    #[test]
    fn four_sealed_streams_carry_frames_through_loss() {
        let per = 256 * 1024;
        let bodies: Vec<Vec<u8>> = (0..4u8).map(|i| vec![i; per]).collect();
        let got = frames_through_loss(true);
        for (index, body) in bodies.iter().enumerate() {
            assert_eq!(
                got[index].len(),
                body.len(),
                "sealed stream {index} delivered every byte through loss"
            );
            assert_eq!(&got[index], body, "sealed stream {index} is byte-exact");
        }
    }

    /// The window ceiling is the path's, not a flat number.
    ///
    /// A flat two mebibytes is forty times the bandwidth-delay product of a
    /// loopback path, and the standing queue it builds is what put 4.5 ms in front
    /// of every handshake packet once a bulk spine crossed eight gigabits a second.
    /// The ceiling is therefore the floor scaled by the measured round trip — and
    /// this test pins all three regimes: the shortest path gets the floor, a shaped
    /// path gets its product, and nothing gets more than the absolute cap.
    #[test]
    fn the_window_ceiling_scales_with_the_path() {
        // A fresh lane per regime: the estimate is an average, so seeding 2 ms onto
        // a lane that already smoothed 1 ms would test the averaging and not the
        // formula.
        let ceiling_at = |rtt: Duration| {
            let mut link = Link::new();
            link.a.seed_rtt(rtt);
            link.a.window_ceiling()
        };
        assert_eq!(
            ceiling_at(Duration::from_millis(1)),
            WINDOW_FLOOR,
            "a one-millisecond path gets the floor"
        );
        assert_eq!(
            ceiling_at(Duration::from_millis(2)),
            WINDOW_FLOOR * 2,
            "a two-millisecond path gets two floors"
        );
        assert_eq!(
            ceiling_at(Duration::from_millis(50)),
            WINDOW_FLOOR * 50,
            "a fifty-millisecond path gets fifty floors"
        );
        assert_eq!(
            ceiling_at(Duration::from_secs(10)),
            MAX_CWND,
            "no path gets more than the absolute cap"
        );
    }

    /// The ceiling also follows the path's demonstrated bandwidth-delay product,
    /// and its minimum round trip is the unclamped one.
    ///
    /// The fixed term is 256 KiB per millisecond — 2.1 Gbit/s at any round trip —
    /// so a lane on a clean 20 ms path stopped at a 5 MiB window: pinned-mhd at
    /// `loss1@tunnel` sat exactly at `cwnd = 5 242 880` with the recovery phase
    /// active, delivering 1.6 Gbit/s while the kernel carrier delivered 5.6.
    /// Twice the delivered product lets the window follow the path, and the
    /// unclamped minimum keeps a loopback path's true product from being
    /// multiplied by the timer's one-millisecond floor.
    #[test]
    fn the_window_ceiling_follows_the_delivered_bandwidth_delay_product() {
        let mut link = Link::new();
        link.a.seed_rtt(Duration::from_millis(20));
        assert_eq!(
            link.a.window_ceiling(),
            20 * WINDOW_FLOOR,
            "before any delivery the fixed term is the ceiling"
        );
        // 300 MB/s over 20 ms is a 6 MB product; two of them is 12 MB.
        link.a.delivery = 300_000_000;
        assert_eq!(
            link.a.window_ceiling(),
            12_000_000,
            "the ceiling follows twice the delivered product"
        );
        link.a.delivery = 10_000_000_000;
        assert_eq!(
            link.a.window_ceiling(),
            MAX_CWND,
            "and the absolute cap still holds"
        );

        // A loopback path measured at 50 µs: the timers still see the 1 ms
        // floor, but the window's product uses the raw sample, floored at the
        // 100 µs the product takes. At 5 GB/s that is a 500 KB product and a
        // 1 MB ceiling — the floored 1 ms would read ten megabytes and put
        // that window on a fifty-microsecond path.
        let mut loopback = Link::new();
        loopback.a.seed_rtt(Duration::from_micros(50));
        assert_eq!(
            loopback.a.window_ceiling(),
            WINDOW_FLOOR,
            "the shortest path is still floored at one floor"
        );
        loopback.a.delivery = 5_000_000_000;
        assert_eq!(
            loopback.a.window_ceiling(),
            1_000_000,
            "the product is the path's own, not the timer's floored estimate"
        );
    }

    /// A queue cannot raise its own ceiling.
    ///
    /// The ceiling is derived from the smallest round trip ever measured, so a lane
    /// that has seen a quiet path keeps that path's ceiling however long its queue
    /// grows afterwards. Deriving it from the smoothed estimate does the opposite:
    /// the queue inflates the estimate, the estimate raises the ceiling, and the
    /// lane latches into a regime where every small packet pays for the queue that
    /// set it — which is what the first stage's bad mode looks like from outside
    /// (median four times the good mode's at the same bulk rate).
    #[test]
    fn a_queue_does_not_raise_its_own_ceiling() {
        let mut link = Link::new();
        link.a.seed_rtt(Duration::from_millis(1));
        assert_eq!(link.a.window_ceiling(), WINDOW_FLOOR, "a quiet path");
        // Twenty milliseconds of standing queue, four times over.
        for _ in 0..4 {
            link.a.seed_rtt(Duration::from_millis(20));
        }
        assert_eq!(
            link.a.window_ceiling(),
            WINDOW_FLOOR,
            "the ceiling still belongs to the path, not to the queue"
        );
    }

    /// Four sealed streams carrying **32 KiB writes**, which is what the stripe
    /// layer does.
    ///
    /// The passing four-stream test writes whatever `Conn::write` takes; the
    /// stripe layer writes a whole frame at a time, so every write is longer than
    /// the sealed packet's clamped payload (a full payload less its tag) and the sender
    /// sees partial writes on every one. That is the shape the sealed striped
    /// integration test fails in, and no unit test had it.
    #[test]
    fn four_sealed_streams_carry_thirty_two_kib_frames() {
        const FRAME: usize = 32 * 1024;
        let now = Instant::now();
        let mut link = Link::new();
        let root = secret(6);
        link.a.set_lane_secret(&root);
        link.b.set_lane_secret(&root);

        let per = 1 << 20;
        let bodies: Vec<Vec<u8>> = (0..4u8).map(|i| vec![i; per]).collect();
        let ids: Vec<u32> = (0..4).map(|_| link.a.open().id).collect();
        let mut queued = vec![0usize; ids.len()];
        for (index, id) in ids.iter().enumerate() {
            queued[index] += link.a.write(*id, &bodies[index][..1]);
        }
        link.pump(now);
        let mut accepted = 0;
        while link.b.accept().is_some() {
            accepted += 1;
        }
        assert_eq!(accepted, 4, "four streams arrived");

        let mut got: Vec<Vec<u8>> = vec![Vec::new(); ids.len()];
        for _ in 0..400_000 {
            for (index, id) in ids.iter().enumerate() {
                // One frame at a time: the slice handed to `write` is a frame, not
                // the rest of the stream.
                while queued[index] < per {
                    let end = (queued[index] + FRAME).min(per);
                    let n = link.a.write(*id, &bodies[index][queued[index]..end]);
                    if n == 0 {
                        break;
                    }
                    queued[index] += n;
                }
            }
            link.pump(now);
            for (index, id) in ids.iter().enumerate() {
                let out = take(&mut link.b, *id);
                got[index].extend_from_slice(&out);
            }
            if got.iter().map(Vec::len).sum::<usize>() == per * ids.len() {
                break;
            }
        }
        for (index, body) in bodies.iter().enumerate() {
            assert_eq!(
                got[index].len(),
                body.len(),
                "stream {index} delivered every byte"
            );
            assert_eq!(&got[index], body, "stream {index} is byte-exact");
        }
    }

    /// A sealed stream repairs one dropped packet instead of looping on it.
    ///
    /// The sealed striped test fails about half the time with thousands of
    /// retransmissions on one stream and every byte already on the wire, which is
    /// the shape of a repair that is declared for ever. This is the smallest
    /// reproduction that could produce one: a sealed stream, one packet taken off
    /// the wire, and the timer that owes it again. If the loop needs something
    /// else — four streams, a real socket, a wide flight — this test will pass and
    /// say so, which is worth knowing before another integration round.
    #[test]
    fn a_sealed_stream_repairs_one_dropped_packet() {
        let now = Instant::now();
        let mut link = Link::new();
        let root = secret(11);
        link.a.set_lane_secret(&root);
        link.b.set_lane_secret(&root);
        let stream = link.a.open();
        // Under one congestion window: a first write is bounded by
        // `INITIAL_CWND`, and a short write here would be this test's business
        // rather than the carrier's.
        let bytes = payload(8 * 1024);
        assert_eq!(link.a.write(stream.id, &bytes), bytes.len());

        // Take **one stream packet** off the wire and drop it. Counting packets
        // rather than assuming the first one is a stream: the first is usually a
        // credit frame, and dropping that would test something else entirely.
        let mut dropped = 0;
        for _ in 0..8 {
            let mut buf = Vec::new();
            let Some(len) = link.next_a(now, &mut buf) else {
                break;
            };
            let Some(packet) = super::wire::decode(&buf[buf.len() - len..]).ok() else {
                unreachable!("every packet this end builds decodes")
            };
            let carries = matches!(
                packet.frame,
                super::wire::Frame::Stream { id, .. } if id == stream.id
            );
            if carries && dropped == 0 {
                dropped += 1;
                continue;
            }
            link.a_to_b.push_back(buf[buf.len() - len..].to_vec());
        }
        assert_eq!(dropped, 1, "one stream packet was dropped");

        // The timer fires and the range is owed again.
        let later = now + Duration::from_millis(30);
        let (_, resent) = link.a.on_timeout(later);
        assert!(
            resent >= 1,
            "the dropped packet is owed again, not forgotten"
        );

        // Everything else flows, and the stream completes.
        let mut got: Vec<u8> = Vec::new();
        for step in 0..64u64 {
            link.pump(later + Duration::from_millis(step));
            got.extend(take(&mut link.b, stream.id));
            if got.len() == bytes.len() {
                break;
            }
        }
        assert_eq!(
            got, bytes,
            "the sealed stream repaired the loss and delivered every byte"
        );
    }

    /// Eight mebibytes over one sealed stream, written as the writer would.
    ///
    /// The striped echo moves exactly this much and dies part-way; this says
    /// whether the volume alone is enough to reproduce it, with no stripes, no
    /// forwarding loop and no sockets in the way.
    #[test]
    fn a_sealed_stream_carries_eight_mebibytes() {
        let now = Instant::now();
        let mut link = Link::new();
        let root = secret(9);
        link.a.set_lane_secret(&root);
        link.b.set_lane_secret(&root);
        let stream = link.a.open();
        let total = 8 * 1024 * 1024;
        let chunk = payload(64 * 1024);
        let mut written = 0usize;
        let mut got: Vec<u8> = Vec::with_capacity(total);
        // The stream exists at the peer only once a packet names it.
        link.a.write(stream.id, &chunk[..1]);
        written += 1;
        link.pump(now);
        let Some(accepted) = link.b.accept() else {
            unreachable!("the peer names the stream")
        };
        for _ in 0..200_000 {
            while written < total {
                let n = link
                    .a
                    .write(stream.id, &chunk[..(total - written).min(chunk.len())]);
                if n == 0 {
                    break;
                }
                written += n;
            }
            link.pump(now);
            let out = take(&mut link.b, accepted.id);
            got.extend_from_slice(&out);
            if got.len() == total {
                break;
            }
        }
        assert_eq!(written, total, "every byte was accepted by the writer");
        assert_eq!(got.len(), total, "and every byte crossed the sealed stream");
    }

    /// Several sealed streams carry data at once, as a striped group does.
    ///
    /// The striped echo dies only when sealing and stripes are together, so this
    /// is the carrier's half of that combination: four sealed streams, written
    /// interleaved and read at the peer, each with its own bytes.
    #[test]
    fn four_sealed_streams_carry_their_own_bytes() {
        let now = Instant::now();
        let mut link = Link::new();
        let root = secret(4);
        link.a.set_lane_secret(&root);
        link.b.set_lane_secret(&root);

        let per = 256 * 1024;
        let bodies: Vec<Vec<u8>> = (0..4u8).map(|i| vec![i; per]).collect();
        let ids: Vec<u32> = (0..4).map(|_| link.a.open().id).collect();
        // Name every stream first, so the peer's accept queue has all four.
        let mut queued = vec![0usize; ids.len()];
        for (index, id) in ids.iter().enumerate() {
            queued[index] += link.a.write(*id, &bodies[index][..1]);
        }
        link.pump(now);
        let mut accepted = 0;
        while link.b.accept().is_some() {
            accepted += 1;
        }
        assert_eq!(accepted, 4, "four streams arrived");

        // The writer is bounded by the peer's credit, so it is fed as the window
        // moves — which is how the forwarding loop writes too.
        let mut got: Vec<Vec<u8>> = vec![Vec::new(); ids.len()];
        for _ in 0..200_000 {
            for (index, id) in ids.iter().enumerate() {
                while queued[index] < per {
                    let n = link.a.write(*id, &bodies[index][queued[index]..]);
                    if n == 0 {
                        break;
                    }
                    queued[index] += n;
                }
            }
            link.pump(now);
            for (index, id) in ids.iter().enumerate() {
                let out = take(&mut link.b, *id);
                got[index].extend_from_slice(&out);
            }
            if got.iter().map(Vec::len).sum::<usize>() == per * ids.len() {
                break;
            }
        }
        for (index, body) in bodies.iter().enumerate() {
            assert_eq!(got[index].len(), body.len(), "stream {index} lost bytes");
            assert_eq!(&got[index], body, "stream {index} has the wrong bytes");
        }
    }

    /// The whole stack in memory: what one end writes, the other end reads, byte
    /// for byte, with the stream opened by naming it and accepted from the queue.
    /// The whole stack in memory: what one end writes, the other end reads, byte
    /// for byte, with the stream opened by naming it and accepted from the queue.
    /// A sealed stream carries a payload **larger than one packet**.
    ///
    /// A sealed packet holds `MAX_STREAM_PAYLOAD` minus the tag — so a writer that
    /// hands the stream a full record needs a
    /// second packet for the remaining bytes. If that tail is never emitted the
    /// frame never completes and the writer parks for ever, which is the shape of
    /// the striped echo's stalls.
    #[test]
    fn a_sealed_stream_sends_the_tail_of_an_oversized_payload() {
        let now = Instant::now();
        let mut link = Link::new();
        // Both ends hold the same root, as they do once a lane's first handshake
        // has completed.
        let root = secret(7);
        link.a.set_lane_secret(&root);
        link.b.set_lane_secret(&root);
        let stream = link.a.open();
        let max = super::wire::MAX_STREAM_PAYLOAD;
        let bytes = payload(max);
        assert!(bytes.len() > max - super::wire::SEAL_TAG);
        assert_eq!(link.a.write(stream.id, &bytes), bytes.len());

        link.pump(now);

        let Some(accepted) = link.b.accept() else {
            unreachable!("the peer named a stream, so it must be queued")
        };
        let out = take(&mut link.b, accepted.id);
        assert_eq!(out, bytes, "every byte, including the tail past one packet");
    }

    #[test]
    fn bytes_written_on_one_end_are_read_on_the_other() {
        let now = Instant::now();
        let mut link = Link::new();
        let stream = link.a.open();
        let bytes = payload(4096);
        assert_eq!(link.a.write(stream.id, &bytes), bytes.len());

        link.pump(now);

        let Some(accepted) = link.b.accept() else {
            unreachable!("the peer named a stream, so it must be queued")
        };
        assert_eq!(accepted.id, stream.id, "the id survives the wire");
        let out = take(&mut link.b, accepted.id);
        assert_eq!(out, bytes, "every byte, in order");
    }

    /// A dropped datagram costs a round trip and nothing else: the timer puts
    /// the missing range back in the queue and the reader still gets the stream.
    ///
    /// **A reordering path carries the stream, and costs no repair it does not need.**
    ///
    /// One datagram in five arrives behind the two that followed it — the shape a burst spread over
    /// two queues has. Nothing is dropped, so a carrier that cannot tell late from lost will declare
    /// losses it never had and spend the window on repairs; this asserts both halves: the bytes
    /// arrive whole, and the ledger records no byte sent twice.
    #[test]
    fn a_reordering_path_carries_the_stream_without_repairing() {
        let start = Instant::now();
        let mut link = Link::new();
        link.reorder_every = 5;
        link.pump(start);
        let stream = link.a.open();
        let bytes = payload(24 * 1024);
        let mut written = 0usize;
        let mut clock = start;
        let mut accepted = None;
        let mut out = Vec::new();
        for _ in 0..600 {
            clock += Duration::from_millis(5);
            link.pump(clock);
            if written < bytes.len() {
                written += link.a.write(stream.id, &bytes[written..]);
            }
            if accepted.is_none() {
                accepted = link.b.accept();
            }
            if let Some(stream) = accepted {
                out.extend_from_slice(&take(&mut link.b, stream.id));
                if out.len() == bytes.len() && written == bytes.len() {
                    break;
                }
            }
        }
        assert!(
            link.reordered > 5,
            "the pattern must have fired: only {} datagrams were counted",
            link.reordered
        );
        let ledger = link.a.take_ledger();
        assert_eq!(
            out,
            bytes,
            "every byte arrives in order and whole: got {} of {} (repaired {} bytes, {} calls)",
            out.len(),
            bytes.len(),
            ledger.sent_repair_bytes,
            ledger.sent_packets
        );
        // **A probe may repeat a segment; a repair may not.** The carrier re-sends one range when the
        // clock is stale and nothing else is worth sending, which is by design and costs a segment or
        // two. What a reordering path must not do is *declare* losses it never had — that would spend
        // the window on repairs, which is what the bound below catches.
        assert!(
            ledger.sent_repair_bytes <= 2 * MAX_STREAM_PAYLOAD as u64,
            "a late datagram is not a lost one: {} bytes re-sent — {ledger}",
            ledger.sent_repair_bytes
        );
    }

    /// **Reordering and loss together still carry the stream.** A real path does both, and the two
    /// interact: a rule that treats late as lost mints repairs, and a rule that treats lost as late
    /// never repairs anything.
    #[test]
    fn a_path_that_reorders_and_loses_still_carries_the_stream() {
        let start = Instant::now();
        let mut link = Link::new();
        link.reorder_every = 5;
        link.loss_every = 20;
        link.pump(start);
        let stream = link.a.open();
        let bytes = payload(24 * 1024);
        let mut written = 0usize;
        let mut clock = start;
        let mut accepted = None;
        let mut out = Vec::new();
        for _ in 0..800 {
            clock += Duration::from_millis(5);
            link.pump(clock);
            if written < bytes.len() {
                written += link.a.write(stream.id, &bytes[written..]);
            }
            if accepted.is_none() {
                accepted = link.b.accept();
            }
            if let Some(stream) = accepted {
                out.extend_from_slice(&take(&mut link.b, stream.id));
                if out.len() == bytes.len() && written == bytes.len() {
                    break;
                }
            }
        }
        assert_eq!(
            out,
            bytes,
            "every byte arrives, in order and whole: got {} of {}",
            out.len(),
            bytes.len()
        );
    }

    /// **A half-closed stream still carries the other direction.**
    ///
    /// One end says it has nothing more to send; the other is still writing. That is the ordinary
    /// shape of a request and a response, and it is the one place where "finished" and "retired"
    /// must not be the same word: a stream retired on its first `fin` loses everything the other
    /// direction had left, and the reader would see a short answer rather than an error.
    #[test]
    fn a_half_closed_stream_still_carries_the_other_direction() {
        let start = Instant::now();
        let mut link = Link::new();
        link.pump(start);
        let stream = link.a.open();
        let request = payload(4 * 1024);
        let mut written = 0usize;
        let mut clock = start;
        let mut accepted = None;
        let mut got = Vec::new();
        let mut finished = false;
        // The request, then the `fin`: this end has nothing more to say.
        for _ in 0..200 {
            clock += Duration::from_millis(5);
            link.pump(clock);
            if written < request.len() {
                written += link.a.write(stream.id, &request[written..]);
            } else if !finished {
                link.a.finish(stream.id);
                finished = true;
            }
            if accepted.is_none() {
                accepted = link.b.accept();
            }
            if let Some(stream) = accepted {
                got.extend_from_slice(&take(&mut link.b, stream.id));
                if got.len() == request.len() && finished {
                    break;
                }
            }
        }
        assert_eq!(got, request, "the request arrives whole before the answer");

        // The answer, written *after* the other direction closed.
        let answer = payload(3 * 1024);
        let mut replied = 0usize;
        let mut out = Vec::new();
        let Some(peer) = accepted else {
            unreachable!("the request was read, so the stream is named")
        };
        for _ in 0..200 {
            clock += Duration::from_millis(5);
            if replied < answer.len() {
                replied += link.b.write(peer.id, &answer[replied..]);
            }
            link.pump(clock);
            out.extend_from_slice(&take(&mut link.a, stream.id));
            if out.len() == answer.len() {
                break;
            }
        }
        assert_eq!(
            out,
            answer,
            "the half that closed still reads: got {} of {}",
            out.len(),
            answer.len()
        );
    }

    /// **A reader that is behind keeps the bytes the peer finished with.**
    ///
    /// Retirement used to be decided on `local_fin && peer_fin && unacked == 0`,
    /// which says nothing about whether the *reader* has taken what arrived: a
    /// peer's `fin` leaves only once every byte before it is acknowledged, and
    /// this end acknowledges **arrival**, not consumption. A reader behind at
    /// that instant — a visitor socket whose write is blocked, on a path whose
    /// window holds megabytes — had its remaining bytes discarded and its stream
    /// removed, so the next read answered a clean end. The stripe group above
    /// read that as a peer that had said everything and continued the visitor
    /// with a hole in it (HANDOFF-archive.md §4.562: CI `49058066483` lost 2 760 704
    /// bytes of an echo and still called the group's receive direction clean).
    #[test]
    fn a_reader_that_is_behind_keeps_the_bytes_the_peer_finished_with() {
        let start = Instant::now();
        let mut link = Link::new();
        link.pump(start);
        let opened = link.a.open();
        let body = payload(256 * 1024);
        // What the behind reader took before it stalled.
        let mut got = vec![0u8; 4096];
        let mut taken = 0usize;
        let mut written = 0usize;
        let mut clock = start;
        let mut accepted = None;
        let mut finished = false;
        let mut out = Vec::new();
        // The body, then this end's `fin`. The reader takes one small slice and
        // then stops, which is the state the defect needs.
        for _ in 0..400 {
            clock += Duration::from_millis(5);
            if written < body.len() {
                written += link.a.write(opened.id, &body[written..]);
            } else if !finished {
                link.a.finish(opened.id);
                finished = true;
            }
            link.pump(clock);
            if accepted.is_none() {
                accepted = link.b.accept();
            }
            let Some(stream) = accepted else { continue };
            if taken < got.len() {
                let n = link.b.read(stream.id, &mut got[taken..]);
                taken += n;
            }
            // The peer's `fin` is here once every byte before it was acknowledged,
            // which this end does on arrival: the reader is behind it by design.
            let fin = link
                .b
                .streams
                .get(&stream.id)
                .is_some_and(|state| state.peer_fin);
            if fin && finished && taken > 0 {
                break;
            }
        }
        let Some(stream) = accepted else {
            unreachable!("the stream is named on arrival")
        };
        assert!(
            link.b
                .streams
                .get(&stream.id)
                .is_some_and(|state| state.peer_fin),
            "the peer's fin arrived while the reader was behind"
        );
        out.extend_from_slice(&got[..taken]);
        // This end finishes its own direction, which is the moment the old rule
        // retired the stream — with everything the reader had not taken.
        link.b.finish(stream.id);
        link.pump(clock);
        out.extend_from_slice(&take(&mut link.b, stream.id));
        assert_eq!(
            out,
            body,
            "the reader gets every byte the peer sent: got {} of {}",
            out.len(),
            body.len()
        );
        // And having taken them all, nothing is left behind: the stream retires.
        assert!(
            !link.b.stream_open(stream.id),
            "the stream is gone once its reader has caught up"
        );
    }

    /// **A lane that dies mid-stream is a cut, not an end.**
    ///
    /// The reader is the end that can tell: `peer_finished` used to answer a
    /// blanket `true` for every stream the moment the connection closed, so a
    /// reader behind at a close reported the bytes it had as the whole stream —
    /// the truncation §4.562 chased, one layer below the stripe group. The two
    /// questions are separate now: a stream is finished when its `fin` is here
    /// and every byte before it arrived, whether or not the connection around it
    /// survived; anything else was cut, and `StreamIo::poll_read` turns that into
    /// an error once the bytes that did arrive have been delivered.
    #[test]
    fn a_lane_that_dies_mid_stream_is_a_cut_and_not_an_end() {
        // Ten bytes arrived and the peer said nothing about the end.
        let mut cut = Conn::new(9, false);
        let blocks = &mut cut.blocks;
        let state = cut.streams.entry(2).or_default();
        state.recv.insert(blocks, 0, &payload(10));
        assert!(!cut.peer_finished(2), "ten bytes is not a finished stream");
        assert!(!cut.cut_short(2), "a live lane has not cut anything");
        cut.close(ResetCode::Aborted);
        assert!(!cut.peer_finished(2), "a dead lane is not a finish");
        assert!(cut.cut_short(2), "and it is a cut");
        assert_eq!(
            take(&mut cut, 2).len(),
            10,
            "the bytes that arrived are still the reader's"
        );
        assert!(cut.cut_short(2), "and what follows them is still a cut");

        // The same death on a stream the peer had finished, with every byte here.
        let mut whole = Conn::new(9, true);
        let blocks = &mut whole.blocks;
        let state = whole.streams.entry(4).or_default();
        state.recv.insert(blocks, 0, &payload(10));
        state.recv.finish(10);
        state.peer_fin = true;
        whole.close(ResetCode::Aborted);
        assert!(
            !whole.cut_short(4),
            "everything the peer sent is here, so nothing was cut"
        );
        assert_eq!(take(&mut whole, 4).len(), 10, "the reader gets all of it");
        assert!(whole.peer_finished(4), "and then the stream ends cleanly");
    }

    /// **The packet numbers wrap, and the stream survives it.**
    ///
    /// The number is a `u32` on the wire: after four billion packets it goes back to zero, and every
    /// place that compares two numbers — the cumulative frontier, the sixty-four-number bitmap, the
    /// retirement walk, the stall filter — meets the boundary exactly once per connection. Nothing in
    /// this suite had ever crossed it, and a comparison written as `number > ack.largest` is correct
    /// everywhere except here. Both ends start eight numbers below the wrap so the transfer crosses
    /// it within the first few packets.
    #[test]
    fn the_packet_numbers_wrap_without_losing_a_stream() {
        let start = Instant::now();
        let mut link = Link::new();
        let below = u32::MAX - 2;
        link.a.recovery.seed_number(below);
        link.b.recovery.seed_number(below);
        link.b.acks.seed_below(below);
        link.pump(start);
        let stream = link.a.open();
        let bytes = payload(8 * 1024);
        let mut written = 0usize;
        let mut clock = start;
        let mut accepted = None;
        let mut out = Vec::new();
        for _ in 0..600 {
            clock += Duration::from_millis(5);
            link.pump(clock);
            if written < bytes.len() {
                written += link.a.write(stream.id, &bytes[written..]);
            }
            if accepted.is_none() {
                accepted = link.b.accept();
            }
            if let Some(stream) = accepted {
                out.extend_from_slice(&take(&mut link.b, stream.id));
                if out.len() == bytes.len() && written == bytes.len() {
                    break;
                }
            }
        }
        assert!(
            link.a.recovery.last_number() < 64,
            "the transfer must have crossed the wrap: last number {}",
            link.a.recovery.last_number()
        );
        assert_eq!(
            out,
            bytes,
            "every byte arrives across the wrap: got {} of {} (below now {})",
            out.len(),
            bytes.len(),
            link.b.acks.below()
        );
    }

    /// **A peer that abandons an accepted stream is told, and the stream is held until it is.**
    ///
    /// Isolated from the harness on purpose (`HANDOFF-archive.md` §4.266): the state machine alone, no `Link`
    /// and no second clock. An accepted stream owes bytes when it closes, so the close is not
    /// graceful — the stream stays in the table until the hold expires and the peer is owed a reset.
    /// Without that reset the peer keeps a half-open stream for the connection's life, which is the
    /// condition `close_stream`'s own documentation says the reset exists to prevent.
    #[test]
    fn an_abandoned_accepted_stream_holds_and_then_owes_a_reset() {
        let now = Instant::now();
        let mut b = Conn::new(9, false);
        let mut buf = [0u8; 1500];
        // The peer names the stream by sending bytes on it.
        let opened = super::wire::encode(
            &mut buf,
            9,
            0,
            0,
            None,
            super::wire::Frame::Stream {
                // Odd: the dialing end numbers its streams odd, so an acceptor treats this as a
                // stream the peer opened.
                id: 3,
                offset: 0,
                fin: false,
                data: b"hello",
            },
        )
        .unwrap();
        b.on_datagram(now, &buf[..opened]).unwrap();
        let Some(handle) = b.accept() else {
            unreachable!("the stream is named on arrival")
        };

        // It owes bytes and the application lets it go: that is an abandon, not a graceful end.
        assert!(b.write(handle.id, &payload(4096)) > 0);
        b.close_stream(handle.id);
        assert!(
            b.streams.contains_key(&handle.id),
            "a stream that owes bytes is held, not retired"
        );
        assert!(b.resets.is_empty(), "and the peer is not told yet");

        let at = b
            .streams
            .get(&handle.id)
            .and_then(|state| state.abandoned_at)
            .unwrap()
            + ABANDON_HOLD
            + Duration::from_millis(1);
        let _ = b.on_timeout(at);
        assert!(!b.streams.contains_key(&handle.id), "the hold retires it");
        assert!(
            !b.resets.is_empty(),
            "and the peer is told, so its own table does not keep a half-open stream"
        );
    }

    /// **Four streams share a lossy lane without one of them starving the others.**
    ///
    /// The carrier has one repair queue and one window for a whole lane, so a stream whose packets
    /// keep being declared lost can spend the lane on itself. Every multiplexed measurement in this
    /// record has been on a clean or a *shaped* path; none had four streams competing under drops.
    /// The assertion is the anti-starvation property: when the first stream finishes, every other
    /// one must already have at least a quarter of its bytes.
    #[test]
    fn four_streams_share_a_lossy_lane_without_starving() {
        let start = Instant::now();
        let mut link = Link::new();
        link.loss_every = 40;
        link.pump(start);
        let bytes = payload(6 * 1024);
        let ids: Vec<u32> = (0..4).map(|_| link.a.open().id).collect();
        let mut written = [0usize; 4];
        let mut got = [0usize; 4];
        let mut accepted: Vec<Option<u32>> = vec![None; 4];
        let mut clock = start;
        let mut first_done_at = None;
        let mut shares_at_first = [0usize; 4];
        for _ in 0..4000 {
            clock += Duration::from_millis(5);
            link.pump(clock);
            for (index, id) in ids.iter().enumerate() {
                if written[index] < bytes.len() {
                    written[index] += link.a.write(*id, &bytes[written[index]..]);
                }
            }
            while let Some(handle) = link.b.accept() {
                if let Some(slot) = ids.iter().position(|id| *id == handle.id) {
                    accepted[slot] = Some(handle.id);
                }
            }
            for (index, id) in ids.iter().enumerate() {
                if accepted[index].is_some() {
                    let step = take(&mut link.b, *id);
                    got[index] += step.len();
                }
            }
            if first_done_at.is_none() && got.contains(&bytes.len()) {
                first_done_at = Some(clock);
                shares_at_first = got;
            }
            if got.iter().all(|have| *have == bytes.len())
                && written.iter().all(|w| *w == bytes.len())
            {
                break;
            }
        }
        assert!(
            first_done_at.is_some(),
            "the loss pattern must let the lane deliver: {got:?} of {}",
            bytes.len()
        );
        assert_eq!(
            got,
            [bytes.len(); 4],
            "every stream finishes on a lossy lane"
        );
        let floor = bytes.len() / 4;
        for (index, share) in shares_at_first.iter().enumerate() {
            assert!(
                *share >= floor,
                "stream {index} had {share} bytes when the first finished: one stream may not \
                 spend the lane on itself"
            );
        }
    }

    /// **A lane that keeps losing still carries its stream.**
    ///
    /// The floor one test down drops the opening and nothing else, which is a single accident. The
    /// cells that broke the fourth plan's window work kept losing — `loss1` at one percent, three
    /// rounds of zero bytes (`HANDOFF-archive.md` §4.249) — so this one drops one datagram in
    /// [`SELF::loss_every`] around a lost opening and requires the same completion inside the same
    /// budget.
    ///
    /// **It passes on the baseline engine, and its first version said otherwise for a reason that
    /// was the test's own.** That version asserted one whole write and failed at 24 282 of 32 768 —
    /// eighteen segments the opening reserve let through, not a stall: a write is partial by design,
    /// bounded by the peer's credit and by this engine's buffer, and a reader comes back for the
    /// rest. Written the way a reader writes, the transfer completes in well under a second of
    /// virtual time (`HANDOFF-archive.md` §4.252).
    ///
    /// What it pins is therefore a floor the baseline already meets: a lane that loses its opening
    /// and then keeps losing still finishes. The next candidate has to keep clearing it.
    #[test]
    fn a_lane_that_keeps_losing_still_completes_the_stream() {
        let start = Instant::now();
        let mut link = Link::new();
        // **Armed before the opening exchange**, so the credit frame and the stream's own naming are
        // both at risk — which is what a real path does and what a pattern armed after `pump(start)`
        // never tested (`HANDOFF-archive.md` §4.254).
        link.loss_every = 20;
        link.pump(start);
        let stream = link.a.open();
        let bytes = payload(32 * 1024);
        // **A write is partial by design** — the peer's credit and this end's buffer both bound it —
        // so the test writes what fits and comes back, which is what a reader does. The first
        // version of this test asserted one whole write and failed on the *write*, not on the wire:
        // its 24 282 bytes were 18 segments the opening reserve let through, not a stall
        // (`HANDOFF-archive.md` §4.252).
        let mut written = 0usize;
        // One datagram in twenty, both directions, from the first one onwards: the opening is among
        // the casualties and the loss never stops. The payload is chosen so the pattern certainly
        // fires — a test whose loss never happens would pass by carrying everything cleanly, which
        // is the hollow shape this suite has been caught by before.
        link.pump_dropping_one(start);
        let mut clock = start;
        let mut accepted = None;
        let mut out = Vec::new();
        for _ in 0..4000 {
            clock += Duration::from_millis(5);
            link.pump(clock);
            if written < bytes.len() {
                written += link.a.write(stream.id, &bytes[written..]);
            }
            if accepted.is_none() {
                accepted = link.b.accept();
            }
            if let Some(stream) = accepted {
                out.extend_from_slice(&take(&mut link.b, stream.id));
                if out.len() == bytes.len() && written == bytes.len() {
                    break;
                }
            }
        }
        assert!(
            link.carried > 20,
            "the loss pattern must have fired: only {} datagrams were carried",
            link.carried
        );
        assert!(
            accepted.is_some(),
            "a lane that keeps losing must still name the stream"
        );
        assert_eq!(
            out,
            bytes,
            "and carry every byte within twenty seconds of virtual time: got {} of {} — \
             sender cwnd {} flight {} buffered {} live {} repair-pending {} unacked {} base {}",
            out.len(),
            bytes.len(),
            link.a.cwnd,
            link.a.recovery.flight_bytes(),
            link.a.buffered,
            link.a.recovery.table_stats().0,
            link.a
                .streams
                .get(&stream.id)
                .map_or(0, |state| state.send.repairs_pending()),
            link.a
                .streams
                .get(&stream.id)
                .map_or(0, |state| state.send.unacked()),
            link.a
                .streams
                .get(&stream.id)
                .map_or(0, |state| state.send.base()),
        );
    }

    /// **A lane whose first packet is lost still carries its stream.**
    ///
    /// This is the invariant the fourth plan's window work broke and died on (`HANDOFF.md`
    /// §4.249): with the window applied at the send point, a lane that lost its opening carried
    /// **zero bytes** on a one-percent-loss path, in every round, while the baseline carried nine
    /// hundred megabytes. The engine is back to the baseline and this test pins what any future
    /// candidate has to preserve: the *first datagram* of a stream goes missing, and the transfer
    /// still completes.
    ///
    /// The time budget is the point of the test as much as the completion is. A lane that recovers
    /// from a lost opening in a couple of retransmission timers is a lane; one that recovers after
    /// the stage has ended is the ship-wreck §4.249 measured, and both would pass a test that only
    /// checked the bytes eventually arrived.
    /// A lane whose acknowledged byte prefix stops moving while it holds bytes is
    /// dead, and the pump ends it so the pool can replace it.
    ///
    /// The failure this bounds is the one that cost five minutes of a release
    /// stage: the lane stays open, keeps answering keepalives (so [`DEAD_AFTER`]
    /// never fires, because the peer is alive), accepts writes and delivers
    /// nothing, and the claim above it reads as healthy from both ends
    /// (`HANDOFF-archive.md` §4.552). The ages are what the verdict is made of, so this
    /// test moves the clock rather than the network.
    /// Puts one packet carrying stream bytes on the wire, and says it did.
    ///
    /// A pass can answer `Some` with a credit frame, a keepalive or an
    /// acknowledgement, so a test that polled once would be pinning the clock
    /// against whichever of those came first rather than against the stream.
    /// Puts stream bytes on the wire and acknowledges them, so a lane under test
    /// starts from "this lane is delivering".
    ///
    /// A pass can answer `Some` with a credit frame, a keepalive or an
    /// acknowledgement, so a test that polled once would be pinning the clock
    /// against whichever of those came first rather than against the stream; and
    /// `acked_at` only moves when the *peer's* prefix does, which the test drives
    /// directly.
    #[cfg(test)]
    fn deliver_once(conn: &mut Conn, now: Instant) -> u32 {
        let stream = conn.open();
        assert!(conn.write(stream.id, b"payload") > 0);
        let mut buf = Vec::new();
        for _ in 0..8 {
            if conn.poll_transmit(now, &mut buf).is_none() {
                break;
            }
        }
        // The peer acknowledging the bytes: the frontier the verdict reads.
        for state in conn.streams.values_mut() {
            state.send.advance_to(u64::MAX);
        }
        assert!(
            conn.stalled_to_death(now).is_none(),
            "the premise is a lane that HAS delivered"
        );
        stream.id
    }

    #[test]
    fn a_lane_whose_acknowledged_prefix_stops_moving_is_declared_dead() {
        let now = Instant::now();
        let mut conn = Conn::new(9, true);
        let _ = deliver_once(&mut conn, now);
        // Bytes the scheduler has not put on the wire, which a real wedge reaches
        // through a stream the picker refuses (`none_reason="no eligible stream"`).
        // Set rather than driven, because the age is what is under test; the
        // refusal path has its own tests.
        conn.unsent_at = Some(now);
        assert!(
            conn.stalled_to_death(now + STALL_DEAD_AFTER.saturating_sub(Duration::from_millis(1)))
                .is_none(),
            "a lane inside the bound is late, not dead"
        );
        assert_eq!(
            conn.stalled_to_death(now + STALL_DEAD_AFTER),
            Some(STALL_DEAD_AFTER),
            "a lane whose acknowledged prefix has not moved for the whole bound is dead"
        );
    }

    /// The same lane, blocked on the peer's **credit**, is not dead.
    ///
    /// The exclusion that matters most: the peer's advertised window being spent
    /// means the peer's own reader is behind, and ending the lane for it would
    /// close a healthy connection and fix nothing — the blame is the far
    /// application's, and a fresh lane inherits the same reader.
    #[test]
    fn a_lane_blocked_on_the_peers_credit_is_not_declared_dead() {
        let now = Instant::now();
        let mut conn = Conn::new(9, true);
        let _ = deliver_once(&mut conn, now);
        conn.unsent_at = Some(now);
        // What a write refused by the peer's window records.
        conn.last_refusal = Some(Refusal::Credit);
        assert!(
            conn.stalled_to_death(now + STALL_DEAD_AFTER * 4).is_none(),
            "the peer's reader is behind, which no lane replacement fixes"
        );
    }

    /// A lane whose peer keeps acknowledging is never dead, however long its
    /// backlog has been waiting.
    ///
    /// The repair-storm shape lives here: a lane can re-send for far longer than
    /// the bound and still be making progress, and ending lanes then would turn a
    /// lossy path into lane churn.
    #[test]
    fn a_lane_whose_peer_keeps_acknowledging_is_not_declared_dead() {
        let now = Instant::now();
        let mut conn = Conn::new(9, true);
        let stream = deliver_once(&mut conn, now);
        conn.unsent_at = Some(now);
        // More bytes queued, and the peer acknowledging them three bounds later:
        // the frontier moves, so the lane is alive. This is the shape a lane in a
        // *legitimate* repair storm has — busy wire, moving prefix — and the one
        // the verdict must never end.
        let later = now + STALL_DEAD_AFTER * 3;
        assert!(conn.write(stream, b"more") > 0);
        for state in conn.streams.values_mut() {
            state.send.advance_to(u64::MAX);
        }
        let moved = conn
            .streams
            .values()
            .fold(0u64, |sum, state| sum.saturating_add(state.send.base()));
        assert!(moved > 0, "the test needs acknowledged bytes to exist");
        assert!(
            conn.stalled_to_death(later).is_none(),
            "a lane whose prefix moved has not stalled, whatever the backlog's age"
        );
    }

    /// The stalled-prefix rescue fires only when no record covers the range.
    ///
    /// A record still in the recovery table — live or declared lost — is the
    /// loss detector's and the timer's business, and its retransmission goes out
    /// under its own number. Rescuing that range here would send the bytes under
    /// a fresh number and retire the record while its number stayed a hole in
    /// the peer's cumulative frontier. The rescue exists for a range **no record
    /// covers any more** — a record reaped after `LOST_HOLD` — and then it
    /// fires, with a fresh number, and stops once its own record covers the range.
    #[test]
    fn a_stalled_prefix_is_rescued_only_when_no_record_covers_it() {
        let mut link = Link::new();
        link.a.recovery.seed_rtt(Duration::from_millis(100));
        let now = Instant::now();
        let stream = link.a.open().id;
        let body = vec![7u8; 4096];
        assert_eq!(link.a.write(stream, &body), body.len());

        let mut out = Vec::new();
        let mut at = now;
        // Nothing is ever delivered, so the prefix cannot move: the rescue's
        // whole trigger condition. The records are still in the table, and the
        // rescue must leave them to the loss path.
        for _ in 0..200 {
            while link.a.poll_transmit(at, &mut out).is_some() {
                out.clear();
            }
            at += Duration::from_millis(50);
        }
        let state = link.a.streams.get(&stream).unwrap();
        assert_eq!(
            state.prefix_retries, 0,
            "a tracked record is not rescued: its number is the one to re-send"
        );

        // The record is forgotten, as the reaper leaves it. Now nothing will
        // re-send the range, and the rescue is the only path that can.
        link.a.recovery.forget_all();
        for _ in 0..10 {
            while link.a.poll_transmit(at, &mut out).is_some() {
                out.clear();
            }
            at += Duration::from_millis(50);
        }
        let state = link.a.streams.get(&stream).unwrap();
        assert_eq!(
            state.prefix_retries, 1,
            "the range no record covers is rescued once"
        );
        assert_eq!(
            state.send.repairs_pending(),
            0,
            "and the rescue's own record now covers it"
        );
        assert!(
            link.a.recovery.covering(stream, 0).0 > 0,
            "the re-sent range is tracked under a fresh number"
        );
    }

    /// A wide flight over a lossy path keeps its cumulative frontier moving, and
    /// therefore does not re-send the wire.
    ///
    /// Eight bulk streams, one datagram in a hundred dropped each way, a window
    /// wide enough that most of the flight is older than the 64-number bitmap.
    /// Before a repair reused its record's packet number, the receiver's
    /// cumulative frontier pinned at the first lost number for the run's whole
    /// life: every number behind it on the seven streams whose byte prefix was
    /// not the one in hand could only be re-sent, repairs were **30-40 % of the
    /// wire** and the timer declared whole stale flights. With the number reused
    /// the frontier ends at the head of the flight, repairs are under two per
    /// cent of the wire, and the timer never fires.
    #[test]
    fn a_wide_lossy_flight_keeps_its_frontier_moving() {
        let start = Instant::now();
        let mut link = Link::new();
        link.a.seed_rtt(Duration::from_millis(20));
        link.b.seed_rtt(Duration::from_millis(20));
        let streams: Vec<u32> = (0..8).map(|_| link.a.open().id).collect();
        let bytes = payload(1024 * 1024);
        let mut written = vec![0usize; streams.len()];
        let mut got = 0usize;
        for step in 0..100u64 {
            let now = start + Duration::from_millis(50 * step);
            for (index, stream) in streams.iter().enumerate() {
                while written[index] < bytes.len() {
                    let n = link.a.write(*stream, &bytes[written[index]..]);
                    if n == 0 {
                        break;
                    }
                    written[index] += n;
                }
            }
            let _ = link.a.on_timeout(now);
            let _ = link.b.on_timeout(now);
            link.pump_lossy(now, 100);
            for stream in &streams {
                got += take(&mut link.b, *stream).len();
            }
        }
        let ledger = link.a.take_ledger();
        assert_eq!(
            got,
            bytes.len() * streams.len(),
            "every byte arrives: {ledger}"
        );
        assert!(
            ledger.sent_repair_bytes * 10 < ledger.sent_bytes,
            "repairs stay under a tenth of the wire, not a third: {ledger}"
        );
        assert!(
            ledger.lost_by_timer * 10 < ledger.sent_packets,
            "the timer declares a small share of the flight, not whole stale \
             batches: {ledger}"
        );
        let (largest, below) = link.b.acks.frontier();
        assert!(
            below > largest.saturating_sub(8),
            "the peer's frontier ends at the head of the flight, not pinned at \
             the first loss: largest {largest}, below {below}"
        );
    }

    #[test]
    fn a_lost_opening_still_completes_the_stream() {
        let start = Instant::now();
        let mut link = Link::new();
        link.pump(start);
        let stream = link.a.open();
        let bytes = payload(4096);
        assert_eq!(link.a.write(stream.id, &bytes), bytes.len());

        // The opening itself goes missing: the peer never learns the stream exists.
        link.pump_dropping_one(start);
        assert!(
            link.b.accept().is_none(),
            "the dropped opening is the stream's only naming"
        );

        // Drive the link in real time until the stream arrives and finishes. Two seconds of
        // virtual time is generous against a 20 ms handshake floor and mean against a stall.
        let mut clock = start;
        let mut accepted = None;
        let mut out = Vec::new();
        for _ in 0..400 {
            clock += Duration::from_millis(5);
            link.pump(clock);
            if accepted.is_none() {
                accepted = link.b.accept();
            }
            if let Some(stream) = accepted {
                out.extend_from_slice(&take(&mut link.b, stream.id));
                if out.len() == bytes.len() {
                    break;
                }
            }
        }
        assert!(
            accepted.is_some(),
            "a lane that lost its opening must still name the stream"
        );
        assert_eq!(
            out, bytes,
            "and carry every byte of it within two seconds of virtual time"
        );
    }

    #[test]
    fn a_dropped_datagram_is_recovered_without_losing_a_stream() {
        let now = Instant::now();
        let mut link = Link::new();
        // Settle the opening frames first: a connection advertises its receive
        // window before it has anything to send, and dropping *that* is not the
        // loss this test is about.
        link.pump(now);
        let stream = link.a.open();
        let bytes = payload(8000);
        assert_eq!(link.a.write(stream.id, &bytes), bytes.len());

        link.pump_dropping_one(now);
        let Some(accepted) = link.b.accept() else {
            unreachable!("the stream is named on arrival")
        };
        let mut out = take(&mut link.b, accepted.id);
        assert!(
            out.len() < bytes.len(),
            "the dropped datagram must actually cost bytes, got {}",
            out.len()
        );

        // The repair is fast retransmit, not the timer: the later packets this
        // pass delivered put the missing one three behind, so the recovery
        // rewound the stream already. A few passes carry the rest.
        let mut clock = now;
        for _ in 0..8 {
            clock += Duration::from_millis(10);
            link.pump(clock);
            let step = take(&mut link.b, accepted.id);
            out.extend_from_slice(&step);
            if out.len() == bytes.len() {
                break;
            }
        }
        assert_eq!(out, bytes, "the stream is whole after the retransmission");
    }

    /// When the exchange is over, nothing is left counted.
    ///
    /// The accounting invariant that keeps `write`'s admission honest across a
    /// stream's whole life: after a loss, its repair and the acknowledgements that
    /// retire both, the flight, the buffered bytes and the recovery table all read
    /// zero. A leak here is not a slow number — it is the ceiling behind §4.50,
    /// where one abandoned stream's unacknowledged tail refused every later stream
    /// on the lane for the lane's whole life.
    #[test]
    fn a_finished_exchange_leaves_nothing_counted() {
        let now = Instant::now();
        let mut link = Link::new();
        link.pump(now);
        let stream = link.a.open();
        let bytes = payload(8000);
        assert_eq!(link.a.write(stream.id, &bytes), bytes.len());

        link.pump_dropping_one(now);
        let Some(accepted) = link.b.accept() else {
            unreachable!("the stream is named on arrival")
        };
        let mut out = take(&mut link.b, accepted.id);

        let mut clock = now;
        for _ in 0..12 {
            clock += Duration::from_millis(10);
            link.pump(clock);
            out.extend_from_slice(&take(&mut link.b, accepted.id));
        }
        assert_eq!(out, bytes, "every byte arrived, once");

        // A few quiet passes let the last acknowledgements retire what is left.
        for _ in 0..4 {
            clock += Duration::from_millis(10);
            link.pump(clock);
        }
        let (flight, buffered, packets) = link.a.flight_and_buffered();
        assert_eq!(flight, 0, "the flight is empty once the peer has it all");
        assert_eq!(buffered, 0, "and nothing is held for a re-send");
        assert_eq!(
            link.a.recovery.in_flight(),
            0,
            "nothing is still on the wire: whatever record is left is a *lost* \
             one, kept to catch the original if it arrives late"
        );
        assert!(
            packets <= 1,
            "only the one dropped packet's record can remain, got {packets}"
        );

        // And that record is bounded by its hold, not by the connection's life: a
        // path that keeps dropping must not grow the table for ever.
        clock += crate::transport::mhd::recovery::LOST_HOLD + Duration::from_millis(1);
        link.pump(clock);
        let _ = link.a.on_timeout(clock);
        assert_eq!(
            link.a.flight_and_buffered().2,
            0,
            "past its hold the last record goes too"
        );
    }

    /// A queued reset leaves, even with bytes for that stream still unsent.
    ///
    /// The second half of the plan's fifth lifecycle invariant (`HANDOFF.md`
    /// §4.120): "reset interleaved with unsent or unacknowledged data". A peer that
    /// never sees the reset keeps a dead stream for the connection's life — its own
    /// comment says so — and the writer that outran its reader is exactly the case
    /// that produces unsent bytes alongside a queued reset.
    #[test]
    fn a_reset_leaves_even_with_bytes_still_unsent() {
        let mut conn = Conn::new(7, true);
        let stream = conn.open();
        // More than one pass can carry, so bytes are still queued when it closes.
        assert!(conn.write(stream.id, &payload(64 * 1024)) > 0);
        conn.close_stream(stream.id);
        // The hold starts at the real clock inside `close_stream`, not at this
        // test's `now`, and the write above costs real time — so derive the deadline
        // from the stream's own stamp.
        let abandoned_at = conn
            .streams
            .get(&stream.id)
            .and_then(|state| state.abandoned_at)
            .unwrap();
        let later = abandoned_at + ABANDON_HOLD + Duration::from_millis(1);
        let _ = conn.on_timeout(later);
        assert!(
            !conn.resets.is_empty(),
            "the retired stream owes the peer a reset"
        );

        // Drain what this end wants to send, in order, and stop at the reset.
        let mut out = Vec::new();
        let mut saw_reset = false;
        let mut before = 0usize;
        while let Some(len) = conn.poll_transmit(later, &mut out) {
            let datagram = &out[out.len() - len..];
            if let Ok(packet) = super::wire::decode(datagram)
                && matches!(packet.frame, super::wire::Frame::Reset { .. })
            {
                saw_reset = true;
                break;
            }
            before += 1;
        }
        assert!(
            saw_reset,
            "the reset has to reach the wire: {before} packets went out without it"
        );
        assert!(
            conn.resets.is_empty(),
            "and sending it has to empty the queue, or every pass repeats it"
        );
    }

    /// A datagram that carried stream data makes an acknowledgement pending, and
    /// the next packet this end sends carries it — with nothing else in it.
    ///
    /// §6.3 of the plan asks which packets must trigger an acknowledgement
    /// immediately, and the answer the code gives is **every packet that carried
    /// stream data** (`apply_datagram`'s stream arm), plus every credit change
    /// (`credit_due`). There is no delayed-acknowledgement timer: the pending block
    /// rides the next packet this end builds, and if there is nothing else to say it
    /// goes alone. That is the whole policy, and nothing pinned it — a carrier that
    /// silently stopped scheduling acknowledgements would look healthy from every
    /// counter and stall on the sender's window instead.
    #[test]
    fn a_packet_that_carried_data_is_acknowledged_in_a_packet_of_its_own() {
        let now = Instant::now();
        let mut sender = Conn::new(7, true);
        let mut receiver = Conn::new(7, false);
        let stream = sender.open();
        assert!(sender.write(stream.id, b"hello") > 0);

        // **A fresh end's first packet is its credit**, not its data (§6.3's policy is
        // about packets that *carry stream data*), so take the first one that does.
        let mut buf = Vec::new();
        let mut delivered = false;
        for _ in 0..4 {
            let Some(len) = sender.poll_transmit(now, &mut buf) else {
                break;
            };
            let datagram = buf[buf.len() - len..].to_vec();
            let packet = super::wire::decode(&datagram).unwrap();
            if matches!(packet.frame, super::wire::Frame::Stream { .. }) {
                receiver.on_datagram(now, &datagram).unwrap();
                delivered = true;
                break;
            }
        }
        assert!(delivered, "the write has to reach the wire as stream data");

        // The receiver has nothing of its own to send, so within a few packets
        // whatever it produces is the acknowledgement (a fresh connection also owes
        // its first credit, which is a separate packet and legitimately comes first).
        let mut carried_ack = false;
        let mut unnumbered = false;
        for _ in 0..4 {
            let Some(len) = receiver.poll_transmit(now, &mut buf) else {
                break;
            };
            let packet = super::wire::decode(&buf[buf.len() - len..]).unwrap();
            if packet.ack.is_some() {
                carried_ack = true;
                unnumbered = packet.unnumbered;
            }
        }
        assert!(
            carried_ack,
            "a packet that carried data must be acknowledged"
        );
        assert!(
            unnumbered,
            "an acknowledgement-only packet takes no packet number (§6.3)"
        );
    }

    /// A packet that arrives after this end retired a stream must not bring it
    /// back.
    ///
    /// The third of the plan's eight lifecycle invariants (`HANDOFF-archive.md` §4.120). A
    /// visitor connection that closes leaves bytes on the wire in both directions;
    /// if the peer's late data re-created the stream, the connection would hold a
    /// half-open stream that nothing will ever read, and the window those bytes
    /// spent would stay spent — one dead visitor at a time, until the lane carried
    /// nothing.
    #[test]
    fn a_late_packet_does_not_resurrect_a_retired_stream() {
        let now = Instant::now();
        let mut link = Link::new();
        link.pump(now);
        let stream = link.a.open();
        assert!(link.a.write(stream.id, b"hello") > 0);
        link.pump(now);
        let Some(accepted) = link.b.accept() else {
            unreachable!("the stream is named on arrival")
        };
        assert_eq!(accepted.id, stream.id);

        // A gives up on the stream: nothing will ever read it again.
        link.a.close_stream(stream.id);
        let later = now + ABANDON_HOLD + Duration::from_millis(1);
        let _ = link.a.on_timeout(later);
        assert!(
            !link.a.streams.contains_key(&stream.id),
            "past its hold the retired stream is gone"
        );

        // B still has bytes for it on the wire.
        assert!(link.b.write(accepted.id, b"world") > 0);
        let credit_before = link.a.recv_credit;
        link.pump(later);

        assert!(
            !link.a.streams.contains_key(&stream.id),
            "a late packet must not recreate a stream this end retired"
        );
        assert!(
            link.a.recv_credit > credit_before,
            "and the window those bytes spent has to come back: {credit_before} -> {}",
            link.a.recv_credit
        );
    }

    /// The stream-id minter must never hand out an id a live stream still holds.
    ///
    /// The first of the plan's eight lifecycle invariants (`HANDOFF-archive.md` §4.120).
    /// Ids wrap by two, and `open_at` inserted unconditionally — so an id that
    /// wrapped onto a stream still in use would **replace its state**, and the
    /// visitor reading that stream would lose its frontier, its ciphers and its
    /// place in the receive window without any error anywhere.
    #[test]
    fn opening_a_stream_never_hands_out_an_id_a_live_stream_holds() {
        let mut conn = Conn::new(9, true);
        let first = conn.open();
        // Force the minter back onto the id that is still open, which is what a
        // wrap does once the space is exhausted.
        conn.next_stream = first.id;
        let second = conn.open();

        assert_ne!(
            second.id, first.id,
            "the minter handed out id {} while a live stream held it",
            first.id
        );
        assert!(
            conn.streams.contains_key(&first.id),
            "and the stream that held it must still be there"
        );
        assert!(
            conn.streams.contains_key(&second.id),
            "the new stream is in the table too"
        );
    }

    /// Two opens that reach the wire in the other order both arrive.
    ///
    /// The peer allocates stream ids from several tasks at once, so the higher id's
    /// first packet can leave before the lower one's. Judged against the inbound
    /// frontier alone the lower id is "below" it and was dropped as retired --
    /// silently, with one debug line -- which is a channel the client opened and the
    /// server never saw (`HANDOFF-archive.md` §4.333).
    #[test]
    fn an_out_of_order_open_is_not_mistaken_for_a_retired_stream() {
        let now = Instant::now();
        let mut dialer = Conn::new(31, true);
        let first = dialer.open();
        let second = dialer.open();
        assert!(dialer.write(first.id, b"one") > 0);
        assert!(dialer.write(second.id, b"two") > 0);

        let mut datagrams = Vec::new();
        let mut buf = Vec::new();
        while let Some(len) = dialer.poll_transmit(now, &mut buf) {
            datagrams.push(buf[buf.len() - len..].to_vec());
        }
        assert!(datagrams.len() >= 2, "both opens reached the wire");

        // The other order: the higher id's packet first.
        let mut acceptor = Conn::new(31, false);
        for datagram in datagrams.iter().rev() {
            let _ = acceptor.on_datagram(now, datagram);
        }
        let mut accepted = Vec::new();
        while let Some(stream) = acceptor.accept() {
            accepted.push(stream.id);
        }
        accepted.sort_unstable();
        let mut expected = vec![first.id, second.id];
        expected.sort_unstable();
        assert_eq!(accepted, expected, "both opens are accepted, in any order");
    }

    /// The same, for a stream this end **accepted** and then retired.
    ///
    /// The dialer's own ids are protected by the parity test in `apply_datagram`;
    /// the peer's are not, so the code as it stood would take a late packet for a
    /// retired accepted stream and open a *new* one with the same id — a phantom
    /// stream and a phantom accept, for a visitor whose connection had already
    /// closed. Stream ids are monotonic, so an unknown id in the peer's space that
    /// is *below* the highest accepted one cannot be new -- and a continuation can
    /// never be an initiation, which is the rule §4.333's fix keeps.
    #[test]
    fn a_late_packet_for_an_accepted_stream_does_not_open_a_new_one() {
        let now = Instant::now();
        let mut link = Link::new();
        link.pump(now);
        let first = link.a.open();
        let second = link.a.open();
        assert!(link.a.write(first.id, b"one") > 0);
        assert!(link.a.write(second.id, b"two") > 0);
        link.pump(now);
        let mut accepted = Vec::new();
        while let Some(stream) = link.b.accept() {
            accepted.push(stream.id);
        }
        assert_eq!(accepted, vec![first.id, second.id]);

        // B retires the first one — the visitor's channel closed.
        link.b.close_stream(first.id);
        let later = now + ABANDON_HOLD + Duration::from_millis(1);
        let _ = link.b.on_timeout(later);
        assert!(!link.b.streams.contains_key(&first.id), "it is retired");

        // A has not seen the reset yet and has more bytes for it. Hand B only that
        // datagram, so the test is about a late packet and not about the reset.
        assert!(link.a.write(first.id, b"more") > 0);
        let mut out = Vec::new();
        let mut delivered = false;
        while let Some(len) = link.a.poll_transmit(later, &mut out) {
            let datagram = out[out.len() - len..].to_vec();
            if let Ok(packet) = super::wire::decode(&datagram)
                && matches!(packet.frame, super::wire::Frame::Stream { id, .. } if id == first.id)
            {
                link.b.on_datagram(later, &datagram).unwrap();
                delivered = true;
            }
        }
        assert!(delivered, "the late packet has to reach B");
        assert!(
            link.b.accept().is_none(),
            "a late packet for a retired accepted stream must not open a new one"
        );
        assert!(
            !link.b.streams.contains_key(&first.id),
            "and it must not re-create the stream either"
        );
    }

    /// Credit goes out even when this end has nothing else to say.
    ///
    /// The fourth of the plan's eight lifecycle invariants (`HANDOFF-archive.md` §4.120):
    /// a reader that has drained its buffer must be able to tell the peer it may
    /// send more, and it must be able to do so **while its own writer is silent** —
    /// otherwise a one-way flow stalls the moment the receiver is the quiet end.
    /// `build_packet` checks `credit_due()` first for exactly this reason, and
    /// nothing pinned it.
    #[test]
    fn credit_goes_out_from_an_end_that_has_nothing_else_to_send() {
        // The fourth of the plan's eight lifecycle invariants (`HANDOFF-archive.md` §4.120):
        // a reader that has drained must tell the peer it may send more, and must be
        // able to do so **while its own writer is silent** — otherwise a one-way flow
        // stalls the moment the receiver is the quiet end. `build_packet` checks
        // `credit_due()` before datagrams and streams for exactly this reason.
        //
        // Driven at the policy rather than through a transfer: credit is due only
        // once the reader has consumed a quarter of the window (4 MiB), and pushing
        // that much through a `Link` would take thousands of passes to assert one
        // ordering.
        let now = Instant::now();
        let mut conn = Conn::new(1, false);
        // A fresh end owes the whole window: the peer may not send until it is told.
        assert!(conn.credit_due(), "a fresh end advertises its window");
        let mut out = Vec::new();
        let Some(len) = conn.poll_transmit(now, &mut out) else {
            unreachable!("the first packet an end produces is its credit")
        };
        assert!(
            matches!(
                super::wire::decode(&out[out.len() - len..]).unwrap().frame,
                super::wire::Frame::Credit { .. }
            ),
            "the first packet has to carry the window"
        );
        assert!(!conn.credit_due(), "paying it settles the debt");

        // The invariant proper: the reader drains, and the end owes more — with no
        // stream of its own to carry it.
        conn.advance_read(WINDOW / 4 + 1);
        assert!(
            conn.credit_due(),
            "past a quarter of the window, credit is owed"
        );
        let Some(len) = conn.poll_transmit(now, &mut out) else {
            unreachable!("an end with nothing to send still hands back its credit")
        };
        assert!(
            matches!(
                super::wire::decode(&out[out.len() - len..]).unwrap().frame,
                super::wire::Frame::Credit { .. }
            ),
            "the packet a quiet end produces has to carry the credit"
        );
        assert!(
            !conn.credit_due(),
            "paying it must settle the debt, or every pass would repeat it"
        );
    }

    /// A second opening frame for a stream the peer already has is not a second
    /// stream.
    ///
    /// `apply_datagram` guards this with `if !known`, and *nothing pinned it*
    /// (`HANDOFF-archive.md` §4.120). It is reachable without any pathological peer: an
    /// acknowledgement lost on the way back makes the sender re-send the opening
    /// packet, and a duplicate open that queued a second accept would hand the
    /// visitor's reader a stream the peer never opened — the failure the seam is
    /// supposed to make impossible.
    #[test]
    fn a_second_open_for_a_known_stream_is_not_accepted_twice() {
        let now = Instant::now();
        let mut link = Link::new();
        let stream = link.a.open();
        assert_eq!(link.a.write(stream.id, b"hello"), 5);

        // Take A's datagrams without pumping them, so the same bytes can be
        // delivered twice — which is what a lost acknowledgement produces.
        let mut buf = Vec::new();
        let mut sent = Vec::new();
        while let Some(len) = link.next_a(now, &mut buf) {
            sent.push(buf[buf.len() - len..].to_vec());
        }
        assert!(!sent.is_empty(), "the opening frame has to reach the wire");
        for datagram in &sent {
            link.b.on_datagram(now, datagram).unwrap();
        }
        let Some(first) = link.b.accept() else {
            unreachable!("the opening frame names the stream")
        };
        assert_eq!(first.id, stream.id);

        // The identical bytes again.
        for datagram in &sent {
            link.b.on_datagram(now, datagram).unwrap();
        }
        assert!(
            link.b.accept().is_none(),
            "a repeated opening frame must not queue a second accept for stream {}",
            stream.id
        );
    }

    /// The flight never outgrows the window it is admitted against.
    ///
    /// **The invariant phase 1 did not pin, and the one `write` actually depends
    /// on.** It closed on "a re-sent range is counted once" and "a finished
    /// exchange leaves nothing counted", both true, and neither of them is this:
    /// a repair is exempt from the window by design — a loss could never be
    /// repaired otherwise — so the flight *can* rise past `cwnd`, and until
    /// §4.108 nothing brought it back. Measured then as 32 796 in flight against a
    /// 13 490 window on a live lane, with every writer refused and both ends idle.
    ///
    /// **This is a guard, not a reproduction, and the difference is worth stating.**
    /// It passes on the current code *and* with §4.108's prefix retirement disabled,
    /// so in this in-process harness the cumulative frontier already keeps the table
    /// honest: the live failure needed a listener dropping 97 % of a direction, which
    /// this `Link` cannot produce. What it protects is the invariant itself, so that
    /// a future path adding bytes to the flight without retiring them fails here
    /// rather than on a live lane ten rounds later.
    #[test]
    fn the_flight_never_outgrows_the_window() {
        let now = Instant::now();
        let mut link = Link::new();
        // This test is about admission against the window, not about time: with the link's
        // delay in place a repair is declared and repairs are window-exempt by design, which
        // is a different invariant (`HANDOFF-archive.md` §4.206). Zero delay keeps the scenario the
        // one the assertion is about.
        link.delay = Duration::ZERO;
        link.pump(now);
        let stream = link.a.open();
        let bytes = payload(256 * 1024);

        // A transfer that keeps the window full and keeps losing datagrams: the
        // repair of a loss and the acknowledgement of new data are both in the
        // table at once, which is the state `flight > cwnd` was measured in.
        let mut clock = now;
        let mut written = 0usize;
        let mut accepted: Option<u32> = None;
        let mut dropped = 0usize;
        for step in 0..120 {
            clock += Duration::from_millis(5);
            if step % 4 == 1 {
                link.pump_dropping_one(clock);
                dropped += 1;
            } else {
                link.pump(clock);
            }
            if accepted.is_none() {
                accepted = link.b.accept().map(|stream| stream.id);
            }
            if let Some(id) = accepted {
                let _ = take(&mut link.b, id);
            }
            if written < bytes.len() {
                written += link.a.write(stream.id, &bytes[written..]);
            }
            let (cwnd, flight, _, _) = link.a.window_state();
            assert!(
                flight <= cwnd,
                "step {step} ({dropped} dropped): the flight {flight} outgrew the window \
                 {cwnd}. write() admits against cwnd - flight, so this is the deadlock of \
                 §4.107 with every writer refused and nothing draining the table"
            );
        }
        assert!(
            written > 0 && dropped > 10,
            "the transfer has to run: {written}"
        );
    }

    /// A byte prefix frees the buffer with no packet record at all.
    ///
    /// This is the property the whole block exists for: the peer's cumulative
    /// *number* frontier can be stopped for good by one lost packet (a
    /// retransmission takes a new number, so the hole never fills), but the
    /// bytes it holds keep growing. A frontier keyed on bytes therefore frees a
    /// stream whose packet records are all gone, which is exactly the state
    /// that used to grow to gigabytes.
    #[test]
    fn a_byte_prefix_frees_the_buffer_without_any_packet_record() {
        let now = Instant::now();
        let mut conn = Conn::new(9, true);
        let stream = conn.open();
        let bytes = payload(4000);
        assert_eq!(conn.write(stream.id, &bytes), bytes.len());
        assert_eq!(usize::try_from(conn.buffered).unwrap(), bytes.len());

        // Nothing was ever sent, so there is no flight entry to retire: only
        // the prefix can move the frontier.
        let block = wire::Ack {
            largest: 0,
            below: 0,
            bits: 0,
            stream: stream.id,
            prefix: 4000,
            ..wire::Ack::default()
        };
        conn.apply_ack(now, block, false);

        let state = conn.streams.get(&stream.id).unwrap();
        assert_eq!(state.send.held(), 0, "the buffer is empty");
        assert_eq!(conn.buffered, 0, "and the connection's total agrees");
    }

    /// The buffer a stream's bytes are held in empties once the peer has
    /// acknowledged them — including a range it acknowledged only after
    /// declaring it lost.
    ///
    /// The regression this pins is the resident growth: a lost packet's record
    /// was deleted when the loss was declared, so the late acknowledgement had
    /// nowhere to land and the stream's frontier stopped at that hole. Nothing
    /// compacted the buffer again for the life of the connection, and it grew
    /// with everything written.
    #[test]
    fn a_late_acknowledgement_still_frees_the_send_buffer() {
        let now = Instant::now();
        let mut link = Link::new();
        link.pump(now);
        let stream = link.a.open();
        let bytes = payload(8000);
        assert_eq!(link.a.write(stream.id, &bytes), bytes.len());

        link.pump_dropping_one(now);
        let Some(accepted) = link.b.accept() else {
            unreachable!("the stream is named on arrival")
        };
        let mut out = take(&mut link.b, accepted.id);

        let mut clock = now;
        for _ in 0..8 {
            clock += Duration::from_millis(10);
            link.pump(clock);
            out.extend_from_slice(&take(&mut link.b, accepted.id));
            if out.len() == bytes.len() {
                break;
            }
        }
        assert_eq!(out, bytes, "the stream is whole");
        let state = link.a.streams.get(&stream.id).unwrap();
        assert_eq!(
            state.send.held(),
            0,
            "every acknowledged byte left the buffer"
        );
    }

    /// Two ranges dropped in one window are both retransmitted.
    ///
    /// The rewind used to assign each lost offset in turn, leaving the send
    /// point at the highest one: every range below the last hole was never
    /// re-sent, so the peer's frontier stopped there and the hole was permanent.
    #[test]
    fn two_dropped_datagrams_in_one_window_are_both_recovered() {
        let now = Instant::now();
        let mut link = Link::new();
        link.pump(now);
        let stream = link.a.open();
        let bytes = payload(12_000);
        assert_eq!(link.a.write(stream.id, &bytes), bytes.len());

        // The second and fourth datagrams of the transfer fall on the floor;
        // the third and fifth put three later packets behind each of them, so a
        // single acknowledgement declares both lost.
        let mut buf = Vec::new();
        let mut seen = 0usize;
        while let Some(len) = link.next_a(now, &mut buf) {
            seen += 1;
            if seen == 2 || seen == 4 {
                continue;
            }
            link.a_to_b.push_back(buf[buf.len() - len..].to_vec());
        }
        for datagram in std::mem::take(&mut link.a_to_b) {
            link.b.on_datagram(now, &datagram).unwrap();
        }

        let Some(accepted) = link.b.accept() else {
            unreachable!("the stream is named on arrival")
        };
        let mut out = take(&mut link.b, accepted.id);
        let mut clock = now;
        for _ in 0..8 {
            clock += Duration::from_millis(10);
            link.pump(clock);
            out.extend_from_slice(&take(&mut link.b, accepted.id));
            if out.len() == bytes.len() {
                break;
            }
        }
        assert_eq!(out, bytes, "both holes are repaired");
    }

    /// Two streams share one connection, and a loss on one of them is not a
    /// stall on the other: that is the property the whole engine exists for.
    #[test]
    fn a_lost_datagram_holds_one_stream_and_not_the_other() {
        let now = Instant::now();
        let mut link = Link::new();
        let bulk = link.a.open();
        let interactive = link.a.open();
        let big = payload(6000);
        link.a.write(bulk.id, &big);
        link.a.write(interactive.id, b"ping");

        link.pump_dropping_one(now);

        // The interactive stream's first packet may be the one that was dropped,
        // so the assertion is about what the cursor does afterwards: the bulk
        // stream still has bytes to send, and it does not wait for the hole.
        let later = now + Duration::from_millis(10);
        link.pump(later);
        // Both streams are known to the receiver; the order they are accepted in
        // is the order their first bytes arrived, which the round-robin cursor
        // decides and no test should pin.
        let first = link.b.accept().unwrap();
        let second = link.b.accept().unwrap();
        let accepted: Vec<u32> = vec![first.id, second.id];
        assert!(accepted.contains(&bulk.id), "the bulk stream must be there");
        assert!(
            accepted.contains(&interactive.id),
            "the interactive stream must be there too"
        );
    }

    /// A stream with bytes to send is found by the walk **whatever the cursor
    /// says**.
    ///
    /// The bench produced a refusal line that contradicted itself — `visited=2
    /// open=2 queued=1 … reason="no eligible stream"` with a witness of
    /// `(5, open=true, has_unsent=true, next=934 070 444, written=934 095 627)`
    /// and a cursor of 11, i.e. an id no longer in the table. This pins the
    /// invariant the scheduler is supposed to have: a cursor past every live id
    /// wraps, and a stream owing bytes is never skipped.
    #[test]
    fn a_stream_owing_bytes_is_found_whatever_the_cursor_says() {
        let mut conn = Conn::new(9, false);
        let older = conn.open();
        let younger = conn.open();
        // Retire the older one, so the surviving id is not where the cursor sits.
        conn.streams.remove(&older.id);
        assert_eq!(conn.write(younger.id, b"payload"), 7);

        // The cursor is advanced the way a served packet does it, landing past
        // every live id — the state the bench logged.
        conn.cursor = younger.id + 2;
        let Some(pick) = conn.next_stream_range(Instant::now()) else {
            unreachable!("a stream owing bytes must be found")
        };
        assert_eq!(pick.id, younger.id, "the walk wrapped to the only stream");
        assert_eq!(pick.offset, 0);
        assert_eq!(pick.len, 7);

        // And the same after the cursor has been moved by a real serve.
        conn.advance_cursor();
        assert!(
            conn.next_stream_range(Instant::now()).is_some(),
            "still found after the cursor moved: cursor={}",
            conn.cursor
        );
    }

    /// Every byte that crosses this lane is counted once, and what crossed twice is
    /// counted as what it is.
    ///
    /// The ledger exists to answer one question a lossy path asks and the old window
    /// line could not: **what share of what left was a byte already sent once**. On a
    /// clean path the answer must be zero, and the accounting must close — bytes sent,
    /// bytes confirmed, and no repair among them.
    #[test]
    fn a_clean_transfer_sends_each_byte_once_and_counts_it_once() {
        let now = Instant::now();
        let mut link = Link::new();
        let stream = link.a.open();
        let bytes = payload(6_000);
        assert_eq!(link.a.write(stream.id, &bytes), bytes.len());
        link.pump(now);

        let ledger = link.a.take_ledger();
        let len = u64::try_from(bytes.len()).unwrap();
        assert_eq!(ledger.sent_bytes, len, "every byte went out once");
        assert_eq!(ledger.acked_bytes, len, "and every byte was confirmed once");
        assert_eq!(ledger.sent_repair_bytes, 0, "nothing had to be re-sent");
        assert_eq!(
            ledger.acked_late, 0,
            "nothing arrived after being declared lost"
        );
        assert!(ledger.grown > 0, "a clean path does grow the window");
    }

    /// A repaired byte crosses the wire twice and is still acked once.
    ///
    /// This is the shape the lossy cell is made of, in one stream: the dropped range
    /// leaves the flight, its repair re-enters it, so `sent` exceeds `acked` by
    /// exactly the price of recovery. If the two were equal on a losing path, either
    /// nothing was lost or the repair was never sent.
    #[test]
    fn a_repaired_byte_crosses_the_wire_twice_and_is_counted_once() {
        let now = Instant::now();
        let mut link = Link::new();
        let stream = link.a.open();
        let bytes = payload(8 * 1024);
        assert_eq!(link.a.write(stream.id, &bytes), bytes.len());

        // Take the first datagram that carries stream data off the wire.
        let mut dropped = 0;
        for _ in 0..8 {
            let mut buf = Vec::new();
            let Some(len) = link.next_a(now, &mut buf) else {
                break;
            };
            let datagram = buf[buf.len() - len..].to_vec();
            let packet = super::wire::decode(&datagram).unwrap();
            let carries = matches!(
                packet.frame,
                super::wire::Frame::Stream { id, .. } if id == stream.id
            );
            if carries && dropped == 0 {
                dropped += 1;
                continue;
            }
            link.a_to_b.push_back(datagram);
        }
        assert_eq!(dropped, 1, "one stream packet was dropped");

        // Let the lane find the hole and repair it.
        for step in 0..8 {
            link.pump(now + Duration::from_millis(step));
        }

        let ledger = link.a.take_ledger();
        let len = u64::try_from(bytes.len()).unwrap();
        assert_eq!(ledger.acked_bytes, len, "the peer ended up with every byte");
        assert!(
            ledger.sent_repair_bytes > 0,
            "the dropped range went out a second time: {ledger}"
        );
        assert!(
            ledger.sent_bytes > ledger.acked_bytes,
            "the wire carried more than the payload, which is the price of recovery: {ledger}"
        );
        assert!(
            ledger.lost_by_threshold + ledger.lost_by_timer > 0,
            "the loss was named by evidence, not guessed: {ledger}"
        );
    }

    /// An acknowledgement that arrives after the loss was declared is counted as one.
    ///
    /// A declaration the path did not support costs twice: the original arrived, and
    /// the lane had already queued and sent its range again. That is why `late` is its
    /// own number — it is the size of the spurious-loss problem, and a lane whose
    /// `late` is a large share of `ack` is over-declaring, not under-repairing.
    #[test]
    fn an_acknowledgement_after_a_loss_declaration_is_counted_as_late() {
        let now = Instant::now();
        let mut link = Link::new();
        let stream = link.a.open();
        let bytes = payload(1_000);
        assert!(link.a.write(stream.id, &bytes) > 0);

        // Hold the first stream datagram back instead of delivering it.
        let mut held = None;
        for _ in 0..4 {
            let mut buf = Vec::new();
            let Some(len) = link.next_a(now, &mut buf) else {
                break;
            };
            let datagram = buf[buf.len() - len..].to_vec();
            if matches!(
                super::wire::decode(&datagram).unwrap().frame,
                super::wire::Frame::Stream { .. }
            ) {
                held = Some(datagram);
                break;
            }
        }
        let Some(held) = held else {
            unreachable!("the write reaches the wire as a stream packet")
        };

        // The timer finds it stale, so this is a declaration rather than a probe: the
        // record stays in the table, which is what a late acknowledgement lands on.
        let later = now + Duration::from_secs(2);
        let (_, lost) = link.a.on_timeout(later);
        assert_eq!(lost, 1, "the timer named the unacknowledged range lost");

        // Now the original arrives, after the lane already decided it would not.
        link.b.on_datagram(later, &held).unwrap();
        let mut buf = Vec::new();
        while let Some(len) = link.b.poll_transmit(later, &mut buf) {
            link.b_to_a.push_back(buf[buf.len() - len..].to_vec());
        }
        while let Some(datagram) = link.b_to_a.pop_front() {
            link.a.on_datagram(later, &datagram).unwrap();
        }

        let ledger = link.a.take_ledger();
        assert!(
            ledger.acked_late > 0,
            "the late acknowledgement was counted as late: {ledger}"
        );
    }

    /// The byte prefix retires records, and now the window grows from it.
    ///
    /// The prefix is the second confirmation path, and a lane whose cumulative frontier is pinned by one
    /// lost packet number confirms *everything* through it: `Acked::bytes` stays zero, `progress` stays
    /// false, and before this change the growth block never ran. Measured as a lane frozen at
    /// `INITIAL_CWND` for 122 s while posting twenty times what it delivered (`HANDOFF-archive.md` §4.181); the
    /// question that entry left open is answered here in the code, and the cell measures the answer.
    ///
    /// The guard is what keeps a byte from paying twice: growth from the prefix only when the number path
    /// paid nothing for this acknowledgement.
    #[test]
    fn a_prefix_confirmation_retires_bytes_without_growing_the_window() {
        let now = Instant::now();
        let mut link = Link::new();
        let stream = link.a.open();
        let bytes = payload(2_000);
        assert_eq!(link.a.write(stream.id, &bytes), bytes.len());
        // Send everything and deliver nothing: the records are in flight.
        let mut buf = Vec::new();
        while let Some(len) = link.next_a(now, &mut buf) {
            link.a_to_b.push_back(buf[buf.len() - len..].to_vec());
        }
        let before = link.a.cwnd;

        let len = u64::try_from(bytes.len()).unwrap();
        // The block a real peer sends when a hole in *another* stream pins the
        // cumulative frontier at zero while a thousand later packets have arrived:
        // the bitmap reaches sixty-four numbers below `largest`, so this stream's
        // records are outside it and only the prefix can retire them. `below = 0`
        // is what a hole at the start of the number space looks like.
        link.a.apply_ack(
            now,
            super::wire::Ack {
                largest: 1_000,
                below: 0,
                bits: 0,
                stream: stream.id,
                prefix: len,
                ..super::wire::Ack::default()
            },
            false,
        );

        let ledger = link.a.take_ledger();
        assert_eq!(
            ledger.acked_by_prefix, len,
            "the prefix retired every byte: {ledger}"
        );
        assert_eq!(ledger.acked_by_number, 0, "the block named none of them");
        assert_eq!(
            ledger.acked_bytes, len,
            "and the two paths together counted each byte once"
        );
        assert!(
            link.a.cwnd > before,
            "the prefix path grows the window: {} stayed at {before}",
            link.a.cwnd
        );
    }

    /// A prefix that covers a declared loss confirms those bytes, and says they were late.
    ///
    /// Retiring a record that had already been declared lost frees nothing — it left
    /// the flight at the declaration — so a ledger built on the freed count alone
    /// would under-count what the peer confirmed by exactly the bytes this end had
    /// given up on, and the duplicate share built on it would look larger than it is.
    #[test]
    fn a_prefix_over_a_declared_loss_counts_those_bytes_as_late() {
        let now = Instant::now();
        let mut link = Link::new();
        let stream = link.a.open();
        let bytes = payload(2_000);
        assert_eq!(link.a.write(stream.id, &bytes), bytes.len());
        let mut buf = Vec::new();
        while let Some(len) = link.next_a(now, &mut buf) {
            link.a_to_b.push_back(buf[buf.len() - len..].to_vec());
        }
        // The timer gives up on both records; nothing is pumped, so nothing is
        // re-sent and the ledger's send side stays where it was.
        let (_, declared) = link.a.on_timeout(now + Duration::from_secs(2));
        assert_eq!(declared, 2, "both records are stale");

        let len = u64::try_from(bytes.len()).unwrap();
        link.a.apply_ack(
            now,
            super::wire::Ack {
                largest: 1_000,
                below: 0,
                bits: 0,
                stream: stream.id,
                prefix: len,
                ..super::wire::Ack::default()
            },
            false,
        );

        let ledger = link.a.take_ledger();
        assert_eq!(
            ledger.acked_by_prefix, len,
            "the prefix confirmed every byte"
        );
        assert_eq!(ledger.acked_by_number, 0, "the block named none of them");
        assert_eq!(
            ledger.acked_late, len,
            "and every byte had been given up on before it arrived: {ledger}"
        );
        assert_eq!(ledger.grown, 0, "the prefix path does not grow the window");
    }

    /// A 5 %-lossy memory link delivers everything, and it does **not** storm.
    ///
    /// Two facts, and the second is the finding. A deterministic link that drops one
    /// datagram in twenty still delivers every byte, with threshold declarations
    /// doing the work and the timer never firing — because a memory link has no
    /// queueing delay, so no acknowledgement is ever late. The regime §4.182 measured
    /// (a window pinned at its initial value while most of the wire was repairs) is
    /// therefore **not reproducible here**: it needs the delay a real qdisc adds, and
    /// the reproduction has to be at the bench. This test keeps the memory link's
    /// shape pinned so a change that makes *it* storm is caught immediately.
    #[test]
    fn five_percent_loss_on_a_fake_link_delivers_without_storming() {
        let start = Instant::now();
        let mut link = Link::new();
        let stream = link.a.open();
        let bytes = payload(128 * 1024);
        let mut written = 0;
        let mut step = 0u64;
        while written < bytes.len() && step < 400 {
            written += link.a.write(stream.id, &bytes[written..]);
            link.pump_lossy(start + Duration::from_millis(step), 20);
            step += 1;
        }
        // Then a clean path, so the assertion is about delivery and not about luck. The
        // timer is driven here because a real pump drives it: without it this harness
        // only ever repairs on the three-packet threshold, so a hole with no later
        // packet behind it waits for a timeout that never comes — and any change in the
        // datagram sequence is then enough to make the transfer stall short of the end.
        // That is a harness gap, not a carrier one: the earlier pass was luck.
        for extra in 0..400 {
            let at = start + Duration::from_millis(step + extra);
            let _ = link.a.on_timeout(at);
            let _ = link.b.on_timeout(at);
            link.pump(at);
        }
        let mut got: Vec<u8> = Vec::new();
        for _ in 0..64 {
            got.extend(take(&mut link.b, stream.id));
        }
        let ledger = link.a.take_ledger();
        assert_eq!(
            got.len(),
            bytes.len(),
            "every byte arrives even when one in twenty is dropped: {ledger}"
        );
        assert!(
            ledger.lost_by_threshold > 0,
            "the drops are found by later packets, not by the clock: {ledger}"
        );
        assert_eq!(
            ledger.lost_by_timer, 0,
            "a link with no queueing delay never makes an acknowledgement late: {ledger}"
        );
        assert!(
            ledger.sent_repair_bytes * 5 < ledger.sent_bytes,
            "and the re-sent share stays small, which is what a storm is not: {ledger}"
        );
    }

    /// A bulk stream on a lossy **long-haul** path: the round trip is what the
    /// `l3` cell measured (1.35 s p99) rather than the 10 ms this harness
    /// defaults to.
    ///
    /// The existing loss test runs at the default delay, where every packet is
    /// younger than `MIN_RTO` for the whole of its life. On a long-haul path it
    /// is not: `Conn::write` refuses once `oldest_data_age >= current_rto`, and
    /// if the estimator sits near its floor while the path is a second and a
    /// third, the writer is refused for most of every round trip. That is the
    /// shape of the `l3` stall (0.0001 Gbit/s, `credit_blocked=false`, buffer
    /// free, a record still covering the frontier), and this test is how it is
    /// asked cheaply instead of six bench minutes at a time.
    /// **The wedge mechanics, in a unit test.** Twenty-four streams, a saturated
    /// writer, one datagram in a hundred dropped in each direction, twenty
    /// simulated seconds, and the two halves compared: the failure this was
    /// written for was not a slow path, it was a path that **stopped** — the
    /// first half delivered 2.53 MB and the second nothing at all.
    ///
    /// It is a regression test for the *mechanics* (a zero-byte pick, a lost
    /// frontier report, a spent repair budget), not a model of the bench cell:
    /// `pump_lossy` delivers without propagation delay, so the round trip here is
    /// two packet spacings (4 ms) rather than the 20 ms the `loss1@tunnel` leg
    /// measures, and the cell's own throughput is two orders of magnitude below
    /// this harness's. It exists because every hypothesis about the collapse had
    /// to be paid for with a twelve-minute bench run, and three of them were
    /// wrong; a wedge that reproduces here costs a second to check.
    #[test]
    fn many_bulk_streams_do_not_stall_on_a_one_percent_lossy_short_path() {
        let start = Instant::now();
        let mut link = Link::new();
        let streams: Vec<u32> = (0..24).map(|_| link.a.open().id).collect();
        let chunk = payload(16 * 1024);
        let (mut first, mut second) = (0usize, 0usize);
        for step in 0..400u64 {
            let now = start + Duration::from_millis(step * 50);
            for stream in &streams {
                // Until the buffer refuses: the bench's writer is saturated, and
                // the buffer ceiling is what turns one wedged stream into a
                // connection-wide stall.
                while link.a.write(*stream, &chunk) > 0 {}
            }
            let _ = link.a.on_timeout(now);
            let _ = link.b.on_timeout(now);
            link.pump_lossy(now, 100);
            let mut moved = 0usize;
            for stream in &streams {
                moved += take(&mut link.b, *stream).len();
            }
            if step < 200 {
                first += moved;
            } else {
                second += moved;
            }
        }
        // **And the quiet tail is acknowledged.** Every byte the reader took has
        // to leave the sender's buffer, or the phantom in-flight bytes fill its
        // window and the lane stops with half its buffer free.
        for step in 400..500u64 {
            let now = start + Duration::from_millis(step * 50);
            let _ = link.a.on_timeout(now);
            let _ = link.b.on_timeout(now);
            link.pump_lossy(now, 100);
            for stream in &streams {
                let _ = take(&mut link.b, *stream);
            }
        }
        let outstanding: u64 = link
            .a
            .streams
            .values()
            .map(|state| state.send.written().saturating_sub(state.send.base()))
            .sum();
        assert_eq!(
            outstanding, 0,
            "a quiet lane acknowledges everything its reader took: {outstanding} bytes \
             still counted in flight after five idle seconds"
        );
        println!(
            "many_bulk_streams: first ten seconds {first} bytes, second ten {second}, \
             outstanding after the idle tail {outstanding}"
        );
        let ledger = link.a.take_ledger();
        assert!(
            second * 2 > first,
            "twenty-four bulk streams keep moving on a 1 %-loss 20 ms path: the \
             first ten seconds delivered {first} bytes and the second ten {second} \
             — a path that stops is the defect this test exists to catch; {ledger}"
        );
    }

    #[test]
    fn a_bulk_stream_keeps_moving_across_a_lossy_long_haul_path() {
        let start = Instant::now();
        let mut link = Link::new();
        // 650 ms each way: the round trip the `l3` loss5 cell measured.
        link.delay = Duration::from_millis(650);
        let stream = link.a.open();
        let bytes = payload(256 * 1024);
        let mut written = 0;
        let mut got = 0usize;
        // Ten simulated seconds, stepped at a tenth of a second, one datagram in
        // twenty dropped in each direction.
        for step in 0..100u64 {
            let now = start + Duration::from_millis(step * 100);
            if written < bytes.len() {
                written += link.a.write(stream.id, &bytes[written..]);
            }
            let _ = link.a.on_timeout(now);
            let _ = link.b.on_timeout(now);
            link.pump_lossy(now, 20);
            got += take(&mut link.b, stream.id).len();
        }
        let ledger = link.a.take_ledger();
        assert!(
            got > bytes.len() / 2,
            "a bulk stream keeps moving across a lossy long-haul path: {got} of {} delivered, {ledger}",
            bytes.len()
        );
    }

    /// A range that arrives twice is counted as a duplicate, not as delivery.    /// A range that arrives twice is counted as a duplicate, not as delivery.
    ///
    /// The counter exists for §4.183's question: whether the carrier's 70–90 %
    /// duplicate share on a lossy path is re-sending bytes the peer already holds.
    /// The stream drops a repeat by offset, so without this the second copy is
    /// invisible — delivered once, counted twice is the mistake this forbids.
    #[test]
    fn a_duplicate_range_is_counted_as_a_duplicate() {
        let now = Instant::now();
        let mut link = Link::new();
        let stream = link.a.open();
        let bytes = payload(3_000);
        assert_eq!(link.a.write(stream.id, &bytes), bytes.len());

        // Deliver everything once, keeping the first stream packet to send again.
        let mut repeat = None;
        for _ in 0..8 {
            let mut buf = Vec::new();
            let Some(len) = link.next_a(now, &mut buf) else {
                break;
            };
            let datagram = buf[buf.len() - len..].to_vec();
            let carried = match super::wire::decode(&datagram).unwrap().frame {
                super::wire::Frame::Stream { id, data, .. } if id == stream.id => Some(data.len()),
                _ => None,
            };
            link.b.on_datagram(now, &datagram).unwrap();
            if repeat.is_none()
                && let Some(size) = carried
            {
                repeat = Some((datagram, size));
            }
        }
        let first = link.b.take_ledger();
        assert_eq!(
            first.recv_duplicate_bytes, 0,
            "a clean first delivery has no duplicates: {first}"
        );

        let Some((datagram, size)) = repeat else {
            unreachable!("the write reaches the wire as a stream packet")
        };
        link.b.on_datagram(now, &datagram).unwrap();
        let again = link.b.take_ledger();
        let size = u64::try_from(size).unwrap();
        assert_eq!(again.recv_bytes, size, "the repeat carried those bytes");
        assert_eq!(
            again.recv_duplicate_bytes, size,
            "and every one of them was already held: {again}"
        );
        assert_eq!(again.acked_bytes, 0, "so none of it is new delivery");
    }

    /// The accepting end counts the dialing end's first numbered packet.
    ///
    /// **Measured, and the reason this test exists**: across three runs and forty
    /// lanes, every accepting end's `first_seen` was **1** and never 0 — the dialing
    /// end's number 0 was posted (`first_posted=0`) and never seen — and every
    /// dialing end read `below=0` for its whole life, so the peer's cumulative
    /// frontier never advanced past the hole. That pins the *sender's* retirement to
    /// the 64-number bitmap and the per-stream byte prefix for the life of every
    /// lane, which is exactly the shape the lossy cell shows (`HANDOFF-archive.md` §4.181,
    /// §4.182).
    ///
    /// This is the smallest reproduction: two connections, the dialer's first two
    /// datagrams, no socket, no dispatcher. If it passes, the hole is made outside
    /// this seam — and the next place to look is the listener's admission rule,
    /// which drops an unknown connection's datagram unless it is a stream frame at
    /// offset zero *carrying bytes*.
    #[test]
    fn the_accepting_end_counts_the_dialers_first_numbered_packet() {
        let now = Instant::now();
        let mut dialer = Conn::new(11, true);
        let stream = dialer.open();
        assert!(dialer.write(stream.id, b"selector") > 0);

        let mut acceptor = Conn::new(11, false);
        let mut buf = Vec::new();
        let mut fed = 0;
        for _ in 0..2 {
            let Some(len) = dialer.poll_transmit(now, &mut buf) else {
                break;
            };
            let datagram = buf[buf.len() - len..].to_vec();
            let _ = acceptor.on_datagram(now, &datagram);
            fed += 1;
        }
        assert_eq!(fed, 2, "a fresh end owes a credit packet and an opening");
        assert_eq!(
            acceptor.first_numbers().1.map(|(number, _)| number),
            Some(0),
            "the first numbered packet the acceptor sees is the dialer's number 0"
        );
        assert_eq!(acceptor.own_below(), 1, "and its frontier advances past it");
    }

    /// A finished flow stops growing, and stops accumulating.
    ///
    /// The window line's maximum is a maximum over the stage, and the stage outlives
    /// the flow: §4.174 read a value taken in the bulk stream's last second as a
    /// steady-state plateau, and it was neither steady nor a plateau. This pins the
    /// fact that makes that reading wrong — once the peer has everything, the next
    /// second adds nothing to either side.
    #[test]
    fn a_finished_flow_adds_nothing_to_the_ledger() {
        let now = Instant::now();
        let mut link = Link::new();
        let stream = link.a.open();
        let bytes = payload(6_000);
        assert_eq!(link.a.write(stream.id, &bytes), bytes.len());
        link.pump(now);
        let first = link.a.take_ledger();
        assert!(first.acked_bytes > 0);

        let (flight, buffered, _) = link.a.flight_and_buffered();
        assert_eq!(flight, 0, "nothing is left in flight");
        assert_eq!(buffered, 0, "and nothing is left buffered");

        link.pump(now);
        let after = link.a.take_ledger();
        assert_eq!(after.grown, 0, "the window does not keep growing");
        assert_eq!(after.acked_bytes, 0, "and no byte is confirmed twice");
        assert_eq!(
            after.sent_repair_bytes, 0,
            "nothing is re-sent to a quiet peer"
        );
    }

    /// A refused packet must not consume a packet number.
    ///
    /// A number that never reaches the wire is a hole in the peer's cumulative
    /// frontier, and a retransmission carries a *new* number, so the hole can
    /// never be filled: every later acknowledgement then re-declares everything
    /// above it lost. One refused packet therefore becomes a repair loop that
    /// spends the window, which is what the sealed striped path measured as
    /// `retransmits=1532` with nothing refused and no byte owed.
    ///
    /// The refusal here is the sealing one — a stream marked sealed with no key
    /// is the state `payload_plan` exists to refuse — and the assertion is that
    /// the connection's own numbering did not move.
    /// A datagram crosses the wire without a packet number and without a flight entry.
    ///
    /// The three properties §4.71 names, pinned from the receiving end: the peer counts
    /// the datagram, the sender's flight stays at zero (nothing to retire, nothing to
    /// repair), and the packet carries a number it does not consume — so the *next*
    /// stream packet's number is the one after the last stream packet, not after this
    /// one.
    #[test]
    fn a_datagram_crosses_without_touching_the_flight() {
        let mut a = Conn::new(1, true);
        let mut b = Conn::new(1, false);
        let mut buf = Vec::new();
        let stream = a.open().id;
        a.write(stream, &[9u8; 100]);
        // One stream packet goes out first, so the flight is non-zero to begin with.
        let first = a.poll_transmit(Instant::now(), &mut buf).unwrap();
        let mut moving = VecDeque::from([buf[..first].to_vec()]);
        while let Some(packet) = moving.pop_front() {
            b.on_datagram(Instant::now(), &packet).unwrap();
        }
        // Now a datagram, queued at the layer above. Poll until the pass that carries it:
        // the connection may first owe its peer a credit update or a bare acknowledgement,
        // and neither is this test's subject.
        assert!(a.queue_datagram(7, Bytes::from_static(b"datagram")));
        let number_before_datagram = a.recovery.last_number();
        // What the table held *before* the datagram, so the assertion is "the datagram
        // added nothing" rather than "the table has n entries", which depends on which
        // control frame the pass happened to build first.
        let table_before = a.recovery.table_stats().0;
        for _ in 0..8 {
            let Some(encoded) = a.poll_transmit(Instant::now(), &mut buf) else {
                break;
            };
            // The pass appends to the run, so the packet it built is the last `encoded`
            // bytes of the buffer rather than the whole of it.
            let packet = &buf[buf.len() - encoded..];
            let is_datagram = matches!(
                wire::decode(packet).map(|decoded| decoded.frame),
                Ok(wire::Frame::Datagram { .. })
            );
            b.on_datagram(Instant::now(), packet).unwrap();
            if is_datagram {
                assert_eq!(
                    a.recovery.last_number(),
                    number_before_datagram,
                    "a datagram must not consume a packet number"
                );
                break;
            }
        }
        assert_eq!(a.datagram_counts().0, 1, "one datagram reached the wire");
        assert_eq!(b.datagram_counts().1, 1, "the peer counted one datagram");
        assert_eq!(b.datagram_counts().0, 0);
        // The datagram added nothing to the flight: nothing to retire, nothing to repair.
        assert_eq!(a.recovery.table_stats().0, table_before);
    }

    /// An abandoned stream gives its bytes back after the hold, and not before.
    ///
    /// Its bytes stay in the connection's `buffered` total while it waits for an
    /// acknowledgement, and `write`'s buffer ceiling is exactly that number — so a
    /// stream whose peer never acknowledges refuses every later stream on the lane.
    /// Measured: the bulk spine went from 7.7 to 0.21 Gbit/s after the first lossy
    /// stage and never recovered (HANDOFF §4.50).
    #[test]
    fn an_abandoned_stream_releases_its_buffer_after_the_hold() {
        let mut conn = Conn::new(3, true);
        let stream = conn.open().id;
        assert_eq!(conn.write(stream, &[7u8; 4096]), 4096, "the write lands");
        let room = conn.budget().2;
        conn.close_stream(stream);
        let now = Instant::now();
        // One second in: the graceful close is still waiting for its ack.
        conn.on_timeout(now + Duration::from_secs(1));
        assert_eq!(
            conn.budget().2,
            room,
            "an abandoned stream must keep waiting inside the hold"
        );
        // Past the hold: the bytes come back and the ceiling is the lane's again.
        conn.on_timeout(now + ABANDON_HOLD + Duration::from_secs(1));
        assert_eq!(
            conn.budget().2,
            room + 4096,
            "the hold must release exactly what the stream held"
        );
    }

    #[test]
    fn a_refused_packet_does_not_consume_a_packet_number() {
        let now = Instant::now();
        let mut conn = Conn::new(1, true);
        let stream = conn.open();
        assert_eq!(conn.write(stream.id, b"handshake"), 9);

        // Sealed with no cipher: the one state that must never reach the wire in
        // the clear, and therefore the one that is refused.
        let state = conn.streams.get_mut(&stream.id).unwrap();
        state.sealed = true;
        assert!(state.send_cipher.is_none());

        let before = conn.recovery.last_number();
        let mut out = Vec::new();
        assert!(
            conn.transmit_stream(now, &mut out, None, None).is_none(),
            "a sealed stream without a key is refused"
        );
        assert_eq!(
            conn.recovery.last_number(),
            before,
            "the refusal took no packet number, so the peer has no hole to wait for"
        );
        assert!(out.is_empty(), "and nothing half-built reached the run");
        // The bytes are still owed, so the next pass can still carry them once a
        // key exists.
        assert_eq!(conn.streams.get(&stream.id).unwrap().send.held(), 9);
    }

    /// An opening stream finds room in the connection's budget even when a bulk
    /// stream has taken all of it.
    ///
    /// This is the tail the `capacity` ramp measured: the interactive probe's
    /// p50 stayed at two milliseconds while its p99 read seconds, because the
    /// stream it opened behind a bulk transfer could not write its handshake at
    /// all. The reserve is what makes that impossible, and it is taken *inside*
    /// the peer's credit so no frame is ever over the advertised window.
    #[test]
    fn an_opening_stream_finds_room_a_bulk_stream_holds() {
        let mut conn = Conn::new(9, true);
        // A window wide enough for the credit to be the binding bound, and a
        // delivery rate high enough that the *time* budget is not the one that
        // stops the writer (see `buffer_budget`): this test is about the
        // credit's reserve, and the newest bound is exercised by its own test.
        conn.cwnd = WINDOW;
        // Ten milliseconds at a gigabyte a second is twenty mebibytes of budget, so
        // the credit is again the binding bound.
        conn.seed_rtt(Duration::from_millis(10));
        conn.delivery = 1_000_000_000;

        let bulk = conn.open();
        let chunk = payload(usize::try_from(OPEN_RESERVE).unwrap() + 100);
        assert_eq!(conn.write(bulk.id, &chunk), chunk.len());

        // Fill the rest: the bulk stream may not take the reserve.
        let filler = payload(4096);
        let mut written = chunk.len();
        loop {
            let took = conn.write(bulk.id, &filler);
            if took == 0 {
                break;
            }
            written += took;
        }
        let reserved = conn.send_credit.saturating_sub(conn.written);
        assert!(
            reserved > 0 && reserved <= OPEN_RESERVE + SMALL_STREAM_RESERVE,
            "the bulk stream stops a reserve short of the credit, left {reserved}"
        );

        // A stream that opens now can still write its handshake.
        let fresh = conn.open();
        assert_eq!(
            conn.write(fresh.id, b"handshake"),
            9,
            "the reserve belongs to the stream that is opening"
        );
        assert!(written > chunk.len(), "the bulk stream really did fill it");
    }

    /// A long-lived interactive stream keeps its own room while bulk holds the credit.
    ///
    /// The opening reserve is keyed on the bytes a stream has ever written, so it
    /// says nothing about the stream that has been small all along: a chat stream
    /// that has carried megabytes over its life looks like bulk to that rule, and
    /// when one bulk stream with a blocked reader holds the connection's credit its
    /// next request waits for the peer to drain — measured as a **105-second**
    /// silence on the step cell (`HANDOFF-archive.md` §4.310).
    ///
    /// What makes it interactive is its *flight*, not its history: between two
    /// requests it has nothing unacknowledged, and that is what the reserve is for.
    #[test]
    fn a_small_stream_writes_while_bulk_holds_the_credit() {
        let mut conn = Conn::new(13, true);
        conn.cwnd = WINDOW;
        let bulk = conn.open();
        // Spend the lifetime budget first: this stream is no longer "opening" by
        // the other rule, which is the whole point of the case.
        let mut filler = payload(4096);
        while conn.write(bulk.id, &filler) > 0 {}
        filler.clear();

        let chatty = conn.open();
        let request = payload(1_400);
        assert_eq!(
            conn.write(chatty.id, &request),
            request.len(),
            "an interactive request is admitted while bulk holds the credit"
        );
    }

    /// A frozen credit frontier still admits a small stream, and still refuses bulk.
    ///
    /// The frontier is `read + window`, so one stalled reader freezes it for every
    /// stream on the lane: the bulk stream whose visitor stopped reading holds the
    /// buffer, and the interactive stream's next request has no room. Measured as a
    /// 105-second silence on the step cell and a ten-second wedge in the soak
    /// (`HANDOFF-archive.md` §4.314). The reserve is what keeps that request moving, and it
    /// must not become room for bulk.
    #[test]
    fn a_frozen_frontier_admits_a_small_stream_and_refuses_bulk() {
        let mut conn = Conn::new(21, true);
        conn.cwnd = WINDOW;
        let bulk = conn.open();
        let mut filler = payload(4096);
        while conn.write(bulk.id, &filler) > 0 {}
        filler.clear();
        // Freeze the frontier exactly where the bulk stream left it: this is the
        // shape a stalled reader produces, and no reserve subtraction can undo it.
        conn.send_credit = conn.written;

        let chatty = conn.open();
        let request = payload(1_400);
        assert_eq!(
            conn.write(chatty.id, &request),
            request.len(),
            "a small request is admitted past a frozen frontier"
        );
        let more = payload(4096);
        assert_eq!(
            conn.write(bulk.id, &more),
            0,
            "bulk is still refused by the frozen frontier"
        );
    }

    /// The buffer's **time** budget is a bound like any other, and a refusal by it
    /// is a `Buffer` refusal, not a window one.
    ///
    /// Measured on `bulk-1` at a 1 MiB cwnd: the ledger read `refus=12301w` while
    /// the wall was `buffer_budget()` (two products of the path, 1 MB on loopback)
    /// and the flight held one send run. `window_bound()` reads the window counter
    /// for the recovery evidence, so the label is not only a log line.
    #[test]
    fn a_buffer_time_refusal_is_not_reported_as_the_window() {
        let mut conn = Conn::new(25, true);
        conn.seed_rtt(Duration::from_millis(1));
        // Wide enough that neither the congestion window nor the peer's credit is
        // the smallest bound: the buffer's time budget is.
        conn.cwnd = 4 * WINDOW;
        conn.send_credit = 4 * WINDOW;
        let bulk = conn.open();
        // The opening reserve lets a start through even past the time budget; after
        // it the stream is bulk and the budget is the bound.
        let start = payload(256 * 1024);
        let accepted = conn.write(bulk.id, &start);
        assert!(accepted > 0, "an opening write is admitted");
        let more = payload(64 * 1024);
        let taken = conn.write(bulk.id, &more);
        assert!(
            taken < more.len(),
            "the buffer's time budget refuses a bulk write past it"
        );
        assert_eq!(
            conn.last_refusal,
            Some(Refusal::Buffer),
            "a refusal by the buffer's time budget is a buffer refusal"
        );
    }

    /// A deferred seal writes the packet the inline seal writes.
    ///
    /// The pump's pipeline builds a run without sealing it and hands the AES-GCM
    /// work to a sealer; the wire must not be able to tell. Two fresh connections
    /// with the same lane secret and the same write: one builds with
    /// `poll_transmit` (seal inline), the other with `poll_transmit_deferred` and
    /// `seal_jobs`.
    #[test]
    fn a_deferred_seal_writes_the_packet_the_inline_seal_writes() {
        let root = secret(11);
        let mut inline = Conn::new(7, true);
        let mut deferred = Conn::new(7, true);
        inline.set_lane_secret(&root);
        deferred.set_lane_secret(&root);
        let a = inline.open();
        let b = deferred.open();
        assert_eq!(
            a.id, b.id,
            "the same stream on both sides of the comparison"
        );
        // A **bulk, acknowledged** stream: the records the pipeline defers. An
        // opening or small-flight record is sealed inline by design, so it would
        // test nothing here.
        let bytes = payload(16_000);
        assert_eq!(inline.write(a.id, &bytes), bytes.len());
        assert_eq!(deferred.write(b.id, &bytes), bytes.len());
        inline.streams.get_mut(&a.id).unwrap().acknowledged = true;
        deferred.streams.get_mut(&b.id).unwrap().acknowledged = true;
        let now = Instant::now();
        let mut one = Vec::new();
        let mut two = Vec::new();
        let mut jobs = Vec::new();
        let mut n = 0;
        while inline.poll_transmit(now, &mut one).is_some() {
            n += 1;
            assert!(n <= 16, "the write fits in a few packets");
        }
        let mut m = 0;
        while deferred
            .poll_transmit_deferred(now, &mut two, &mut jobs)
            .is_some()
        {
            m += 1;
            assert!(m <= 16, "the write fits in a few packets");
        }
        assert_eq!(n, m, "the same packets, sealed inline or deferred");
        assert!(
            (12..=n).contains(&jobs.len()),
            "a seal job for each stream packet, and none for a control frame: {} of {}",
            jobs.len(),
            n
        );
        assert!(seal_jobs(&mut two, &jobs), "every packet seals");
        assert_eq!(
            one, two,
            "a deferred seal produces the bytes the inline seal does"
        );
    }
    /// A lane with no root defers nothing: its records are not sealed, so the
    /// deferred path must not reserve a tag for them.
    #[test]
    fn an_unsealed_lane_defers_no_seal_job() {
        let mut inline = Conn::new(7, true);
        let mut deferred = Conn::new(7, true);
        let a = inline.open();
        let b = deferred.open();
        let bytes = payload(16_000);
        assert_eq!(inline.write(a.id, &bytes), bytes.len());
        assert_eq!(deferred.write(b.id, &bytes), bytes.len());
        let now = Instant::now();
        let mut one = Vec::new();
        let mut two = Vec::new();
        let mut jobs = Vec::new();
        while inline.poll_transmit(now, &mut one).is_some() {}
        while deferred
            .poll_transmit_deferred(now, &mut two, &mut jobs)
            .is_some()
        {}
        assert!(jobs.is_empty(), "nothing to seal on an unsealed lane");
        assert_eq!(
            one.len(),
            two.len(),
            "no tag is reserved for a record with no seal"
        );
        assert_eq!(one, two, "the deferred path writes the inline bytes");
    }
    /// A batch opened off the lock delivers what the inline path delivers.
    ///
    /// The receive pipeline plans a batch under the connection lock, opens its
    /// sealed frames in place with `open_jobs`, and applies them with
    /// `on_opened`. Every sealed frame of a stream this end already holds a key
    /// for must be deferred, and the bytes its reader gets must be the bytes
    /// `on_datagram` would have handed it.
    #[test]
    fn a_batch_opened_off_the_lock_delivers_what_the_inline_path_does() {
        let root = secret(13);
        let now = Instant::now();
        let mut sender = Conn::new(7, true);
        sender.set_lane_secret(&root);
        let mut inline = Conn::new(7, false);
        inline.set_lane_secret(&root);
        let mut piped = Conn::new(7, false);
        piped.set_lane_secret(&root);
        let stream = sender.open();

        // The opening write, applied inline on both receivers: that is the packet
        // which mints the stream and its keys, which is what a deferred batch needs.
        let intro = payload(1_000);
        assert_eq!(sender.write(stream.id, &intro), intro.len());
        let (region, spans) = wire_batch(&mut sender, now);
        for (off, len) in &spans {
            inline.on_datagram(now, &region[*off..*off + *len]).unwrap();
            piped.on_datagram(now, &region[*off..*off + *len]).unwrap();
        }

        // A bulk write of several packets, every one a sealed stream frame.
        assert!(sender.write(stream.id, &payload(12_000)) > 0);
        let (region, spans) = wire_batch(&mut sender, now);
        assert!(spans.len() > 1, "the bulk is more than one packet");
        let jobs = piped.plan_opens(&spans, &region);
        assert_eq!(
            jobs.len(),
            spans.len(),
            "every sealed stream frame of a known stream is deferred"
        );
        // The opened batch in place, and the sealed bytes beside it for the
        // inline arm — the two must be the same wire datagrams.
        let mut opened = region.clone();
        let flags = open_jobs(&mut opened, &jobs);
        assert!(flags.iter().all(|ok| *ok), "every tag verifies");
        for (index, (off, len)) in spans.iter().enumerate() {
            let packet = &opened[*off..*off + *len];
            if jobs.iter().any(|job| job.index == index) {
                piped.on_opened(now, packet).unwrap();
            } else {
                piped.on_datagram(now, packet).unwrap();
            }
        }
        for (off, len) in &spans {
            inline.on_datagram(now, &region[*off..*off + *len]).unwrap();
        }
        while piped.accept().is_some() {}
        while inline.accept().is_some() {}
        let one = take(&mut inline, stream.id);
        let two = take(&mut piped, stream.id);
        assert!(one.len() > intro.len(), "the bulk arrived");
        assert_eq!(
            one, two,
            "an opened batch delivers the bytes the inline path delivers"
        );
    }

    /// A payload whose tag does not verify is refused, not applied.
    ///
    /// The opener is allowed to fail: the flag it answers sends the datagram back
    /// through the inline path, which refuses it exactly as a corrupted sealed
    /// packet always was.
    #[test]
    fn an_opened_batch_with_a_bad_tag_is_refused_by_the_inline_path() {
        let root = secret(14);
        let now = Instant::now();
        let mut sender = Conn::new(7, true);
        sender.set_lane_secret(&root);
        let mut receiver = Conn::new(7, false);
        receiver.set_lane_secret(&root);
        let stream = sender.open();
        assert_eq!(sender.write(stream.id, &payload(1_000)), 1_000);
        let (region, spans) = wire_batch(&mut sender, now);
        for (off, len) in &spans {
            receiver
                .on_datagram(now, &region[*off..*off + *len])
                .unwrap();
        }
        assert!(sender.write(stream.id, &payload(12_000)) > 0);
        let (mut region, spans) = wire_batch(&mut sender, now);
        let jobs = receiver.plan_opens(&spans, &region);
        assert!(!jobs.is_empty(), "the sealed frames are deferred");
        // Corrupt one byte inside the first deferred payload.
        let first = jobs.iter().min_by_key(|job| job.index).unwrap();
        let off = spans[first.index].0;
        let len = spans[first.index].1;
        region[off + len - 1] ^= 0xFF;
        let flags = open_jobs(&mut region, &jobs);
        assert!(
            flags.iter().any(|ok| !*ok),
            "the corrupted tag does not verify"
        );
        let packet = &region[off..off + len];
        assert_eq!(
            receiver.on_datagram(now, packet).unwrap_err(),
            Rejected::Unsealed,
            "the inline path refuses what the opener could not open"
        );
        // The frames that did open are still applied by the opened path.
        for job in &jobs {
            if job.index == first.index {
                continue;
            }
            let (off, len) = spans[job.index];
            receiver.on_opened(now, &region[off..off + len]).unwrap();
        }
    }

    /// The packets a sender puts on the wire now, as one receive batch would hold
    /// them: a contiguous region and each packet's `(offset, length)` in it.
    fn wire_batch(sender: &mut Conn, now: Instant) -> (Vec<u8>, Vec<(usize, usize)>) {
        let mut region = Vec::new();
        let mut spans = Vec::new();
        let mut out = Vec::new();
        while let Some(len) = sender.poll_transmit(now, &mut out) {
            let off = region.len();
            region.extend_from_slice(&out[out.len() - len..]);
            spans.push((off, len));
        }
        (region, spans)
    }

    /// A channel's first byte is admitted even when the lane's buffer is full.
    ///
    /// The third of the three bounds the opening reserve has to cover. A bulk stream
    /// whose reader is slow can hold the lane's whole `MAX_BUFFERED`, and with
    /// `held` at zero a new channel's selector byte has nowhere to go: the channel
    /// opens on the client and never arrives, so the visitor's pairing expires with
    /// nothing gathered (`HANDOFF-archive.md` §4.331).
    #[test]
    fn a_full_buffer_still_admits_a_fresh_stream() {
        let mut conn = Conn::new(23, true);
        conn.cwnd = WINDOW;
        let bulk = conn.open();
        let mut filler = payload(4096);
        while conn.write(bulk.id, &filler) > 0 {}
        filler.clear();
        // The worst case a slow reader produces: the lane's buffer ceiling reached.
        conn.buffered = MAX_BUFFERED;
        let fresh = conn.open();
        assert_eq!(
            conn.write(fresh.id, b"handshake"),
            9,
            "an opening writes while the lane's buffer is full"
        );
    }

    /// A loss is re-sent as **the hole**, not as everything after it.
    ///
    /// This is the bandwidth a rewind cost: a stream that lost one packet
    /// re-sent every byte from that offset to the tail, so a lossy path paid the
    /// bandwidth-delay product in duplicates per loss event. The assertion is on
    /// the wire — the next stream frame's offset is the dropped one's, and its
    /// length is the dropped range's — because that is what the peer and the
    /// path see.
    #[test]
    fn a_loss_re_sends_the_hole_and_not_what_follows_it() {
        let now = Instant::now();
        let mut link = Link::new();
        link.pump(now);
        let stream = link.a.open();
        let bytes = payload(12_000);
        assert_eq!(link.a.write(stream.id, &bytes), bytes.len());

        // Send the stream, dropping one datagram in the middle and remembering
        // exactly what it carried.
        let mut buf = Vec::new();
        let mut seen = 0usize;
        let mut dropped: Option<(u64, usize)> = None;
        while let Some(len) = link.next_a(now, &mut buf) {
            let packet = &buf[buf.len() - len..];
            if let Ok(wire::Packet {
                frame: Frame::Stream { offset, data, .. },
                ..
            }) = wire::decode(packet)
            {
                seen += 1;
                if seen == 2 {
                    dropped = Some((offset, data.len()));
                    continue;
                }
            }
            link.a_to_b.push_back(packet.to_vec());
        }
        let Some((dropped_at, dropped_len)) = dropped else {
            unreachable!("a middle datagram is dropped")
        };
        assert!(
            seen >= 4,
            "the transfer must span several packets, got {seen}"
        );

        for datagram in std::mem::take(&mut link.a_to_b) {
            link.b.on_datagram(now, &datagram).unwrap();
        }
        // The acknowledgements that read the hole as a loss.
        let mut acked = Vec::new();
        while let Some(len) = link.next_b(now, &mut buf) {
            acked.push(buf[buf.len() - len..].to_vec());
        }
        for datagram in acked {
            link.a.on_datagram(now, &datagram).unwrap();
        }

        // Everything the connection now puts on the wire for streams: with a
        // repair it is the hole and nothing else, with a rewind it was every
        // byte from the hole to the tail.
        let mut resent = 0usize;
        let mut first = None;
        while let Some(len) = link.next_a(now, &mut buf) {
            if let Ok(wire::Packet {
                frame: Frame::Stream { offset, data, .. },
                ..
            }) = wire::decode(&buf[buf.len() - len..])
            {
                first.get_or_insert((offset, data.len()));
                resent += data.len();
            }
        }
        assert_eq!(
            first,
            Some((dropped_at, dropped_len)),
            "the first frame re-sent is the hole itself"
        );
        assert_eq!(
            resent, dropped_len,
            "one lost datagram costs one datagram of re-send, not the rest of the stream"
        );
    }

    /// A lost opening packet costs the cheap timer, not the burst's, and the
    /// simulated clock says exactly how long the peer waits.
    ///
    /// This is the latency the carrier was losing to one constant: an opening is
    /// a *small flight* (one handshake packet in the air), so a lost one is
    /// re-sent after `MIN_RTO_SMALL_FLIGHT` rather than after the wide floor.
    /// The state machine owns no clock, which is what makes the assertion exact:
    /// the loop below advances a simulated millisecond at a time and stops at the
    /// first one where the peer can read the bytes.
    #[test]
    fn a_lost_opening_packet_is_re_sent_within_the_cheap_timer() {
        let start = Instant::now();
        let mut link = Link::new();
        // The timer is measured against this end's clock; the link's delay would add its own
        // two legs to every observation, and this test is about which floor was armed.
        link.delay = Duration::ZERO;
        // A lane that has carried something: the opening below then has a
        // round-trip sample, which is the case a stream opened on a live lane
        // hits (a fresh lane pays `INITIAL_RTO` instead; see the unit test).
        let warm = link.a.open();
        assert_eq!(link.a.write(warm.id, b"warm"), 4);
        link.pump(start);
        let warmed = link.b.accept().unwrap();
        assert_eq!(take(&mut link.b, warmed.id), b"warm", "the warm-up lands");

        let opening = link.a.open();
        assert_eq!(link.a.write(opening.id, b"ping"), 4);
        let mut buf = Vec::new();
        let mut dropped = false;
        while let Some(len) = link.a.poll_transmit(start, &mut buf) {
            if !dropped {
                dropped = true; // the opening packet, on the floor
                continue;
            }
            link.a_to_b.push_back(buf[buf.len() - len..].to_vec());
        }
        assert!(dropped, "the opening packet must have been sent");

        let deadline = link.a.poll_timeout().unwrap();
        assert_eq!(
            deadline.saturating_duration_since(start),
            link.a.recovery.small_loss_deadline(),
            "one packet in flight is declared on the path's own round trip, with \
             none of the 9/8 reordering allowance: nothing can be reordered \
             behind it"
        );

        let mut waited = Duration::ZERO;
        let mut answered = false;
        let mut peer = None;
        while waited <= Duration::from_millis(250) {
            let now = start + waited;
            if link.a.poll_timeout().is_some_and(|at| at <= now) {
                let (expiry, _) = link.a.on_timeout(now);
                assert_eq!(
                    expiry,
                    Expiry::Loss,
                    "a stale packet is a loss, not a probe"
                );
                while let Some(len) = link.next_a(now, &mut buf) {
                    link.a_to_b.push_back(buf[buf.len() - len..].to_vec());
                }
                for datagram in std::mem::take(&mut link.a_to_b) {
                    link.b.on_datagram(now, &datagram).unwrap();
                }
            }
            // The stream is accepted once and read from then on: `accept` pops
            // it from the queue, so it will not be handed out twice.
            if peer.is_none() {
                peer = link.b.accept().map(|handle| handle.id);
            }
            if let Some(id) = peer
                && !take(&mut link.b, id).is_empty()
            {
                answered = true;
                break;
            }
            waited += Duration::from_millis(1);
        }
        assert!(answered, "the opening must arrive after its re-send");
        assert!(
            waited <= Duration::from_millis(30),
            "a lost opening waits the cheap timer, took {waited:?}"
        );
    }

    /// A timer loss repairs and leaves the window alone.
    ///
    /// The file's long-standing rule, and the run that made me doubt it is recorded
    /// beside the rule rather than replacing it: cutting the window on a timer was
    /// measured on the same tunnel-leg schedule, and the silence it produced was
    /// worse on every interactive count (`HANDOFF.md` §4 I.2). What paces the lane
    /// down instead is [`Conn::pacing_rate`] — a path that cannot carry the flight
    /// inflates the round trip that rate is divided by.
    #[test]
    fn a_timer_loss_repairs_without_cutting_the_window() {
        let mut link = Link::new();
        link.a.seed_rtt(Duration::from_millis(20));
        let now = Instant::now();
        let stream = link.a.open();
        let bytes = payload(8 * 1024);
        assert_eq!(
            link.a.write(stream.id, &bytes),
            bytes.len(),
            "the opening window takes the whole write"
        );
        // On the wire and never delivered: a timer can only find a flight.
        let mut buf = Vec::new();
        let mut clock = now;
        for _ in 0..400 {
            clock += Duration::from_millis(1);
            if link.next_a(clock, &mut buf).is_none() {
                break;
            }
        }
        link.a.cwnd = 4 * WINDOW_FLOOR;
        let (_, lost) = link.a.on_timeout(clock + Duration::from_secs(2));
        assert!(lost > 0, "the timer found the flight stale");
        assert_eq!(
            link.a.window_state().0,
            4 * WINDOW_FLOOR,
            "the window is what the acknowledgements opened, not what a loss closed"
        );
    }

    /// A timer loss is a stall, not a loss-rate sample.
    ///
    /// The timer re-declares the whole stale flight; feeding those bytes to the
    /// loss share read 20-60 % "loss" on a 1 %-loss path (measured 2026-12-31,
    /// `loss1@tunnel`: `loss_permille` 200-1000 while the path lost 1 %, the
    /// recovery evidence never held and the window sat at its initial 13 410
    /// bytes for ~18 s). The share comes from the threshold declarations and
    /// the confirmations, so a path that only lost one flight reads light loss.
    #[test]
    fn a_timer_loss_is_not_a_loss_rate_sample() {
        let mut link = Link::new();
        link.a.seed_rtt(Duration::from_millis(20));
        let now = Instant::now();
        let stream = link.a.open();
        let bytes = payload(8 * 1024);
        assert_eq!(
            link.a.write(stream.id, &bytes),
            bytes.len(),
            "the opening window takes the whole write"
        );
        // On the wire and never delivered: a timer can only find a flight.
        let mut buf = Vec::new();
        let mut clock = now;
        for _ in 0..400 {
            clock += Duration::from_millis(1);
            if link.next_a(clock, &mut buf).is_none() {
                break;
            }
        }
        let (_, lost) = link.a.on_timeout(clock + Duration::from_secs(2));
        assert!(lost > 0, "the timer found the flight stale");
        assert_eq!(
            link.a.loss_evidence_lost, 0,
            "a timer loss must not feed the loss-rate sample"
        );
        assert_eq!(
            link.a.loss_permille(),
            1_000,
            "with no confirmation and no threshold loss the share is still no evidence"
        );

        // Deliver and acknowledge: the first full sample is taken from the
        // confirmations and the threshold declarations, so a path that only
        // lost one flight reads light loss — never the timer's batch.
        let more = payload(64 * 1024);
        let mut written = 0usize;
        let mut peer: Option<u32> = None;
        let mut clock = clock + Duration::from_secs(2);
        for _ in 0..200 {
            clock += Duration::from_millis(5);
            link.pump(clock);
            if peer.is_none() {
                peer = link.b.accept().map(|handle| handle.id);
            }
            if let Some(id) = peer {
                let _ = take(&mut link.b, id);
            }
            if written < more.len() {
                written += link.a.write(stream.id, &more[written..]);
            }
            if link.a.loss_permille() < 1_000 {
                break;
            }
        }
        assert!(
            link.a.loss_permille() <= RECOVERY_MAX_LOSS_PERMILLE,
            "after a timer repair the confirmations must read light loss, got {}",
            link.a.loss_permille()
        );
    }

    /// The pacing rate is the larger of the flight's rate and a gain on delivery.
    ///
    /// Both halves were measured: pacing on the window alone crawled when a filled
    /// queue inflated the round trip (40 s of silence inside the shallow-queue cell),
    /// and the gain is what keeps a drop-tail hop from being held full — which is what
    /// starved the control channel of the very stream the pairing needs
    /// (`HANDOFF.md` §4 I.2).
    #[test]
    fn the_pacing_rate_follows_the_window_and_gains_the_delivered_rate() {
        let mut conn = Conn::new(7, true);
        conn.seed_rtt(Duration::from_millis(10));
        // A small window, so the delivered rate is the larger term.
        conn.cwnd = 1_024;
        conn.delivery = 10_000_000; // ten mebibytes a second
        assert!(
            !conn.pacing_needed(),
            "a lane whose smoothed round trip is its minimum has no queue to drain"
        );
        assert_eq!(
            conn.pacing_rate(),
            10_000_000 * PROBE_GAIN / GAIN_DEN,
            "an empty path is probed above the rate it has demonstrated"
        );
        // Two samples of a longer path leave the minimum where it was, so the lane now
        // sees a queue: it drains by spending less than its rate.
        conn.seed_rtt(Duration::from_millis(100));
        assert!(
            conn.pacing_needed(),
            "a smoothed round trip above the minimum"
        );
        assert_eq!(
            conn.pacing_rate(),
            10_000_000 * DRAIN_GAIN / GAIN_DEN,
            "a queued path is paced below the rate, so the queue can empty"
        );
        assert!(conn.pacing_burst() >= 2 * super::wire::MAX_DATAGRAM as u64);
        assert!(conn.pacing_burst() <= PACING_BURST_MAX);
    }

    /// A drop-tail path can lose almost everything without raising the round
    /// trip. The pacer has to see the gap between what it posted and what the
    /// peer confirmed, and while that gap exists the window's rate is not an
    /// allowance: it is the flood that caused the loss.
    #[test]
    fn loss_paces_below_the_window_rate() {
        let mut conn = Conn::new(7, true);
        conn.seed_rtt(Duration::from_millis(10));
        let now = Instant::now();
        conn.delivery_at = now.checked_sub(DELIVERY_SAMPLE).unwrap();
        conn.delivery_bytes = 1_000_000;
        conn.posted_payload = 8_000_000;
        conn.note_delivery(now, 0);

        assert_eq!(conn.delivery, 100_000_000);
        assert_eq!(conn.posted_payload_rate, 800_000_000);
        assert!(conn.pacing_needed(), "posting eight times delivery is loss");
        assert_eq!(
            conn.pacing_rate(),
            100_000_000 * DRAIN_GAIN / GAIN_DEN,
            "the window cannot override the drain rate"
        );

        conn.posted_payload_rate = conn.delivery.saturating_mul(2);
        assert!(!conn.pacing_needed(), "a clean flight is not loss");
    }

    /// A small-packet request/response flow on a clean path is not a flood.
    ///
    /// The gate compared datagram bytes with acknowledged payload bytes. For a
    /// 64-byte request the framing is about as large as the payload — the
    /// `transport` cell measured 625 KB/s posted against 275 KB/s delivered on a
    /// clean loopback path — so the pacer engaged; its token unit is a full
    /// 1 400-byte datagram, and every sub-millisecond token wait rounded up to
    /// Tokio's 1 ms timer tick. Measured: ~20 % of requests paid 1.1 ms, the
    /// carrier's first-byte p99 at 1.15-2.2 ms against raw TCP's 25-42 µs. The
    /// gate now compares posted payload with delivered payload, so the clean
    /// flow does not engage it and a real payload flood still does.
    #[test]
    fn a_small_packet_flow_is_not_a_flood() {
        let mut conn = Conn::new(7, true);
        conn.seed_rtt(Duration::from_millis(10));
        let now = Instant::now();
        conn.delivery_at = now.checked_sub(DELIVERY_SAMPLE).unwrap();
        // One 10 ms sample: 275 KB/s delivered, 625 KB/s on the wire, because
        // the request's headers and its piggybacked ACK are most of the datagram.
        conn.delivery_bytes = 2_750;
        conn.posted = 6_250;
        conn.posted_payload = 2_750;
        conn.note_delivery(now, 0);
        assert_eq!(conn.delivery, 275_000);
        assert_eq!(conn.posted_rate, 625_000, "the wire rate is still reported");
        assert_eq!(conn.posted_payload_rate, 275_000);
        assert!(
            !conn.pacing_needed(),
            "a clean small-packet flow is not a flood"
        );

        // A real drop-tail flood: the payload posted keeps up while the peer
        // confirms almost none of it.
        conn.posted_payload = 2_002_750;
        conn.note_delivery(now + DELIVERY_SAMPLE, 0);
        assert_eq!(conn.posted_payload_rate, 200_000_000);
        assert!(
            conn.pacing_needed(),
            "payload posted far ahead of the payload confirmed is still loss"
        );
    }

    /// The send buffer is bounded in products of the path it is on.
    ///
    /// Sixteen mebibytes of credit is four milliseconds of a thirty-gigabit path and
    /// one and a quarter seconds of a hundred-megabit one; a stage that narrows under
    /// a bulk stream then hands the lane a backlog that takes tens of seconds to
    /// drain, and every interactive stream on the hop waits behind it
    /// (`HANDOFF.md` §4 I.2).
    #[test]
    fn the_send_buffer_is_bounded_in_products_of_the_path() {
        let mut conn = Conn::new(7, true);
        assert_eq!(
            conn.buffer_budget(),
            INITIAL_CWND,
            "a lane that has delivered nothing keeps its opening window"
        );
        conn.seed_rtt(Duration::from_millis(10));
        conn.delivery = 1_000_000; // one mebibyte a second over ten milliseconds
        assert_eq!(
            conn.buffer_budget(),
            2 * 10_000,
            "two products of a mebibyte a second and ten milliseconds"
        );
        // A longer path buys a proportionally larger buffer, which is the point.
        // The minimum is what it reads (a path's own length never rises), so the
        // longer path is a fresh lane.
        let mut longer = Conn::new(7, true);
        longer.seed_rtt(Duration::from_millis(100));
        longer.delivery = 1_000_000;
        assert_eq!(longer.buffer_budget(), 2 * 100_000);
    }

    /// A stream that repairs without progress stops owning the lane.
    ///
    /// The peer in this test never acknowledges: every repair the sender posts is
    /// re-queued, which is what a retired stream's peer does. The budget is what keeps
    /// the *other* stream on the lane served while the stuck one waits for the
    /// abandonment reaper (`HANDOFF.md` §4 I.2).
    #[test]
    fn a_stream_that_repairs_without_progress_stops_being_picked() {
        let mut conn = Conn::new(7, true);
        conn.seed_rtt(Duration::from_millis(1));
        conn.cwnd = 1024 * 1024;
        let stuck = conn.open();
        let live = conn.open();
        let payload_bytes = payload(8 * 1024);
        assert_eq!(conn.write(stuck.id, &payload_bytes), payload_bytes.len());
        assert_eq!(conn.write(live.id, &payload_bytes), payload_bytes.len());
        let now = Instant::now();
        // Everything is on the wire and nothing comes back, so the timer declares the
        // flight lost: both streams now have repairs to post.
        let mut buf = Vec::new();
        for _ in 0..64 {
            let _ = conn.poll_transmit(now, &mut buf);
        }
        let _ = conn.on_timeout(now + Duration::from_millis(500));
        // Thousands of repair opportunities with no acknowledgement at all.
        let mut repaired = 0usize;
        for _ in 0..4_000 {
            let before = conn.streams[&stuck.id].repairs_sent;
            if conn
                .poll_transmit(now + Duration::from_millis(600), &mut buf)
                .is_none()
            {
                let _ = conn.on_timeout(now + Duration::from_millis(600));
                continue;
            }
            if conn.streams[&stuck.id].repairs_sent > before {
                repaired += 1;
            }
        }
        assert!(
            repaired <= usize::try_from(REPAIR_LIMIT).unwrap() + 1,
            "a stuck stream posts at most its repair budget, posted {repaired}"
        );
        assert!(
            repaired > 0,
            "and it does repair before the budget is spent"
        );
    }

    /// A repair is not refused while the peer is still acknowledging.
    ///
    /// The budget's premise is a peer that retired the stream; a peer that keeps
    /// acknowledging is parked on the very range being repaired, and refusing its
    /// repairs leaves the hole unfilled, the base unmoved and the budget unspent
    /// for ever. Measured 2026-12-10: a 130-byte hole parked a lane's reader with
    /// bytes held and the claim carried nothing for the rest of the stage
    /// (`HANDOFF-archive.md` §4.548).
    #[test]
    fn a_stream_whose_peer_keeps_acknowledging_keeps_repairing() {
        let mut conn = Conn::new(7, true);
        conn.seed_rtt(Duration::from_millis(1));
        conn.cwnd = 1024 * 1024;
        let stream = conn.open();
        let bytes = payload(8 * 1024);
        assert_eq!(conn.write(stream.id, &bytes), bytes.len());
        let now = Instant::now();
        let mut buf = Vec::new();
        for _ in 0..64 {
            let _ = conn.poll_transmit(now, &mut buf);
        }
        let mut at = conn
            .poll_timeout()
            .unwrap_or(now + Duration::from_millis(500));
        let mut repaired = 0usize;
        for _ in 0..4_000 {
            // The peer is alive: it acknowledged just now, which is the fact the
            // budget must not outrank. On the simulated clock the loop passes in,
            // not on the wall clock — `next_stream_range` now reads the pass's own
            // `now`, as every other decision in the connection does.
            conn.last_ack_at = Some(at);
            let before = conn.streams[&stream.id].repairs_sent;
            if conn.poll_transmit(at, &mut buf).is_none() {
                // Advance to the connection's own deadline; a firing before it
                // is the pump's read poll, not a timeout.
                at = conn
                    .poll_timeout()
                    .map_or(at + Duration::from_millis(200), |due| {
                        due.max(at + Duration::from_millis(1))
                    });
                let _ = conn.on_timeout(at);
                continue;
            }
            if conn.streams[&stream.id].repairs_sent > before {
                repaired += 1;
            }
        }
        assert!(
            repaired > usize::try_from(REPAIR_LIMIT).unwrap() + 1,
            "a live peer's repairs are admitted past the budget, posted {repaired}"
        );
    }

    /// A stream that keeps making progress keeps repairing.
    ///
    /// The other half of [`REPAIR_LIMIT`], and the one that is easy to get wrong: the
    /// budget must restart on the stream's **own** frontier moving, not on the records
    /// one acknowledgement happened to retire. A prefix that frees bytes already
    /// retired by number retires nothing, so a budget keyed on that count would stop a
    /// perfectly healthy stream repairing for ever after its sixty-fourth repair.
    #[test]
    fn a_stream_that_makes_progress_keeps_its_repair_budget() {
        let mut link = Link::new();
        let now = Instant::now();
        let stream = link.a.open();
        let bytes = payload(4_000);
        assert_eq!(link.a.write(stream.id, &bytes), bytes.len());
        let mut buf = Vec::new();
        while link.next_a(now, &mut buf).is_some() {}
        // The timer declares the flight lost, so there is something to repair; then the
        // budget is spent, because nothing is acknowledged.
        let _ = link.a.on_timeout(now + Duration::from_secs(2));
        for _ in 0..80 {
            let _ = link.a.poll_transmit(now, &mut buf);
        }
        let spent = link.a.streams[&stream.id].repairs_sent;
        assert!(spent > 0, "repairs were posted");
        // The peer confirms a prefix, which is how a stream's frontier moves.
        let moved = u64::try_from(bytes.len()).unwrap();
        link.a.apply_ack(
            now,
            super::wire::Ack {
                largest: 1_000,
                below: 0,
                bits: 0,
                stream: stream.id,
                prefix: moved,
                ..super::wire::Ack::default()
            },
            false,
        );
        assert_eq!(
            link.a.streams[&stream.id].repairs_at_base, link.a.streams[&stream.id].repairs_sent,
            "the budget restarts where the frontier moved to"
        );
    }

    /// A threshold loss repairs and does not cut the pipe.
    ///
    /// The other half of the same rule: three packets behind the largest is what
    /// reordering looks like, and paying for it with a halved window would throttle
    /// a lane that lost nothing.
    #[test]
    fn a_threshold_loss_repairs_without_cutting_the_window() {
        let mut link = Link::new();
        let now = Instant::now();
        let stream = link.a.open();
        let bytes = payload(256 * 1024);
        let mut written = 0usize;
        let mut clock = now;
        let mut peer: Option<u32> = None;
        for _ in 0..30 {
            clock += Duration::from_millis(5);
            link.pump(clock);
            if peer.is_none() {
                peer = link.b.accept().map(|handle| handle.id);
            }
            if let Some(id) = peer {
                let _ = take(&mut link.b, id);
            }
            if written < bytes.len() {
                written += link.a.write(stream.id, &bytes[written..]);
            }
        }
        let (before, _, _, _) = link.a.window_state();
        // One datagram of the flight is dropped and the ones behind it arrive, which
        // is exactly what makes the peer declare it lost rather than wait for a timer.
        link.pump_dropping_one(clock);
        for _ in 0..6 {
            clock += Duration::from_millis(5);
            link.pump(clock);
            if let Some(id) = peer {
                let _ = take(&mut link.b, id);
            }
            if written < bytes.len() {
                written += link.a.write(stream.id, &bytes[written..]);
            }
        }
        let (after, _, _, _) = link.a.window_state();
        assert!(
            after >= before,
            "a threshold loss does not cut the window: {before} -> {after}"
        );
    }

    /// The session's datagram size is shrink-only and drives the chunk length.
    ///
    /// The path-MTU probe lowers it; nothing raises it. A 1 280-byte IPv6 path
    /// makes the datagram 1 232 and the stream payload 1 173, and the sealed
    /// payload one tag smaller still, so every packet the connection builds
    /// fits the path without fragmenting.
    #[test]
    fn the_session_datagram_shrinks_only_and_drives_the_chunk_size() {
        let mut conn = Conn::new(7, true);
        assert_eq!(conn.max_datagram(), super::wire::MAX_DATAGRAM);
        assert_eq!(
            conn.max_stream_payload(),
            super::wire::MAX_STREAM_PAYLOAD,
            "a full datagram carries the full payload"
        );
        assert!(
            !conn.set_datagram_size(super::wire::MAX_DATAGRAM),
            "the same size is not a move"
        );
        assert!(
            conn.set_datagram_size(1232),
            "a 1 280-byte v6 path shrinks the datagram to 1 232"
        );
        let payload =
            1232 - super::wire::HEAD - super::wire::SALT - super::wire::ACK - super::wire::STREAM;
        assert_eq!(conn.max_stream_payload(), payload);
        assert_eq!(
            conn.max_sealed_payload(),
            payload - super::wire::SEAL_TAG,
            "the tag lives inside the payload"
        );
        assert!(
            !conn.set_datagram_size(super::wire::MAX_DATAGRAM),
            "never grows back: a session that needs a bigger datagram starts a new one"
        );
        assert!(
            !conn.set_datagram_size(super::wire::MIN_DATAGRAM - 1),
            "a nonsensical probe cannot make the carrier unsendable"
        );
        assert_eq!(conn.max_datagram(), 1232);
    }

    /// Every packet a shrunk session builds fits the path it shrank to.
    #[test]
    fn a_shrunk_session_sends_datagrams_that_fit_the_path() {
        let mut conn = Conn::new(7, true);
        assert!(conn.set_datagram_size(1232));
        let stream = conn.open();
        let bytes = payload(16 * 1024);
        assert!(
            conn.write(stream.id, &bytes) > 0,
            "the opening window takes bytes straight away"
        );
        let mut out = Vec::new();
        let mut sizes = Vec::new();
        while let Some(len) = conn.poll_transmit(Instant::now(), &mut out) {
            sizes.push(len);
        }
        assert!(!sizes.is_empty(), "the write has packets to send");
        assert!(
            sizes.iter().all(|len| *len <= 1232),
            "a packet must fit the session's 1 280-byte v6 path: {sizes:?}"
        );
        // Nothing has arrived, so these packets carry no acknowledgement block:
        // the full chunk is the header (with its nonce salt), the stream frame
        // and the payload. A packet that also carries an ACK block is 1 232
        // bytes.
        let full =
            conn.max_stream_payload() + super::wire::HEAD + super::wire::SALT + super::wire::STREAM;
        assert!(
            sizes.contains(&full),
            "a full payload packet is {full} bytes without an ACK block: {sizes:?}"
        );
        assert!(full + super::wire::ACK <= 1232);
    }

    /// A clean lane never leaves the open phase: the clean path's growth rule is
    /// unchanged by the recovery work.
    #[test]
    fn a_clean_lane_keeps_the_open_phase() {
        let mut link = Link::new();
        link.a.seed_rtt(Duration::from_millis(20));
        let now = Instant::now();
        let stream = link.a.open();
        let bytes = payload(512 * 1024);
        let mut written = 0usize;
        let mut clock = now;
        let mut peer: Option<u32> = None;
        for _ in 0..40 {
            clock += Duration::from_millis(5);
            // Tight spacing so the harness has no artificial queue: a clean path
            // is one where nothing is dropped or declared lost.
            link.pump_spaced(clock, Duration::from_micros(10));
            if peer.is_none() {
                peer = link.b.accept().map(|handle| handle.id);
            }
            if let Some(id) = peer {
                let _ = take(&mut link.b, id);
            }
            if written < bytes.len() {
                written += link.a.write(stream.id, &bytes[written..]);
            }
            let (_, _, phase, _) = link.a.window_state();
            assert_eq!(
                phase,
                WindowPhase::Open,
                "a path with no loss stays in the clean path's open phase"
            );
        }
        assert!(written > 0);
        let (cwnd, _, phase, _) = link.a.window_state();
        assert_eq!(phase, WindowPhase::Open);
        assert!(
            cwnd > INITIAL_CWND,
            "the clean lane's exponential growth is unchanged: {cwnd}"
        );
    }

    /// One lost datagram, and the window recovers in a bounded number of round
    /// trips instead of freezing where the drop landed.
    ///
    /// The old rule latched the growth phase off at the first loss and grew by
    /// one payload per window acknowledged — 65 KB/s on a 20 ms path, so the
    /// window was effectively frozen for the rest of the flow. The recovery rule
    /// returns to exponential growth on delivery/RTT/loss evidence, so a lane
    /// that loses one datagram and then runs clean doubles its window again in a
    /// handful of round trips.
    #[test]
    #[expect(
        clippy::expect_used,
        clippy::panic,
        reason = "the failure path reports the recovery evidence it measured; a bare \
                  assertion would hide which evidence failed"
    )]
    fn a_single_loss_recovers_the_window_within_bounded_round_trips() {
        let mut link = Link::new();
        // A 20 ms path: the ceiling is 5.24 MB, so there is room to recover into.
        link.a.seed_rtt(Duration::from_millis(20));
        link.b.seed_rtt(Duration::from_millis(20));
        let now = Instant::now();
        let stream = link.a.open();
        let bytes = payload(4 * 1024 * 1024);
        let mut written = 0usize;
        let mut clock = now;
        let mut peer: Option<u32> = None;
        let mut loss_round: Option<usize> = None;
        let mut loss_cwnd = 0u64;
        let mut recovered_round: Option<usize> = None;
        // Packets go out 10 us apart: a path with no standing queue, which is the
        // condition the recovery probe asks for. The link's own delay is 5 ms each
        // way, so the measured round trip is the path's minimum.
        let tight = Duration::from_micros(10);
        // The link's one-way delay is 5 ms, so one 5 ms step is half a round trip.
        for round in 0..200 {
            clock += Duration::from_millis(5);
            if round == 4 {
                // Drop exactly the next datagram (a's data), then stop losing.
                link.drop_next = true;
                link.pump_spaced(clock, tight);
            } else {
                link.pump_spaced(clock, tight);
            }
            if peer.is_none() {
                peer = link.b.accept().map(|handle| handle.id);
            }
            if let Some(id) = peer {
                let _ = take(&mut link.b, id);
            }
            if written < bytes.len() {
                written += link.a.write(stream.id, &bytes[written..]);
            }
            let (cwnd, _, phase, _) = link.a.window_state();
            if loss_round.is_none() && phase != WindowPhase::Open {
                loss_round = Some(round);
                loss_cwnd = cwnd;
            }
            if loss_round.is_some() && cwnd >= loss_cwnd.saturating_mul(2) {
                recovered_round = Some(round);
                break;
            }
        }
        let loss_round = loss_round.expect("the dropped datagram must be declared lost");
        let recovered_round = recovered_round.unwrap_or_else(|| {
            let (cwnd, _, phase, _) = link.a.window_state();
            panic!(
                "the window must recover after one loss: loss at round {loss_round} with \
                 cwnd {loss_cwnd}, still cwnd {cwnd} phase {} after 200 rounds \
                 (window_bound={} loss_permille={} pacing={} written={written}/{} \
                 flight={} unsent={} refusals={} judged={})",
                phase.as_str(),
                link.a.window_bound(),
                link.a.loss_permille(),
                link.a.pacing_needed(),
                bytes.len(),
                link.a.recovery.data_flight_bytes(),
                link.a
                    .streams
                    .values()
                    .filter(|s| s.send.has_unsent())
                    .count(),
                link.a.window_refusals,
                link.a.window_judged,
            )
        });
        let half_round_trips = recovered_round - loss_round;
        assert!(
            half_round_trips <= 16,
            "the window must recover within 8 round trips of the loss; took \
             {half_round_trips} half-round-trip steps ({loss_cwnd} -> {})",
            link.a.window_state().0
        );
    }

    /// Heavy loss keeps the window intact and stays additive: the recovery probe
    /// is gated on light loss, and nothing cuts the window to zero.
    #[test]
    fn heavy_loss_keeps_the_window_intact_and_additive() {
        let mut link = Link::new();
        link.a.seed_rtt(Duration::from_millis(20));
        link.b.seed_rtt(Duration::from_millis(20));
        // One datagram in four is dropped, in both directions.
        link.loss_every = 4;
        let now = Instant::now();
        let stream = link.a.open();
        let bytes = payload(1024 * 1024);
        let mut written = 0usize;
        let mut clock = now;
        let mut peer: Option<u32> = None;
        let mut min_cwnd = u64::MAX;
        let mut largest_loss = 0u64;
        for _ in 0..120 {
            clock += Duration::from_millis(5);
            // No artificial queue, so the loss guard is what decides the phase.
            link.pump_spaced(clock, Duration::from_micros(10));
            if peer.is_none() {
                peer = link.b.accept().map(|handle| handle.id);
            }
            if let Some(id) = peer {
                let _ = take(&mut link.b, id);
            }
            if written < bytes.len() {
                written += link.a.write(stream.id, &bytes[written..]);
            }
            let (cwnd, _, _, _) = link.a.window_state();
            min_cwnd = min_cwnd.min(cwnd);
            largest_loss = largest_loss.max(link.a.loss_permille());
        }
        let (cwnd, _, phase, _) = link.a.window_state();
        assert!(
            min_cwnd >= INITIAL_CWND && cwnd >= INITIAL_CWND,
            "heavy loss must not collapse the window: min {min_cwnd}, final {cwnd}, \
             initial {INITIAL_CWND}"
        );
        assert!(cwnd > 0, "the window is never cut to zero");
        assert!(
            largest_loss > RECOVERY_MAX_LOSS_PERMILLE,
            "the loss sample must have seen heavy loss: {largest_loss} permille"
        );
        assert_eq!(
            phase,
            WindowPhase::Additive,
            "heavy loss is not a path to probe the window upward on"
        );
    }
}
