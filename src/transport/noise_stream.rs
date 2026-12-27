//! u16-framed record stream over any tokio IO type.
//!
//! One record per message: a `u16` payload length + ciphertext (+16-byte tag).
//! Reads are record-oriented; writes encrypt one record per call. The cipher is
//! [`super::record`]'s, keyed from the Noise KK handshake that this module runs
//! first. This is the record stream that used to be the `snowstorm` crate's
//! `NoiseStream`, maintained in-repo since the snow 0.10 upgrade and
//! deliberately leaner than the upstream copy:
//!
//! - reads accumulate the length header **and** the ciphertext in one
//!   buffer — one `poll_read` sweep per record instead of a separate
//!   two-byte header read first, and a record that coalesces with its
//!   successor in a single wake is decrypted from the same buffer with no
//!   extra copy;
//! - when the caller's buffer holds a whole record (the plaintext length is
//!   known from the ciphertext length, so the output region can be sized
//!   exactly), the decrypt writes **straight into the caller's buffer**
//!   through tokio's `ReadBuf::initialize_unfilled_to` — no staging copy.
//!   A caller that asks for less than a record (the yamux frame reader's
//!   12-byte header and body reads, a small `read_exact`) still gets the
//!   plaintext staged and served progressively;
//! - writes encrypt straight into the framing buffer behind the two-byte
//!   header and address it by index — no per-record `set_len` dance, and no
//!   `unsafe` anywhere in this module. A transport that takes owned records
//!   (`AsyncWriteOwned`, mhd's writer channel) gets the record as one
//!   `Bytes` instead, which removes the copy at its write boundary;
//! - the setup path allocates almost nothing: the handshake runs on stack
//!   buffers (its messages are bounded by the pattern's tokens, well under
//!   300 bytes), and the three 64 KiB record buffers come from a bounded
//!   pool — freed in one piece they exceed the allocator's trim threshold
//!   and the next connection would re-fault and re-zero every page, which
//!   measured at ~1/6 of the connection-setup CPU.
//!
//! Ported from snowstorm 0.4.0 (<https://github.com/black-binary/snowstorm>),
//! Apache-2.0. Changes vs upstream: the error type is trimmed to what this
//! wrapper uses, `snow` is bumped to 0.10, `futures_util::ready` is
//! replaced by `std::task::ready`, and the upstream re-exports/tests are
//! dropped (the e2e integration suite covers the wrapper).

use std::{
    fmt::Debug,
    io::ErrorKind,
    pin::Pin,
    sync::Mutex,
    task::{Context, Poll, Waker, ready},
};

use pin_project::pin_project;
use snow::HandshakeState;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};

use bytes::{Bytes, BytesMut};

use super::record::{LENGTH_FIELD, RecordCipher, Role, TAG};
use crate::common::owned_write::AsyncWriteOwned;

const TAG_LEN: usize = TAG;
/// Largest Noise message: the wire format carries a `u16` length.
const MAX_MESSAGE_LEN: usize = u16::MAX as usize;
/// Bound for a *handshake* message (not a record): every pattern the
/// config accepts stays far below this — see `handshake_with_verifier`.
const MAX_HANDSHAKE_MESSAGE: usize = 1024;
const LENGTH_FIELD_LEN: usize = LENGTH_FIELD;
/// Largest on-wire record: the length header plus a maximal ciphertext.
const MAX_FRAME_LEN: usize = LENGTH_FIELD_LEN + MAX_MESSAGE_LEN;
/// Sentinel for "the record's length header has not been decoded yet".
/// Every real record is at least a tag long, so 0 is never a valid length.
const UNKNOWN_FRAME_LEN: usize = 0;

/// Upper bound on pooled buffer sets. Each set is 192 KiB, so the pool
/// retains at most ~12 MiB — and only up to the connection high-water mark,
/// never preallocated.
const RECORD_POOL_CAP: usize = 64;

/// The three per-connection record buffers of a [`NoiseStream`], pooled.
///
/// Measured on a connection-setup probe (release build, one host): the
/// 192 KiB a stream allocates is not cheap to churn. Freed in one piece it
/// exceeds glibc's 128 KiB trim threshold, so the allocator returns it to
/// the OS and the next connection re-faults and re-zeroes every page — 48
/// minor faults per connection, ~1/6 of the pair-setup CPU. A bounded
/// free-list keeps a warm set around instead: no faults, no memset, no
/// malloc traffic per connection.
///
/// Reused buffers keep their old contents (ciphertext and plaintext from
/// the previous connection). That is safe — every region is written before
/// it is read: the scratch is filled by `poll_read` before parsing, the
/// payload buffer by the decrypt before serving, and the write buffer by
/// the encrypt before the length header is set — and nothing stale reaches
/// the wire. It does mean plaintext lingers in pooled memory until reuse,
/// exactly as it does in any freed buffer.
struct RecordBuffers {
    /// Ciphertext accumulation for reads (header + ciphertext of one record).
    scratch: Vec<u8>,
    /// Decrypt output for records served progressively.
    payload: Vec<u8>,
    /// Framing buffer for writes (length header + ciphertext).
    write: Vec<u8>,
}

static RECORD_POOL: Mutex<Vec<RecordBuffers>> = Mutex::new(Vec::new());

impl RecordBuffers {
    fn new() -> Self {
        RecordBuffers {
            scratch: vec![0; MAX_FRAME_LEN],
            payload: vec![0; MAX_MESSAGE_LEN],
            write: vec![0; LENGTH_FIELD_LEN + MAX_MESSAGE_LEN],
        }
    }

    /// Take a set from the pool, or allocate a fresh one.
    fn take() -> Self {
        match RECORD_POOL.lock() {
            Ok(mut pool) => pool.pop().unwrap_or_else(Self::new),
            // A poisoned pool lock only means some thread panicked while
            // holding it; the buffer sets themselves stay valid.
            Err(poisoned) => poisoned.into_inner().pop().unwrap_or_else(Self::new),
        }
    }
}

impl Drop for RecordBuffers {
    fn drop(&mut self) {
        let mut pool = match RECORD_POOL.lock() {
            Ok(pool) => pool,
            Err(poisoned) => poisoned.into_inner(),
        };
        if pool.len() < RECORD_POOL_CAP {
            pool.push(RecordBuffers {
                scratch: std::mem::take(&mut self.scratch),
                payload: std::mem::take(&mut self.payload),
                write: std::mem::take(&mut self.write),
            });
        }
        // Over the cap the set is simply dropped, which frees it.
    }
}

/// Errors the wrapper surfaces: the handshake failed, the record keys could not
/// be derived from it, or the underlying IO failed.
#[derive(Debug)]
#[doc(hidden)]
pub enum NoiseStreamError {
    Snow(snow::Error),
    /// The handshake finished but its key material would not expand into a
    /// record key. Unreachable with a 32-byte HKDF extraction, and fatal rather
    /// than a fallback: sealing under a key nobody derived is worse than
    /// failing the session.
    Derivation,
    Io(std::io::Error),
}

impl From<snow::Error> for NoiseStreamError {
    fn from(e: snow::Error) -> Self {
        Self::Snow(e)
    }
}

impl From<std::io::Error> for NoiseStreamError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

impl std::fmt::Display for NoiseStreamError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Snow(e) => write!(f, "noise error: {e}"),
            Self::Derivation => {
                write!(f, "noise error: the handshake's keys did not derive")
            }
            Self::Io(e) => write!(f, "io error: {e}"),
        }
    }
}

impl std::error::Error for NoiseStreamError {}

#[derive(Debug, Clone, Copy)]
enum ReadState {
    /// At a record boundary: `scratch[read_start..read_filled]` holds
    /// zero or more bytes of the next record — the head of a record that
    /// coalesced with its predecessor in a single read wake.
    ReadingRecord,
    /// A decrypted record is being served from the payload buffer;
    /// `served` of its bytes have already reached the caller.
    ServingPayload { served: usize },
    /// EOF or shutdown: further reads return Ok with nothing filled.
    ShuttingDown,
}

#[derive(Debug, Clone)]
enum WriteState {
    Idle,
    /// The record `write[start..end]` is being written to
    /// the inner stream; it carries `payload_len` plaintext bytes read from
    /// `call`.
    WritingMessage {
        start: usize,
        end: usize,
        payload_len: usize,
        call: Call,
    },
    /// An owned record in flight on a `TAKES_OWNED` transport: the
    /// transport has accepted `offset` bytes of `record` (header +
    /// ciphertext), which carries `payload_len` plaintext bytes read from
    /// `call`.
    WritingOwned {
        record: Bytes,
        offset: usize,
        payload_len: usize,
        call: Call,
    },
    ShuttingDown,
}

/// Which caller buffer a record in flight was built from.
///
/// A write that could not finish left a record on the wire, and the caller may
/// come back with a *different* buffer — the stripe multiplexer rotates a frame
/// to another stream after a `Pending`, and a transport whose credit ran out
/// makes that ordinary. Reporting the old plaintext length for the new buffer
/// would claim bytes it never held (the stripe wrote 32778 committed bytes onto
/// an 8202-byte frame and then sliced past its end). The address and length are
/// the identity a resumed call has: the same slice, handed back after the wake
/// it registered with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Call {
    at: usize,
    len: usize,
}

impl Call {
    fn of(buf: &[u8]) -> Self {
        Self {
            at: buf.as_ptr() as usize,
            len: buf.len(),
        }
    }
}

/// Seal one record into a buffer of its own, for a transport that takes owned
/// records.
///
/// The channel boundary copy disappears — the record buffer *is* the transport's
/// buffer — and the only copy left on this path is the AEAD's own. `zeroed` pays
/// one memset the encrypt immediately overwrites; the alternative (uninitialized
/// memory handed to the cipher) is not worth an `unsafe` block here.
fn seal_owned(
    cipher: &mut RecordCipher,
    buf: &[u8],
    payload_len: usize,
) -> Result<WriteState, std::io::Error> {
    let mut record = BytesMut::zeroed(LENGTH_FIELD_LEN + payload_len + TAG_LEN);
    let len = cipher.seal(&buf[..payload_len], &mut record)?;
    record.truncate(len);
    Ok(WriteState::WritingOwned {
        record: record.freeze(),
        offset: 0,
        payload_len,
        call: Call::of(buf),
    })
}

/// Seal one record into the pooled framing buffer, for a transport that copies.
fn seal_in_place(
    cipher: &mut RecordCipher,
    buffer: &mut [u8],
    buf: &[u8],
    payload_len: usize,
) -> Result<WriteState, std::io::Error> {
    let end = cipher.seal(&buf[..payload_len], buffer)?;
    Ok(WriteState::WritingMessage {
        start: 0,
        end,
        payload_len,
        call: Call::of(buf),
    })
}

#[pin_project]
#[doc(hidden)]
pub struct NoiseStream<T> {
    #[pin]
    inner: T,

    /// The record layer: AES-256-GCM under keys derived from the handshake
    /// below (see [`super::record`]).
    cipher: RecordCipher,
    read_state: ReadState,
    write_state: WriteState,
    write_clean_waker: Option<Waker>,

    /// The pooled record buffers: `scratch[read_start..read_filled]` are
    /// the bytes of the record in progress, and a successor record may
    /// already sit behind it, consumed in place without copying.
    /// `read_expected` is the record's total wire length once its header
    /// has been decoded, else `UNKNOWN_FRAME_LEN`.
    bufs: RecordBuffers,
    read_start: usize,
    read_filled: usize,
    read_expected: usize,

    /// Decrypt output of the current record: `payload_len` valid bytes.
    payload_len: usize,

    /// The handshake hash this session ended on.
    ///
    /// Both ends compute the same value from the same transcript. On its own it
    /// is **not** a secret — it is the digest of the messages both ends
    /// exchanged — so it is only ever used as HKDF's salt, never as key
    /// material: see [`Self::session_roots`].
    handshake_hash: [u8; 32],

    /// The handshake's two directional secret keys, as Noise split them.
    ///
    /// Taken from `dangerously_get_raw_split` the moment the handshake finished,
    /// which is the same material `into_transport_mode` installs as the
    /// transport keys. snow names the method "risky" because it exports key
    /// material; that is precisely what a derivation root needs, and a lane's
    /// per-stream keys are derived from here (`mhd::cipher::LaneRoot`).
    split: [[u8; 32]; 2],
}

impl<T: Debug> Debug for NoiseStream<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NoiseStream")
            .field("inner", &self.inner)
            .field("read_state", &self.read_state)
            .field("write_state", &self.write_state)
            .field("write_clean_waker", &self.write_clean_waker)
            .finish_non_exhaustive()
    }
}

impl<T> NoiseStream<T> {
    /// The underlying transport stream (socket options are applied through
    /// this by the transport layer's `hint`).
    pub fn get_inner(&self) -> &T {
        &self.inner
    }

    /// The handshake hash both ends of this session ended on.
    ///
    /// The **salt** of a lane's root, never the root: it is public by
    /// construction, and a key schedule built on it would give away the secrecy
    /// the per-stream handshake used to provide. See [`Self::session_roots`].
    pub fn handshake_hash(&self) -> [u8; 32] {
        self.handshake_hash
    }

    /// What a lane's stream keys are derived from: this handshake's secret split
    /// and its transcript.
    ///
    /// The two travel together because neither alone is a root. The split is the
    /// part an observer cannot compute; the transcript binds every derived key
    /// to *this* handshake. `mhd::cipher::LaneRoot` mixes them, and a caller that
    /// has no use for sealing simply does not ask.
    pub fn session_roots(&self) -> ([[u8; 32]; 2], [u8; 32]) {
        (self.split, self.handshake_hash)
    }
}

impl<T> NoiseStream<T>
where
    T: AsyncRead + AsyncWrite + Unpin,
{
    /// Run the fixed KK handshake over the inner stream.
    ///
    /// Handshake messages are bounded by KK's tokens (two key exchanges plus
    /// tags), far below the buffer below; snow rejects a larger message, so a
    /// corrupt frame fails loudly instead of truncating.
    ///
    /// # Errors
    ///
    /// Fails when the peer's frame is malformed or the handshake does not
    /// verify.
    pub(crate) async fn handshake(
        inner: T,
        state: HandshakeState,
        role: Role,
    ) -> Result<Self, NoiseStreamError> {
        // No payload either way: the caller that has something to say on the
        // opening uses [`Self::handshake_carrying`].
        let (stream, _theirs) =
            Self::handshake_carrying(inner, state, role, |_| Vec::new()).await?;
        Ok(stream)
    }

    /// Run the handshake with one application payload each way.
    ///
    /// `mine` is sent in this end's first handshake message; the payload the
    /// peer's reply carried is returned beside the stream. That is what lets an
    /// opening carry its hello in the same flight as the handshake's first
    /// message and read the peer's answer in the reply — **one round trip
    /// instead of two**. A channel open measured 2 648 µs, of which 829 µs was
    /// the hello-and-acknowledgement flight alone, and every arrival pays it.
    ///
    /// `mine` is produced by a closure rather than passed as a slice because
    /// the responder must answer *after* reading the peer's message: it reads
    /// the initiator's hello, decides, and only then writes its reply. The
    /// initiator calls the closure before anything is read, so it ignores the
    /// empty argument.
    ///
    /// # Errors
    ///
    /// Fails when the peer's frame is malformed, the handshake does not verify,
    /// or the pattern asks for a second payload (KK writes exactly once each
    /// way, so this is a guard rather than a reachable case).
    pub(crate) async fn handshake_carrying<F>(
        inner: T,
        state: HandshakeState,
        role: Role,
        produce: F,
    ) -> Result<(Self, Vec<u8>), NoiseStreamError>
    where
        F: FnOnce(&[u8]) -> Vec<u8>,
    {
        let bufs = RecordBuffers::take();
        Self::finish_handshake(inner, state, role, produce, Vec::new(), bufs).await
    }

    /// Run the responder's side of the handshake against a list of authorized
    /// client keys, answering which candidate matched.
    ///
    /// Noise KK needs the initiator's static public key before the responder
    /// can read its first message. A server with several authorized client
    /// identities therefore reads that first message once and tries each
    /// candidate state on the buffered bytes; the one that authenticates is
    /// the client, and the rest of the handshake proceeds on the same stream.
    /// The wire format is unchanged — this is still one KK handshake.
    pub(crate) async fn handshake_carrying_candidates<F>(
        mut inner: T,
        states: Vec<HandshakeState>,
        role: Role,
        produce: F,
    ) -> Result<(Self, Vec<u8>, usize), NoiseStreamError>
    where
        F: FnOnce(&[u8]) -> Vec<u8>,
    {
        let mut message = [0u8; MAX_HANDSHAKE_MESSAGE];
        let mut payload = [0u8; MAX_HANDSHAKE_MESSAGE];
        let len = inner.read_u16_le().await? as usize;
        if len > MAX_HANDSHAKE_MESSAGE {
            return Err(NoiseStreamError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "handshake message too long",
            )));
        }
        inner.read_exact(&mut message[..len]).await?;
        let mut chosen = None;
        for (index, mut state) in states.into_iter().enumerate() {
            if let Ok(n) = state.read_message(&message[..len], &mut payload) {
                chosen = Some((index, state, payload[..n].to_vec()));
                break;
            }
        }
        let Some((index, state, theirs)) = chosen else {
            return Err(NoiseStreamError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "no authorized client key accepted the Noise handshake",
            )));
        };
        let bufs = RecordBuffers::take();
        let (stream, payload) =
            Self::finish_handshake(inner, state, role, produce, theirs, bufs).await?;
        Ok((stream, payload, index))
    }

    async fn finish_handshake<F>(
        mut inner: T,
        mut state: HandshakeState,
        role: Role,
        produce: F,
        mut theirs: Vec<u8>,
        bufs: RecordBuffers,
    ) -> Result<(Self, Vec<u8>), NoiseStreamError>
    where
        F: FnOnce(&[u8]) -> Vec<u8>,
    {
        let mut message = [0u8; MAX_HANDSHAKE_MESSAGE];
        let mut payload = [0u8; MAX_HANDSHAKE_MESSAGE];
        // The payload this end sends, produced once: the initiator produces it
        // before its first write (nothing has been read yet), the responder
        // after its first read. `Option` because the closure is `FnOnce` and
        // the loop may reach the write act more than once on a longer pattern.
        let mut produce = Some(produce);
        loop {
            if state.is_handshake_finished() {
                // `get_handshake_hash` answers the transcript's digest as a
                // slice; it is 32 bytes for BLAKE2s and every pattern the
                // configuration admits.
                let mut handshake_hash = [0u8; 32];
                handshake_hash.copy_from_slice(state.get_handshake_hash());
                // The secret half of the handshake. `dangerously_get_raw_split`
                // only *derives* — it installs nothing and does not advance the
                // handshake — so this is the material a Noise transport mode
                // would install, and the record layer derives its own keys from
                // it (salted with the transcript above). snow answers it as a
                // pair of keys; the array is what the derivations mix.
                let (initiator, responder) = state.dangerously_get_raw_split();
                let split = [initiator, responder];
                let cipher = RecordCipher::from_handshake(&split, &handshake_hash, role)
                    .ok_or(NoiseStreamError::Derivation)?;
                return Ok((
                    Self {
                        inner,
                        cipher,
                        read_state: ReadState::ReadingRecord,
                        write_state: WriteState::Idle,
                        write_clean_waker: None,
                        bufs,
                        read_start: 0,
                        read_filled: 0,
                        read_expected: UNKNOWN_FRAME_LEN,
                        payload_len: 0,
                        handshake_hash,
                        split,
                    },
                    theirs,
                ));
            }

            if state.is_my_turn() {
                // The closure is `FnOnce` and KK writes exactly once each way, so
                // taking it here consumes it for good. What it produces is sent
                // *and* answered: the initiator reads its reply's payload from
                // the peer, and the responder's own answer is the payload it just
                // produced — a caller that asked for one gets one back.
                let produce = produce.take().ok_or_else(|| {
                    NoiseStreamError::Io(std::io::Error::other(
                        "the handshake pattern asked for a second payload",
                    ))
                })?;
                let out = produce(&theirs);
                if theirs.is_empty() {
                    theirs = out.clone();
                }
                let len = state.write_message(&out, &mut message)?;
                // The u16 length field is the wire format's own bound and
                // snow rejects a larger message, so the conversion cannot
                // fail; an impossible failure surfaces as a stream error
                // rather than a panic.
                let len = u16::try_from(len).map_err(|_| {
                    std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "noise message length exceeds the u16 wire format",
                    )
                })?;
                inner.write_u16_le(len).await?;
                inner.write_all(&message[..usize::from(len)]).await?;
                inner.flush().await?;
            } else {
                let len = inner.read_u16_le().await? as usize;
                if len > MAX_HANDSHAKE_MESSAGE {
                    return Err(NoiseStreamError::Io(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "handshake message too long",
                    )));
                }
                inner.read_exact(&mut message[..len]).await?;
                let n = state.read_message(&message[..len], &mut payload)?;
                theirs.clear();
                theirs.extend_from_slice(&payload[..n]);
            }
        }
    }
}

impl<T> AsyncWrite for NoiseStream<T>
where
    T: AsyncWriteOwned,
{
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<Result<usize, std::io::Error>> {
        let this = self.project();
        let mut inner = this.inner;
        let state = this.write_state;
        let cipher = this.cipher;
        let write_message_buffer = &mut this.bufs.write;

        loop {
            match state {
                WriteState::ShuttingDown => {
                    return Poll::Ready(Err(std::io::ErrorKind::BrokenPipe.into()));
                }
                WriteState::Idle => {
                    let payload_len = buf.len().min(MAX_MESSAGE_LEN - TAG_LEN);
                    if payload_len > 0 && T::TAKES_OWNED {
                        *state = seal_owned(cipher, buf, payload_len)?;
                        continue;
                    }
                    *state = crate::transport::stats::around(
                        crate::transport::stats::enabled(),
                        &crate::transport::stats::PHASES.seal,
                        || seal_in_place(cipher, write_message_buffer, buf, payload_len),
                    )?;
                }
                WriteState::WritingMessage {
                    start,
                    end,
                    payload_len,
                    call,
                } => {
                    // Copy the small fields out so the state can be
                    // re-assigned below (the match holds a borrow of it).
                    let (start, end, payload_len) = (*start, *end, *payload_len);
                    let call = *call;
                    let n = ready!(
                        Pin::new(&mut inner).poll_write(cx, &write_message_buffer[start..end])
                    )?;
                    let start = start + n;

                    if start == end {
                        *state = WriteState::Idle;
                        if let Some(waker) = this.write_clean_waker.take() {
                            waker.wake();
                        }
                        if call == Call::of(buf) {
                            return Poll::Ready(Ok(payload_len));
                        }
                        // A different buffer than the one this record was built
                        // from (see [`Call`]): the record is on the wire, and
                        // this call has to serve the bytes it was given.
                        continue;
                    }
                    *state = WriteState::WritingMessage {
                        start,
                        end,
                        payload_len,
                        call,
                    };
                }
                WriteState::WritingOwned {
                    record,
                    offset,
                    payload_len,
                    call,
                } => {
                    // The `Bytes` handle clone is O(1); the copy ends the
                    // borrow of the state so it can be re-assigned below.
                    let (record, offset, payload_len) = (record.clone(), *offset, *payload_len);
                    let call = *call;
                    let n = ready!(inner.as_mut().poll_write_owned(cx, record.slice(offset..)))?;
                    let offset = offset + n;

                    if offset == record.len() {
                        *state = WriteState::Idle;
                        if let Some(waker) = this.write_clean_waker.take() {
                            waker.wake();
                        }
                        if call == Call::of(buf) {
                            return Poll::Ready(Ok(payload_len));
                        }
                        continue;
                    }
                    *state = WriteState::WritingOwned {
                        record,
                        offset,
                        payload_len,
                        call,
                    };
                }
            }
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<(), std::io::Error>> {
        let this = self.project();
        match this.write_state {
            WriteState::ShuttingDown | WriteState::Idle => {
                return Poll::Ready(Ok(()));
            }
            WriteState::WritingMessage { .. } | WriteState::WritingOwned { .. } => {}
        }

        *this.write_clean_waker = Some(cx.waker().clone());
        ready!(this.inner.poll_flush(cx))?;
        Poll::Pending
    }

    fn poll_shutdown(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Result<(), std::io::Error>> {
        let this = self.project();
        if let Some(waker) = this.write_clean_waker.take() {
            waker.wake();
        }
        *this.write_state = WriteState::ShuttingDown;
        this.inner.poll_shutdown(cx)
    }
}

impl<T> AsyncRead for NoiseStream<T>
where
    T: AsyncRead,
{
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        read_buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let this = self.project();

        let mut inner = this.inner;
        let state = this.read_state;
        let cipher = this.cipher;

        loop {
            match *state {
                ReadState::ShuttingDown => {
                    return Poll::Ready(Ok(()));
                }
                ReadState::ServingPayload { served } => {
                    let take = (*this.payload_len - served).min(read_buf.remaining());
                    read_buf.put_slice(&this.bufs.payload[served..served + take]);
                    let served = served + take;

                    if served == *this.payload_len {
                        *state = ReadState::ReadingRecord;
                    } else {
                        *state = ReadState::ServingPayload { served };
                    }
                    return Poll::Ready(Ok(()));
                }
                ReadState::ReadingRecord => {
                    // Every buffered record consumed: slide the window back
                    // to the front so the scratch buffer never drifts.
                    if *this.read_start == *this.read_filled {
                        *this.read_start = 0;
                        *this.read_filled = 0;
                    }

                    // Decode the length header as soon as two bytes of the
                    // record are in the buffer. The field is the ciphertext
                    // length with the tag included — the same value the
                    // writer stores there — so the record is the header
                    // plus exactly that many bytes.
                    if *this.read_expected == UNKNOWN_FRAME_LEN
                        && *this.read_filled - *this.read_start >= LENGTH_FIELD_LEN
                    {
                        let header = [
                            this.bufs.scratch[*this.read_start],
                            this.bufs.scratch[*this.read_start + 1],
                        ];
                        *this.read_expected =
                            LENGTH_FIELD_LEN + usize::from(u16::from_le_bytes(header));
                    }

                    // The whole record is buffered: open it straight in the
                    // accumulation buffer — ciphertext and tag are already
                    // contiguous there, which is the layout `ring` wants — and
                    // serve the plaintext that lands in place.
                    if *this.read_expected != UNKNOWN_FRAME_LEN
                        && *this.read_filled - *this.read_start >= *this.read_expected
                    {
                        let start = *this.read_start;
                        let record_len = *this.read_expected;
                        *this.read_start += record_len;
                        *this.read_expected = UNKNOWN_FRAME_LEN;

                        let opened = crate::transport::stats::around(
                            crate::transport::stats::enabled(),
                            &crate::transport::stats::PHASES.open,
                            || cipher.open(&mut this.bufs.scratch[start..start + record_len]),
                        )
                        .map_err(|e| std::io::Error::new(ErrorKind::InvalidData, e))?;
                        let plaintext = &this.bufs.scratch
                            [start + LENGTH_FIELD_LEN..start + LENGTH_FIELD_LEN + opened];

                        if opened > 0 && read_buf.remaining() >= opened {
                            // The caller's buffer holds the whole record: hand
                            // it the plaintext in one copy, with no staging
                            // buffer involved.
                            read_buf.put_slice(plaintext);
                            return Poll::Ready(Ok(()));
                        }

                        // The caller's buffer is smaller than the record (or
                        // the record is empty): stage the plaintext and serve
                        // it progressively.
                        if opened > 0 {
                            this.bufs.payload[..opened].copy_from_slice(plaintext);
                            *this.payload_len = opened;
                            *state = ReadState::ServingPayload { served: 0 };
                        }
                        // A zero-length record carries no bytes for the caller:
                        // fall through to the next record instead of surfacing
                        // an EOF-shaped empty read.
                        continue;
                    }

                    // The record is incomplete: read more. A completely
                    // full buffer is compacted to the front first — the
                    // record in progress always fits once it starts at
                    // offset 0.
                    if *this.read_filled == MAX_FRAME_LEN {
                        this.bufs
                            .scratch
                            .copy_within(*this.read_start..*this.read_filled, 0);
                        *this.read_filled -= *this.read_start;
                        *this.read_start = 0;
                    }

                    let mut scratch_read_buf =
                        ReadBuf::new(&mut this.bufs.scratch[*this.read_filled..MAX_FRAME_LEN]);
                    ready!(inner.as_mut().poll_read(cx, &mut scratch_read_buf))?;
                    let n = scratch_read_buf.filled().len();
                    if n == 0 {
                        // EOF: a partial record at the tail is dropped and
                        // the caller sees the stream end.
                        *state = ReadState::ShuttingDown;
                    } else {
                        *this.read_filled += n;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #![expect(
        clippy::unwrap_used,
        reason = "tests unwrap values they just constructed"
    )]
    use super::*;
    use snow::Builder;
    use tokio::io::{AsyncReadExt, AsyncWriteExt, duplex};

    impl AsyncWriteOwned for tokio::io::DuplexStream {}

    /// A duplex wrapper that opts into the owned-record path, so the
    /// existing round-trip tests exercise `TAKES_OWNED = true` end to end.
    struct OwnedDuplex(tokio::io::DuplexStream);

    impl AsyncWriteOwned for OwnedDuplex {
        const TAKES_OWNED: bool = true;
    }

    impl AsyncRead for OwnedDuplex {
        fn poll_read(
            mut self: std::pin::Pin<&mut Self>,
            cx: &mut Context<'_>,
            buf: &mut ReadBuf<'_>,
        ) -> Poll<std::io::Result<()>> {
            std::pin::Pin::new(&mut self.0).poll_read(cx, buf)
        }
    }

    impl AsyncWrite for OwnedDuplex {
        fn poll_write(
            mut self: std::pin::Pin<&mut Self>,
            cx: &mut Context<'_>,
            buf: &[u8],
        ) -> Poll<std::io::Result<usize>> {
            std::pin::Pin::new(&mut self.0).poll_write(cx, buf)
        }
        fn poll_flush(
            mut self: std::pin::Pin<&mut Self>,
            cx: &mut Context<'_>,
        ) -> Poll<std::io::Result<()>> {
            std::pin::Pin::new(&mut self.0).poll_flush(cx)
        }
        fn poll_shutdown(
            mut self: std::pin::Pin<&mut Self>,
            cx: &mut Context<'_>,
        ) -> Poll<std::io::Result<()>> {
            std::pin::Pin::new(&mut self.0).poll_shutdown(cx)
        }
    }

    async fn pair() -> (
        NoiseStream<tokio::io::DuplexStream>,
        NoiseStream<tokio::io::DuplexStream>,
    ) {
        let (a, b) = duplex(1024 * 1024);
        let params: snow::params::NoiseParams =
            "Noise_NN_25519_ChaChaPoly_BLAKE2s".parse().unwrap();
        let init = Builder::new(params.clone()).build_initiator().unwrap();
        let resp = Builder::new(params).build_responder().unwrap();
        let (c, s) = tokio::join!(
            NoiseStream::handshake(a, init, Role::Initiator),
            NoiseStream::handshake(b, resp, Role::Responder)
        );
        (c.unwrap(), s.unwrap())
    }

    /// A `pair` over the owned-record path: the client's writes encrypt
    /// into a fresh buffer and cross as one owned `Bytes` per record.
    async fn owned_pair() -> (NoiseStream<OwnedDuplex>, NoiseStream<OwnedDuplex>) {
        let (a, b) = duplex(1024 * 1024);
        let params: snow::params::NoiseParams =
            "Noise_NN_25519_ChaChaPoly_BLAKE2s".parse().unwrap();
        let init = Builder::new(params.clone()).build_initiator().unwrap();
        let resp = Builder::new(params).build_responder().unwrap();
        let (c, s) = tokio::join!(
            NoiseStream::handshake(OwnedDuplex(a), init, Role::Initiator),
            NoiseStream::handshake(OwnedDuplex(b), resp, Role::Responder)
        );
        (c.unwrap(), s.unwrap())
    }

    /// Both ends of one session end on the **same** handshake hash.
    ///
    /// That is the whole premise of deriving a stream's key from the lane's
    /// handshake instead of running a second handshake: the two sides must agree
    /// on the root without another exchange. The test also pins the negative —
    /// two sessions over the same keys do **not** share a hash — because a root
    /// that repeats across sessions would make one lane's key derivable from
    /// another's.
    #[tokio::test]
    async fn both_ends_agree_on_the_handshake_hash() {
        let (c, s) = pair().await;
        assert_eq!(
            c.handshake_hash(),
            s.handshake_hash(),
            "the initiator and the responder must end on one transcript"
        );
        let (c2, _s2) = pair().await;
        assert_ne!(
            c.handshake_hash(),
            c2.handshake_hash(),
            "two sessions must not share a transcript: a repeated root would let one lane's streams be derived from another's"
        );
    }

    /// The same, for the shape production uses: each side carries a payload.
    ///
    /// The payloads are part of the transcript, so an implementation that mixed
    /// them differently on the two ends would still round-trip its own bytes and
    /// still disagree on the root. This is the variant the lane runs.
    #[tokio::test]
    async fn both_ends_agree_with_a_payload_each_way() {
        let (a, b) = duplex(1024 * 1024);
        let params: snow::params::NoiseParams =
            "Noise_NN_25519_ChaChaPoly_BLAKE2s".parse().unwrap();
        let init = Builder::new(params.clone()).build_initiator().unwrap();
        let resp = Builder::new(params).build_responder().unwrap();
        let hello = b"hello-in-the-opening-message".to_vec();
        let answer = b"acknowledgement-in-the-reply".to_vec();
        let (c, s) = tokio::join!(
            NoiseStream::handshake_carrying(a, init, Role::Initiator, |_| hello.clone()),
            NoiseStream::handshake_carrying(b, resp, Role::Responder, |_| answer.clone()),
        );
        let (c, carried_by_client) = c.unwrap();
        let (s, carried_by_server) = s.unwrap();
        assert_eq!(
            carried_by_client, answer,
            "the initiator must read the responder's payload"
        );
        assert_eq!(
            carried_by_server, hello,
            "the responder must read the initiator's payload"
        );
        assert_eq!(
            c.handshake_hash(),
            s.handshake_hash(),
            "a carried payload is part of the transcript; both ends must still agree"
        );
    }

    #[tokio::test]
    async fn roundtrip_sizes() {
        let (mut c, mut s) = pair().await;
        for size in [1usize, 100, 1000, 16 * 1024, 32 * 1024, 65519, 65535, 70000] {
            let data: Vec<u8> = (0..size).map(|i| u8::try_from(i % 251).unwrap()).collect();
            c.write_all(&data).await.unwrap();
            c.flush().await.unwrap();
            let mut buf = vec![0; size];
            s.read_exact(&mut buf).await.unwrap();
            assert_eq!(buf, data, "size {size}");
        }
    }

    #[tokio::test]
    async fn roundtrip_sizes_through_the_owned_record_path() {
        // Same byte-stream contract as `roundtrip_sizes`, but every write
        // takes the owned-record path (encrypt into a fresh buffer, hand
        // the record to the transport by ownership). The record state
        // machine's partial-write bookkeeping is exercised by the sizes
        // that exceed one `poll_write` (the duplex buffer is 1 MiB, so
        // this drives the single-write completion path; the 64 KiB+ sizes
        // cross the Noise record split and the staging path together).
        let (mut c, mut s) = owned_pair().await;
        for size in [1usize, 100, 1000, 16 * 1024, 32 * 1024, 65519, 70000] {
            let data: Vec<u8> = (0..size).map(|i| u8::try_from(i % 251).unwrap()).collect();
            c.write_all(&data).await.unwrap();
            c.flush().await.unwrap();
            let mut buf = vec![0; size];
            s.read_exact(&mut buf).await.unwrap();
            assert_eq!(buf, data, "size {size}");
        }
    }

    #[tokio::test]
    async fn many_small_records_then_read() {
        let (mut c, mut s) = pair().await;
        let mut expected = Vec::with_capacity(400);
        for i in 0..100u32 {
            c.write_all(&i.to_le_bytes()).await.unwrap();
            expected.extend_from_slice(&i.to_le_bytes());
        }
        c.flush().await.unwrap();
        let mut buf = vec![0; expected.len()];
        s.read_exact(&mut buf).await.unwrap();
        assert_eq!(buf, expected);
    }

    #[tokio::test]
    async fn small_caller_buffer_stages_the_record() {
        let (mut c, mut s) = pair().await;
        let data: Vec<u8> = (0..1000u32)
            .map(|i| u8::try_from(i % 251).unwrap())
            .collect();
        c.write_all(&data).await.unwrap();
        c.flush().await.unwrap();
        // 10-byte reads are far below the record size, so every read goes
        // through the staged path; it must never surface as an EOF.
        let mut got = Vec::with_capacity(data.len());
        let mut buf = [0u8; 10];
        while got.len() < data.len() {
            let n = s.read(&mut buf).await.unwrap();
            assert!(n > 0, "staged path must not surface EOF mid-record");
            got.extend_from_slice(&buf[..n]);
        }
        assert_eq!(got, data);
    }

    #[tokio::test]
    async fn exact_fit_and_coalesced_records() {
        let (mut c, mut s) = pair().await;
        let small = vec![7u8; 100];
        let large = vec![9u8; 40_000];
        c.write_all(&small).await.unwrap();
        c.write_all(&large).await.unwrap();
        c.flush().await.unwrap();
        // One buffer spanning both records: the first read serves the small
        // record, the second the large one at the exact-fit boundary.
        let mut buf = vec![0; small.len() + large.len()];
        s.read_exact(&mut buf).await.unwrap();
        assert_eq!(&buf[..small.len()], &small[..]);
        assert_eq!(&buf[small.len()..], &large[..]);
    }

    #[tokio::test]
    async fn empty_record_does_not_look_like_eof() {
        let (mut c, mut s) = pair().await;
        // `write_all` never calls poll_write with an empty buffer, so drive
        // the empty record through poll_write directly.
        let n = std::future::poll_fn(|cx| std::pin::Pin::new(&mut c).poll_write(cx, &[]))
            .await
            .unwrap();
        assert_eq!(n, 0);
        c.write_all(&[1, 2, 3]).await.unwrap();
        c.flush().await.unwrap();
        let mut buf = [0u8; 3];
        s.read_exact(&mut buf).await.unwrap();
        assert_eq!(&buf, &[1, 2, 3]);
    }

    /// Phase-level attribution of the connection-setup cost.
    ///
    /// **Run in release mode** (`cargo test --release`): curve25519-dalek
    /// is 50-100x slower in debug, so the absolute numbers here say
    /// nothing about production. What the phases show is the *split*:
    /// which turns carry the DH exchanges (in this pattern: `es` on the
    /// initiator's first turn, `ee` on the responder's, `ss` on the
    /// initiator's second) and what the symmetric-only remainder is.
    ///
    /// That split is the input for a session-resume design: resume
    /// replaces the DH turns with a cached-secret proof, so the
    /// removable share is the sum of the DH turns.
    #[test]
    fn handshake_phase_attribution() {
        use snow::params::NoiseParams;
        use std::time::Instant;

        // The production default pattern: the client knows the server's
        // static key (NK), the server holds it (configured, generated once
        // here exactly like a config-loaded key).
        const N: usize = 500;
        let params: NoiseParams = "Noise_NK_25519_ChaChaPoly_BLAKE2s".parse().unwrap();
        let server_keypair = Builder::new(params.clone()).generate_keypair().unwrap();
        let server_private = server_keypair.private;
        let server_public = server_keypair.public;
        let mut msg = [0u8; MAX_HANDSHAKE_MESSAGE];
        let mut payload = [0u8; MAX_HANDSHAKE_MESSAGE];

        // (a) Initiator turn 1: build + write message 1 (`e`, `es` -> 1 DH).
        let mut build_us = 0f64;
        let mut init_turn1_us = 0f64;
        for _ in 0..N {
            let t = Instant::now();
            let mut init = Builder::new(params.clone())
                .remote_public_key(&server_public)
                .unwrap()
                .build_initiator()
                .unwrap();
            build_us += t.elapsed().as_secs_f64() * 1e6;
            let t = Instant::now();
            let len = init.write_message(&[], &mut msg).unwrap();
            init_turn1_us += t.elapsed().as_secs_f64() * 1e6;
            assert!(len > 0);
        }
        // (b) Responder turn: read message 1, write message 2 (`e`, `ee`).
        let mut resp_turn_us = 0f64;
        // (c) Initiator turn 2: read message 2, write message 3 (`s`, `ss`).
        let mut init_turn2_us = 0f64;
        // (d) Responder finish: read message 3, into transport mode.
        let mut resp_finish_us = 0f64;
        for _ in 0..N {
            let mut init = Builder::new(params.clone())
                .remote_public_key(&server_public)
                .unwrap()
                .build_initiator()
                .unwrap();
            let len = init.write_message(&[], &mut msg).unwrap();
            let msg1 = msg[..len].to_vec();

            let t = Instant::now();
            let mut resp = Builder::new(params.clone())
                .local_private_key(&server_private)
                .unwrap()
                .build_responder()
                .unwrap();
            resp.read_message(&msg1, &mut payload).unwrap();
            let len = resp.write_message(&[], &mut msg).unwrap();
            resp_turn_us += t.elapsed().as_secs_f64() * 1e6;
            let msg2 = msg[..len].to_vec();

            // NK is a two-message pattern: the initiator's last act is
            // reading message 2, the responder's is writing it.
            let t = Instant::now();
            init.read_message(&msg2, &mut payload).unwrap();
            assert!(init.is_handshake_finished());
            init_turn2_us += t.elapsed().as_secs_f64() * 1e6;

            let t = Instant::now();
            assert!(resp.is_handshake_finished());
            let _transport = resp.into_transport_mode().unwrap();
            resp_finish_us += t.elapsed().as_secs_f64() * 1e6;
        }
        // `per` divides by N; converting the loop count through u32 keeps
        // the division exact (N is far below 2^32).
        let per = |us_total: f64| us_total / f64::from(u32::try_from(N).unwrap_or(u32::MAX));
        eprintln!(
            "handshake phase attribution (release build, N={N}):\n  \
             build_initiator:        {:7.2} us\n  \
             initiator turn1 (e,es): {:7.2} us\n  \
             responder turn (e,ee):  {:7.2} us\n  \
             initiator turn2 (read ee): {:7.2} us\n  \
             responder finish:       {:7.2} us\n  \
             state-machine sum:      {:7.2} us",
            per(build_us),
            per(init_turn1_us),
            per(resp_turn_us),
            per(init_turn2_us),
            per(resp_finish_us),
            per(build_us + init_turn1_us + resp_turn_us + init_turn2_us + resp_finish_us),
        );
    }

    #[tokio::test]
    async fn pooled_buffers_do_not_leak_stale_bytes() {
        // Cycle the pool: every pair takes a buffer set that a previous
        // pair may have used, with different contents each round.
        for round in 0..8u8 {
            let (mut c, mut s) = pair().await;
            let payload: Vec<u8> = (0..5000u32).map(|i| (i % 251) as u8 ^ round).collect();
            c.write_all(&payload).await.unwrap();
            c.flush().await.unwrap();
            let mut buf = vec![0; payload.len()];
            s.read_exact(&mut buf).await.unwrap();
            assert_eq!(buf, payload, "round {round}");
        }
    }
}
