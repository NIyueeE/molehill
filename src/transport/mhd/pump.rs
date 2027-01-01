//! The socket pump: one task per connection that moves datagrams between the
//! state machine and the UDP socket.
//!
//! It is deliberately dumb. Every pass first drains whatever the connection
//! wants to send, then waits for input; the wait has a deadline, because the
//! connection has timers of its own (a re-send, a keepalive, a dead path) and a
//! pump that only woke on a socket would never fire them. A readiness-driven
//! pump belongs with the pool attachment, where the wake-up path is designed
//! once for both.
//!
//! Two shapes exist: a dialing lane owns its socket and both directions here;
//! an accepted lane's socket is shared by the listener's dispatcher, which
//! routes arriving datagrams by connection id, so its pump only sends.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::net::UdpSocket;

use super::conn::{Conn, SealJob, seal_jobs};
#[cfg(target_os = "linux")]
use super::conn::{OpenJob, open_jobs};
use super::lane::{Shared, StreamIo};
use super::recovery::Expiry;
use super::wire::ResetCode;

/// The one datagram a non-Linux read takes, in a buffer the pump reuses.
///
/// A 64 KiB array on the stack is a `large_stack_arrays` error and travels
/// inside every future the pump awaits, which is what makes that future a
/// `large_futures` one; the batched twin keeps its buffers off the stack for
/// the same reason.
#[cfg(not(target_os = "linux"))]
struct Batch {
    buf: Box<[u8]>,
}

#[cfg(not(target_os = "linux"))]
impl Batch {
    fn new() -> Self {
        Self {
            buf: vec![0u8; 65536].into_boxed_slice(),
        }
    }
}

/// Bind the local socket of a connection, in the **peer's** address family.
///
/// An IPv4 wildcard cannot reach an IPv6 peer: `send_to` answers `EAFNOSUPPORT`
/// (os error 97), the pump dies, and a `[::1]` data endpoint fell back to TCP
/// without ever trying the datagram carrier. The wildcard is therefore the
/// peer's own family, which is the same shape `probe_path_mtu` binds.
pub(crate) async fn bind(peer: SocketAddr) -> std::io::Result<Arc<UdpSocket>> {
    let local = match peer {
        SocketAddr::V4(_) => SocketAddr::new(std::net::Ipv4Addr::UNSPECIFIED.into(), 0),
        SocketAddr::V6(_) => SocketAddr::new(std::net::Ipv6Addr::UNSPECIFIED.into(), 0),
    };
    let socket = UdpSocket::bind(local).await?;
    tune_socket(&socket);
    Ok(Arc::new(socket))
}

/// How often a live lane re-reads the path MTU.
///
/// A session outlives the path it started on: a route change or a tunnel coming
/// up under it can lower the MTU, and a datagram the path then has to fragment
/// costs the whole datagram when one fragment is lost. Once a second is the
/// documented cadence, and it sits on the pump's existing one-second tick — a
/// lane with nothing to do pays nothing for it.
const PATH_MTU_RECHECK: Duration = Duration::from_secs(1);

/// The `IPV6_MTU` socket option, declared in-crate because `nix` ships no type
/// for it (its `sockopt::IpMtu` is the IPv4 `IP_MTU`).
///
/// `nix`'s two exported macros supply the whole implementation without a single
/// `unsafe` line here (the crate denies `unsafe_code`, and the one sanctioned FFI
/// site is `transport::udp_batch`): [`sockopt_impl!`](nix::sockopt_impl)
/// declares this marker type and its `GetSockOpt` impl, and
/// [`getsockopt_impl!`](nix::getsockopt_impl) is the half it expands into, so both
/// must be in scope. Linux-only, like the option and the `nix` dependency.
#[cfg(target_os = "linux")]
use nix::{getsockopt_impl, sockopt_impl};
#[cfg(target_os = "linux")]
sockopt_impl!(Ipv6Mtu, GetOnly, libc::IPPROTO_IPV6, libc::IPV6_MTU, u32);

/// Read `IPV6_MTU` off `probe`: the kernel's current path MTU towards the
/// address that socket is connected to.
#[cfg(target_os = "linux")]
fn ipv6_mtu_of(probe: &std::net::UdpSocket) -> Option<usize> {
    let mtu = nix::sys::socket::getsockopt(probe, Ipv6Mtu).ok()?;
    usize::try_from(mtu).ok()
}

/// The kernel's current path MTU towards `peer`, as it knows it today.
///
/// Per family: `getsockopt(IP_MTU)` for an IPv4 peer, `getsockopt(IPV6_MTU)` for
/// an IPv6 one. A throwaway socket is connected to the peer and the option read
/// off it: the MTU answers per *path*, so it needs a peer, and the session's own
/// socket stays unconnected (the listener accepts any source). Three non-blocking
/// syscalls on a socket that is closed immediately. On platforms without the
/// dependency the probe answers `None` and the lane keeps the previous behaviour
/// (kernel fragmentation).
fn probe_path_mtu(local: Option<SocketAddr>, peer: SocketAddr) -> Option<usize> {
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (local, peer);
        None
    }
    #[cfg(target_os = "linux")]
    {
        // Bind the probe to the session's own local address when it names one
        // of the peer's family, so the option is read on the path the session
        // actually uses; otherwise the wildcard of the peer's family.
        let bind = match (local, peer) {
            (Some(addr), _) if addr.is_ipv4() == peer.is_ipv4() => SocketAddr::new(addr.ip(), 0),
            (_, SocketAddr::V4(_)) => SocketAddr::new(std::net::Ipv4Addr::UNSPECIFIED.into(), 0),
            (_, SocketAddr::V6(_)) => SocketAddr::new(std::net::Ipv6Addr::UNSPECIFIED.into(), 0),
        };
        let probe = std::net::UdpSocket::bind(bind).ok()?;
        probe.connect(peer).ok()?;
        match peer {
            SocketAddr::V4(_) => {
                let mtu =
                    nix::sys::socket::getsockopt(&probe, nix::sys::socket::sockopt::IpMtu).ok()?;
                usize::try_from(mtu).ok()
            }
            SocketAddr::V6(_) => ipv6_mtu_of(&probe),
        }
    }
}

/// Shrink the session's datagram to fit the current path, answering whether it
/// moved. Shrink-only: a larger path is ignored, so a route change cannot
/// oscillate the segment size.
fn shrink_to_path_mtu(shared: &Shared, local: Option<SocketAddr>, peer: SocketAddr) -> bool {
    let Some(path_mtu) = probe_path_mtu(local, peer) else {
        return false;
    };
    let current = shared.with(|conn| conn.max_datagram());
    let Some(fits) = super::wire::clamp_mtu(current, path_mtu, peer.is_ipv6()) else {
        return false;
    };
    let moved = shared.with(|conn| conn.set_datagram_size(fits));
    if moved {
        let lane = shared.with(|conn| conn.wire_id());
        tracing::debug!(
            lane,
            path_mtu,
            datagram = fits,
            "mhd datagram shrank to fit the path MTU"
        );
    }
    moved
}

/// Whether a send error is the kernel refusing an oversized datagram.
///
/// The answer is to shrink, not to end the lane: on a path that sets `DF` (or a
/// platform that refuses the datagram instead of fragmenting it) a single
/// oversized packet would otherwise take the whole session down.
fn is_message_too_long(e: &std::io::Error) -> bool {
    #[cfg(target_os = "linux")]
    {
        e.raw_os_error() == Some(libc::EMSGSIZE)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = e;
        false
    }
}

/// Shrink the session to the IPv6 minimum path after an `EMSGSIZE`, answering
/// whether the datagram moved. When it did not, the caller treats the error as
/// fatal: there is no smaller datagram this carrier can send.
fn shrink_after_emsgsize(shared: &Shared, peer: SocketAddr) -> bool {
    let fits = super::wire::minimum_path_datagram(peer.is_ipv6());
    let moved = shared.with(|conn| conn.set_datagram_size(fits));
    if moved {
        let lane = shared.with(|conn| conn.wire_id());
        tracing::debug!(
            lane,
            datagram = fits,
            "mhd datagram too large for the path; shrank to the 1280-byte path"
        );
    }
    moved
}

/// The kernel buffer a lane asks for: 32 MiB absorbs the largest burst of a
/// wide-area window, and the request is clamped by the system's
/// `rmem_max`/`wmem_max` anyway. Failures are non-fatal and quiet: the window
/// still bounds what can be in flight, and a debug line is enough for a host
/// that would rather keep its default.
const WANTED_SOCKET_BUFFER: usize = 32 * 1024 * 1024;

/// The socket-buffer shortfall is a property of the **host**, so it is reported
/// once per process at `INFO` — the ask, what the kernel granted, and the sysctls
/// that lift the clamp — and at `DEBUG` for every socket after: a four-lane pool
/// tunes at least six sockets, and the same host line six times is noise.
static SOCKET_BUFFERS_CLAMPED: crate::logging::RepeatNotice = crate::logging::RepeatNotice::new();

/// What the last tuned socket was actually granted, `(receive, send)` in bytes,
/// `0` until a socket is tuned.
///
/// A process-wide reading rather than a per-socket one because the question it
/// answers is a property of the *host*: was the 32 MiB request honoured, or did
/// `net.core.rmem_max` clamp it? The integration suite prints it beside a
/// truncated visitor, where the buffer regime is otherwise invisible and a
/// clamped one makes a burst overrun an order of magnitude sooner.
static GRANTED_BUFFERS: (
    std::sync::atomic::AtomicUsize,
    std::sync::atomic::AtomicUsize,
) = (
    std::sync::atomic::AtomicUsize::new(0),
    std::sync::atomic::AtomicUsize::new(0),
);

/// What the kernel granted the mhd sockets: `(receive, send)` bytes, or `None`
/// before the first socket is tuned.
#[must_use]
pub(crate) fn granted_buffers() -> Option<(usize, usize)> {
    use std::sync::atomic::Ordering;
    let rx = GRANTED_BUFFERS.0.load(Ordering::Relaxed);
    let tx = GRANTED_BUFFERS.1.load(Ordering::Relaxed);
    (rx != 0 && tx != 0).then_some((rx, tx))
}

fn tune_socket(socket: &UdpSocket) {
    let s = socket2::SockRef::from(socket);
    if let Err(e) = s.set_recv_buffer_size(WANTED_SOCKET_BUFFER) {
        tracing::debug!("mhd socket kept its default receive buffer: {e}");
    }
    if let Err(e) = s.set_send_buffer_size(WANTED_SOCKET_BUFFER) {
        tracing::debug!("mhd socket kept its default send buffer: {e}");
    }
    // **A `setsockopt` that succeeds is not a buffer that was given.** Linux
    // clamps both sizes to `net.core.rmem_max`/`wmem_max` — 208 KiB on a stock
    // host, a hundred and fifty times the ask — and reports success, so a lane
    // that believed its request would size a burst for a buffer it does not
    // have. Reading it back is the only way to know, and the pair of numbers is
    // what an operator needs to raise the limit. Read-back is doubled on Linux
    // and exact on macOS, so the test is "at least what was asked", which is
    // true on both when the request was honoured.
    match (s.recv_buffer_size(), s.send_buffer_size()) {
        (Ok(rx), Ok(tx)) => {
            use std::sync::atomic::Ordering;
            GRANTED_BUFFERS.0.store(rx, Ordering::Relaxed);
            GRANTED_BUFFERS.1.store(tx, Ordering::Relaxed);
            if rx < WANTED_SOCKET_BUFFER || tx < WANTED_SOCKET_BUFFER {
                SOCKET_BUFFERS_CLAMPED.report(
                    || {
                        tracing::info!(
                            rx,
                            tx,
                            wanted = WANTED_SOCKET_BUFFER,
                            "mhd socket buffers were clamped below the request: a burst can \
                             overrun them. Raise `net.core.rmem_max` / `net.core.wmem_max` to \
                             lift the clamp; further occurrences are logged at debug level"
                        );
                    },
                    || {
                        tracing::debug!(
                            rx,
                            tx,
                            wanted = WANTED_SOCKET_BUFFER,
                            "mhd socket buffers were clamped below the request"
                        );
                    },
                );
            } else {
                tracing::trace!(rx, tx, "mhd socket buffers");
            }
        }
        (rx, tx) => tracing::debug!(?rx, ?tx, "mhd socket buffer sizes could not be read back"),
    }
    #[cfg(target_os = "linux")]
    if let Err(e) =
        nix::sys::socket::setsockopt(socket, nix::sys::socket::sockopt::UdpGroSegment, &true)
    {
        // Growable receive is an optimisation, not a requirement: a socket
        // that refuses it keeps one datagram per recvmsg.
        tracing::debug!("mhd socket refused GRO: {e}");
    }
}

/// How many datagrams one pass hands the kernel at once.
const SEND_RUN: usize = 44;

/// How many connections a listener may hold before it stops admitting new
/// ones.
///
/// The carrier has no handshake, so a datagram naming an unknown id allocates
/// state. An off-path flood must not grow the table without bound: the cap is
/// generous for a real deployment and the refusal is silent (the sender of a
/// bogus id learns nothing) except for one debug line.
const MAX_CONNECTIONS: usize = 4096;

/// Whether a socket error is one this carrier rides out instead of reading it as
/// the socket's own failure.
///
/// Two Windows behaviours reach a UDP socket that did nothing wrong:
/// `WSAECONNRESET` (10054), the ICMP port-unreachable a *previous* datagram to a
/// peer that has gone leaves for the next call on the sending socket, and
/// `WSAENOBUFS` (10055), the system being out of buffer space for this one call.
/// Neither says the lane is broken — a peer that has gone is the connection's
/// dead-path timer to judge, and a buffer hiccup costs one retransmission — and a
/// listener that treated the first as fatal lost every later lane on the socket,
/// because its dispatcher is the only reader. Neither occurs on the other
/// platforms, where the answer is `false` and an error stays fatal.
#[cfg(windows)]
fn transient_udp_error(e: &std::io::Error) -> bool {
    matches!(e.raw_os_error(), Some(10054 | 10055))
}

/// The same, where neither Windows error exists: nothing is transient. Defined
/// only for the platforms whose arms call it, so no build carries it unused.
#[cfg(all(not(windows), not(target_os = "linux")))]
fn transient_udp_error(_e: &std::io::Error) -> bool {
    false
}

/// A pass that stopped holding bytes it never sent: one line naming the bound and
/// the stream the walk saw, from the snapshot taken at the refusal itself.
///
/// Both pump shapes report it — `flush` and the sender pump's pipeline — because
/// a `no eligible stream` pass is a diagnosis only when the same instant says what
/// was queued (`Conn::refusal_now`).
fn log_stopped_with_bytes_queued(shared: &Arc<Shared>) {
    if !crate::transport::stats::enabled() {
        return;
    }
    let refused = shared.with(|conn| conn.refusal_now().map(|snap| (conn.connection_id(), snap)));
    // Only the real alarm: a pass that ran and *refused to send bytes it was
    // holding*. A snapshot taken after the pass raced a writer landing
    // immediately behind it, and that case is not a defect — which is why the
    // condition is on the queued count taken with the same lock, not on
    // "something was queued a moment ago".
    if let Some((id, snap)) = refused
        && snap.queued > 0
    {
        tracing::debug!(
            id,
            reason = snap.reason,
            visited = snap.visited,
            open = snap.open,
            queued = snap.queued,
            pending_fins = snap.fins,
            pending_resets = snap.resets,
            ack_pending = snap.ack,
            credit = snap.credit,
            window = snap.window,
            buffer = snap.buffer,
            cursor = snap.cursor,
            witness = ?snap.witness,
            "mhd pump built nothing while bytes were queued"
        );
    }
}

/// Put one pass's datagrams on the wire, answering how many of `spans` the
/// kernel took.
///
/// The state machine answers one packet per call, so the pass collects a run and
/// hands it over whole where the platform can segment it: one syscall for the
/// run, and the NIC cuts it, which is the amortisation TCP gets from TSO without
/// leaving the socket API.
#[cfg(target_os = "linux")]
async fn send_run(
    socket: &UdpSocket,
    peer: SocketAddr,
    run: &[u8],
    spans: &[(usize, usize)],
) -> std::io::Result<usize> {
    use crate::transport::dgram::Span;
    use crate::transport::udp_batch::SendBatch;
    use std::os::fd::AsRawFd;
    use tokio::io::Interest;

    let all: Vec<Span> = spans
        .iter()
        .map(|(off, len)| Span::Staged {
            off: *off,
            len: *len,
        })
        .collect();
    let mut at = 0;
    while at < all.len() {
        socket.writable().await?;
        let chunk = &all[at..];
        let outcome = socket.try_io(Interest::WRITABLE, || {
            // A run GSO cannot take, or a kernel without it, falls back to the
            // batched syscall for the same datagrams.
            match SendBatch::send_gso(socket.as_raw_fd(), peer, run, chunk) {
                Ok(0) | Err(_) => SendBatch::send_spans(socket.as_raw_fd(), peer, run, chunk),
                Ok(n) => Ok(n),
            }
        });
        match outcome {
            Ok(0) => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::WriteZero,
                    "the socket accepted none of the datagrams",
                ));
            }
            // A partial `sendmmsg` is normal under memory pressure: the rest of
            // the run goes in the next pass, never as a silent loss.
            Ok(sent) => at += sent,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(e) => return Err(e),
        }
    }
    Ok(all.len())
}

/// The same, one datagram at a time (see the Linux version for the batched one).
///
/// It may answer fewer than `spans.len()`: a transient error stops the run, and
/// what did not leave is still the connection's to retransmit.
#[cfg(not(target_os = "linux"))]
async fn send_run(
    socket: &UdpSocket,
    peer: SocketAddr,
    run: &[u8],
    spans: &[(usize, usize)],
) -> std::io::Result<usize> {
    let mut posted = 0;
    for (off, len) in spans {
        match socket.send_to(&run[*off..*off + *len], peer).await {
            Ok(_) => posted += 1,
            // Stop the run rather than the lane (see `transient_udp_error`).
            Err(e) if transient_udp_error(&e) => {
                tracing::debug!("mhd send stopped early after {posted} datagrams: {e}");
                break;
            }
            Err(e) => return Err(e),
        }
    }
    Ok(posted)
}

/// The staging buffers one pump reuses between passes.
///
/// A pass stages a whole run — up to 45 KiB with the batch this carrier sends —
/// and allocating it per pass is a 64 KiB allocation, a page-faulting first
/// touch and a free, once per run. The buffers belong to the pump, so the run is
/// written into warm memory.
#[derive(Default)]
struct Staging {
    /// The run: every packet of this pass, laid end to end.
    run: Vec<u8>,
    /// Each packet's (offset, length) inside `run`.
    spans: Vec<(usize, usize)>,
}

impl Staging {
    fn new() -> Self {
        Self {
            run: Vec::with_capacity(SEND_RUN * super::wire::MAX_DATAGRAM),
            spans: Vec::with_capacity(SEND_RUN),
        }
    }

    fn clear(&mut self) {
        self.run.clear();
        self.spans.clear();
    }
}

/// Drain what the connection wants to say, in as few syscalls as the platform
/// allows.
///
/// One run per call on purpose: a flush that emptied a multi-megabyte send
/// buffer before reading its socket let acknowledgements pile up behind the
/// sends, and the first ack read afterwards jumped hundreds of packet numbers —
/// every one of them then classified lost, and the connection re-sent megabytes
/// the peer already had. The caller alternates a run with a non-blocking ack
/// drain, so send and acknowledgement progress together.
/// Once a second, the window itself: whether a lane that has fallen behind a
/// clean path is growing or sitting on one.
///
/// `phase` is `open` until the first loss and `additive` after it, returning to
/// exponential growth as `recover` only while the lane's evidence says the path
/// is not queueing; `loss_permille` is the share the last full evidence sample
/// saw. The numbers beside the phase are what say whether that is why a lane's
/// throughput is flat. The lane id is part of the line because four connections report
/// independently: without it the four series interleave and read as one that
/// oscillates.
#[expect(
    clippy::too_many_lines,
    reason = "one second of one lane, in one line: every field is read against the \
              others — window against flight, sent against acknowledged, growth \
              against the ceiling — so splitting it would destroy the correlation \
              that is the whole point of the instrument"
)]
fn report_window(shared: &Arc<Shared>) {
    if !crate::transport::stats::enabled() {
        return;
    }
    shared.with(|conn| {
        let now = Instant::now();
        if now.duration_since(conn.window_reported_at()).as_secs() < 1 {
            return;
        }
        conn.note_window_reported(now);
        let (cwnd, flight, phase, acked_since_growth) = conn.window_state();
        // Taken here rather than in a line of its own so the send/receive ledger and
        // the window describe one interval: a duplicate share computed over a
        // different second than the window it explains would be two measurements
        // pretending to be one.
        let ledger = conn.take_ledger();
        // What `flight` is compared against, and what is really waiting: the
        // three only agree when no re-sent range is being counted twice (see
        // `Conn::flight_and_buffered`).
        let (_, buffered, flight_packets) = conn.flight_and_buffered();
        let ceiling = conn.window_ceiling();
        // **Per lane.** This used to read the process-wide datagram counter, which
        // the first lane to report each second consumed — one lane printed 728 624
        // and another 1 937 in the same second. The question now is what *this*
        // lane's socket took, so both counts come from the connection.
        let (built, _) = crate::transport::stats::take_datagrams();
        let (posted_bytes, posted, posted_us) = conn.posted_rate(now);
        // This lane's own pass cycle, beside the numbers it explains: how many passes,
        // how many packets, and the microseconds of flush against the microseconds of
        // gap — so "how long is a pass here" and "how much of the second is it" are one
        // subtraction apart (§4.61).
        let cycle = format_cycle(&conn.take_passes(now));
        let received = crate::transport::stats::take_received_datagrams_per_s();
        // Inside the same `with` as everything else: a second `with` here would
        // take the same lock and deadlock the pump (which is exactly what it did).
        let (acks_applied_per_s, acks_attached_per_s) = conn.take_acks();
        let (issued, built_here) = conn.take_issued();
        let _ = crate::transport::stats::datagram_totals();
        let (posted_total, received_total) = conn.datagram_totals();
        let (numbers_seen, numbers_acked) = conn.number_counts();
        let (first_posted, first_seen) = conn.first_numbers();
        let own_below = conn.own_below();
        // The *receive* side of the same picture, once a second. The send side has
        // had a line since this file began and the receive side had none, so a
        // stream whose bytes arrived and whose reader never took them was
        // invisible: the stall line needs a *sender* with bytes it cannot post,
        // and in the wedge the sender is fine — the reader is not. `held` is what
        // the peer's credit paid for and nobody consumed, and `ready_ms` is how
        // long the oldest of it has been waiting.
        let backlog = conn.backlog();
        let (worst_stream, worst_ready_ms) = backlog
            .worst
            .and_then(|(id, _)| conn.ready_for(id, now).map(|waited| (id, waited)))
            .map_or((0, 0), |(id, waited)| {
                (id, u64::try_from(waited.as_millis()).unwrap_or(u64::MAX))
            });
        // **The tail's own reading.** `worst_ready_ms` above keys on the biggest
        // backlog, which in a mixed cell is bulk by construction; this one keys on
        // streams small enough to be interactive, and is the number the interactive
        // tail question actually needs (`HANDOFF-archive.md` §4.300).
        let (small_ready_stream, small_ready_ms, small_ready_bytes) = conn
            .small_ready_wait(now)
            .map_or((0, 0, 0), |(id, waited, bytes)| {
                (
                    id,
                    u64::try_from(waited.as_millis()).unwrap_or(u64::MAX),
                    bytes,
                )
            });
        // The stream that is furthest behind, once a second: at a stall the lane's
        // own numbers are healthy — nothing unsent, nothing unacknowledged — and the
        // question is which stream stopped and where its cursor sits. The stall line
        // carries this too, but it only fires on a *sender* with bytes it cannot
        // post, and the sealed striped stall has neither.
        let worst = conn.worst_stream();
        tracing::debug!(
            cycle = %cycle,
            datagrams = %format_datagrams(conn.datagram_counts()),
            live = conn.has_live_streams(),
            datagrams_total = %format_datagrams((posted_total, received_total)),
            worst_stream = worst.map_or(0, |w| w.id),
            worst_next = worst.map_or(0, |w| w.next),
            worst_written = worst.map_or(0, |w| w.written),
            worst_unsent = worst.map_or(0, |w| w.unsent),
            worst_retransmits = worst.map_or(0, |w| w.retransmits),
            worst_repairs = worst.map_or(0, |w| w.repairs_sent),
            worst_repair_at = worst.map_or(0, |w| w.repair_at),
            worst_repairs_pending = worst.map_or(0, |w| w.repairs_pending),
            worst_covering = worst.map_or(0, |w| w.covering),
            worst_tracked = worst.map_or(0, |w| w.tracked),
            worst_base = worst.map_or(0, |w| w.base),
            worst_handed_over = worst.map_or(0, |w| w.handed_over),
            last_ack_prefix = conn.last_ack_prefix(),
            inserted_total = conn.inserted_total(),
            recv_beyond_pieces = conn.beyond_frontier().0,
            recv_beyond_bytes = conn.beyond_frontier().1,
            built,
            worst_covering_number = worst.map_or(0, |w| w.covering_number),
            last_ack_below = conn.last_ack_marks().0,
            last_ack_bits = conn.last_ack_marks().1,
            last_ack_largest = conn.last_ack_marks().2,
            own_last_number = conn.last_number(),
            repairs_at_base = conn.repair_sides().0,
            repairs_above = conn.repair_sides().1,
            // Its own field: `repairs_at_base` counts every frontier repair, which
            // is the ordinary loss path, so the rescue's rate cannot be read out
            // of it (`HANDOFF-archive.md` §4.289).
            stall_rescues = conn.stall_rescues(),
            parked_writers = conn
                .parked_writers(now, std::time::Duration::from_millis(50))
                .0,
            parked_oldest_ms = conn
                .parked_writers(now, std::time::Duration::from_millis(50))
                .1,
            posted_datagrams_per_s = posted,
            // bytes per microsecond times eight **is** Mbit/s: a byte per
            // microsecond is 8 Mbit/s, so no further divisor. (The first version
            // divided by a million as well and printed zero on every lane for a
            // whole run — the kind of unit error this file now has a rule about.)
            posted_mbit_per_s = mbit_per_s(posted_bytes, posted_us),
            received_datagrams_per_s = received,
            own_below,
            first_posted = first_posted.unwrap_or(0),
            first_seen = first_seen.map_or(0, |(n, _)| n),
            first_seen_below = first_seen.map_or(0, |(_, b)| b),
            numbers_seen,
            numbers_acked,
            posted_total,
            received_total,
            numbers_issued_per_s = issued,
            numbers_built_per_s = built_here,
            acks_applied_per_s,
            acks_attached_per_s,
            lane = conn.wire_id(),
            role = if conn.is_dialer() { "client" } else { "server" },
            cwnd,
            flight,
            // The streams' own unacknowledged bytes, beside the table's: a
            // `flight` far above `buffered` is bytes counted twice, not bytes on
            // the wire (see `Conn::flight_and_buffered`).
            buffered,
            flight_packets,
            phase = phase.as_str(),
            // The loss share the recovery evidence judged, in permille: `1000`
            // until a full window's worth of evidence exists.
            loss_permille = conn.loss_permille(),
            acked_since_growth,
            // What this lane sent against what the peer confirmed, and why it
            // stopped: one field because they are read together and the line is
            // already the widest thing in the tree.
            ledger = %ledger,
            backlog_streams = backlog.streams,
            // **How many streams the lane holds at all**, which is the resource a
            // visitor's channel competes for: a pool of four lanes may carry a
            // ceiling of streams, and an open refused by that ceiling is refused
            // *without* a placement wait — measured as a visitor's dial refused for
            // three minutes while the pool read size 4 with no placement line and no
            // size change at all (`HANDOFF-archive.md` §4.322).
            streams = conn.stream_count(),
            // The frontier this end advertises, and the largest number it has seen:
            // a `below` that sits still while `largest` climbs pins every above it
            // and is the loop §4.343 found (`HANDOFF-archive.md` §4.344).
            // The queues an instance carries, beside the streams it holds: the one
            // family of numbers that is not measured anywhere and is the shape an
            // accumulation would take (`HANDOFF-archive.md` §4.357).
            inbound_len = conn.queue_sizes().0,
            finishing_len = conn.queue_sizes().1,
            opened_len = conn.queue_sizes().2,
            live_gt_1s = conn.live_ages().0,
            live_gt_10s = conn.live_ages().1,
            live_gt_60s = conn.live_ages().2,
            half_open_len = conn.queue_sizes().3,
            oldest_opened_ms = conn.oldest_opened_ms(),
            opened_abandoned = conn.opened_flags().0,
            opened_local_fin = conn.opened_flags().1,
            opened_peer_fin = conn.opened_flags().2,
            opened_never_used = conn.opened_flags().3,
            opened_here = conn.opened_here(),
            // Which call site dialled, totalled. `open` is the plain visitor path;
            // anything else that shows up here is a second dialler (§4.376).
            opens_open = conn.opens_by_tag().get("open").copied().unwrap_or(0),
            opens_striped = conn.opens_by_tag().get("striped").copied().unwrap_or(0),
            opens_other = conn.opens_by_tag().len().saturating_sub(2),
            prologue_failed = crate::transport::stats::prologue_failed(),
            prologue_stalled = crate::transport::stats::prologue_stalled(),
            open_stripe_stalled = crate::transport::stats::open_stripe_stalled(),
            open_plain_stalled = crate::transport::stats::open_plain_stalled(),
            ack_below = conn.ack_frontier().1,
            ack_largest = conn.ack_frontier().0,
            // The oldest resident and why it is still there, beside the count: a
            // full lane is `streams=` alone, and which population filled it is this
            // (`HANDOFF-archive.md` §4.328).
            oldest_stream_ms = conn
                .oldest_stream(now)
                .map_or(0, |(_, age, _, _)| {
                    u64::try_from(age.as_millis()).unwrap_or(u64::MAX)
                }),
            oldest_abandoned = conn.oldest_stream(now).is_some_and(|(_, _, a, _)| a),
            oldest_fin_sent = conn.oldest_stream(now).is_some_and(|(_, _, _, f)| f),
            backlog_bytes = backlog.total,
            worst_stream,
            worst_ready_ms,
            small_ready_stream,
            small_ready_ms,
            small_ready_bytes,
            // The ceiling the window is actually allowed to reach, and the
            // round trip it is derived from: a queue that inflates the estimate
            // would raise its own ceiling, and that feedback has to be visible
            // in the same line as the number it moves.
            ceiling,
            // The session's current datagram size: a lane on a 1 280-byte path
            // reports 1 232 here beside the ceiling it shrank from.
            datagram = conn.max_datagram(),
            srtt_us = conn
                .smoothed_rtt()
                .map_or(0, |rtt| u64::try_from(rtt.as_micros()).unwrap_or(u64::MAX)),
            "mhd window"
        );
    });
}

/// Bytes over an interval, as Mbit/s: a byte per microsecond is 8 Mbit/s.
///
/// Its own function after the first version divided by a further million and printed
/// zero on every lane for a whole run (HANDOFF §4.57) — the arithmetic is stated once,
/// here, with the unit in the name.
fn mbit_per_s(bytes: u64, us: u64) -> u64 {
    bytes.saturating_mul(8).checked_div(us).unwrap_or(0)
}

/// One lane's pass cycle, rendered for the window line.
///
/// A string rather than five fields because `report_window` is at its line budget and
/// because the four numbers are read together: passes, packets, and the microseconds of
/// flush against the microseconds of gap, normalised per 1 000 µs of interval so two
/// lanes with different interval lengths can be compared (HANDOFF §4.61).
/// A lane's datagram counters, rendered for the window line.
///
/// One string for the same reason `format_cycle` is: `report_window` is at its line
/// budget, and the two numbers are read together — a lane that receives more than it
/// sends is a lane whose peer is doing the work, which is the first thing to check when
/// a datagram service looks asymmetrical.
fn format_datagrams((out, incoming): (u64, u64)) -> String {
    format!("sent={out} received={incoming}")
}

fn format_cycle(passes: &[u64; 14]) -> String {
    let [
        count,
        packets,
        flush_us,
        gap_us,
        interval_us,
        gap_max,
        gap_slow,
        yield_us,
        copy_us,
        copies,
        copy_bytes,
        pick_us,
        record_us,
        advance_us,
    ] = *passes;
    if interval_us == 0 {
        return "n/a".to_owned();
    }
    let per_1000 = |us: u64| {
        us.saturating_mul(1000)
            .checked_div(interval_us)
            .unwrap_or(0)
    };
    // **Both the raw and the normalised form.** Reconstructing one from the other is
    // where this file's arithmetic has slipped four times: the raw microseconds and the
    // pass count give `flush µs per pass` directly, and that is the same quantity the
    // process-wide `PUMP_FLUSH` histogram reports — the number that decides whether the
    // pump is busy or parked (HANDOFF §4.61).
    let per_pass = flush_us.checked_div(count).unwrap_or(0);
    // The gap's tail, and how much of the gap is the yield itself: a gap that is mostly
    // yield is the runtime handing the worker elsewhere, and one that is not is the pump
    // not being polled at all (HANDOFF §4.62).
    let slow_share = gap_slow.saturating_mul(100).checked_div(count).unwrap_or(0);
    format!(
        "n={count} packets={packets} flush_raw={flush_us}us flush_per_pass={per_pass}us \
         flush={}us/1000 gap_raw={gap_us}us gap={}us/1000 gap_max={gap_max}us gap_slow={gap_slow}\
         ({slow_share}%) yield_raw={yield_us}us copy_raw={copy_us}us copies={copies} \
         copy_bytes={copy_bytes} pick_raw={pick_us}us record_raw={record_us}us advance_raw={advance_us}us of {interval_us}us",
        per_1000(flush_us),
        per_1000(gap_us),
    )
}

/// Stamp *when* a run left, not only how long the socket took to accept it.
///
/// `note_post` answers "was the socket blocked", which is a duration inside one
/// pass; it cannot answer "was this pass late", because a pass that posts 64
/// bytes 21 ms after the writer asked for them still took microseconds once it
/// ran. Joined to the writer's own epoch stamp this is the leg between *queued*
/// and *on the wire* (`HANDOFF-archive.md` §4.100).
///
/// Only a small run is stamped: a request/response lane posts one or two
/// datagrams per pass, while a bulk lane posts a full run per pass and would turn
/// this into a line per 45 KiB — the volume would distort what it measures. Gated
/// on the stats switch like everything else here.
///
/// Its own function because `flush` is at the lint's line budget, and because the
/// measurement is one idea rather than a step of the pass.
fn note_run_posted(sampled: bool, sent: usize) {
    if sampled && sent <= 2 {
        tracing::debug!(
            datagrams = sent,
            at_us = crate::transport::stats::epoch_us(),
            "mhd pump posted a run"
        );
    }
}

/// End a lane that has stopped delivering, so the pool replaces it.
///
/// The invariant is [`Conn::stalled_to_death`]'s; this is its only caller, on
/// every pass. A lane that holds bytes whose acknowledged prefix has not moved for
/// fifteen seconds cannot serve anything the layer above sends it — whether its
/// wire is silent or busy with repairs — and the one repair that works is a
/// different lane, which means ending this connection, because the pool replaces
/// what it loses and keeps what it holds. Leaving it open is the worse failure: it
/// stays in the claim's member set (so the claim looks healthy), it accepts writes
/// (so the sender looks fine), and it answers keepalives (so the peer is proved
/// alive) while every visitor that arrives through it is dropped. That is the
/// five-minute refusal of `HANDOFF-archive.md` §4.552.
///
/// `DEBUG`, like the per-stream wedge reset beside it: this is a lane deciding it
/// cannot make progress, one connection's business, and a healthy run has none.
fn end_a_lane_that_stopped_delivering(shared: &Arc<Shared>) {
    let Some(quiet) = shared.with(|conn| conn.stalled_to_death(Instant::now())) else {
        return;
    };
    let lane = shared.with(|conn| conn.wire_id());
    shared.with(|conn| conn.close(ResetCode::Aborted));
    tracing::debug!(
        lane,
        quiet_ms = u64::try_from(quiet.as_millis()).unwrap_or(u64::MAX),
        "mhd lane ended: it held bytes and put none of them on the wire"
    );
}

/// One line when a pass finds a stream that has been holding the wire back.
///
/// Its own function because `flush` is at the lint's line budget, and because the
/// fields answer one question rather than describing a step of the pass: which
/// stream, why, and — since `HANDOFF-archive.md` §4.107 — whether the numbers this end
/// waits for can still be named by the peer's acknowledgement block at all.
fn log_stall(shared: &Arc<Shared>) {
    let Some(stall) = shared.with(|conn| conn.stall_report(Instant::now())) else {
        return;
    };
    let credit_blocked = shared.with(|conn| conn.credit_blocked());
    // **The two numbers the search for the l3 stall was blind without**: how
    // much of the writer's ceiling is left, and whether the frozen frontier has
    // a recovery record under it at all (`recovery.covering` exists for exactly
    // that question — "a frontier with no record under it can never move
    // again"). Both were already computed for the worst stream; only the line
    // did not say them.
    let buffer_left = shared.with(|conn| conn.buffer_left());
    // **Why nothing was built.** A stall line says bytes are waiting; only this
    // says which admission refused them, which is the difference between "the
    // peer's credit is spent" and "there was nothing this pass could send".
    let none_reason = shared.with(|conn| conn.none_reason());
    // **The lane, because a stall line without one cannot be paired with the other
    // end.** Reading these fields beside a window line from a *different* lane is
    // exactly the mistake that made "this end receives nothing" look true for a
    // minute (`HANDOFF-archive.md` §4.109).
    let lane = shared.with(|conn| conn.wire_id());
    tracing::debug!(
        lane,
        unsent_ms = stall.unsent_ms,
        unacked_ms = stall.unacked_ms,
        credit_blocked,
        backlog_streams = stall.backlog.streams,
        backlog_worst_stream = stall.backlog.worst.map_or(0, |(id, _)| id),
        backlog_worst_bytes = stall.backlog.worst.map_or(0, |(_, held)| held),
        backlog_bytes = stall.backlog.total,
        worst_stream = stall.worst.map_or(0, |w| w.id),
        worst_stream_unsent = stall.worst.map_or(0, |w| w.unsent),
        worst_stream_retransmits = stall.worst.map_or(0, |w| w.retransmits),
        worst_stream_next = stall.worst.map_or(0, |w| w.next),
        worst_stream_written = stall.worst.map_or(0, |w| w.written),
        worst_stream_reset = stall.worst.is_some_and(|w| w.reset),
        worst_repair_at = stall.worst.and_then(|w| w.repair).map_or(0, |(at, _)| at),
        worst_repair_len = stall.worst.and_then(|w| w.repair).map_or(0, |(_, len)| len),
        worst_repaired = stall.worst.map_or(0, |w| w.repairs_sent),
        worst_repairs_pending = stall.worst.map_or(0, |w| w.repairs_pending),
        worst_base = stall.worst.map_or(0, |w| w.base),
        worst_handed_over = stall.worst.map_or(0, |w| w.handed_over),
        // Whether the frozen frontier can still be named by any record.
        worst_covering = stall.worst.map_or(0, |w| w.covering),
        worst_tracked = stall.worst.map_or(0, |w| w.tracked),
        worst_covering_number = stall.worst.map_or(0, |w| w.covering_number),
        buffer_left,
        none_reason,
        // The two ends' frontiers side by side: what this end tells the peer,
        // and the numbers this end is still waiting for. A flight number more
        // than 64 below the peer's `largest` can never be named again, which is
        // the difference between "not acknowledged yet" and "cannot be
        // acknowledged" (`HANDOFF-archive.md` §4.107).
        recv_below = stall.recv_below,
        recv_largest = stall.recv_largest,
        recv_prefix = stall.recv_prefix,
        recv_stream = stall.recv_stream,
        flight_oldest = stall.flight_numbers.map_or(0, |(a, _)| a),
        flight_newest = stall.flight_numbers.map_or(0, |(_, b)| b),
        "mhd stalled: bytes waiting"
    );
}

/// The token bucket that turns the connection's window into a rate.
///
/// The window bounds what may be *in flight*; nothing bounded the burst, so a
/// pass posted forty-four datagrams and the next pass followed immediately for as
/// long as bytes were queued. On a hop whose queue is a fraction of the window
/// that is a flood: the queue is over capacity, and every packet that is not the
/// flood — the control channel's on the same device, above all — is dropped
/// behind it (`HANDOFF.md` §4 I.2).
///
/// One bucket per lane, refilled with [`crate::transport::mhd::conn::Conn::pacing_rate`]
/// and spent by the bytes actually posted. Its capacity is a millisecond of that
/// rate (see `pacing_burst`), so an idle lane may still start with a burst and a
/// saturated one posts exactly its rate.
#[derive(Default)]
struct Pacer {
    /// What may be posted now, in bytes.
    tokens: u64,
    /// When the tokens were last topped up; `None` until the first take, which is
    /// what lets the first pass of a lane run without waiting a token interval.
    at: Option<Instant>,
}

impl Pacer {
    /// Top up and answer what may be posted now.
    fn take(&mut self, now: Instant, rate: u64, burst: u64) -> u64 {
        let Some(at) = self.at else {
            self.at = Some(now);
            self.tokens = burst;
            return self.tokens;
        };
        let elapsed = now.saturating_duration_since(at);
        if !elapsed.is_zero() {
            let added = rate.saturating_mul(u64::try_from(elapsed.as_micros()).unwrap_or(u64::MAX))
                / 1_000_000;
            self.tokens = self.tokens.saturating_add(added).min(burst);
            self.at = Some(now);
        }
        self.tokens
    }

    /// Empty the bucket to `budget`: a lane that does not need spacing spends as it
    /// always did.
    fn reset(&mut self, budget: u64) {
        self.tokens = budget;
        self.at = Some(Instant::now());
    }

    /// Account for what a pass actually posted.
    fn spend(&mut self, bytes: u64) {
        self.tokens = self.tokens.saturating_sub(bytes);
    }

    /// How long until `needed` more bytes may be posted, at `rate`.
    ///
    /// Never zero: a caller that asked is short of at least one packet, and a zero
    /// sleep would spin the pump on a socket it cannot use yet.
    fn wait_for(&self, needed: u64, rate: u64) -> std::time::Duration {
        let missing = needed.saturating_sub(self.tokens);
        let us = missing.saturating_mul(1_000_000) / rate.max(1);
        std::time::Duration::from_micros(us.max(50))
    }
}

async fn flush(
    socket: &UdpSocket,
    peer: SocketAddr,
    shared: &Arc<Shared>,
    staging: &mut Staging,
    limit: usize,
) -> std::io::Result<(usize, u64)> {
    let Staging { run, spans } = staging;
    // The per-pass clock is for the window line only; with the stats switch off
    // there is no line to feed and no lock to take for it.
    let pass = crate::transport::stats::enabled().then(std::time::Instant::now);
    let build = crate::transport::stats::Timing::start(crate::transport::stats::enabled());
    // **One lock per run, not one per packet.** The connection is shared with
    // the stream writers and readers, and a bulk lane built 44 packets a pass
    // with a blocking mutex acquisition before each: gprofng priced the
    // contention at 17 % of the server's CPU inclusive in `lock_slow` (13 % of
    // that in `sched_yield` inside it) at 3.4 Gbit/s on `bulk-1`. The run is
    // the unit the socket takes anyway, so it is the natural critical section.
    shared.with(|conn| {
        while spans.len() < limit {
            let now = Instant::now();
            let off = run.len();
            let sampled =
                crate::transport::stats::enabled() && crate::transport::stats::PHASES.timing();
            let call = crate::transport::stats::Timing::start(sampled);
            let filled = conn.poll_transmit(now, run);
            call.stop(&crate::transport::stats::PHASES.tx_call);
            let Some(len) = filled else {
                break;
            };
            spans.push((off, len));
            crate::transport::stats::note_built(1);
        }
    });
    build.stop(&crate::transport::stats::PHASES.tx_build);
    // How many packets this pass built before the connection answered `None`: the
    // companion to `note_none_reason`, and together they say whether a pass ends on
    // the run's cap, on a budget, or on the walk finding nothing (§4.58).
    crate::transport::stats::note_pass_built(spans.len());
    // **Per lane**, from inside `flush` itself: the process-wide line cannot be divided
    // by a lane count the measurement does not justify (§4.60), and this is the same
    // number attached to the connection that owns it.
    if let Some(pass) = pass {
        shared.with(|conn| conn.note_pass(spans.len(), pass.elapsed()));
    }
    // **Before the empty-pass return.** A wedged lane is exactly the pass that
    // builds nothing, and it is the pass this check exists for: reaching it only
    // on the passes that did build something would leave the verdict to the
    // keepalive's cadence.
    end_a_lane_that_stopped_delivering(shared);
    if spans.is_empty() {
        // Nothing was built. Two causes look identical from outside and are
        // fixed in different places: the state machine refused every packet (a
        // budget), or the pump never ran (a lost wake-up or a starved task).
        // This line is the discriminator, and it is gated on the switch.
        log_stopped_with_bytes_queued(shared);
        if let Some(pass) = pass {
            shared.with(|conn| conn.note_pass(0, pass.elapsed()));
        }
        return Ok((0, 0));
    }
    post_run(socket, peer, shared, run, spans).await
}

/// Put one built run on the wire and book it.
///
/// Shared by the two ways a run is posted: `flush`'s inline path (the dialing
/// pump and a closing lane) and the sender pump's pipeline.
async fn post_run(
    socket: &UdpSocket,
    peer: SocketAddr,
    shared: &Arc<Shared>,
    run: &[u8],
    spans: &[(usize, usize)],
) -> std::io::Result<(usize, u64)> {
    let posting = crate::transport::stats::Timing::start(crate::transport::stats::enabled());
    // `send_run` waits on `socket.writable()` before each chunk it posts, and
    // that wait is the one place a pass can block for an unbounded time: a lane
    // whose bulk stream has filled the socket's send buffer makes every later
    // packet — an opening stream's handshake included — queue behind it. Nothing
    // else in the pump charges that time, so it is measured here.
    let sampled = crate::transport::stats::enabled();
    let before_wait = Instant::now();
    // What the kernel took, not what was built: a run a transient error stopped
    // early leaves the rest to the retransmission timer, and the instruments,
    // the pacer and `note_sent` are charged with what actually left.
    let sent = send_run(socket, peer, run, spans).await?;
    let bytes: usize = spans.iter().take(sent).map(|(_off, len)| *len).sum();
    crate::transport::stats::note_posted(sent);
    shared.with(|conn| conn.note_posted(sent, bytes));
    // The whole distribution, not only the extreme: a ten-millisecond post is
    // invisible to a hundred-millisecond bar, and ten milliseconds is the same
    // order as the arrival latency this pump is being measured for. Every pass
    // contributes one sample, gated on the switch.
    let posted = before_wait.elapsed();
    crate::transport::stats::note_post(posted);
    note_run_posted(sampled, sent);
    if sampled && posted >= std::time::Duration::from_millis(100) {
        let blocked = socket
            .try_io(tokio::io::Interest::WRITABLE, || Ok(()))
            .is_err();
        tracing::debug!(
            posted_us = u64::try_from(posted.as_micros()).unwrap_or(u64::MAX),
            datagrams = sent,
            still_blocked = blocked,
            "mhd pump waited on the socket"
        );
    }
    posting.stop(&crate::transport::stats::PHASES.tx_send);
    crate::transport::stats::sent_run(sent, bytes);
    report_window(shared);
    log_stall(shared);
    for _ in 0..sent {
        shared.note_sent();
    }
    // Wake the readers on every pass, not only when a receive batch lands.
    // A reader that missed its wake-up is otherwise parked until the pump's own
    // timer — and the chain measured on the soak is exactly that: a client
    // reader holding a megabyte unread, its advertised credit therefore frozen,
    // the server blocked on `credit_blocked` with sixteen megabytes queued, the
    // forwarding connections never finishing, and the pool filling to its
    // ceiling until it refuses a visitor. `wake_readers` on an empty list is a
    // `mem::take` of nothing, so a pass that has nothing to wake costs a branch.
    shared.wake_readers();
    Ok((sent, u64::try_from(bytes).unwrap_or(u64::MAX)))
}

/// The same, one datagram at a time: at most one batch's worth of reads per
/// call, and one wake-up per drain rather than one per datagram.
#[cfg(not(target_os = "linux"))]
fn drain_ready(socket: &UdpSocket, batch: &mut Batch, shared: &Arc<Shared>, peer: SocketAddr) {
    let mut datagrams = 0usize;
    let mut bytes = 0usize;
    // The batched twin takes one batch per call, and for the same reason this
    // stops at one batch's worth: a drain that ran until the socket was empty
    // could outlast the lane's own timers on a saturated inbound direction.
    // Whatever is left is read by the pump's next pass.
    for _ in 0..SEND_RUN {
        match socket.try_recv_from(&mut batch.buf) {
            Ok((len, from)) => {
                if from != peer {
                    continue;
                }
                datagrams += 1;
                bytes += len;
                let now = Instant::now();
                shared.with(|conn| {
                    let _ = conn.on_datagram(now, &batch.buf[..len]);
                });
            }
            Err(_) => break,
        }
    }
    // Once per drain, as the batched twin does once per batch: a wake-up
    // schedules the reader task, and one per datagram is one scheduler call
    // per 1.4 KiB to hand out the same bytes.
    wake_touched(shared);
    shared.wake_writers();
    shared.wake_streams();
    if crate::transport::stats::enabled() && datagrams > 0 {
        crate::transport::stats::received_run(datagrams, bytes);
    }
}

/// What one receive batch hands the opener: the batch itself (its region is
/// opened in place), the frames to open and where to answer.
#[cfg(target_os = "linux")]
type OpenWork = (
    crate::transport::udp_batch::RecvBatch,
    Vec<OpenJob>,
    tokio::sync::oneshot::Sender<(crate::transport::udp_batch::RecvBatch, Vec<bool>)>,
);

/// The thread that opens a receive batch's sealed payloads **in place**.
///
/// The mirror of the sender's [`Sealer`]: the AES-GCM open of a received datagram
/// (~0.8 µs of the ~1.5 µs the pump spends on one) needs no connection state, so
/// it runs on its own thread while the pump applies the batch received before
/// this one. One per dialing pump, started on the first batch worth deferring; a
/// thread that fails to spawn leaves `None` and the pump applies every batch
/// inline, exactly as before.
#[cfg(target_os = "linux")]
struct Opener {
    jobs: std::sync::mpsc::Sender<OpenWork>,
}

#[cfg(target_os = "linux")]
impl Opener {
    fn start() -> Option<Self> {
        let (jobs, rx) = std::sync::mpsc::channel::<OpenWork>();
        std::thread::Builder::new()
            .name("mhd-open".to_owned())
            .spawn(move || {
                while let Ok((mut batch, jobs, answer)) = rx.recv() {
                    let flags = open_jobs(batch.region_mut(), &jobs);
                    let _ = answer.send((batch, flags));
                }
            })
            .ok()
            .map(|_| Self { jobs })
    }
}

/// One receive batch the opener is holding.
#[cfg(target_os = "linux")]
struct PendingBatch {
    /// The batch comes back through this, with one flag per job.
    answer: tokio::sync::oneshot::Receiver<(crate::transport::udp_batch::RecvBatch, Vec<bool>)>,
    /// The datagram indices the opener was asked to open, in job order.
    opened: Vec<usize>,
    /// The receive instant the batch's datagrams are applied at.
    now: Instant,
    /// The peer the batch came from.
    peer: SocketAddr,
}

/// The Linux receive pipeline: the batch buffer, the opener, and the batch the
/// opener is holding while the pump applies the one before it.
#[cfg(target_os = "linux")]
struct RxInner {
    /// The buffer the next `recvmsg` fills.
    batch: crate::transport::udp_batch::RecvBatch,
    /// The buffer the opener last gave back.
    spare: Option<crate::transport::udp_batch::RecvBatch>,
    opener: Option<Opener>,
    /// A spawn that failed once is not retried on every batch.
    opener_failed: bool,
    pending: Option<PendingBatch>,
}

#[cfg(target_os = "linux")]
impl RxInner {
    fn new_batch() -> crate::transport::udp_batch::RecvBatch {
        crate::transport::udp_batch::RecvBatch::new(SEND_RUN, 2048)
    }

    fn new() -> Self {
        Self {
            batch: Self::new_batch(),
            spare: None,
            opener: None,
            opener_failed: false,
            pending: None,
        }
    }

    /// Read one batch, plan it, and either hand it to the opener or apply it.
    /// Answers the datagrams it carried (0 when the socket had none ready).
    async fn one_batch(
        &mut self,
        socket: &UdpSocket,
        shared: &Arc<Shared>,
        peer: SocketAddr,
    ) -> std::io::Result<usize> {
        use std::os::fd::AsRawFd;
        use tokio::io::Interest;
        let received =
            match socket.try_io(Interest::READABLE, || self.batch.recv(socket.as_raw_fd())) {
                Ok(count) => count,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => 0,
                Err(e) => return Err(e),
            };
        if received == 0 {
            return Ok(0);
        }
        let now = Instant::now();
        // **One lock for the whole batch's plan.** Which sealed frames this
        // connection can open is a question about its stream table; answering it
        // for the batch takes the lock once, not once a datagram.
        let jobs = {
            let region = self.batch.region();
            let spans = self.batch.spans();
            shared.with(|conn| conn.plan_opens(spans, region))
        };
        if jobs.is_empty() {
            // Nothing to open off the pump — a plain lane, a control frame, a
            // stream this end has no key for yet. The batch before this one is
            // applied first, so arrival order holds either way.
            self.finish(shared).await;
            self.apply_inline(now, shared, peer);
            return Ok(received);
        }
        let opened: Vec<usize> = jobs.iter().map(|job| job.index).collect();
        if self.opener.is_none() && !self.opener_failed {
            self.opener = Opener::start();
            self.opener_failed = self.opener.is_none();
        }
        // Hand this batch over **before** awaiting the previous one: the opener
        // opens this batch while the pump applies what it already finished.
        let taking = std::mem::replace(
            &mut self.batch,
            self.spare.take().unwrap_or_else(Self::new_batch),
        );
        let (answer, wait) = tokio::sync::oneshot::channel();
        let work = (taking, jobs, answer);
        let sent = match self.opener.as_ref() {
            Some(thread) => thread.jobs.send(work),
            None => Err(std::sync::mpsc::SendError(work)),
        };
        match sent {
            Ok(()) => {
                self.finish(shared).await;
                self.pending = Some(PendingBatch {
                    answer: wait,
                    opened,
                    now,
                    peer,
                });
            }
            Err(e) => {
                // The opener is gone: put the batch back and apply it inline.
                self.batch = e.0.0;
                self.finish(shared).await;
                self.apply_inline(now, shared, peer);
            }
        }
        Ok(received)
    }

    /// Wait for the batch the opener is holding and apply it in arrival order.
    async fn finish(&mut self, shared: &Arc<Shared>) {
        let Some(pending) = self.pending.take() else {
            return;
        };
        let Ok((batch, flags)) = pending.answer.await else {
            // The opener died holding the batch. Nothing in it was applied; the
            // peer's own recovery re-sends what it never got acknowledged.
            shared.note_failure("the opener dropped a receive batch".to_owned());
            return;
        };
        let mut datagrams = 0usize;
        let mut bytes = 0usize;
        let mut opens = 0usize;
        // **One lock for the batch**, as the plan took one: a datagram's apply is
        // a handful of microseconds, and a lock per datagram was forty a batch.
        shared.with(|conn| {
            for (index, (from, data)) in batch.iter().enumerate() {
                if from != pending.peer {
                    continue;
                }
                datagrams += 1;
                bytes += data.len();
                let planned = pending.opened.get(opens).is_some_and(|at| *at == index);
                if planned {
                    let ok = flags.get(opens).copied().unwrap_or(false);
                    opens += 1;
                    if ok {
                        let _ = conn.on_opened(pending.now, data);
                        continue;
                    }
                    // A tag that did not verify: fall through to the inline path,
                    // which fails and counts the refusal exactly as it always did.
                }
                let _ = conn.on_datagram(pending.now, data);
            }
        });
        report_read(datagrams, bytes);
        self.spare = Some(batch);
    }

    /// Apply the batch in `self.batch` as it stands, through the inline path.
    fn apply_inline(&mut self, now: Instant, shared: &Arc<Shared>, peer: SocketAddr) {
        let mut datagrams = 0usize;
        let mut bytes = 0usize;
        shared.with(|conn| {
            for (from, data) in self.batch.iter() {
                if from != peer {
                    continue;
                }
                datagrams += 1;
                bytes += data.len();
                let _ = conn.on_datagram(now, data);
            }
        });
        report_read(datagrams, bytes);
    }
}

/// The books both receive paths keep: the per-pass receive instrument and the
/// read count the cadence line publishes.
fn report_read(datagrams: usize, bytes: usize) {
    if datagrams == 0 {
        return;
    }
    if crate::transport::stats::enabled() {
        crate::transport::stats::received_run(datagrams, bytes);
    }
    PUMP_READ.fetch_add(
        u64::try_from(datagrams).unwrap_or(u64::MAX),
        std::sync::atomic::Ordering::Relaxed,
    );
}

/// A dialing pump's receive side.
///
/// On Linux it is a pipeline, the mirror of the sender's seal pipeline: the pump
/// plans a received batch under the connection lock (which sealed frames this
/// connection can open against a key it already holds), an `mhd-open` thread
/// opens them in place in the receive buffer, and the pump applies the batch
/// received before the current one — so the AES-GCM open, the one part of the
/// receive path that needs no connection state, runs while the pump does the
/// rest of its work. Measured on `bulk-1` before it, the open was ~0.8 µs of the
/// ~1.5 µs a datagram cost the pump, in the task that was the cell's ceiling
/// (`HANDOFF.md`, goal rounds 3–4).
///
/// Elsewhere, and for any batch with nothing to open, the path is unchanged.
struct Rx {
    #[cfg(target_os = "linux")]
    inner: RxInner,
    #[cfg(not(target_os = "linux"))]
    batch: Batch,
}

impl Rx {
    fn new() -> Self {
        #[cfg(target_os = "linux")]
        {
            Self {
                inner: RxInner::new(),
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            Self {
                batch: Batch::new(),
            }
        }
    }

    /// Read what the socket has **now**: the pass that just sent work reads a
    /// batch so a peer's acknowledgement is applied before the next run is built.
    async fn after_send(
        &mut self,
        socket: &UdpSocket,
        shared: &Arc<Shared>,
        peer: SocketAddr,
    ) -> std::io::Result<()> {
        #[cfg(target_os = "linux")]
        {
            let _ = self.inner.one_batch(socket, shared, peer).await?;
            self.inner.finish(shared).await;
            Ok(())
        }
        #[cfg(not(target_os = "linux"))]
        {
            drain_ready(socket, &mut self.batch, shared, peer);
            Ok(())
        }
    }

    /// Read everything the socket has ready, after its readiness edge resolved.
    async fn after_readable(
        &mut self,
        socket: &UdpSocket,
        shared: &Arc<Shared>,
        peer: SocketAddr,
    ) -> std::io::Result<()> {
        #[cfg(target_os = "linux")]
        {
            loop {
                let read = self.inner.one_batch(socket, shared, peer).await?;
                if read == 0 {
                    break;
                }
                // One unit per batch, as the receive loop always did: a lane whose
                // socket never empties must not hold its worker until the peer
                // stops (see `receive`).
                tokio::task::consume_budget().await;
            }
            self.inner.finish(shared).await;
            Ok(())
        }
        #[cfg(not(target_os = "linux"))]
        {
            receive(socket, &mut self.batch, &PUMP_READ, |from, data| {
                if from != peer {
                    return;
                }
                let now = Instant::now();
                shared.with(|conn| {
                    let _ = conn.on_datagram(now, data);
                });
            })
            .await
        }
    }
}

/// The receive side: **drain the socket**, one batched read at a time.
///
/// `batch.recv` performs exactly one `recvmsg`, so a single call takes one
/// datagram — or one GRO run — however many the socket is holding. Calling it
/// once per wake-up therefore caps a reader at its own loop rate, and that cap was
/// the striped stall: the listener was woken about 690 times a second, took one
/// datagram each time, and the kernel dropped 97 % of a direction that arrived at
/// ten times that rate (`HANDOFF-archive.md` §4.114).
///
/// So one wake-up reads until the socket is empty. A `WouldBlock` ends the drain
/// and — because it comes out of `try_io` — clears the cached readiness, which is
/// what makes the next `readable()` wait for a real edge instead of spinning.
#[cfg(target_os = "linux")]
async fn receive(
    socket: &UdpSocket,
    batch: &mut crate::transport::udp_batch::RecvBatch,
    reads: &std::sync::atomic::AtomicU64,
    mut on_datagram: impl FnMut(std::net::SocketAddr, &[u8]),
) -> std::io::Result<()> {
    use std::os::fd::AsRawFd;
    use tokio::io::Interest;
    socket.readable().await?;
    loop {
        match socket.try_io(Interest::READABLE, || batch.recv(socket.as_raw_fd())) {
            // A read that carried nothing is not progress: stop draining.
            Ok(0) => return Ok(()),
            Ok(_) => {
                let mut datagrams = 0usize;
                let mut bytes = 0usize;
                for (from, data) in batch.iter() {
                    datagrams += 1;
                    bytes += data.len();
                    on_datagram(from, data);
                }
                if crate::transport::stats::enabled() {
                    crate::transport::stats::received_run(datagrams, bytes);
                }
                reads.fetch_add(
                    u64::try_from(datagrams).unwrap_or(u64::MAX),
                    std::sync::atomic::Ordering::Relaxed,
                );
                // A socket that never empties would otherwise hold this task
                // and its runtime worker until the peer stops: `try_io` is
                // synchronous and does not touch the cooperative budget.
                // One unit per batch lets the scheduler reclaim the worker at
                // Tokio's normal fairness interval (once per 128 batches)
                // instead of letting one lane's receive loop starve timers and
                // small control traffic on a saturated host.
                tokio::task::consume_budget().await;
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => return Ok(()),
            Err(e) => return Err(e),
        }
    }
}

/// The same, one datagram at a time.
#[cfg(not(target_os = "linux"))]
async fn receive(
    socket: &UdpSocket,
    batch: &mut Batch,
    reads: &std::sync::atomic::AtomicU64,
    mut on_datagram: impl FnMut(std::net::SocketAddr, &[u8]),
) -> std::io::Result<()> {
    loop {
        let (len, from) = match socket.recv_from(&mut batch.buf).await {
            Ok(read) => read,
            // Nothing was received, so there is nothing to report: wait for the
            // next datagram rather than ending the lane (see
            // `transient_udp_error`).
            Err(e) if transient_udp_error(&e) => {
                tracing::debug!("mhd receive ignored a transient error: {e}");
                continue;
            }
            Err(e) => return Err(e),
        };
        on_datagram(from, &batch.buf[..len]);
        // The same two books the batched path keeps, one datagram at a time: the
        // per-pass receive instrument and the cadence line's read count. Without
        // them a non-Linux host reads as one that receives nothing.
        if crate::transport::stats::enabled() {
            crate::transport::stats::received_run(1, len);
        }
        reads.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        return Ok(());
    }
}

/// Why the pump's wait ended.
#[derive(Clone, Copy)]
enum Wake {
    /// Something new is queued: go round and flush it.
    Signal,
    /// The connection's timer fired: run its expiry.
    Timer,
    /// The connection ended.
    Closed,
}

/// How long a pump with live streams may sleep without looking at its socket.
///
/// **A bound on a recovery cost, not a fix for its cause.** A lone datagram
/// arriving on a parked pump is sometimes not seen until the pump's own timer
/// fires, and that timer is the retransmission deadline: 20 ms with one packet in
/// flight. Measured on loopback (`HANDOFF-archive.md` §4.101), the boundary is exact — a
/// 1 349-byte request (one datagram) stalls 19–23 times in 120, and a 1 350-byte
/// request (two datagrams) never does, because a second datagram is a second
/// readiness edge and one of them is always seen.
///
/// So the pump is given a ceiling on how wrong its wake-up may be. One millisecond
/// is 2 % of the 50 ms arrival budget and two orders below the 20 ms it replaces,
/// and it costs a wake-up per millisecond **only while a stream is open**: a lane
/// with nothing on it has no visitor to be late for, and keeps waiting for the
/// keepalive as it always did. Bulk lanes never reach this bound at all — they
/// are always sending, so they never park.
///
/// The alternative was to find the lost edge inside `tokio`'s readiness
/// bookkeeping. That search is worth doing, but it must not gate the latency of
/// every visitor while it happens.
const READ_POLL: Duration = Duration::from_millis(1);

/// Wait for whichever of the three reasons to look again comes first.
async fn wait(shared: &Arc<Shared>) -> Wake {
    let deadline = shared.with(|conn| {
        let base = conn.poll_timeout();
        if !conn.has_live_streams() {
            return base;
        }
        let cap = Instant::now() + READ_POLL;
        Some(base.map_or(cap, |at| at.min(cap)))
    });
    let timer = async {
        match deadline {
            Some(at) => tokio::time::sleep_until(tokio::time::Instant::from_std(at)).await,
            None => std::future::pending().await,
        }
    };
    // The pump is parked from here until this future completes or is dropped, and
    // the guard is what makes a wake-up measurable: the stamp `wake_pump` takes
    // while it is set is the instant the pump was first asked to look (§4.45).
    let parked = shared.park();
    let woke = tokio::select! {
        () = shared.pump_signal() => Wake::Signal,
        () = shared.closed() => Wake::Closed,
        () = timer => Wake::Timer,
    };
    if let Some(waited) = parked.end() {
        crate::transport::stats::note_wake_latency(waited);
    }
    woke
}

/// Start the pump for one connection that owns its socket.
#[expect(
    clippy::too_many_lines,
    reason = "one pump pass is one sequence — pace, flush, drain, read, wait; \
              splitting it separates the budget from the flush that spends it"
)]
pub(crate) fn spawn(
    socket: Arc<UdpSocket>,
    peer: SocketAddr,
    shared: Arc<Shared>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut rx = Rx::new();
        let mut staging = Staging::new();
        // Once a second the pump asks the question a reader cannot answer about
        // itself: are there streams with bytes waiting and nobody polling them?
        // The same tick re-reads the path MTU (see [`PATH_MTU_RECHECK`]).
        let mut starve_check = std::time::Instant::now();
        let mut pacer = Pacer::default();
        let local = socket.local_addr().ok();
        // **Before any application data is drained**: the first packet this lane
        // builds must already fit the path, and a session outlives the path it
        // started on (the once-a-second recheck is in `maintain`).
        shrink_to_path_mtu(&shared, local, peer);
        loop {
            staging.clear();
            maintain(&shared, &mut starve_check, local, peer);
            // How fast this lane may post, and how much it may post at once: the
            // window over the round trip, spent from a token bucket. A lane with
            // nothing queued never reaches these numbers — `flush` builds nothing
            // and the pass costs one call — so the pace only shapes a lane that has
            // bytes to send.
            let (rate, burst, spaced, datagram) = shared.with(|conn| {
                (
                    conn.pacing_rate(),
                    conn.pacing_burst(),
                    conn.pacing_needed(),
                    conn.max_datagram(),
                )
            });
            // The pacer's unit is the datagram the session actually sends, not
            // the ceiling: a lane on a 1 280-byte path spends 1 232 bytes a
            // packet, and a budget counted in 1 400 would under-post it.
            let datagram = u64::try_from(datagram).unwrap_or(u64::MAX).max(1);
            let budget = if spaced {
                pacer.take(std::time::Instant::now(), rate, burst)
            } else {
                // A path with no queue: post whatever the window allows, exactly as
                // the lane did before the pacer existed.
                pacer.reset(datagram * SEND_RUN as u64);
                datagram * SEND_RUN as u64
            };
            if budget < datagram {
                // Short of a packet: the path has had all this lane may put on it
                // for now. Wait for the next token **while still reading the
                // socket** — the acknowledgements that refill the bucket arrive
                // there — and **while still running the connection's own clock**, so
                // a pacing wait can never be why a repair is late.
                wait_for_token(&socket, &mut rx, &shared, peer, &pacer, rate, datagram).await;
                if shared.is_closed() {
                    shared.finish_close();
                    return;
                }
                continue;
            }
            let limit = usize::try_from(budget / datagram)
                .unwrap_or(SEND_RUN)
                .clamp(1, SEND_RUN);
            let flushing = std::time::Instant::now();
            let (sent, bytes) = match flush(&socket, peer, &shared, &mut staging, limit).await {
                Ok(posted) => posted,
                Err(e) => {
                    // An oversized datagram on a path that refuses to fragment is
                    // a size problem, not a lane problem: shrink and try again.
                    if is_message_too_long(&e) && shrink_after_emsgsize(&shared, peer) {
                        continue;
                    }
                    tracing::debug!("mhd pump stopped: {e}");
                    shared.note_failure(format!("sending to {peer} failed: {e}"));
                    shared.close(ResetCode::Aborted);
                    return;
                }
            };
            pacer.spend(bytes);
            crate::transport::stats::note_pump_flush(flushing.elapsed());
            if sent > 0
                && let Err(e) = rx.after_send(&socket, &shared, peer).await
            {
                shared.note_failure(format!("receiving failed: {e}"));
                shared.close(ResetCode::Aborted);
                return;
            }
            if shared.is_closed() {
                shared.finish_close();
                return;
            }
            if sent == limit {
                // More is queued: send it, but only after the drain above had
                // its chance to apply the peer's acknowledgements, and after a
                // yield so a peer task (the server's dispatcher) can run.
                tokio::task::yield_now().await;
                continue;
            }
            tokio::select! {
                ready = socket.readable() => {
                    if let Err(e) = ready {
                        shared.note_failure(format!("receiving failed: {e}"));
                        shared.close(ResetCode::Aborted);
                        return;
                    }
                    // **After the readiness edge, never inside the select.** The
                    // receive pipeline awaits the opener mid-batch; a branch
                    // cancelled there would drop a batch it had already taken
                    // from the socket.
                    if let Err(e) = rx.after_readable(&socket, &shared, peer).await {
                        shared.note_failure(format!("receiving failed: {e}"));
                        shared.close(ResetCode::Aborted);
                        return;
                    }
                    // Once per batch, never once per datagram: a wake-up
                    // schedules the reader task, so waking it for each of a
                    // batch's thirty-two datagrams is thirty-two scheduler
                    // calls to hand out the same bytes.
                    wake_touched(&shared);
                    shared.wake_writers();
                    shared.wake_streams();
                }
                keep = wait(&shared) => {
                    match keep {
                        Wake::Signal => {}
                        Wake::Closed => {
                            // One last pass so a queued reset or FIN leaves
                            // before the socket does; a failed send ends the
                            // lane anyway.
                            staging.clear();
                            let _ = flush(&socket, peer, &shared, &mut staging, SEND_RUN).await;
                            shared.finish_close();
                            return;
                        }
                        Wake::Timer => {
                            let now = Instant::now();
                            let (expiry, _) = shared.with(|conn| conn.on_timeout(now));
                            if expiry == Expiry::Dead {
                                shared.close(ResetCode::Aborted);
                            }
                            shared.wake_readers();
                            shared.wake_writers();
                        }
                    }
                }
            }
        }
    })
}

/// Once a second, the two questions a reader cannot answer about itself.
///
/// A stream with bytes waiting and nobody polling it, and a stream both directions
/// have finished whose event will never come: neither has an owner left to notice
/// (§4.439). The same tick re-reads the path MTU, because a session outlives the
/// path it started on.
fn maintain(shared: &Arc<Shared>, last: &mut Instant, local: Option<SocketAddr>, peer: SocketAddr) {
    if last.elapsed() < Duration::from_secs(1) {
        return;
    }
    *last = Instant::now();
    shrink_to_path_mtu(shared, local, peer);
    let now = Instant::now();
    let starved = shared.with(|conn| conn.starved_streams(now, Duration::from_secs(1)));
    shared.with(|conn| {
        conn.retire_finished();
    });
    crate::transport::stats::note_starved_streams(starved);
}

/// Wait for the pacer's next token while keeping the socket and the clock alive.
///
/// A lane short of a token has bytes it may not post yet. Sleeping on a timer alone
/// would stop the acknowledgements that refill the bucket (they arrive on the socket)
/// and the retransmission timer that must still fire, so this waits on all three.
async fn wait_for_token(
    socket: &UdpSocket,
    rx: &mut Rx,
    shared: &Arc<Shared>,
    peer: SocketAddr,
    pacer: &Pacer,
    rate: u64,
    datagram: u64,
) {
    let sleep = tokio::time::sleep(pacer.wait_for(datagram, rate));
    tokio::pin!(sleep);
    tokio::select! {
        ready = socket.readable() => {
            if let Err(e) = ready {
                shared.note_failure(format!("receiving failed: {e}"));
                shared.close(ResetCode::Aborted);
                return;
            }
            if let Err(e) = rx.after_readable(socket, shared, peer).await {
                shared.note_failure(format!("receiving failed: {e}"));
                shared.close(ResetCode::Aborted);
                return;
            }
            wake_touched(shared);
            shared.wake_writers();
            shared.wake_streams();
        }
        keep = wait(shared) => {
            on_wake(shared, keep);
        }
        () = &mut sleep => {}
    }
}

/// Service whatever [`wait`] woke a pump for.
///
/// Answers whether the pump should carry on: a closed lane is the only reason to
/// stop. Shared by the pass's own wait and by the pacer's, because a lane waiting
/// for a token is still a lane whose retransmission timer must fire.
fn on_wake(shared: &Arc<Shared>, keep: Wake) -> bool {
    match keep {
        Wake::Signal => true,
        Wake::Closed => {
            shared.finish_close();
            false
        }
        Wake::Timer => {
            let now = Instant::now();
            let (expiry, _) = shared.with(|conn| conn.on_timeout(now));
            if expiry == Expiry::Dead {
                shared.close(ResetCode::Aborted);
            }
            shared.wake_readers();
            shared.wake_writers();
            true
        }
    }
}

/// How many packets a run must carry before its seal is deferred to the sealer.
///
/// A run this short is a request, an opening or a lone repair: its seal is under a
/// microsecond, so the thread round trip would be pure latency on the packets that
/// must not wait. A full run (up to `SEND_RUN`) amortises the handoff many times
/// over and its seal is the largest single cost of the run.
const DEFER_SEAL_MIN: usize = SEND_RUN / 2;

/// What one handoff answers: the run, and whether every packet of it sealed.
type Sealed = (Vec<u8>, bool);

/// One handoff's whole payload: the run, its seal jobs, and where to answer.
type SealWork = (Vec<u8>, Vec<SealJob>, tokio::sync::oneshot::Sender<Sealed>);

/// The sealer thread one sender pump hands its runs to.
///
/// One thread per sender pump, fed by a channel: the pump builds a run (~35 µs for
/// a full one), hands it over, and posts the *previous* run (~20 µs), during which
/// the sealer seals this one (~35 µs). The pump's serial path has therefore lost
/// the AES-GCM work — the largest item of a packet's microsecond — and the sealer,
/// idle between handoffs, is never the critical path. A thread that fails to spawn
/// leaves `None` and the pump seals in the pump, exactly as before.
///
/// **Started on the first run worth deferring**, not when the lane opens: a lane
/// that only ever carries requests and handshakes seals them inline and must not
/// pay for a thread it never uses.
struct Sealer {
    jobs: std::sync::mpsc::Sender<SealWork>,
}

impl Sealer {
    fn start() -> Option<Self> {
        let (jobs, rx) = std::sync::mpsc::channel::<SealWork>();
        std::thread::Builder::new()
            .name("mhd-seal".to_owned())
            .spawn(move || {
                while let Ok((mut run, jobs, answer)) = rx.recv() {
                    let ok = seal_jobs(&mut run, &jobs);
                    let _ = answer.send((run, ok));
                }
            })
            .ok()
            .map(|_| Self { jobs })
    }

    /// Hand one run over; the answer's receiver is what the pump awaits. A dead
    /// thread answers `Err` with the run and its jobs back.
    fn handoff(
        &self,
        run: Vec<u8>,
        jobs: Vec<SealJob>,
    ) -> Result<tokio::sync::oneshot::Receiver<Sealed>, (Vec<u8>, Vec<SealJob>)> {
        let (answer, wait) = tokio::sync::oneshot::channel();
        match self.jobs.send((run, jobs, answer)) {
            Ok(()) => Ok(wait),
            Err(e) => Err((e.0.0, e.0.1)),
        }
    }
}

/// One sender pump's runs: two buffers, and the one the sealer is holding.
///
/// The order of a pass is build → hand off → post the previous: the run built now
/// is sealed while the pump posts the one built last, so the seal (~35 µs for a full
/// run) is off the pump's serial path. Two buffers because the sealer holds one
/// while the pump builds into the other; `next` is the one the pump may write and
/// `pending` names the one the sealer has.
struct Pipeline {
    buffers: [Staging; 2],
    jobs: [Vec<SealJob>; 2],
    next: usize,
    pending: Option<(usize, tokio::sync::oneshot::Receiver<Sealed>)>,
    /// `None` until the first run worth deferring; see [`Sealer`].
    sealer: Option<Sealer>,
    /// A spawn that failed once is not retried on every pass.
    sealer_failed: bool,
}

impl Pipeline {
    fn new() -> Self {
        Self {
            buffers: [Staging::new(), Staging::new()],
            jobs: [Vec::new(), Vec::new()],
            next: 0,
            pending: None,
            sealer: None,
            sealer_failed: false,
        }
    }

    /// Build the next run into the free buffer **without sealing it**. Answers
    /// `(packets, payload bytes)`.
    fn build(&mut self, shared: &Arc<Shared>, limit: usize) -> (usize, u64) {
        let which = self.next;
        self.buffers[which].clear();
        self.jobs[which].clear();
        build_run(
            shared,
            &mut self.buffers[which].run,
            &mut self.buffers[which].spans,
            &mut self.jobs[which],
            limit,
        )
    }

    /// Hand this pass's run to the sealer when a thread round trip is cheaper
    /// than the seal, and **give back the run handed off a pass ago** — sealed by
    /// now — for the pump to post: `(deferred, previous)`.
    ///
    /// `deferred == false` means the caller seals and posts this pass's run
    /// itself (`post_inline`); `previous` is handed back either way, so a run
    /// stays in the sealer's hands for exactly the one pass it takes to seal.
    fn handoff(
        &mut self,
        built: usize,
    ) -> (
        bool,
        Option<(usize, tokio::sync::oneshot::Receiver<Sealed>)>,
    ) {
        if built >= DEFER_SEAL_MIN && self.sealer.is_none() && !self.sealer_failed {
            self.sealer = Sealer::start();
            self.sealer_failed = self.sealer.is_none();
        }
        if built >= DEFER_SEAL_MIN
            && let Some(sealer) = &self.sealer
        {
            let which = self.next;
            let run = std::mem::take(&mut self.buffers[which].run);
            let jobs = std::mem::take(&mut self.jobs[which]);
            match sealer.handoff(run, jobs) {
                Ok(answer) => {
                    let previous = self.pending.replace((which, answer));
                    self.next = 1 - which;
                    return (true, previous);
                }
                Err((run, jobs)) => {
                    self.buffers[which].run = run;
                    self.jobs[which] = jobs;
                }
            }
        }
        (false, self.pending.take())
    }

    /// Await the run the sealer has been holding and post it. `(0, 0)` when
    /// there is none.
    async fn post_sealed(
        &mut self,
        socket: &UdpSocket,
        peer: SocketAddr,
        shared: &Arc<Shared>,
        pending: Option<(usize, tokio::sync::oneshot::Receiver<Sealed>)>,
    ) -> std::io::Result<(usize, u64)> {
        let Some((which, answer)) = pending else {
            return Ok((0, 0));
        };
        let Ok((run, sealed)) = answer.await else {
            shared.note_failure("the sealer dropped a run".to_owned());
            shared.close(ResetCode::Aborted);
            return Ok((0, 0));
        };
        self.buffers[which].run = run;
        if !sealed {
            shared.note_failure("a packet could not be sealed".to_owned());
            shared.close(ResetCode::Aborted);
            return Ok((0, 0));
        }
        let posted = post_run(
            socket,
            peer,
            shared,
            &self.buffers[which].run,
            &self.buffers[which].spans,
        )
        .await?;
        self.buffers[which].clear();
        Ok(posted)
    }

    /// Seal the run just built in the pump and post it (a short run, or a pump
    /// with no sealer thread).
    async fn post_inline(
        &mut self,
        socket: &UdpSocket,
        peer: SocketAddr,
        shared: &Arc<Shared>,
    ) -> std::io::Result<(usize, u64)> {
        let which = self.next;
        if !seal_jobs(&mut self.buffers[which].run, &self.jobs[which]) {
            shared.note_failure("a packet could not be sealed".to_owned());
            shared.close(ResetCode::Aborted);
            return Ok((0, 0));
        }
        let posted = post_run(
            socket,
            peer,
            shared,
            &self.buffers[which].run,
            &self.buffers[which].spans,
        )
        .await?;
        self.buffers[which].clear();
        self.jobs[which].clear();
        self.next = 1 - which;
        Ok(posted)
    }
}

/// Build one pass's run without sealing it: up to `limit` packets, a [`SealJob`]
/// for every packet that needs the sealer. Answers `(packets, payload bytes)`.
fn build_run(
    shared: &Arc<Shared>,
    run: &mut Vec<u8>,
    spans: &mut Vec<(usize, usize)>,
    jobs: &mut Vec<SealJob>,
    limit: usize,
) -> (usize, u64) {
    shared.with(|conn| {
        while spans.len() < limit {
            let now = Instant::now();
            let off = run.len();
            let sampled =
                crate::transport::stats::enabled() && crate::transport::stats::PHASES.timing();
            let call = crate::transport::stats::Timing::start(sampled);
            let filled = conn.poll_transmit_deferred(now, run, jobs);
            call.stop(&crate::transport::stats::PHASES.tx_call);
            let Some(len) = filled else {
                break;
            };
            spans.push((off, len));
            crate::transport::stats::note_built(1);
        }
    });
    let bytes = spans
        .iter()
        .map(|(_, len)| u64::try_from(*len).unwrap_or(u64::MAX))
        .sum();
    (spans.len(), bytes)
}

/// A pump that only sends: the listener owns the socket's receive side and
/// routes each datagram to the connection it names, so an accepted lane must not
/// read from it as well.
///
/// **The seal runs off the pump's serial path.** A pass is a build (pick, header,
/// payload copy, bookkeeping, and the AES-GCM seal), then a send, then a yield;
/// one task pays all three in turn, and the seal was the largest of them (~35 µs
/// of a ~110 µs pass at 4.3 Gbit/s). The pump now builds a run **without** sealing
/// it, hands it to a sealer thread ([`Pipeline`]), and posts the *previous* run —
/// sealed while this one was built — so the seal and the build+send overlap and
/// the pump's serial cost loses the seal. A run too short to amortise the handoff
/// is sealed and posted in the pump, so an interactive packet pays no thread
/// round trip. The measurement is in `HANDOFF.md`.
#[expect(
    clippy::too_many_lines,
    reason = "the send-only pump is the dialing pump's pass minus the receive arm, \
              plus the run pipeline: pace, build, hand off, post, yield; splitting it \
              separates the budget from the pass that spends it"
)]
fn spawn_sender(
    socket: Arc<UdpSocket>,
    peer: SocketAddr,
    shared: Arc<Shared>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut pipeline = Pipeline::new();
        let local = socket.local_addr().ok();
        // The accepted lane's socket belongs to the listener; its dispatcher
        // routes the receive side, and this task owns the send side and the
        // path-size check. Again before the first packet, then once a second.
        shrink_to_path_mtu(&shared, local, peer);
        let mut mtu_check = std::time::Instant::now();
        // One pass is `wait()` returning to the next `wait()`: everything this task
        // does between waking and going back to sleep.
        let mut pass_started: Option<std::time::Instant> = None;
        // When the previous pass built a **full** run: the gap from there to this
        // pass starting is the `yield_now` plus the time the runtime took to poll
        // this task again, and nothing else (see `stats::note_pass_gap`).
        let mut posted_full: Option<std::time::Instant> = None;
        let mut pacer = Pacer::default();
        loop {
            if let Some(started) = pass_started.take() {
                crate::transport::stats::note_pump_pass(started.elapsed());
            }
            if let Some(at) = posted_full.take() {
                let gap = at.elapsed();
                crate::transport::stats::note_pass_gap(gap);
                shared.with(|conn| conn.note_gap(gap));
            }
            if mtu_check.elapsed() >= PATH_MTU_RECHECK {
                mtu_check = std::time::Instant::now();
                shrink_to_path_mtu(&shared, local, peer);
            }
            // The same bucket as the dialing pump: the listener's dispatcher keeps
            // the acknowledgements flowing, so a paced sender still learns its rate.
            let (rate, burst, spaced, datagram) = shared.with(|conn| {
                (
                    conn.pacing_rate(),
                    conn.pacing_burst(),
                    conn.pacing_needed(),
                    conn.max_datagram(),
                )
            });
            let datagram = u64::try_from(datagram).unwrap_or(u64::MAX).max(1);
            let budget = if spaced {
                pacer.take(std::time::Instant::now(), rate, burst)
            } else {
                pacer.reset(datagram * SEND_RUN as u64);
                datagram * SEND_RUN as u64
            };
            if budget < datagram {
                // Nothing to spend: wait a token's worth, **and keep the connection's
                // own clock**, because the retransmission timer is the only thing that
                // produces the acknowledgement a stalled lane is waiting for. The
                // dispatcher owns the receive side here, so there is no socket to read.
                let sleep = tokio::time::sleep(pacer.wait_for(datagram, rate));
                tokio::pin!(sleep);
                tokio::select! {
                    () = &mut sleep => {}
                    keep = wait(&shared) => {
                        if !on_wake(&shared, keep) {
                            return;
                        }
                    }
                }
                pass_started = Some(std::time::Instant::now());
                continue;
            }
            let limit = usize::try_from(budget / datagram)
                .unwrap_or(SEND_RUN)
                .clamp(1, SEND_RUN);
            let flushing = std::time::Instant::now();
            // (a) Build the next run into the free buffer, unsealed: the lock covers
            // the pick, the header, the copy and the bookkeeping, and the seal is a
            // job for the sealer.
            let building = std::time::Instant::now();
            let (built, built_bytes) = pipeline.build(&shared, limit);
            let build_time = building.elapsed();
            crate::transport::stats::note_pass_built(built);
            if crate::transport::stats::enabled() {
                shared.with(|conn| conn.note_pass(built, build_time));
            }
            // **Before the empty-pass return.** A wedged lane is exactly the pass that
            // builds nothing, and it is the pass this check exists for.
            end_a_lane_that_stopped_delivering(&shared);
            if built < limit {
                log_stopped_with_bytes_queued(&shared);
            }
            // (b) Hand the run to the sealer when a thread round trip is cheaper than
            // the seal, and take back the run handed off a pass ago — sealed while
            // this one was built. A short run is sealed and posted below, in the pump.
            let (deferred, previous) = pipeline.handoff(built);
            // (c) Post the previous run — sealed while (a) ran — and, for a short run,
            // the one just built.
            let posting = async {
                let previous = pipeline
                    .post_sealed(&socket, peer, &shared, previous)
                    .await?;
                let current = if deferred || built == 0 {
                    (0, 0)
                } else {
                    pipeline.post_inline(&socket, peer, &shared).await?
                };
                Ok::<_, std::io::Error>((previous, current))
            };
            if let Err(e) = posting.await {
                if is_message_too_long(&e) && shrink_after_emsgsize(&shared, peer) {
                    continue;
                }
                tracing::debug!("mhd sender stopped: {e}");
                shared.note_failure(format!("sending to {peer} failed: {e}"));
                shared.close(ResetCode::Aborted);
                return;
            }
            pacer.spend(built_bytes);
            crate::transport::stats::note_pump_flush(flushing.elapsed());
            if built == limit {
                // More is queued; the listener's dispatcher keeps the
                // acknowledgements flowing while this pass sends, but give the
                // runtime a chance to run it. **Kept, against a measured temptation**:
                // replacing it with the runtime's cooperative budget (`consume_budget`)
                // read +6 % on `bulk-1` alone but an interleaved A/B on the mixed
                // `cost` cell put the interactive p99 at 8.0 ms against this build's
                // 4.8 ms (52 % worse) — the pump that never yields holds the worker
                // and the lock through a pass, and the small stream pays for it.
                let staged = crate::transport::stats::enabled();
                if staged {
                    posted_full = Some(std::time::Instant::now());
                }
                tokio::task::yield_now().await;
                if staged {
                    // **The split.** Whatever the gap is, this part of it is the yield.
                    let waited = posted_full.map_or(std::time::Duration::ZERO, |at| at.elapsed());
                    crate::transport::stats::note_pass_yield(waited);
                    shared.with(|conn| conn.note_yield(waited));
                }
                continue;
            }
            // **Where this pass came from, counted only when it matters.** A pass
            // that starts with a write already queued on an idle connection is a
            // write that waited; whether the pump was woken by its signal or by its
            // timer then says whether the wake was missed or the task was starved.
            let woke = wait(&shared).await;
            pass_started = Some(std::time::Instant::now());
            if crate::transport::stats::enabled() {
                let queued = shared.with(|conn| conn.has_idle_queued());
                if queued {
                    crate::transport::stats::note_pump_wake(matches!(woke, Wake::Signal));
                }
            }
            match woke {
                Wake::Signal => {}
                Wake::Closed => {
                    pipeline.buffers[pipeline.next].clear();
                    let _ = flush(
                        &socket,
                        peer,
                        &shared,
                        &mut pipeline.buffers[pipeline.next],
                        SEND_RUN,
                    )
                    .await;
                    shared.finish_close();
                    return;
                }
                Wake::Timer => {
                    let now = Instant::now();
                    // **A timer that finds unsent bytes is a wake that was lost.**
                    // Nothing else should let a queued packet wait for the timer:
                    // a write signals the pump, so a pass starting from the timer
                    // with bytes queued means that signal did not reach it — and
                    // the cost of that is a pause the width of the timer, which is
                    // exactly the shape this cycle's tail has.
                    let unsent = shared.with(|conn| conn.waiting(now)).0.is_some();
                    crate::transport::stats::note_timer_pass(unsent);
                    let (expiry, _) = shared.with(|conn| conn.on_timeout(now));
                    if expiry == Expiry::Dead {
                        shared.close(ResetCode::Aborted);
                    }
                    shared.wake_readers();
                    shared.wake_writers();
                }
            }
        }
    })
}
/// Wake the readers of the streams a batch touched, and nobody else.
///
/// A lane carries several streams and a batch usually delivers bytes for one of
/// them, so waking every parked reader schedules the rest to find nothing. The
/// connection records which streams changed on its receive path; this drains that
/// and wakes one reader per id. A stream that was missed by some future change
/// still has the pump's timer as its net, which is where the two-second parks in
/// the current numbers come from anyway.
fn wake_touched(shared: &Arc<Shared>) {
    for id in shared.with(super::conn::Conn::take_woken) {
        shared.wake_stream(id);
    }
}

/// One connection as the pool holds it: a shared state machine, the counters
/// its streams are charged to, and the socket its pump sends on.
pub(crate) struct MhdLane {
    id: usize,
    shared: Arc<Shared>,
    counters: Arc<crate::transport::multiplex::TunnelCounters>,
    /// The Noise keys a stream opened on this lane is wrapped in, when the
    /// service's data plane is encrypted. Per stream, not per lane: every
    /// application stream is its own record stream, so no stream can read
    /// another's bytes and a reordering never desynchronises a counter.
    noise: Option<crate::config::NoiseConfig>,
    /// The session nonce every stream's hello names.
    nonce: crate::protocol::Digest,
    /// Whether this lane's first stream was acknowledged, which is the moment
    /// the server reserved the lane's slot. From then on a stream's hello and
    /// its acknowledgement can ride the handshake's two messages instead of
    /// costing a second round trip: the server no longer has to decide anything
    /// before it replies, because the slot is already held.
    ///
    /// Only the client's own view. The server answers either way — a payload in
    /// the opening message is answered in the reply, an absent one is answered
    /// with a record as before — so the two views cannot disagree into a
    /// deadlock; a lane whose first open failed after the server reserved just
    /// falls back to the two-flight shape.
    registered: std::sync::atomic::AtomicBool,
    /// The root material this lane's first stream's handshake produced.
    ///
    /// Recorded here until the first stream is acknowledged, then installed on
    /// the connection (see `seal_from_now`): a stream sealed while its own
    /// handshake is still in flight is ciphertext the peer cannot open.
    lane_hash: std::sync::Mutex<Option<super::cipher::Secret>>,
}

impl std::fmt::Debug for MhdLane {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MhdLane")
            .field("id", &self.id)
            .field("alive", &(!self.shared.is_closed()))
            .finish_non_exhaustive()
    }
}

/// Dropping the lane ends its connection once what is queued has left.
///
/// The pump task holds only the shared state (and the socket), so without this
/// a removed lane would leave a live socket and a task behind for ever; the
/// graceful close lets a queued reset reach the peer first.
impl Drop for MhdLane {
    fn drop(&mut self) {
        self.shared.begin_close(ResetCode::Aborted);
    }
}

impl MhdLane {
    /// The lane's process-unique id.
    pub(crate) fn id(&self) -> usize {
        self.id
    }

    /// The socket error the pump recorded when it ended this lane, if any.
    ///
    /// For the callers that report a failed open: `LaneError::Closed` says only
    /// that the lane is gone, and this is the cause an operator can act on.
    pub(crate) fn failure(&self) -> Option<String> {
        self.shared.failure()
    }

    /// This lane's own ARQ counters, for the end that reports them to its peer.
    ///
    /// The accepting end is the only caller: a client's pool judges a tunnel on
    /// both ends' counters together (a policed path destroys the *sender's*
    /// datagrams, and on a downstream workload that sender is the server), so
    /// the server has to be able to name its half.
    pub(crate) fn health(&self) -> std::sync::Arc<crate::transport::health::SessionHealth> {
        std::sync::Arc::clone(&self.shared.health)
    }

    /// Dial a connection to a listening endpoint, without proving it accepted.
    ///
    /// A direct data channel uses this: its own hello is the proof, and paying
    /// a throwaway stream for a second one would add a round trip to every
    /// visitor.
    pub(crate) async fn dial(
        peer: SocketAddr,
        id: usize,
        noise: Option<crate::config::NoiseConfig>,
        nonce: crate::protocol::Digest,
    ) -> std::io::Result<Arc<Self>> {
        let socket = bind(peer).await.map_err(|e| {
            std::io::Error::new(e.kind(), format!("binding an mhd socket for {peer}: {e}"))
        })?;
        // The **wire** id is the process's own, not the pool's label: `id` names
        // this lane in logs and pin accounting, while the number the peer keys
        // its table by must be unique across clients (see `next_wire_id`).
        let shared = Shared::new(
            Conn::new(next_wire_id(), true),
            crate::transport::health::SessionHealth::new(),
        );
        let registered = std::sync::atomic::AtomicBool::new(false);
        // The task owns the socket and the lane; when the lane drops, the
        // connection closes and the task's next pass ends it. Dropping the
        // handle is what detaches a task, so the pump keeps running either way;
        // `mem::forget` would only keep the finished task's allocation alive for
        // ever, once per dialed lane.
        drop(spawn(Arc::clone(&socket), peer, Arc::clone(&shared)));
        Ok(Arc::new(Self {
            id,
            counters: crate::transport::multiplex::TunnelCounters::for_lane_with(Some(Arc::clone(
                &shared.health,
            ))),
            shared,
            noise,
            nonce,
            registered,
            lane_hash: std::sync::Mutex::new(None),
        }))
    }

    /// Dial a session and prove the peer accepted it.
    ///
    /// The proof is one stream that completes the tunnel hello and is then let
    /// go: the server reserves the lane's slot on that hello, so a pool never
    /// holds a lane the valve refused.
    pub(crate) async fn connect(
        peer: SocketAddr,
        id: usize,
        noise: Option<crate::config::NoiseConfig>,
        nonce: crate::protocol::Digest,
    ) -> anyhow::Result<Arc<Self>> {
        use tokio::io::AsyncWriteExt;
        let lane = Self::dial(peer, id, noise, nonce).await?;
        let mut stream = crate::transport::multiplex::PoolLane::open_stream(&*lane)
            .await
            .map_err(|e| match lane.shared.failure() {
                // The pump's own socket error is the reason the lane is gone;
                // without it the fallback line names `Closed` and nothing that
                // an operator could act on (`EAFNOSUPPORT` on an IPv6 endpoint
                // was reported as "the lane is gone").
                Some(why) => {
                    anyhow::anyhow!("the mhd lane refused its opening stream: {e} ({why})")
                }
                None => anyhow::anyhow!("the mhd lane refused its opening stream: {e}"),
            })?;
        stream.shutdown().await?;
        Ok(lane)
    }

    /// Whether this lane's later streams may skip the open acknowledgement.
    ///
    /// Two shapes, both of which have already proved everything the acknowledgement
    /// would prove:
    ///
    /// - the lane has **registered** and the data plane is **plain** — the rule this
    ///   had when a lane's streams were plain;
    /// - the lane has **registered** and the connection has a **root** — a sealed
    ///   stream. The root proves the session and the lane's first stream proved the
    ///   registration, so a later sealed stream has nothing new to hear back either.
    ///   This case was missing, and it cost **one round trip inside every channel
    ///   open** on a shaped path: 200 213 µs at p50 over 264 opens in a round
    ///   (`HANDOFF-archive.md` §4.303).
    ///
    /// A lane that has **not** registered still waits, and so does a Noise lane that
    /// carries its hello in the handshake (it pays nothing extra for the answer).
    ///
    /// The client states this on the wire (`REGISTERED_SELECTOR`, and
    /// `DERIVED_REGISTERED_SELECTOR` for the sealed shape) rather than letting each
    /// end infer it, so a lane whose registration the server has lost is refused as
    /// one stream instead of stalling both ends.
    fn skips_open_ack(&self) -> bool {
        let registered = self.registered.load(std::sync::atomic::Ordering::Relaxed);
        if !registered {
            return false;
        }
        self.shared.has_lane_root() || self.noise.is_none()
    }

    /// Open one application stream: the transport selector, the optional Noise
    /// handshake, and nothing above that.
    ///
    /// The caller owns what the stream means (a tunnel hello, a direct data
    /// channel's hello); the lane owns the carrier's part of the opening.
    pub(crate) async fn open_channel(
        &self,
    ) -> Result<crate::transport::multiplex::CarrierStream, crate::transport::multiplex::LaneError>
    {
        Ok(self.open_channel_with_id().await?.1)
    }

    /// The same, answering the stream's id too.
    ///
    /// `open_stream` needs the id to read that stream's own retransmit count when
    /// an open turns out slow (see `stream_retransmits`), and the id is minted
    /// here.
    async fn open_channel_with_id(
        &self,
    ) -> Result<
        (u32, crate::transport::multiplex::CarrierStream),
        crate::transport::multiplex::LaneError,
    > {
        use tokio::io::AsyncWriteExt;
        if self.shared.is_closed() {
            return Err(crate::transport::multiplex::LaneError::Closed);
        }
        // **The one number that says whether an open waits for the pump.** This
        // section is synchronous — `open()` allocates an id and nothing else — so
        // any time it takes is time spent waiting for the connection's lock, which
        // the pump holds while it builds packets. Sixteen concurrent opens against
        // one lock is exactly the shape the churn cell measures.
        let locking = Instant::now();
        let id = self.shared.with(|conn| conn.open().id);
        let lock_us = u64::try_from(locking.elapsed().as_micros()).unwrap_or(u64::MAX);
        crate::transport::stats::note_open_phase(2, lock_us);
        self.shared.wake_pump();
        let plain: crate::transport::multiplex::CarrierStream =
            Box::new(StreamIo::new(Arc::clone(&self.shared), id));
        // A lane that has a root seals every later stream with a key derived from
        // it: no handshake, so the only bytes before the hello are one selector
        // byte the connection itself protects.
        if self.shared.has_lane_root() {
            let mut plain = plain;
            // **Which claim the selector carries.** A sealed stream on a lane that
            // has registered says so, and the server then owes it no acknowledgement
            // — the same rule the plain path has had since `REGISTERED_SELECTOR`, and
            // the one whose absence made every sealed open wait a round trip
            // (`HANDOFF-archive.md` §4.303).
            let selector = if self.registered.load(std::sync::atomic::Ordering::Relaxed) {
                crate::protocol::DERIVED_REGISTERED_SELECTOR
            } else {
                crate::protocol::DERIVED_SELECTOR
            };
            // The write's own duration, because the caller's `open_us` cannot tell
            // this wait from the work either side of it.
            let writing = crate::transport::stats::enabled().then(std::time::Instant::now);
            plain
                .write_all(&[selector])
                .await
                .map_err(|_| crate::transport::multiplex::LaneError::Closed)?;
            plain
                .flush()
                .await
                .map_err(|_| crate::transport::multiplex::LaneError::Closed)?;
            if let Some(at) = writing {
                let waited = at.elapsed();
                if waited >= std::time::Duration::from_millis(1) {
                    tracing::info!(
                        lane = self.id,
                        wait_us = u64::try_from(waited.as_micros()).unwrap_or(u64::MAX),
                        "mhd opening write waited for room"
                    );
                }
            }
            return Ok((id, plain));
        }
        match &self.noise {
            #[cfg(feature = "noise")]
            Some(config) => {
                let keys = crate::transport::NoiseKeys::from_config(config)
                    .map_err(|_| crate::transport::multiplex::LaneError::Closed)?;
                let wrapped = keys
                    .wrap_initiator(plain)
                    .await
                    .map_err(|_| crate::transport::multiplex::LaneError::Closed)?;
                self.remember_secret(id, wrapped.session_roots());
                Ok((id, Box::new(wrapped)))
            }
            // Without the `noise` feature `noise` is always None, so this arm
            // is the only one the compiler needs there.
            _ => {
                let mut plain = plain;
                // A registered plain lane says so, and the server then owes it no
                // acknowledgement (see `skips_open_ack`).
                let selector = if self.skips_open_ack() {
                    crate::protocol::REGISTERED_SELECTOR
                } else {
                    crate::protocol::PLAIN_SELECTOR
                };
                plain
                    .write_all(&[selector])
                    .await
                    .map_err(|_| crate::transport::multiplex::LaneError::Closed)?;
                plain
                    .flush()
                    .await
                    .map_err(|_| crate::transport::multiplex::LaneError::Closed)?;
                Ok((id, plain))
            }
        }
    }

    /// Open a stream whose opening message carries `payload`, answering the
    /// stream and the payload the peer's reply carried.
    ///
    /// One round trip instead of two (see
    /// [`crate::transport::NoiseStream::handshake_carrying`]).
    #[cfg(feature = "noise")]
    async fn open_channel_carrying(
        &self,
        payload: &[u8],
    ) -> Result<
        (u32, crate::transport::multiplex::CarrierStream, Vec<u8>),
        crate::transport::multiplex::LaneError,
    > {
        if self.shared.is_closed() {
            return Err(crate::transport::multiplex::LaneError::Closed);
        }
        let id = self.shared.with(|conn| conn.open().id);
        self.shared.wake_pump();
        let plain: crate::transport::multiplex::CarrierStream =
            Box::new(StreamIo::new(Arc::clone(&self.shared), id));
        match &self.noise {
            Some(config) => {
                let keys = crate::transport::NoiseKeys::from_config(config)
                    .map_err(|_| crate::transport::multiplex::LaneError::Closed)?;
                let (wrapped, theirs) = keys
                    .wrap_initiator_carrying(plain, payload)
                    .await
                    .map_err(|_| crate::transport::multiplex::LaneError::Closed)?;
                self.remember_secret(id, wrapped.session_roots());
                Ok((id, Box::new(wrapped), theirs))
            }
            None => Err(crate::transport::multiplex::LaneError::Closed),
        }
    }

    /// The same without the `noise` feature: there is no handshake to carry a
    /// payload in, so no stream is opened and nothing is answered. `open_stream`
    /// never gets here in such a build — its `carries` requires a Noise lane —
    /// but the method has to exist for that one call site to type-check, and
    /// refusing is what the plain lane does everywhere else.
    #[cfg(not(feature = "noise"))]
    async fn open_channel_carrying(
        &self,
        _payload: &[u8],
    ) -> Result<
        (u32, crate::transport::multiplex::CarrierStream, Vec<u8>),
        crate::transport::multiplex::LaneError,
    > {
        Err(crate::transport::multiplex::LaneError::Closed)
    }

    /// Keep the lane's root material, the first time a handshake completes.
    ///
    /// Recorded, not acted on: the root is installed by `open_stream` once the
    /// first stream has been **acknowledged**, because a stream sealed while its
    /// own handshake is still in flight would be ciphertext the peer cannot open
    /// — it has no root until that handshake returns.
    fn remember_secret(&self, id: u32, secret: super::cipher::Secret) {
        // **Stream 1 only.** Two opens that race would each complete a handshake
        // with its own transcript, and the two ends could pick different ones —
        // then one seals with a key the other cannot derive. Pinning the root to
        // the lane's first stream makes the choice agree by construction: both
        // ends know which stream it is.
        if id != 1 {
            return;
        }
        if let Ok(mut slot) = self.lane_hash.lock()
            && slot.is_none()
        {
            *slot = Some(secret);
            tracing::info!(
                lane = self.id,
                transcript = %hex::encode(&secret.1[..4]),
                "mhd lane handshake completed"
            );
        }
    }

    /// Install the root once it is safe to seal: the first stream is done.
    ///
    /// Gated on [`super::sealing_enabled`], which is off by default: with sealing
    /// on, a four-stripe group deadlocks about half the time (see that function).
    /// Recording the secret above is unconditional and free — it is what the
    /// switch's own experiment reads — and only the *installation* is gated, so
    /// turning the switch on cannot leave half a lane sealed.
    fn seal_from_now(&self) {
        if !super::sealing_enabled() {
            return;
        }
        if let Ok(slot) = self.lane_hash.lock()
            && let Some(secret) = slot.as_ref()
        {
            self.shared.set_lane_secret(secret);
        }
    }

    /// Wait for a stream the peer opens.
    ///
    /// The dispatcher signals the connection when a datagram opens a stream, so
    /// this parks on that signal rather than polling the queue. A connection
    /// that ends wakes it with `None`.
    pub(crate) async fn wait_stream(&self) -> Option<StreamIo> {
        loop {
            if let Some(stream) = self.accept_stream() {
                return Some(stream);
            }
            tokio::select! {
                () = self.shared.closed() => return None,
                () = self.shared.stream_added() => {}
            }
        }
    }

    /// Take a stream the peer opened, if one is waiting.
    ///
    /// A hundred milliseconds is fifty times the round trip a healthy path here
    /// measures, so a stream that waited longer than that for its own accept is a
    /// stall, and the number says whether it is the carrier's delivery or this
    /// task's scheduling: the age is measured from the datagram that named the
    /// stream.
    pub(crate) fn accept_stream(&self) -> Option<StreamIo> {
        let (id, age) = self.shared.with(|conn| {
            let now = Instant::now();
            conn.accept_aged(now).map(|(handle, age)| (handle.id, age))
        })?;
        // The whole distribution, not only the hundred-millisecond tail. This is
        // the interval between the datagram that named the stream and the loop
        // that takes it — the first of the two hops an arrival pays that no
        // counter used to see, and the one a task-spawn delay would show up in.
        crate::transport::stats::note_accept_age(age);
        if age >= std::time::Duration::from_millis(100) {
            tracing::debug!(
                lane = self.id,
                stream = id,
                accepted_us = u64::try_from(age.as_micros()).unwrap_or(u64::MAX),
                "mhd stream waited for its accept"
            );
        }
        Some(StreamIo::new(Arc::clone(&self.shared), id))
    }
}

impl MhdLane {
    /// One line when an open's round trip was slow, naming where its wait went.
    ///
    /// `reply_age_us` is how long the bytes that ended it had already been in this
    /// end's buffer when the caller was handed them — the wake-up latency no hop
    /// measurement can see.
    fn log_slow_open(&self, stream_id: u32, carries: bool, hs_us: u64) {
        if hs_us < 1_000 || !crate::transport::stats::enabled() {
            return;
        }
        let Some(ready) = self.shared.with(|conn| conn.reader_ready_at(stream_id)) else {
            return;
        };
        tracing::info!(
            lane = self.id,
            stream = stream_id,
            carries,
            hs_us,
            reply_age_us =
                u64::try_from(Instant::now().saturating_duration_since(ready).as_micros())
                    .unwrap_or(u64::MAX),
            "mhd open round trip"
        );
    }
}

#[async_trait::async_trait]
impl crate::transport::multiplex::PoolLane for MhdLane {
    fn id(&self) -> usize {
        self.id
    }

    fn counters(&self) -> &Arc<crate::transport::multiplex::TunnelCounters> {
        &self.counters
    }

    fn is_alive(&self) -> bool {
        !self.shared.is_closed()
    }

    fn mark_dead(&self) {
        self.shared.begin_close(ResetCode::Aborted);
    }

    async fn open_stream(
        &self,
    ) -> Result<crate::transport::multiplex::CarrierStream, crate::transport::multiplex::LaneError>
    {
        use tokio::io::AsyncWriteExt;
        // One clock read per stream open, and the only number that says whether
        // a visitor's first byte waited on this carrier: `open_channel` is the
        // Noise handshake, and the hello and its acknowledgement follow it.
        let opening = Instant::now();
        // The opening's own phases, because the whole of it says only "late":
        // a slow Noise handshake, a slow hello and a slow acknowledgement are
        // three different waits (see `MIN_RTO` for the timer one).
        let hello = crate::protocol::Hello::DataChannelTunnelHello(
            crate::protocol::CURRENT_PROTO_VERSION,
            self.nonce,
        );
        let hello = postcard::to_stdvec(&hello)
            .map_err(|_| crate::transport::multiplex::LaneError::Closed)?;
        // A lane whose slot the server already holds takes one round trip: the
        // hello rides the handshake's opening message and the acknowledgement
        // rides the reply. The lane's first stream cannot, because the server
        // has to reserve before it can answer — so it pays the two flights, and
        // this end learns from it that the slot is held.
        // Only the encrypted data plane has a carrying handshake: a plain opening
        // writes its selector byte and nothing else, so there is no first message
        // to put a hello in and the two flights are the only shape it has.
        // A sealed lane carries nothing: there is no handshake to put a hello in,
        // and a stream that took this branch would be wrapped in Noise on one side
        // and sealed on the other.
        let carries = self.noise.is_some()
            && self.registered.load(std::sync::atomic::Ordering::Relaxed)
            && !self.shared.has_lane_root();
        // **The one round trip this phase removes.** Lane establishment already
        // proved the session and reserved its slot; a later plain stream on the
        // same lane has nothing new to prove, and `REGISTERED_SELECTOR` tells the
        // server so. Without this, every visitor's first byte waits for an
        // acknowledgement of something settled before the visitor existed.
        let plain_registered = self.skips_open_ack();
        // `hs_at` is stamped **after** the channel is open and **before** the
        // hello goes out, so the two numbers below are the two waits a visitor
        // can pay and not the three they look like: `hs_us` is the handshake
        // (which, in the carrying shape, already contains the hello) and `ack_us`
        // is the acknowledgement. Stamped before the branch instead — as this was
        // first written — `hs_us` measured the preparation and read a flat `1`,
        // which cost a round of believing the handshake was free.
        let ack_at: Option<Instant>;
        // Where the open's first millisecond goes: everything before the branch
        // (the hello's serialisation and the closed check) against the channel
        // call itself. `lock_wait` already showed the lock is two microseconds, so
        // one of these two owns the rest.
        let preface_us = u64::try_from(opening.elapsed().as_micros()).unwrap_or(u64::MAX);
        crate::transport::stats::note_open_phase(3, preface_us);
        let (stream_id, stream, ack, hs_us) = if carries {
            let (id, stream, theirs) = self.open_channel_carrying(&hello).await?;
            let hs = u64::try_from(opening.elapsed().as_micros()).unwrap_or(u64::MAX);
            // The reply's payload arrived with the handshake, so this phase is
            // parsing and nothing else. Stamped here for the same reason the plain
            // branch is: without it, `ack_us` measured the whole handshake and the
            // two phases read identical (which is how this was found).
            ack_at = Some(Instant::now());
            let ack = postcard::from_bytes::<crate::protocol::Ack>(&theirs)
                .map_err(|_| crate::transport::multiplex::LaneError::Closed)?;
            (id, stream, ack, hs)
        } else {
            let (id, mut stream) = self.open_channel_with_id().await?;
            let hs = u64::try_from(opening.elapsed().as_micros()).unwrap_or(u64::MAX);
            crate::transport::stats::note_open_phase(4, hs.saturating_sub(preface_us));
            stream
                .write_all(&hello)
                .await
                .map_err(|_| crate::transport::multiplex::LaneError::Closed)?;
            stream
                .flush()
                .await
                .map_err(|_| crate::transport::multiplex::LaneError::Closed)?;
            if plain_registered {
                // Nothing is coming back. The acknowledge this used to wait for
                // proved the lane's registration, which the selector already said;
                // `Ack::Ok` here is the same verdict the server would have given,
                // produced locally because there is nothing left to ask it.
                ack_at = None;
                (id, stream, crate::protocol::Ack::Ok, hs)
            } else {
                // Stamped before the read: it used to sit beside its own `elapsed()`
                // and always read zero, hiding this phase entirely.
                ack_at = Some(Instant::now());
                let ack = crate::protocol::read_ack(&mut stream)
                    .await
                    .map_err(|_| crate::transport::multiplex::LaneError::Closed)?;
                (id, stream, ack, hs)
            }
        };
        self.log_slow_open(stream_id, carries, hs_us);
        // The acknowledgement's wait: from the hello going out to its answer —
        // or, in the carrying shape, from the handshake returning to the reply's
        // payload being parsed.
        let ack_us = ack_at.map_or(0, |at| {
            u64::try_from(at.elapsed().as_micros()).unwrap_or(u64::MAX)
        });
        // Both phases into histograms, every open: the line further down prints
        // only past five milliseconds, which is a sample of the worst (see
        // `stats::note_open_phase`).
        crate::transport::stats::note_open_phase(0, hs_us);
        // Phase 1 is the *acknowledgement's* wait, so an open that never waits for
        // one contributes nothing to it. Recording a zero there would drag the
        // histogram's median down with opens that did no such thing, and the
        // remaining sample is the one that means something: the opens that still
        // pay it.
        if ack_at.is_some() {
            crate::transport::stats::note_open_phase(1, ack_us);
        }
        // The server reserved this lane's slot on this open, so the next one can
        // carry its hello in the handshake's opening message and be answered in
        // the reply: one round trip instead of two.
        if matches!(ack, crate::protocol::Ack::Ok) {
            self.registered
                .store(true, std::sync::atomic::Ordering::Relaxed);
            // The server installs its root before it writes this acknowledgement,
            // so by the time it arrives both ends hold the same value and every
            // later stream can be sealed.
            self.seal_from_now();
        }
        match ack {
            crate::protocol::Ack::Ok => {
                let us = u64::try_from(opening.elapsed().as_micros()).unwrap_or(u64::MAX);
                crate::transport::stats::note_open_handshake(hs_us);
                tracing::debug!(
                    lane = self.id,
                    us,
                    hs_us,
                    ack_us,
                    "mhd stream opened and acknowledged"
                );
                // A hundred milliseconds is fifty times the round trip a healthy
                // path here measures, so an open past it is a stall and worth the
                // four numbers that tell its four causes apart (`Conn::budget`).
                // Five milliseconds behind the stats switch, the same scale as the
                // server's two halves of this wait. At a hundred milliseconds this line
                // reported nothing on a cell whose tail is twenty: the instrument was
                // four times coarser than the defect it was written to find.
                //
                // `info!`, like the two server-side lines and for the same reason:
                // the configuration page promises all three at `info` while the switch
                // is set, and a `debug!` line is invisible in a release run's default
                // filter — which is precisely the run whose SLO failure needs it.
                if us >= 5_000 && crate::transport::stats::enabled() {
                    let (credit, window, buffer, queued, retransmits) = self.shared.with(|conn| {
                        let (credit, window, buffer, queued) = conn.budget();
                        (
                            credit,
                            window,
                            buffer,
                            queued,
                            conn.stream_retransmits(stream_id),
                        )
                    });
                    // The split matters as much as the total: a wait in the
                    // handshake, a wait for the acknowledgement and a wait on the
                    // budgets are three different defects, and the line below only
                    // says which *budget* was short — which is the answer to a
                    // question this line assumed had already been asked.
                    tracing::info!(
                        lane = self.id,
                        us,
                        hs_us = hs_us,
                        ack_us = ack_us,
                        credit,
                        window,
                        buffer,
                        queued_streams = queued,
                        retransmits,
                        "mhd slow stream open: what the write budgets had left"
                    );
                }
                Ok(stream)
            }
            _ => Err(crate::transport::multiplex::LaneError::Closed),
        }
    }
}

/// The listener's own cadence, for the switch that reports the carrier's cost.
///
/// The receive side had no instrument at all: a datagram the dispatcher has not
/// taken yet is invisible to every counter the connection keeps, so a stall
/// measured on the *sender's* side could sit unexplained while the receiver was
/// the one not being fed. One line a second, and the number that matters is the
/// longest gap between batches — that is the whole of what a waiting reader pays.
/// Datagrams taken from the **listener's** sockets, since the last report.
///
/// Split from the pump's count because one `receive` serves both readers: summing
/// them together made a listener that read 20 000 a second indistinguishable from
/// a pump that did, and those are different defects in different places
/// (`HANDOFF-archive.md` §4.113).
static LISTENER_READ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Datagrams taken from a **dialing lane's** own socket, since the last report.
static PUMP_READ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Datagrams the listener read and **handed to a lane it already knew**.
///
/// The last number between "read" and "counted by a connection": if it is large
/// while the lanes' own totals are small, the loss is inside the callback; if it
/// is small while `batches` and the reads are large, the reads are not finding
/// the lanes at all.
static ROUTED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Datagrams the listener read and could not route, since the last report.
///
/// **The last silent drop.** An id the table does not hold, on a packet that is
/// not opening a stream, is discarded with no counter and no line — which is
/// indistinguishable from a sender that never posted it, and for a whole round
/// that ambiguity hid a direction losing 97 % of its datagrams
/// (`HANDOFF-archive.md` §4.111).
static UNROUTED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[derive(Default)]
struct Cadence {
    batches: u64,
    last: Option<Instant>,
    max_gap: std::time::Duration,
    reported_at: Option<Instant>,
}

/// Fold one batch into the listener's cadence, printing once a second.
fn report_dispatch(cadence: &mut Cadence) {
    let now = Instant::now();
    if let Some(last) = cadence.last {
        let gap = now.saturating_duration_since(last);
        if gap > cadence.max_gap {
            cadence.max_gap = gap;
        }
    }
    cadence.last = Some(now);
    cadence.batches += 1;
    // The clock starts on the first batch that ever arrives, not on the first one
    // that prints: initialising it inside the print branch leaves it `None` for
    // ever, `since == now`, and the line never appears.
    let since = *cadence.reported_at.get_or_insert(now);
    if !crate::transport::stats::enabled() || now.duration_since(since).as_secs() < 1 {
        return;
    }
    cadence.reported_at = Some(now);
    tracing::debug!(
        batches = cadence.batches,
        max_gap_us = u64::try_from(cadence.max_gap.as_micros()).unwrap_or(u64::MAX),
        unrouted = UNROUTED.swap(0, std::sync::atomic::Ordering::Relaxed),
        datagrams = LISTENER_READ.swap(0, std::sync::atomic::Ordering::Relaxed),
        pump_read = PUMP_READ.swap(0, std::sync::atomic::Ordering::Relaxed),
        routed = ROUTED.swap(0, std::sync::atomic::Ordering::Relaxed),
        "mhd listener cadence"
    );
    cadence.batches = 0;
    cadence.max_gap = std::time::Duration::ZERO;
}

/// The listener's cap on live connections: see [`MAX_CONNECTIONS`].
///
/// A refused datagram is dropped without a reply: the carrier must not become
/// an amplifier, and the peer that guesses no id learns nothing.
static CONNECTION_TABLE_FULL: crate::logging::RepeatNotice = crate::logging::RepeatNotice::new();

fn admit(registry: &mut std::collections::HashMap<u32, Arc<Shared>>, id: u32) -> bool {
    if registry.len() < MAX_CONNECTIONS {
        return true;
    }
    CONNECTION_TABLE_FULL.report(
        || {
            tracing::warn!(
                "mhd listener refused a new connection: its table holds {MAX_CONNECTIONS} and \
                 the cap is full. Further refusals are logged at debug level."
            );
        },
        || tracing::debug!("mhd listener refused connection {id}: table full"),
    );
    false
}

/// The listening end: one socket per core, one connection per id it has never
/// seen, and one dispatcher per socket that routes.
pub(crate) struct MhdListener {
    addr: SocketAddr,
    incoming: tokio::sync::mpsc::UnboundedReceiver<Arc<MhdLane>>,
    /// Every connection the listener admitted, so shutdown can end them.
    ///
    /// An accepted lane's sender pump holds a clone of a *listening* socket;
    /// leaving one alive after the listener stops keeps the port bound (and,
    /// under `SO_REUSEPORT`, lets a restarted server's traffic land on the
    /// dead one). Closing each connection releases its socket.
    registry: Arc<parking_lot::Mutex<std::collections::HashMap<u32, Arc<Shared>>>>,
    /// Held so a dropped listener closes its sockets: the dispatcher tasks
    /// each hold one socket, and a listener nobody polls has no other way to
    /// release the port.
    _sockets: Vec<Arc<UdpSocket>>,
    /// One handle per dispatcher, so a test can wait for the task to **end**
    /// rather than infer it from the stop channel having been set
    /// (`HANDOFF-archive.md` §4.172). Dropping a handle detaches, which is what the
    /// listener did before it kept them.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "written by `bind` and read by the dispatcher-release test;                       dropping a handle detaches, which is the production behaviour"
        )
    )]
    dispatchers: Vec<tokio::task::JoinHandle<()>>,
    /// Stops the dispatchers when the listener goes away.
    stop: tokio::sync::watch::Sender<bool>,
    _next_id: Arc<std::sync::atomic::AtomicUsize>,
}

/// How many listening sockets one acceptor binds.
fn listener_socket_count() -> usize {
    std::thread::available_parallelism()
        .map_or(1, std::num::NonZeroUsize::get)
        .clamp(1, 4)
}

/// One non-blocking UDP socket, sharing its port with the listener's other
/// sockets where the platform has `SO_REUSEPORT`, so the kernel can spread
/// arriving 4-tuples over several sockets instead of one.
fn shared_socket(addr: SocketAddr) -> std::io::Result<UdpSocket> {
    use socket2::{Domain, Protocol, Socket, Type};
    let socket = Socket::new(Domain::for_address(addr), Type::DGRAM, Some(Protocol::UDP))?;
    // `SO_REUSEPORT` is a Unix option and `socket2` does not expose it on
    // Windows, where the nearest thing (`SO_REUSEADDR`) would let another
    // process take this port. Without it a second socket cannot bind, and
    // `bind_listener_sockets` already reads that as "this host gets one socket".
    #[cfg(unix)]
    socket.set_reuse_port(true)?;
    socket.set_nonblocking(true)?;
    socket.bind(&addr.into())?;
    let std_socket: std::net::UdpSocket = socket.into();
    let socket = UdpSocket::from_std(std_socket)?;
    tune_socket(&socket);
    Ok(socket)
}

/// Bind the sockets this listener dispatches from: the first takes the port, the
/// rest share it. Without `SO_REUSEPORT` — on Windows, where the option does
/// not exist — the address cannot be bound twice and the fallback is one socket,
/// which is what the carrier had before.
fn bind_listener_sockets(addr: SocketAddr) -> std::io::Result<Vec<Arc<UdpSocket>>> {
    let first = shared_socket(addr)?;
    let bound = first.local_addr()?;
    let want = listener_socket_count();
    let mut sockets = vec![Arc::new(first)];
    for _ in 1..want {
        match shared_socket(bound) {
            Ok(socket) => sockets.push(Arc::new(socket)),
            Err(_) => break,
        }
    }
    Ok(sockets)
}

/// One socket's dispatcher: read a run, route what it carried.
///
/// It stops on `stop`, which is what lets a restarted server bind the port
/// alone: a dispatcher that outlived its listener would keep a `SO_REUSEPORT`
/// socket bound and take a share of the next server's datagrams.
fn spawn_dispatcher(
    socket: Arc<UdpSocket>,
    registry: Arc<parking_lot::Mutex<std::collections::HashMap<u32, Arc<Shared>>>>,
    tx: tokio::sync::mpsc::UnboundedSender<Arc<MhdLane>>,
    next_id: Arc<std::sync::atomic::AtomicUsize>,
    mut stop: tokio::sync::watch::Receiver<bool>,
) -> tokio::task::JoinHandle<()> {
    #[cfg(target_os = "linux")]
    let mut batch = crate::transport::udp_batch::RecvBatch::new(16, 2048);
    #[cfg(not(target_os = "linux"))]
    let mut batch = Batch::new();
    tokio::spawn(async move {
        let mut cadence = Cadence::default();
        loop {
            // One wake per connection per batch. Waking inside the per-datagram
            // path would schedule the same reader and the same sender once per
            // datagram, and a batch is thirty-two of them.
            let mut touched: Vec<Arc<Shared>> = Vec::new();
            let read = tokio::select! {
                changed = stop.changed() => {
                    let _ = changed;
                    return;
                }
                read = receive(&socket, &mut batch, &LISTENER_READ, |from, datagram| {
                    let Ok(packet) = crate::transport::mhd::wire::decode(datagram) else {
                        // **Counted, not silent.** This path used to `return` with
                        // nothing recorded, so a listener that rejected every
                        // datagram of one direction looked exactly like one that
                        // received none — the difference between "the sender never
                        // posted it" and "the receiver threw it away"
                        // (`HANDOFF-archive.md` §4.111). It feeds the same per-second
                        // refusal line the connection-level rejects use.
                        crate::transport::stats::note_rejected("malformed_decode");
                        return;
                    };
                    // **A lane is only created by a datagram that could be opening
                    // one.** The wire format carries no binding before the handshake, so
                    // "a packet whose id it has never seen starts a connection" admits
                    // whatever happens to decode: a stray datagram gets a `Shared`, a
                    // `Conn`, a sender task and a window, unauthenticated, bounded only
                    // by `MAX_CONNECTIONS`. Measured as 29 such lanes in one
                    // seven-minute run — ids scattered across the whole `u32` range
                    // where the client's own minter is sequential — and they show up in
                    // every per-lane instrument as lanes that are not lanes.
                    //
                    // A real client's first datagram is a stream at offset zero carrying
                    // its selector byte, so requiring exactly that costs a real
                    // connection nothing and makes a stray one free to drop.
                    let opening = matches!(
                        packet.frame,
                        crate::transport::mhd::wire::Frame::Stream { offset: 0, data, .. }
                            if !data.is_empty()
                    );
                    let now = Instant::now();
                    {
                        let existing = registry.lock().get(&packet.id).cloned();
                        if let Some(shared) = existing {
                            ROUTED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            if let Err(reason) = shared.with(|conn| conn.on_datagram(now, datagram))
                            {
                                tracing::debug!("mhd listener dropped a datagram: {reason:?}");
                            }
                            if !touched.iter().any(|seen| Arc::ptr_eq(seen, &shared)) {
                                touched.push(Arc::clone(&shared));
                            }
                            return;
                        }
                    }
                    if !opening {
                        UNROUTED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        return;
                    }
                    {
                        // How much of the *receive callback* goes into
                        // admitting a lane: the registry lock, the admission
                        // table, a `Conn`, a `Shared`, a spawned sender task and
                        // two insertions. All of it runs before the next `recv`
                        // of this batch, so bulk traffic and a new lane's first
                        // packet share one task's critical section — which is the
                        // last candidate for the handshake delay the slow-open
                        // population shows below the retransmission floor.
                        let admitting = Instant::now();
                        let mut table = registry.lock();
                        if !admit(&mut table, packet.id) {
                            return;
                        }
                        let shared = Shared::new(
                            Conn::new(packet.id, false),
                            crate::transport::health::SessionHealth::new(),
                        );
                        shared.with(|conn| {
                            // The result used to be discarded here while the *routed*
                            // path logged it, so a lane whose opening datagram was
                            // refused said nothing at all — and the artifact shows
                            // every accepting end's first sighting one number too
                            // high (`HANDOFF-archive.md` §4.182). A refusal on the admitting
                            // call is the one place that can explain a missing number
                            // zero.
                            if let Err(reason) = conn.on_datagram(now, datagram) {
                                tracing::debug!("mhd listener refused an admitting datagram: {reason:?}");
                            }
                        });
                        table.insert(packet.id, Arc::clone(&shared));
                        drop(table);
                        let id = next_id.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        // Detached, not forgotten: dropping the handle lets the
                        // task's allocation go when the sender ends, and
                        // `mem::forget` would leak one per admitted lane.
                        drop(spawn_sender(Arc::clone(&socket), from, Arc::clone(&shared)));
                        let lane = Arc::new(MhdLane {
                            id,
                            counters: crate::transport::multiplex::TunnelCounters::for_lane_with(
                                Some(Arc::clone(&shared.health)),
                            ),
                            shared,
                            noise: None,
                            nonce: [0u8; crate::protocol::HASH_WIDTH_IN_BYTES],
                            registered: std::sync::atomic::AtomicBool::new(false),
                            lane_hash: std::sync::Mutex::new(None),
                        });
                        // The lane's owner is gone (the listener dropped): the
                        // dispatcher keeps routing for the connections it
                        // already has, and the listener's `stop` ends it. The
                        // lane itself is dropped here, which closes its
                        // connection.
                        let _ = tx.send(lane);
                        crate::transport::stats::note_lane_admit(admitting.elapsed());
                    }
                }) => read,
            };
            if read.is_err() {
                return;
            }
            // The receive side had no instrument at all, which is why a stall
            // measured entirely on the *sender's* side could sit unexplained: a
            // datagram the dispatcher has not taken yet is invisible to every
            // counter the connection keeps. One line a second says whether this
            // task is being fed — the gap between batches is the whole of what a
            // waiting reader can be paying.
            report_dispatch(&mut cadence);
            for shared in touched.drain(..) {
                wake_touched(&shared);
                shared.wake_writers();
                shared.wake_pump();
                shared.wake_streams();
            }
            // A socket that always has data would keep this task ready on every
            // await and starve the connection pumps, whose acknowledgements are
            // what let the senders forget the data. Yield once per batch so an
            // ack goes out well inside the window it describes.
            tokio::task::yield_now().await;
        }
    })
}

impl MhdListener {
    /// Bind the listener and start one dispatcher per socket.
    pub(crate) fn bind(addr: SocketAddr) -> std::io::Result<Self> {
        let sockets = bind_listener_sockets(addr)?;
        let bound = sockets[0].local_addr()?;
        let (tx, incoming) = tokio::sync::mpsc::unbounded_channel();
        let registry: Arc<parking_lot::Mutex<std::collections::HashMap<u32, Arc<Shared>>>> =
            Arc::new(parking_lot::Mutex::new(std::collections::HashMap::new()));
        let next_id = Arc::new(std::sync::atomic::AtomicUsize::new(1));
        let (stop, stop_rx) = tokio::sync::watch::channel(false);
        let mut dispatchers = Vec::with_capacity(sockets.len());
        for socket in &sockets {
            dispatchers.push(spawn_dispatcher(
                Arc::clone(socket),
                Arc::clone(&registry),
                tx.clone(),
                Arc::clone(&next_id),
                stop_rx.clone(),
            ));
        }
        Ok(Self {
            addr: bound,
            incoming,
            registry,
            _sockets: sockets,
            dispatchers,
            stop,
            _next_id: next_id,
        })
    }

    /// The address it bound.
    pub(crate) fn local_addr(&self) -> SocketAddr {
        self.addr
    }

    #[cfg(test)]
    /// The listening sockets, so a test can watch the dispatcher's handle go.
    ///
    /// The field's underscore says "held, never read by the product"; this accessor
    /// is the one reader, which is why the lint is waived here rather than by
    /// renaming a field whose name carries that meaning.
    #[expect(
        clippy::used_underscore_binding,
        reason = "the test accessor is the only reader of a field the product holds"
    )]
    pub(crate) fn test_sockets(&self) -> &[Arc<UdpSocket>] {
        &self._sockets
    }

    #[cfg(test)]
    /// Take the dispatcher handles: awaiting them is how a test learns that the
    /// tasks **ended** rather than that they were asked to.
    pub(crate) fn test_take_dispatchers(&mut self) -> Vec<tokio::task::JoinHandle<()>> {
        std::mem::take(&mut self.dispatchers)
    }

    #[cfg(test)]
    /// How many connections the listener still holds.
    pub(crate) fn test_registry_len(&self) -> usize {
        self.registry.lock().len()
    }

    /// End every connection this listener admitted, and stop its dispatchers.
    ///
    /// Called when the listener stops serving: a lane that outlived shutdown
    /// would hold a listening socket bound, and the restarted server would
    /// share the port with a connection table nobody reads. The dispatchers are
    /// stopped with the lanes — leaving one reading would keep a `SO_REUSEPORT`
    /// socket bound and take a share of the next server's datagrams.
    ///
    /// **The listening sockets themselves go when the listener is dropped**, not
    /// here: this takes `&self`, and a struct that cleared its own handles would
    /// have to be `&mut`. So the port is free once the listener is gone, which is
    /// what a shutting-down server does — `close_all` then drop — and the
    /// rebound-port test (`HANDOFF-archive.md` §4.172) exercises exactly that order.
    pub(crate) fn close_all(&self) {
        let _ = self.stop.send(true);
        let mut table = self.registry.lock();
        for shared in table.values() {
            shared.close(ResetCode::Aborted);
        }
        table.clear();
    }

    /// The next connection a peer opens.
    ///
    /// A datagram naming an id this end has never seen starts the connection:
    /// there is no handshake to wait for, which is the point of the carrier.
    pub(crate) async fn accept(&mut self) -> Option<Arc<MhdLane>> {
        self.incoming.recv().await
    }
}

/// A listener that is dropped without an explicit shutdown still releases its
/// port: the dispatchers are told to stop, and the sockets follow when they do.
impl Drop for MhdListener {
    fn drop(&mut self) {
        let _ = self.stop.send(true);
    }
}

/// The wire id of the next connection this process dials.
///
/// **Randomly seeded, then sequential**, which is exactly the property the
/// listener needs. Its registry is keyed by this number alone (`MhdLane` ids are
/// not namespaced by peer address), so two dialers that picked the same value are
/// routed into each other: a process-local counter starting at zero did that to
/// the first lane of *every* client, and the second client's packets were
/// delivered to the first one's connection, which accepted them because
/// `apply_datagram` only rejects a packet whose id differs from its own
/// (`HANDOFF-archive.md` §4.100).
///
/// A random *seed* rather than a random value per lane: the sequence keeps one
/// process's own lanes distinct by construction, so the only way to collide is
/// for two processes to draw the same 32-bit start — one chance in 2^32 per
/// pair, instead of certainty.
///
/// The fallback is a constant, not a panic: a host whose system RNG fails loses
/// the collision property and nothing else, and refusing to open a data channel
/// over it would be a worse trade.
fn next_wire_id() -> u32 {
    use rand::TryRng;
    use std::sync::atomic::{AtomicU32, Ordering};
    /// Zero until the first call seeds it; `fetch_add` then hands out 0, 1, 2…
    /// from that base.
    static NEXT: AtomicU32 = AtomicU32::new(0);
    static SEED: std::sync::Once = std::sync::Once::new();
    SEED.call_once(|| {
        let mut base = [0u8; 4];
        let seed = if rand::rngs::SysRng.try_fill_bytes(&mut base).is_ok() {
            u32::from_le_bytes(base)
        } else {
            1
        };
        NEXT.store(seed, Ordering::Relaxed);
    });
    NEXT.fetch_add(1, Ordering::Relaxed)
}

#[cfg(test)]
mod lane_tests {
    #![expect(
        clippy::unwrap_used,
        reason = "tests unwrap values they just constructed"
    )]
    #![expect(
        clippy::panic,
        reason = "a stalled round trip is exactly what these tests exist to \
                  catch, and a panic names the step that stalled"
    )]
    use super::*;
    use crate::transport::multiplex::PoolLane;
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// The transport seam: a dialing lane opens one stream and a listening lane
    /// reads it back, over real UDP sockets.
    ///
    /// The stream here is a bare channel, not a pool open: a pool open carries
    /// the tunnel hello and waits for the server's ack, which only the server
    /// speaks (the integration suite covers that path).
    /// A datagram that is not opening a stream does not create a lane.
    ///
    /// The listener's rule used to be "a decodable packet with an unseen id starts a
    /// connection", which admits whatever happens to decode: measured as 29 stray lanes
    /// in one seven-minute run, with ids scattered across the whole `u32` range where the
    /// client's own minter is sequential. They cost a `Shared`, a `Conn`, a sender task
    /// and a window each, unauthenticated, and they appear in every per-lane instrument as
    /// lanes that are not lanes.
    #[tokio::test]
    async fn a_datagram_that_is_not_opening_a_stream_creates_no_lane() {
        let addr: SocketAddr = "127.0.0.1:0".parse().unwrap();
        let mut listener = MhdListener::bind(addr).unwrap();
        let bound = listener.local_addr();
        let from: SocketAddr = "127.0.0.1:0".parse().unwrap();
        let socket = Arc::new(tokio::net::UdpSocket::bind(from).await.unwrap());
        socket.connect(bound).await.unwrap();

        // A decodable packet with an id nobody has used, carrying no stream bytes: the
        // shape a stray datagram takes.
        let mut out = Vec::new();
        let written = crate::transport::mhd::wire::encode_control(
            &mut out,
            0xDEAD_BEEF,
            0,
            Some(crate::transport::mhd::wire::Ack::default()),
            crate::transport::mhd::wire::Frame::None,
        );
        assert!(written.is_some(), "the stray packet must be encodable");
        socket.send(&out).await.unwrap();

        assert!(
            tokio::time::timeout(Duration::from_millis(200), listener.accept())
                .await
                .is_err(),
            "a datagram that opens nothing must not become a connection"
        );
    }

    #[tokio::test]
    async fn a_lane_opens_a_stream_the_listener_accepts() {
        let addr: SocketAddr = "127.0.0.1:0".parse().unwrap();
        let mut listener = MhdListener::bind(addr).unwrap();
        let bound = listener.local_addr();
        let dialer = MhdLane::dial(bound, 3, None, [7u8; crate::protocol::HASH_WIDTH_IN_BYTES])
            .await
            .unwrap();

        let mut stream = dialer.open_channel().await.unwrap();
        tokio::spawn(async move {
            stream.write_all(b"lane to lane").await.unwrap();
            stream.shutdown().await.unwrap();
        });

        let accepted = tokio::time::timeout(Duration::from_secs(5), listener.accept())
            .await
            .unwrap()
            .unwrap();
        let waiting = tokio::time::timeout(Duration::from_secs(5), accepted.wait_stream()).await;
        let Some(Some(mut inbound)) = waiting.ok() else {
            unreachable!("the listener must accept the stream")
        };
        let mut got = Vec::new();
        let selector = tokio::time::timeout(Duration::from_secs(5), inbound.read_u8())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(selector, crate::protocol::PLAIN_SELECTOR);
        let read =
            tokio::time::timeout(Duration::from_secs(5), inbound.read_to_end(&mut got)).await;
        let Ok(Ok(_)) = read else {
            unreachable!("the read must finish: got {got:?}")
        };
        assert_eq!(got, b"lane to lane");
        assert!(PoolLane::is_alive(&*accepted));
    }

    /// Two clients dialling one listener are two lanes, not one.
    ///
    /// The listener keys its connection table by the wire id **alone**, so a
    /// process-local counter starting at zero made the first lane of every client
    /// the same number: the second client's datagrams were delivered to the first
    /// one's connection — which accepted them, because `apply_datagram` only
    /// rejects a packet whose id differs from its own — so the second lane was
    /// never admitted and its open answered "the lane is gone" (`HANDOFF.md`
    /// §4.100).
    ///
    /// The two dials deliberately pass the **same** label: that is what two
    /// client processes look like to this end, each counting from its own zero.
    #[tokio::test]
    async fn two_clients_that_count_from_zero_are_two_lanes() {
        let addr: SocketAddr = "127.0.0.1:0".parse().unwrap();
        let mut listener = MhdListener::bind(addr).unwrap();
        let bound = listener.local_addr();

        let first = MhdLane::dial(bound, 1, None, [3u8; crate::protocol::HASH_WIDTH_IN_BYTES])
            .await
            .unwrap();
        let second = MhdLane::dial(bound, 1, None, [4u8; crate::protocol::HASH_WIDTH_IN_BYTES])
            .await
            .unwrap();

        // A lane has no handshake: its first stream is what admits it.
        let mut a_stream = first.open_channel().await.unwrap();
        let mut b_stream = second.open_channel().await.unwrap();
        a_stream.write_all(b"first").await.unwrap();
        b_stream.write_all(b"second").await.unwrap();

        let a = tokio::time::timeout(Duration::from_secs(5), listener.accept())
            .await
            .unwrap()
            .unwrap();
        let b = tokio::time::timeout(Duration::from_secs(5), listener.accept())
            .await
            .unwrap()
            .unwrap();

        let id_a = a.shared.with(|conn| conn.wire_id());
        let id_b = b.shared.with(|conn| conn.wire_id());
        assert_ne!(
            id_a, id_b,
            "two clients must not share one wire id: the listener routes by it alone"
        );
    }

    /// A yamux session over one mhd stream carries four independent streams and
    /// loses no byte of them.
    ///
    /// This is the seam the multiplexed-lane experiment depended on: four data
    /// channels, each a multiplexed stream over one carrier stream, a megabyte
    /// each, and a count the peer has to confirm. It exists because that
    /// experiment lost frames in the integration suite (four readers ending at
    /// sequences 150, 176, 195 and 201 while 202 were sent), and the first
    /// question is whether the loss is here or in the pool above it.
    #[cfg(feature = "multiplex")]
    #[tokio::test]
    async fn a_multiplexed_stream_carries_four_streams_without_losing_bytes() {
        use crate::transport::multiplex::{ClientTunnel, mux_config, run_server_tunnel};

        const PAYLOAD: u64 = 1024 * 1024;
        const STREAMS: usize = 4;

        let addr: SocketAddr = "127.0.0.1:0".parse().unwrap();
        let mut listener = MhdListener::bind(addr).unwrap();
        let bound = listener.local_addr();
        let dialer = MhdLane::dial(
            bound,
            21,
            None,
            [11u8; crate::protocol::HASH_WIDTH_IN_BYTES],
        )
        .await
        .unwrap();

        // The server end: read the selector, hand the stream to a yamux session,
        // and count what each inbound stream carried before answering with the
        // count. Counting rather than echoing keeps the test one-directional, so a
        // failure names the direction that lost bytes.
        let server = tokio::spawn(async move {
            let accepted = listener.accept().await.unwrap();
            let mut inbound = accepted.wait_stream().await.unwrap();
            assert_eq!(
                inbound.read_u8().await.unwrap(),
                crate::protocol::PLAIN_SELECTOR
            );
            let (tx, mut rx) = tokio::sync::mpsc::channel(8);
            tokio::spawn(run_server_tunnel(inbound, mux_config(), tx));
            while let Some(stream) = rx.recv().await {
                tokio::spawn(async move {
                    let (mut r, mut w) = tokio::io::split(stream);
                    let mut buf = vec![0u8; 16 * 1024];
                    let mut total: u64 = 0;
                    loop {
                        match r.read(&mut buf).await {
                            Ok(0) => break,
                            Ok(n) => total += n as u64,
                            Err(e) => {
                                // A reset loses the tail exactly the way a
                                // truncation would; naming it is what tells the
                                // two apart.
                                eprintln!("server stream ended with {e:?} after {total} bytes");
                                break;
                            }
                        }
                    }
                    let _ = w.write_all(&total.to_be_bytes()).await;
                    let _ = w.flush().await;
                });
            }
        });

        let stream = dialer.open_channel().await.unwrap();
        let (_shutdown, ended) = tokio::sync::watch::channel(false);
        let tunnel = ClientTunnel::start(stream, mux_config(), ended);

        let mut senders = Vec::with_capacity(STREAMS);
        for index in 0..STREAMS {
            let tunnel = tunnel.clone();
            senders.push(tokio::spawn(async move {
                let mut stream = tunnel.open_stream().await.unwrap();
                let chunk = vec![u8::try_from(index).unwrap_or(0); 16 * 1024];
                let mut sent = 0u64;
                while sent < PAYLOAD {
                    let take = usize::try_from((PAYLOAD - sent).min(chunk.len() as u64)).unwrap();
                    stream.write_all(&chunk[..take]).await.unwrap();
                    sent += take as u64;
                }
                stream.flush().await.unwrap();
                stream.shutdown().await.unwrap();
                let mut answer = [0u8; 8];
                stream.read_exact(&mut answer).await.unwrap();
                u64::from_be_bytes(answer)
            }));
        }
        for (index, sender) in senders.into_iter().enumerate() {
            // The module opts into `panic` for exactly this: a stalled stream is
            // the failure this test exists to catch, and the panic names which
            // one.
            let Ok(joined) = tokio::time::timeout(Duration::from_secs(20), sender).await else {
                panic!("stream {index} stalled")
            };
            let counted = joined.unwrap();
            assert_eq!(counted, PAYLOAD, "stream {index} lost bytes");
        }
        drop(tunnel);
        server.abort();
    }

    /// A stream carries a real conversation: many round trips, each one a
    /// request the peer answers. This is the shape every forwarded TCP channel
    /// has, and it is where a lost wake-up or a stalled credit shows up.
    #[tokio::test]
    async fn a_stream_carries_a_hundred_round_trips() {
        let addr: SocketAddr = "127.0.0.1:0".parse().unwrap();
        let mut listener = MhdListener::bind(addr).unwrap();
        let bound = listener.local_addr();
        let dialer = MhdLane::dial(bound, 4, None, [9u8; crate::protocol::HASH_WIDTH_IN_BYTES])
            .await
            .unwrap();
        let mut client = dialer.open_channel().await.unwrap();

        let opening = tokio::spawn(async move {
            let accepted = listener.accept().await.unwrap();
            let mut server = accepted.wait_stream().await.unwrap();
            // The opening byte is the transport selector, which the server
            // consumes before any application data.
            let mut selector = [0u8; 1];
            server.read_exact(&mut selector).await.unwrap();
            assert_eq!(selector[0], crate::protocol::PLAIN_SELECTOR);
            let mut got = vec![0u8; 1024];
            loop {
                match server.read_exact(&mut got).await {
                    Ok(_) => {
                        tokio::io::AsyncWriteExt::write_all(&mut server, &got)
                            .await
                            .unwrap();
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
                    Err(e) => panic!("server read failed: {e}"),
                }
            }
        });

        let mut wr = [0u8; 1024];
        let mut rd = [0u8; 1024];
        for step in 0u8..100 {
            wr[0] = step;
            let round = async {
                tokio::io::AsyncWriteExt::write_all(&mut client, &wr)
                    .await
                    .unwrap();
                tokio::io::AsyncReadExt::read_exact(&mut client, &mut rd)
                    .await
                    .unwrap();
            };
            tokio::time::timeout(Duration::from_secs(5), round)
                .await
                .unwrap_or_else(|_| panic!("round trip {step} stalled"));
            assert_eq!(wr, rd);
        }
        drop(client);
        opening.await.unwrap();
    }

    /// The same conversation through the Noise record stream: this is the
    /// product's actual stream stack, and the handshake runs inside the stream
    /// open, which is where a partial read or a stalled credit would show.
    #[cfg(feature = "noise")]
    #[tokio::test]
    async fn a_noise_stream_carries_a_hundred_round_trips() {
        use crate::config::NoiseConfig;
        use crate::config::parsing::MaskedString;

        let client_keys = NoiseConfig {
            public_key: "mEnUEACy9UrTBmwoCJb6fcKWBRdvfD9XzuBVsroOLFg=".to_owned(),
            private_key: MaskedString::from("8JlJQXXN0lFqz5ghIjJRq3bfRiCDKJHuXxbfu5jIxWE="),
        };
        let server_keys = NoiseConfig {
            public_key: "zDdpcSQP+7Y5Mr+7UdEZMkz3gO6NGbQ1hko8/yt5knE=".to_owned(),
            private_key: MaskedString::from("kQiSRtS3bs8BoGCJYgFnl1FLrTG1lV53Dj8jSjmg8tE="),
        };

        let addr: SocketAddr = "127.0.0.1:0".parse().unwrap();
        let mut listener = MhdListener::bind(addr).unwrap();
        let bound = listener.local_addr();
        let keys = crate::transport::NoiseKeys::from_config(&server_keys).unwrap();
        let opening = tokio::spawn(async move {
            let accepted = listener.accept().await.unwrap();
            let mut server = accepted.wait_stream().await.unwrap();
            let mut selector = [0u8; 1];
            server.read_exact(&mut selector).await.unwrap();
            assert_eq!(selector[0], crate::protocol::NOISE_SELECTOR);
            let server: crate::transport::multiplex::CarrierStream = Box::new(server);
            let mut server = keys.wrap_responder(server).await.unwrap();
            let mut got = vec![0u8; 1024];
            loop {
                match server.read_exact(&mut got).await {
                    Ok(_) => {
                        tokio::io::AsyncWriteExt::write_all(&mut server, &got)
                            .await
                            .unwrap();
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
                    Err(e) => panic!("server read failed: {e}"),
                }
            }
        });

        let dialer = MhdLane::dial(
            bound,
            5,
            Some(client_keys),
            [3u8; crate::protocol::HASH_WIDTH_IN_BYTES],
        )
        .await
        .unwrap();
        let mut client = dialer.open_channel().await.unwrap();
        let mut wr = [0u8; 1024];
        let mut rd = [0u8; 1024];
        for step in 0u8..100 {
            wr[0] = step;
            let round = async {
                tokio::io::AsyncWriteExt::write_all(&mut client, &wr)
                    .await
                    .unwrap();
                tokio::io::AsyncReadExt::read_exact(&mut client, &mut rd)
                    .await
                    .unwrap();
            };
            tokio::time::timeout(Duration::from_secs(5), round)
                .await
                .unwrap_or_else(|_| panic!("noise round trip {step} stalled"));
            assert_eq!(wr, rd);
        }
        drop(client);
        opening.await.unwrap();
    }

    /// A bulk write whose reader is slow: the sender must keep every byte even
    /// when the reader only drains a slice every few milliseconds, exactly the
    /// shape of an echo service feeding a visitor nobody reads yet.
    #[tokio::test]
    async fn a_bulk_stream_survives_a_slow_reader() {
        let total = 8 * 1024 * 1024;
        let addr: SocketAddr = "127.0.0.1:0".parse().unwrap();
        let mut listener = MhdListener::bind(addr).unwrap();
        let bound = listener.local_addr();
        let dialer = MhdLane::dial(bound, 6, None, [5u8; crate::protocol::HASH_WIDTH_IN_BYTES])
            .await
            .unwrap();
        let mut client = dialer.open_channel().await.unwrap();

        let reading = tokio::spawn(async move {
            let accepted = listener.accept().await.unwrap();
            let mut server = accepted.wait_stream().await.unwrap();
            let mut selector = [0u8; 1];
            server.read_exact(&mut selector).await.unwrap();
            let mut got = vec![0u8; 64 * 1024];
            let mut read = 0usize;
            loop {
                match server.read(&mut got).await {
                    Ok(0) => break,
                    Ok(n) => {
                        read += n;
                        if read % (512 * 1024) < n {
                            tokio::time::sleep(Duration::from_millis(5)).await;
                        }
                    }
                    Err(e) => panic!("server read failed: {e}"),
                }
            }
            read
        });

        let chunk = vec![0xA5u8; 64 * 1024];
        let mut written = 0;
        while written < total {
            client.write_all(&chunk).await.unwrap();
            written += chunk.len();
        }
        client.shutdown().await.unwrap();
        let read = tokio::time::timeout(Duration::from_secs(20), reading)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            read, total,
            "the reader must see every byte the writer sent"
        );
    }

    /// The carrier's cost on a clean path, measured on loopback.
    ///
    /// A diagnostic rather than a gate: the number is a loopback ceiling with no
    /// shaping, so it says how much the engine costs per byte and nothing about
    /// a real path. What it is for is the direction — a change that doubles the
    /// per-byte cost shows up here in seconds, and the bench that would prove a
    /// regression takes minutes and root. Run it with `just mhd-cost`.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    #[ignore = "a diagnostic, not a gate: run it with `just mhd-cost`"]
    async fn a_bulk_stream_costs_what_the_bench_measures() {
        /// This process's user and system CPU time, in seconds.
        ///
        /// `USER_HZ` is 100 on Linux, which is the only platform this
        /// diagnostic runs on; a portable reading would need a crate for one
        /// division.
        fn cpu_seconds() -> f64 {
            const USER_HZ: f64 = 100.0;
            let stat = std::fs::read_to_string("/proc/self/stat").unwrap();
            let tail = stat.rsplit_once(')').unwrap().1;
            let fields: Vec<&str> = tail.split_whitespace().collect();
            let utime: u64 = fields[11].parse().unwrap();
            let stime: u64 = fields[12].parse().unwrap();
            f64::from(u32::try_from(utime + stime).unwrap_or(u32::MAX)) / USER_HZ
        }

        let total = 64 * 1024 * 1024;
        let addr: SocketAddr = "127.0.0.1:0".parse().unwrap();
        let mut listener = MhdListener::bind(addr).unwrap();
        let bound = listener.local_addr();
        let dialer = MhdLane::dial(bound, 21, None, [5u8; crate::protocol::HASH_WIDTH_IN_BYTES])
            .await
            .unwrap();
        let mut client = dialer.open_channel().await.unwrap();

        let reading = tokio::spawn(async move {
            let accepted = listener.accept().await.unwrap();
            let mut server = accepted.wait_stream().await.unwrap();
            let mut selector = [0u8; 1];
            server.read_exact(&mut selector).await.unwrap();
            let mut got = vec![0u8; 256 * 1024];
            let mut read = 0usize;
            loop {
                match server.read(&mut got).await {
                    Ok(0) => break,
                    Ok(n) => read += n,
                    Err(e) => panic!("server read failed: {e}"),
                }
            }
            read
        });

        let chunk = vec![0xA5u8; 128 * 1024];
        let start = std::time::Instant::now();
        let cpu_start = cpu_seconds();
        let mut written = 0;
        while written < total {
            client.write_all(&chunk).await.unwrap();
            written += chunk.len();
        }
        client.shutdown().await.unwrap();
        let read = tokio::time::timeout(Duration::from_secs(120), reading)
            .await
            .unwrap()
            .unwrap();
        let wall = start.elapsed().as_secs_f64();
        let cpu = cpu_seconds() - cpu_start;
        assert_eq!(
            read, total,
            "the reader must see every byte the writer sent"
        );
        let gbit = f64::from(u32::try_from(total).unwrap()) * 8.0 / 1e9;
        let gbps = gbit / wall;
        let cost = cpu / gbit;
        println!(
            "mhd bulk: {total} B in {wall:.3}s = {gbps:.3} Gbit/s, {cpu:.3} cpu-s, \
             {cost:.3} cpu-s/Gbit, {cores:.2} cores",
            cores = cpu / wall,
        );
        // The floor is deliberately far below the measured figure: this is a
        // direction alarm, not a benchmark. The regression it exists to catch
        // was quadratic in the send window and cost 260 cpu-s/Gbit, so anything
        // above a tenth of the current reading is a real change and not noise.
        assert!(
            cost < 5.0,
            "the engine now costs {cost:.3} cpu-s/Gbit on loopback; the last \
             regression measured 267 and this floor is one twentieth of it"
        );
    }
}

#[cfg(test)]
mod tests {
    #![expect(
        clippy::unwrap_used,
        reason = "tests unwrap values they just constructed"
    )]
    use super::*;
    use crate::transport::mhd::wire;
    use std::sync::Arc;
    use std::time::Duration;

    /// The bucket spends a rate and starts with a burst.
    ///
    /// Both halves are the point and both were measured as missing: a bucket that
    /// started empty made every lane's first packet wait a token interval, and one
    /// that refilled without a ceiling would let an idle lane post a whole window
    /// the instant it woke (`HANDOFF.md` §4 I.2).
    #[test]
    fn the_pacer_spends_its_rate_and_starts_with_a_burst() {
        let mut pacer = Pacer::default();
        let now = Instant::now();
        let rate = 1_000_000; // one mebibyte a second
        let burst = 12_000;
        assert_eq!(
            pacer.take(now, rate, burst),
            burst,
            "a lane's first pass may use its burst"
        );
        pacer.spend(burst);
        assert_eq!(
            pacer.take(now, rate, burst),
            0,
            "nothing is refilled in the same instant"
        );
        let a_millisecond = now + Duration::from_millis(1);
        assert_eq!(
            pacer.take(a_millisecond, rate, burst),
            1_000,
            "a millisecond of a mebibyte a second is a thousand bytes"
        );
        let much_later = a_millisecond + Duration::from_secs(10);
        assert_eq!(
            pacer.take(much_later, rate, burst),
            burst,
            "an idle lane may never hold more than one burst"
        );
        pacer.spend(burst);
        assert_eq!(
            pacer.wait_for(1_400, rate),
            Duration::from_micros(1_400),
            "one packet of a mebibyte a second takes 1.4 ms"
        );
        assert_eq!(
            pacer.wait_for(1_400, u64::MAX),
            Duration::from_micros(50),
            "a wait is never zero, or the pump spins on a socket it cannot use"
        );
    }

    /// Closing a lane lets its pump go, and with it the socket.
    ///
    /// The sixth of the plan's eight lifecycle invariants (`HANDOFF-archive.md` §4.120):
    /// "close releases pump, dispatcher, socket and receive". Nothing asserted any
    /// of the four, and a pump that outlives its lane keeps the port bound — under
    /// `SO_REUSEPORT` a restarted server's traffic can land on the dead one.
    ///
    /// The receive side is the part §4.114 changed: `receive` now drains until the
    /// socket is empty, so it must also be a future that **completes** when the lane
    /// closes rather than one that keeps looping. This asserts the whole chain: the
    /// task ends, and it drops its handle on the socket on the way out.
    /// A closed listener's dispatchers **end**, and the port is released with them.
    ///
    /// The sixth lifecycle invariant (`HANDOFF-archive.md` §4.120, #6, closed in §4.172):
    /// "close releases pump, dispatcher, socket and receive". The pump half is
    /// `a_closed_lane_lets_its_pump_go`; this is the dispatcher half, and it asserts
    /// the *task ends* and its socket handle goes — setting the stop channel is what
    /// asks, not what happens, and the difference is the whole point of the item.
    #[tokio::test]
    async fn a_closed_listener_lets_its_dispatchers_go() {
        let mut listener = MhdListener::bind("127.0.0.1:0".parse().unwrap()).unwrap();
        assert_eq!(
            listener.test_registry_len(),
            0,
            "a fresh listener holds nothing"
        );
        let held: Vec<Arc<UdpSocket>> = listener.test_sockets().to_vec();
        let before: Vec<usize> = held.iter().map(Arc::strong_count).collect();
        assert!(
            before.iter().all(|count| *count >= 3),
            "each dispatcher holds its socket beside the listener and this test: {before:?}"
        );
        let mut handles = listener.test_take_dispatchers();
        assert_eq!(
            handles.len(),
            held.len(),
            "one dispatcher per listening socket"
        );
        listener.close_all();
        for handle in handles.drain(..) {
            let joined = tokio::time::timeout(Duration::from_secs(2), handle).await;
            assert!(
                joined.is_ok(),
                "a dispatcher must stop when the listener closes, and it did not"
            );
        }
        let after: Vec<usize> = held.iter().map(Arc::strong_count).collect();
        assert_eq!(
            after,
            before.iter().map(|count| count - 1).collect::<Vec<_>>(),
            "and each must let go of its socket, or the port stays bound"
        );
        assert_eq!(listener.test_registry_len(), 0, "and the table is empty");
    }

    /// A datagram addressed to a rebound port reaches the **new** listener.
    ///
    /// `SO_REUSEPORT` means a second bind succeeds even while the first is alive, so
    /// "the port was released" cannot be shown by binding alone. What can be shown is
    /// the traffic: an opening datagram sent to the address after the first listener
    /// closed must be admitted by the second one, which is impossible if the first
    /// one's dispatcher is still reading that socket.
    #[tokio::test]
    async fn a_rebound_port_takes_the_traffic_the_closed_one_left() {
        let mut first = MhdListener::bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let addr = first.local_addr();
        let handles = first.test_take_dispatchers();
        first.close_all();
        for handle in handles {
            let _ = tokio::time::timeout(Duration::from_secs(2), handle).await;
        }

        // The sockets go with the listener, not with `close_all` (see its docs), and
        // dropping is what a shutting-down server does after it.
        drop(first);
        let mut second = MhdListener::bind(addr).unwrap();
        assert_eq!(second.local_addr(), addr, "the same address again");
        let datagram = opening_datagram(11);
        let sender = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        sender.send_to(&datagram, addr).await.unwrap();
        let admitted = tokio::time::timeout(Duration::from_secs(2), second.accept()).await;
        assert!(
            matches!(admitted, Ok(Some(_))),
            "the new listener must admit what the old one's dispatcher would have taken"
        );
    }

    /// A connection table at its cap refuses a new id and inserts nothing.
    ///
    /// §4.120 #7's admission half (`HANDOFF-archive.md` §4.172): the refusal path is where a
    /// leak would live — a table that grows past `MAX_CONNECTIONS`, or one that
    /// inserts and then reports failure, both look the same from a counter.
    #[test]
    fn a_full_connection_table_refuses_without_inserting() {
        let mut table: std::collections::HashMap<u32, Arc<Shared>> =
            std::collections::HashMap::new();
        for id in 0..u32::try_from(MAX_CONNECTIONS).unwrap() {
            table.insert(
                id,
                Shared::new(
                    Conn::new(id, false),
                    crate::transport::health::SessionHealth::new(),
                ),
            );
        }
        let refused_id = u32::MAX;
        assert!(!admit(&mut table, refused_id), "a full table refuses");
        assert_eq!(
            table.len(),
            MAX_CONNECTIONS,
            "and the refusal inserts nothing"
        );
        assert!(!table.contains_key(&refused_id));
    }

    /// One opening datagram for a lane id: the shape a real client's first packet has.
    ///
    /// A fresh end's **first** packet is its credit, not its data (§4.154), so this
    /// takes the first packet whose frame is a stream at offset zero — the exact shape
    /// the listener's admission rule requires.
    fn opening_datagram(id: u32) -> Vec<u8> {
        let mut conn = Conn::new(id, true);
        let stream = conn.open();
        let _ = conn.write(stream.id, b"opening");
        let mut buf = Vec::new();
        for _ in 0..8 {
            let Some(len) = conn.poll_transmit(std::time::Instant::now(), &mut buf) else {
                break;
            };
            let packet = buf[buf.len() - len..].to_vec();
            if matches!(
                crate::transport::mhd::wire::decode(&packet).unwrap().frame,
                crate::transport::mhd::wire::Frame::Stream { offset: 0, .. }
            ) {
                return packet;
            }
        }
        unreachable!("a fresh write has an opening packet to send")
    }

    #[tokio::test]
    async fn a_closed_lane_lets_its_pump_go() {
        let socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let peer = socket.local_addr().unwrap();
        let shared = Shared::new(
            Conn::new(7, true),
            crate::transport::health::SessionHealth::new(),
        );
        let pump = spawn(Arc::clone(&socket), peer, Arc::clone(&shared));
        assert_eq!(Arc::strong_count(&socket), 2, "the pump holds a handle");

        shared.close(ResetCode::Aborted);
        let Ok(joined) = tokio::time::timeout(Duration::from_secs(2), pump).await else {
            unreachable!("the pump must stop when the lane closes, and it did not")
        };
        joined.unwrap();
        assert_eq!(
            Arc::strong_count(&socket),
            1,
            "and it must let go of the socket, or the port stays bound"
        );
    }

    /// The dial socket binds the **peer's** address family.
    ///
    /// With an IPv4 wildcard, `send_to` to a `[::1]` peer answers
    /// `EAFNOSUPPORT` (os error 97) and every mhd attempt on an IPv6 endpoint
    /// fell back to TCP. The bound socket's own address is the proof that the
    /// family follows the peer rather than a constant.
    #[tokio::test]
    async fn the_dial_socket_binds_the_peers_family() {
        let v4 = bind("127.0.0.1:9".parse().unwrap()).await.unwrap();
        assert!(
            v4.local_addr().unwrap().is_ipv4(),
            "an IPv4 peer gets an IPv4 dial socket"
        );
        let v6 = bind("[::1]:9".parse().unwrap()).await.unwrap();
        assert!(
            v6.local_addr().unwrap().is_ipv6(),
            "an IPv6 peer gets an IPv6 dial socket: {}",
            v6.local_addr().unwrap()
        );
    }

    /// The IPv6 probe reads the **kernel**, not a constant: a connected UDP
    /// socket on the v6 loopback reports the loopback's MTU through `IPV6_MTU`.
    /// The value is host-dependent and is deliberately not asserted; what is
    /// asserted is that an answer exists and is at least the IPv6 minimum link
    /// MTU of 1280, the clamp's trigger on the bench cell.
    #[cfg(target_os = "linux")]
    #[test]
    #[expect(
        clippy::expect_used,
        reason = "the test asserts on values it just produced; a failed expect is the report"
    )]
    fn ipv6_probe_reads_the_kernel_path_mtu() {
        use std::net::{Ipv6Addr, UdpSocket};

        let probe = UdpSocket::bind(SocketAddr::new(Ipv6Addr::LOCALHOST.into(), 0))
            .expect("binding the v6 loopback is a prerequisite of this test");
        probe
            .connect(SocketAddr::new(Ipv6Addr::LOCALHOST.into(), 9))
            .expect("connecting a v6 UDP socket to the loopback");

        let mtu = ipv6_mtu_of(&probe).expect("the kernel must answer IPV6_MTU on a v6 path");
        assert!(
            mtu >= 1280,
            "IPV6_MTU answered {mtu}, below the IPv6 minimum link MTU of 1280 — \
             the option is not reading a real path MTU"
        );
    }

    /// **End-to-end proof that the path-MTU clamp fires on a shrunken v6 path.**
    ///
    /// The unit test above proves the probe reads the kernel; this one proves the
    /// *session* acts on it: a real client/server mhd pair over `::1` must report
    /// datagrams of `loopback_mtu - 48` (the IPv6 header plus UDP), instead of the
    /// 1 400-byte default. Before the probe existed a session kept 1 400 and on a
    /// 1 280-byte path every datagram became two IP fragments, one lost fragment
    /// costing the whole datagram.
    ///
    /// The assertion is on the live sessions' own `max_datagram`, so it fails if
    /// the pump never runs the probe, and it covers both ends — the client that
    /// dials and the server that accepts. It lives beside the pump because the
    /// sessions it inspects are private to this module.
    ///
    /// `lo` has a 65 536-byte MTU by default, where the default datagram already
    /// fits and the expectation would be vacuous — so this **fails loudly**
    /// instead, telling the reader to run it inside a network namespace:
    ///
    /// ```text
    /// sudo unshare -n bash -c 'ip link set lo up; ip link set lo mtu 1280; \
    ///   ip -6 addr add ::1/128 dev lo 2>/dev/null; \
    ///   cargo test --lib transport::mhd::pump::tests::ipv6_path_mtu_clamps_on_a_shrunk_loopback -- --ignored --nocapture'
    /// ```
    ///
    /// The `unshare -n` is deliberate: the host's own `lo` must never be reshaped.
    /// `just test-netns` runs this exact sequence in a fresh network namespace.
    #[cfg(target_os = "linux")]
    #[ignore = "needs a small-MTU v6 loopback: run it with `just test-netns`"]
    #[tokio::test]
    #[expect(
        clippy::expect_used,
        reason = "the test asserts on values it just produced; a failed expect is the report"
    )]
    async fn ipv6_path_mtu_clamps_on_a_shrunk_loopback() {
        use std::net::Ipv6Addr;

        let loopback_mtu = probe_path_mtu(None, SocketAddr::new(Ipv6Addr::LOCALHOST.into(), 9))
            .expect("the v6 loopback must answer the path-MTU probe");
        let expected = loopback_mtu - wire::IPV6_UDP_HEADERS;
        assert!(
            expected < wire::MAX_DATAGRAM,
            "this test needs a shrunken v6 loopback to mean anything: lo reports an MTU \
             of {loopback_mtu}, so the engine's {} byte default already fits. Run it \
             inside a network namespace:\n  \
             sudo unshare -n bash -c 'ip link set lo up; ip link set lo mtu 1280; \
             ip -6 addr add ::1/128 dev lo 2>/dev/null; \
             cargo test --lib transport::mhd::pump::tests::ipv6_path_mtu_clamps_on_a_shrunk_loopback -- --ignored --nocapture'",
            wire::MAX_DATAGRAM
        );

        let mut listener = MhdListener::bind("[::1]:0".parse().unwrap()).unwrap();
        let addr = listener.local_addr();
        assert!(addr.is_ipv6(), "the listener must be on the v6 loopback");
        let dialer = MhdLane::dial(addr, 31, None, [6u8; crate::protocol::HASH_WIDTH_IN_BYTES])
            .await
            .unwrap();
        let mut client = dialer.open_channel().await.unwrap();
        tokio::io::AsyncWriteExt::write_all(&mut client, b"shrink me")
            .await
            .unwrap();

        let accepted = tokio::time::timeout(Duration::from_secs(10), listener.accept())
            .await
            .expect("accept timed out")
            .expect("the listener closed");
        let mut server = accepted.wait_stream().await.unwrap();
        let mut selector = [0u8; 1];
        tokio::io::AsyncReadExt::read_exact(&mut server, &mut selector)
            .await
            .unwrap();
        let mut got = vec![0u8; b"shrink me".len()];
        tokio::io::AsyncReadExt::read_exact(&mut server, &mut got)
            .await
            .unwrap();
        assert_eq!(&got, b"shrink me");

        // Both pumps probe before their first pass; the accepted lane's probe
        // runs in its sender pump, which starts when the listener admits it.
        // Poll briefly so the assertion is about the session's state and not
        // about which task the scheduler ran first.
        for _ in 0..100 {
            let client_moved = dialer.shared.with(|conn| conn.max_datagram()) == expected;
            let server_moved = accepted.shared.with(|conn| conn.max_datagram()) == expected;
            if client_moved && server_moved {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(
            dialer.shared.with(|conn| conn.max_datagram()),
            expected,
            "the client session's datagram must shrink to the v6 path (loopback MTU \
             {loopback_mtu} - {} header bytes = {expected}); {} means the probe did not run",
            wire::IPV6_UDP_HEADERS,
            wire::MAX_DATAGRAM
        );
        assert_eq!(
            accepted.shared.with(|conn| conn.max_datagram()),
            expected,
            "the server session's datagram must shrink to the v6 path (loopback MTU \
             {loopback_mtu} - {} header bytes = {expected})",
            wire::IPV6_UDP_HEADERS
        );
    }
}
