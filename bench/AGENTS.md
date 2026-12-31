# bench/AGENTS.md — local rules for the performance model

Adds to [../AGENTS.md](../AGENTS.md); where they disagree, the root file wins.
The binding rules are AGENTS.md §10 and [docs/benchmarks.md](../docs/benchmarks.md).

What is here: the uv project (`src/bench/`: model, runner, probes, adapters,
instruments, harnesses), `transport_harness/` (a workspace member that links this crate
to price the engine), `benches/records/` (the published evidence — never a
scratch area), and `uv.lock`.

The rules that bite:

- **`just bench doctor` first**, after any container restart: the release
  binary survives in `target/` while source mtimes do not, so a stale build
  silently measures the previous tree.
- **Measure the endpoint under test**, never the backend it forwards to; the
  gate re-checks that invariant on every throughput sample.
- **A record needs provenance**: a committed revision and a freshly built
  binary, with the run's method fingerprint written before its first sample.
- **A sweep starts from refreshed peers**: `just bench peers check` (non-zero
  when an installed peer is not its repository's latest release) and then
  `just bench peers fetch` before a release sweep. The resolved versions are
  part of the method record (`method.peer_versions`), so a peer that moved
  since the previous record makes the two records non-comparable — a
  re-baseline, recorded in CHANGELOG.md and HANDOFF.md.
- **A peer is an adapter plus a `PEERS` row** in `src/bench/targets/`, never
  a runner branch.
- **The engine hash** covers everything the engine runs; `runner.py` declares
  the exceptions (`cli.py`, `plot.py`, `paths.py`, `selfcheck.py`, `harnesses/`)
  and hashes the rest, so a new method module cannot slip out of it. Changing a
  hashed module invalidates comparability, which is the point.
- The python gates (`just py-lint`, `just py-typecheck`; config in
  `pyproject.toml`) run in the commit chain, and they cover `tools/` too.

Commands: `just bench list`, `just bench doctor`, `just bench peers check`,
`just bench peers fetch`,
`just bench run --profile sweep --out ~/tmp/<name>.json`, `just bench gate FILE`,
`just bench plot FILE`, `just bench-selfcheck`.