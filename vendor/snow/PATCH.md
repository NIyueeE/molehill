# A vendored `snow` with one requirement changed

This directory is `snow 0.10.0` from crates.io, unmodified except for the two
things named below. It exists for one reason: **RUSTSEC-2026-0620**.

`curve25519-dalek 4.1.3` has a scalar-multiplication bug in its AVX-512 backend,
and the advisory's fix is **5.1.0**. `snow 0.10.0` is the newest published
version of the Noise implementation this project handshakes with, and it requires
`curve25519-dalek = "4.1.3"`, so there is nothing on crates.io that can carry the
fix into this graph.

What differs from the published crate:

1. `Cargo.toml`: the `curve25519-dalek` requirement is `5.1`.
2. **No source change was needed.** The crate's whole use of that dependency is
   `MontgomeryPoint` and its two clamped-multiplication helpers in
   `src/resolvers/default.rs`, and both still exist in 5.1.0. That is why this is
   a version bump and not a port.
3. Files a *build* does not need were removed to keep the tree small: `tests/`
   (3 MiB of vectors), `benches/`, `examples/`, `docs/`, `.github/`,
   `ci-tests.sh` and `.cargo_vcs_info.json`.

`just check` (format, the lints, the serial test suite, the audits),
`just interop` against the previous release and the sixteen-check L3 acceptance
suite are the evidence that the handshake still works; they are recorded in
`HANDOFF.md` §4 I.3.

## Replacing it

When `snow` publishes a version whose graph carries `curve25519-dalek >= 5.1`:

1. `cargo remove snow` then `cargo add snow@<new>` (this repository adds
   dependencies through cargo, never by hand);
2. delete `vendor/snow` and the `[patch.crates-io]` section in the root
   `Cargo.toml`;
3. run `just check`, `just interop` and `just l3-accept`.
