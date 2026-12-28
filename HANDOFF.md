## 0. Where to start right now (read this first)

> **State (2026-12-28).** **v1.0.0 is released.** The tag points at `05d548c`;
> the GitHub Release carries ten archives and `SHA256SUMS`, GHCR serves
> `:v1.0.0` and `:latest`, and crates.io has `molehill-rathole` 1.0.0. The
> 2026-12-12 publication and its same-day withdrawal are §4.556: the tag, the
> GitHub Release and ten container versions were deleted then, and this release is
> the one that restored them. PR #9 reads **merged**: the rebuilt tree was
> force-pushed to `main` (the §8 sanctioned history exception).
>
> **Post-release work is on `main` and targets v1.1.0**: the data-transport pool
> key fix, the scheduler-stall removals (event-driven bulk checks, bounded mhd
> drains), `--gen-token`, client profiles and named host identities with explicit
> server profiles, per-client server authentication, secret sources, the ops
> status view, `--check`/`--show-config`, the dependency/action refreshes, the
> documentation cleanup, and the structural pass over the mhd stream path
> (lock-free stream wakers, one-lock writes, a reused decrypt buffer, a sorted-slab
> in-flight table and a local byte-prefix index). The v1.0 configuration schema
> and `--migrate-config` are removed: v1.1.0 reads schema 2 only. **The
> control-plane shared token is removed as well** — the Noise static key pair is
> the whole client identity (`[client.servers.<name>].token`,
> `[server.clients.<name>].token` / `previous_token`,
> `[transparent].default_token` and a claim's `token` are gone; only the status
> API keeps a bearer token), and the wire dialect is **6.1**: the handshake has
> no `Auth` message, no `Ack::AuthFailed`, and a registration carries no `auth`
> digest. The 1-N operational set follows: a client server profile accepts
> `enabled = false` (its services stay declared while its sessions stop, and
> changing only that switch applies through service events on hot reload);
> server INFO logs carry the matched `[server.clients.<name>]` label; and the
> configuration guide has a 1-N runbook with brief N-1 and N-N topologies. A
> profile's `carrier` preference now also reaches its service registration, so
> primary and secondary profiles choose mhd or TCP independently.
> `[Unreleased]` in `CHANGELOG.md` records the work; a single-owner mhd actor
> was re-evaluated and is not adopted (see §5).
>
> **What remains open** is §4's list — the L3 field confirmation, a twelve-second
> drain's latency, three bench leftovers, and the scheduler gaps behind §4 B/C/F.
> `just tag-check` reports `refs/tags/v1.0.0` as existing: that is the
> post-release state, not a failure.
>
> Acceptance and the carrier trade are §4 C's record and
> [`docs/benchmarks.md`](docs/benchmarks.md)'s tables: the move against its own
> kill switch, the same build pinned to the kernel carrier, and the acceptance run,
> each with its measured floor beside it. `just bench report` prints every one of
> them from the record.

## 1. Current state

| fact | value |
|---|---|
| branch | `main` tracks the v1.1.0 working line; **`v1.0.0` is tagged at `05d548c`**, with the post-1.0.0 work on `main` after it |
| pull request | **#9 — merged.** The rebuilt tree was force-pushed to `main` (the §8 sanctioned history exception), so the PR view reads merged and ran no CI on this head |
| version / dialect | `1.1.0` in `Cargo.toml` (v1.1.0 is the release target, not tagged yet); wire **6.1** — the control-plane token's removal moved it off the released v1.0.0's 6.0, so a v6.0 peer is refused in both directions; `SUPPORTED_PROTO_VERSIONS` is 6.1 alone |
| carrier | `mhd` by default with a TCP fallback; `MOLEHILL_DATA_CARRIER` pins one for a measurement |
| scheduling | per-service class into placement and the pool's mix; **a drain-point move is on by default**, `MOLEHILL_STREAM_MIGRATION=0` on both ends is the switch |
| release record | `benches/records/results-bench-v1.0.0.json`, measured **2026-12-14 at `93bb859`**: fingerprint `9e0c642f6b29cf1e`, 172 triples, `just bench gate` **PASS** without a baseline. It describes the tagged tree; the v1.1 bench config-schema revision moved `engine_hash`, so this is not a v1.1 baseline and the next release needs a fresh sweep (see "bench tree") |
| release notes | **`## [1.0.0] - 2026-12-14` is the one dated section; `[Unreleased]` holds the v1.1.0 work**, including the config-schema break, bench-review corrections and the compatibility cleanup. The date is the day the tag was cut (2026-12-14); `pre-tag` does not check the day, so it is a review item, not a gate. The notes' `### Known gaps` no longer claim the truncation is open; it is a `### Fixed` entry, and the remaining open thread is named there |
| release | **v1.0.0 published 2026-12-14**: release run 49337798462 green — ten archives + `SHA256SUMS` on the GitHub Release, GHCR `:v1.0.0` and `:latest`, crates.io `molehill-rathole` 1.0.0 |
| acceptance | the paired run in §4 C: 12.210 against 8.470 Gbit/s, 0.535 against 0.885 s/Gbit, capacity 8 of 8; the tail unresolved at the run's own resolution |
| dependencies | **every direct dependency is at its latest stable release** — re-audited 2026-12-28: `cargo update` moved 27 packages to their newest compatible stable versions (including tracing 0.1.45, tracing-subscriber 0.3.24 and vergen 10.2), a later patch moved tokio to 1.55.1, and the structural pass adds `atomic-waker` 1.1.2, which has no transitive dependencies; `cargo outdated --root-deps-only` reports none, and the CI action pins are at their latest releases (only `taiki-e/install-action` needed a bump, v2.91.1 -> v2.91.10). `postcard` **2.0.0-rc** remains the control channel's codec, so crossing 1 -> 2 is still a new dialect (AGENTS.md §5), not a dependency update. |
| bench tree | **the package is layered, and its fingerprint is a closed set**: the method modules, `targets/`, `probes/` and `pressure.py` are hashed; `cli.py`, `plot.py`, `paths.py`, `selfcheck.py` and `harnesses/` are declared outside it in `runner.py`, and `just bench-selfcheck` now fails a module in neither set, a stale declaration, and a hashed module that imports a harness. The self-check suite is 1 240 checks. The v1.1 config-method revision changed `topology.py`, so the fingerprint is now `d9f9cdc6c789664c` over 23 files; the v1.0.0 record's fingerprint is older, so v1.1 needs a fresh sweep (not run here). `just` is the one entry point, in eight layers, and `just doc <words>` finds the page that owns a topic |
| gates | `just check`, `just bench gate`, `just tag-check`; §7 says what each reported on this tree |
| open | **nothing blocking the v1.1.0 line.** The v1.1 bench sweep has not been run (the method hash changed); §4's Open threads remain the L3 field confirmation, a twelve-second drain's latency, three bench leftovers, and the scheduler gaps behind §4 B/C/F. A `/status` review found it sufficient for inventory and traffic but not for failure diagnosis: a session reports `connected: false` without the transport error and without an explicit profile label, while a service carries the endpoint string rather than a session id; no schema change was made. `[Unreleased]` records the v1.1 work; the open list also carries a bench-only Pillow alert with no patched release (2026-12-28) |

The plan this release was built on is `MHD-FINALIZATION-PLAN.md` in the checkout
root — untracked on purpose (`.gitignore` names it), never `git add`-ed, never
rewritten as release copy, and now **historical**: its phases closed and its rounds
are archived (§8). Its order of authority was the plan file, then this file, then
the session objective; §5 keeps what survived of it, §3 and §4 the measurements
they rest on.

## 2. Decision and invariants

The goal, restated once: a new visitor connection over mhd must cost what a TCP
tunnel costs. Today it does not — see §3 and `HANDOFF-archive.md` §4.1.

Binding constraints, all still in force:

- **The configuration schema is versioned, and v1.1.0 carries schema 2 only.**
  `config_version = 2` is required. The version-1 schema, its default client and
  server blocks, its aliases and `--migrate-config` are removed rather than
  carried forward. Client services name explicit `[client.servers.<name>]`
  profiles; profiles name explicit `[client.identities.<name>]` host identities;
  servers authorize explicit `[server.clients.<name>]` entries. Any incompatible
  key change *after* a schema is released needs a new schema version and a
  migration note, not an implicit fallback; schema 2 is still unreleased on this
  line, so the control-token removal lands inside it before the v1.1.0 tag. The
  control plane carries no shared token: the Noise static key pair
  is the client identity and `[server.clients.<name>]` authorizes a public key
  and a port scope; the only tokens are status API bearer tokens. The wire moved
  to 6.1 with that removal (schema 2 is unchanged).
- **Wire changes require the next dialect**; dialect 6.0 is released and fixed.
  Dialect 6.1 is the next one and is not tagged yet, so its commands are still
  extended in place. `just interop` proves a peer of another dialect refuses on
  the connection it happens on, in both directions. No two tags are compatible;
  a dialect is `major.minor`.
- `Carrier::{Tcp, Mhd}`, the `"mhd"` wire tag, the `unsafe` rules, the permission
  boundary, TCP fallback, the L3/UDP forwarding semantics, the log budget
  (`tests/log_budget_test.rs`) and the serial test convention are all fixed.
- **The carrier decision is settled** (`HANDOFF-archive.md` §4.526, §15): read per
  service from what the service carried; a bulk service's new streams take the
  kernel carrier, a conversational service's take a tunnel no bulk stream
  occupies, a session whose *every* service is bulk moves the pool to the kernel
  carrier (one datagram lane warm), and a forced carrier stands the whole policy
  down. A connection that has carried four megabytes for a full second is also
  **moved** at a drain point (§4 C, second half) — the one addition since, and it
  moved the two-cell criterion from 62 %/81 % to **12.197 Gbit/s against
  14.167** for the same build pinned to the kernel carrier (§4.546). What is still allowed to change
  is a *prior* and the pool's width policy (§4 C, §4.546) — no configuration key,
  no per-arm carrier field, no policy under a pin.
- **A stripe group's width is decided at pairing and never adapts**
  (`HANDOFF-archive.md` §4.529): the growth that used to run had no consumer, and
  growing mid-transfer would reorder frames. The parked-and-moved observation
  stays as a log line.
- **Merging and tagging are the human's acts.** A pull request is merged from
  the PR view by the human, never by a merge pushed around it: a push that
  carries a PR's head into its base marks that PR merged, which is how PR #8
  was consumed on 2026-12-11 without anyone clicking it (§4.556). A release tag
  is created only on an explicit human request, and a published release is
  withdrawn only on one too.
- **Never create or push a release tag.** Only a human asks for that; a release
  record is written only when every gate in §7 passes.
- **The bench is 定型 from v1.0.0 and is the product's only feedback channel.** Its
  standard is written in `docs/benchmarks.md`, "The standard": a **release record**
  (one round) may claim only per-cell facts — SLO held, wedges, capacity, a
  categorical cell, which side of a declared threshold — and never that one arm is
  faster than another; a **difference claim** belongs to `compare` (rounds + an
  A/A twin). The schedule covers the deployment classes **on the leg where each
  happens** (visitor or tunnel), and a reading from one leg is never compared with
  one from the other. A change under `bench/src/bench/` is a **revision**: reason
  in CHANGELOG, re-baseline (`just bench gate` without `--baseline`), the affected
  tables updated in the same commit, and this file told what moved. "Add a
  scenario to see" is not a revision — measure it as a diagnostic first, and only
  a scenario that separates arms or asks a categorical question earns a place.
- A change that does not beat its own gate is **reverted whole**, with its
  measurement kept. More complexity is not more advanced.

---

## 3. Measured baseline

The current release baseline is `benches/records/results-bench-v1.0.0.json`,
measured on **2026-12-14 at `93bb859`**: six arms, one round, **172 measured
arm/scenario/cell triples**, clean tree, fingerprint `9e0c642f6b29cf1e`, 4 h 42 m
(16 937 s against an 18 500 s budget). `just bench gate` passes it without a
baseline and it becomes the next one; the gate's own lines are §7. Capacity is 8
of 8 for control, `molehill`, `l3` and rathole, **7 of 8** for frp and **5 of 8**
for nps; half-close is 65 536 bytes for control, both product architectures and
rathole, zero for frp and nps. The two cells nps could not carry
(`loss5@tunnel`, `rate100_shallow@tunnel`) are nulls with the instrument's
reason, and the gate reports them as peer findings rather than violations.

**The revision it names is the folded one.** The run was measured at `85a83c8`,
the state record the sweep was published after; the 26-commit line became 14
themes on 2026-12-14, and that name resolves only through the backup branch, so
`provenance.revision` now reads `v0.11.2-11-g93bb859`, the theme that folds it.
`src`, `Cargo.*`, `build.rs` and `bench/src/bench` are identical between the two,
so the anchor stands on main alone.

The published tables and charts own the readings ([benchmarks.md](docs/benchmarks.md),
"Where the product stands against the peers"); treat the record as the baseline
for a structural change, not as a promise about another host. Against `v0.11.2`,
measured with the previous model on a shorter schedule, the cells the two runs
share read 12.645 Gbit/s against 8.641 at `clean`, 14.936 against 8.696 at the
ramp's eighth stream, and 1.934 ms against 30.797 at `clean`'s p99; the pages
carry the comparison.

The superseded `c8b8e6f` record (87 triples, 2026-12-03) and the older `p3330`
one are in `HANDOFF-archive.md`, "The 1.0.0 line's closed exploration": neither
describes this tree, and neither is a regression baseline.

---

## 4. Open problems

Each is written as symptom → what is unknown → the next experiment → the
pre-registered pass and rollback. **The pass and rollback criteria are fixed
before the experiment runs**; a run that changes them afterwards is not evidence.

Three questions are live: **B**, **C** and **F** below. C is the carrier
scheduler's record: what it decides, what that decision cost, and the two policy
questions still open on it.

**The numbered records §4.546-§4.562 closed, and on 2026-12-13 they moved to
[`HANDOFF-archive.md`](HANDOFF-archive.md), numbers unchanged** — the scheduler's
pinned-carrier rotation, the fixed-on-the-way list, the two truncation cycles
(§4.558, §4.559, §4.562), the L3 claim's silence (§4.552, §4.553) and the two
verification rounds (§4.560, §4.561). §4.556 stays here: one rollback item is
still open. What each of them left behind is collected once below, in **Open
threads**, so nothing closed is mistaken for live work. A reference to `§4.NNN`
with no page named is in the archive once NNN is above §4.545, and in this file
otherwise.

The record of every question closed before this cycle (§4.1-§4.382, the mhd
engine's development, the L3 cycle, the mux and carrier work) is in the archive
with its numbers unchanged. Current per-decision numbers live in
`docs/benchmarks.md`; C carries the trade they were read in.

### B. The soak's wedge is not reproducible

**Symptom**: three sightings on 2026-11-12 read `wedge_count` 5/5, 9/1 and 3/9; five runs since — two product
arms, a quarter of the cores, and the sighting's own binary — read **0 / 0** over ~11 000 samples an arm
(§4.517–§4.519).
**Unknown**: what the sightings shared, given that neither the tree, the shape nor the core count reproduces them;
the remaining candidate is a host state inside the container that no profile can create.
**Next experiment**: run `--profile wedge` on a host with a real NIC (this container is loopback + netem, so no
interrupt path). The probe now stamps `late_ms` on every attempt, so a silence is attributable to the probe or to
the tool on the first run that sees one.
**Pass**: a run with `wedge_count > 0` whose silences carry large `late_ms` (the probe) or near-zero (the tool) —
either answer closes the question. **Rollback**: none to make; nothing was changed for this.

### C. The carrier choice: decided, and paid for by measurement

The choice is settled (§2): read per service from what the service carried, with
the one addition since — a connection that has proved itself bulk is **moved** at
a drain point. The evidence in one line each:

- **against its own kill switch**: 12.210 Gbit/s against 8.470 (A/A 12.077,
  **+44.15 %**) and 0.535 s/Gbit against 0.885 (**−39.52 %**), the interactive
  tail unresolved at the run's own 5.4 % resolution;
- **against the same build pinned to the kernel carrier**: 12.197 against 14.167
  Gbit/s, paying 46 % on the tail (2.324 against 1.590 ms) and 27 % on cores
  (8.20 against 6.46) — so no single carrier dominates under "latency, then
  throughput, then CPU" (§4.546);
- **the peers' tables and the leg question**: `HANDOFF-archive.md` §4.539;
- **what was refuted on the way**: a 19 % drift, a picker defect, the bulk-free
  tunnel a conversational open prefers, the peer-driven drain, and four scheduler
  lines none of which beat the default — `HANDOFF-archive.md` §4.535.

What is still allowed to change is a *prior* and the pool's width policy: no
configuration key, no per-arm carrier field, no policy under a pin. The open
candidate is a **policy** question, not a carrier one — the pool cycles
`4 -> 5 -> 6 -> 5 -> 6 -> 5` inside one 63-second window, one size change per
50 ms maintenance tick, and every one of those retirements takes an *empty*
tunnel — no stream, no reserved open, no pinned peer — so the cycle costs the
dials and not cut streams (§4.546, corrected 2026-12-13).

### F. The 5 %-loss tail cannot rank arms at this stage length

**Symptom**: the release sweep reads `loss5` p99 as molehill **2 450 ms**, `l3` 2 479, frp 2 088, rathole 2 042, nps 2 094 — and
the development sweep the day before read the product **first** (1 460 against 2 030–2 450). Same profile, same host, same method.

**Cause, from the record**: that stage completes about **215** interactive requests in its 120-second hold — a serial probe, and the
median request already costs the path's 401 ms — so the cell's p99 *is* its third-worst sample. The arms' spread (2 042–2 479) is
the distance between the third-worst samples of five draws from one distribution; their p50s sit within **0.72 ms** of each other.

**Consequence**: `loss5` is a **tie**, and no page ranks the four there any more — `docs/benchmarks.md` and the README say so, and
the earlier claim ("where packets are lost the product's tail is the tightest of the four") is withdrawn as one draw of three
samples. What would reopen it: a stage long enough, or a probe concurrent enough, to put a thousand requests in the cell. That is a
model change and belongs in the plan, not in a release.
### Open threads (what the closed records left)

Seven experiments are open, plus one external dependency alert. Each experiment is the next step for whoever takes it on.

- **The L3 claim that goes silent: fix in, field confirmation pending.** Two
  mechanisms are closed with tests that fail on the code before them (a retire
  wait that could lose its only wake; a drain answer matched to the wrong ask),
  and both marks a live lane carries are now bounded — a five-second re-arm on
  the retire wait, a forty-five-second lease on the peer's drain. The lease is
  read off the **wall clock on the placement path** (a 250 ms gate on the packet
  that looks), not by the idle sweep: a claim whose flows are all long-lived
  places no new flow for minutes, and a check that waited for one let a lost
  cancel keep a lane out of service — found on 2026-12-13, when that dependency
  cost the `l3` arm its capacity ramp. The field half is still owed: neither
  mechanism was reproduced on demand, so the next sweep that hits it has to
  confirm it. The instrument is in place and costs
  nothing: `MOLEHILL_L3_STATS=1` splits `unclaimed` (no claim registers yet) from
  `no_slot` (a registered claim whose members all refuse) and prints
  `draining` / `peer_draining` on every member line
  ([archive](HANDOFF-archive.md) §4.552, §4.553).
- **A move's drain was seen to take twelve seconds** — one stripe's end arrived
  ten seconds after its last frame, the move survived it, and what the delay
  costs is latency, not correctness. Why is unmeasured
  ([archive](HANDOFF-archive.md) §4.562, end of cause 3).
- **GHCR `:latest` is still missing** from the withdrawn release's rollback; the
  next real release restores it (§4.556 below).
- **Three bench leftovers**, none in the release's path: the four `analysis.py`
  verdict bugs (they affect `compare` and a baseline comparison, not the
  single-round gate), the `udp-blast` probe's own ceiling (not in the `sweep`
  profile), and the `frp` arm's default transport — decided, and documented on the
  benchmarks page rather than reconfigured ([archive](HANDOFF-archive.md) §4.561).
- **A bench-only dependency alert has no patched release yet.** GitHub reports a
  moderate Pillow advisory covering 13.0.0, the version locked for the bench's
  optional plotting extra; as of 2026-12-28 PyPI's latest is 13.0.0, so there
  is no update to take. Product binaries do not ship Pillow.
- **The scheduler gaps** are §4 B, C and F: a move needs volume and duration, so
  a slow-and-small cell never triggers one; there is no continuous path-quality
  estimate (two rules ship off, each refuted by its own A/B); and the pool's width
  cycles `4 → 5 → 6 → 5 → 6 → 5` inside one 63-second window. Each has a measured
  price and a pre-registered next experiment.
- **The threading posture is the human's decision, and this round changed
  nothing for it.** The binary already runs a `multi_thread` runtime
  (`src/main.rs`, `min(cores, 8)` workers, `TOKIO_WORKER_THREADS` to override),
  so "add multithreading" is not a missing implementation: it is a question of
  whether to restructure. The evidence says more workers cost (0.93 s/Gbit at
  twenty against 0.64 at four), and that the binding costs are per-byte work
  (84 % of CPU in the kernel) and per-connection serialization (one yamux driver
  per tunnel; the lane's blocking lock, where sixteen workers expired four
  pairing budgets against one at four). §3 and the archive hold the numbers.
- **The sweep moved the peer line, and it is done.** The 2026-12-14 run fetched
  frp 0.72.1 beside rathole 0.5.0 and nps 0.26.10, and `README*.md` and
  `docs/benchmarks*.md` name 0.72.1 in both languages from the same commit as the
  numbers (§3). A future peer fetch moves all four together or not at all.

### §4.556 The 1.0.0 release was withdrawn the same day, and two pieces of the rollback are still open (2026-12-12)

`v1.0.0` was tagged and published at 05:47 UTC on 2026-12-12 and withdrawn within
hours at the human's request. What is **done**: the GitHub Release, the tag (locally
and on the remote) and all ten GHCR versions are deleted, and the pre-delete backup
exists as `backup/v1.0.0-released-2026-12-12`, a 130 MB `--all` bundle and a refs
snapshot under `~/tmp/`. The full account, including why `main`'s rewind is a
human's choice rather than a hook to bypass, is in `HANDOFF-archive.md` §4.556, and
the procedure it produced is now the "Withdrawing a published release" section of
[`docs/release.md`](docs/release.md).

What is still open, both operational and both the human's:

| item | state |
|---|---|
| `CRATES_IO_API_TOKEN` | **renewed and configured (2026-12-12).** The owner registered a new token; it is now the repository secret (updated 13:33 UTC) and it authenticates against this crate — an authorised call that cannot change state answers `404` ("no version 0.0.0") rather than `403`, which is how `docs/release.md` says a replaced token is checked without publishing. crates.io still has only 0.11.2, so the first real publish of 1.0.0 is the proof that its `publish-new` scope is there |
| GHCR `:latest` | **unset** — it rode the deleted 1.0.0 version, `v0.11.2`'s version never carried it, and the packages API cannot re-point a tag; it returns with the next real release |
### Archive pointers

The numbered records this page has moved — the closed questions A, D, E, G, H,
I, the 1.0.0 exploration, the dependency pass, the release-tooling entries, and
on 2026-12-13 the truncation and L3 cycle (§4.546-§4.562, §4.556 excepted) —
are in [`HANDOFF-archive.md`](HANDOFF-archive.md) with their numbers unchanged:
§4.1-§4.545 under the topics in §8, §4.546-§4.562 under "The truncation cycle
and the L3 claim: closed records". Each moved record says what it settled; none
of them is open work. Read the archive's Contents before re-deriving anything: a
question that looks new is very likely one that closed with a measurement
already in it.

## 5. Architecture decisions

§2 owns the binding rules and §4 the measurements; this section keeps only what
neither carries — the decisions that were *made* and are not visible in the code.

- **The mhd engine is finished, and "final" was never claimed.** The plan's D0-D5
  rounds closed with the engine's known defect fixed and ten candidate mechanisms
  measured and reverted; the shallow-queue defect stayed and is recorded as known
  and bounded. The plan file `MHD-FINALIZATION-PLAN.md` is untracked on purpose
  (`.gitignore` names it) and is now **historical**: its rounds, its reading list
  and the 2026-11-06 order are archived (see §8). Never `git add` it and never
  rewrite it as release copy.
- **A change that does not beat its own gate is reverted whole**, with its
  measurement kept. More complexity is not more advanced.
- **Cost of a cell, for planning**: a full `timeline` arm-round is ~17 minutes and
  a six-arm `sweep` is 4 h 47 m on this host; optimization rounds use
  `--scale 0.05 --warmup-rounds 0 --no-aa`. Before any long measurement, list what
  is running and kill by PID — a stray run doubles every number without failing.
- **The measurement ladder**: a release record (one round) claims only per-cell
  facts; a difference claim belongs to `compare` (rounds plus an A/A twin). The
  schedule covers each deployment class on the leg where it happens, and a reading
  from one leg is never compared with one from the other.
- **The mhd stream hot path is lock- and allocation-light by construction.**
  Readers and writers park on per-stream `AtomicWaker`s; a write takes the
  connection lock once; sealed frames open into one reusable per-connection
  buffer; in-flight records live in a sorted slab rather than one `BTreeMap`
  node per packet; and a per-stream end-offset heap makes byte-prefix
  confirmation local. The slab build's 8-round smoke A/B against the previous
  binary read **5.920 against 5.968 Gbit/s** and **0.470 against 0.476 s/Gbit**
  in clean `bulk-1`, **11.002 against 10.873 Gbit/s** and **0.620 against
  0.633 s/Gbit** in `bulk-n` at 1% loss. An isolated 8-round A/B of the
  prefix-index build against that slab build read **5.975 against 5.984
  Gbit/s** and **0.461 against 0.470 s/Gbit** clean, **10.931 against 10.967
  Gbit/s** and **0.631 against 0.625 s/Gbit** at 1% loss. None of these
  differences cleared the bench model's floors, so they are not claims; they
  are the no-regression readings behind the changes. An earlier 10-round loss
  test read the index at 10.82 against 10.95 Gbit/s and led to a conservative
  revert; the isolated re-test is what restored it.
- **The mhd connection is not being rewritten as a single-owner actor on this
  evidence.** Re-tested 2026-12-28 with `MOLEHILL_MHD_STATS=1`: in clean
  `bulk-1` the connection-lock wait was p50 = p99 = 0 µs, max 3 µs on the
  server and 77 µs on the client; in 1%-loss `bulk-n` it was p50 = p99 = 0 µs,
  max 9 µs and 38 µs. `seal`, `tx_build` and the copy phases dominate, not
  waiting for the lock. A single-owner actor would therefore have to pay for a
  new command/wakeup layer with no measured lock time to remove; the remaining
  copy budget is bounded (the one-owner study's 1.39x -> ~1.22x projection) and
  the receive zero-copy variant was already measured and reverted. Revisit only
  if a sampled cell shows non-zero lock waits.

## 6. Negative results: do not retry these blind

Every row was measured on this repository and reverted. The reasoning lives in
`HANDOFF-archive.md`; this is the index a future experiment should check before
spending a day.

| # | attempt | measured result |
|---|---|---|
| 1 | Remove the pinned cumulative watermark (make number zero arrive) | mechanism fixed and *proved* (watermark advances to thousands); **3/12** integration runs against a 13/24 baseline — worse |
| 2 | Repair the frontier range on its own clock | 4/12; gated to the closed-window state: **0/12**, the worst result recorded |
| 3 | Widen the acknowledgement bitmap 64 → 512 numbers | 5/12, plus 56 bytes on every packet — reverted |
| 4 | Separate "held" from "delivered" so the peer can free flight | **1/12**; the flight total is load-bearing backpressure |
| 5 | Declare stale records lost on the acknowledgement path | neutral (7/12); the premise was wrong — in a deep flight every record is "old" |
| 6 | Post a lane's first data packet twice | with the condition fixed, 3/12 |
| 7 | `SEND_RUN` 8 or 96 instead of 44 | 5 530 and 7 853 slow opens, stage medians 2.5 → 13 ms |
| 8 | `AckSet::AHEAD` 16 384 | 4/8 against 5/8 |
| 9 | Round-robin or laggard-named byte prefix | 2/8 and 6/12 against 5/8 and 7/12 |
| 10 | Decoupled echo in the test harness | 6/12 — the harness was never the cause |
| 11 | Per-visitor Noise record layer, mux-over-mhd, more lanes / window / threads, static warm pool | rejected earlier; reasoning in the archive |
| 12 | `MIN_RTO_SMALL_FLIGHT` 20 → 2 ms | `churn-16` 10.2 → 9.95 ms, inside the ±0.5 ms A/A noise — the 20 ms open is not this clamp |
| 13 | `SMALL_FLIGHT_INITIAL_RTO` 20 → 2 ms | `churn-16` 10.2 → 9.5–10.7 ms, no change — not the unmeasured small-flight timer either |
| 14 | One spare data channel per visitor (`MOLEHILL_MHD_SPARE`) | loses on every cell — reuse −30 %, `rr-16` −14 %, `churn-16` unchanged; reverted (`HANDOFF-archive.md` §4.20) |

One row is **not** in this table because it worked: the striped group's reorder
deadline was **2 s**, shorter than an 11.9 s carrier stall, so the reader failed
the group before the transport could finish. Thirty seconds gives **11/12**
integration runs against 13/24. That is the only structural change this cycle
that moved a number, and it moved the *bulk* stall, not the clean tail.

---

## 7. Environment and reproduction

**Tools and entry points**

- `just` — the one entry point, in eight layers (`just` alone lists them);
  `just doc <words>` searches the pages, `just build-release` builds what the
  bench measures, and every recipe below is one of its groups.
- `just check` — the full chain (fmt, machete, ruff, pyright, bench selfcheck,
  clippy three times, serial tests, docs, secrets).
- `just bench doctor` — **run this first after any container restart.** The
  release binary survives in `target/` while source mtimes do not, so a stale
  build silently measures the previous tree: one `cargo build --release` turned a
  91.98 ms "failure" into a 22.50 ms pass.
- `sudo -n env MOLEHILL_MHD_STATS=1 just bench run --profile sweep --out ~/tmp/<name>.json --force`
  — the full sweep, six arms, ~5 hours at scale 1. `just bench gate <file>` judges
  it; add `--baseline <record>` for the regression half.
- **A diagnostic of the l3 arm** — about an hour, and the instrument the L3
  record asks the next sweep to use:
  `just bench run --profile full --scenarios timeline --arms l3 --rounds 1 --warmup-rounds 0 --no-aa --binary ~/tmp/arm-l3-stats --out ~/tmp/l3.json --force`,
  where that wrapper is `exec env MOLEHILL_MHD_STATS=1 target/release/molehill "$@"`.
  `MOLEHILL_MHD_STATS=1` prints the per-end drop breakdown once a second at
  **`INFO`** and costs nothing measurable; `unclaimed` / `no_slot` and the
  per-member `draining` / `peer_draining` flags are what name a stuck
  retirement (§4.553, archive). For a *trace* instead, use
  `RUST_LOG=molehill=debug` — knowing that it writes ~500 MB a stage and that a
  daemon starved by its own logging is not the same experiment.
- `just interop`, `just l3-accept` — dialect refusal and the L3 acceptance run.
- **`just mem-index` / `just mem-query <words>`** — the local ranker over
  the decision record (HANDOFF, the archive parts, the docs and the source
  comments). The index is derived and uncommitted, one directory per commit
  under `~/tmp/molehill-mem/`; build it after a checkout and then ask it the
  questions that have no §4.N yet.
- **Peer binaries live in `~/tmp/bench-peers`.** `just bench peers fetch`
  resolves each tool's *latest* GitHub release and records what it loaded in
  `meta.method.peer_versions`, so the version line in a result is evidence rather
  than configuration. On 2026-12-14 that is frp 0.72.1, rathole 0.5.0 and nps
  0.26.10; rathole's releases follow the project's move to `rathole-org/rathole`.

**Current gate evidence**

| gate | result |
|---|---|
| `just bench gate benches/records/results-bench-v1.0.0.json` | **PASS** without a baseline, 2026-12-14: 172 triples, 108 staged cells with none missing a throughput sample, the endpoint invariant on 106 samples, four clean-stage SLO cells, no drowned cell; capacity 8/8 for control, `molehill`, `l3` and rathole, 7/8 for frp, 5/8 for nps. The `l3` arm was silent only between stages (65.1 s, the harness changing the path), so the wedge axis reports it without judging it, and the two empty nps cells come back as peer findings. Measured at `93bb859`, a commit this history contains; the method change of §4.563 moved the fingerprint, so the allowed form is a run without a baseline, and this record becomes the next one |
| `just bench run` product-only rehearsal (scale 0.2, 2026-12-13) | **green for the product arms**: capacity climbed to the declared 8 streams on control, `molehill` and `l3` (the `l3` arm failed to leave L3 earlier the same day, before the lease fix), half-close 65 536 bytes on all three, and the timeline's clean-stage p99 stayed in the 1.7–3.1 ms family; 87 samples. The peers are absent by design — the sweep that the record needs includes them, and this rehearsal is not a record |
| `just check` | **green** on this tree — the whole chain, pre-commit and pre-push: 482 lib tests (the five rule tests now build their switches as a value), all ten test binaries, `integration_test` 24 of 24, clippy three times, ruff 0.17.7 and pyright clean, bench selfcheck 1 180 checks |
| `just tag-check` | **passed before the tag existed**; after the release it reports `refs/tags/v1.0.0 already exists` — the review refuses to re-tag without deleting first, which is the point. Its checklist was the human's sign-off (§5, §7) |
| `just interop` | **3 of 3** on this tree (archive §4.560) |
| `just powerset`, `cargo publish --dry-run --locked` | **green**; the packaged crate is 132 files and compiles (archive §4.560) |

**Host and harness traps (each cost real time)**

- **The local chain does not build CI's feature legs.** `just check` compiles the
  test targets with default features only and `just powerset` checks the *library*
  across combinations, so a `#[cfg]` mistake inside a test file survives both and
  fails in CI's matrix. After touching cfg-gated test code, build the legs by hand:
  `cargo test --tests --no-default-features --features server,client,noise,hot-reload,multiplex --no-run`
  and `--features server,client,transparent`. Two commits on 2026-12-12 were red for
  exactly this (`cannot find function … in crate`).

- **Fixed ports.** The integration test binds 2333/2334. A killed test leaves its
  binary alive holding them, and every later run fails at startup with
  "connection refused", which reads like a product failure. Check
  `ss -ltn | grep :2333` and `pgrep -af 'deps/integration_test-'` first.
- **`pkill` self-match.** A pattern that appears in the loop's own command line
  kills the loop. Match the child only, or use a bracket pattern (`[i]perf3`).
- **Network namespaces.** A bench that dies leaves `mhbvis`/`mhbsrv`/`mhbcli`
  behind; delete them before the next run, and never delete one while a bench is
  still running — that is how one sweep was destroyed.
- **Container restarts.** The container is recreated between sessions: `/tmp` is
  wiped and load averages reset. Artifacts and evidence go to `~/tmp`.
- **The page cache is a measured quantity.** The run's own artifacts pin the
  cgroup's `memory.max`, and the kernel then kills the largest process — usually
  the sample's `iperf3` (§4.551). The recipe drops the cache per stage and per
  arm; a signalled sample writes `kill.txt` with the signal, the cgroup's
  `memory.events` and the parent's pid.
- **Measurement discipline.** A twelve-run binary comparison resolves about 45
  points; eight runs resolve nothing. Per-round `A/A` gives the noise floor, and a
  difference inside it is not a result. Two of one cycle's three "losses" were
  population mistakes (window versus lifetime counters, one direction subtracted
  from its opposite) — name the convention in the field name, as the window line
  does (`*_per_s` versus `*_total`).

---

## 8. Archive index

`HANDOFF-archive.md` holds the research record. Its index at the top is the way in; the body is not in date order.

| topic | what is there |
|---|---|
| **The truncation cycle and the L3 claim** (moved 2026-12-13) | §4.546-§4.562 with their numbers unchanged: the scheduler's pinned-carrier rotation, the three truncation fixes of §4.558/§4.559/§4.562, the L3 claim's silence and the two mechanisms behind it (§4.552/§4.553), the two verification rounds (§4.560/§4.561) and the fixed-on-the-way list (§4.547-§4.551) |
| **The tree lands on `main`, and the pre-tag round** (moved 2026-12-14) | §4.563: the account the live §0 carried until 2026-12-14, verbatim — the withdrawal and the history rebuild, the truncation closures, the review round's pins and page repairs, UPX 5.3.1 and the action pins — and then the seven commits that followed it, each with the evidence that closed it |
| **The 1.0.0 line's closed exploration** (2026-12-12) | the superseded `c8b8e6f` baseline; **§4 C** in full (the carrier choice and the move at a drain point); **§4.546** in full (the three-arm pinned-carrier run and the pool's windows); **§4.547-§4.551** (the interop fix, the two l3 fixes, the instrument and page-cache incidents); **§4.555** in full (the four release-tooling defects); and **§5's** plan history — D0-D5, the 2026-11-06 order and the reading list |
| The transparent-L3 cycle | closed records from the L3 work, including the three fixes measurement refused |
| Carrier evolution | the mhd carrier's design history: lanes, pool, striping, sealing, the stride metric |
| Measurement accidents | every instrument that lied: direction subtraction, window-versus-total, stale binary, kbuild-queue, port poisoning |
| Refused experiments | per-experiment reasoning, with the numbers, for every row in §6 |
| The pre-consolidation body | the full 5 460-line `HANDOFF.md` as of `6c50265`, verbatim |
| The mhd finalisation rounds | §4.389–§4.512 in §0's form: the mhd engine's development, the record layer, the pool's carrier policy, and the measurement accidents, numbers unchanged |
| The open-problems record | §4.1–§4.382 as they were written while open: symptom, what was unknown, the experiment, and what the run answered |
| The 1.0.0 cycle's working record | §0's dated status log (2026-12-03 to 2026-12-06), the numbered rounds §4.510-§4.534 in §0's form, and §4.535-§4.545: the open problems A, D, E, G, H, I and I.1-I.3 plus the cost gate block §1 carried, moved on 2026-12-10 with their content unchanged |
| The account this file used to open with | the two `0b` sections that used to sit between §0 and §1: this file's own opening history, and the account that preceded the consolidation |

Entry point for a specific question: the generated index in `HANDOFF-archive.md`
gives one row per `§4.N` — date, state, what it settles, and the `part:line` to
read — beside the eleven verbatim parts and what each holds. A citation is
looked up by number, never by reading a part whole; `just archive-index` regenerates
the index from the parts, and `just check` fails a hand-edited record or a
citation that resolves to nothing. When a question has no number yet,
`just mem-query <words>` ranks the same corpus on this machine..
