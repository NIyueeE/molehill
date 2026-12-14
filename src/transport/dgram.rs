//! One outbound datagram batch, described for the batched syscalls.
//!
//! The *shape* of a batch — a reusable staging buffer plus one [`Span`] per
//! datagram — is what `sendmmsg` takes: a contiguous span of the staging
//! buffer, or a [`Span::Split`] whose payload travels by reference as a second
//! iovec and is never copied.
//!
//! Linux-only, like the syscalls that read it. The non-Linux send path posts
//! `(offset, length)` pairs straight from the pump's staging and uses none of
//! this. The module is separate from `udp_batch.rs` for a historical reason
//! only: these types were moved out of it while the non-Linux fallback still
//! referred to them, and a platform without `sendmmsg` could not compile them
//! where they were.

use bytes::Bytes;

use crate::transport::mhd::MHD_OVERHEAD;

/// Datagrams per syscall. 32 × ~1.5 KiB ≈ 48 KiB per wake; far below
/// `UIO_MAXIOV`, and a whole burst fits in one call.
pub const BATCH: usize = 64;

/// Either a contiguous span of the batch's staging buffer, or a staged
/// header plus an external payload — the engine segment's own buffer,
/// sent as a second iovec so the payload is never copied for the wire.
/// The two shapes are byte-identical on the wire: a datagram is a
/// 24-byte header plus its payload either way.
#[derive(Clone)]
pub enum Span {
    /// A whole datagram at `off..off + len` inside the batch buffer.
    Staged { off: usize, len: usize },
    /// A two-iovec datagram: a `MHD_OVERHEAD` header at `hdr_off` inside
    /// the batch buffer, then `payload` by reference. The `Bytes` handle
    /// is an O(1) share of the engine segment's buffer.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "the carrier's pump currently stages every packet; this \
                      is the zero-copy shape the batched send path keeps for \
                      the owned-write seam, exercised by udp_batch's test"
        )
    )]
    Split { hdr_off: usize, payload: Bytes },
}

impl Span {
    /// The datagram's total length on the wire (header + payload).
    pub fn len(&self) -> usize {
        match self {
            Span::Staged { len, .. } => *len,
            Span::Split { payload, .. } => MHD_OVERHEAD + payload.len(),
        }
    }
}
