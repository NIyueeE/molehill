//! The carrier's own wire format: one datagram, one packet, one or more frames.
//!
//! This is the replacement for the KCP segment format, and the differences are
//! the point of the exercise:
//!
//! - **A packet number for acknowledgement, a byte offset for reassembly.**
//!   KCP numbers segments and reassembles them in order, so one lost segment
//!   stalls every stream above it. Numbering the packet and addressing the
//!   stream by bytes lets a loss hold up exactly one stream.
//! - **A 64-bit acknowledgement bitmap** instead of a segment list: one
//!   u32/u64 pair says what arrived below the largest packet seen.
//! - **A packet number names a record; a salt names the transmission.** A
//!   retransmission re-uses the record's number — so the receiver's cumulative
//!   frontier can pass the hole it left — and carries a fresh 64-bit nonce salt
//!   in its header; the AEAD nonce is that salt, never the number.
//! - **One reliable frame class and two connection-level ones.** A stream frame
//!   for what must arrive (every data channel and the control path), a credit
//!   frame for the connection-wide send allowance, and a reset for a stream that
//!   ends early. The two unreliable classes a v5 carrier declared for datagrams
//!   and whole IP packets were never produced by any sender in this dialect; a
//!   UDP service and a transparent claim both ride reliable streams, so the
//!   classes were removed rather than carried as tags nothing sends.
//!
//! A frame never spans two packets. That is what makes a sent packet own a
//! byte range of exactly one stream, so retransmission is "send these bytes at
//! this offset again" and never a rebuild of a frame list.
//!
//! All integers are little-endian.

use std::collections::BTreeMap;
use std::fmt;

/// The largest datagram this carrier sends: the ceiling, and what every buffer
/// is allocated for.
///
/// 1400 bytes fits any path that carries IPv4 over a `PPPoE` link without
/// fragmenting. A session starts here and **shrinks** to the kernel's path MTU
/// (see [`clamp_mtu`] and the pump's probe), never grows; the per-session size
/// drives stream-frame chunking and the pacer, so no datagram exceeds the path
/// and the kernel has nothing to fragment.
pub(crate) const MAX_DATAGRAM: usize = 1400;

/// The IPv4 and IPv6 headers plus the UDP header: the bytes the path's IP packet
/// adds on top of a mhd datagram, per family.
pub(crate) const IPV4_UDP_HEADERS: usize = 20 + 8;
pub(crate) const IPV6_UDP_HEADERS: usize = 40 + 8;

/// The smallest datagram a shrink may produce: a stream frame's fixed part plus
/// one byte of payload. A path smaller than this cannot carry the carrier at
/// all, so a probe that reports one is ignored rather than obeyed.
pub(crate) const MIN_DATAGRAM: usize = HEAD + SALT + ACK + STREAM + 1;

/// The IPv6 minimum link MTU: every real path must carry it, which is what the
/// carrier falls back to when the kernel answers a too-long send error and no
/// probe value is available.
pub(crate) const MIN_PATH_MTU: usize = 1280;

const KIND_MASK: u8 = 0b0000_0111;
const FLAG_ACK: u8 = 0b0000_1000;
const FLAG_FIN: u8 = 0b0001_0000;
/// Set on a packet that consumes no packet number and is not acknowledged.
///
/// A control packet — a credit update, a reset, a bare acknowledgement, a
/// keepalive — is never retransmitted, so if it took a number it would leave a
/// hole in the peer's cumulative frontier the moment it was lost, and nothing
/// would ever fill it: the frontier would stop advancing and the sender's flight
/// would never retire. The number it carries repeats the last data packet's, and
/// this flag is what tells the receiver not to read it as news — which also means
/// a control packet can never acknowledge a data packet that was in fact lost.
const FLAG_UNNUMBERED: u8 = 0b0010_0000;
/// Set on a packet whose payload is sealed with its stream's own key.
///
/// In the header rather than inferred from lane state, because a stream can be
/// opened while the lane's first handshake is still in flight: one end would
/// decide "sealed" and the other "not", and each would read the other's bytes as
/// the wrong thing. The flag travels with the stream, and — because the header is
/// the AEAD's associated data — the bytes that say "sealed" are the bytes the tag
/// covers, so a peer cannot flip it.
const FLAG_SEALED: u8 = 0b0100_0000;

/// The tag a sealed packet carries.
pub(crate) const SEAL_TAG: usize = 16;

/// flags + connection id + packet number.
pub(crate) const HEAD: usize = 9;
/// The one-time nonce salt a numbered packet carries.
///
/// **The number names the data; the salt names the transmission.** A packet
/// number is what an acknowledgement names and what the cumulative frontier
/// counts, so a retransmission has to carry the number of the record it
/// re-sends or the frontier can never pass the hole (see `Recovery::on_resend`).
/// The AEAD needs a nonce that never repeats under a key, which a reused number
/// cannot give — so the nonce is this per-transmission salt, and a
/// retransmission takes a fresh one. It is eight bytes on every numbered
/// (stream) packet: 0.6 % of a full datagram, and worth it for a frontier that
/// moves again.
pub(crate) const SALT: usize = 8;
/// largest + frontier + bitmap + the stream prefix block + two received runs.
///
/// The last twelve bytes are the receiver's own stream frontier: which stream
/// it last took bytes for, and how many of that stream's bytes it now holds
/// without a hole. They exist because the packet-number frontier above cannot
/// carry that fact: a number names a record, and the frontier says nothing
/// about which stream's bytes arrived. They were load-bearing before v6.2, when
/// a lost number was never re-sent under the same number and so a single real
/// drop stopped `below` for the connection's life: everything that scrolled
/// out of the 64-bit window was declared lost, its recovery record was
/// eventually forgotten, and the stream's send buffer waited on a frontier that
/// could never move — measured at 6.7 GiB resident in a forty-second cell. A
/// byte prefix is monotonic across losses, duplicates and reordering, so it is
/// the one field a stalled number frontier cannot corrupt; it still retires
/// records the number path has not reached. It rides every packet, which costs
/// twelve bytes: 0.86 % of a full datagram.
///
/// The last eight bytes are **two received runs**, and they exist because the
/// sixty-four-bit bitmap cannot name anything older. A hole that the bitmap
/// cannot reach is one the sender learns about only from its own timer, while
/// every number that arrived behind it stays unretired: measured on a
/// five-percent-loss path, **every** stall line the carrier printed had
/// `largest - below > 64` (`HANDOFF-archive.md` §4.284). Each run is a
/// `(behind, len)` pair — numbers `largest - behind` through
/// `largest - behind + len - 1` arrived — and `len == 0` means unused.
pub(crate) const ACK: usize = 36;
/// stream id + offset + length.
pub(crate) const STREAM: usize = 14;
/// the connection-wide credit, absolute.
pub(crate) const CREDIT: usize = 8;
/// stream id + reason.
pub(crate) const RESET: usize = 5;
/// The datagram frame's fixed part: the layer's `u32` id, then the payload.
pub(crate) const DATAGRAM: usize = 4;

/// The most stream bytes a reliable frame can carry.
///
/// This is the ceiling a full [`MAX_DATAGRAM`] carries. A session whose probe
/// shrank its datagram chunks by [`stream_payload`] of the current size instead;
/// the fixed-size buffers and the reserve constants stay at this worst case.
pub(crate) const MAX_STREAM_PAYLOAD: usize = MAX_DATAGRAM - HEAD - SALT - ACK - STREAM;

/// The most stream bytes a datagram of `datagram` bytes carries on the wire.
///
/// One definition of the header arithmetic for both the connection's chunking
/// and its pacer: a packet of `datagram` is `HEAD + ACK + STREAM` bytes of
/// framing plus this many payload bytes, and nothing may exceed it.
pub(crate) const fn stream_payload(datagram: usize) -> usize {
    datagram.saturating_sub(HEAD + SALT + ACK + STREAM)
}

/// The datagram size that fits a path of `path_mtu`, or `None` when the current
/// size already fits — or the path is too small to carry the carrier at all.
///
/// Pure, so the arithmetic is testable without a shaped interface: a datagram of
/// `m` bytes becomes an IP packet of `m + headers`, and the kernel fragments it
/// when that exceeds the path MTU. Fragmentation is the failure this avoids:
/// one lost fragment costs the whole datagram, so a 1 % fragment loss becomes
/// about 2 % datagram loss on a path that needs two fragments. **Shrink-only**: a
/// path larger than the current size answers `None`, so a route change cannot
/// oscillate the segment size; a session that needs a bigger datagram starts a
/// new one.
pub(crate) fn clamp_mtu(current: usize, path_mtu: usize, ipv6: bool) -> Option<usize> {
    let overhead = if ipv6 {
        IPV6_UDP_HEADERS
    } else {
        IPV4_UDP_HEADERS
    };
    let fits = path_mtu.saturating_sub(overhead);
    (fits >= MIN_DATAGRAM && fits < current).then_some(fits)
}

/// The datagram size assumed when the kernel refuses an oversized datagram and
/// the probe has nothing better to say: the IPv6 minimum link MTU less the
/// family's headers (1 232 for IPv6, 1 252 for IPv4).
pub(crate) const fn minimum_path_datagram(ipv6: bool) -> usize {
    let overhead = if ipv6 {
        IPV6_UDP_HEADERS
    } else {
        IPV4_UDP_HEADERS
    };
    MIN_PATH_MTU - overhead
}

/// What a packet is for.
///
/// The discriminants are the wire contract and are deliberately compact: the
/// two unreliable classes a v5 carrier declared — one message and one whole IP
/// packet — were never produced by any sender in this dialect, so they are gone
/// rather than carried as dead tags. A peer from another build of this dialect
/// does not exist (both ends ship together), and an unknown tag is refused by
/// `Kind::from_bits`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum Kind {
    /// Acknowledges what arrived and carries nothing else.
    Ack = 0,
    /// Reliable stream bytes at an offset.
    Stream = 1,
    /// The connection-wide credit this end may still send.
    Credit = 2,
    /// One stream is finished early.
    Reset = 3,
    /// Unreliable payload for a datagram service, addressed by a layer id.
    ///
    /// **The class the v5 dialect was emptied of and this one needs.** A UDP service
    /// has nothing to gain from ordering or from a repair: a datagram that arrives late
    /// is a datagram the application has already given up on, and re-sending it costs
    /// the lane's credit that the *next* datagram needs. So this frame carries no
    /// stream offset, takes no packet number (`FLAG_UNNUMBERED`), never enters the
    /// recovery table and never touches connection credit — the loss is the
    /// application's to absorb, exactly as it would be on the wire without a tunnel.
    ///
    /// `id` is opaque to the carrier: the service layer assigns it per visitor and
    /// reads it back on arrival, so the carrier never learns or cares which socket it
    /// was.
    Datagram = 4,
}

impl Kind {
    const fn from_bits(bits: u8) -> Option<Self> {
        match bits {
            0 => Some(Self::Ack),
            1 => Some(Self::Stream),
            2 => Some(Self::Credit),
            3 => Some(Self::Reset),
            4 => Some(Self::Datagram),
            _ => None,
        }
    }
}

/// Why a stream was reset, so the peer can report a truthful reason.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum ResetCode {
    /// The reader went away.
    Aborted = 0,
    /// The writer finished and the peer may forget the stream.
    Finished = 1,
    /// The stream's buffers could not be allocated.
    Refused = 2,
}

impl ResetCode {
    const fn from_bits(bits: u8) -> Option<Self> {
        match bits {
            0 => Some(Self::Aborted),
            1 => Some(Self::Finished),
            2 => Some(Self::Refused),
            _ => None,
        }
    }
}

/// One run of received packet numbers, named relative to the block's `largest`.
///
/// `behind` is how far below `largest` the run's **highest** number sits, and
/// `len` how many consecutive numbers it covers downwards from there. `len == 0`
/// marks an unused run, which is what a receiver with nothing older than the
/// bitmap sends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct ReceivedRun {
    /// How far below `largest` the run ends (its highest number), one-based.
    pub(crate) behind: u16,
    /// How many consecutive numbers the run covers, ending at `behind`.
    pub(crate) len: u16,
}

impl ReceivedRun {
    /// Whether this run names `number`, given the block's `largest`.
    fn contains(self, largest: u32, number: u32) -> bool {
        if self.len == 0 || number >= largest {
            return false;
        }
        let Ok(behind) = u16::try_from(largest - number) else {
            return false;
        };
        behind >= self.behind && behind < self.behind.saturating_add(self.len)
    }
}

/// An acknowledgement block: a cumulative frontier, the highest packet number
/// seen, and a bitmap of the 64 below it.
///
/// The frontier is what makes a wide flight work. A block that only named the
/// newest 64 numbers could retire nothing older: a sender with ten thousand
/// packets in flight would re-send the oldest of them for the connection's whole
/// life, because no later acknowledgement could ever say they arrived — which is
/// a retransmission storm, not a window. `below` says exactly that: every packet
/// numbered under it has arrived. The bitmap then covers the reordering window
/// just above it, where a genuine hole is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Ack {
    /// The highest packet number the receiver has seen.
    pub(crate) largest: u32,
    /// Every packet numbered below this has arrived.
    pub(crate) below: u32,
    /// Bit n set means largest - n - 1 arrived.
    pub(crate) bits: u64,
    /// The stream whose frontier [`Self::prefix`] describes.
    ///
    /// Meaningless when `prefix` is zero, which is what a receiver that has
    /// taken no stream bytes yet sends.
    pub(crate) stream: u32,
    /// How many of that stream's bytes the receiver holds with no hole.
    ///
    /// Monotonic: it can only grow for a given stream, so a lost or duplicated
    /// acknowledgement costs nothing permanent — the next one carries a value
    /// at least as large.
    pub(crate) prefix: u64,
    /// Up to two runs of received numbers older than the bitmap can name.
    ///
    /// See [`ReceivedRun`] and the `ACK` block's own comment: without them a
    /// hole below `largest - 64` is invisible to the peer, which learns of it
    /// only from its timer while everything behind it stays unretired.
    pub(crate) runs: [ReceivedRun; 2],
}

impl Ack {
    /// Whether the block covers this packet number.
    pub(crate) fn contains(self, number: u32) -> bool {
        if number < self.below {
            return true;
        }
        if number == self.largest {
            return true;
        }
        if number > self.largest {
            return false;
        }
        let behind = self.largest - number;
        (behind <= 64 && self.bits & (1u64 << (behind - 1)) != 0)
            || self
                .runs
                .iter()
                .any(|run| run.contains(self.largest, number))
    }
}

/// The receiver's view of what has arrived: one acknowledgement under construction.
///
/// `below` is the cumulative frontier — every number below it has arrived — and
/// `gaps` remembers the numbers above it that arrived out of order, so the
/// frontier can walk forward as holes are filled. Those numbers are kept as
/// **runs** (start to end, inclusive), not one entry per number: after a single
/// lost packet every number behind it is out of order, and a set that stored
/// them one at a time gave up after [`AckSet::AHEAD`] numbers — pinning the
/// frontier at that hole for the connection's life, so the only evidence left to
/// the sender was the 64-bit bitmap, two runs, and one stream's byte prefix per
/// acknowledgement. Under a wide flight that re-sent a third of the wire.
/// A run covers any contiguous stretch in one entry; the bound is on *runs*,
/// which is what loss actually produces, and the bound is far above the number
/// a lossy flight of a few thousand packets reaches.
#[derive(Debug, Clone, Default)]
pub(crate) struct AckSet {
    largest: Option<u32>,
    bits: u64,
    /// Every number below this has arrived.
    below: u32,
    /// Runs of received numbers above `below`, keyed by the run's first number
    /// and carrying its last number inclusive. Runs never touch or overlap, and
    /// every key is greater than `below`.
    gaps: BTreeMap<u32, u32>,
}

impl AckSet {
    /// How many out-of-order **runs** one receiver may remember.
    ///
    /// A run is a hole's worth of memory: a 1 %-loss flight with nine thousand
    /// packets has about ninety of them, and this bound is two orders above
    /// that. When it is reached the new number is not remembered, so the
    /// frontier stalls at it — but the sender has no acknowledgement for that
    /// number, repairs it in place, and the retransmission fills the hole and
    /// moves the frontier on. The old bound was on numbers and one loss reached
    /// it, after which the frontier never moved again.
    const AHEAD: usize = 4096;

    /// Start the frontier just below the wrap, for a test that walks the numbers through it.
    #[cfg(test)]
    pub(crate) fn seed_below(&mut self, below: u32) {
        self.below = below;
        self.largest = None;
        self.bits = 0;
        self.gaps.clear();
    }

    /// Record that this packet number arrived. Answers whether it was news.
    pub(crate) fn insert(&mut self, number: u32) -> bool {
        if number < self.below {
            return false;
        }
        let fresh = match self.largest {
            None => {
                self.largest = Some(number);
                self.bits = 0;
                true
            }
            Some(largest) if number > largest => {
                let gap = number - largest;
                self.bits = if gap >= 64 { 0 } else { self.bits << gap };
                if gap <= 64 {
                    self.bits |= 1u64 << (gap - 1);
                }
                self.largest = Some(number);
                true
            }
            Some(largest) => {
                let behind = largest - number;
                if behind == 0 {
                    return false;
                }
                if behind <= 64 {
                    let bit = 1u64 << (behind - 1);
                    let fresh = self.bits & bit == 0;
                    self.bits |= bit;
                    fresh
                } else {
                    !self.remembers(number)
                }
            }
        };
        if number == self.below {
            self.below = self.below.wrapping_add(1);
            while let Some((&start, &end)) = self.gaps.first_key_value() {
                if start > self.below {
                    break;
                }
                self.gaps.remove(&start);
                self.below = end.saturating_add(1);
            }
        } else {
            self.remember(number);
        }
        fresh
    }

    /// Whether this number is already remembered above the frontier.
    fn remembers(&self, number: u32) -> bool {
        self.gaps
            .range(..=number)
            .next_back()
            .is_some_and(|(_, &end)| end >= number)
    }

    /// Remember one received number above the frontier, merging it into the
    /// run it touches on either side. A new run past the bound is dropped.
    fn remember(&mut self, number: u32) {
        let before = self
            .gaps
            .range(..=number)
            .next_back()
            .and_then(|(&start, &end)| {
                (end >= number || end.saturating_add(1) == number).then_some((start, end))
            });
        let after = self.gaps.range(number..).next().and_then(|(&start, &end)| {
            (start == number || start == number.saturating_add(1)).then_some((start, end))
        });
        match (before, after) {
            (Some((start, end)), Some((next, next_end))) => {
                self.gaps.remove(&next);
                self.gaps.insert(start, end.max(number).max(next_end));
            }
            (Some((start, end)), None) => {
                self.gaps.insert(start, end.max(number));
            }
            (None, Some((next, next_end))) => {
                self.gaps.remove(&next);
                self.gaps.insert(next.min(number), next_end.max(number));
            }
            (None, None) => {
                if self.gaps.len() < Self::AHEAD {
                    self.gaps.insert(number, number);
                }
            }
        }
    }

    /// Every number below this has arrived.
    ///
    /// Read by the stall line, which needs to know what this end is *telling* the
    /// peer rather than what it has received (`HANDOFF-archive.md` §4.107).
    pub(crate) const fn below(&self) -> u32 {
        self.below
    }

    /// The largest number seen, or `None` before anything has.
    pub(crate) const fn largest(&self) -> Option<u32> {
        self.largest
    }

    /// The block to put on the wire, or None before anything has arrived.
    /// The frontier this end would advertise: `(largest, below)`.
    ///
    /// Two numbers because the cumulative one is what retires a peer's records and
    /// a single hole pins it for the connection's life (`HANDOFF-archive.md` §4.344). Read
    /// against `largest`, it says whether the frontier is moving or stuck.
    pub(crate) fn frontier(&self) -> (u32, u32) {
        (self.largest.unwrap_or(0), self.below)
    }

    pub(crate) fn packet(&self) -> Option<Ack> {
        self.largest.map(|largest| Ack {
            largest,
            below: self.below,
            bits: self.bits,
            // The stream frontier is not the acknowledgement set's business:
            // the connection attaches it, because only the connection knows
            // which stream it last took bytes for.
            stream: 0,
            prefix: 0,
            runs: self.build_runs(largest),
        })
    }

    /// The two longest runs of received numbers the 64-bit bitmap cannot name.
    ///
    /// Only numbers more than 64 behind `largest` qualify: everything nearer is
    /// already in `bits`, and repeating it here would spend the eight bytes on
    /// what the peer can already read. The runs come out of `gaps`, which holds
    /// exactly the numbers above `below` that arrived out of order, as runs.
    fn build_runs(&self, largest: u32) -> [ReceivedRun; 2] {
        let mut best = [ReceivedRun::default(); 2];
        // Numbers more than 64 behind `largest` are the ones `bits` cannot name.
        let limit = largest.saturating_sub(65);
        for (&start, &end) in &self.gaps {
            if start > limit {
                break;
            }
            let end = end.min(limit);
            let len = end - start + 1;
            let (Ok(len), Ok(behind)) = (u16::try_from(len), u16::try_from(largest - end)) else {
                continue;
            };
            if len == 0 || behind == 0 {
                continue;
            }
            let run = ReceivedRun { behind, len };
            if run.len > best[0].len {
                best[1] = best[0];
                best[0] = run;
            } else if run.len > best[1].len {
                best[1] = run;
            }
        }
        best
    }

    /// Whether this packet number has arrived.
    #[cfg(test)]
    pub(crate) fn contains(&self, number: u32) -> bool {
        self.packet().is_some_and(|ack| ack.contains(number))
    }
}

/// The one frame a packet carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Frame<'a> {
    /// Nothing beyond the acknowledgement.
    None,
    /// Reliable bytes at an offset; fin says no byte past this range is coming.
    Stream {
        /// Which stream.
        id: u32,
        /// Where these bytes start in it.
        offset: u64,
        /// Whether this range ends the stream.
        fin: bool,
        /// The bytes.
        data: &'a [u8],
    },
    /// The connection-wide credit this end still allows.
    Credit {
        /// Bytes the peer may still have in flight.
        connection: u64,
    },
    /// One stream ends here, early or done.
    Reset {
        /// Which stream.
        id: u32,
        /// Why.
        code: ResetCode,
    },
    /// Unreliable payload for a datagram service (see [`Kind::Datagram`]).
    Datagram {
        /// The layer's own id for this datagram's destination.
        id: u32,
        /// The bytes, exactly as the application handed them over.
        data: &'a [u8],
    },
}

impl Frame<'_> {
    /// The frame's own length beyond the packet head and acknowledgement block.
    const fn extra(&self) -> usize {
        match self {
            Self::None => 0,
            Self::Stream { data, .. } => STREAM + data.len(),
            Self::Credit { .. } => CREDIT,
            Self::Reset { .. } => RESET,
            Self::Datagram { data, .. } => DATAGRAM + data.len(),
        }
    }

    const fn kind(&self) -> Kind {
        match self {
            Self::None => Kind::Ack,
            Self::Stream { .. } => Kind::Stream,
            Self::Credit { .. } => Kind::Credit,
            Self::Reset { .. } => Kind::Reset,
            Self::Datagram { .. } => Kind::Datagram,
        }
    }
}

/// A datagram frame's body: a fixed-width id, then whatever bytes are left.
///
/// Its own function because `decode` is at the line budget. There is no length field on
/// purpose: a datagram has no offset and nothing to reassemble, so a truncated one is
/// simply a shorter datagram — which is what "unreliable" means at this layer.
fn datagram_frame(buf: &[u8], at: usize) -> Result<Frame<'_>, Malformed> {
    let end = at.checked_add(DATAGRAM).ok_or(Malformed)?;
    let id = buf.get(at..end).ok_or(Malformed)?;
    let id = u32::from_le_bytes(id.try_into().map_err(|_| Malformed)?);
    let data = buf.get(end..).ok_or(Malformed)?;
    Ok(Frame::Datagram { id, data })
}

/// A packet that could not be decoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Malformed;

impl fmt::Display for Malformed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the datagram is not one of this carrier's packets")
    }
}

impl std::error::Error for Malformed {}

/// Write one packet into buf, answering its length.
///
/// The caller sizes buf for the largest packet it may build; a frame that would
/// not fit is the caller's mistake, and this refuses rather than truncating a
/// datagram nobody could decode.
pub(crate) fn encode(
    buf: &mut [u8],
    id: u32,
    number: u32,
    salt: u64,
    ack: Option<Ack>,
    frame: Frame<'_>,
) -> Option<usize> {
    let numbered = matches!(frame, Frame::Stream { .. });
    let head = HEAD + if numbered { SALT } else { 0 } + ack.map_or(0, |_| ACK);
    let total = head + frame.extra();
    if total > buf.len() || total > MAX_DATAGRAM {
        return None;
    }
    let mut flags = frame.kind() as u8;
    if ack.is_some() {
        flags |= FLAG_ACK;
    }
    if matches!(
        frame,
        Frame::None | Frame::Credit { .. } | Frame::Reset { .. } | Frame::Datagram { .. }
    ) {
        // Nothing here is retransmitted, so nothing here may hold a number the
        // peer's frontier would wait for (see `FLAG_UNNUMBERED`).
        flags |= FLAG_UNNUMBERED;
    }
    buf[0] = flags;
    buf[1..5].copy_from_slice(&id.to_le_bytes());
    buf[5..9].copy_from_slice(&number.to_le_bytes());
    let mut at = HEAD;
    if numbered {
        buf[at..at + SALT].copy_from_slice(&salt.to_le_bytes());
        at += SALT;
    }
    if let Some(block) = ack {
        buf[at..at + 4].copy_from_slice(&block.largest.to_le_bytes());
        buf[at + 4..at + 8].copy_from_slice(&block.below.to_le_bytes());
        buf[at + 8..at + 16].copy_from_slice(&block.bits.to_le_bytes());
        buf[at + 16..at + 20].copy_from_slice(&block.stream.to_le_bytes());
        buf[at + 20..at + 28].copy_from_slice(&block.prefix.to_le_bytes());
        buf[at + 28..at + 30].copy_from_slice(&block.runs[0].behind.to_le_bytes());
        buf[at + 30..at + 32].copy_from_slice(&block.runs[0].len.to_le_bytes());
        buf[at + 32..at + 34].copy_from_slice(&block.runs[1].behind.to_le_bytes());
        buf[at + 34..at + ACK].copy_from_slice(&block.runs[1].len.to_le_bytes());
        at += ACK;
    }
    match frame {
        Frame::None => {}
        Frame::Datagram { id: layer, data } => {
            buf[at..at + 4].copy_from_slice(&layer.to_le_bytes());
            buf[at + 4..at + 4 + data.len()].copy_from_slice(data);
        }
        Frame::Stream {
            id,
            offset,
            fin,
            data,
        } => {
            if fin {
                buf[0] |= FLAG_FIN;
            }
            buf[at..at + 4].copy_from_slice(&id.to_le_bytes());
            buf[at + 4..at + 12].copy_from_slice(&offset.to_le_bytes());
            let len = u16::try_from(data.len()).ok()?;
            buf[at + 12..at + 14].copy_from_slice(&len.to_le_bytes());
            buf[at + STREAM..at + STREAM + data.len()].copy_from_slice(data);
        }
        Frame::Credit { connection } => {
            buf[at..at + 8].copy_from_slice(&connection.to_le_bytes());
        }
        Frame::Reset { id, code } => {
            buf[at..at + 4].copy_from_slice(&id.to_le_bytes());
            buf[at + 4] = code as u8;
        }
    }
    Some(total)
}

/// One reliable stream frame's identity: which stream, where in it, and
/// whether the range ends it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct StreamRange {
    /// Which stream.
    pub(crate) id: u32,
    /// Where these bytes start in it.
    pub(crate) offset: u64,
    /// Whether this range ends the stream.
    pub(crate) fin: bool,
    /// How many payload bytes the caller appends after this header.
    ///
    /// The payload is not carried here: the stream appends it straight into the
    /// staged run out of its own buffer, which is what lets one packet draw on
    /// more than one chunk of that buffer (see `SendBuf::append_to`).
    pub(crate) len: usize,
}

/// Append one reliable-stream packet to `out`, answering its length.
///
/// The payload is appended straight from the stream's own buffer, so a bulk
/// transfer is copied once on its way out rather than once into a scratch
/// array and again into the batch. The caller sizes `out` for the run it is
/// staging; a frame that would not fit is refused rather than truncated.
pub(crate) fn encode_stream(
    out: &mut Vec<u8>,
    id: u32,
    number: u32,
    salt: u64,
    ack: Option<Ack>,
    range: StreamRange,
    sealed: bool,
) -> Option<usize> {
    let StreamRange {
        id: stream,
        offset,
        fin,
        len,
    } = range;
    let head = HEAD + SALT + ack.map_or(0, |_| ACK);
    // A sealed payload carries its tag inside the datagram, so the room it needs
    // is `len` plus the tag — reserving here is what keeps the encoder from
    // producing a packet the far end would have to truncate.
    let total = head + STREAM + len + if sealed { SEAL_TAG } else { 0 };
    if total > MAX_DATAGRAM {
        return None;
    }
    let start = out.len();
    out.reserve(total);
    out.resize(start + HEAD, 0);
    let mut flags = Kind::Stream as u8;
    if ack.is_some() {
        flags |= FLAG_ACK;
    }
    if fin {
        flags |= FLAG_FIN;
    }
    if sealed {
        flags |= FLAG_SEALED;
    }
    out[start] = flags;
    out[start + 1..start + 5].copy_from_slice(&id.to_le_bytes());
    out[start + 5..start + 9].copy_from_slice(&number.to_le_bytes());
    out.extend_from_slice(&salt.to_le_bytes());
    if let Some(block) = ack {
        out.extend_from_slice(&block.largest.to_le_bytes());
        out.extend_from_slice(&block.below.to_le_bytes());
        out.extend_from_slice(&block.bits.to_le_bytes());
        out.extend_from_slice(&block.stream.to_le_bytes());
        out.extend_from_slice(&block.prefix.to_le_bytes());
        out.extend_from_slice(&block.runs[0].behind.to_le_bytes());
        out.extend_from_slice(&block.runs[0].len.to_le_bytes());
        out.extend_from_slice(&block.runs[1].behind.to_le_bytes());
        out.extend_from_slice(&block.runs[1].len.to_le_bytes());
        // **This layout is written twice** — here, field by field, and in `encode`, by offset. A
        // field added to one and not the other makes every stream packet claim four bytes more than
        // it holds, which shows up as a span overrunning the send run and cost two wrong diagnoses
        // (§4.275, §4.276) before a backtrace named this line (§4.277). Keep the two in step.
    }
    out.extend_from_slice(&stream.to_le_bytes());
    out.extend_from_slice(&offset.to_le_bytes());
    // The frame's length describes the payload **on the wire**, so a sealed one
    // counts its tag: the receiver carves the last sixteen bytes out of exactly
    // this many. Writing the plaintext length here is a silent mismatch — the
    // peer reads sixteen bytes too few as the body and sixteen bytes of body as
    // the tag, and every sealed packet fails to open.
    let wire_len = len + if sealed { SEAL_TAG } else { 0 };
    let len = u16::try_from(wire_len).ok()?;
    out.extend_from_slice(&len.to_le_bytes());
    Some(total)
}

/// Append one control packet (anything but a reliable stream frame) to `out`.
///
/// These frames are at most a few dozen bytes, so they are encoded into a
/// stack buffer and appended; only the stream frame, which carries the bulk of
/// every transfer, needs the append-straight-from-its-own-buffer path above.
pub(crate) fn encode_control(
    out: &mut Vec<u8>,
    id: u32,
    number: u32,
    ack: Option<Ack>,
    frame: Frame<'_>,
) -> Option<usize> {
    let mut scratch = [0u8; MAX_DATAGRAM];
    let len = encode(&mut scratch, id, number, 0, ack, frame)?;
    out.extend_from_slice(&scratch[..len]);
    Some(len)
}

/// One decoded packet: its identity, its acknowledgement and its frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Packet<'a> {
    /// Which connection.
    pub(crate) id: u32,
    /// The packet's number, which is what an acknowledgement names. A
    /// retransmission re-sends the range under the same number.
    pub(crate) number: u32,
    /// The one-time AEAD nonce salt of this transmission (see [`SALT`]).
    pub(crate) salt: u64,
    /// Whether the number repeats another packet's and must not be acknowledged
    /// (see [`FLAG_UNNUMBERED`]).
    pub(crate) unnumbered: bool,
    /// Whether the payload is sealed with its stream's key.
    pub(crate) sealed: bool,
    /// The header bytes a sealed payload is authenticated against: everything
    /// before the payload, exactly as they arrived.
    pub(crate) ad: &'a [u8],
    /// The tag that closes a sealed payload, when there is one.
    pub(crate) tag: Option<&'a [u8]>,
    /// What this packet acknowledges, when it carries a block.
    pub(crate) ack: Option<Ack>,
    /// The one frame it carries.
    pub(crate) frame: Frame<'a>,
}

/// Read one datagram. Anything this carrier did not write is rejected, never
/// guessed at.
/// One acknowledgement block, read out of `buf` at `at`.
///
/// Its own function because `decode` is at the lint's line budget, and because
/// the block's one invariant belongs in one place: every field is length-checked
/// against the buffer, so a block that runs past the end is `Malformed` rather
/// than a truncated value the caller would trust.
fn decode_ack(buf: &[u8], at: usize) -> Result<Ack, Malformed> {
    let u16_at = |offset: usize| -> Result<u16, Malformed> {
        let slice = buf.get(at + offset..at + offset + 2).ok_or(Malformed)?;
        let array: [u8; 2] = slice.try_into().map_err(|_| Malformed)?;
        Ok(u16::from_le_bytes(array))
    };
    let u32_at = |offset: usize| -> Result<u32, Malformed> {
        let slice = buf.get(at + offset..at + offset + 4).ok_or(Malformed)?;
        let array: [u8; 4] = slice.try_into().map_err(|_| Malformed)?;
        Ok(u32::from_le_bytes(array))
    };
    let u64_at = |offset: usize| -> Result<u64, Malformed> {
        let slice = buf.get(at + offset..at + offset + 8).ok_or(Malformed)?;
        let array: [u8; 8] = slice.try_into().map_err(|_| Malformed)?;
        Ok(u64::from_le_bytes(array))
    };
    Ok(Ack {
        largest: u32_at(0)?,
        below: u32_at(4)?,
        bits: u64_at(8)?,
        stream: u32_at(16)?,
        prefix: u64_at(20)?,
        runs: [
            ReceivedRun {
                behind: u16_at(28)?,
                len: u16_at(30)?,
            },
            ReceivedRun {
                behind: u16_at(32)?,
                len: u16_at(34)?,
            },
        ],
    })
}

pub(crate) fn decode(buf: &[u8]) -> Result<Packet<'_>, Malformed> {
    if buf.len() < HEAD {
        return Err(Malformed);
    }
    let flags = buf[0];
    let kind = Kind::from_bits(flags & KIND_MASK).ok_or(Malformed)?;
    let fin = flags & FLAG_FIN != 0;
    let sealed = flags & FLAG_SEALED != 0;
    let bytes = |range: std::ops::Range<usize>| -> Result<u32, Malformed> {
        let slice = buf.get(range).ok_or(Malformed)?;
        let array: [u8; 4] = slice.try_into().map_err(|_| Malformed)?;
        Ok(u32::from_le_bytes(array))
    };
    let id = bytes(1..5)?;
    let number = bytes(5..9)?;
    let mut at = HEAD;
    let salt = if flags & FLAG_UNNUMBERED == 0 {
        let slice = buf.get(at..at + SALT).ok_or(Malformed)?;
        let array: [u8; 8] = slice.try_into().map_err(|_| Malformed)?;
        at += SALT;
        u64::from_le_bytes(array)
    } else {
        0
    };
    let ack = if flags & FLAG_ACK != 0 {
        let block = decode_ack(buf, at)?;
        at += ACK;
        Some(block)
    } else {
        None
    };
    let payload = |start: usize, len: usize| -> Result<&[u8], Malformed> {
        let slice = buf.get(start..start + len).ok_or(Malformed)?;
        Ok(slice)
    };
    let u16_at = |at: usize| -> Result<u16, Malformed> {
        let slice = buf.get(at..at + 2).ok_or(Malformed)?;
        let array: [u8; 2] = slice.try_into().map_err(|_| Malformed)?;
        Ok(u16::from_le_bytes(array))
    };
    let mut ad: &[u8] = &[];
    let mut tag: Option<&[u8]> = None;
    let frame = match kind {
        Kind::Ack => Frame::None,
        Kind::Stream => {
            let stream = bytes(at..at + 4)?;
            let slice = buf.get(at + 4..at + 12).ok_or(Malformed)?;
            let array: [u8; 8] = slice.try_into().map_err(|_| Malformed)?;
            let offset = u64::from_le_bytes(array);
            let len = usize::from(u16_at(at + 12)?);
            // A sealed payload is `len` bytes *including* its tag, and the header
            // before it is what the tag authenticates.
            let payload_at = at + STREAM;
            ad = buf.get(..payload_at).ok_or(Malformed)?;
            let (data, tag_at) = if sealed {
                let body = len.checked_sub(SEAL_TAG).ok_or(Malformed)?;
                (payload(payload_at, body)?, Some(payload_at + body))
            } else {
                (payload(payload_at, len)?, None)
            };
            if let Some(tag_at) = tag_at {
                tag = Some(payload(tag_at, SEAL_TAG)?);
            }
            Frame::Stream {
                id: stream,
                offset,
                fin,
                data,
            }
        }
        Kind::Credit => {
            let slice = buf.get(at..at + 8).ok_or(Malformed)?;
            let array: [u8; 8] = slice.try_into().map_err(|_| Malformed)?;
            Frame::Credit {
                connection: u64::from_le_bytes(array),
            }
        }
        Kind::Reset => {
            let stream = bytes(at..at + 4)?;
            let code = buf.get(at + 4).copied().ok_or(Malformed)?;
            let code = ResetCode::from_bits(code).ok_or(Malformed)?;
            Frame::Reset { id: stream, code }
        }
        Kind::Datagram => datagram_frame(buf, at)?,
    };
    Ok(Packet {
        id,
        number,
        salt,
        unnumbered: flags & FLAG_UNNUMBERED != 0,
        sealed,
        ad,
        tag,
        ack,
        frame,
    })
}

#[cfg(test)]
mod tests {
    #![expect(
        clippy::unwrap_used,
        reason = "tests unwrap values they just constructed"
    )]
    use super::*;

    fn roundtrip<'a>(
        buf: &'a mut [u8; MAX_DATAGRAM],
        id: u32,
        number: u32,
        ack: Option<Ack>,
        frame: Frame<'_>,
    ) -> Packet<'a> {
        let len = encode(buf, id, number, 0, ack, frame).unwrap();
        assert!(len <= MAX_DATAGRAM);
        decode(&buf[..len]).unwrap()
    }

    /// Every frame kind survives the wire with its fields intact.
    #[test]
    fn every_frame_round_trips() {
        let ack = Ack {
            largest: 7,
            below: 2,
            bits: 0b1010_0000_0000_0000_0000_0000_0000_0000_0000_0000_0000_0000_0000_0000_0000_0001,
            // Non-zero on purpose: a decode that forgot the stream block would
            // still pass every other test with it.
            stream: 42,
            prefix: 9_000_000_000,
            ..Ack::default()
        };
        let data = [1u8, 2, 3, 4, 5];
        let cases = [
            Frame::Stream {
                id: 3,
                offset: 4096,
                fin: true,
                data: &data,
            },
            Frame::Credit {
                connection: 1 << 40,
            },
            Frame::Reset {
                id: 5,
                code: ResetCode::Aborted,
            },
            Frame::Datagram {
                id: 0xdead_beef,
                data: &data,
            },
            Frame::None,
        ];
        for frame in cases {
            let mut buf = [0u8; MAX_DATAGRAM];
            let packet = roundtrip(&mut buf, 0xAB, 42, Some(ack), frame);
            assert_eq!(packet.id, 0xAB);
            assert_eq!(packet.number, 42);
            assert_eq!(packet.ack, Some(ack));
            assert_eq!(packet.frame, frame, "frame {frame:?} must survive");
        }
    }

    /// A datagram frame takes no packet number and never reaches the recovery table.
    ///
    /// The one property the class exists for: a lost datagram must not leave a hole in
    /// the peer's cumulative frontier, or the sender's flight would never retire and the
    /// next datagram would pay for a repair the application does not want.
    #[test]
    fn a_datagram_frame_is_unnumbered() {
        let data = [7u8; 1200];
        let frame = Frame::Datagram { id: 9, data: &data };
        let mut buf = [0u8; MAX_DATAGRAM];
        let written = encode(&mut buf, 1, 424_242, 0, None, frame).unwrap();
        assert!(
            buf[0] & FLAG_UNNUMBERED != 0,
            "a datagram frame must not consume a packet number"
        );
        let packet = decode(&buf[..written]).unwrap();
        assert_eq!(
            packet.number, 424_242,
            "the number repeats the last data packet"
        );
        assert_eq!(packet.frame, frame);
        // A payload that fills a datagram is the size the class is for.
        assert_eq!(written, HEAD + DATAGRAM + data.len());
    }

    /// A packet without an acknowledgement block is four bytes shorter and says
    /// so, which is how a bare stream frame stays cheap.
    #[test]
    fn a_packet_without_an_acknowledgement_decodes_as_one() {
        let mut buf = [0u8; MAX_DATAGRAM];
        let len = encode(
            &mut buf,
            1,
            1,
            0,
            None,
            Frame::Stream {
                id: 1,
                offset: 0,
                fin: false,
                data: b"hello",
            },
        )
        .unwrap();
        assert_eq!(len, HEAD + SALT + STREAM + 5);
        let packet = decode(&buf[..len]).unwrap();
        assert_eq!(packet.ack, None);
    }

    /// The bitmap remembers what arrived below the largest number, in any order.
    #[test]
    fn the_acknowledgement_bitmap_remembers_any_order() {
        let mut set = AckSet::default();
        assert!(set.insert(10));
        assert!(set.contains(10));
        assert!(set.insert(8));
        assert!(set.insert(9));
        assert!(!set.insert(9), "a repeated packet is not news");
        assert!(set.contains(8) && set.contains(9) && set.contains(10));
        assert!(!set.contains(7), "nothing was said about 7");
        let block = set.packet().unwrap();
        assert_eq!(block.largest, 10);
        assert!(set.insert(70), "a jump folds the window forward");
        assert!(set.contains(70));
        assert!(
            set.contains(10),
            "a jump of sixty keeps the old window inside the bitmap"
        );
        assert!(
            set.insert(200),
            "a jump past the window drops what was below"
        );
        assert!(
            set.contains(70),
            "a number past the bitmap is still named by a run, because the receiver still remembers it"
        );
        let block = set.packet().unwrap();
        assert!(
            block.contains(70) && !block.contains(199),
            "the block names what arrived and nothing else"
        );
    }

    /// A run older than the bitmap is named, and survives the wire unchanged.
    #[test]
    fn a_run_older_than_the_bitmap_is_named() {
        let mut set = AckSet::default();
        for number in 100..=110 {
            set.insert(number);
        }
        set.insert(400);
        let block = set.packet().unwrap();
        assert_eq!(block.largest, 400);
        assert_eq!(
            block.runs[0],
            ReceivedRun {
                behind: 400 - 110,
                len: 11
            },
            "the old run is named relative to the largest number"
        );
        assert!(
            block.contains(100) && block.contains(110) && !block.contains(99),
            "the run names exactly the numbers that arrived"
        );
        let mut buf = vec![0u8; MAX_DATAGRAM];
        let len = encode(&mut buf, 1, 1, 0, Some(block), Frame::None).unwrap();
        let decoded = decode(&buf[..len]).unwrap();
        assert_eq!(
            decoded.ack.unwrap(),
            block,
            "the two encoders and the decoder agree on the run layout"
        );
    }

    /// The receiver remembers a whole flight, not the first few hundred numbers
    /// above the frontier.
    ///
    /// The old set kept out-of-order numbers one at a time and gave up after
    /// 256 of them. One lost packet makes every later number out of order, so a
    /// flight wider than 256 numbers had its later numbers forgotten: the two
    /// runs reported to the peer could only name what was inside the first 256,
    /// and the rest could only be re-sent. Runs are memory-efficient, so a
    /// whole flight fits and a run thousands of numbers behind the largest is
    /// still named.
    #[test]
    fn a_run_thousands_of_numbers_behind_the_largest_is_named() {
        // A hole at 0 and another at 3000, everything else delivered.
        let mut set = AckSet::default();
        for number in (1..=6000u32).filter(|number| *number != 3000) {
            set.insert(number);
        }
        let block = set.packet().unwrap();
        assert_eq!(block.largest, 6000);
        assert_eq!(block.below, 0, "the frontier stops at the first hole");
        assert!(
            block.contains(5999) && block.contains(4500),
            "the run above the second hole is named: {block:?}"
        );
        assert!(
            block.contains(1) && block.contains(2999),
            "and so is the run between the two holes: {block:?}"
        );
        assert!(!block.contains(0) && !block.contains(3000));

        // Filling the first hole moves the frontier to the second, and filling
        // that one crosses the whole flight in one acknowledgement.
        assert!(set.insert(0));
        assert_eq!(set.below(), 3000, "the frontier crosses the first run");
        assert!(set.insert(3000));
        assert_eq!(set.below(), 6001, "and the second run when its hole fills");
    }

    /// A packet number may be sent more than once; a fresh salt makes each
    /// transmission's nonce unique (see `SALT` and `Recovery::on_resend`).
    #[test]
    fn a_number_sent_twice_carries_a_fresh_salt() {
        let mut first = [0u8; MAX_DATAGRAM];
        let mut second = [0u8; MAX_DATAGRAM];
        let frame = || Frame::Stream {
            id: 1,
            offset: 0,
            fin: false,
            data: b"abc",
        };
        let a_len = encode(&mut first, 1, 7, 11, None, frame()).unwrap();
        let b_len = encode(&mut second, 1, 7, 12, None, frame()).unwrap();
        let a = decode(&first[..a_len]).unwrap();
        let b = decode(&second[..b_len]).unwrap();
        assert_eq!(a.number, b.number, "the record's number is reused");
        assert_ne!(a.salt, b.salt, "the transmission's salt is fresh");
        assert_eq!(a.frame, b.frame, "and the range is the same");
    }

    /// Anything this carrier did not write is rejected, never guessed at.
    #[test]
    fn malformed_datagrams_are_rejected() {
        assert!(decode(&[]).is_err(), "an empty datagram");
        assert!(decode(&[0u8; 8]).is_err(), "shorter than the head");
        let mut buf = [0u8; MAX_DATAGRAM];
        let len = encode(
            &mut buf,
            1,
            1,
            0,
            None,
            Frame::Stream {
                id: 1,
                offset: 0,
                fin: false,
                data: b"hello world",
            },
        )
        .unwrap();
        assert!(decode(&buf[..len - 1]).is_err(), "a truncated payload");
        let mut unknown = buf;
        unknown[0] = 0b0000_0111;
        assert!(
            decode(&unknown[..len]).is_err(),
            "an unknown frame kind is not guessed at"
        );
    }

    /// A packet never grows past the datagram budget, whatever the frame.
    #[test]
    fn the_largest_frame_fits_the_datagram_budget() {
        let payload = [7u8; MAX_STREAM_PAYLOAD];
        let mut buf = [0u8; MAX_DATAGRAM];
        let len = encode(
            &mut buf,
            1,
            1,
            0,
            Some(Ack::default()),
            Frame::Stream {
                id: 1,
                offset: 0,
                fin: false,
                data: &payload,
            },
        )
        .unwrap();
        assert_eq!(len, MAX_DATAGRAM);
        let too_big = [7u8; MAX_STREAM_PAYLOAD + 1];
        assert!(
            encode(
                &mut buf,
                1,
                1,
                0,
                Some(Ack::default()),
                Frame::Stream {
                    id: 1,
                    offset: 0,
                    fin: false,
                    data: &too_big,
                },
            )
            .is_none(),
            "a frame that would not fit must be refused, not truncated"
        );
    }

    /// The path-MTU clamp arithmetic, per family.
    ///
    /// Every row is a boundary a wrong constant would move: the default datagram
    /// on a clean path, the 1280-byte IPv6 minimum (the path this exists for), a
    /// path exactly the size of the current datagram, a jumbo path, and a path too
    /// small to carry a stream frame at all. The IPv6 column is what the
    /// `IPV6_MTU` probe feeds: its overhead is 48 bytes, not the IPv4 pair.
    #[test]
    fn clamp_mtu_fits_the_path_per_family() {
        fn row(current: usize, path_mtu: usize, v4: Option<usize>, v6: Option<usize>) {
            assert_eq!(
                clamp_mtu(current, path_mtu, false),
                v4,
                "IPv4: {current} on a {path_mtu} path"
            );
            assert_eq!(
                clamp_mtu(current, path_mtu, true),
                v6,
                "IPv6: {current} on a {path_mtu} path"
            );
        }

        // A clean path: the default datagram fits (1400 + 28 / 48 <= 65536).
        row(MAX_DATAGRAM, 65536, None, None);
        // 1280: the IPv6 minimum every real path must carry.
        row(
            MAX_DATAGRAM,
            1280,
            Some(1280 - IPV4_UDP_HEADERS),
            Some(1280 - IPV6_UDP_HEADERS),
        );
        // A path exactly the size of the datagram still fragments once the IP
        // header is added, so it must shrink.
        row(
            MAX_DATAGRAM,
            MAX_DATAGRAM,
            Some(MAX_DATAGRAM - IPV4_UDP_HEADERS),
            Some(MAX_DATAGRAM - IPV6_UDP_HEADERS),
        );
        // Too small to carry a stream frame: not our call to make — leave the
        // engine alone rather than produce an unsendable size.
        row(
            MAX_DATAGRAM,
            MIN_DATAGRAM + IPV4_UDP_HEADERS - 1,
            None,
            None,
        );
        // Never grows: a jumbo path leaves a session that already shrank.
        row(1252, 9000, None, None);
        // Both families' 1280 arithmetic against the shipped default: the IPv6
        // minimum a v6 session must not exceed is 1 232.
        assert_eq!(clamp_mtu(MAX_DATAGRAM, 1280, true), Some(1232));
        assert_eq!(
            clamp_mtu(MAX_DATAGRAM, 1280, false),
            Some(1280 - IPV4_UDP_HEADERS)
        );
    }

    /// The `EMSGSIZE` fallback is a datagram that always fits a 1280-byte path,
    /// and the stream payload derived from the session's datagram stays positive.
    #[test]
    fn the_minimum_path_datagram_fits_the_smallest_real_mtu() {
        for ipv6 in [false, true] {
            let datagram = minimum_path_datagram(ipv6);
            let overhead = if ipv6 {
                IPV6_UDP_HEADERS
            } else {
                IPV4_UDP_HEADERS
            };
            assert_eq!(datagram + overhead, MIN_PATH_MTU);
            assert!(datagram >= MIN_DATAGRAM);
            assert!(stream_payload(datagram) > 0);
        }
        assert_eq!(minimum_path_datagram(false), 1252);
        assert_eq!(minimum_path_datagram(true), 1232);
    }
}
