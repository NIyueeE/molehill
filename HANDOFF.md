## 0. Where to start right now (read this first)

> **State (2026-12-13, after the history rebuild).** 1.0.0 is not released, and its
> work sits on `feat/v1.0.0`; there is no `v1.0.0` tag. The release was published on
> 2026-12-12 and withdrawn the same day at the human's request: the tag, the GitHub
> Release and the ten container versions are deleted, and crates.io never received
> it (§4.556). Since the rebuild the branch is fourteen themed commits based on
> it (§4.556). Since the rebuild the branch is nine themed commits based on
> `v0.11.2`; the withdrawn line's history is kept in
> `backup/v1.0.0-pre-squash-2026-12-13` and its `--all` bundle, and the rebuild is
> the §8 sanctioned exception (explicitly requested, backed up first). `main` is
> therefore not an ancestor: the merge is a force push to `main` by the human
> (`--force-with-lease`; the ruleset admits a repository admin), PR #9 is
> conflicting by construction, and the PR view runs no CI on this head. The `main`
> push runs the full chain on the release commit. Merging and tagging are the
> human's acts, and no agent re-creates the tag (§2).
>
> Three truncations closed since the withdrawal, all of one shape: a stripe group
> calling a cut stream finished. The ended group held its source half behind a
> write that could not finish (§4.558); a receive direction ended with its
> readers' frames still queued (§4.559); the carrier retired a stream whose reader
> was still behind (§4.562, three rules). The L3 claim that answered nothing while
> both ends read it as healthy is closed on two mechanisms, each with a test, plus
> the bound both marks now carry (§4.552, §4.553). The field confirmation is still
> owed, and "Open threads" below says how it is paid. Those records are in
> [`HANDOFF-archive.md`](HANDOFF-archive.md) with their numbers unchanged, and
> this page keeps the live questions.
>
> The last review round before the tag folded in: a pool's switches as one value,
> so the crate's remaining test-side `unsafe` is two calls in
> `tests/pool_test.rs` and nowhere else (see [docs/lint-policy.md](docs/lint-policy.md),
> "Unsafe"); the configuration page's corrections against the parser, with the two
> refusal messages that repeated the old advice; and two tool pins (ruff 0.17.7,
> `taiki-e/install-action` v2.91.1) after the freshness audit found every product
> dependency already at its latest release. The sweep's peer binaries are
> fetched: frp 0.72.1, rathole 0.5.0, nps 0.26.10. The agent entry point is an orientation now — §0 of
> `AGENTS.md` gives the reading order, the tools that answer questions about the
> tree, and the tree in one screen — with local rules in `tests/`, `bench/` and
> `githooks/` (the root links all three, and `check-docs` fails an unlinked one). The same pass repaired what the archive's move broke:
> 33 relative links and three stale anchors in `docs/`, now caught by
> `githooks/check-links` — which also refuses an anchor on the archive index, so
> a record is cited by number or by part. `.gitattributes` states LF once (a CRLF
> checkout would break the extension-less hooks), the two local build outputs
> (`/img`, `/bench-charts`) are ignored, and `Cargo.toml` deliberately declares
> no `rust-version`: the toolchain follows stable, and an MSRV would be a
> second answer to the same question — the one that goes stale. The release's compressor moved to UPX
> 5.3.1 with a stronger packed-binary check (`--version` plus `--genkey`, which
> initialises ring/snow, instead of `--help`); the three cross-built arm legs
> still cannot execute their artifacts on an x86 runner, so they remain
> compression-verified only. Every action was already at its newest release —
> `actions/checkout` v7.0.1, `upload-artifact` v7.0.2, `download-artifact`
> v8.0.2, `rust-cache` v2.9.3, `setup-uv` v10.4.2, `install-action` v2.91.1,
> `ghaction-upx` v4.1.0, the docker actions v7.4.0 / v4.8.0 / v4.4.1, and
> `dtolnay/rust-toolchain` still on the same `stable` head — and `check-docs` now
> refuses an action pinned to anything but a commit.
>
> The tag needs one ritual first. The release notes are already folded:
> `## [1.0.0] - 2026-12-13` is the one dated section, `[Unreleased]` is empty, and
> the date moves with the day the tag is cut. `just tag-check` fails one line
> only, because the record was measured on the withdrawn line — a revision this
> history does not contain — so the sweep has to be re-run on the release commit
> (about five hours, `docs/release.md` step 3), then `just bench gate`,
> `just bench plot` and the README table. The rest of the checklist already
> passes on this tree: `just check`, the whole matrix six times on the fixed code,
> and `cargo publish --dry-run --locked`. Of the withdrawn release's rollback only
> GHCR `:latest` is still missing, and the next real release restores it (§4.556).
>
> Acceptance and the carrier trade are §4 C's record and
> [`docs/benchmarks.md`](docs/benchmarks.md)'s tables: the move against its own
> kill switch, the same build pinned to the kernel carrier, and the acceptance
> run, each with its measured floor beside it. `just bench report` prints every
> one of them from the record.

## 1. Current state

| fact | value |
|---|---|
| branch | `feat/v1.0.0`, clean tree, **code commits beyond `main`**: dependency majors, the `mhd` buffer read-back, the move's consent fix, the suite's log filter, three truncation fixes (§4.558, §4.559, §4.562), three L3 rules (§4.552, §4.553), the pool switches as one value (the last five test-side `unsafe` gone), the configuration page's corrections against the parser, and two tool pins; **no `v1.0.0` tag** |
| pull request | **#9**, `feat/v1.0.0` -> `main`; the human merges it from the PR view, never an agent |
| version / dialect | `1.0.0`; wire **6.0**, unreleased — `SUPPORTED_PROTO_VERSIONS` is 6.0 alone |
| carrier | `mhd` by default with a TCP fallback; `MOLEHILL_DATA_CARRIER` pins one for a measurement |
| scheduling | per-service class into placement and the pool's mix; **a drain-point move is on by default**, `MOLEHILL_STREAM_MIGRATION=0` on both ends is the switch |
| release record | `benches/records/results-bench-v1.0.0.json`, measured at `5e0f3d8`; `just bench gate` **PASS** without a baseline. **Stale relative to this tree** (`src`, `tests`, `Cargo.*` moved since), so the human's re-run replaces it before the tag |
| release notes | **`## [1.0.0] - 2026-12-13` is the one dated section and `[Unreleased]` is empty** — the three §4.562 fixes and the bench-review corrections are folded in, and the section's date is provisional: it must be the day the tag is cut, so it moves with the human's re-tag (AGENTS.md §5). `pre-tag` does not check the day, so that is a review item, not a gate. The notes' `### Known gaps` no longer claim the truncation is open; it is a `### Fixed` entry, and the remaining open thread is named there |
| acceptance | the paired run in §4 C: 12.210 against 8.470 Gbit/s, 0.535 against 0.885 s/Gbit, capacity 8 of 8; the tail unresolved at the run's own resolution |
| dependencies | **every direct dependency is at its latest stable release** — 35 manifest entries across 32 crates, re-audited 2026-12-14 on this tree: `cargo update` locks nothing, `cargo outdated --root-deps-only` reports no outdated root dependency (its one row, `embedded-io` 0.4.0, is `postcard`'s own optional dependency), `cargo audit` finds no advisory and no unmaintained crate, and `deny` and `machete` are green. The one patch the graph was missing, `autocfg` 1.5.1 -> 1.5.2 (build-time, under `memoffset` <- `nix`), is in this commit; nothing else moved. `postcard` **2.0.0-rc** is the control channel's codec, so crossing 1 -> 2 is a new dialect (AGENTS.md §5) — a release decision, never a dependency bump — and `libc` 1.0.0-alpha is not a candidate either. |
| gates | `just check`, `just bench gate`, `just tag-check`; §7 says what each reported on this tree |
| open, blocking the tag | **nothing in the code; two acts of the release ritual, both the human's.** The sweep has to be re-run on the release commit (the record describes a tree that no longer exists; it is the one line `just tag-check` fails, §7), then the merge and the tag. What is open *in the product* is §4's Open threads list: the L3 field confirmation, a twelve-second drain's latency, GHCR `:latest`, three bench leftovers, and the scheduler gaps behind §4 B/C/F |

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

- **The configuration model is final for this release**: no key added and no
  default or semantic change. `src/config/` takes wording fixes only, and the one
  rename that landed — `[client.control].default_remote_addr` and
  `[client.data].default_data_addr` losing the word that repeated their table —
  is a user-facing decision with its migration table on the configuration page,
  not a licence for the next one.
- **Wire changes go only into dialect 6.0**, which is unreleased; `just interop`
  proves a 6.0 peer and an older dialect refuse each other in both directions.
  No two tags are compatible; a dialect is `major.minor`.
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
re-measured on 2026-12-11 for this line: six arms, one round, **170 measured
arm/scenario/cell triples**, revision `v0.11.2-244-g5e0f3d8`, clean tree,
fingerprint `62554af22f0922e8`, 4 h 47 m. `just bench gate` passes it without a
baseline, and it becomes the next one. Capacity is 8 of 8 for control,
`molehill`, `l3`, rathole and nps and **3 of 8** for frp; half-close is 65 536
bytes for control, both product architectures and rathole, zero for frp and nps.
The published tables and charts own the readings ([benchmarks.md](docs/benchmarks.md),
"Where the product stands against the peers"); treat the record as the baseline
for a structural change, not as a promise about another host.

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

Seven things are open. Each one is the next experiment for whoever takes it on.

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
- **The sweep moves the peer line.** frp 0.72.1 is fetched beside rathole 0.5.0
  and nps 0.26.10, so the re-run records 0.72.1 while `README*.md` and
  `docs/benchmarks*.md` still name 0.72.0 — correct today, because those pages
  describe the published record. The numbers and that sentence move together, in
  both languages, in the release commit.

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
- **The bench model is 定型 from v1.0.0 and is the product's only feedback
  channel.** A change under `bench/src/bench/` is a **revision**: reason in the
  CHANGELOG, re-baseline (`just bench gate` without `--baseline`), the affected
  tables updated in the same commit, and this file told what moved. "Add a
  scenario to see" is not a revision — measure it as a diagnostic first, and only
  a scenario that separates arms or asks a categorical question earns a place.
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
| `just bench gate benches/records/results-bench-v1.0.0.json` | **PASS** without a baseline: 170 triples, 108 staged cells with none missing a throughput sample, the endpoint invariant on 104 samples, four clean-stage SLO cells, no drowned cell, no in-cell wedge; capacity 8/8 except frp 3/8. It was measured on the withdrawn line, which this history does not contain, so the gate is evidence about that tree: the record is re-measured on the commit the tag will name |
| `just bench run` product-only rehearsal (scale 0.2, 2026-12-13) | **green for the product arms**: capacity climbed to the declared 8 streams on control, `molehill` and `l3` (the `l3` arm failed to leave L3 earlier the same day, before the lease fix), half-close 65 536 bytes on all three, and the timeline's clean-stage p99 stayed in the 1.7–3.1 ms family; 87 samples. The peers are absent by design — the sweep that the record needs includes them, and this rehearsal is not a record |
| `just check` | **green** on this tree — the whole chain, pre-commit and pre-push: 482 lib tests (the five rule tests now build their switches as a value), all eleven test binaries, `integration_test` 24 of 24, clippy three times, ruff 0.17.7 and pyright clean, bench selfcheck 1 177 checks |
| `just tag-check` | **fails one line only, by design**: the record was measured on the withdrawn line, which this history does not contain, so the review refuses the tag until the sweep is re-run on the release commit. The notes are folded (`[Unreleased]` empty, one dated section), the working tree is clean, and **no `v1.0.0` tag exists** (§4.556) |
| `just interop` | **3 of 3** on this tree (archive §4.560) |
| `just powerset`, `cargo publish --dry-run --locked` | **green**; the packaged crate is 131 files and compiles (archive §4.560) |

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