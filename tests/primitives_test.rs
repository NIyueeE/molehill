//! What the data path's primitives cost on this host: a table, not an assertion.
//!
//! Every "is this copy worth removing" question in the carrier's budget comes
//! back to four numbers — a copy, an allocation, a `Bytes` handoff and the
//! record layer's AEAD — and they move with the host, the allocator and the
//! record size. This target prices them, in the same shape the engine uses them
//! (1400-byte datagrams, 32 KiB records), so the answer is measured here rather
//! than quoted from a blog.
//!
//! It asserts nothing: the numbers are context, and the model's
//! `cpu_s_per_gbit` is what a claim about the product is made with
//! (AGENTS.md §10). Run it with `just primitives`, which builds release:
//! an unoptimised copy says nothing about the optimised one.
//!
//! Both AEADs are `ring`'s, and they are the two the session actually runs:
//! ChaCha20-Poly1305 is the handshake's (which `snow` resolves to ring through
//! its `ring-accelerated` feature, and which is what the profile shows as
//! `chacha20_poly1305_seal_avx2`), and AES-256-GCM is the record layer's. A
//! stand-in crate with the same name would price a different implementation.

#![expect(
    clippy::expect_used,
    reason = "the table builds its own buffers and keys; a failure to build one \
              is a bug in the table, not an input it has to handle"
)]

use std::hint::black_box;
use std::time::{Duration, Instant};

use ring::aead::{Aad, BoundKey, CHACHA20_POLY1305, LessSafeKey, Nonce, UnboundKey};

/// The carrier's MTU-sized payload.
const DATAGRAM: usize = 1400;

/// The run the lane fills before posting it: its packets are sealed at moving
/// offsets inside this buffer, which is the shape the last rows price.
const RUN: usize = 64 * 1024;

/// The record size the carrier's noise layer writes in practice.
const RECORD: usize = 32 * 1024;

/// The record layer seals every record under a fresh nonce; this table uses one
/// fixed value, because it prices the cipher and not the counter.
const NONCE: [u8; 12] = [0u8; 12];

/// A nonce sequence that always answers the same nonce: `SealingKey` owns its
/// sequence, and the cost table prices the cipher rather than the counter.
struct ConstantNonce(u64);

impl ring::aead::NonceSequence for ConstantNonce {
    fn advance(&mut self) -> Result<Nonce, ring::error::Unspecified> {
        self.0 = self.0.wrapping_add(1);
        Ok(Nonce::assume_unique_for_key(NONCE))
    }
}

/// How long each case runs. Long enough that a scheduling hiccup is a fraction
/// of a percent; short enough that the whole table is a coffee break.
const BUDGET: Duration = Duration::from_millis(250);

/// Run `body` for `BUDGET` and answer nanoseconds per call.
fn bench<F: FnMut()>(name: &str, mut body: F) -> f64 {
    for _ in 0..1_000 {
        body();
    }
    let mut calls = 0u64;
    let start = Instant::now();
    while start.elapsed() < BUDGET {
        for _ in 0..100 {
            body();
        }
        calls += 100;
    }
    #[expect(
        clippy::cast_precision_loss,
        reason = "a call count is far below 2^52, where an integer stops being \
                  exact in an f64"
    )]
    let ns = start.elapsed().as_secs_f64() * 1e9 / calls as f64;
    println!("{name:<44} {ns:>10.1} ns/call");
    ns
}

/// The same, reported per KiB as well, so a copy can be compared with a copy.
fn bench_per_kib<F: FnMut()>(name: &str, bytes: usize, body: F) -> f64 {
    let ns = bench(name, body);
    #[expect(
        clippy::cast_precision_loss,
        reason = "a buffer length is far below 2^52, where an integer stops \
                  being exact in an f64"
    )]
    let per_kib = ns / (bytes as f64 / 1024.0);
    println!("{:<44} {:>10.2} ns/KiB", "", per_kib);
    ns
}

/// The carrier's sealing call, priced on the implementation `mhd` uses today.
///
/// Different crate, same shape as the `ring` rows above: in place, detached
/// tag, no allocation on the call — which is what makes the rows comparable
/// rather than two different benchmarks. The carrier's sealing switch
/// (`MOLEHILL_MHD_SEAL`) is off by default, so this is the number that decides
/// whether it can be turned on: §4.70 measured 6.2 µs per 1 387-byte packet on
/// this path, which is an order of magnitude above a hardware `ChaCha20`.
#[cfg(feature = "mhd")]
fn bench_carrier_aead() {
    use chacha20poly1305::aead::{AeadInOut, KeyInit};
    use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};

    println!("== the carrier's own AEAD (chacha20poly1305, as `mhd` seals) ==");
    let key = ChaCha20Poly1305::new(&Key::from([7u8; 32]));
    let nonce = Nonce::from(NONCE);
    let ad = [0x33u8; 64];
    let mut plain = vec![0u8; DATAGRAM];
    let mut tag = [0u8; 16];
    bench_per_kib("seal 1400 in place (detached)", DATAGRAM, || {
        let written = key
            .encrypt_inout_detached(&nonce, &ad, plain.as_mut_slice().into())
            .expect("a key and a buffer this call owns");
        tag.copy_from_slice(&written);
        black_box(&tag);
    });
    let mut sealed = vec![0u8; DATAGRAM];
    let sealed_tag = key
        .encrypt_inout_detached(&nonce, &ad, sealed.as_mut_slice().into())
        .expect("a key and a buffer this call owns");
    bench_per_kib("open 1400 in place (detached)", DATAGRAM, || {
        black_box(
            key.decrypt_inout_detached(&nonce, &ad, sealed.as_mut_slice().into(), &sealed_tag)
                .is_ok(),
        );
    });
}

#[test]
#[ignore = "a cost table, not an assertion; run it with `just primitives`"]
#[expect(
    clippy::too_many_lines,
    reason = "one cost table reads as one function; splitting it would hide the \
              order the numbers are meant to be read in"
)]
fn primitives() {
    let source = [0x5au8; DATAGRAM];
    let mut hot = [0u8; DATAGRAM];

    println!("== copies ==");
    bench_per_kib("copy 1400, hot (both sides in L1)", DATAGRAM, || {
        hot.copy_from_slice(&source);
        black_box(&hot);
    });

    // The destination rotates through 64 MiB, so every copy lands on lines the
    // previous pass evicted — what a send buffer larger than the cache does.
    let mut ring = vec![0u8; 64 << 20];
    let mut at = 0usize;
    bench_per_kib(
        "copy 1400, destination cold (64 MiB ring)",
        DATAGRAM,
        || {
            if at + DATAGRAM > ring.len() {
                at = 0;
            }
            ring[at..at + DATAGRAM].copy_from_slice(&source);
            at += DATAGRAM;
            black_box(&ring[at - DATAGRAM]);
        },
    );

    println!("== allocation shapes ==");
    bench_per_kib("Vec::new + extend 1400", DATAGRAM, || {
        let mut piece = Vec::new();
        piece.extend_from_slice(&source);
        black_box(&piece);
    });
    bench_per_kib("vec![0; 1400]", DATAGRAM, || {
        let piece = vec![0u8; DATAGRAM];
        black_box(&piece);
    });

    println!("== the bytes crate ==");
    let shared = bytes::Bytes::from(vec![0x11u8; RECORD]);
    let _ = bytes::Bytes::clone(&shared);
    bench("Bytes::clone (refcount)", || {
        let handle = shared.clone();
        black_box(&handle);
    });
    bench("Bytes::slice (refcount + range)", || {
        let handle = shared.slice(0..DATAGRAM);
        black_box(&handle);
    });
    // Splitting a pooled region is the receive side's handoff. The refill that
    // follows an exhausted pool is the kernel's next `recvmsg`, which the
    // product pays either way, so it is outside the timed region.
    {
        let mut total = Duration::ZERO;
        let mut calls = 0u64;
        for _ in 0..4 {
            let mut pool = bytes::BytesMut::zeroed(8 << 20);
            let start = Instant::now();
            while pool.len() >= DATAGRAM {
                let handle = pool.split_to(DATAGRAM).freeze();
                black_box(&handle);
                calls += 1;
            }
            total += start.elapsed();
        }
        #[expect(
            clippy::cast_precision_loss,
            reason = "a call count is far below 2^52, where an integer stops \
                      being exact in an f64"
        )]
        let ns = total.as_secs_f64() * 1e9 / calls as f64;
        println!(
            "{:<44} {ns:>10.1} ns/call",
            "BytesMut::split_to(1400).freeze()"
        );
    }

    println!("== the record layer's AEAD (ring, as snow uses it) ==");
    let key =
        LessSafeKey::new(UnboundKey::new(&CHACHA20_POLY1305, &[7u8; 32]).expect("a 32-byte key"));
    // `seal_in_place_append_tag` appends the tag, so the buffer is a `Vec` that
    // is truncated back to its plaintext length between calls.
    let mut record = vec![0u8; DATAGRAM];
    bench_per_kib("seal 1400 in place", DATAGRAM, || {
        key.seal_in_place_append_tag(
            Nonce::assume_unique_for_key(NONCE),
            Aad::empty(),
            &mut record,
        )
        .expect("a buffer with room for the tag");
        black_box(&record);
        record.truncate(DATAGRAM);
    });
    let mut sealed = record.clone();
    key.seal_in_place_append_tag(
        Nonce::assume_unique_for_key(NONCE),
        Aad::empty(),
        &mut sealed,
    )
    .expect("a buffer with room for the tag");
    let mut opened = vec![0u8; sealed.len()];
    bench_per_kib("open 1400 in place", DATAGRAM, || {
        opened.copy_from_slice(&sealed);
        key.open_in_place(
            Nonce::assume_unique_for_key(NONCE),
            Aad::empty(),
            &mut opened,
        )
        .expect("a tag this key wrote");
        black_box(&opened);
    });
    let mut big = vec![0u8; RECORD];
    bench_per_kib("seal 32 KiB in place", RECORD, || {
        key.seal_in_place_append_tag(Nonce::assume_unique_for_key(NONCE), Aad::empty(), &mut big)
            .expect("a buffer with room for the tag");
        black_box(&big);
        big.truncate(RECORD);
    });

    // AES-GCM on the same core: the alternative for a sealing path that has to
    // run per packet. This host reports `aes` and `pclmulqdq`, so the hardware
    // backend is what runs.
    println!("== the same host, AES-256-GCM (ring) ==");
    let aes = LessSafeKey::new(
        UnboundKey::new(&ring::aead::AES_256_GCM, &[9u8; 32]).expect("a 32-byte key"),
    );
    let mut block = vec![0u8; DATAGRAM];
    bench_per_kib("seal 1400 in place (AES-256-GCM)", DATAGRAM, || {
        aes.seal_in_place_append_tag(
            Nonce::assume_unique_for_key(NONCE),
            Aad::empty(),
            &mut block,
        )
        .expect("a buffer with room for the tag");
        black_box(&block);
        block.truncate(DATAGRAM);
    });
    let mut sealed_aes = block.clone();
    aes.seal_in_place_append_tag(
        Nonce::assume_unique_for_key(NONCE),
        Aad::empty(),
        &mut sealed_aes,
    )
    .expect("a buffer with room for the tag");
    let mut opened_aes = vec![0u8; sealed_aes.len()];
    bench_per_kib("open 1400 in place (AES-256-GCM)", DATAGRAM, || {
        opened_aes.copy_from_slice(&sealed_aes);
        aes.open_in_place(
            Nonce::assume_unique_for_key(NONCE),
            Aad::empty(),
            &mut opened_aes,
        )
        .expect("a tag this key wrote");
        black_box(&opened_aes);
    });
    // The record layer's own size, which is where a per-byte difference in the
    // cipher becomes the difference between two throughputs. Same shape as the
    // ChaCha rows above, so the two are comparable.
    let mut block_big = vec![0u8; RECORD];
    bench_per_kib("seal 32 KiB in place (AES-256-GCM)", RECORD, || {
        aes.seal_in_place_append_tag(
            Nonce::assume_unique_for_key(NONCE),
            Aad::empty(),
            &mut block_big,
        )
        .expect("a buffer with room for the tag");
        black_box(&block_big);
        block_big.truncate(RECORD);
    });
    let mut sealed_big = block_big.clone();
    aes.seal_in_place_append_tag(
        Nonce::assume_unique_for_key(NONCE),
        Aad::empty(),
        &mut sealed_big,
    )
    .expect("a buffer with room for the tag");
    // `LessSafeKey` re-derives what the fast keys precompute -- the AES key
    // schedule and the GHASH key -- on every call. At a record's size that is
    // amortised; at a datagram's it is not, which is the lane cipher's shape.
    println!("== the same host, AES-256-GCM with a precomputed schedule ==");
    // `SealingKey` owns the nonce sequence, which is the price of the
    // precomputed schedule: [`ConstantNonce`] answers one constant value,
    // because the table prices the cipher and not the counter.
    let mut sealing = ring::aead::SealingKey::new(
        UnboundKey::new(&ring::aead::AES_256_GCM, &[9u8; 32]).expect("a 32-byte key"),
        ConstantNonce(0),
    );
    let mut small = vec![0u8; DATAGRAM];
    bench_per_kib("seal 1400 in place (SealingKey)", DATAGRAM, || {
        let tag = sealing
            .seal_in_place_separate_tag(Aad::empty(), &mut small)
            .expect("a buffer the tag is returned from");
        black_box(&tag);
        black_box(&small);
    });
    let mut big_fast = vec![0u8; RECORD];
    bench_per_kib("seal 32 KiB in place (SealingKey)", RECORD, || {
        let tag = sealing
            .seal_in_place_separate_tag(Aad::empty(), &mut big_fast)
            .expect("a buffer the tag is returned from");
        black_box(&tag);
        black_box(&big_fast);
    });
    let mut opened_big = vec![0u8; sealed_big.len()];
    bench_per_kib("open 32 KiB in place (AES-256-GCM)", RECORD, || {
        opened_big.copy_from_slice(&sealed_big);
        aes.open_in_place(
            Nonce::assume_unique_for_key(NONCE),
            Aad::empty(),
            &mut opened_big,
        )
        .expect("a tag this key wrote");
        black_box(&opened_big);
    });

    // The lane does not seal a buffer of its own: it seals each packet **inside
    // the run it is building**, so a 1 400-byte region at a moving offset in a
    // 64 KiB buffer. These rows price that shape, and the copy that would
    // replace it if the cold region is what costs (HANDOFF-archive.md §4.523, §4.530).
    println!("== the same call, in the buffer the lane seals in ==");
    let mut run = vec![0u8; RUN];
    bench_per_kib("seal 1400 at a fixed offset in 64 KiB", DATAGRAM, || {
        let tag = aes
            .seal_in_place_separate_tag(
                Nonce::assume_unique_for_key(NONCE),
                Aad::empty(),
                &mut run[..DATAGRAM],
            )
            .expect("a buffer the tag is returned from");
        black_box(&tag);
        black_box(&run[..DATAGRAM]);
    });
    let mut at = 0usize;
    bench_per_kib("seal 1400 at a rotating offset in 64 KiB", DATAGRAM, || {
        // Every call lands on a region the previous one evicted, which is what
        // filling a run does to the buffer's cache lines.
        at = (at + DATAGRAM) % (RUN - DATAGRAM);
        let tag = aes
            .seal_in_place_separate_tag(
                Nonce::assume_unique_for_key(NONCE),
                Aad::empty(),
                &mut run[at..at + DATAGRAM],
            )
            .expect("a buffer the tag is returned from");
        black_box(&tag);
        black_box(&run[at..at + DATAGRAM]);
    });
    let mut scratch = vec![0u8; DATAGRAM];
    let mut at_copy = 0usize;
    bench_per_kib(
        "seal 1400 hot, then copy into 64 KiB (rotating)",
        DATAGRAM,
        || {
            let tag = aes
                .seal_in_place_separate_tag(
                    Nonce::assume_unique_for_key(NONCE),
                    Aad::empty(),
                    &mut scratch,
                )
                .expect("a buffer the tag is returned from");
            at_copy = (at_copy + DATAGRAM) % (RUN - DATAGRAM);
            run[at_copy..at_copy + DATAGRAM].copy_from_slice(&scratch);
            black_box(&tag);
            black_box(&run[at_copy..at_copy + DATAGRAM]);
        },
    );

    #[cfg(feature = "mhd")]
    bench_carrier_aead();

    println!("== containers and clocks ==");
    let mut tree: std::collections::BTreeMap<u64, bytes::Bytes> = std::collections::BTreeMap::new();
    let leaf = bytes::Bytes::from(vec![0x22u8; DATAGRAM]);
    let mut number = 0u64;
    bench("BTreeMap<u64, Bytes> insert + remove", || {
        number = number.wrapping_add(1);
        tree.insert(number, leaf.clone());
        tree.remove(&number);
        black_box(&tree);
    });
    bench("Instant::now() pair", || {
        let a = Instant::now();
        let b = Instant::now();
        black_box(b.saturating_duration_since(a));
    });
}
