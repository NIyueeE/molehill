## 0. Where to start right now (read this first)

> **State (2026-12-12).** **1.0.0 is not released, and its work sits on
> `feat/v1.0.0`.** The release was published at 05:47 UTC and withdrawn the same
> day at the human's request: the tag, the GitHub Release and the ten container
> versions are deleted, and crates.io never received it (§4.556). `main` still
> carries the merged line — rewinding it is refused by our own `cargo audit`, and
> the three shapes that choice can take are in §4.556 — while `feat/v1.0.0` runs
> ahead of it with documentation only, and **PR #9** is open for the human to
> merge from the PR view. **Merging and tagging are the human's acts**; no agent
> pushes to `main` on its own initiative again, and none re-creates the tag (§2).
>
> **The release evidence is done, and it still describes this tree.** The sweep
> was re-measured on the line: revision `v0.11.2-244-g5e0f3d8`, clean tree,
> fingerprint `62554af22f0922e8`, **170 triples**, 4 h 47 m, and `just bench gate`
> **PASS** without a baseline (108 staged cells, none without a throughput
> sample; the endpoint invariant on 104 samples; the SLO on four clean cells;
> capacity and drift). Since that revision every commit is docs, `assets/`,
> `benches/records/`, `.github/workflows/` or `githooks/` — `src`, `tests`,
> `Cargo.*` and `bench/src/bench` are unchanged, which is exactly the check
> `githooks/pre-tag` makes. The l3 arm is **29 of 29 cells green, all eighteen
> stages carrying a throughput sample** (§4.554), and the four short l3
> diagnostics are green.
>
> **Acceptance, one run, A/B with its own A/A twin** (§4 C): clean throughput
> **12.210 Gbit/s** against 8.470 with the move off (A/A 12.077, **+44.15 %**),
> CPU per carried Gbit **0.535 s** against 0.885 (**−39.52 %**), interactive p99
> 1.835 / 1.718 / 1.715 ms — 7 % above the twin, larger than the run's 5.4 %
> resolution, so the tail is **unresolved** rather than level — `rr-16` p99 7.31 /
> 6.95 / 6.88 ms inside that run's 11.2 % floor (no regression claimed), and
> `capacity` **8 of 8** with `slo_broken` 0 at L1-L8. Every row is a median over
> the measured rounds, warm-up excluded; `just bench report` prints these.
>
> **Against a pinned carrier, in the same rotation** (§4.546): the kernel carrier
> is 14 % faster (14.167 against 12.197 Gbit/s) and pays for it on the tail (p99
> 2.324 against 1.590 ms) and on cores (8.20 against 6.46), so under "latency,
> then throughput, then CPU" no single carrier dominates the default. The pool's
> **width** and its `4 -> 5 -> 6 -> 5 -> 6 -> 5` cycle are where the remaining
> throughput went.
>
> **What is still open.** The scheduler items in §4: a move needs four megabytes
> and a full second, so a slow-and-small cell (`loss5@tunnel`) never triggers one
> (§4 C's tail, §4 F); there is no continuous path-quality estimate (the rate and
> retransmit rules ship off, each refuted by its own A/B); the pool's churn is
> priced but not fixed. And the one that matters for a release: **a claim that
> answers nothing while both ends read it as healthy** (§4.552, §4.553) — bounded
> and repaired, **not explained**, which is why no long green run exists at a log
> level that does not itself distort the measurement.
>
> **Where the working record went.** The dated status log, the numbered rounds
> §4.510-§4.534 and the open problems A, D, E, G, H, I are in
> [`HANDOFF-archive.md`](HANDOFF-archive.md), numbers unchanged; the closed 1.0.0
> exploration followed them on 2026-12-12 (§8). §4 keeps the live questions and
> the decisions' current cost.

## 1. Current state

| fact | value |
|---|---|
| branch | `feat/v1.0.0`, clean tree, ahead of `main` by documentation commits only; **no `v1.0.0` tag** |
| pull request | **#9**, `feat/v1.0.0` -> `main`; the human merges it from the PR view, never an agent |
| version / dialect | `1.0.0`; wire **6.0**, unreleased — `SUPPORTED_PROTO_VERSIONS` is 6.0 alone |
| carrier | `mhd` by default with a TCP fallback; `MOLEHILL_DATA_CARRIER` pins one for a measurement |
| scheduling | per-service class into placement and the pool's mix; **a drain-point move is on by default**, `MOLEHILL_STREAM_MIGRATION=0` on both ends is the switch |
| release record | `benches/records/results-bench-v1.0.0.json`, measured at `5e0f3d8`; `just bench gate` **PASS** without a baseline (a re-baseline release: the record is the next baseline) |
| release notes | `## [1.0.0] - 2026-12-10`, exactly one dated section, `[Unreleased]` empty |
| acceptance | the paired run in §4 C: 12.210 against 8.470 Gbit/s, 0.535 against 0.885 s/Gbit, capacity 8 of 8; the tail unresolved at the run's own resolution |
| gates | `just check`, `just bench gate`, `just tag-check`; §7 says what each reported on this tree |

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

Three questions are live: B, C and F below. C is the carrier scheduler's record,
and it is now a summary: its first half was archived on 2026-12-10 into
[`HANDOFF-archive.md`](HANDOFF-archive.md) §4.535, and its full text — the
resolution, the acceptance run and the pinned-carrier rotation (§4.546) — went
with the rest of the closed exploration on 2026-12-12. The closed and superseded open problems are
also in the archive, each numbered as a new entry and summarised at the end of
this section: the seal floor (was A), the first bulk cell (was D), the auto
policy on an already-open workload (was E), the peers' own leg (was G), the
first record under the standard (was H), the transparent-path recovery (was I)
and its three follow-ups. The record of every question closed before this cycle
(§4.1-§4.382, the mhd engine's development, the L3 cycle, the mux and carrier
work) is in the archive with its numbers unchanged.

Current per-decision numbers live in `docs/benchmarks.md`; C carries the trade
they were read in.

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
`4 -> 5 -> 6 -> 5 -> 6 -> 5` inside one 63-second window and re-pairs each retired
tunnel's streams (§4.546).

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

### §4.546 The scheduler against a pinned carrier: what the 14 % is (2026-12-10)

Three arms in one rotation answer "should the pool have chosen the other carrier
for this traffic in the first place": the shipping default, the **same build with
`MOLEHILL_DATA_CARRIER=tcp`** (a forced carrier stands the policy down, so every
stream rides the kernel carrier), and the default again as the run's A/A twin.
`stage` / `cost` / `clean`, four rounds, `~/tmp/dec-clean.json`, fingerprint
`702f3fdc011c03fb`.

| cell, `clean` | default | kernel pinned | A/A |
|---|---|---|---|
| throughput | 12.197 Gbit/s | **14.167** | 12.282 |
| CPU per carried Gbit | **0.536 s** | 0.582 | 0.533 |
| interactive p99 | **1.590 ms** | 2.324 | 1.701 |
| cores used (mean over the window) | **6.46** | 8.20 | 6.47 |

The run's verdict is `directional`: each difference clears its materiality floor
and its interval excludes zero, but four rounds cannot reach the significance this
scatter needs (p 0.125 against alpha_eff 0.125). Pinning is 14 % faster and pays
46 % on the tail and 27 % on cores; against the datagram carrier alone (kill-switch
arm, 8.470 Gbit/s, p99 1.718 ms) the default is ahead on both axes at once.

`mhd` is not the explanation: in one 63-second window `clean` moved 93 GB, of
which the datagram lanes carried 0.7 GB, and at `loss1@tunnel` 8.8 MB of 24.5 GB
while re-sending 57 % and 61 % of their datagrams. The window's detail — per-tunnel
byte counts, the pool's growth cycle, both legs' windows — is
`HANDOFF-archive.md`, "Former §4.546".

### §4.547-§4.551 Fixed on the way here, in one place

Five entries, each with its full text in `HANDOFF-archive.md` under "The 1.0.0
line's closed exploration":

- **§4.547 the interop matrix could not start the released binary** — a test that
  wrote one config for both sides, so the previous release's binary refused a key
  the new one had renamed. Fixed by writing each side its own.
- **§4.548 the l3 arm's bulk holes (a rebuild storm)** — `offered` unreported read
  as silence, so a claim rebuilt itself repeatedly; and a hole nothing repaired
  held a reader. Fixed: no report is not silence, the budget is 30 s, the silence
  paths share one rebuild cooldown, and the verdict is logged at `DEBUG`.
- **§4.549 a rebuilt claim lost its lane to the allocator** — its emptiness is an
  artefact of the rebuild, so it is not a donor for 30 s (`ClaimLoad::fresh`).
- **§4.550 the 2026-12-11 sweep died in the instrument** — a failed sample is
  retried with a **fresh sink**, a harness-bound timeout counts as the
  instrument's, and a probe that times out is "not ready yet".
- **§4.551 SIGKILLed samples were the container's page cache** — the run's own
  artifacts pin the group's `memory.max`, and the largest process dies; the recipe
  now releases the page cache at **every stage** and every arm
  (`bench/src/bench/utils/pressure.py`), and a signalled sample writes `kill.txt`
  (the signal, the cgroup's `memory.events`, the parent's pid) so the next kill
  names its killer.

### §4.552 The l3 refusal: a claim that answers nothing while both ends read it as healthy (2026-12-11, mitigated; mechanism open)

The 2026-12-11 sweep lost two of the l3 arm's eighteen stages to `unable to
connect to server` — 135 s of connect timeouts each, while the same stages'
interactive, datagram and churn series ran normally. Read from the artifacts, it
is one contiguous **5 min 45 s** outage of one claim (`10.99.0.1:2402`), which
recovered at an unrelated rebuild at `07:12:46`:

```
stage            sample window        bulk sample
rate100_shallow  07:03:57 → 07:06:00  exit 0
loss1_rate100    07:07:01 → 07:09:17  exit 1   <- first timeout
jitter           07:10:19 → 07:12:34  exit 1   <- still failing
rtt100@tunnel    07:12:45 → 07:14:52  exit 0   <- recovered
```

Three readings narrowed it, and each is a fact about *invisibility*:

1. the visitor's SYN was **blackholed, not refused** (`Connection timed out`);
2. the tool knew nothing for five minutes: the client logged one line in the whole
   window, a lane handed from the bulk claim to the interactive one at exactly the
   stage boundary, then silence until the rebuild;
3. the repairs for the earlier stalls stayed silent, because the allocator's
   snapshot read the claim as healthy — one lane held, no flows, no shortfall.

The short diagnostic that holds those two conditions (`--profile l3-shaped`) ran
twice, **green every cell**: the shapes are the surface, not the cause.

**What the next run established, and what it did not.** The same schedule with
both daemons at `RUST_LOG=molehill=debug` did *not* reproduce the outage, and it
ruled out the first explanation: the 25 500 `l3 frame dropped with no lane` lines
are all `lane_absent=false` — the lane present and its queue full — which is the
hub's 128-batch queue working as designed on healthy bulk stages. What it *did*
establish is the state the outage needs: a carrier lane that holds **1.2 GB** and
puts no stream packet on the wire for **19 s** (`none_reason="no eligible
stream"`), and one that starves for **67 s** while a single stream shows
**14 167 453** retransmissions and the application's last 13 KiB never reaches the
wire. Both accept writes and answer keepalives throughout, so every signal the
claim has says "healthy".

Two invariants now hold whatever the mechanism was (§4.555's commit `76e4225`):

1. **`mhd` ends a lane whose acknowledged byte prefix has not moved for fifteen
   seconds** while it holds bytes (`STALL_DEAD_AFTER`), so the pool replaces it.
   The *prefix*, not "nothing was sent": the 67 s lane was emitting repairs the
   whole time. Blocked on the peer's credit is excluded — that is the far end's
   reader and a fresh lane inherits it. Fifteen is above the twelve this carrier
   has been measured to recover a real stall in, below the twenty after which the
   peer is called gone (which it cannot be: it answers keepalives). In the run
   that measured it, one lane passed fifteen seconds and no other reached 204 ms.
2. **The claim's silence verdict counts refused frames**, not only accepted ones:
   `fed` stops moving exactly while a full queue refuses, so the verdict could not
   be reached in the state it exists for.

### §4.553 The claim that answers nothing reproduces at debug, and the diagnostic's rate is not the sweep's (2026-12-11, open)

A second and third diagnostic run of the release timeline (`--profile full
--scenarios timeline --arms l3`, both daemons at debug, one round) lost cells in
**five of eighteen** stages on the third: `loss5`, `rate20`, `mtu1280@tunnel`,
`rate100_shallow@tunnel` and an instrument death on `jitter`. Four facts from it:

- the per-frame trace settles what the failure is not: claim 2402 carried **10,
  2, 0** frames a minute through `loss5` and **18, 2, 6** through `rate20`,
  against **640 324** in the stage before and **132 512-331 439** after — so the
  claim carried nothing at all for two minutes and then resumed, rather than
  serving what it held and refusing the rest;
- `l3 device frame unclaimed` fired **25** times for that claim in the whole run,
  not the thousands a refusal would produce; no TUN reader died; no drain was in
  force;
- the two errors name the two halves: `unable to connect to server` (the control
  connection timing out) and `unable to connect stream` (control established,
  data stream timing out), and both ends placed only **three** of the five
  connections an `iperf3 -P 4` run opens, in equal number.

**The rate is not a measurement.** That run took 1 h 47 m against the schedule's
~55 min, and the per-stage cache release fired with the group at **13 311 MiB of
13 312** by its last stage: `RUST_LOG=molehill=debug` writes ~500 MB a stage,
which is more than the container absorbs between stages. A daemon starved by its
own logging is a different experiment from the one the sweep runs, so **five of
eighteen may not be quoted as a failure rate** — the INFO-level sweep's two are
the number, and the current build has none.

**The instrument for the next attempt exists already and costs nothing.**
`spawn_stats_reporter` prints, once a second at **`INFO`** and gated only on
`MOLEHILL_MHD_STATS=1`, the per-end `forwarded` and
`dropped(not_ip, malformed, unclaimed, no_channel)`, the read/write/queue gaps and
the offered rate. Run the eighteen-stage diagnostic at that setting and the column
that stops names the owner: `malformed` climbing is a frame that never parsed;
`unclaimed` is no live slot or no claim in the table; `no_channel` with
`lane_absent=false` is the lane's queue; `forwarded` frozen while
`offered_per_s > 0` is read-and-lost inside; a large `read_gap_max_ms` is the
device no longer handing frames over, and the owner is the kernel or the routing
rather than this tool. The command is §7's, with `--binary ~/tmp/arm-l3-stats`.

### §4.554 The release sweep's l3 arm is clean, and the old record's holes are gone (2026-12-11)

The release sweep (`--profile sweep`, INFO, six arms, measured at
`v0.11.2-244-g5e0f3d8`) ran its `l3` arm to **29 of 29 cells green**: the eighteen
stages, the drift cell, nine capacity cells and half-close. The number that
matters is not "green" but that **every stage carried a throughput sample**, which
the previous record's l3 arm could not say:

| cell | old record (`b7a8f59`) | this run (`5e0f3d8`) |
|---|---|---|
| `loss5@tunnel` | **no sample** | 0.01 Gbit/s |
| `udp_throttled@tunnel` | **no sample** | 22.45 Gbit/s |
| `udp_rtt_p99_ms` available | 2 of 18 stages | 16 of 18 stages |
| stages with a bulk sample | 16 of 18 | **18 of 18** |

**One cell used the one retry the method allows**: `udp_throttled@tunnel`'s first
attempt hit the harness bound at 286 s and its post-failure dial probe answered
nothing; the retry carried 22.45 Gbit/s at 0 % UDP loss and p99 4.0 ms, and
`retried_after` keeps the first reason in the cell's evidence. One retried cell in
eighteen stages is a weaker claim than none and is reported as such.

**The four short l3 diagnostics are green on the release binary** (`l3-stall` 5/5,
`l3-pair` 8/8, `l3-jitter` 5/5, `l3-shaped` 5/5, INFO, one round each). They are
the profiles this defect's history was built on, so this is the regression check,
not a second measurement.

**What this does not settle**: §4.552's mechanism. Three readings survive — the two
repairs above, the earlier ones (`379141d`, `6a74e3b`), or the alignment being
rarer than one sweep — and one INFO run cannot separate them.

### §4.555 Four release-tooling defects, all fixed (2026-12-11 .. 2026-12-12)

Publishing 1.0.0 failed four times before it produced a release, each failure a
defect in this repository rather than in the product. Full texts are in
`HANDOFF-archive.md`; the fixes are in the tree and the reasons are worth carrying:

1. **the changelog extractor raced its own reader.** `githooks/changelog-notes`
   piped the CHANGELOG into an `awk` that stops at the end of the section; the
   writer's EPIPE is a failed pipeline under `pipefail`, and whether it happens
   depends only on how much the pipe buffer absorbed — it passed locally and
   failed on the runner. **No `awk` in that file is fed through a pipe now**
   (here-strings, so an early `exit` truncates a string). A local pass of a hook
   proves nothing about a runner when the hook has a short-lived reader.
2. **the macOS arm64 second attempt never fired.** A stranded job reports
   `cancelled` on itself and `skipped` to its dependants; the leg accepted only
   the first spelling. It now accepts both.
3. **the publish jobs ran only when the arm64 retry ran.** A job with `needs` gets
   the implicit `success()` over every **transitive** need, so a skipped retry leg
   silently skipped `Create GitHub Release`, `Publish to GHCR` and
   `Publish to crates.io` — a release whose arm64 build worked first time
   published nothing. All three now say `if: always() && needs.artifacts.result ==
   'success'`, and `every artifact built` echoes `toJSON(needs)`.
4. **the crates.io lookup sent no `User-Agent`.** crates.io answers 403 to an API
   request that does not identify itself (verified: 403 bare, 404 with one), so
   the step whose job is to ask before publishing could never succeed.

### §4.556 The 1.0.0 release was withdrawn the same day, and half the rollback is blocked (2026-12-12, open)

`v1.0.0` was tagged on `6034bbe` and published at **05:47 UTC**: the GitHub
Release with eleven assets (ten platform archives plus `SHA256SUMS`) and the GHCR
image. Within hours the human asked for a **full rollback** — main rewind, tag,
GitHub Release, GHCR package. What that came to:

| step | state |
|---|---|
| GitHub Release | **deleted** (`gh release delete v1.0.0`; the release list shows v0.11.2 as latest again) |
| tag `v1.0.0` | **deleted** locally and on the remote (the deletion push ran the full chain) |
| local backup | branch `backup/v1.0.0-released-2026-12-12`, a 130 MB `--all` bundle and a refs snapshot under `~/tmp/`, taken **before** anything was removed |
| crates.io | never published (`cargo publish` was refused with `403 Forbidden: authentication failed`; `CRATES_IO_API_TOKEN` is stale) |
| **`main` rewind** | **blocked** — see below |
| **GHCR package versions** | **deleted** (ten versions from the two attempts; see below) |

**Why the rewind is blocked, and why it should not be forced.** The pre-merge main
was `663c972`, and `cargo audit` on *that* tree reports **5 vulnerabilities**:
RUSTSEC-2026-0620 (`curve25519-dalek` 4.1.3), RUSTSEC-2026-0626 (`snow` 0.10.0)
and RUSTSEC-2026-0649/0650/0659 (`serde_json` 1.0.154) — every one of them fixed
by this release's dependency work, which is why the *current* tree audits clean.
`git push --force-with-lease origin main 663c972` was refused by
`githooks/pre-push` for exactly that reason: it would put five known advisories
back on main. Bypassing takes `--no-verify`, which `AGENTS.md` §4 forbids, so the
choice is the human's and it has three shapes: keep main merged (the branch tip,
no tag, no release), rewind **and** backport the dependency bumps so main is not
vulnerable, or rewind with an explicit waiver. Nothing else about the tree differs
between them.

**How the final merge is to be done (asked 2026-12-12).** Yes — "the branch's
content wins" needs neither a force-push nor `--no-verify`: make the merge
commit's tree the branch's tree.

```sh
git checkout main
git merge --no-commit --no-ff feat/v1.0.0 || true
git checkout feat/v1.0.0 -- .        # the branch's tree, wholesale
git commit -m "Merge branch 'feat/v1.0.0': the 1.0.0 line"
```

Three variants, and the difference is what happens to anything main picked up in
the meantime:

- **take the branch's tree** (above): main's interim commits stay in history but
  vanish from the content. A security patch merged to main meanwhile is silently
  dropped — that is the cost of a true overwrite.
- **merge main into the branch first, then let main fast-forward**: every file
  the branch touched is the branch's, and nothing on main is lost. Prefer this
  whenever main has moved.
- **rebase the branch onto main, then fast-forward**: same content, cleaner
  history, but it rewrites commits that are already pushed.

Today the question is moot: `main` is an **ancestor** of `feat/v1.0.0` and has no
commit the branch lacks, so the merge is a fast-forward and there is nothing to
overwrite. The policy only bites if main moves before the final merge.

**The GHCR versions, and what deleting them cost.** The two attempts left **ten**
versions in `ghcr.io/niyueee/molehill` (each was a multi-arch index plus its four
platform manifests), of which only the index carried tags; all ten were created
2026-12-12 and all ten are now deleted, with `v0.11.2` and older untouched. The
`gh` token had no `read:packages`/`delete:packages`, so the owner ran
`gh auth refresh -h github.com -s read:packages,delete:packages` through the device
flow first. **One side effect: `latest` is now unset.** `release.yml` pushes
`latest` beside the ref tag, so the 1.0.0 push had moved `latest` onto the version
that was just removed; v0.11.2's own version only ever carried `v0.11.2`, and the
packages API cannot re-point a tag onto an existing version. `latest` comes back
with the next real release, or with a manifest copy pushed by a token that also
has `write:packages` — neither is worth doing for a withdrawn release.

### §4.557 Every dependency moved to its newest release, majors included (2026-12-12)

The tree had 17 root dependencies with a compatible update available, three of them
behind a **major** (`notify` 8, `parking_lot` 0.12, `nix` 0.31), and the lockfile
still pinned `ecdsa 0.17.0` — yanked upstream, and the only thing `cargo audit`
had to say. The human's instruction was to leave no technical debt, so all of it
moved in one pass, and the whole chain re-verified:

| surface | before → after |
|---|---|
| Rust roots | `backon` 1.6→1.7, `pin-project` 1.1.13→1.2.0, `tun-rs` 2.8.12→2.8.21, `vergen`/`vergen-gitcl` 10.0.2→10.1.0, `libc` 0.2.189→0.2.191, `nix` 0.31.3→**0.32.0**, `notify` 8.2→**9.0**, `parking_lot` 0.12.5→**0.13.0**; the rest of the graph (`tokio` 1.54.2, `clap` 4.6.10, `anyhow` 1.0.105, `rand` 0.10.5, …) moved inside its requirements |
| lockfile | `ecdsa` 0.17.0 → **0.17.1** (not yanked), `chacha20` 0.10.2, `wit-bindgen` and the `windows_*` 0.53 tail pruned |
| `deny.toml` | the `chacha20@0.10.1` advisory waiver **deleted** — it had gone stale (`yanked-not-detected` on every run: the tree resolves 0.10.2, which is not yanked); `BSL-1.0` **allowed**, because `notify` 9 brings `xxhash-rust` 0.8.21 under it (permissive, OSI-approved, GPL-compatible, notice-only obligation) |
| bench python | `uv lock --upgrade`: `numpy` 2.5.5, `matplotlib`'s `python-dateutil` 4.0.0 (+`tzdata`, −`six`), 18 packages, lock consistent |
| GitHub Actions | 10 pins refreshed by SHA to their newest release — `upload-artifact` v7.0.2, `download-artifact` v8.0.2, `rust-cache` v2.9.3, **`setup-uv` v5 → v10.4.2**, `install-action` v2.91.0, the three `docker/*` v7.4.0/v4.8.0/v4.4.1, `ghaction-upx` v4.1.0, and `dtolnay/rust-toolchain` to the current `stable` head; `checkout` v7.0.1 and `setup-just` v4 were already newest |

**Why this is safe to claim.** `just check` green end to end (three clippy passes,
the serial suite, audit, deny, outdated, ruff, pyright, the bench selfcheck),
`just powerset` green (**every feature combination**, which is where a major bump
usually bites), `just interop` 3 of 3, and **`just l3-accept` 16 PASS / 0 FAIL** —
the last one matters because `nix` and `tun-rs` are exactly the TUN and socket-option
path it exercises. `cargo outdated --root-deps-only` now prints "All dependencies
are up to date"; `cargo audit` has nothing to report; `cargo deny check` is
`advisories ok, bans ok, licenses ok, sources ok` with only duplicate-version
warnings (`multiple-versions = "warn"`, informational).

**One flake, and it was not a flake-free suite.** The first push of this commit set
was refused by `githooks/pre-push` with `test failed … --test integration_test`, and
a clean re-run of the same suite on the same tree read **23 passed in 143 s** — but
"it passed the second time" is not a diagnosis, and the CI run for the same commit
then failed in the same test for the same reason. §4.558 has the two occurrences, the
fix, and what is still unproven.

**What it costs the release.** `Cargo.lock`, `Cargo.toml` and `deny.toml` are all
inside the set `githooks/pre-tag` compares against the record's revision, so the
sweep the human is about to re-run **must** be measured on this commit or later —
the same caveat the two doc-side commits carried. No behaviour changed: no public
API, no default, no wire byte. `notify` 9 changed its own internals (`xxhash-rust`)
and `nix` 0.32 its feature names, not this crate's calls.

### §4.558 A striped visitor is truncated at a carrier move, and the client's consent is a coin flip (2026-12-12, one race fixed; the fault that breaks a stripe is open)

**Symptom.** `striped_data_channels` fails with `echo service closed after N/8388608
bytes`: the visitor's own TCP connection is closed mid-transfer, and the test's reader
sees a clean EOF. Three occurrences, all in CI, all on that one test:

| run | commit | platform | bytes delivered | chain |
|---|---|---|---|---|
| [48680381770](https://github.com/NIYueeE/molehill/actions/runs/48680381770) | `379141d0` | macOS arm64 | 6 127 616 | red |
| [48960700137](https://github.com/NIYueeE/molehill/actions/runs/48960700137) | `5b0aae6` | ubuntu | 1 004 032 | red |
| [48966886827](https://github.com/NIYueeE/molehill/actions/runs/48966886827) | `7ef01d2` | macOS arm64 | 4 980 736 | red |

Three in roughly twenty chain runs, and **never** on this project's local box (§ below).
The count is wherever the reply had got to, not a byte threshold. The third sighting
came *after* the consent-tie fix below, so that fix is not what these sightings are,
and it also settled what they are not: the pool snapshot the failure line now carries
reads `carrier moves: 1` — the move **completed** and the cut happened afterwards, on
the **continuation** pairing, with the pool at `size 6 / count 4`, four `mhd` tunnels
each holding one stripe, two idle `tcp` spares and `shrinks: 0`. So the visitor's
socket was closed by the second group (whose `hand_back` is false by construction: a
continuation is allowed one move), not by the consent step.

**What is fixed.** `pair_striped_group`'s offer wait was an unbiased `tokio::select!`
over `control.peer_done` and the group's own `task`. Those two are ready together
whenever the runtime does not poll the waiter between the client's consent and the
group's last teardown step — the drain is milliseconds, a loaded runner adds more —
and the pick between ready arms is random. The `task` arm answers "the offer was
declined" and returns, dropping `control.halves`; but `hand_back` was set **before**
the offer, so on a consented move the visitor's socket is already sitting in that
oneshot, and dropping it closes a live connection. `biased;` puts `peer_done` first,
so a taken move always reaches the halves; a declined offer (peer never stops) still
ends on the `task` arm and still leaves the visitor where it was. This is a defect by
construction, not a guess: the file's own rules say a moved socket is never dropped
(`src/stripe.rs`) and the offer is never abandoned (`src/core/server.rs`).

**What is open, stated plainly.** The pipe that *breaks* is still unidentified. A
visitor is truncated only when a stripe dies mid-frame (`StripeEvent::Broken`), or when
a direction errored so `send_clean && recv_clean` fails and the halves are withheld;
either way the socket is gone and returning `Ok(false)` is the honest outcome. In a
consented move, neither end cuts a frame — the client stops at a frame boundary and
the server stops after the consent — so the break needs a fault from below: a tunnel
removed under a carrying stripe, a carrier resize, or a lost datagram on an `mhd` lane.
Note that the third sighting's pool shape puts the continuation's four stripes back on
the **datagram** carrier while two kernel spares sat idle, which is the opposite of
what the class proof had just grown them for; that is a fact about the cut, not yet a
cause. None of this was caught locally, because the failure did not reproduce here:

- **~100 runs of the striped scenario alone**: plain (30), 64 MiB payload (5), pinned to
  one core with a burner (20), 1 ms of `netem` delay on `lo` (12), frozen 120 ms out of
  every 220 ms with `SIGSTOP`/`SIGCONT` (22) — all green;
- **eight runs of the whole integration binary** (four with the move's own `debug!`
  lines on) — all green;
- full-suite runs: one on 16 CPU burners, one pinned to a single core, and the two
  pre-push runs of `cargo test --quiet -- --test-threads=1` — green.

So the ordering race is fixed and the fault is not. **The next occurrence is now
diagnosable from the CI log alone**: `init()` in `tests/integration_test.rs` keeps
`molehill_rathole::stripe`, `::core::server` and `::core::client` at `debug` (the
striped scenario's log grows 4 KB → 59 KB, the whole binary 300 KB → 1 MB), and
`read_bulk_echo` prints the carrier-move count and the live pool shapes. Read a red run
as: `stripe receive ended` / `stripe group ended` (`stopped`, `send_clean`,
`recv_clean`), `stripe send direction failed`, `stripe group broke`, and the `carrier
move:` lines — the first of those that appears names the path. `MOLEHILL_STREAM_MIGRATION=0`
still isolates the move from everything else if a bisect is wanted. CI on `bf27a7d` is
green ([48969707857](https://github.com/NIYueeE/molehill/actions/runs/48969707857)),
which is luck of the draw and not a pass.

### Archive pointers (the text is in `HANDOFF-archive.md`; numbers continue the record)

- **The 1.0.0 line's closed exploration (moved 2026-12-12).** Everything §3 and
  §4 no longer carry: the superseded `c8b8e6f` baseline, **§4 C** in full, the
  whole of **§4.546**, **§4.547-§4.551**, **§4.555** and §5's plan history. Read
  it there before re-deriving anything.
- **§4.535 — former §4 C, first half (2026-12-06 to 2026-12-08).** The 19 % drift
  of the pre-move policy; the bounded wedge and the picker defect it exposed; the
  bulk-free tunnel a conversational open now prefers; the scheduler line closed
  out by four measurements, none of which beat the default; the 2026-12-07
  acceptance record; the peer-driven drain, reverted; the instrument work that
  followed. Verdict: no change to the *choice* could be proved to pay.
- **§4.536 — former §4 A, the seal floor (historical).** The lane cipher costs
  **0.78 s** of CPU per carried Gbit where the record layer's 32 KiB records cost
  **0.51**, and on a clean path that is the whole of mhd's **79 %** of the kernel
  carrier's bulk; every namable cause was measured and dismissed, leaving context
  (an opening: a seal on its own task, pass under 0.6 s/Gbit). Not worth a round
  on this tree — `mhd` carries the tail, not the bytes.
- **§4.537 — former §4 D, the first bulk cell (62 %).** On the plan's two-cell
  criterion the automatic session read **62 %** of the kernel carrier in
  `bulk-1` and **81 %** in `bulk-n`, because the class arrives after the streams
  opened and a running stream was never moved. The decision recorded was **no
  prior**. Superseded by the move in C's second half.
- **§4.538 — former §4 E, the automatic policy on an already-open workload.** It
  converged end to end (three "adding one tunnel on the short carrier", one "the
  mix converged", 36 and 31 placements, no fallbacks) and changed nothing, for
  D's reason. Superseded by the move.
- **§4.539 — former §4 G, the peers' own leg.** Every staged table put the
  impairment on the **visitor** leg, the hop no tool owns, so the shaped stages
  tied; `--condition-leg tunnel` moved the same condition onto the hop the tool
  does own and the ranking changed with the leg. It leaves the criterion the
  benchmarks page now applies to such a table.
- **§4.540 — former §4 H, the first record under the 定型 bench, and its merge
  checklist.** Superseded by `p3330`, the installed release record; kept for the
  method change and the publishing incident.
- **§4.541 — former §4 I, the transparent-path recovery thread, closed by
  `p3330`.** A six-arm release run was red on the gate with **13** failures, all
  `l3`; the thread ends with the transparent path trusted again.
- **§4.542 — former §4 I.1, the release run after the fix and its four
  papercuts (2026-11-26).** All four closed and pinned by checks on the harness;
  the release path still waited on the product fix the run exposed.
- **§4.543 — former §4 I.2, the wandering wedge as one defect (2026-11-29).** A
  lane's backlog outliving the path it was measured on, then two kept fixes (the
  mix target debounced for 500 ms, a rebuilt service ignoring drop reports for
  two seconds), then a green `p3330`.
- **§4.544 — former §4 I.3, the advisory that blocked the release gate
  (resolved 2026-11-30).** `RUSTSEC-2026-0620` failed `just check`, and therefore
  the push; the entry lists the three paths a human could choose.
- **§4.545 — former §1, the cost gate of 2026-10-27 and the release-state table
  of 2026-12-03.** The only `cpu_s_per_gbit` measurement of the pre-swap tree
  (§5's phase 6 is judged on that metric), plus the long form of the plan-file
  authority rule, which §1 now states in three lines.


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
- **A diagnostic of the l3 arm** — one hour, and the one this project's open
  defect is measured with:
  `just bench run --profile full --scenarios timeline --arms l3 --rounds 1 --warmup-rounds 0 --no-aa --binary ~/tmp/arm-l3-stats --out ~/tmp/l3.json --force`,
  where that wrapper is `exec env MOLEHILL_MHD_STATS=1 target/release/molehill "$@"`.
  `MOLEHILL_MHD_STATS=1` prints the per-end drop breakdown once a second at
  **`INFO`** and costs nothing measurable (§4.553). For a *trace* instead, use
  `RUST_LOG=molehill=debug` — knowing that it writes ~500 MB a stage and that a
  daemon starved by its own logging is not the same experiment.
- `just interop`, `just l3-accept` — dialect refusal and the L3 acceptance run.

**Current gate evidence**

| gate | result |
|---|---|
| `just bench gate benches/records/results-bench-v1.0.0.json` | **PASS** without a baseline: 170 triples, 108 staged cells with none missing a throughput sample, the endpoint invariant on 104 samples, four clean-stage SLO cells, no drowned cell, no in-cell wedge; capacity 8/8 except frp 3/8. Measured at `5e0f3d8`; every later commit is docs, assets, records, workflows or hooks |
| `just check` | **green** on `feat/v1.0.0` at this commit |
| `just tag-check` | **no `v1.0.0` tag exists**, by the human's decision on 2026-12-12 (§4.556) |
| `just interop` | **3 of 3** on this tree |

**Host and harness traps (each cost real time)**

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

`HANDOFF-archive.md` holds the research record. Enter it by topic, not by date.

| topic | what is there |
|---|---|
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

Entry point for a specific question: `grep '^## ' HANDOFF-archive.md`, then read
that section's first paragraphs — each opens with what was asked and what the
measurement answered.
