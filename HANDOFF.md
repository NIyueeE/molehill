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
> **The release evidence no longer describes this tree, so it is re-measured
> before the tag.** The record is revision `v0.11.2-244-g5e0f3d8`, clean tree,
> fingerprint `62554af22f0922e8`, **170 triples**, 4 h 47 m, and `just bench gate`
> **PASS** without a baseline (108 staged cells, none without a throughput
> sample; the endpoint invariant on 104 samples; the SLO on four clean cells;
> capacity and drift). Since that revision the line moved inside the paths
> `githooks/pre-tag` compares — dependency majors, the `mhd` socket-buffer
> read-back, the carrier move's consent fix and the suite's log filter — so the
> record is evidence about the previous tree, and **the human's re-run is what
> the tag is judged on**. The l3 arm of that record is 29 of 29 cells green with
> all eighteen stages carrying a sample (§4.554, archived).
>
> **Acceptance and the carrier trade** are §4 C's record and
> [`docs/benchmarks.md`](docs/benchmarks.md)'s tables — the numbers live there and
> not here: the move against its own kill switch, the same build pinned to the
> kernel carrier, and the acceptance run, each with its measured floor beside it.
> `just bench report` prints every one of them from the record.
>
> **What is still open.** The scheduler items in §4: a move needs four megabytes
> and a full second, so a slow-and-small cell (`loss5@tunnel`) never triggers one
> (§4 C's tail, §4 F); there is no continuous path-quality estimate (the rate and
> retransmit rules ship off, each refuted by its own A/B); the pool's churn is
> priced but not fixed. A claim that answers nothing while both ends read it as
> healthy is bounded and repaired, **not explained** (§4.552, §4.553). The
> truncation that blocked this release is **fixed** (§4.558: the ended group held
> its source half behind a destination write that could not finish — a deadlock on
> any request/response backend, found from the fourth CI sighting). Of the
> withdrawn release's rollback, only **GHCR `:latest`** is still missing, and the
> next real release restores it (§4.556).
>
> **The confirmation run then found a second, quieter loss, and it is fixed too.**
> A move that fired while a group's destination was backed up could drop every
> frame its stripe readers had already queued (65 536 bytes in that run, clean
> EOFs, no deadlock — §4.559): the receive direction ended on "the readers are
> gone" while the queue still held frames. Both tests are in the chain now.
>
> **The tree's own evidence is fresh (2026-12-13, §4.560).** `just check` green,
> the striped pair 15 of 15 runs, `just powerset`, `cargo publish --dry-run
> --locked`, `just interop` 3 of 3, and CI `48996451067` green on `c792be0` across
> the whole matrix. No product behaviour changed in that round: the three
> scheduler gaps stay as priced boundaries, and §4.560 says why attempting one
> without its measurement was refused. One cost in the record was wrong and is
> corrected there (§4.546).
>
> **Where the working record went.** The dated status log, the numbered rounds
> §4.510-§4.534 and the open problems A, D, E, G, H, I are in
> [`HANDOFF-archive.md`](HANDOFF-archive.md), numbers unchanged; the closed 1.0.0
> exploration followed them on 2026-12-12 (§8). §4 keeps the live questions and
> the decisions' current cost.

## 1. Current state

| fact | value |
|---|---|
| branch | `feat/v1.0.0`, clean tree, **code commits beyond `main`** (dependency majors, the `mhd` buffer read-back, the move's consent fix, the suite's log filter); **no `v1.0.0` tag** |
| pull request | **#9**, `feat/v1.0.0` -> `main`; the human merges it from the PR view, never an agent |
| version / dialect | `1.0.0`; wire **6.0**, unreleased — `SUPPORTED_PROTO_VERSIONS` is 6.0 alone |
| carrier | `mhd` by default with a TCP fallback; `MOLEHILL_DATA_CARRIER` pins one for a measurement |
| scheduling | per-service class into placement and the pool's mix; **a drain-point move is on by default**, `MOLEHILL_STREAM_MIGRATION=0` on both ends is the switch |
| release record | `benches/records/results-bench-v1.0.0.json`, measured at `5e0f3d8`; `just bench gate` **PASS** without a baseline. **Stale relative to this tree** (`src`, `tests`, `Cargo.*` moved since), so the human's re-run replaces it before the tag |
| release notes | `## [1.0.0] - 2026-12-10`, exactly one dated section, `[Unreleased]` empty. The date is the day the tag is cut, so it moves with the human's re-tag (AGENTS.md §5); `pre-tag` does not check the day, so this is a review item, not a gate |
| acceptance | the paired run in §4 C: 12.210 against 8.470 Gbit/s, 0.535 against 0.885 s/Gbit, capacity 8 of 8; the tail unresolved at the run's own resolution |
| gates | `just check`, `just bench gate`, `just tag-check`; §7 says what each reported on this tree |
| open, blocking the tag | **§4.562 is fixed in the tree; the matrix has to prove it in the field.** The macOS arm64 leg lost 2 760 704 bytes of an 8 388 608-byte echo because the carrier retired a stripe stream while its reader was behind: `Conn::settle` decided "finished" on the two `fin`s and this end's send side, and an acknowledgement means the bytes arrived, not that they were read — the stream left the table at the peer's `fin`, the group called the truncated receive direction clean, and the re-pair carried the rest. Two lines of rule close it, with a unit test that fails on the old code (§4.562). The entry's first reading — "the re-pair hands the visitor a group whose channels carry nothing" — is **withdrawn**: every line it rested on is what a healthy re-pair looks like, and the arithmetic closes exactly on the old group's untaken tail. Until a whole matrix run passes with the fix on the macOS leg (the only place it reproduces, about one run in five), the tag stays the human's, and §4.556's rollback has only GHCR `:latest` left |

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

Three numbered entries closed on 2026-12-12 and moved to the archive with their
numbers unchanged (§4.554, §4.555, §4.557); what stays below is B, C, F and the
entries whose mechanism is still open.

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

**The cycle's cost, corrected on 2026-12-13.** The window's `4 -> 5 -> 6 -> 5 ->
6 -> 5` was written up as a cycle whose retirements re-paired the streams they
held, and that is wrong: the claim is withdrawn from §3, from `CHANGELOG.md` and
from `docs/benchmarks.md` (both languages). A mix retirement (`trim_step`) removes
a tunnel only when it holds no stream, no reserved open and no pinned UDP peer,
and the handover's own drain has the same emptiness gate — "nothing that is
carrying traffic is ever removed". What the cycle spends is **dials**: one size
change per 50 ms maintenance tick, bounded at `count + SPARE_MAX`, ending when the
stable mix is reached or when no idle tunnel of the over-represented carrier
exists — which is how a window can end one over its count with a kernel tunnel
idle, by design and not as a leak. Reproduced locally on 2026-12-12, from the
integration suite's stalled-reader scenario with `MOLEHILL_POOL_STATS=1`: the walk
from an all-datagram pool at `count = 4` to the stable mix `(1, 3)` is **six size
changes — three kernel dials and three idle retirements — inside half a second**,
which is the minimum the arithmetic implies for that change of mix, and it stopped
there. The cost this still leaves is the three dials per convergence, and the
retirement of a lane that has just been proven to hold nothing.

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


### §4.558 A striped visitor truncated at a carrier move: the ended group held its source half behind a destination write that could not finish (2026-12-12, fixed)

**Symptom.** `striped_data_channels` fails with `echo service closed after N/8388608
bytes`: the visitor's own TCP connection is closed mid-transfer, and the test's reader
sees a clean EOF. Four occurrences, all in CI, all on that one test:

| run | commit | platform | bytes delivered | chain |
|---|---|---|---|---|
| [48680381770](https://github.com/NIYueeE/molehill/actions/runs/48680381770) | `379141d0` | macOS arm64 | 6 127 616 | red |
| [48960700137](https://github.com/NIYueeE/molehill/actions/runs/48960700137) | `5b0aae6` | ubuntu | 1 004 032 | red |
| [48966886827](https://github.com/NIYueeE/molehill/actions/runs/48966886827) | `7ef01d2` | macOS arm64 | 4 980 736 | red |
| [48987461566](https://github.com/NIYueeE/molehill/actions/runs/48987461566) | `7bf8dab` | macOS arm64 | 5 472 256 | red |

Four in roughly twenty-five chain runs, and **never** on this project's local box (§
below). The count is wherever the reply had got to, not a byte threshold. In every
sighting the failure line's pool snapshot reads `carrier moves: 1`, so the move
**completed** and the cut happened afterwards, on the **continuation** pairing.

**The fourth sighting named it, because `63f574e` had put a line on each branch of the
hand-back.** Read in order (macOS arm64, `local=127.0.0.1:8080` is the client's echo
backend):

1. `prepare-to-move arrived group=111 running=true` — the client consented.
2. The client's **send** direction ended cleanly (`send direction finished frames=23
   bytes=720896`), and the server re-paired immediately (`the visitor is paired again
   so its class can place it`).
3. The client's stripes asked for the continuation and waited the whole 2 s budget:
   `carrier move: continuation lookup group=111 found=false`. **No `parked a
   continuation` line exists anywhere in that log, and no `stripe group ended` line for
   the client's old group either** — the group's receive direction never finished, so
   there was nothing to park.
4. The re-pair opened a **second** backend connection (`found=false` → `TcpStream::
   connect`), and the reply bytes still queued on the old one — up to 2.9 MB — were
   lost with it. The visitor's connection then ended at 5 472 256 bytes, and the
   keeper only reported `the group never handed its socket back: channel closed` at
   the test's teardown, 2.05 s after the consent.

**The defect, by construction.** `spawn_managed` handed its two halves back through
one `oneshot` that resolved only when **both** directions had ended, and the client
parked a continuation only when that pair arrived. But the receive direction's last
write can only finish if the far side of *that same connection* reads — and for a
request/response service (an echo, a proxy, anything that answers what it receives)
the far side stops reading the moment its own answers are not being taken. Its answers
were being taken by the group's **send** direction. So the order is a deadlock: the
send direction ends on the consent (`stop` at a frame boundary), the backend's replies
then have no reader, its socket buffer fills, it stops reading requests, the client's
receive direction parks inside `write_all` for ever — and the halves, which the mover
waits for, are held by that parked write. The load-bearing detail is that the client's
`stop` ends its **send** direction, and with it the only reader of the destination.

**The fix.** The source half is handed back the moment its send direction ends; the
destination half only once its receive direction has drained. `GroupControl` therefore
has `src_back` and `dest_back` instead of `halves`, and the client's continuation is a
struct whose `dest` is a `ClientDest` — the half, or the **promise** of it — so the
re-paired group starts on the read half alone and its own reading is what releases the
old group's parked write (the promise is walked by the write's own `poll_write`; a
promise that never resolves fails the write rather than hanging, and the group's idle
watchdog is what bounds that). The ordering is pinned by
`stripe::tests::a_move_frees_the_source_before_the_destination_has_drained`, which on
the old code could not pass at all: it holds a destination with no room for a frame,
ends the source, and requires the source half back while the destination is still
parked. `striped_data_channels_under_a_stalled_reader` keeps the end-to-end shape —
a visitor that does not read for its first 2.5 s, which is the state every sighting
was in when its move was offered.

**Why no local run ever caught it.** The deadlock needs the destination's write to be
parked at the instant the send direction ends, and that needs the whole stalled chain
— visitor socket, four `mhd` lanes, the backend connection, and the backend's own echo
— to hold at least the four megabytes that trigger the move before the visitor's
reader starts. Measured locally at the offer: 3.3 MB carried, so the move fires a
moment after the reader has drained everything and nothing is parked. The CI failure
carried 4.3 MB at its offer (the server's send had read 3 637 248 bytes while only
720 896 had been delivered to the visitor): macOS grants 6 291 456-byte socket buffers
there, which is enough chain. Raising this box's `net.ipv4.tcp_rmem`/`tcp_wmem` to
32 MB and re-running the same scenario on the **old** code still parked correctly —
the local echo backend answers faster than the offer can arrive — so the mechanism is
demonstrated at the unit level rather than by a local end-to-end run.

**The consent-tie fix that came before this (`7ef01d2`) was real and is kept.**
`pair_striped_group`'s offer wait was an unbiased `tokio::select!` over
`control.peer_done` and the group's own `task`, which are ready together whenever the
runtime does not poll the waiter between the client's consent and the group's last
teardown step; the `task` arm answers "the offer was declined" and returns, dropping
the halves a consented move had already handed back. `biased;` puts `peer_done` first.
It is a different defect from this one — the fourth sighting happened with that fix in
place — and it is worth keeping for the same reason: a taken move must never reach the
"declined" arm.

**What would falsify this.** The next red run's two keeper lines. If it reads
`parked a continuation` and still truncates, the parked connection was dropped
somewhere else and this entry is wrong; if it reads `the group never handed its socket
back` with `send_clean`/`recv_clean` true and no `stripe group ended` for that group,
the same deadlock is back under a different name.

**First confirmation (the run after the fix, `9d01238`).** The stalled-reader shape
was put into the suite and run on the same macOS arm64 runner: the client's send
direction ended at 15:52:04.128, `parked a continuation` was logged in the same
millisecond — **1.4 s before** the old receive direction finished at 05.560, where
the old code could not park at all — `continuation lookup found=true`, and the move
completed on both ends. That run still failed, by 65 536 bytes and for a different
reason: §4.559.

**What the sightings cost, and what is kept from the search.** None of the earlier
attempts found it, and the record is kept so nobody repeats them:

- **~100 runs of the striped scenario alone**: plain (30), 64 MiB payload (5), pinned to
  one core with a burner (20), 1 ms of `netem` delay on `lo` (12), frozen 120 ms out of
  every 220 ms with `SIGSTOP`/`SIGCONT` (22) — all green;
- **eight runs of the whole integration binary** (four with the move's own `debug!`
  lines on) — all green;
- **further shape-matching runs**: the CI failure's own pool shape reproduced by
  forcing the datagram carrier (`MOLEHILL_DATA_CARRIER=mhd`, twelve runs, the
  continuation on four `mhd` tunnels as in the snapshot) — green; the TCP side
  clamped to CI-sized autotuning (`net.ipv4.tcp_rmem`/`tcp_wmem`, ten runs) — green;
  1 % and 0.2 % loss on `lo` (twelve and six runs, the second with a 64 MiB payload
  so the continuation carried tens of megabytes) — green, and note that at 1 % the
  move is *declined* (re-send share above its threshold), which removes the path the
  cut needs;
- full-suite runs: one on 16 CPU burners, one pinned to a single core, and the two
  pre-push runs of `cargo test --quiet -- --test-threads=1` — green.

Three instruments came out of the search and stay: `init()` keeps
`molehill_rathole::stripe`, `::core::server` and `::core::client` at `debug` for the
integration suite (the striped scenario's log grows 4 KB → 59 KB, the whole binary
300 KB → 1 MB), the failure line carries the carrier-move count and the live pool
shapes, and the `mhd` carrier reads its socket buffers back
(`src/transport/mhd/pump.rs`, printed as `mhd socket buffers`) because a `setsockopt`
that succeeds is not a buffer that was granted — macOS returns 6 291 456 here where
32 MiB was asked for. That last one is what turned "the chain cannot hold four
megabytes" from a guess into the numbers in the paragraph above.

### §4.559 A backed-up group's receive direction ended with its readers' frames still queued (2026-12-12, fixed the same day; found by the §4.558 confirmation run)

**Symptom.** `striped_data_channels_under_a_stalled_reader` — the §4.558 shape, a
visitor that does not read for its first 2.5 s — fails on macOS arm64 with `echo
service closed after 8323072/8388608 bytes`, i.e. exactly **65 536 bytes = two
stripe frames** short, and *without* the truncation signature: the visitor's
connection ends at a clean EOF at the end of the transfer, not part way through it.
The run is
[48993750614](https://github.com/NIYueeE/molehill/actions/runs/48993750614)
(`5c39658`), job `build aarch64-apple-darwin`.

**What the log says.** One visitor, group 115, two moves' worth of pairs of groups:

| direction | produced (one end) | delivered (other end) | frames lost |
|---|---|---|---|
| visitor → backend (uplink) | 241 + 15 frames = 8 388 608 B | 239 + 15 frames = 8 323 072 B | **2 (65 536 B)** |
| backend → visitor (downlink) | 46 + 209 frames = 8 323 072 B | 46 + 209 frames = 8 323 072 B | 0 |

The two lost frames are the **tail of the old group's uplink**. Its send direction
ended at 15:52:04.128 with `frames=241`, the move drained and re-paired cleanly
(`the visitor is paired again` at 05.5329, `continuation lookup found=true` at
05.5367), and the client's receive direction for that group ended at 05.5600 having
delivered `frames=239 seen=239` — **no gap and no parked sequence**, with every
reader ending at a frame boundary. So the two frames were written by the send
direction and never seen by the peer: not a torn frame, not a withheld half, and not
a tunnel retire (the pool only grows, `grows: 2, shrinks: 0`, and the snapshot's
four `mhd` tunnels are `handover: None`).

**What was ruled out first, wrongly.** Not the move's teardown: this is the run that *confirms*
§4.558's fix — the continuation was parked at 04.128, **1.4 s before** the old
receive direction finished (05.560), which is exactly the early hand-back that
entry is about; both ends ended their groups `send_clean=true recv_clean=true`
`stopped=true` and the re-pair completed. So the bytes were not lost between the
send direction and the writes; the peer had them and did not deliver them.

**The defect.** `recv_loop` ended on `stop` **and** "the readers are gone"
(`rx.is_closed()`) once the reorder map was empty. `rx.is_closed()` says every
`StripeEvent` sender is dropped — the readers have exited — and says nothing about
the queue: an `mpsc` receiver yields its queued messages *after* it reports closed.
So a group that ended while the destination was still catching up dropped every
frame its readers had already handed over: the **tail**, with no gap, no parked
sequence and every reader ending at a frame boundary — which is exactly what made
the two lost frames look like a carrier fault. The queue is bounded by
`STRIPE_REORDER_QUEUE` (32 frames), so the loss is bounded by one queue, and it
needs two things at once: a move (which is what made `stop` true) and a backed-up
destination (which is what kept frames in the queue).

**The fix.** The receive direction now ends where it always should have — on
`rx.recv()` returning `None`, which is the channel closed **and drained** — and the
pre-check is gone. `stop` no longer ends the direction at all; it only decides
whether the destination is half-closed when the peer's close ends it. Two tests
hold it: `stripe::tests::a_group_that_ends_delivers_the_frames_its_readers_already_read`
(a destination with no room for a frame, three frames queued, then the peer's close
and the stop — the old code delivers one of three; the fix delivers all) and
`striped_data_channels_under_a_stalled_reader`, now in the chain rather than
ignored.

**Why it did not appear before.** The shipped `striped_data_channels` scenario
starts reading as soon as the group's placement is observed, so its destination is
never backed up when the move fires and the queue is empty at the end: it passed in
the same run (23 of 24 tests green).

### §4.560 The tree after the two fixes: what was verified, and why the scheduler was left alone (2026-12-13, agent round)

**What this round changed in the product: nothing.** The two decisions that were
open were whether to attempt the three scheduler gaps and who measures the release;
the human's answer was "decide yourself, be aggressive, do not run the sweep" —
this entry is the evidence that answer produced.

**Verified on this tree, every line from this session's own output.**

| check | result |
|---|---|
| `just check` | **green**, exit 0: 476 lib tests (475 passed, 1 ignored diagnostic) and all twelve test binaries, `integration_test` 25 of 25 |
| the striped pair, repeated | `striped_data_channels` and `_under_a_stalled_reader`: **15 of 15 runs**, 30 executions, no truncation and no stall |
| `just powerset` | **green** — both steps of CI's `features` job; the `dead_code`/`unused_variables` warnings under partial feature sets are the usual cfg artefacts (the field and the two methods each have a reader in a combination that build excludes) |
| `cargo publish --dry-run --locked` | **passes**: 131 files, 3.2 MiB packed (860 KiB compressed), and the packaged crate compiles |
| `just interop` | **3 of 3** |
| CI, `c792be0` | run `48996451067`: the whole matrix green, macOS arm64 included |
| `just tag-check` | **fails exactly one line, by design**: "measured at `v0.11.2-244-g5e0f3d8`, but code changed since" — the record is older than the tree, and the human's re-run replaces it. Every other item in the review passes |

**One scenario was written and taken out again, and why it matters.** `a stall that
starts midway` — park the visitor's read side after six of the eight megabytes
rather than before the first one — fires the move where the shipped pair often
cannot (`migrations=1` on this host) and is a phase neither fix was witnessed in.
It passes on the fixed code and **also on the pre-fix code, five runs of five**, so
it separates nothing on this host: the window the fix closes is "the readers are
gone while frames are still queued", and making that window land on demand needs
the destination's own blockage at the moment the peer closes, which no visitor-side
timer reaches here. Keeping it would have been coverage nobody can falsify, so it
is not in the tree; the shape is described here for whoever builds a deterministic
unit-level version, which is where §4.559's mechanism actually lives
(`stripe::tests::a_group_that_ends_delivers_the_frames_its_readers_already_read`).

**A cost in the record was wrong, and is corrected (§4.546).** The pool's
`4 -> 5 -> 6 -> 5 -> 6 -> 5` window was written up as a cycle that re-paired the
streams of every tunnel it retired. The code retires only an *empty* tunnel, so
the cycle costs dials and cuts nothing; the sentence is withdrawn from this file's
§3, from `CHANGELOG.md` and from `docs/benchmarks.md` (both languages), and §4.546
now carries what the cycle does spend.

**Why the scheduler gaps were left alone.** Three stand in `Known gaps` (§4 C,
§4 F): a move needs four megabytes and a full second; there is no continuous
path-quality estimate; the pool's width cycles. Each is a scheduling decision, and
the rule for changing one is §10: a performance claim about a change is made with
the bench model, against the run's own measured noise. Every one of the three
first needs an instrument that does not exist — a trigger keyed on a connection's
rate, a peer-side report of what it received, a width policy with a measured
benefit — and the two discriminators closest to the first have already failed
their own A/Bs (§6). Writing one tonight would have shipped a scheduling change
nobody measured onto a tree whose release record is going to be re-measured
anyway; the bench answers it and the human runs the bench. Being aggressive about
a *defect* is what §4.558 and §4.559 were; being aggressive about a *policy*
without its measurement is the one thing §6 has been burned by four times.

### §4.561 The bench reviewed end to end: what could lose a sweep, what could fake a number, and what is left (2026-12-13, review round)

**Why this round exists.** The release's evidence is produced by `bench/`, and
the next thing that happens to it is a five-hour unattended sweep; a harness
fault costs hours, a metric fault costs the release's truth. Four readers took
the 19 666-line package in parallel — the execution core (`runner`,
`topology`, `instruments`, `hostinfo`), the workloads and probes, the model and
the CLI, and `analysis`/`plot`/the adapters — and every finding below was
re-checked against the exact lines before anything was changed.

**The harness could lose a run, and now cannot.**

- `arm_turn` started the arm *outside* the `try` whose `finally` stops it, so a
  start that raised left its daemons **and** the `_start_pressure` shell
  (`/bin/sh` + `vmstat`) running with no owner: the in-namespace daemons are
  reaped by `topo.down()`, the pressure shell lives on the host and survived the
  harness entirely. Moved inside the `try`.
- The per-arm postlude ran bare in the campaign loop — the host capture (a disk
  write plus a dozen `ss`/`tc` reads) and then the topology rebuild — so one
  failed diagnostic ended a five-hour sweep *after* its samples were saved. The
  rule the loop applies to a cell ("one cell must not kill a run") was not
  applied to its own postlude. Guarded now, and the final arm's rebuild is
  skipped: three namespaces built only to be destroyed was the last place a
  finished run could exit non-zero with every sample on disk.
- `probe_startup` was the one subprocess call without a timeout, and it runs
  immediately before the first round.
- `--out` is proved writable (parent created, a real write attempted) before the
  first arm. It used to fail at the first `camp.save()` — fifty minutes in, for
  a sweep — as an exception raised *from* `_finish`, leaving no results file at
  all.
- Preflight now checks every arm's own executables. A missing reference tool
  used to surface as a `FileNotFoundError` when *that* arm deployed: two hours
  and four arms into a sweep, on time already spent. Measured on this tree:
  `--peer-dir /nonexistent` now refuses in the first second, naming
  `just bench peers fetch` and each missing binary.
- `SIGTERM` unwinds like Ctrl-C (a container stop used to kill the process with
  its namespaces in place); `topology.down()` deletes the namespaces whatever
  the MTU restore did; `ArmTurn.tail()` reads the last 8 KiB of a log that can
  be gigabytes at exactly the moment an arm has already failed; `--rounds 0` and
  `--warmup-rounds -1` are refused instead of measuring nothing and exiting 0;
  `--binary-b` without `--ab-arm` is refused instead of silently dropped; a
  preflight refusal prints its own message instead of a traceback; a missing or
  truncated results file names itself.

**A harness fault could have been published as a measurement.**

- A daemon that died mid-stage made `instruments.delta` publish a **negative**
  CPU time — and a negative cost per carried gigabit — because a role absent
  from the after-read became `0 - ticks`. Absent now.
- `topology.dev()`, `qdisc()` and `tcp_mib()` ignored `rc`, so a failed read
  became `rx_dropped: 0` / `qdisc_dropped: 0` / `retrans_segs: 0` — the three
  counters that exist to make invisible loss visible. They raise, and the cell
  fails with the reason.
- `half-close`: every rep that failed to dial left `got: 0`, and the cell
  published `half_close_bytes: 0, ok=true` — the exact value a *truncating tool*
  produces, in the one cell that exists to detect truncation.
- `capacity`: a ramp level that died to "the iperf3 sink never started" was
  published as `capacity_streams: N-1` with `ok=true`, which `analysis` reads as
  a capacity regression. An instrument-side stop now publishes no capacity
  figure.
- The harness's own sink failure matched no `INSTRUMENT_FAILURES` marker, so
  the retry §10 asks for never fired; `run_udp` and `run_rr` built samples out of
  a probe's own `{"error": ...}` and out of a round that carried **zero** round
  trips; `run_udp_ladder` threw away the rates it had already measured when a
  later sink failed.
- `udp_gap_p99_ms` took its gaps from the probe's loss markers as well as its
  replies. A marker is written *after* the five-second attempt timeout, so one
  lost datagram on a `loss5` stage wrote a ~5000 ms "arrival gap" — the probe's
  own clock, published as the path's spacing, on the stages the metric exists to
  describe.
- `churn_per_s` ("connections established per second") counted attempts that
  never established: a setup that timed out was emitted as `setup_ms`, so the
  rate *rose* on the stages whose connections were failing.

**The gate could green-light silence.** `gate()` never looked at the record
itself: an empty `{}`, and the 0.10.0 soak record (no schema, no samples), both
printed `gate: PASS` with every counter at zero; a file labelled `profile:
sweep` that measured two arms passed; the endpoint invariant skipped samples
without a recorded endpoint, so the v1.0.0 record with `dial_host` removed from
all 170 samples gated PASS printing "0 samples carry a dialed endpoint"; the
clean-stage SLO gated nothing when the evidence lost its `condition`; and the
`half-close` cell — the categorical cell `sweep` exists to publish — was never
read at all, so a subject arm reporting 0 gated PASS. All seven are failures
now (record shape, profile conformance, staged evidence, endpoint vacuity, SLO
vacuity, half-close), and the untouched record still passes. Three of them are
asserted in the selfcheck (`_check_harness_invariants`, 1 177 checks), which is
a pre-commit gate.

**Not changed, and why.**

- **The four verdict-correctness findings in `analysis.py`.** The in-run noise
  floor never reaches a verdict (`verdicts()` passes `summary.noise["metrics"]`
  where `floor_for` expects `by_cell`/`metrics` inside it, and `_verdict_base`
  reads `noise["pct"]` while the entries are keyed `floor_pct`, so `or 0.0` turns
  a missing floor into "any difference is material"); `declared` is rebound
  inside the cell loop, so a declared A/B pair vanishes after the first cell; the
  A/A floor and the cross-file comparison both pair rounds by position rather
  than by round index. They are real, they were reproduced, and **they do not
  touch tomorrow's run**: the `sweep` profile is one round with no A/A pair, so
  it emits no verdicts at all (the v1.0.0 record has an empty `verdicts` list),
  and the release gate is run without `--baseline`. They matter for `compare`
  and for a baseline comparison, which is where they should be fixed and
  measured — not inside a release's last night.
- **The `frp` arm's transport.** Its adapter writes no `transport` block, so frp
  applies its own default while `rathole` and `nps` state plain TCP explicitly.
  Whether that is right depends on a policy the pages do not state ("each peer
  as it ships" vs "every peer plaintext"), and it changes a published column —
  so it is a decision, not a defect to patch. Not verified locally either: the
  pinned `frp 0.72.0` release ships a nine-line reference config and
  `frpc verify` prints no defaults, so the default would have to be measured.
- **The UDP blast's ceiling.** `udp-blast` sends 40 000 × 1 200 B = 45.8 MiB of
  replies into a 4 MiB receive buffer that it reads only afterwards, and drains
  for a hardcoded 2 s, so `udp_loss_pct` on that cell is partly the probe's. It
  is not in the `sweep` profile, which is why it is recorded here rather than
  changed tonight.

**What the round cost and what it leaves.** `just bench gate` on the
uncommitted-but-unchanged v1.0.0 record still reports PASS; the engine hash
moves (the metric definitions and two workloads changed), so the record is
still not comparable with anything measured after this. The measurement
corrections are what a re-measured record is *for*, and the human's sweep is the
run that replaces it.

### §4.562 The fifth truncation: a stream retired while its reader was behind (2026-12-13, fixed)

**Symptom.** CI run `49058066483` (its fifth whole-run draw), job `build
aarch64-apple-darwin`, commit `c275477` — the code that passed the matrix twice
before. 5 627 904 of 8 388 608 bytes, two carrier moves, clean EOF:

```
the reader failed e=echo service closed after 5627904/8388608 bytes
  (carrier moves: 2, ...)
Error: the visitor had written every byte
```

The write side is part of the evidence and it says the visitor **sent all
8 MiB**; the sender never abandoned a half-written frame (no `half written`
line); the failure is entirely on the reply path.

**The cause.** The carrier retired each of the old group's four stripe streams
while its reader still had bytes to take. `Conn::settle` decides a stream is
finished on `local_fin && peer_fin && send.unacked() == 0` — all of it about the
two `fin`s and this end's *send* side. A `fin` is released only once every byte
before it is acknowledged, and an acknowledgement means the bytes **arrived**,
not that they were **read** (`RecvBuf::arrived` vs `RecvBuf::read`). So a reader
that is behind is behind exactly when the peer's `fin` lands: on that ack the
rule fired, `release_unread` discarded everything the reader had not taken,
`streams.remove` dropped the entry, and the reader's next poll answered a
**clean end** (`stream_open` false) at a truncated offset. The stripe group above
read that as the peer having said everything, called its receive direction clean,
and handed the visitor to the re-paired group — which is why every line that
described the re-pair was healthy.

**The arithmetic closes exactly.** The old group's sender committed 4 259 840
bytes and its four readers took 1 499 136 into the visitor socket; the re-paired
group then carried 4 128 768. 1 499 136 + 4 128 768 = 5 627 904, the visitor's
total, to the byte. The loss is 2 760 704 bytes: precisely the committed but
untaken tail of the old group, lost before the re-pair, not by it. 2.76 MB is
also the size of a window on that leg (the macOS runner's `mhd socket buffers`
are 6 291 456, two directions), which is why this needs a path whose window can
hold megabytes of unread data and a reader that is behind when a `fin` crosses —
a loaded macOS runner, not this host.

**The first reading of this entry is withdrawn.** It said the re-pair handed the
visitor a group whose channels carried nothing, on the evidence of
`stripe source ended: eof frames=0` (server, new group), `stripe reader ended at
a frame boundary last_seq=None` (client, new group, all four stripes) and
`stripe source read has not returned for two seconds frames=127 bytes=4128768`.
Every one of those lines is what a **healthy** group looks like at this point in
the transfer:

- the server's new group's *source* is the visitor's socket, and the visitor had
  written every byte, so `eof frames=0` is the end of the upload — correct;
- the client's new group's *readers* drain the stripes that carry that same
  upload, which was complete, so `last_seq=None` on all four means "nothing was
  owed", not "nothing arrived";
- the client's new group's `frames=127 bytes=4128768` is the rest of the reply,
  and the server's new group delivered **all of it** (the sum above leaves
  nothing unaccounted), so no channel was ever carrying nothing.

The reading also mis-predicted the shape of a failed handover: a group whose
channels were not connected would have had to lose the bytes *after* the
re-pair, and the arithmetic shows the loss was already complete when the old
group ended at `.783`, 2 ms before the new one was asked for.

**The fix.** Two lines of rule, in `src/transport/mhd/conn.rs`:

- `settle`'s `closed_both` now also requires `state.recv.is_complete()` — the
  peer's `fin` offset has been reached *by the reader*. A stream with unread
  bytes stays in the table, where it belongs: the reader is still owed them.
- `Conn::read` retires a stream when the reader catches up (`recv.is_complete()`
  and the rest of `settle`'s conditions). Retirement now depends on the reader,
  so the reader has to be able to trigger it; before this the only triggers were
  an acknowledgement and this end's own `finish`, and a stream whose `fin` had
  left long ago would have sat in the table until the lane's reaper.

`a_reader_that_is_behind_keeps_the_bytes_the_peer_finished_with` pins it and
fails on the old code with `the reader gets every byte the peer sent: got 4096
of 262144`. All 140 `transport::mhd` unit tests pass with it, and so do the 476
in `--lib`.

**The same rule, one layer down.** `Conn::peer_finished` answered `true` for
**every** stream of a closed connection, so a lane that dies with bytes still
held by a behind reader was the same silent short read: the reader took what it
had for the whole stream and everything above it saw a clean end. That is fixed
with it, because the two questions the one boolean was answering are separate:

- `peer_finished` is now the stream's own business — its `fin` is here and every
  byte before it has been **read**. A connection ending around it changes
  nothing; a stream whose bytes all arrived still finishes normally.
- `cut_short` is the other half: the connection is gone and the `fin` (or bytes
  before it) never arrived, so nothing more can come. `StreamIo::poll_read`
  delivers the bytes that did arrive and then answers `ConnectionReset` instead
  of an end, which the stripe group reports as a broken connection rather than
  forwarding a hole.

`a_lane_that_dies_mid_stream_is_a_cut_and_not_an_end` pins both halves (it fails
against the old blanket rule at its first new assertion, `a dead lane is not a
finish`). The cost is a deliberate asymmetry with the TCP carrier, which cannot
tell a cut from an end: mhd now says which one it was, and a group that is told
"cut" drops the visitor instead of handing it to a re-pair with a hole in it.

### Archive pointers

The numbered records this page has moved — the closed questions A, D, E, G, H,
I, the 1.0.0 exploration, the dependency pass and the release-tooling entries,
each with its number unchanged — are indexed by
[`HANDOFF-archive.md`](HANDOFF-archive.md), whose Contents list names every
section and whose opening section is *the index of what moved*. Read it before
re-deriving anything: a question that looks new is very likely one that closed
with a measurement already in the archive.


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
| `just bench gate benches/records/results-bench-v1.0.0.json` | **PASS** without a baseline: 170 triples, 108 staged cells with none missing a throughput sample, the endpoint invariant on 104 samples, four clean-stage SLO cells, no drowned cell, no in-cell wedge; capacity 8/8 except frp 3/8. It was measured at `5e0f3d8`, and **`src`, `tests` and `Cargo.*` have moved since**, so the gate is evidence about that tree: the record is re-measured on the commit the tag will name |
| `just check` | **green** on `feat/v1.0.0` at this commit — and again after the §4.559 test landed; 476 lib tests, all twelve test binaries, `integration_test` 25 of 25 (§4.560) |
| `just tag-check` | **fails the provenance line only, by design**: the record was measured at `v0.11.2-244-g5e0f3d8` and `src`, `tests` and `Cargo.*` moved since, so the review refuses the tag until the sweep is re-run on the release commit. Every other item passes, and **no `v1.0.0` tag exists** (§4.556, §4.560) |
| `just interop` | **3 of 3** on this tree (§4.560) |
| `just powerset`, `cargo publish --dry-run --locked` | **green**; the packaged crate is 131 files and compiles (§4.560) |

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
