//! A stream's own key, derived from the lane's handshake instead of a second
//! handshake.
//!
//! A visitor's channel used to pay a full Noise KK before its first byte: two
//! round trips and three Diffie-Hellman operations, measured at **1 771 µs**
//! against an open of 1 779 — the whole of what a channel costs. The lane
//! already ran one handshake, and both ends hold its secret output, so a stream
//! can derive its own key from [`LaneRoot`] and start sending at once.
//!
//! Three properties are load-bearing and each has a test:
//!
//! - **A key belongs to one stream, one direction.** The derivation mixes the
//!   stream id and the direction, so two streams' keys differ even though they
//!   share a root, and the two directions of one stream differ too.
//! - **A transmission gets a nonce, once.** The nonce is the 64-bit salt the
//!   packet header carries (see `wire::SALT`), fresh for every transmission —
//!   including a retransmission, which re-uses the packet **number** of the
//!   record it re-sends so the receiver's cumulative frontier can pass the
//!   hole, but takes a new salt. The number names the data; the salt names the
//!   transmission. A nonce is therefore never reused under the key, and a
//!   number may be.
//! - **The header is the associated data.** A packet's stream id, number and
//!   length are authenticated but not encrypted, so a packet cannot be moved to
//!   another stream, replayed under another number, or truncated.
//!
//! What this trades away is stated where the design is: forward secrecy moves
//! from per stream to per lane. What it must **not** trade away is the secret
//! itself — see [`LaneRoot`] for why the transcript hash alone is not a root.
//!
//! ## The AEAD is AES-256-GCM, and the choice is measured
//!
//! The first implementation used `ChaCha20-Poly1305` through the `RustCrypto`
//! crate, at **2 805 ns** a 1 400-byte packet seal (and 1 946 to open) on the
//! host this repository is measured on; `tests/primitives_test.rs` prices all
//! three candidates side by side. `ring`'s `AES-256-GCM` runs the same packet in
//! **671 ns** (667 to open), through AES-NI, and its hardware backend is picked
//! at run time — a host without the instructions still works. Sealing costs
//! throughput because it runs once per packet, so the cheapest call that still
//! authenticates a packet is the one that makes the lane-root design affordable.

use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};

/// The tag every sealed packet carries.
pub(super) const TAG: usize = 16;

/// What one finished handshake contributes to a lane's root.
///
/// The two directional secret keys Noise splits out of the handshake, and the
/// handshake hash that binds them to this transcript. Carried as one value so a
/// caller cannot install one without the other: a root made of a transcript
/// alone is public, and a root made of a secret alone is not bound to the
/// handshake it belongs to.
pub(super) type Secret = ([[u8; 32]; 2], [u8; 32]);

/// The label the derivation is bound to.
///
/// A version byte because the root is a long-lived value: changing what is
/// derived from it must not silently decrypt a newer stream's traffic as an
/// older one's.
const LABEL: &[u8] = b"molehill mhd stream v1";

/// Which way a stream's bytes are going.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Direction {
    /// From the side that dialed the connection to the side that accepted it.
    ToServer,
    /// From the accepting side to the dialing side.
    ToClient,
}

impl Direction {
    fn bit(self) -> u8 {
        match self {
            Self::ToServer => 0,
            Self::ToClient => 1,
        }
    }
}

/// One direction of one stream.
pub(super) struct StreamCipher {
    aead: LessSafeKey,
}

impl std::fmt::Debug for StreamCipher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never the key: a debug print of a cipher is a key leak waiting for a
        // log line.
        f.write_str("StreamCipher(..)")
    }
}

impl StreamCipher {
    /// Derive the key for one direction of one stream.
    ///
    /// `root` is the lane's root — the secret half of its handshake, salted
    /// with its transcript (see [`LaneRoot`]). `info` mixes the label, the
    /// direction and the stream id, so the derivation is injective over
    /// `(stream, direction)` for a given root.
    pub(super) fn derive(root: &[u8; 32], direction: Direction, stream: u32) -> Option<Self> {
        let mut info = Vec::with_capacity(LABEL.len() + 5);
        info.extend_from_slice(LABEL);
        info.push(direction.bit());
        info.extend_from_slice(&stream.to_be_bytes());

        let hk = hkdf::Hkdf::<sha2::Sha256>::new(Some(root), &[]);
        let mut key = [0u8; 32];
        // The only error `expand` reports is an output length beyond 255 hashes,
        // and 32 bytes is one block — but a refused derivation must not become a
        // panic in a data path, and a fallback key would be worse than no key.
        if hk.expand(&info, &mut key).is_err() {
            return None;
        }
        let aead = UnboundKey::new(&AES_256_GCM, &key)
            .ok()
            .map(LessSafeKey::new);
        // Best-effort only: a plain `fill` of a buffer that is about to go out
        // of scope is a dead store the optimiser may drop, and the cipher keeps
        // its own expanded schedule, which nothing here can wipe. It is the
        // documented limit of this wipe, not a guarantee.
        key.fill(0);
        aead.map(|aead| Self { aead })
    }

    /// The nonce one transmission uses: the salt its header carries.
    ///
    /// A real nonce rather than a counter this end keeps, because the counter
    /// *is* the packet number — which the carrier already guarantees is unique
    /// per connection and never reused for a retransmission. A local counter
    /// would have to stay in step with what the peer sees, and the first
    /// reordering bug would desynchronise it.
    fn nonce(salt: u64) -> Nonce {
        let mut nonce = [0u8; 12];
        nonce[4..].copy_from_slice(&salt.to_be_bytes());
        Nonce::assume_unique_for_key(nonce)
    }

    /// Seal `plain` in place, answering the tag the caller appends.
    ///
    /// `ad` is the packet header, authenticated but not encrypted. The caller
    /// owns the layout — this writes nothing outside `plain` — which is what
    /// keeps the whole path `unsafe`-free.
    pub(super) fn seal(&self, salt: u64, ad: &[u8], plain: &mut [u8]) -> Option<[u8; TAG]> {
        let tag = self
            .aead
            .seal_in_place_separate_tag(Self::nonce(salt), Aad::from(ad), plain)
            .ok()?;
        let mut out = [0u8; TAG];
        out.copy_from_slice(tag.as_ref());
        Some(out)
    }

    /// Open `cipher` against `tag` into `out`, answering its plaintext length.
    ///
    /// The tag is a slice of its own on this end — the header carries it, not
    /// the payload — and the backend wants it appended, so the two are joined
    /// in `out`. The caller keeps `out` across packets: the plaintext is copied
    /// once into a reusable buffer instead of allocating one per received
    /// datagram on the sealed data path.
    pub(super) fn open_into(
        &self,
        salt: u64,
        ad: &[u8],
        cipher: &[u8],
        tag: &[u8],
        out: &mut Vec<u8>,
    ) -> Option<usize> {
        if tag.len() != TAG {
            return None;
        }
        out.clear();
        out.reserve(cipher.len() + TAG);
        out.extend_from_slice(cipher);
        out.extend_from_slice(tag);
        let len = self
            .aead
            .open_in_place(Self::nonce(salt), Aad::from(ad), out)
            .ok()?
            .len();
        out.truncate(len);
        Some(len)
    }

    /// Open a payload **in place**: in `body`, the ciphertext is overwritten by
    /// its plaintext, with the tag as the trailing `TAG` bytes.
    ///
    /// The receive pipeline calls this on the lane's own receive buffer, so the
    /// open costs no copy and no connection state (see `conn::OpenJob`). Answers
    /// whether the tag verified; a false answer leaves the buffer unspecified and
    /// the caller never reads it as plaintext.
    pub(super) fn open_in_place(&self, salt: u64, ad: &[u8], body: &mut [u8]) -> bool {
        self.aead
            .open_in_place(Self::nonce(salt), Aad::from(ad), body)
            .is_ok()
    }

    /// Open `cipher` into a fresh buffer. Tests only; the data path passes a
    /// reusable buffer to [`Self::open_into`].
    #[cfg(test)]
    pub(super) fn open(&self, salt: u64, ad: &[u8], cipher: &[u8], tag: &[u8]) -> Option<Vec<u8>> {
        let mut out = Vec::new();
        self.open_into(salt, ad, cipher, tag, &mut out)?;
        Some(out)
    }
}

/// The lane's secret root: what every stream's key is derived from.
///
/// Two inputs, and neither alone is enough:
///
/// - the **raw split** is the Noise handshake's secret output — the material a
///   passive observer cannot compute, and the thing that has to protect every
///   stream now that they share one handshake;
/// - the **handshake hash** is the transcript's digest, which binds each
///   derived key to *this* handshake.
///
/// The distinction is the reason this type exists. An earlier design used the
/// transcript hash as the root on its own, and that hash is a function of the
/// messages both ends exchanged: a party who watched the handshake — or who
/// holds either static key and can replay the exchange — recomputes it. A key
/// schedule built on it moves forward secrecy from per-stream to per-lane and
/// then gives it away, which is worse than the per-stream handshake it replaced
/// because at least that one was secret.
pub(super) struct LaneRoot {
    root: [u8; 32],
}

impl std::fmt::Debug for LaneRoot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never the key: a debug print of a root is a key leak waiting for a
        // log line.
        f.write_str("LaneRoot(..)")
    }
}

impl Drop for LaneRoot {
    fn drop(&mut self) {
        self.root.fill(0);
    }
}

impl LaneRoot {
    /// The label the root derivation is bound to.
    ///
    /// A version byte because the root outlives any one stream: changing what
    /// is derived from it must not silently decrypt a newer stream as an older
    /// one.
    const LABEL: &'static [u8] = b"molehill mhd lane root v1";

    /// Build the root from one finished handshake, or `None` if it refuses.
    ///
    /// `split` is the handshake's two directional secret keys (snow's
    /// `dangerously_get_raw_split`, which is exactly the material
    /// `into_transport_mode` installs) and `transcript` is its handshake hash.
    /// `None` means "do not derive": the caller must fall back to the
    /// per-stream handshake rather than seal under a root nobody computed.
    pub(super) fn from_handshake(split: &[[u8; 32]; 2], transcript: &[u8; 32]) -> Option<Self> {
        let mut ikm = [0u8; 64];
        ikm[..32].copy_from_slice(&split[0]);
        ikm[32..].copy_from_slice(&split[1]);
        // The transcript is the HKDF *salt*, not the input key material: it is
        // public, and HKDF binds it without ever becoming derivable from it.
        let hk = hkdf::Hkdf::<sha2::Sha256>::new(Some(transcript), &ikm);
        let mut root = [0u8; 32];
        let result = hk.expand(Self::LABEL, &mut root);
        ikm.fill(0);
        if result.is_err() {
            root.fill(0);
            return None;
        }
        Some(Self { root })
    }

    /// One direction of one stream, sealed under this lane's root.
    pub(super) fn stream(&self, direction: Direction, stream: u32) -> Option<StreamCipher> {
        StreamCipher::derive(&self.root, direction, stream)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root(seed: u8) -> [u8; 32] {
        [seed; 32]
    }

    /// One round trip, and the tag is what a wrong anything fails on.
    #[test]
    fn a_packet_sealed_by_one_end_opens_on_the_other() {
        let Some(send) = StreamCipher::derive(&root(1), Direction::ToServer, 7) else {
            unreachable!("a 32-byte derivation cannot fail")
        };
        let Some(recv) = StreamCipher::derive(&root(1), Direction::ToServer, 7) else {
            unreachable!("a 32-byte derivation cannot fail")
        };
        let ad = b"header";
        let mut buf = *b"the quick brown fox";
        let Some(tag) = send.seal(42, ad, &mut buf) else {
            unreachable!("sealing into a sized buffer cannot fail")
        };
        assert_eq!(
            recv.open(42, ad, &buf, &tag).as_deref(),
            Some(&b"the quick brown fox"[..]),
            "own tag opens and the plaintext comes back"
        );
    }

    /// The receive path keeps one plaintext buffer per connection: after the
    /// first open, another packet of the same size must reuse it instead of
    /// asking the allocator again.
    #[test]
    fn opening_into_a_reused_buffer_keeps_its_capacity() {
        let Some(send) = StreamCipher::derive(&root(1), Direction::ToServer, 7) else {
            unreachable!("a 32-byte derivation cannot fail")
        };
        let Some(recv) = StreamCipher::derive(&root(1), Direction::ToServer, 7) else {
            unreachable!("a 32-byte derivation cannot fail")
        };
        let ad = b"header";
        let mut plain = Vec::new();
        let mut first = *b"the quick brown fox";
        let Some(tag) = send.seal(42, ad, &mut first) else {
            unreachable!("sealing into a sized buffer cannot fail")
        };
        assert!(
            recv.open_into(42, ad, &first, &tag, &mut plain).is_some(),
            "the first packet opens"
        );
        let capacity = plain.capacity();
        let mut second = *b"the quick brown cat";
        let Some(tag) = send.seal(43, ad, &mut second) else {
            unreachable!("sealing into a sized buffer cannot fail")
        };
        assert!(
            recv.open_into(43, ad, &second, &tag, &mut plain).is_some(),
            "the second packet opens"
        );
        assert_eq!(plain.as_slice(), b"the quick brown cat");
        assert_eq!(
            plain.capacity(),
            capacity,
            "the second packet reused the buffer"
        );
    }

    /// Two streams of one lane do not share a key, in either direction.
    #[test]
    fn every_stream_and_direction_has_its_own_key() {
        let root = root(2);
        let cases = [
            (Direction::ToServer, 1),
            (Direction::ToServer, 3),
            (Direction::ToClient, 1),
            (Direction::ToClient, 3),
        ];
        for (index, (direction, stream)) in cases.iter().enumerate() {
            let Some(send) = StreamCipher::derive(&root, *direction, *stream) else {
                unreachable!("a 32-byte derivation cannot fail")
            };
            // The sealed bytes, kept: `open` takes ciphertext, and re-sealing to
            // make a fresh one would test a different packet.
            let mut sealed = *b"payload";
            let Some(tag) = send.seal(1, b"h", &mut sealed) else {
                unreachable!("sealing into a sized buffer cannot fail")
            };
            for (other, (d, s)) in cases.iter().enumerate() {
                let Some(recv) = StreamCipher::derive(&root, *d, *s) else {
                    unreachable!("a 32-byte derivation cannot fail")
                };
                let opened = recv.open(1, b"h", &sealed, &tag);
                assert_eq!(
                    opened.is_some(),
                    index == other,
                    "{direction:?}/{stream} must not open {d:?}/{s}'s packet"
                );
                if let Some(plain) = opened {
                    assert_eq!(plain.as_slice(), b"payload", "the plaintext must come back");
                }
            }
        }
    }

    /// A different lane root is a different key, even for the same stream.
    #[test]
    fn two_lanes_never_share_a_stream_key() {
        let Some(a) = StreamCipher::derive(&root(3), Direction::ToServer, 5) else {
            unreachable!("a 32-byte derivation cannot fail")
        };
        let Some(b) = StreamCipher::derive(&root(4), Direction::ToServer, 5) else {
            unreachable!("a 32-byte derivation cannot fail")
        };
        let mut buf = *b"payload";
        let Some(tag) = a.seal(1, b"h", &mut buf) else {
            unreachable!("sealing into a sized buffer cannot fail")
        };
        assert!(b.open(1, b"h", b"payload", &tag).is_none());
    }

    /// The header is authenticated: the same bytes under another number, or
    /// under another stream's header, do not open.
    #[test]
    fn the_header_is_authenticated() {
        let Some(send) = StreamCipher::derive(&root(5), Direction::ToServer, 9) else {
            unreachable!("a 32-byte derivation cannot fail")
        };
        let Some(recv) = StreamCipher::derive(&root(5), Direction::ToServer, 9) else {
            unreachable!("a 32-byte derivation cannot fail")
        };
        let mut buf = *b"payload";
        let Some(tag) = send.seal(10, b"stream=9 len=7", &mut buf) else {
            unreachable!("sealing into a sized buffer cannot fail")
        };
        assert!(
            recv.open(11, b"stream=9 len=7", b"payload", &tag).is_none(),
            "another packet number must not open"
        );
        assert!(
            recv.open(10, b"stream=11 len=7", b"payload", &tag)
                .is_none(),
            "another header must not open"
        );
    }

    /// A flipped bit anywhere in the ciphertext, or in the tag, does not open.
    #[test]
    fn tampering_is_refused() {
        let Some(send) = StreamCipher::derive(&root(6), Direction::ToClient, 1) else {
            unreachable!("a 32-byte derivation cannot fail")
        };
        let Some(recv) = StreamCipher::derive(&root(6), Direction::ToClient, 1) else {
            unreachable!("a 32-byte derivation cannot fail")
        };
        let plain = *b"payload";
        let mut sealed = plain;
        let Some(tag) = send.seal(1, b"h", &mut sealed) else {
            unreachable!("sealing into a sized buffer cannot fail")
        };
        for byte in 0..plain.len() {
            let mut tampered = sealed;
            tampered[byte] ^= 0x01;
            assert!(recv.open(1, b"h", &tampered, &tag).is_none(), "byte {byte}");
        }
        for byte in 0..TAG {
            let mut bad = tag;
            bad[byte] ^= 0x01;
            assert!(
                recv.open(1, b"h", &sealed, &bad).is_none(),
                "tag byte {byte}"
            );
        }
    }

    /// A truncated tag is refused rather than read past.
    #[test]
    fn a_short_tag_is_refused() {
        let Some(send) = StreamCipher::derive(&root(7), Direction::ToServer, 1) else {
            unreachable!("a 32-byte derivation cannot fail")
        };
        let Some(recv) = StreamCipher::derive(&root(7), Direction::ToServer, 1) else {
            unreachable!("a 32-byte derivation cannot fail")
        };
        let mut buf = *b"payload";
        let Some(tag) = send.seal(1, b"h", &mut buf) else {
            unreachable!("sealing into a sized buffer cannot fail")
        };
        let short = &tag[..TAG - 1];
        assert!(recv.open(1, b"h", &buf, short).is_none());
    }

    /// Both halves of the handshake reach the root, and neither replaces it.
    ///
    /// The regression this pins: a root derived from the transcript alone — the
    /// public digest of the messages — would still be "identical on both ends"
    /// and would still pass every agreement test above, while giving the key
    /// schedule away. Changing the secret while holding the transcript fixed
    /// must change every stream key, and so must changing the transcript while
    /// holding the secret fixed.
    #[test]
    fn the_root_mixes_the_secret_and_the_transcript() {
        let split = [[1u8; 32], [2u8; 32]];
        let transcript = [3u8; 32];
        let Some(base) = LaneRoot::from_handshake(&split, &transcript) else {
            unreachable!("a 32-byte derivation cannot fail")
        };
        let Some(other_secret) = LaneRoot::from_handshake(&[[9u8; 32], [2u8; 32]], &transcript)
        else {
            unreachable!("a 32-byte derivation cannot fail")
        };
        let Some(other_transcript) = LaneRoot::from_handshake(&split, &[4u8; 32]) else {
            unreachable!("a 32-byte derivation cannot fail")
        };
        let Some(send) = base.stream(Direction::ToServer, 1) else {
            unreachable!("a 32-byte derivation cannot fail")
        };
        let mut sealed = *b"payload";
        let Some(tag) = send.seal(1, b"h", &mut sealed) else {
            unreachable!("sealing into a sized buffer cannot fail")
        };
        for (what, other) in [
            ("another handshake's secret", &other_secret),
            ("another transcript", &other_transcript),
        ] {
            let Some(recv) = other.stream(Direction::ToServer, 1) else {
                unreachable!("a 32-byte derivation cannot fail")
            };
            assert!(
                recv.open(1, b"h", &sealed, &tag).is_none(),
                "{what} must not open this lane's stream packet"
            );
        }
        // And the root still does the job it was built for: the same lane's
        // other direction and other stream are different keys.
        let Some(same) = base.stream(Direction::ToServer, 1) else {
            unreachable!("a 32-byte derivation cannot fail")
        };
        assert!(same.open(1, b"h", &sealed, &tag).is_some(), "own tag opens");
        let Some(back) = base.stream(Direction::ToClient, 1) else {
            unreachable!("a 32-byte derivation cannot fail")
        };
        assert!(
            back.open(1, b"h", &sealed, &tag).is_none(),
            "the other direction is another key"
        );
        let Some(next) = base.stream(Direction::ToServer, 3) else {
            unreachable!("a 32-byte derivation cannot fail")
        };
        assert!(
            next.open(1, b"h", &sealed, &tag).is_none(),
            "the next stream is another key"
        );
    }
}
