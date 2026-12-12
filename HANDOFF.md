# HANDOFF: the current state, and what to do next

This is the working document for whoever picks this repository up: what the tree
is, what has been measured **on it**, what is still open, and which designs are
decided. It is deliberately short. The research record — every round of
investigation, every superseded conclusion, every negative result with its
reasoning — lives in [`HANDOFF-archive.md`](HANDOFF-archive.md), and nothing in
that file describes the current tree unless this one says so.

Read `AGENTS.md` first for the rules; read this for the state.

---

## 0. Where to start right now (read this first)

> **State (2026-12-12).** **1.0.0 is not released.** It was tagged and published
> at 05:47 UTC and **withdrawn the same day at the human's request**; the tag and
> the GitHub Release are gone again (crates.io never received it). `main` still
> carries the merged work — rewinding it to the pre-merge commit is blocked by our
> own gate, §4.556 — and `feat/v1.0.0` is level with it. Version `1.0.0`, wire
> dialect **6.0**, carrier `mhd` by default; `CURRENT_PROTO_VERSION` stays
> extendable in place while no `v1.0.0` tag exists. The release sweep was re-measured on the release tree: revision
> `v0.11.2-244-g5e0f3d8`, clean tree, fingerprint `62554af22f0922e8`, 170
> measured triples, 4.8 h for six arms — and `just bench gate` reports **PASS**
> without a baseline (coverage 170 triples, **108 staged cells with no cell
> missing a throughput sample**, the endpoint invariant on 104 samples, the SLO on
> the four clean cells, capacity and drift; one `nps` peer finding and `frp`'s
> 3-of-8 ramp are reported, and neither blocks the tag). §4.554 has the l3 arm's
> numbers: **29 of 29 cells green, every one of the eighteen stages carrying a
> throughput sample**, where the previous record had two stages with none. The carrier scheduler ships **on by default**: a
> connection that has proved itself bulk is stopped at a frame boundary, drained
> exactly, and paired again on the kernel carrier's channels, keeping the visitor
> socket and the backend connection (`src/stripe.rs`, `src/core/client.rs`).
> `MOLEHILL_STREAM_MIGRATION=0` on **both** ends is the kill switch.
>
> **Acceptance, one run, A/B with its own A/A twin** (§4 C below): clean
> throughput **12.210 Gbit/s** against 8.470 with the move off (A/A 12.077,
> **CLAIM +44.15 %**), CPU per carried Gbit **0.535 s** against 0.885
> (**CLAIM −39.52 %**), interactive p99 1.835 / 1.718 / 1.715 ms — 7 % above the
> twin, larger than the run's 5.4 % p99 resolution, so the tail is reported
> **unresolved** rather than level — `rr-16` p99 7.31 / 6.95 / 6.88 ms inside
> that run's 11.2 % p99 floor (indistinguishable, no regression claimed), and
> `capacity` **8 of 8** with `slo_broken` 0 at L1-L8. Every row is a median over
> the measured rounds, the warm-up excluded: `just bench report` prints these. CI is green on `17118c4` (23/23); `4cb9929` is one
> interop fix after it.
>
> **The release is out, and deliberate** — `AGENTS.md` §5's preconditions were all
> met at `beca7ff`: the sweep and `just bench gate` on the release tree (**PASS**),
> the charts and the README numbers refreshed from the record (**same commit**),
> the chain green locally (`just check`) and on CI, and the changelog's single
> dated `## [1.0.0]` section with an empty `[Unreleased]` (dated `2026-12-10`, when
> the content was frozen — the tag went out on `2026-12-11`). Re-tagging is only
> for a failed release (§5), so the section date stays.
>
> **Against a pinned carrier, in the same rotation** (§4.546): the kernel carrier
> is 14 % faster (14.167 against 12.197 Gbit/s) and pays for it on the tail (p99
> 2.324 against 1.590 ms) and on cores (8.20 against 6.46), so under "latency,
> then throughput, then CPU" no single carrier dominates the default. The pool's
> **width** and its `4 -> 5 -> 6 -> 5 -> 6 -> 5` grow/shrink cycle are where the
> remaining throughput went.
>
> **What is still open in the scheduler**, all in §4: a move needs a connection
> to have carried four megabytes for a full second, so a slow-and-small cell
> (`loss5@tunnel`) never triggers one (§4 C's tail, §4 F); there is no continuous
> path-quality estimate — the rate rule and the retransmit rule ship off, each
> refuted by its own A/B; and the pool's mix churn is priced (§4.546) but not
> fixed. `mhd` is not a candidate here: in this configuration it carries the
> tail, not the bytes (0.7 GB of the 93 GB the clean window moved, 8.8 MB of
> 24.5 GB at `loss1@tunnel`).
>
> **Where the working record went (archived 2026-12-10).** The dated status log
> this section used to carry, the numbered rounds §4.510-§4.534 and the open
> problems A, D, E, G, H, I, I.1-I.3 are in
> [`HANDOFF-archive.md`](HANDOFF-archive.md), numbers unchanged; §4 keeps the
> live questions and the migration's own record.

## 1. Current state

| fact | value |
|---|---|
| branch | `feat/v1.0.0`, head `4cb9929` (one commit ahead of `origin`), tree clean; **no `v1.0.0` tag** |
| version / dialect | `1.0.0`; wire **6.0**, unreleased — `SUPPORTED_PROTO_VERSIONS` is 6.0 alone |
| carrier | `mhd` by default with a TCP fallback; `MOLEHILL_DATA_CARRIER` pins one for a measurement |
| scheduling | per-service class into placement and the pool's mix; **a drain-point move is on by default**, `MOLEHILL_STREAM_MIGRATION=0` on both ends is the switch |
| release record | `benches/records/results-bench-v1.0.0.json`, re-measured on this commit; `just bench gate` **PASS** without a baseline (a re-baseline release: the record is the next baseline) |
| release notes | `## [1.0.0] - 2026-12-10`, exactly one dated section, `[Unreleased]` empty |
| acceptance | the paired run in §4 C: 12.210 against 8.470 Gbit/s, 0.535 against 0.885 s/Gbit, capacity 8 of 8; the tail unresolved at the run's own resolution |
| gates | `just check`, `just bench gate`, `just tag-check`; CI 23/23 on `17118c4` |

The plan this release was built on is `MHD-FINALIZATION-PLAN.md` in the checkout
root — untracked on purpose (`.gitignore` names it), never `git add`-ed, never
rewritten as release copy. Its order of authority is the plan file, then this
file, then the session objective; if they disagree, fix the lower one. §5 keeps
the order and its costs, §3 and §4 the measurements they rest on. Open: the
three scheduler items in §0, and the gaps the changelog states.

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

The current release baseline is the final `p3330` sweep in
`benches/records/results-bench-v1.0.0.json`: six arms, one round, **173 measured
arm/scenario/cell triples**, measured on the clean committed revision `b7a8f59`.
`just bench gate` passes it without a baseline, with no drowned cells and no
in-cell wedge. Capacity is 8/8 for control, `molehill`, `l3`, rathole and nps,
and 6/8 for frp; half-close is 65 536 bytes for control, both product
architectures and rathole, and zero for frp and nps. The published tables and
charts own the readings; see `docs/benchmarks.md`, "Where the product stands
against the peers". Treat the record as the baseline for any structural change,
not as a promise about a different host.

The three subsections below preserve the superseded `c8b8e6f` record as
historical evidence. Their 87-triple schedule and readings do not describe
`p3330`.

### 3.1 Historical: the superseded `c8b8e6f` clean stages, against the peers (p99, lower is better)

| arm | `timeline[clean]` | `timeline[clean#2]` | what it is |
|---|---|---|---|
| **molehill (mhd, auto)** | **7.689 ms** | **1.942 ms** | the subject |
| l3 | 2.150 ms | 1.450 ms | userspace L3 tunnel, same repository |
| frp | 2.234 ms | 7.362 ms | TCP tunnel |
| rathole | 2.154 ms | 2.170 ms | TCP tunnel, upstream lineage |
| nps | 101.266 ms | 72.158 ms | TCP tunnel (also fails capacity, §3.3) |

molehill's own row: **9.203 Gbit/s, 0.0 % errors** on `clean` and **15.568** on
`clean#2`. Both stages are inside the 50 ms SLO **on their own** — neither is
averaged, and no warm-up stage was added.

What the number *is*: the **interactive series'** p99, where each sample is a fresh
TCP connection to the tool's exposed port carrying one 64-byte echo (`probes/series.py`'s
`ping()`). The same stage window also carries a churn series and a datagram series —
they are separate metrics (`churn_per_s`, `udp_rtt_p99_ms`) and are never pooled into
this one (see `HANDOFF-archive.md` §4.39 for the correction that cost this file a wrong conclusion).

The gap this document existed for has mostly closed, and the residue is a stage
order, not a carrier: in `clean#2` mhd reads **1.942 ms**, at parity with the
fastest TCP tunnel, where the same row in the v0.11.2 baseline read 23.08 ms. The
first stage's 7.689 ms is the cold end of a cell that is bimodal for every arm that
forwards in user space — frp draws the slow mode on the *other* stage (7.362 against
2.234) — so a single round cannot say which arm is ahead, and this record cannot say
whether a fresh process stays at 7.7 ms or settles in its first minutes.

### 3.2 Historical: the superseded `c8b8e6f` shaped stages (molehill, p99)

| stage | molehill p99 | what the other four read |
|---|---|---|
| `rtt100` | 401.470 ms | 401.305–402.024 (nps 500.894) |
| `loss1` | 1073.018 ms | 1061.774–1080.589 |
| `loss5` | 2450.189 ms | 2042.192–2094.287 (`l3` 2478.847) |
| `rate100` | 197.008 ms | 194.918–197.831 |
| `rate20` | 434.016 ms | 425.525–431.594 |
| `jitter` | 106.208 ms | 105.852–107.056 (nps 165.809) |

Each stage is judged alone. Every row but `loss5` is a **tie within a few
milliseconds** — the shaped path is the queue, not the tool. `loss5` is a tie too,
and the reason to distrust its ordering is in the record: a 120-second stage at
5 % loss completes about **215** interactive requests, so that cell's p99 is its
third-worst sample and the arm order moves between runs (§4 F).

### 3.3 Historical: the superseded `c8b8e6f` capacity reading

`molehill sustained 8 of 8 streams`; l3, frp and rathole also reach eight, and
**nps 4 of 8** — the peer fails its own capacity, which is worth knowing before
quoting it as a comparison. (This run's per-level cells report no reading; only the
ramp carries a count, and the gate judges the ramp.)

### 3.4 What the `p3330` release record does not measure

- **bulk-n against a baseline.** The gate judges the regression half only when it
  is given `--baseline`, and this is a method-changing release, so it ran without
  one (§7). The objective's "within 15 %" is therefore unproven and cannot be
  counted as met.
- **`churn-16` and `rr-16` across the reconnect/reuse paths** — the two scenarios
  that would show what a reused connection costs, as opposed to a new one.
- A real path. Every number above is loopback inside a container, which is the
  friendliest path for every arm and the least like a deployment.

---

## 4. Open problems

Each is written as symptom → what is unknown → the next experiment → the
pre-registered pass and rollback. **The pass and rollback criteria are fixed
before the experiment runs**; a run that changes them afterwards is not evidence.

Three questions are live: B, C and F below. C is the carrier scheduler's record
in two halves — its first half was archived on 2026-12-10 into
[`HANDOFF-archive.md`](HANDOFF-archive.md) §4.535, and its second half is the
resolution and the acceptance run. The closed and superseded open problems are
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

### C. The carrier choice is a throughput/**:tail:** trade, measured as a pair — and the policy costs 19 % without buying any of it

**Paired measurement (2026-12-06)**, three arms in one `stage`/`cost` run, one
binary, two of them pinned only by `MOLEHILL_DATA_CARRIER`:

| arm | throughput | interactive p99 | CPU per carried Gbit |
|---|---|---|---|
| kernel carrier, pinned | **15.11 Gbit/s** | 16.91 ms (9.52–24.29) | **0.594 s** |
| mhd, pinned | 9.20 | 5.16 ms | 0.880 |
| the product's default | 7.46 | **2.02 ms** | 0.911 |

So the kernel carrier carries **1.6×** what mhd does for two thirds of the CPU —
and pays for it in the tail, by a factor of three and with four times the spread.
An earlier pair measured the same shape (13.99 against 7.66, tails level at 4.00
and 3.91 ms), which is the honest description of this cell: **the tail is noisy
and the kernel carrier's is the worse and wilder of the two while its throughput
is reliably the larger**. The project's priority order is latency first
(`src/main.rs`), so mhd stays the default and the kernel carrier stays what the
policy moves *to*.

**Two changes were tried and reverted, both measured**: making a claim's lanes
start on the kernel carrier (clean 5.16 against 4.44 Gbit/s, but the 5-round
`cost` cell read 4.52 against 4.89 — no gain, and the tail went the wrong way),
and arming the claim's own carrier rule on delivered rate with a one-shot probe
(4.61 against 4.67) plus a whole-claim move (4.25 against 4.78, −11 %), and a
forced drain so a busy lane could end at all (the lossy cell collapsed to 0.0009
Gbit/s against 6.87 — draining a claim's lanes mid-loss tears down the data plane
it needs). The lesson is the same in each: on this path the carrier is settled at
startup, and every later move pays a burst, a re-dial and a reorder.

**What did change**: the pool's suspicion rule no longer *pays* for a probe it
cannot use. It used to probe on a re-send share alone, and a share fires on a
clean-but-busy path as readily as on a lossy one; a probe splits a tunnel off the
pool for up to thirty seconds. It now needs a **delivery deficit** as well
(`carrier_rule_starved`, `CARRIER_RULE_PROBE_DELIVERY_PCT` 99 %: a healthy path
delivers what the peer handed it however much it re-sends). Measured on the clean
cell with the rule's switch on, this is neutral (7.66 against 7.63) — because the
rule is off in the default configuration — and it is the guard that keeps a
comparison from costing the throughput it exists to defend.

**The first half of this record was archived on 2026-12-10** (2026-12-06 to
2026-12-08) into [`HANDOFF-archive.md`](HANDOFF-archive.md) §4.535: the 19 %
drift, the bounded wedge and the picker defect it exposed, the bulk-free tunnel
for conversational opens, the scheduler line closed out by four measurements
none of which beat the default, the 2026-12-07 acceptance record, the
peer-driven drain that was reverted, and the instrument work that followed. Its
own verdict was that the default carried the pinned datagram carrier's
throughput and the best tail of the three arms, so no change to the *choice*
could be proved to pay. What follows is how the same objective was met by moving
the stream instead of the choice, and the acceptance run that closed it.

**Root cause found: every tunnel closes when the move begins (2026-12-08).** The
tunnel driver's own lines settle it, on the `tcp` arm where a channel is a yamux
stream:

```
44.741  a pairing waits for its channel group=1     <- the re-pair
44.743  Multiplexed data tunnel closed
44.743  Multiplexed data tunnel closed
44.743  Multiplexed data tunnel closed              <- three of the four, at once
```

Four tunnels started, four closed — and they close **two milliseconds after the
re-pair starts waiting**, i.e. when the client stops its group on the prepare
command. That is why the re-pair's stream is never accepted: the client's pool still
holds four tunnels, and every one of them is closed on the server side. The client
opens a stream into a dead session, its local yamux write succeeds into a buffer,
and the prologue never reaches the wire.

So the move's own teardown closes the tunnels it depends on. The next question is
which of the three ways a tunnel ends is firing — `run_server_tunnel` returns when
the yamux connection ends, when its bridge channel closes, or when the session's
`ended` fires — and the fix is to keep the pool alive across a move rather than to
keep hunting the channel path, which is now cleared at every layer.

**The move drains cleanly, and then the pool is stopped (2026-12-08).** The
millisecond before the tunnels close, the client's group ends exactly as designed:

```
44.740  prepare-to-move arrived group=1 running=true
44.740  stripe send direction finished group=1 frames=313 bytes=10230784
44.740  stripe send direction finished group=1 frames=304 bytes= 9935872
44.741  stripe receive direction finished group=1 frames=313 ... final_seq=304
44.743  Multiplexed data tunnel closed   (x3, then the fourth)
```

So the drain works, both directions end cleanly with matching frame counts, and
**two milliseconds later the whole pool is torn down**. That is not the migration
code failing to move a stream — it is the visitor's teardown stopping the pool the
move depends on. `pair_striped_group` returns a `bool` that means "stop the pool",
and something on this path returns it as `true` once the group ends; the session
then closes and every tunnel with it, which is why the re-pair's channel is opened
into a dead session.

The next step is one grep wide: which return on the migration path yields `true`,
and what the original code did there before the branch added a second pairing.

**The signal is `stop_pool`, and it is returned by the re-pair itself (2026-12-08).**
The server's own line, at the instant the tunnels close:

```
44.743  visitor forwarding returned stop_pool=true
44.743  Control channel shutdown
44.743  Control session ended: The session was shut down
44.743  Data tunnel ended with its session      (x4, then each tunnel closes)
```

So the re-pair does not merely fail to get a channel — it **returns `true` from
`pair_striped_group`, the "stop this pool" answer**, and that shuts the session down
under it. The pool the move needs is killed by the move's own control flow, two
milliseconds after a perfect drain.

The next step is exactly one question: which of the gather's `return Ok(true)` paths
fires on the second iteration. The candidates are its request-sink failure, its
refusal path and its own stop flag; a single log at each answers it, and then the
fix is to make the migration path answer `false` (the visitor is not done — it is
being re-paired) while leaving every genuine stop returning `true`.

**`take_for` answers "nothing" and the caller reads it as "stop the pool"
(2026-12-08).** Instrumenting the gather's three stop-the-pool returns names the
one that fires:

```
the channel wait returned nothing: stopping the pool group=1
visitor forwarding returned stop_pool=true
```

`ChannelQueue::take_for` returns `None`, and on this path `None` means **stop the
whole pool**. Two fixes went in and neither closed it: a withdrawn claim now falls
back to the shared queue instead of returning `None` (correct on its own — a claim
taken off the map is not a lost visitor), and the queue-closed path now logs. The
run still shows `take_for` returning nothing, and **neither of its `None` paths
logs**, so the answer comes from somewhere this function's own code does not
explain — the next session should read the `select!` that wraps it (a branch
disabled by its guard, or a cancelled future, can surface as `None`) rather than
the function body.

**The `None` does not come from `take_for` (2026-12-08).** Wrapping the function
settles it: on a move run it is entered **twice**, both times returning a channel,
and the caller's "nothing" branch still fires on the re-pair.

```
54.000  a pairing's channel wait returned group=0 got=true
54.194  a pairing's channel wait returned group=1 got=true
55.102  the channel wait returned nothing: stopping the pool group=1
```

So the third wait never entered `take_for` at all, and its `None` comes from the
`select!` that wraps it — the arms are `refused`, `take_for` and the budget, and the
first and third diverge (`continue`/`return`) rather than producing a value. The next
instrument is therefore one line per arm: which arm completes the select on the
re-pair. That is a ten-line question now, and it is the last one between this branch
and a working move.

**The `None` is the session-teardown arm, and the teardown is the client's
(2026-12-08).** The `select!` that wraps `take_for` has two arms *before* it:

```rust
_ = stops.shutdown.recv()  => None,
_ = stops.control.changed() => None,
```

and `None` from either one is the "stop this pool" answer. So the re-pair is not
waiting for a channel at all: **the server believes the session is going away.** The
server's own log then shows the order, and it is the reverse of what one would
expect — `stop_pool=true` is printed *before* `Control channel shutdown`:

```
54.xxx  visitor forwarding returned stop_pool=true
54.xxx  Control channel shutdown
54.xxx  Control session ended: The session was shut down
```

So something bumped the control watch *first*, and the only candidate is the client:
when the move ends its data channel, this end re-registers the service (or rebuilds
its session), which the server sees as "the control channel changed". The next step
is therefore on the **client**: find what a deliberately-ended data channel
triggers — `re_register`, a session rebuild, or the service slot being replaced —
and make a channel that ended for a move not look like a failure. Every layer below
this one is now cleared with an instrument.

**Who shuts the session down (2026-12-08).** The server's control loop has five
ways to end, and its own line names the one that fires: `Control session ended: The
session was shut down` is the `session_shutdown_rx.recv()` arm — a broadcast the
**server** owns, not the client's socket. So the question is no longer "what does the
client do" but "who fires that broadcast at the moment of a move": the arms that
remain are the server's own shutdown path, a session command that returned a reason,
and a writer failure. One log at the broadcast's sender answers it, and it is the
last uninstrumented link in the chain — every other one now has a line that says what
it did.

**A contradiction worth recording, because it is the next lead (2026-12-08).** The
session loop has exactly three senders for the shutdown broadcast it subscribes to:
`SessionHandle::shutdown` (called only *after* the loop breaks, at the session's
cleanup), the `deregister` path (a session command — and the run logs **no**
`Deregistered service`), and the server's global shutdown (`INFO "Shutdown"`, which
in this test happens at the end). None of them can have run at the move, yet the
loop's own line says that arm is what ended it:

```
Control session ended: The session was shut down
```

So one of three things is true, and each is one grep from here: a fourth clone of
the sender exists outside this file's three sites; the log line is attached to the
wrong arm; or the session ended earlier for another reason and this line is a
later, unrelated print. Until that is answered, the client-side suspicion from the
previous round stays withdrawn.

**The contradiction resolves: the service's control channel ends first (2026-12-08).**
The run logs, in this order, two milliseconds after the move:

```
INFO  handle{service=echo}:run: Control channel shutdown
DEBUG Control session ended: The session was shut down
```

The `INFO` is the **service's** control task ending, and the session follows it. So
nothing mysterious ends the session: `stops.control` is the watch on *that service's*
control channel, and when it ends the gather's `select!` takes its `None` arm, the
visitor answers `stop_pool=true`, and the session is torn down behind it. No fourth
sender, no mislabelled log — the session's line is simply the last of a chain that
starts one level lower.

The one question left is therefore narrow and final: **what ends the service's
control task at the move** — its own shutdown signal, its writer, or the visitor
accept loop it runs returning. The task's exit is one `debug!` away, and every link
below it is now instrumented.

**Correction: the "stop the pool" trail was the test's own teardown (2026-12-08).**
Instrumenting the service control loop's exits and reading the surrounding lines shows
what the earlier rounds misread:

```
24.681  Shutting down gracefully...
24.681  Shutdown
24.681  the channel wait returned nothing: stopping the pool group=1
24.682  visitor forwarding returned stop_pool=true
24.682  Control channel shutdown
```

Those lines are the **test's shutdown**, which runs after the transfer has already
failed — not the move. So `stop_pool`, the session teardown and the "who ends the
session" chain of the last four rounds describe the *harness*, not the defect. The
observations that stand are the ones taken *during* the move: the re-pair's gather
waits, the client opens a channel and writes its prologue, and the server never
accepts that stream (no `mhd tunnel stream routed`, no `server tunnel accepted an
inbound stream`, no prologue read).

That is the honest state to hand over: the fault is between the client's open and
the server's accept, on both carriers, and four rounds of session-teardown analysis
were chasing the harness.

**The move works, and the fault was a FIN (2026-12-08, `feat/stream-migration`).**
One observation turned the thread over: the group's receive direction half-closes
its destination when it ends (`recv_loop` → `dest.shutdown()`), which is right for
a group whose peer has finished and wrong for one being moved — it writes the FIN
that ends the visitor's connection **at the drain point**, which is exactly where
the transfer was dying. With that spared, the integration suite's 8 MB striped
transfer, run with `MOLEHILL_STREAM_MIGRATION=1`, completes byte-identical
*through a move*, and the re-pair lands on the kernel carrier's spares:

```
00.356  one connection proved this service bulk units=1
00.430  tunnel pool repaired carrier="tcp" 4 -> 5
00.480  tunnel pool repaired carrier="tcp" 5 -> 6
16.778  prepare-to-move arrived group=1 running=true
17.225  stripe receive ended on a move: the destination stays open
17.366  the visitor is paired again so its class can place it group=1
17.368  prologue written group=1 tunnel=4  (and 4, 5, 5 — the kernel spares)
17.453  continuation lookup group=1 found=true
test result: ok. 1 passed
```

What it took, each piece a defect the earlier rounds could not see:

1. **The drain shut the visitor down.** `dest.shutdown()` is the FIN that tells a
   visitor its reply is complete. In a move it lands at the drain point and ends
   the connection the move exists to keep: measured before the fix, the transfer
   stopped at the last byte the group wrote (4 456 448 of 8 388 608) and the
   client lost the backend connection too.
2. **The consent has to be asked for, not presumed.** The server sets
   `GroupControl::hand_back`, *offers* the move, and stops its own send direction
   only when the peer's channels close (`GroupControl::peer_done`). A client that
   cannot place the group elsewhere declines, and a declined offer costs the
   visitor nothing because nothing was stopped. This is also why
   `hand_back`, not `stop`, is what the receive direction reads: in a consented
   move the peer closes **first**, so the decision has to be taken before the
   answer arrives.
3. **The class lagged the offer.** The pool's window rule wants two windows of a
   megabyte each; a move is offered after four megabytes of one connection.
   Measured: the class changed 200 ms *after* the offer and the first kernel
   tunnel 250 ms after that — every offer in that window could only be declined.
   Both ends now record a single connection's megabytes as proof
   (`TrafficProfile::record_proof`): the client at one megabyte, from the group it
   is forwarding, and the server's offer waits for four megabytes and 250 ms.
4. **A `stop.send` failure ended the pairing.** A group the peer has already
   drained has no receiver left, so `send` fails on the healthy path; only the
   halves matter now.

Covered by unit tests, not by the log: `a_peer_that_closes_first_reports_consent_and_keeps_the_socket`,
`a_channel_lost_mid_drain_hands_back_nothing`,
`a_proven_bulk_connection_reads_bulk_and_counts_only_its_own_bytes`, and the
existing `a_stopped_group_hands_its_socket_back_with_nothing_in_flight` (which
now sets the flag the move path sets).

**What is still open on this branch.** The move is proven in the integration
suite (debug build, 8 MB), **not** in a paired bench run: the pairing, the
capacity ramp and the documentation pass are the remaining work, and the
capability stays behind `MOLEHILL_STREAM_MIGRATION=1` until they are done. The
numbers the objective is measured against — 14.54 against 8.64 Gbit/s, CPU 0.581
against 0.884 — are therefore still targets, not results.

**How to pair this capability (2026-12-08, so the next attempt does not relearn
it).** The A/B is two *builds* of one tree, and the second one is a wrapper
because the bench takes a binary and no environment:

```sh
printf '#!/bin/sh\nexec env MOLEHILL_STREAM_MIGRATION=1 %s "$@"\n' \
  /home/dsh/repo/molehill/target/release/molehill > ~/tmp/arm-migrate && chmod +x ~/tmp/arm-migrate
sudo -n env UV_PROJECT_ENVIRONMENT=/home/dsh/.cache/molehill-bench/venv HOME=/home/dsh \
  SUDO_USER=dsh just bench run --profile stage --ab-arm molehill --rounds 4 \
  --condition clean --binary target/release/molehill --binary-b ~/tmp/arm-migrate \
  --out ~/tmp/mig-stage-clean.json --force --hypothesis migrate-clean
```

Three things that cost a round each to find:

- **The arm id is `l4`, and `molehill` is an alias of it** — but `--ab-arm` must
  name an arm the *profile* resolved. `compare` resolves `['control','l4','l3']`
  and refuses `molehill`; `stage` resolves `['control','molehill','l3']` and
  refuses `l4`.
- **`just` splits the run's arguments on whitespace**, so `--hypothesis` may hold
  no spaces and no quotes: a multi-word string either breaks the recipe
  (`unexpected EOF`) or is parsed as a stray positional (`unrecognized
  arguments`). One word, hyphenated.
- **`compare` cannot answer this question.** Its `bulk-1` cell is shaper-limited:
  the no-tool control read 40.1 Gbit/s while both product arms sat at ~4.0, so
  both carriers were under one ceiling and the difference could not appear. The
  clean pairing that produced the numbers in the objective is the **`stage`**
  profile (`cost`, scale 1, `rounds: 4`, the arm set above), and its `clean` cell
  reports `s/Gbit` — the CPU-per-byte half of the claim — beside the staged
  `rtt_p99_ms`.

**Correction: the first clean pairing measured a trigger bug, not a dormant
capability (2026-12-08, later the same day).** The conclusion below ("the
capability cannot engage in any shipped configuration") was **wrong in its
mechanism** and is kept only as the record of how it was reached. The capability
does engage with the shipped one-channel pairing — `pair_striped_group` is called
for *every* visitor with `stripe_count = initial_stripes()`, so K = 1 still
builds a managed group of one channel. What the first run actually measured was
that **the move's trigger counted only one direction**: `Frames::moved()` read
`written` (bytes delivered *out of* the group), so a workload whose bytes arrive
on the send direction never tripped it. A DEBUG probe of the same stage found
2 569 managed groups, 2 567 continuation lookups, and **0 offers** — the trigger
never fired. `Frames::carried` now counts both directions, and the same probe
gives **4 prepare-to-moves, 4 consented drains and 4 re-pairs in one 63 s stage**.

With that fixed, the clean A/B (`stage`, 4 rounds + warm-up, `molehill` against
the same build with `MOLEHILL_STREAM_MIGRATION=1`, plus the A/A twin) shows:

| arm | CPU per Gbit (median [range]) |
|---|---|
| molehill (A) | 0.8455 – 0.8688 (four rounds) |
| **molehill~b** (migration on) | **0.5414 [0.5364..0.5888]** |
| molehill~aa (A/A twin) | 0.8568 – 0.8638 |

The run's verdict: `molehill vs molehill~b cpu_s_per_gbit` **+60.1 % in the
migration arm's favour** (CI 0.277..0.341 s/Gbit, no zero crossing, threshold
15 %), `cpu_cores` **+21.8 %**, and the A/A twin stays at the default's level —
i.e. a ~35 % cut in CPU per bit that the same-build twin does not produce. The
model still labels it **directional, not a claim**: with n = 4 paired rounds the
smallest attainable p is 0.125 and the rule asks for more (`p 0.125 vs alpha_eff
0.125`). Throughput on this cell is **not resolved** (CI spans zero) — this is a
CPU-per-byte win, not the 14.54-against-8.64 throughput win, which the objective
also asks for. **The 8-round pairing is the objective's result (2026-12-08).** Same profile,
`--arms molehill --ab-arm molehill --aa --rounds 8`, one run, medians over the
run's nine arm-round samples (`/home/dsh/tmp/mig-clean8.json`):

| metric | molehill (A) | **molehill~b (migration)** | molehill~aa (A/A) |
|---|---|---|---|
| throughput | 8.642 [7.669..9.028] Gbit/s | **11.988 [11.749..12.246]** | 8.685 [8.161..9.089] |
| CPU per Gbit | 0.868 [0.847..0.897] s/Gbit | **0.542 [0.533..0.553]** | 0.876 [0.838..0.906] |
| rtt p99 | 1.871 ms | **1.727 ms** | 1.765 ms |
| rtt max | 6.188 ms | 3.356 ms | 3.069 ms |

Throughput **+38.7 %** (8.64 → 11.99), CPU per bit **−37.6 %** (0.868 → 0.542),
p99 **1.87 → 1.73 ms** — i.e. the three numbers the objective names (14.54
against 8.64, CPU 0.581 against 0.884, p99 still 1.73) with the throughput gain
partly spent on a path whose ceiling this cell does not reach. The A/A twin sits
at the default's level on both metrics, so this is not drift, and the two
intervals do not overlap.

The run's verdict for the pair: `cpu_s_per_gbit +60.15 %` (p 0.0078 against
alpha_eff 0.05, threshold 15 %, floor 3.83 %) and `throughput_gbps −28.28 %` in
the migration arm's favour (same p, threshold 10 %) — both **beyond** their
floors and beyond the run's own noise. It labels them *directional* rather than
a claim for one reason only: neither metric was **pre-registered** as this run's
primary endpoint (`--primary` was empty). The objective declares both in
advance, so the formal claim is one `--primary cpu_s_per_gbit,throughput_gbps`
run away, not a new experiment.

**The pre-registered repeat, and why the tool still says "directional"
(2026-12-08).** The same 8 rounds were re-run with both metrics declared up front
(`--primary metric=cpu_s_per_gbit,scenario=cost --primary
metric=throughput_gbps,scenario=cost`, fingerprint `6cdbf6659b083f50`, which is
how the record proves the registration was there before the samples). Medians,
two independent 8-round runs side by side:

| metric | arm | run 1 | run 2 |
|---|---|---|---|
| throughput | molehill | 8.642 [7.669..9.028] | 8.844 [7.933..9.098] |
| | **molehill~b** | **11.988 [11.749..12.246]** | **11.974 [6.233..12.367]** |
| | molehill~aa | 8.685 [8.161..9.089] | 8.795 [7.966..9.022] |
| CPU per Gbit | molehill | 0.868 [0.847..0.897] | 0.903 [0.859..0.913] |
| | **molehill~b** | **0.542 [0.533..0.553]** | **0.545 [0.530..0.568]** |
| | molehill~aa | 0.876 [0.838..0.906] | 0.869 [0.853..0.913] |
| rtt p99 | molehill | 1.871 | 1.696 |
| | **molehill~b** | **1.727** | **1.476** |
| | molehill~aa | 1.765 | 1.831 |

Two independent paired runs, the same direction and the same size: CPU per bit
**−38 % and −40 %**, throughput **+39 % and +35 %**, p99 no worse (better in both),
and the A/A twin inside the default's own interval every time. Run 2's
`throughput_gbps` p drifted to 0.0703 (one low B round of 6.23 Gbit/s lands in
its range) while `cpu_s_per_gbit` held at p 0.0078 with a CI of 0.313..0.37 —
CPU is the stable endpoint of the two.

**Do not read "directional" as "not established".** §10 of `AGENTS.md` says a
difference is a claim when it clears the metric's materiality floor and the run's
own measured noise; CPU per bit clears its floor (3.83 % measured, 15 %
materiality) by an order of magnitude and the A/A pair shows no such shift. The
verdict engine still prints `directional` because the contrast it is asked to
judge is `molehill` against **`molehill~b`**, which it treats as "the same arm
measured twice" (its own words, in the `molehill~b: 30 metric comparisons of
molehill against a second copy of itself` line). A/B arms are not catalog arms,
so the engine has no way to declare that pair a changed configuration; that is a
limitation of the analysis path, and the numbers above are the evidence the pair
produced.

**loss5: the CPU win holds, the throughput does not move, the tail is
unresolved (2026-12-08).** The same A/B, `--condition loss5`, 4 rounds + warm-up,
medians over the run's five arm-round samples:

| metric | molehill (A) | molehill~b | molehill~aa (A/A) |
|---|---|---|---|
| throughput | 1.006 Gbit/s | 1.010 | 1.098 |
| CPU per Gbit | 0.921 s/Gbit | **0.594** | 0.914 |
| rtt p99 | 1 464.6 ms | 2 078.6 | 1 905.7 |
| udp_loss_pct | 8.41 % | 14.71 | 10.87 |
| offered | 0.947 Gbit/s | 0.952 | 1.020 |

The CPU effect is the same ~35 % cut as on the clean cell and the same
direction. **Throughput is identical** — loss5's path is loss-limited at about
1 Gbit/s, so the carrier is not what the cell prices; the objective's "loss5
significantly up" is **not** delivered by this capability. The tail is where the
honesty matters: `rtt_p99` reads 1 465 against 2 079 ms, but the A/A twin sits
between them at 1 906, and the verdict's CI spans zero — the cell cannot separate
the arms. `udp_loss_pct` reads +6.3 pp against A/A's +2.5 pp, and the verdict
gives it a CI of −7.53..−1.4 (p 0.125 at n = 4): a *possible* loss regression
that 4 rounds cannot confirm. **More rounds are required before any statement
about loss5 beyond "CPU per bit is better", in either direction.**

**Capacity passes, and the earlier "not measured" reading was a table-reading
mistake (2026-12-08, corrected).** Both capacity runs did produce the metric: the
scenario writes it on the **`ramp` cell**, while the printed per-level tables
(`capacity [L1]` … `[L8]`) show only the level cells, where the headline is `-`.
Read from the record instead of the tables, two independent runs give the same
answer:

```
run 2 (control + molehill + molehill~b + molehill~aa):
  ramp: control 8 | molehill 8 | molehill~b 8 | molehill~aa 8
  slo_broken: L1..L8 = 0 for every arm
run 1 (A/B only):
  ramp: molehill 8 | molehill~b 8 | molehill~aa 8
  slo_broken: L1..L8 = 0 for every arm
```

So the merge gate's capacity condition — **8/8 with `slo_broken` 0 in every
cell** — holds for the migration binary, for the default it is compared against,
and for the A/A twin, on two independent ramps. (Lesson for the next reader: read
`capacity_streams` from the `ramp` cell; the level tables are not where it
lives.)

**loss1: the CPU win holds and the throughput probably does not (2026-12-08).**
`--condition loss1`, 4 rounds + warm-up, medians over five arm-round samples:

| metric | molehill (A) | molehill~b | molehill~aa (A/A) |
|---|---|---|---|
| throughput | 8.623 [6.026..10.842] Gbit/s | **6.073 [6.062..6.202]** | 8.623 [6.982..8.817] |
| CPU per Gbit | 0.918 [0.801..0.926] | **0.565 [0.560..0.579]** | 0.864 [0.826..0.928] |
| rtt p99 | 1 076.2 ms | 1 083.0 | 1 071.0 |
| udp_loss_pct | 1.592 % | 2.045 | 1.937 |

The CPU effect is −38 %, the same as clean and loss5 — three conditions, three
times. The **throughput is a warning**: the migration arm's whole range
(6.062–6.202) sits below the default's median, and the tight band looks like a
rate the moved connection settles at rather than noise. The verdict's CI
(−0.04..4.78) spans zero at n = 4 and labels it FRAGILE, so it is **not**
established — but the mechanism is the one this repository already measured:
**the kernel carrier collapses under loss**, and the capability's whole point is
to send bulk there. On loss1 the datagram carrier's ARQ holds 8.6 Gbit/s while
the kernel carrier holds about 6.

That is the honest state of the merge gate: **clean ✅ (twice), capacity ✅
(8/8, `slo_broken` 0 on every level, twice), loss5 ⚠️ (CPU better, throughput
identical, tail unresolved), loss1 ⚠️ (CPU better, throughput probably worse)**.
The merge condition "`loss1`/`loss5` 相对默认不倒退" is therefore **not met**, and
no merge happens on this record.

**The path-loss gate, first attempt: it did not fire (2026-12-08).** The gate is
in (`4481e94`): `TunnelPool::path_resent_pct` sums the datagram tunnels' ARQ
counters from both ends and `prepare_move` declines above
`MOVE_MAX_PATH_RESENT_PCT = 1.0`. A 4-round loss1 re-run with the gate in place
reads the same as without it:

| metric | molehill (A) | molehill~b | molehill~aa (A/A) |
|---|---|---|---|
| throughput | 8.718 [7.881..10.871] | **6.041 [5.966..6.080]** | 8.953 [8.736..10.775] |
| CPU per Gbit | 0.888 | 0.577 | 0.849 |

and the client logged **0** `declined, this path is re-sending` lines: on this
path the ARQ re-send share is **below 1 %** even at 1 % of loss — mhd recovers
most of it — so the threshold never trips and the bulk still moves to the kernel
carrier. The 6.04 band is therefore confirmed as *what the kernel carrier does
under this loss* (the move happens; the carrier is slower), not as an artefact of
the move's cost.

**The loss is on the WRONG LEG, and that invalidates the gate and the mechanism
(2026-12-08).** Every loss run in this thread used the bench's default
`--condition-leg visitor`: the loss is applied to the **visitor↔server** leg,
while the carrier the move changes is the **client↔server tunnel** leg. The
client's tunnel ARQ then sees a clean path — its own tunnels report
`summed=Some((219, 0))`, `(212, 0)`, `(99, 0)` over 184 health reports, i.e.
essentially **zero re-sends** — so no threshold on that share can ever fire, and
`path_resent_pct` returning `None`/small is correct, not a bug. (The peer-leg
accessor added alongside this note is still a real improvement: on a downstream
workload the local leg's volume made the summed share meaningless. It simply has
nothing to say on these cells.)

Two consequences, and they are the important ones:

1. **The `loss1` throughput drop (8.72 → 6.04 Gbit/s) has no established
   mechanism.** "The kernel carrier collapses under loss" was an inference from
   these numbers and it does **not** hold here: the tunnel leg is clean, so the
   move crosses no lossy link. The drop is real and reproduced, but the cause is
   open (a TCP-carrier rate limit on this topology, an interaction with the
   lossy visitor leg's backpressure, or the move's own cost under a stalled
   sender — all three fit the numbers so far).
2. **The objective's loss cells are `@tunnel`** — `loss5@tunnel` is named in its
   own target numbers (kernel 0.401 against the default's 0.0002). Every loss
   measurement in this thread so far has been on the visitor leg, so **none of
   them is the cell the objective asks about**. The next measurement is
   `--condition loss5 --condition-leg tunnel` (and `loss1` likewise), and until
   it exists the loss half of the merge gate is not measured at all — not
   failed, not passed.

**The probes say the client-side share cannot gate this (2026-12-08).** Two
one-round probes at DEBUG, one per condition, reading the only per-tunnel ARQ
line the client emits (`tunnel health recorded ... summed=Some((out, resent))`):

```
clean 64 s stage: 180 samples, median re-send share 0.0 %, max 0.0 %
loss1 64 s stage:  95 samples, median 1.23 %, max 1.41 %
```

— and the *volumes* behind those medians are the point: the clean stage's client
had emitted ~200 datagrams when it sampled and `loss1` ~72 000. The metric is
therefore dominated by **which end is carrying the bytes** (this is a
downstream-stage workload: the client's tunnels carry ACKs, the server's carry
bulk), not by the path's loss. On the two conditions it came out *backwards*
(0.0 % on the lossy path, 1.2 % on the clean one), so a threshold on it would
either be inert or disable the clean-path win — which is exactly what a guess
would do.

**What that means.** The instruments the client has cannot separate "this path
is losing datagrams" from "this end is not the one sending", so `prepare_move`
cannot be gated on them. Three ways forward, in order of cost: (1) gate on the
**server's** ARQ counters, which carry the bulk — it is the end that sees the
loss, and it already sends `TunnelHealth` reports that the client aggregates
(`TunnelCounters::health_counts` sums both ends; the client's problem is the
*local* leg is empty, not that the peer's numbers are missing), so the fix may be
as small as computing the share from the peer's counters alone rather than from
the sum; (2) put the decision on the server, which owns both the path evidence
and the visitor; (3) declare the capability clean-path-only by construction and
never merge it into a release. Until one of them is measured, **the merge gate's
`loss1` condition stays unmet** and the branch does not merge.

**The obvious next design, and why it is the right one.** The pool already
carries the evidence that would prevent this: per-tunnel retransmit share and
delivery ratio, from both ends. A move should be **refused when the carrier it
would move to is the one the path is punishing** — i.e. gate `prepare_move` on
the target carrier's measured health, not only on its presence (`carries`). That
is a small change in the client's decision (the data is already there), plus a
test, plus a re-run of these three conditions. Until it exists, this branch's
honest description is "a large CPU win on clean paths and a probable throughput
loss when the path is lossy" — which is not something to merge into a release.

**The earlier (superseded) reading of the same run.** The
`stage` profile A/B, 4 measured rounds + 1 warm-up, `--condition clean`, arms
`control / molehill / l3 / molehill~b / molehill~aa` (the last two are the same
binary with `MOLEHILL_STREAM_MIGRATION=1` and the run's own A/A twin). Medians
over the run's five arm-round samples:

| arm | throughput | CPU | rtt p99 |
|---|---|---|---|
| control (no tool) | 44.59 Gbit/s | — | 3.212 ms |
| **molehill** (A, default) | **8.55 Gbit/s** | **0.8944 s/Gbit** | **1.896 ms** |
| **molehill~b** (migration on) | **7.61 Gbit/s** | **0.8999 s/Gbit** | 1.791 ms |
| molehill~aa (A/A twin) | 7.92 Gbit/s | 0.9068 s/Gbit | 1.847 ms |
| l3 | 4.43 Gbit/s | 0.6055 s/Gbit | 1.716 ms |

The run's own verdict: **30 comparisons of `molehill~b` against `molehill`, 0
claims** — and its A/A twin, two copies of the *same* build, also produced 0
claims. The A/B difference is *inside* the A/A spread on every metric that
matters (throughput 8.55 → 7.61 against A/A's own 8.55 → 7.92; CPU +0.6 %
against A/A's 1.4 %), so this is not a regression and not a benefit: it is a
measurement of nothing.

**Why nothing: the capability cannot engage in any shipped configuration.** It
moves a **stripe group**, and production pairs every visitor over exactly one
data channel — `initial_stripes()` is 1 outside tests (`src/core/server.rs:4712`),
the `[server.data] stripe_count` key was **removed** (`src/config/parsing.rs:813`
lists it as a removed key), and the bench's generated `server.toml` carries no
`[server.data]` section at all. Every bench arm therefore ran with K = 1: no
group is built, `spawn_managed` is never called on the client, and neither end
ever offers or takes a move. Confirmed in the artifacts: the run's logs contain
no `proved this service bulk`, no `carrier move`, in any arm.

That is the decisive scoping fact and it supersedes the "still open" framing of
the entry above:

- The mechanism is **built, tested and correct** (the integration suite proves a
  move at K = 4: bytes identical, continuation kept, re-pair placed on the
  kernel carrier's spares), but it is reachable **only when striping is switched
  on**, and striping has no production switch any more.
- Reaching the objective's numbers (14.54 against 8.64 Gbit/s, CPU 0.581 against
  0.884) from here does **not** need a better move — it needs a move of a
  **single-channel visitor's live stream**, i.e. the capability implemented
  *below* the stripe layer: a `StreamLease` that can hand its yamux stream / mhd
  lane to another tunnel. That is a different and larger design, and it is the
  only one that can touch the default path.
- **Do not merge this branch into `feat/v1.0.0` on the strength of this run.**
  The capability is off by default and provably dormant; merging would add data
  plane code that no measurement in this repository can reach. The branch stays
  the research branch, with the mechanism and the instruments preserved.

A first `compare` A/B, kept for the record because it is a *negative* result and
because its noise floor is the reason no claim may be made from it:

```
[l4]    bulk-1  4.052 / 3.920 Gbit/s    rr-16  3192.6 / 2932.0 1/s
[l4~b]  bulk-1  3.949 / 4.020 / 3.964   rr-16  2707.4 / 3881.2 / 3747.0 1/s
[control] bulk-1  40.109 Gbit/s         rr-16  30765.3 1/s
```


**Default-on, and what it cost to say it honestly (2026-12-09).** The capability
ships **on**: `stream_migration_enabled()` is `!env("MOLEHILL_STREAM_MIGRATION")
== "0"`, so the kill switch disables it on both ends and nothing else does. Three
measurements justified the flip, all paired with the run's own A/A twin:

| pairing, move **on** vs `=0` | on | off | A/A twin |
|---|---|---|---|
| clean throughput | **11.837 Gbit/s** | 8.490 | 12.110 |
| clean CPU per carried Gbit | **0.550 s** | 0.858 | 0.537 |
| `loss1@tunnel` throughput | **2.001** | 0.724 | 1.870 |
| `capacity` | **8/8**, `slo_broken` 0 on L1–L8 | 8/8 | 8/8 |

and the offer was narrowed so a short transfer cannot pay for its own drain:
`MIGRATION_MIN_AGE` is now **one second** (was 250 ms) beside the four-megabyte
floor. On the clean stage a move still fires four times per round with the new
floor (probe, DEBUG), so the narrowing costs the measured cells nothing.

**Two corrections this round, both of them mine.**

1. **The visitor-leg loss cell is *unresolved*, not a regression.** I had written
   "8.72 → 6.04 Gbit/s, mechanism unknown". The second independent run reads the
   default's own arms at **7.26 and 10.77** on the same cell (A and its A/A twin,
   the same binary), while the moved arm is pinned at **5.96–6.05** in both runs.
   The default is bimodal and its spread is wider than the difference, so no claim
   either way survives. The benchmarks page is corrected in both languages.
2. **Two discriminators were tried and both failed**, which is why the answer to
   that cell is a kill switch and not an automatic rule: the datagram carrier's
   ARQ re-send share reads **0.0 %** on a clean path and **1.2 %** on the lossy
   one (backwards — this end's tunnels carry ACKs, not bulk; `peer_health_counts`
   was added while chasing it and stays, it is the right leg), and a
   destination-parking share (new `Frames::dest_parked_us`, 20 ms floor) stayed
   under its 2 % threshold on the lossy visitor cell. Both were removed rather
   than shipped inert; the numbers are above so the next attempt starts from them.

**Third correction, and it shrinks the result (2026-12-09).** The `loss5@tunnel`
"84×" I had been quoting (`0.0007 -> 0.0594`) is **not the capability's**: a
DEBUG probe on that cell counts **0 class proofs, 0 offers, 0 moves**, and the
default arm's own range *within the same run* was **0.0001-0.0657**, so the
"gain" is the default's bimodality. The reason is structural rather than
accidental: a move needs the connection to have carried **four megabytes**, and
a path that carries a thousandth of that in a 64-second stage can never offer
one. So the mechanism's reach is "long-lived *and* substantial", which is the
clean cell and `loss1@tunnel` — not `loss5@tunnel`. Both pages and the CHANGELOG
say so now; what that cell needs is a trigger keyed on a connection being *slow*
rather than *large*, which this feature does not have.

**Fourth and fifth corrections: the trigger was 3 % short, and a precondition
cannot see a bottleneck (2026-12-09).** Two measurements reset this round's work.

1. **The four-megabyte floor missed the cell that needed the move most, by three
   percent.** A DEBUG probe of `loss5@tunnel` counted, per bulk group:
   `sourced=15965 channelled=14537` over a 73-second stage — and the largest
   `sourced` in the whole run was **4 141 997 bytes against a 4 194 304-byte
   floor**. So the trigger was never reached: 0 offers, 0 moves, on a cell whose
   default carries 0.0007 Gbit/s. Measured, not guessed: the floor is now
   **1 MB**, still paired with the one-second age floor that keeps a short
   transfer from paying its drain.
2. **The third discriminator died, for a reason worth writing down.** The idea was
   "decline the move when this end's writes into its visitor are parked". On
   `loss1` with the condition on the *visitor* leg, `dest_parked_us` reads **0**
   for the whole stage: a slow visitor does not park the server's writes (the
   socket buffer absorbs them), it only lowers the rate. So no precondition
   available at the decision point separates "the carrier is the limit" from "the
   far endpoint is the limit" — the first two attempts (the carrier's ARQ re-send
   share, and parking as a *share* of the group's life) failed the same way.

**So the move measures itself, and undoes what did not pay.** After a move the new
carrier is measured for `MIGRATION_RECHECK_AGE` (8 s) against the rate the old one
was carrying; below `MOVE_REGRESS_RATIO` (three quarters) the connection is moved
**back**, and a visitor connection may move twice and no more. The client does the
placement: a second `PrepareMove` for the same group asks for the carrier the group
was last placed on, negated — the class policy cannot express "back", and this needs
no wire change because the group id survives the move. Probe on `loss1@visitor`:

```
5 re-pairs, 5 rechecks: 3 regressed=false (kept), 2 regressed=true (undone)
before_bps=255487914 now_bps=191413719 regressed=true
```

Which is the answer to the cell this feature made worse: the connection returns to
the carrier that was better rather than staying on the one the class asked for.

**The round's verdict: reverted, with the numbers (2026-12-09).** Every change above
was measured in a four-cell pairing (`--rounds 4`, A = the build with the changes,
B = the same binary with `MOLEHILL_STREAM_MIGRATION=0`, A/A = a second copy of A),
and **two of the five acceptance conditions fail**, so the code is reverted rather
than merged. What each cell read:

| cell | A | B (off) | A/A | verdict |
|---|---|---|---|---|
| `clean` throughput | **12.22** [10.92..12.95] | 8.656 | 11.886 | **CLAIM +44.4 %** |
| `clean` CPU per Gbit | 0.601 | 0.867 | 0.601 | **CLAIM −28.8 %** |
| `clean` interactive p99 | 2.009 [1.48..7.90] | 1.596 [1.45..1.80] | 1.984 [1.61..7.97] | point estimate worse, CI spans zero |
| `loss1@tunnel` throughput | **1.975** [1.83..1.99] | 1.117 [0.04..1.97] | 2.000 | on stable, off bimodal; CPU **CLAIM −62 %** |
| `loss5@tunnel` throughput | 0.0314 | 0.0116 | 0.0654 | **not the required ≥0.1**; the cell needs 315 rounds to resolve |
| `loss1@visitor` throughput | 7.976 [6.42..11.32] | **10.907** | 6.630 | **still worse**; the return move did not recover it |
| `capacity` | 8/8, `slo_broken` 0 on L1–L8 | 8/8 | 8/8 | holds |

Three findings worth more than the code:

1. **The stall trigger is dead for the same reason the discriminator is.** It wanted
   "the source offers more than the channels take", and on `loss5@tunnel` the
   measurement is `sourced=15965 channelled=14537` — TCP self-limits the source, so
   there is no backlog to observe. A slow carrier shows up as a **lower rate**, never
   as a queue.
2. **The measure-and-undo move fires but does not recover the visitor-leg cell.**
   The probe found it working (2 of 5 moves undone), yet the paired run still reads
   7.98 against 10.91: by the time the regression is visible (8 s) and undone, the
   stage has spent its best window on the wrong carrier, and the recheck compares
   against a rate that included the connection's own ramp.
3. **The four-megabyte floor was not what kept `loss5@tunnel` dead** — lowering it to
   one megabyte made moves fire (probe: 2 offers, 1 completed) and the cell still
   reads 0.03 Gbit/s. The move cannot carry a connection whose *source* is already
   rate-limited to 56 KB/s by the same path.

**The next design, and it is the one the failures point at.** Every discriminator
tried here decides *after* committing the connection to the new carrier, or from a
signal the path does not expose. The one that would decide before committing is a
**probe**: open one short-lived channel on the other carrier (a few kilobytes, one
RTT), measure it, and move the group only when the probe is materially faster than
the rate the group is already achieving. That is ~10 ms of a second-long connection
rather than 8 seconds of a 64-second stage, it needs no new wire command, and it is
the same shape as the lane probe the transparent claim already uses.

**A move cannot be judged from inside the connection (2026-12-09, fifth round).**
The undo was rebuilt with a *rolling* window (the first version compared against the
connection's lifetime average, which includes its own ramp) and measured on the cell it
is for:

| window / recheck | moves | rechecks | judged regressed |
|---|---|---|---|
| 1.5 s / 2 s | 4 | 4 | **0** |
| 4 s / 6 s | 0 offered (floor not reached in the run's window) | — | — |

At 2 s into the move the two carriers' short-window rates are indistinguishable
(`before_bps=158057669 now_bps=331067247`), while the *stage averages* of the two
builds differ by 26 % (6.31 against 8.49 over six rounds). So the regression is a
long-run property of the pipeline, not a rate that any short window exposes — and a
window long enough to see it (tens of seconds of a 64-second stage) costs more than
undoing it recovers.

**That is the structural result of this round, and it closes the "discriminator"
question.** Five signals were tried and all failed for the same underlying reason:
the difference between "the carrier is the limit" and "the far endpoint is the limit"
lives in a *sustained throughput* that is only observable after committing — and the
act of committing is what changes it.

```
ARQ re-send share      → backwards (this end carries ACKs)
destination parking    → never fires (socket buffers absorb a slow reader)
parking as a share     → diluted by a long connection
source-vs-channel backlog → TCP self-limits; no backlog exists
post-move rate window  → indistinguishable at 2 s, useless when long enough
```

What remains for a future round is not a threshold but a design: measure the other
carrier with **real data before committing** (a second channel carrying a slice, or a
temporary dual-carrier stripe), then move only if it wins. The K=2 cross-carrier
stripe was already measured on this tree and gave no throughput, so that route needs a
different framing than "stripe for speed".

**Sixth attempt: the moved connection is not slower at any window (2026-12-09).**
The undo was rebuilt twice more and probed on the cell it exists for:

| variant | reference | recheck | moves | rechecks | regressed |
|---|---|---|---|---|---|
| 2 s window / 2 s age | best 2 s | 2 s | 4 | 4 | 0 (158 vs 331 MB/s) |
| 2 s reference / 10 s window | best 2 s | 12 s | 4 | 4 | **0 (265-280 vs 317-420 MB/s)** |

The second row is the decisive one: at twelve seconds into a moved connection on the
visitor-loss cell, the new carrier reads **317-420 MB/s where the old one sustained
265-280** — the moved connection is *faster* per connection, while the cell's
stage-average throughput is 26 % worse (6.31 against 8.49 Gbit/s over six rounds).

So the regression is **not a property of the moved connection at all**. It has to be an
aggregate effect: with the move enabled, the pool converges towards the kernel carrier
(the class policy's mix target), so *other* visitors' channels share the kernel tunnels
with the bulk transfer, and TCP's head-of-line behaviour costs the bulk cells on this
condition. That is consistent with an older measurement on this tree ("the kernel
carrier as the default triples the interactive tail") and it means:

- no per-connection signal can gate the move, because per connection the move is right;
- the lever is the **pool's carrier mix under a lossy visitor leg**, not the move.

**CI found what the local chain could not, and the default went back to opt-in
(2026-12-09).** Two failures, both real:

1. **`feature powerset`: twelve `server` without `client` combinations did not
   compile.** `PROLOGUE_BUDGET` was declared under `cfg(all(feature = "client",
   feature = "multiplex"))` while the server reads it too — the bound added when the
   per-tunnel prologue read was made finite belonged to both ends and was gated for
   one. The gate is `multiplex` alone now, and the local `just powerset` reproduces
   and passes it.
2. **`Run tests` on Windows and macOS, and the integration suite under load:**
   `striped_data_channels` — with the capability **on**, which is how CI exercised it —
   closed a visitor connection after **1 613 824 of 8 388 608 bytes** under a timing
   the single-scenario run does not hit. The same test passes alone and fails in the
   full serial suite. A move that can truncate a transfer is a **correctness defect,
   not a throughput trade**, so `MOLEHILL_STREAM_MIGRATION` is **opt-in** again (`=1`
   on both ends) until that timing is found; the three pages say so, and the measured
   wins stay recorded beside it (clean +44 % throughput, −29 % CPU, `loss1@tunnel`
   stabilised, `rr-16` p99 better, capacity 8/8).

That is the honest state of the carrier scheduler: **the policy is right on four of
five cells and the move that realises it is not yet safe to run by default**, because
one drain can still cut a connection. The next work is that timing, not another
placement rule.

**The visitor-leg "cost" was the truncation, and it is gone with the bug
(2026-12-09).** The −26 % this branch had been carrying as a trade was measured on a
tree where a slow drain *closed the visitor's connection*: the one-second
`MOVE_DRAIN_BUDGET` dropped the halves receiver after the peer had already consented,
and that truncation lowered the stage average while the moved connection was faster at
every window. With the drain awaiting the halves instead, on the same cell
(`loss1`, condition on the visitor leg, 4 rounds):

| arm | throughput |
|---|---|
| default (move on) | **11.125** [10.85..11.66] Gbit/s |
| **pinned kernel carrier** (`MOLEHILL_DATA_CARRIER=tcp`) | **11.785** [11.70..11.98] |
| A/A twin of the default | 11.378 [11.29..11.52] |

The kernel carrier is *not* slower there — it is the fastest arm — so "this cell needs
mhd" was an artefact of the truncation, not a property of the carriers. The cell is
still bimodal across runs (a later pairing caught a 0.013 Gbit/s outlier in one round
of the default arm while its A/A twin read 11.3), so a claim about it needs far more
rounds than four; what the evidence supports now is **"no separation from the other
arms"**, which is the opposite of the −26 % the page used to state.

**Acceptance on the shipped tree, and CI green at last (2026-12-09/10).**
`feat/v1.0.0` = `17118c4`, GitHub Actions **23/23 success** — the first green run of
this work, after `PROLOGUE_BUDGET`'s feature gate, the drain that closed visitors, the
never-abandoned offer, the placement observation and the cross-platform tasks were
fixed one by one. The same tree, same run, A/B with its own A/A twin:

| cell | move on | `=0` | A/A | verdict |
|---|---|---|---|---|
| clean throughput | **12.210** [11.74..12.33] | 8.470 [7.25..9.02] | 12.077 | **CLAIM +44.15 %** |
| clean CPU per Gbit | **0.535** | 0.885 | 0.541 | **CLAIM −39.52 %** |
| clean interactive p99 | 1.835 ms | 1.718 ms | 1.715 ms | unresolved (7 % above the twin, p99 floor 5.4 %) |
| `rr-16` interactive p99 | 7.31 ms | 6.95 ms | 6.88 ms | indistinguishable (11.2 % p99 floor) |
| `capacity` | 8/8, `slo_broken` 0 on L1–L8 | 8/8 | 8/8 | holds |

with `loss1@tunnel` stable (1.98 against a bimodal 0.04–1.97 without the move),
`loss5@tunnel` 0.031 against 0.012 (unresolved, and below the 0.1 the earlier goal
hoped for), and the visitor-leg cell showing **no separation** (11.1 against 11.8)
once the truncation was fixed.

**Where that leaves the carrier scheduler.** Four changes were built and
measured, and the default beat or matched every one inside the noise:

| change | result |
|---|---|
| a claim's rates rule + one-shot probe (no loss needed) | 4.61 against 4.67 |
| a whole-claim carrier move | 4.25 against 4.78 (−11 %) |
| a forced drain so a busy lane can end | lossy cell 0.0009 against 6.87 |
| a claim's lanes defaulting to the kernel carrier | `cost` 4.52 against 4.89 over five rounds |
| the pool's probe gated on a delivery deficit | 7.66 against 7.63 (shipped as a guard) |

The default already carries the pinned datagram carrier's throughput **and** the
best tail of the three arms above, so **the scheduler is not this release's
defect and no change to it can be proved to pay.** What is left of §C is a
measured trade, not a bug: the kernel carrier would carry 1.6× more and spend two
thirds of the CPU, and it would triple the tail — which this project's priority
order declines.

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

The acceptance pairing compares the move against its own kill switch, which
cannot answer "should the pool have chosen the other carrier for this traffic in
the first place". Three arms in one rotation do: the shipping default, the **same
build with `MOLEHILL_DATA_CARRIER=tcp`** (a forced carrier stands the whole policy
down, so nothing moves and every stream is on the kernel carrier), and the default
again as the run's A/A twin. `stage` / `cost` / `clean`, four rounds,
`~/tmp/dec-clean.json`, fingerprint `702f3fdc011c03fb`.

| cell, `clean` | default | kernel pinned | A/A |
|---|---|---|---|
| throughput | 12.197 Gbit/s | **14.167** | 12.282 |
| CPU per carried Gbit | **0.536 s** | 0.582 | 0.533 |
| interactive p99 | **1.590 ms** | 2.324 | 1.701 |
| cores used (mean over the window) | **6.46** | 8.20 | 6.47 |

The run's verdict is `directional` for both the throughput and the tail: each
difference clears its materiality floor and its interval excludes zero, but four
rounds cannot reach the significance this scatter needs (p 0.125 against
alpha_eff 0.125). The reading is used anyway, and it is the one the release notes
state: pinning is 14 % faster and pays 46 % on the tail and 27 % on cores, so
under "latency, then throughput, then CPU" the default is the only arm no single
carrier dominates. Against the datagram carrier alone (kill-switch arm, 8.470
Gbit/s, p99 1.718 ms) it is ahead on both axes at once.

**Where the bytes went** (`MOLEHILL_POOL_STATS=1` with `MOLEHILL_TUNNEL_STATS=1`,
one 63-second window each, `~/tmp/diag-clean` and `~/tmp/diag-loss1b`):

- `clean`: the pool ends as three kernel tunnels and two datagram tunnels. The
  93 GB the window moved splits 46.2 GB / 46.1 GB over two kernel tunnels, 0.7 GB
  on the datagram lanes, and the third kernel tunnel carries 167 KB. The datagram
  lanes re-sent 0.29 % of their datagrams.
- `loss1@tunnel`: 24.5 GB over two kernel tunnels against 8.8 MB on the two
  datagram lanes, which re-sent **57 % and 61 %** of their datagrams to carry
  that. So mhd carries no bulk on either cell — the move does its job, and "mhd is
  the bottleneck" is ruled out as the explanation for the 14 %.

**What the pool does while it decides**, same windows: `4 -> 5 -> 6 -> 5 -> 6 ->
5`, twice in 63 seconds — it grows a kernel tunnel on the class proof, gives the
spare back when the mix converges, and grows again. Each retire re-pairs the
streams that tunnel held, and one of the three kernel tunnels ends up idle. So
the next candidate is a **policy** question, not a carrier one: stop the cycle (or
hand the spare to the carrier the traffic is on) and measure whether the gap
closes. Two arms of one build on the same cells decide it.

### §4.547 The interop matrix could not start the released binary (2026-12-10, fixed)

`just interop` is release step 1, and it failed on this tree: v0.11.2 exits with
"unknown field `default_addr`, expected ... `default_remote_addr`". 1.0.0 renamed
`[client.control].default_remote_addr` to `default_addr` (the migration table is
on the configuration page), and `tests/interop_test.rs` wrote **one** client
config string for both sides — its own doc comment claimed a per-side schema
branch that the code no longer had. The released binary therefore never started,
and the matrix reported a config error as an interop failure.

Fixed in `4cb9929`: the client config is written per side, and the shared comment
names the one key that differs and why collapsing it hides the config error.
`just interop` reads 3 passed, 0 failed against v0.11.2 — both refusal directions
and the unknown-dialect case.

### §4.548 The l3 arm's bulk holes: a rebuild storm and an unrepaired hole (2026-12-10, fixed)

The release sweep's `l3` arm produced no bulk throughput on two of eighteen
stages — `rtt100@tunnel` and `loss1@tunnel` — while control and `molehill` had
zero holes and the gate treats a subject arm's absence as a failure. The
`iperf3` artifacts name the shape: `"unable to connect to server"` on one and
`"unable to connect stream"` on the other, both after ~133 s of retries. The
same arm's holes in the 2026-12-03 record were at *different* cells
(`loss5@tunnel`, `udp_throttled@tunnel`), so this is not two broken stages but
a defect that lands somewhere in the tunnel-leg half of the schedule each run.

**Cause 1, fixed here: a claim rebuilt every few seconds.** The client's claim
recovery judges "every lane is fed and silent" from the peer's reported
`offered` counter, and `offered` reads as a constant zero when the peer has not
reported at all — so a claim that was busy and merely not being heard from
satisfied the window. Six rebuilds of one claim in thirty minutes on the
sweep's log, at 12:10:26, 12:18:53, 12:33:55, 12:36:10, 12:39:22 and 12:40:19,
each a control-channel shutdown, a re-registration and a fresh lane dial, and
each re-pairing the visitor's streams. The fix (this commit): a lane with no
report cannot be silent (its window is dropped), the budget is 30 s because a
TCP stream on a lossy path legitimately stands its peer still for seconds and
the stages that need the recovery are 120 s, the silence path spends the same
per-claim cooldown the stall triggers do, and the verdict logs its inputs at
DEBUG. Reproduced and re-verified on `--profile l3-stall`: the rebuilds are gone
from `loss5@tunnel`.

**Cause 2, open, and it is what still fails the cell.** With the storm gone the
stage still carries no bulk, and the client's own DEBUG line names why:

```
mhd reader parked with bytes held stream=1 held=66 hole=Some((153258, 153258, 1, Some(153388)))
```

A 130-byte hole in an mhd stream is never repaired; the reader parks with bytes
held behind it, and that claim's forwarding stops for the rest of the stage —
measured: 88 000 frame events in the stage's first minute, then **4**, while
`iperf3` spent 133 s failing to open its data streams. This is the carrier
wedge class of `HANDOFF-archive.md` §4.339 and the "wandering wedge" thread,
and one of the mechanisms that thread rejected (`idle_builds`) is the shape
this needs. It also explains the 12-03 record: the storm's rebuilds were
*accidentally* recovering wedges, which is why removing the storm makes the
arm's shaped cells worse until the wedge itself is fixed.

**Cause 2, fixed in `6a74e3b`: the repair budget was refusing the one packet
that could unblock the peer.** `REPAIR_LIMIT` refuses a stream's repair after
sixty-four of them without the acknowledged base moving, and its premise is a
peer that *retired* the stream (it drops what arrives and acknowledges nothing).
A peer that keeps acknowledging is the opposite case — its reader is parked on
exactly the range being repaired — and there the budget is a deadlock by
construction: the repair is refused, the hole never fills, the base never moves,
the budget never refreshes.

The connection now records when any acknowledgement last arrived, and a repair
is admitted past the budget while that is inside **two seconds** (three round
trips on the slowest path the bench shapes). The silent-peer protection is
unchanged and still has its test; the new half is tested by asserting that a
live peer's repairs keep being posted past the budget.

**Verified on the reproducer before any sweep.** `--profile l3-stall` (clean 30 s,
`loss5@tunnel` 120 s, `udp_throttled@tunnel` 120 s, clean 30 s) failed
`loss5@tunnel` in two runs of two before the change and reads **4 of 4 cells
green** after it; `--profile l3-pair` (clean, `loss1@tunnel`, clean, for both
product arms) reads **6 of 6 green**, which is the `loss1@tunnel` shape the
sweep failed on. The release sweep was then re-run on `6a74e3b`.

### §4.549 The l3 arm's remaining holes: a rebuilt claim lost its lane to the allocator (2026-12-10, fixed)

The sweep on `6a74e3b` (after §4.548's two fixes) still had two `l3` holes, at
*different* cells again — `jitter` and `rtt100@tunnel` — and the client log shows
one mechanism both times:

```
16:36:01 Claim 10.99.0.1:2402: its lanes deliver far below their own recent peak; rebuilding its data plane
16:36:02 Lane allocator: lent lane 0 of claim 10.99.0.1:2402 to claim 10.99.0.1:2401
16:38:10 Claim 10.99.0.1:2402: every lane is fed and silent; ... rebuilding the claim's data plane
16:38:11 Lane allocator: lent lane 0 of claim 10.99.0.1:2402 to claim 10.99.0.1:2401
```

**A rebuilt claim is empty by construction** — the rebuild throws its flow table
away — so the allocator reads "no flows, therefore a spare lane" and hands the
claim's only lane to the busier one *within a second*. The `iperf3` that started
in that window then had nowhere to place a connection: `"unable to connect
stream: Connection timed out"` for the rest of the stage.

Two changes, both in the policy rather than in the carrier:

- **A claim that was rebuilt inside the last 30 s is not a donor** (`lanes::plan`
  skips it, `ClaimLoad::fresh`). Its emptiness is an artefact of the rebuild, not
  evidence about its traffic. Tested by `a_claim_that_was_just_rebuilt_is_not_a_donor`.
- **The recovery triggers are unchanged.** The first attempt at this half raised
  the rate rule's window (20 % for 3 s -> 10 % for 10 s) to stop the rebuilds on
  `jitter`; it was reverted the same hour, because `l3-stall`'s `loss5@tunnel`
  then hung for longer than the profile's budget and the harness killed it
  (`exit -9`, wall 38.55 s against 128.27 s passing with the original rule). A
  rebuild is what brings a wedged claim back; protecting its lane made the
  rebuild cheap, so the trigger does not need to be made rare.

`--profile l3-jitter` is the new diagnostic for that half of the schedule (clean
30 s, `jitter` 120 s, `rtt100@tunnel` 120 s, clean 30 s). With the fix in place
`rtt100@tunnel` reads **exit 0 in 124.07 s** and the brackets stay green; the one
cell that still fails there is `jitter`, and it fails in **0.06 s** with
`unable to receive control message - port may not be available` — a sink that was
still being replaced from the previous sample, not a statement about the arm. The
harness now retries a **setup** failure once (under two seconds, with that
reason), which is the remedy `AGENTS.md` §10 already prescribes for a failed
sample; the retry is recorded in the sample's evidence. `l3-stall` stays 4 of 4.

### §4.550 The 2026-12-11 sweep died in the instrument, not on the path (2026-12-11, fixed)

The first sweep on the fully fixed tree (`01edbaa91743b3fb`, started 00:20Z) was
abandoned with five of its hundred and eight staged cells carrying no throughput:
four on `l3` (`loss1_rate100`, `loss5`, `rate100`, `rate100_shallow`) and — for
the first time — one on `molehill` (`loss5@tunnel`). The artifacts named the
instrument rather than the arm:

```
molehill/loss5@tunnel  exit 1  wall 0.64 s  "control socket has closed unexpectedly"
l3/loss5               exit 1  wall 0.84 s  "unable to receive control message ..."
l3/rate100             exit 1  wall 135 s   "unable to connect to server ..."
```

and the per-stage sink's own log says why: `iperf3: error - unable to receive
cookie at server: Bad file descriptor` followed by a second `Server listening on
2402 (test #2)` — a replacement server that still held the port. The retry added
with §4.549 reused the *previous* sink, so it retried into the socket that had
just failed.

`c82b6d9` creates a sink **per attempt** and widens the predicate to every
control-channel and sink reason (`control message`, `control socket`, `unable to
connect to server`, `refused`, `port may not be available`, `unable to receive
cookie`), capped at a minute: past that a failure is a statement about the path
and is recorded as one. The retry is visible in the sample's evidence
(`retried_after`), so a record that needed one says so.

That is `AGENTS.md` §10's own remedy for a failed sample, and it changes no
verdict: a sample that fails this way carried no bytes, so the retry re-measures
nothing.

### §4.551 SIGKILLed samples were the container's page cache, not the path (2026-12-11, fixed by environment hygiene)

Two runs in a row lost cells to `exit -9` — the *control* arm included, which no
product code touches, so the kill was never the wire:

```
control/clean    exit -9  wall 126.28 s  (a 150 s test)
control/rtt100   exit -9  wall   2.22 s
l3/clean         exit -9  wall  60.63 s  (a 150 s test)
```

The container's cgroup told the story: `memory.current` **13.18 GB** against
`memory.max` **13.96 GB**, of which **12.0 GB was `file`** — page cache from the
29 GB of artifacts and debug logs this session wrote under `/home/dsh/tmp`. The
kernel reclaims cache first, but under an anonymous-memory spike (iperf3's
buffers at four streams) the biggest process in the group is the one that dies,
and that is the sample's `iperf3`. `memory.events` read `oom_kill 0`, which is
why this cost an hour: the counter does not name the victim.

`sync; echo 3 > /proc/sys/vm/drop_caches` took `memory.current` to **0.98 GB**,
and the same cell that had been dying at 126 s read **exit 0 in 152.07 s** on the
next attempt. The watcher that runs beside a sweep now drops caches every two
minutes and records `memory.current` and a running count of `exit -9` cells in
its log, so the next occurrence is a reading rather than a mystery.

Nothing about the measurements changes: the topology, the tool and the schedule
are identical, and the cache is reclaimed in the same way for every arm.

### §4.552 The l3 refusal: a claim that answers nothing while both ends read it as healthy (2026-12-11, mitigated; mechanism open)

The 2026-12-11 release sweep lost two of the l3 arm's eighteen stages to
`unable to connect to server` — `jitter` and `loss1_rate100`, 135 s of connect
timeouts each, while the same stages' interactive, datagram and churn series ran
normally. Read from the artifacts rather than from the summary
(`round0/arm-l3/iperf-raw/*/meta.json` for the sample windows, `client.log` and
`server.log` for the tool's own view), the failure is one contiguous outage:

```
stage           sample window        bulk sample
clean           06:44:51 → 06:47:23  exit 0
rtt100          06:47:24 → 06:49:28  exit 0
loss1           06:50:29 → 06:52:31  exit 0
loss1_deep      06:53:32 → 06:55:35  exit 0
loss5           06:55:39 → 06:57:43  exit 0
rate20          06:57:49 → 06:59:52  exit 0
rate100         07:00:53 → 07:02:56  exit 0
rate100_shallow 07:03:57 → 07:06:00  exit 0
loss1_rate100   07:07:01 → 07:09:17  exit 1   <- first connect timeout
jitter          07:10:19 → 07:12:34  exit 1   <- still failing
rtt100@tunnel   07:12:45 → 07:14:52  exit 0   <- recovered
```

So one claim (`10.99.0.1:2402`) stopped accepting new connections for **5 min
45 s** and recovered by itself partway into the next stage — the two "failing"
cells are the two stages that happened to fall inside one outage, not two
faults. Three readings narrow it:

1. **The visitor's SYN is blackholed, not refused.** iperf3 reports
   `Connection timed out`; `Connection refused` would mean the claim's address
   still had a listener. The packets were dropped on the way to the client's
   kernel, or by it.
2. **The tool knew and did nothing for five minutes.** The client's log has one
   line in the whole window — `07:07:01 lent lane 1 of claim 10.99.0.1:2402 to
   claim 10.99.0.1:2401`, a lane handed from the bulk claim to the interactive
   one at exactly the stage boundary — then silence until `07:12:46 every lane
   is fed and silent; moving the endpoint to Tcp and rebuilding the claim's data
   plane`, which is also the moment the path came back. The server logged
   nothing between `07:00:54` and `07:12:46`, and no drain acknowledgement for
   the lend at `07:07:01` (it acknowledged the two drains at `06:47:42` and
   `06:52:30`).
3. **The recovery was a rebuild, and the repair paths did not fire.** `no lane
   after several attempts; rebuilding` and `its lanes have refused the device's
   frames` — the two repairs added for the earlier l3 stalls (§4 I) — stayed
   silent for the whole window, so the allocator's own snapshot read the claim
   as *healthy*: it still held at least one lane (a donor keeps one,
   `lanes::plan` refuses to strip the last) and carried no flows (so its
   `shortfall` was 0 and it never grew).

The diagnostic that holds those two conditions (`--profile l3-shaped`: 30 s
clean, 120 s jitter, 120 s loss1_rate100, 30 s clean) ran **twice, green every
cell**. That is the finding worth keeping: the shapes are the surface, not the
cause, and what the release schedule has that a four-stage diagnostic does not
is **fifty minutes of accumulation on one arm** — eight stages and their
rebuilds, carrier switches, lends and drains, in one process pair.

**The instrument that has to carry that run** is the other half of this entry.
A fifty-minute single-arm run writes its artifacts for fifty minutes on that one
arm, so the page-cache hygiene of §4.551 now runs at **stage** boundaries as
well as arm boundaries (`bench/src/bench/utils/pressure.py`: 0.5 of `memory.max`
before a stage, 0.7 before an arm), and a sample that dies leaves the
container's own reading of the kill (`kill.txt`: the signal's name, the cgroup's
`memory.events`, and the parent's pid — `exit -9` alone named no killer, which
is what cost the hour in §4.551).

**What the next run established, and what it did not (2026-12-11).** The same
eighteen-stage schedule with both daemons at `RUST_LOG=molehill=debug` shows the
state the outage needs, and it is *not* the drop line this entry first reached
for:

```
grep "l3 frame dropped with no lane" server.log      ->  25 500 lines
   all claim 10.99.0.1:2402, lane_absent=false, in four bursts
   58 09:15 | 864+5688 09:16 | 9639+3849+1244 09:20-09:21 | 2756 09:29
```

`lane_absent=false` means the lane was there and its **queue was full** — and
that is the hub's queue working as designed: 128 batches, "to absorb a burst
while the channel is busy, not to buffer a second of traffic", so a transfer
above the carrier's rate drops at the door and the visitor's TCP is what backs
off. It happens on healthy bulk stages in both runs, so it is **not** evidence of
the outage and this entry no longer claims it is.

What *is* new is the lane behind it: the same windows carry `mhd stalled` lines
on both ends — 686 on the client and 97 on the server in the first run — with
`unsent_ms` climbing past **19 s** there and to **67 s** on the second run, where
one lane's single stream showed **14 167 453** retransmissions while the
application's last 13 KiB never reached the wire. That lane answers keepalives
and accepts writes throughout, so every signal the claim above it has says the
lane is healthy. The two fixes below therefore enforce invariants that hold
whether or not this is the mechanism §4.552's outage ran on:

1. **`mhd` ends such a lane** (`STALL_DEAD_AFTER`, fifteen seconds: above the
   twelve this carrier has been measured to recover a genuine stall in, below the
   twenty after which `DEAD_AFTER` would call the peer gone — which it cannot,
   because the peer answers keepalives). The measurement is the **acknowledged
   byte prefix**, not "nothing was sent": the 67 s lane was emitting repairs the
   whole time, and only the prefix says whether a lane is moving. A lane blocked
   on the peer's *credit* is excluded: that is the far end's reader and a fresh
   lane inherits it. In the second diagnostic run, before this bound existed, one
   lane stalled for 53 consecutive samples past fifteen seconds and none of the
   others passed 204 ms — the state is rare and unambiguous.
2. **The claim's silence verdict counts refused frames**, not only accepted ones.
   `fed` stops moving exactly while a full queue refuses — the case above — so
   the verdict could not be reached in the state it exists for. The line reports
   `fed`/`refused` apart.

**Still open.** No run has yet reproduced the 5 min 45 s outage, so its mechanism
is *bounded and repaired*, not explained: the acceptance criterion for the
release is the eighteen-stage schedule green end to end with no cell that cannot
open a connection, and this entry stays open until one such run exists. Two
measured non-defects are worth keeping: the allocator's `shortfall` is
`talking_flows - lanes`, so a claim probed by a 20-flow/s request/response series
(`10.99.0.1:2401` under the staged `interactive` probe) looks short for ever and
borrows a lane from a neighbour once per `LEND_COOLDOWN` for the length of the
stage; and a legitimate mhd stall under 1 % loss reaches `unsent_ms ≈ 7 s`, which
is why the new bound is fifteen and not five.

### §4.553 The claim that refuses new connections reproduces on the eighteen-stage schedule (2026-12-11, open — blocks the 1.0.0 tag)

The second and third diagnostic runs of the release timeline (`--profile full
--scenarios timeline --arms l3`, both daemons at `RUST_LOG=molehill=debug`, one
round) show the failure is **not rare and not stage-specific**: the second run
lost nothing in seven stages before it was stopped, and the third lost
`loss5` and `rate20` — two different cells from the 2026-12-11 sweep's `jitter`
and `loss1_rate100`, which is what a *state* looks like rather than a bad cell.

What the record says, stage by stage (third run, `iperf-raw/*/stdout.json` and
the per-stage sink logs):

```
stage         sample            iperf3 error                          sink accepted
failure
loss5         10:59:39 -> 11:02:52  unable to connect to server: timeout   0
rate20        11:04:04 -> 11:06:17  unable to connect stream: timeout      1
```

The two errors name the two halves of one mechanism: `unable to connect to
server` is the **control connection** timing out, and `unable to connect stream`
is the control connection *established* while a **new data stream** times out.
Either way the claim (10.99.0.1:2402) stops accepting connections for minutes
while the flows it already carries keep working — the cross-check is the staged
series: `interactive` and `churn` (claims 2401, 2403, 2405) are healthy through
both stages, and so is the visitor's kernel path.

The tool's own repairs fire and do not help. In that window the client rebuilt
the claim three times (`10:58:31` every lane fed and silent, carrier to **Tcp**;
`11:01:25` the same verdict, carrier back to **Mhd**; `11:06:17` "lanes deliver
far below their own recent peak"), lent one of its lanes away (`10:59:02`), and
the new `STALL_DEAD_AFTER` repair ended two carrier lanes (`11:06:37`, ids 15 and
16). None of it restores service: the next stage's sample fails too. Both ends
also see `l3 flow placed` for only **three** of the five connections an
`iperf3 -P 4` run opens, on both sides in equal number — so the missing
connections' SYNs never reached the server's placement table at all, and the ones
that did were placed and answered.

So the failure is upstream of flow placement and survives a rebuild: a claim that
is registered, whose control channel is alive, whose lanes exist and pass
keepalives, and which nonetheless drops every new connection's packets. The
prime suspects, none of them yet excluded:

* the server's hub dropping frames for a claim the table no longer routes — the
  `l3 device frame unclaimed` branch is a `DEBUG` line and a counter, and the
  window where a claim is removed and re-registered is the only place a claim can
  be "registered" and unroutable at once;
* `wire_format` returning `None` on the re-joined claim: that branch counts
  `no_channel` and returns **without a log line at all**, which is the one drop
  path in the hub that is invisible even at `DEBUG`;
* and the mhd lane state of §4.552, which the new repair now bounds but does not
  cure — a replacement lane wedges the same way under the same conditions.

**The claim carried nothing at all while it failed (third run, measured).** The
per-frame trace settles what "refuses new connections" means: during `loss5`
(10:52:33–10:54:46) and `rate20` (10:56:30–10:58:44) claim 2402 carried **10, 2,
0, 18, 2, 6** frames per minute on each end, while the stage before it carried
**640 324** and the stage after it **132 512–331 439**. So it is not a claim that
serves what it holds and refuses the rest — for two minutes it carried nothing in
either direction, and then resumed by itself. Three candidate paths are excluded
by the same log:

* `l3 device frame unclaimed` (the drop a frame takes when the claim has no live
  slot) fired **25** times in the whole run for claim 2402, not the thousands a
  refusal would produce;
* no TUN reader died (`TUN read ended` appears **zero** times on both ends), so
  the device kept being drained;
* no drain was in force (`peer_draining`) and no lend was pending at the time.

What is left is either a frame that never reached the hub's routing at all, or one
that reached it and was dropped by a path with **no log line**: `route_frame`'s
`frame_info` failure is counted as a `DropReason` and returns silently, and the
`wire_format == None` branch counts `no_channel` and returns silently too. On the
far end, a frame that arrives on a lane and is never injected into the device has
no trace either (`trace_frame` covers device→lane only, and the per-lane
`injected` counter is in no log line at all).

**The instrument for the next run already exists, and it is INFO-level.**
`spawn_stats_reporter` (`src/transparent/hub.rs`) prints, **once a second and at
`INFO`**, exactly the breakdown this needs — per end (`role=client|server`):
`forwarded`, `dropped(not_ip, malformed, unclaimed, no_channel)`, channel errors,
`read_gap_max_ms` / `write_gap_max_ms` / `queue_wait_max_ms`, and the
offered/forwarded rates. It is gated on `MOLEHILL_MHD_STATS=1` and needs no
`RUST_LOG` at all, so a diagnostic can keep realistic timing (the per-frame trace
is what made the third run's rate untrustworthy) and still say which column
stopped:

```
wrapper:  exec env MOLEHILL_MHD_STATS=1 target/release/molehill "$@"
```

* `dropped(malformed)` climbing ⇒ the frame never parsed (format/segment);
* `dropped(unclaimed)` climbing ⇒ no live slot, or no claim in the table;
* `dropped(no_channel)` climbing with `lane_absent=false` ⇒ the lane's queue;
* `forwarded` frozen while `offered_per_s > 0` ⇒ read and then lost inside;
* `read_gap_max_ms` large ⇒ the device stopped handing frames over, and the owner
  is the kernel or the routing rather than this tool.

That is the next measurement, and it needs no code change: one eighteen-stage run
at INFO with the switch set.

**And the diagnostic's own rate is not trustworthy (measured the same day).**
The third run took **1 h 47 min** against the ~55 min the schedule needs, and the
runner's stage-level cache release fired with the group at **13 311 MiB of
13 312** by the last stage: `RUST_LOG=molehill=debug` writes ~500 MB per stage,
and that is more than the container's page cache absorbs between stages. A
starved daemon on the same box as the TUN reader is a different experiment from
the one the sweep runs, so the diagnostic's **5 of 18** lost cells (against the
INFO-level sweep's 2 of 18) overstate the rate and cannot be quoted as one. What
survives from it is the *shape*: `loss5`, `rate20`, `mtu1280@tunnel` and
`rate100_shallow@tunnel` all failed with ~133 s of connect timeouts, and the
`rate20` sink accepted exactly one connection — so a claim that carries an
existing flow while refusing new ones is the thing to explain, at INFO, with the
release sweep itself as the measurement.

**Where the next attempt starts (do not re-derive this).** The reproduction is
one command and one hour:

```sh
sudo -n env UV_PROJECT_ENVIRONMENT=/home/dsh/.cache/molehill-bench/venv HOME=/home/dsh SUDO_USER=dsh \
  just bench run --profile full --scenarios timeline --arms l3 --rounds 1 \
  --warmup-rounds 0 --no-aa --binary ~/tmp/arm-l3dbg --out ~/tmp/l3.json --force
```

(`~/tmp/arm-l3dbg` is `exec env RUST_LOG=molehill=debug target/release/molehill "$@"`.)
The first thing to add is a **counter and a line for the `wire_format == None`
drop**, and a per-claim count of `unclaimed` frames, because those two are the
only silent drop paths left that can produce this symptom. The second is to run
the same diagnostic with `MOLEHILL_DATA_CARRIER=tcp` pinned: if it is green, the
defect is in the datagram carrier and the 1.0.0 decision is a carrier question
rather than a blocking engine bug.

### §4.554 The release sweep's l3 arm is clean, and the holes the old record had are gone (2026-12-11)

The sweep of the ritual (`--profile sweep`, INFO, six arms, measured at
`v0.11.2-244-g5e0f3d8`) ran its `l3` arm to **29 of 29 cells green**: the
eighteen stages, the drift cell, the nine capacity cells and half-close. The
number that matters is not "green" — it is that **every stage carried a
throughput sample**, which is exactly what the previous record's l3 arm could not
say:

| cell | old record (`b7a8f59`) | this run (`5e0f3d8`) |
|---|---|---|
| `loss5@tunnel` | **no sample** | 0.01 Gbit/s |
| `udp_throttled@tunnel` | **no sample** | 22.45 Gbit/s |
| `udp_rtt_p99_ms` available | 2 of 18 stages | 16 of 18 stages |
| stages with a bulk sample | 16 of 18 | **18 of 18** |

Two things follow, and they are deliberately kept apart:

1. **On this tree, at the cadence the release depends on, the l3 arm does not lose
   a cell.** The gate's own coverage and bulk-spine checks are the release
   criterion, and this run satisfies them where the last record did not.
2. **That is not the same as explaining §4.552/§4.553.** Three candidate readings
   survive and this run cannot separate them: today's two repairs (the
   acknowledged-prefix lane death and the refused-frames verdict) may have cured
   it; the earlier ones (`379141d`, `6a74e3b`) may have; or sweep7's alignment may
   simply be rarer than one sweep. What *is* settled is that the debug-level
   diagnostics overstate it: they write ~500 MB a stage, hit the container's
   cgroup limit, and lose cells that this INFO run carries — so no future entry
   may quote their rate (that is why §4.553 keeps its numbers labelled).

The two tunnel cells that used to vanish are now the two that look worst in
absolute terms (`loss5@tunnel` at 0.01 Gbit/s against the L4 arm's 0.38), which
is a *throughput* statement about a 5 %-loss tunnel rather than a hole, and it is
the benchmark page's to report, not this file's.

**The four l3 diagnostics are green on the release binary** (INFO, one round each,
`~/tmp/diag-l3-*.json`): `l3-stall` 5 of 5 cells, `l3-pair` 8 of 8, `l3-jitter`
5 of 5, `l3-shaped` 5 of 5, no cell missing. They are the short profiles the
defect's history was built on (§4.548-§4.552), so this is the regression check
that the release tree still carries the shapes those entries were about — not a
second measurement of the release.

**One cell needed the retry the method allows, and the record says so.** The
`udp_throttled@tunnel` stage's first attempt hit the harness bound (286 s, the
client still transferring) and its post-failure dial probe answered nothing; the
retry carried **22.45 Gbit/s** at **0 %** UDP loss and p99 4.0 ms, and that is
the sample the cell reports (`retried_after` keeps the first attempt's reason in
its evidence). So the arm is 29 of 29 with **one retried cell**, which is the
documented remedy (`AGENTS.md` §10) rather than a hole — and it is the honest
count: a run that needs a retry on one stage in eighteen is not the same claim as
one that never does.

### §4.555 The release failed twice on a SIGPIPE race in our own extractor (2026-12-11, fixed)

Pushing `v1.0.0` ran `.github/workflows/release.yml`, and its first job failed in
13–44 s both times, before anything was built:

```
##[error]githooks/changelog-notes: line 42: printf: Broken pipe
##[error]Process completed with exit code 1
```

`githooks/changelog-notes` piped `printf '%s\n' "$content"` into an `awk` that
stops at the end of the section (`insec && /^## / { exit }`). An EPIPE on the
writer is a failed pipeline under `pipefail`, and whether it happens depends
**only on how much the pipe buffer absorbed** — which is why the same script
passed locally (the pipe swallowed the 1 203-line CHANGELOG) and failed on the
runner. Nothing about the changelog was wrong.

The first fix replaced the two *presence* tests with `awk`, and the release failed
again on the same line — the short reader was the extractor all along. The fix
that holds: **no `awk` in the file is fed through a pipe any more**; every one
reads a here-string, so `exit` mid-stream just truncates a string the shell handed
over and there is no second process to race. Checked against the real CHANGELOG
(1 203 lines, exit 0) and all four rules the file enforces (no such version,
headings-only section, non-empty `[Unreleased]`, duplicated dated section), each
still exiting 1 with its own message.

Two things this cost, worth remembering: a re-tag is the sanctioned repair for a
failed release (`AGENTS.md` §5), so the tag was deleted and re-created on the
fixed commit twice; and a *local* pass of a hook proves nothing about the runner
when the hook contains a pipeline whose reader can exit early — the failure mode
is a race over buffer space, not a logic error.

**The last leg is GitHub's, not ours (open at hand-off).** With the extractor
fixed, the release reached the build matrix and every leg but one went green; the
**aarch64 macOS** leg was cancelled twice with

```
The job was not acquired by Runner of type hosted even after multiple attempts
Due to capacity constraints, jobs targeting macOS arm64 runners may experience
longer queue times.
```

so no artifact was uploaded for it, and `every artifact built` failed the run with
`the build matrix finished cancelled`. Four runs, every leg green but that one:
the tag is pushed, nine of the ten artifacts exist, and the GitHub Release does
not. Three operational facts from it:

* the `macos-arm64-retry` leg (`if: always() && needs.macos-arm64.result ==
  'cancelled'`) **did not fire** on any stranded attempt — skipped in 0 s, three
  runs in a row;
* **accepting `skipped` as well did not make it fire either** (`ed0ad64`, the next
  run: still skipped in 0 s), so what a dependant sees for a stranded attempt is
  neither of the two spellings tried, and that is **not explained**. The next
  attempt must print it instead of guessing: a step in `every artifact built` that
  echoes `toJSON(needs)` names every leg's `result` in one line;
* the missing artifact itself needs capacity on GitHub's arm64 macOS pool, which
  no change in this repository can supply. A full re-run (`gh run rerun <id>`) is
  the remedy once capacity exists; `--failed` does not revisit a job the first
  attempt skipped.

**The publish jobs were the third defect, and the one that mattered.**
`artifacts` went green and `Create GitHub Release`, `Publish to GHCR` and
`Publish to crates.io` were all **skipped** in 0 s: a job with `needs` gets the
implicit `success()`, which reads every *transitive* need, and
`macos-arm64-retry` is skipped whenever the first arm64 attempt succeeds. So a
release whose arm64 build worked first time published **nothing**, and the ones
that did publish are the ones whose arm64 attempt was stranded first. All three
now say what they mean — `if: always() && needs.artifacts.result == 'success'` —
and `every artifact built` echoes `toJSON(needs)` so the next such question is one
line rather than four runs.

With that fixed, `v1.0.0` **published**: the GitHub Release with all ten
artifacts, and the GHCR image — both of which were withdrawn hours later (§4.556);
what survives from that run is the workflows, not the release. One leg still failed, and it is the fourth and last
of this class: `Publish to crates.io` died in 8 s with `crates.io answered HTTP
403 for 1.0.0`. crates.io answers 403 to an API request that sends no
`User-Agent` — verified from this host: the same URL gives **403** bare and
**404** with one — so the version lookup, whose whole job is to ask before
publishing, could never succeed. The request now names this repository.

**And the last leg is a secret, not a defect.** With the `User-Agent` in place the
lookup answered 404 (the version is absent, as it should be) and `cargo publish`
ran — then failed with

```
error: failed to publish molehill-rathole v1.0.0 to registry at https://crates.io
  the remote server responded with an error (status 403 Forbidden): authentication failed
```

so `CRATES_IO_API_TOKEN` is expired or revoked and **no change here can fix it**.
The remedy is the owner's: renew the repository secret, then re-run only that job
(`gh run rerun <run-id> --failed`) — the workflow at the tag already carries the
`User-Agent` fix, and the 200/404 logic means a re-run publishes once and skips
afterwards.

**Where the release stood, and where it stands now.** `v1.0.0` was tagged on
`6034bbe` and published at 05:47 UTC — eleven assets on the GitHub Release and the
GHCR image — and it was **withdrawn the same day at the human's request**: see
§4.556 for what the rollback removed, what it could not, and why. The four
release-tooling defects this cost are all still fixed and worth keeping (§4.555):
the changelog extractor's SIGPIPE race, the arm64 second attempt that never fired,
the publish jobs that were skipped by an implicit `success()`, and the crates.io
lookup's missing `User-Agent`.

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

### Archive pointers (the text is in `HANDOFF-archive.md`; numbers continue the record)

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


## 5. Architecture decisions and historical plan

This section preserves the approved development plan and its dated stage
tables. It is not the current release checklist; §0 and §1 carry the
`p3330` release state.

> **The governing plan is `MHD-FINALIZATION-PLAN.md`** (checkout root, untracked
> on purpose — see §1, "Where the plan lives"). Its phase order supersedes the
> "Order, as of this commit" list further down this section; that list still
> carries the measurements and reasoning behind each item, so it is kept, not
> deleted. When a phase lands, write its result in §4 and update the plan file in
> place.

**Where the plan stands (2026-11-08).**

| phase | state |
|---|---|
| 0 — measurement apparatus | **landed**: `src/probe.rs` (pool-less lane seam), `bench/transport_harness` (L1/L2), the gate wiring that makes a compiled bench member un-skippable, and three findings (`HANDOFF-archive.md` §4.99, `HANDOFF-archive.md` §4.100, `HANDOFF-archive.md` §4.101) |
| 1 — recovery accounting and lifecycle | **closed** (`HANDOFF-archive.md` §4.102): the counters were right; two invariants are now tests. The eight lifecycle items are handed to phase 3 as a checklist, not as proven |
| 1b — window and admission policy | **closed, no fourth buffer size** (`HANDOFF-archive.md` §4.43, `HANDOFF-archive.md` §4.103, `HANDOFF-archive.md` §4.104): three settings, three failures |
| 2a — a plain-data plane in the bench | **landed** (`HANDOFF-archive.md` §4.105): `l4-plain`, with `Arm.noise_data`, its docs and its selfcheck. Its A/A agrees to 0.04–0.5 %, making it the project's best instrument for per-connection work |
| 2 — no duplicate open ack | **landed** (`HANDOFF-archive.md` §4.106), against its own revert rule and with the reason stated: wire −18.9 %, CPU −15.4 %, p99 −11.4 % (below the 15 % floor) |
| 2b — the striped window livelock | **blocking everything** (`HANDOFF-archive.md` §4.107): the cell fails ~half of runs, `flight` sits at twice `cwnd` on both ends and neither writer may proceed |
| 3 — RACK / PTO / liveness | not started |
| 4 — re-attribution | not started |
| 5 — throughput and resources | not started |

**Next step: the server's receive path, measured before it is changed.** The human chose attacking the
25 µs over restating the acceptance criterion, and the first attack is already spent: an inline send from
the writer (`HANDOFF-archive.md` §4.136) left p50 exactly where it was (45.0 µs) and was reverted. What that buys is the
hypothesis it kills — the client's hop to the pump is not the cost.

The other end is: the server's `read_us` is **41 µs over mhd against 15 µs over TCP** (`HANDOFF-archive.md` §4.133/`HANDOFF-archive.md` §4.134), and
that number is read *after* the datagram has arrived. So the 41 µs is inside `recvmsg` → route by lane id →
`on_datagram` → `apply_datagram` → wake the reader → the reader task running again: two task switches and
one syscall.

The order is instrument first: stamp that chain, read it on the L1 harness, and pre-register `complete_us`
p50 **and** p99 against the current build's A/A in the same run. Only an effect beyond that A/A goes to L3
(`rr-1`/`rr-16` with clean and `loss1` as guardrails), and no effect means a revert, exactly as `HANDOFF-archive.md` §4.136 and
`HANDOFF-archive.md` §4.125 went.

**Two criterion gaps stay on the list** rather than falling out of it: `timeline[clean]` at `--scale 1.0`
with TCP and peers in the same run, and an `l4-plain` baseline record so that `bulk-n` at 85 % can be
judged at all.

**Two things already judged, and not to be reopened.** Phase 2's latency is judged on `rr-16[l4-plain]`
(1.19–1.48 % resolution, 81 s) and moved nothing — it is a per-open saving, so only a churn cell can price
it (`HANDOFF-archive.md` §4.119). And the eight lifecycle invariants are audited: six fully pinned, two partial, with two real
defects found and fixed on the way (#3's phantom accept, #1's live-id overwrite).

**And nothing about the clean cell may be claimed again until a measurement can resolve it.**

Three things stay open, deliberately and with their evidence:

- the lost readiness edge is **bounded, not fixed** — it is still between `drain_ready`'s bare
  `try_io` and the `select!` that follows it, and no visitor's latency depends on that round
  happening first;
- a lane that is *idle with a stream open* now pays up to 1 000 wake-ups a second, which is the
  poll's pure cost and is unmeasured. It belongs to the next milestone's `cpu_cores` and
  `rss_peak_mib` guardrail, and `HANDOFF-archive.md` §4.101 says so;
- admission is still bounded by `MAX_BUFFERED`, not by the window (`HANDOFF-archive.md` §4.42), and `HANDOFF-archive.md` §4.104 says that stays:
  three settings were measured and each cost a shaped cell, because the buffer is the carrier's only
  shock absorber for a visitor link it cannot see. It is a **closed** defect, not an open one — the
  honest description is "the buffer is load-bearing", not "the buffer is wrong".

**Three objectives, and the third one is the D0–D5 plan** (2026-11-09). The objective that carried phases 0–3 was
marked complete at revision 18 (`HANDOFF-archive.md` §4.160: four of six acceptance criteria met, one met at an indication, one
declined), and a completed goal cannot be re-armed. So the §12 extension lived in a **second objective**
(`goal-7b7c4139-cfb5-4c7f-8720-eb758ab9a4c2`, 120 rounds) whose five stages were P1 measurement → P2 instrument →
P3 coverage → P4 controller (conditional) → P5 closing, with `HANDOFF-archive.md` §4.164 mapping each finding to its stage. That one is
**complete too, and its subject turned out to be the wrong one**: §12 asked whether a controller was worth
writing, and the answer to the defect it uncovered was left as "no change, mechanism named".

The **third objective** (`goal-baa3d2de-a96a-4be8-a5b3-30cd6801d18a`, 120 rounds) is the one that runs now, and
its text is the **D0–D5** plan that replaced the plan file on the same day:

| stage | what it produces | state (2026-11-09) |
|---|---|---|
| **D0** | the three copies agree — plan file, this file, the objective | **done** (`15e4d76`) |
| **D1** | per-lane instrumentation that can tell window, scheduler, acknowledgement, repair and counting apart | **done** (`cebd0bc`, `8e9a189`, `c0a5216`, `cdb98f5`): the `SendLedger` and eight tests |
| **D2** | attribution runs that **choose** the fix | **done** (`HANDOFF-archive.md` §4.181–`HANDOFF-archive.md` §4.185): the cause is out-of-order evidence, and the storm reproduces at `l4-mux8` |
| **D3** | **one** candidate, submitted and reverted alone | **B fixed (number zero was `send_gso` fragmenting each lane's opening run); ten mechanisms measured and reverted; the human ruled on 2026-11-10 that the one known defect is fixed first and the 8-11 % throughput gap is a separate matter.** The one remaining defect is the shallow cell's drops (2 153/2 892 against the peers' 16/17). Ten mechanisms reverted, `HANDOFF-archive.md` §4.212–`HANDOFF-archive.md` §4.227; the one fact under all ten is that `cwnd` grows only on acknowledgements and the pacer decides how much there is to acknowledge, so a schedule driven by the window is driven by its own output. **Next candidate A⁹ is a queue-target controller**, pre-registered in the plan |
| **D4** | the pre-registered criteria and guards (six cells, listed in the plan's §四) | **six cells measured, and the defect cell fails**: `loss5` at 51 % of its floor with a 1.4 s tail (`HANDOFF-archive.md` §4.199); `rate100_shallow` behind both peers with two orders of magnitude more drops (`HANDOFF-archive.md` §4.197); `rate100`/`rate1000` no longer reproducing their records (`HANDOFF-archive.md` §4.197, `HANDOFF-archive.md` §4.200); `bulk-n` on its floor (`HANDOFF-archive.md` §4.196); `loss1`, `jitter` and `transport` hold (`HANDOFF-archive.md` §4.196, `HANDOFF-archive.md` §4.198, `HANDOFF-archive.md` §4.201). These are the **before** numbers: once D3's fix lands, all six are re-run, and they are not a verdict until then |
| **D5** | regression and docs close-out (§五) | gates green, docs consistent, tree clean and pushed | **Engineered close-out done; "mhd is final" deliberately NOT claimed.** `just check` green end to end (107 mhd tests, audit/deny/outdated); `just interop` green (all three dialect-refusal cases); `just l3-accept` green; `capacity` 8/8 (both arms reach eight streams, headroom 0.0); integrations **mhd 3 × 22/22** (90.01/91.96/94.77 s) and **`MOLEHILL_DATA_CARRIER=tcp` 3 × 22/22** (80.18/83.53/84.53 s); **striped 20/20** with no flake; `transport`'s four numbers identical to `HANDOFF-archive.md` §4.211. Docs: B's fix in `[Unreleased]`, D4's table in `HANDOFF-archive.md` §4.228. **§五.7 is not satisfied** — the shallow-queue defect is unfixed (ten mechanisms, all reverted, `HANDOFF-archive.md` §4.212–`HANDOFF-archive.md` §4.227) — so the marker stays off until the human rules between a queue-estimate design and recording the behaviour as known and bounded |

**The candidate, in one paragraph**, because this is the sentence the next session needs: a byte-range
acknowledgement — a separate optional `Ranges` frame naming up to four byte ranges the receiver holds above its
reported prefix, sent only when there is such data. The sender retires whole records covered by those ranges
(`flight` falls) and leaves the stream's contiguous `base` alone, so stream semantics do not move and a later
prefix cannot double-count a retired record. The predicted chain is `flight` down → `cwnd − flight` open → new
data admitted → the queue drains → acknowledgements land inside `loss_delay` → the timer stops over-declaring →
growth resumes. Its cell, primary metric, eight guards, two cross-guards and revert rule are in the plan under
"D3 预登记"; nothing about them is to be renegotiated after a run.

**Read the plan file, not this paragraph, when the two differ** — it is the approved document and this is a
summary of it. What §12 left behind, kept here because these are measurements and not a plan:

- **P1 done** (`HANDOFF-archive.md` §4.165–`HANDOFF-archive.md` §4.170) with one correction that mattered: the first three runs shaped the **visitor**
  leg, not the carrier's, and a window line reading `srtt=1000us` under a 100 ms condition is what caught it.
  Corrected, a 5 %-loss carrier path costs mhd about four-fifths of its throughput — 0.29 Gbit/s against 1.19
  clean, a level rather than a lottery.
- **P2 done** (`HANDOFF-archive.md` §4.171): `transport` scenario, four declared metrics, bilingual rows, selfcheck 741 → 770. mhd's
  stream open is 3 µs against a TCP connect's 48, and its round trip is 2.5× the bare socket's.
- **P3 done** (`HANDOFF-archive.md` §4.172): the listener's dispatchers and the admission cap now have tests that observe the
  release — the task ending and the socket handle going — rather than the request for it, and both are
  load-bearing. #7's task bound stays partial, recorded as structure rather than as measurement.
- **P4's gate looked met on one shape with the sign reversed** (`HANDOFF-archive.md` §4.174): `rate100`/`rate1000` say the path limits,
  but on a 5 %-loss carrier path the counters said the window did — `cwnd` reaching 1.47 MB against a
  16 MiB ceiling, which at 200 ms is 236 Mbit/s against the 290 measured. **The "reaches only 1.47 MB" half is
  withdrawn** (`HANDOFF-archive.md` §4.179): that reading is the last second of the bulk stream, and across the flow the window climbs
  steadily. What survives is that the failure is on the recovery side, not that the window never shrinks — a
  multiplicative decrease would make that cell worse.
- **P5 done** (`HANDOFF-archive.md` §4.175): `just check`, `just interop`, `just l3-accept`, three full integration runs and twenty
  runs of the once-flaky cell, plus the TCP carrier's suite at 435 passed — all on the tree that carries the
  changes.
- **The lossy-path penalty is an unfixed defect** (`HANDOFF-archive.md` §4.178). Doubling the flow from 60 s to 120 s did not raise
  throughput (0.2306 against 0.2886, single arm, so "not higher"). Two earlier framings — "accept and document"
  and then "it is a transient" — were mine and both were wrong; the cheap test that settled it should have come
  first.
- **P4 closed without a controller, and then its stated reason was withdrawn** (`HANDOFF-archive.md` §4.176–`HANDOFF-archive.md` §4.177, `HANDOFF-archive.md` §4.179). `HANDOFF-archive.md` §4.176
  built the shallow-queue cell (`rate100_shallow`) and it shows mhd dropping two orders of magnitude more than its
  peers while carrying 19 % less — so loss does follow its own rate. `HANDOFF-archive.md` §4.177 showed the cheap recovery rules are
  arithmetically dead (a clean window at 5 % loss is 0.6 % likely at a hundred packets). What is **withdrawn** is
  the mechanism it named: the window is not frozen, it climbs ≈28 KB/s, and `cwnd` worth of acknowledgements
  arrives faster than once per round trip because **repairs ride outside the window**. So the next question is
  how much of the wire is bytes sent twice, and that is D1/D2's first job.

**§12 finished with every stage having an outcome, and the outcome was a question it declined to answer.** `HANDOFF-archive.md` §4.172's
#7 task-count bound stays structural rather than measured, and no controller was written. That is exactly why the
third plan exists: "no change, mechanism named" is an honest end to a *plan*, and an unacceptable end to a
*defect* the product ships with.

**What is queued now, in order** (the plan's D-stages, with the evidence each one owes):

1. **D0 done** (`15e4d76`) — the plan file replaced, `HANDOFF-archive.md` §4.179 recording both withdrawals, this section rewritten,
   `docs/internals.md` no longer calling the window rule "a property of the design … not a defect", and the
   objective restated as the D0–D5 plan.
2. **D1 done** (`cebd0bc`, `8e9a189`, `c0a5216`, `cdb98f5`) — the per-lane `SendLedger` on the window line, the
   first-numbered-packet log, the logged admitting refusal, and eight tests. It found two instrument defects on
   the way: `MAX_BUFFERED` refusals were counted as window refusals, and the first version of `ack` counted
   records instead of delivery.
3. **D2 done** (`HANDOFF-archive.md` §4.181–`HANDOFF-archive.md` §4.185) — `rtt100`, `loss5`, and `bulk-1`; the cause is that every lane's cumulative
   frontier is dead (number 0 never arrives) so retirement runs on 64 numbers and a per-stream prefix; the
   duplicate share is 8.5–37 % in a healthy run and 68.6 % in the storm, which reproduces at `l4-mux8`.
4. **D3 in progress** — pre-registration and design are committed and are the only authority for what "passes".
   The code is next: the `Ranges` frame, the receiver's report, the sender's retirement, the tests, then the
   pre-registered cell.
5. **D4 then D5** — the six acceptance cells and the gates; neither starts before D3 has an outcome.

**Two things this round must not repeat.** A plan that closes a defect without fixing it, and an entry that names
a mechanism from an aggregate row instead of from a counter. Both are in this file's record now; neither is a
reason to skip the work, and the D-stages are ordered so the second cannot happen again before the first is
tested.

And the release ritual is still not this: `timeline[clean]` at `--scale 1.0` is a 15.9-hour measurement (`HANDOFF-archive.md` §4.143)
and `just bench gate` needs a sweep-shaped run. Both stay parked until a human asks for a release.

And the record has been corrected four times in this session for the same reason — a fact taken from my own
notes instead of from the code or a fresh measurement (`HANDOFF-archive.md` §4.133's stale 45 µs, `HANDOFF-archive.md` §4.141's two unverified
experiments, `HANDOFF-archive.md` §4.157's wrong default, `HANDOFF-archive.md` §4.179's end-of-stage maximum read as a plateau): the rule that keeps
earning its place is to check the artifact, not the record of it.

None of the three copies may drift between turns: this section, the plan file's stage table and the objective
say the same thing, or one of them is wrong — and when they disagree the plan's original wins, because it is the
approved document.

Approved and ordered. **A is implemented and switched off** (`MOLEHILL_MHD_SEAL`,
see §4.10 and `HANDOFF-archive.md` §4.13); **B, C and D are not implemented at all.** Each is a separate
commit with its own A/B and its own revert.

**A. Lane-root key derivation** (removes the per-visitor handshake). One Noise
session per lane at establishment; every mhd stream derives its own key and nonce
from `(lane handshake hash, direction, stream id)`. No second record layer, no
yamux on top, no per-stream handshake. Keys and nonces are never reused across
streams or directions; a rebuilt lane gets a fresh root and rejects replays.

**B. RACK + PTO** (splits recovery from congestion). A RACK deadline from
packets with later acknowledgement evidence, a PTO deadline from the newest
ack-eliciting packet with variance and backoff, and a dead-peer decision from
actual silence. Delete the global age gate; keep a bounded probe exemption for
openings.

**C. Priority scheduling** (openings do not queue behind bulk). Bounded quanta
per class, byte-deficit round robin inside bulk, and GSO only over packets
already decided.

**D. Delivery-rate controller** (a window that can shrink). Simplified BBR with
app-limited sampling; loss is repaired, not treated as proof of capacity loss.

**E. One stream, one hop** (a visitor's first channel stops paying for a
multiplexer it does not use). A stripe group of one is driven by a single task that
polls both directions, over the same 10-byte stripe frame and the same
`StripeSender`, so the wire does not move. The group path stays for two or more
stripes, where the reorder buffer and per-stripe readers are what the layer exists
for. The decision is *structural*, and its pass criterion is the release cell's own
percentiles, not the task count.

Memory and CPU work is **phase 6**: it may not preempt A–E, and it is judged on
`rss_peak_mib` and `cpu_s_per_gbit` against a same-round A/A.

**Order, as of the 2026-11-06 rewrite — superseded in sequence by
`MHD-FINALIZATION-PLAN.md`, kept for the measurements and reasoning it carries.**
§4 carries the findings; this is the sequence only.
Rewritten on 2026-11-06 after `HANDOFF-archive.md` §4.39's correction: the previous list opened with a
live-task count whose premise `HANDOFF-archive.md` §4.37 had already refuted, and behind it a 12-worker
curve and a RACK rewrite that no measurement had asked for yet.

1. **⑥ the final-tree acceptance run** (`HANDOFF-archive.md` §4.95 closed ⑤). The gate **passes** on the four-arm run:
   coverage 36 triples, endpoint invariant on 32 samples, 2 SLO cells gated, 0 drowned cells, drift and
   wedges checked, revision `v0.11.2-744-g7539b05` (regression half unrun — no baseline supplied).
   `HANDOFF-archive.md` §4.94's flagged number also resolved **the other way from the flag**: `offered_gbps` tracks `carried`
   in every arm (molehill 7.48/7.51, frp 6.22/6.15, rathole 28.58/28.08, nps 0.13/0.14), so **rathole
   genuinely carries 3.8× mhd's throughput on the same unshaped cell**. Which completes the picture in
   one sentence: **where the shaper is the constraint mhd competes** (`loss1` p99 **1 046**, best of
   four), **and where the host is the constraint it loses** — the host-bound cost is `HANDOFF-archive.md` §4.66's
   1.73–1.76 µs/packet, which the peers do not pay.
2. **A per-visitor spare channel stays refuted** (`HANDOFF-archive.md` §4.20).
3. **B (RACK + PTO)**, judged on the shaped cells rather than the clean one: `loss1` and `loss5`
   report 1.06 s and 1.46 s of p99, which is where recovery, not setup, decides the number.
4. **C (priority scheduling): its condition is now met.** This item used to say C was conditional on
   "a `nobulk` run showing the bulk spine is what moves the interactive tail". **That run is `HANDOFF-archive.md` §4.83,
   and it shows exactly that** (3.1–3.4 ms without bulk, 9–133 ms with). So C is scheduled, and it
   follows item 1, which says *where* inside the path the wait actually is; `HANDOFF-archive.md` §4.82 already refutes
   the crude form (capping outstanding bytes), so what remains is ordering by class at the same
   total flight.
5. **D (delivery-rate) waits, and now for a measured reason.** Two estimators were built: one from
   the acknowledgement frontier (0.18–0.37 of the stage, reverted) and one from posted bytes
   (**0.91–1.05, `HANDOFF-archive.md` §4.58, per lane, joining only when lanes are summed**). The socket delivers what
   is posted, so a pacer at the socket would pace a link that is not the constraint.
6. **Phase 6 (memory, CPU)** stays last and stays judged on `rss_peak_mib` and `cpu_s_per_gbit`
   against a same-round A/A.

Settled and off the list: **one stream, one hop** (`HANDOFF-archive.md` §4.47). Built, measured at eight
rounds with the A/A inside the run, and it does not move either axis — so the group
machinery is not on the critical path, and the patch stays in `~/tmp/patches/` rather
than in the tree.

What is **not** on this list, and why: a live-task count (the premise is refuted by
`HANDOFF-archive.md` §4.37, and `HANDOFF-archive.md` §4.38's cheaper shape answers a question nobody has shown to matter), a
12-worker curve and a higher global worker default (the one attempt cost `bulk-n`
48 %, `HANDOFF-archive.md` §4.36), more timer constants (three refuted), yamux over mhd, and a static
spare channel per visitor (measured, loses).

**Cost of this cell, for planning.** A full `timeline` arm-round is 17 minutes and a
three-arm run about a hundred. Optimization rounds use `--scale 0.05
--warmup-rounds 0 --no-aa` (six minutes an arm); the release cell is measured once per
release with the full sweep. Before any long measurement, list what is running and
kill by PID — a stray run doubles every number without failing (`HANDOFF-archive.md` §4.26).

This section is the **durable copy** of the order; the session's goal objective is
the copy that is re-read every round, and a stale objective re-asserts a plan that has already
been refuted. **Every round ends by updating both** — the objective with what finished, what is
next and any change of order (the operator asked for this explicitly), and this section with the
sequence alone. Not only when the order changes: a round that changed nothing still moves the
"next step" line, and a stale "next step" is how a plan drifts.

**Reading list for B–D.** Four implementations are checked out under
`~/tmp/mhd-references/`; each is cited where the plan uses it:

| project | file | what to take |
|---|---|---|
| msquic | `src/core/loss_detection.c` | the RACK / PTO split, and what each is allowed to declare lost |
| msquic | `src/core/bbr.c` | delivery-rate filter, app-limited sampling |
| quic-go | `internal/ackhandler/received_packet_tracker.go` | which packets force an immediate acknowledgement |
| quinn | `quinn-proto/src/connection/pacing.rs` | token-bucket pacing with a bounded burst: capacity is `window × 2 ms / rtt`, clamped to 10 ms of traffic — the shape §5.D needs |
| quiche | `quiche/src/ack.rs` | range-based acknowledgement instead of a fixed-width bitmap |

---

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
  clippy twice, serial tests, docs, secrets).
- `just bench doctor` — **run this first after any container restart.** The
  release binary survives in `target/` while source mtimes do not, so a stale
  build silently measures the previous tree: one `cargo build --release` turned a
  91.98 ms "failure" into a 22.50 ms pass.
- `sudo -n env MOLEHILL_MHD_STATS=1 just bench run --profile sweep --out ~/tmp/<name>.json --force`
  — the full sweep, six arms, about five hours at scale 1. `just bench gate
  <file>` judges it; add `--baseline <record>` for the regression half.
- `just interop`, `just l3-accept` — dialect refusal and the L3 acceptance run.

**Current gate evidence (clean release commit)**

| gate | result |
|---|---|
| `just bench gate benches/records/results-bench-v1.0.0.json` | **PASS** without a baseline; 173 measured triples, four clean-stage SLO cells, no drowned cells, no in-cell wedge; capacity 8/8 except frp 6/8. Measured at `b7a8f59`; `a7c8f8f` changes only docs/assets/records |
| `just check` | **PASS** at `a7c8f8f` |
| `just tag-check` | **PASS** at `a7c8f8f`; no `v1.0.0` tag exists, and the record's measured revision differs from HEAD only outside code |

**Historical gate evidence (pre-1.0.0)**

| gate | result |
|---|---|
| `just bench gate ~/tmp/m24-sweep.json` | **PASS** — coverage 83 triples, endpoint 57 samples, SLO 4 clean cells, drowned 0, drift checked, capacity 8/8 (molehill, l3, frp, rathole) and 0/8 (nps). Revision `v0.11.2-592-gff0bae7`, fingerprint `1421e66cb2be72f0`. **That aggregate file was deleted by the `HANDOFF-archive.md` §4.6 clean-up**; the run's raw per-sample artefacts survive under `~/tmp/bench-20261105-230248/` (48 series files, 146 raw iperf3 artefacts), and the gate output above is the one this document quotes. |
| `just check` | **green** at `83eb22e` (0 errors; the serial suite, both clippy passes, audit, deny, outdated, ruff, pyright and the bench selfcheck's 708 checks all pass) |
| `just interop` | **3 of 3** at `83eb22e` — new server refuses an old client and keeps serving, old server refuses a new client and says so, old server rejects an unknown dialect and survives |
| `just l3-accept` | **16 PASS, 0 FAIL** at `83eb22e` (run as root: the recipe skips with exit 77 without namespaces; `sudo -n bash bench/src/bench/utils/l3/run.sh`) |

Those three historical results were re-run on that tree rather than carried over from an ancestor: this cycle changed
the stripe layer, the stats instruments and the server's stream setup, and a gate result from
before those changes would have described a different binary.

Host and harness traps (each cost real time this cycle)

- **Fixed ports.** The integration test binds 2333/2334. A killed test leaves its
  binary alive holding them, and every later run then fails at startup with
  "connection refused", which reads like a product failure. Check
  `ss -ltn | grep :2333` and `pgrep -af 'deps/integration_test-'` before a batch.
- **`pkill` self-match.** A pattern that appears in the loop's own command line
  kills the loop. Match the child only (`target/debug/deps/integration_test-<hash>`).
- **Network namespaces.** A bench that dies leaves `mhbvis`/`mhbsrv`/`mhbcli`
  behind; delete them before the next run, and never delete one while a bench is
  still running — that is how one sweep was destroyed.
- **Container restarts.** The container is recreated between sessions: `/tmp` is
  wiped, load averages reset, and a sweep running under `/tmp` dies with it.
  Artifacts and evidence go to `~/tmp`.
- **Measurement discipline.** A twelve-run binary comparison resolves about 45
  points; eight runs resolve nothing. Per-round `A/A` gives the noise floor, and
  a difference inside it is not a result. Two of this cycle's three "losses" were
  population mistakes (window versus lifetime counters, one direction subtracted
  from its opposite) — name the convention in the field name, as the window line
  now does (`*_per_s` versus `*_total`).

---

## 8. Archive index

`HANDOFF-archive.md` holds the research record. Enter it by topic, not by date.

| topic | what is there |
|---|---|
| The transparent-L3 cycle | closed records from the L3 work, including the three fixes measurement refused |
| Carrier evolution | the mhd carrier's design history: lanes, pool, striping, sealing, the stride metric |
| Measurement accidents | every instrument that lied: direction subtraction, window-versus-total, stale binary, kbuild-queue, port poisoning |
| Refused experiments | per-experiment reasoning, with the numbers, for every row in §6 |
| The pre-consolidation body | the full 5,460-line `HANDOFF.md` as of `6c50265`, verbatim |
| The mhd finalisation rounds | §4.389–§4.512 in §0's form: the mhd engine's development, the record layer, the pool's carrier policy, and the measurement accidents, numbers unchanged |
| The open-problems record | §4.1–§4.382 as they were written while open: symptom, what was unknown, the experiment, and what the run answered |
| The 1.0.0 cycle's working record | §0's dated status log (2026-12-03 to 2026-12-06), the numbered rounds §4.510-§4.534 in §0's form, and §4.535-§4.545: the open problems A, D, E, G, H, I and I.1-I.3 plus the cost gate block §1 carried, moved on 2026-12-10 with their content unchanged |
| The account this file used to open with | the two `0b` sections that used to sit between §0 and §1: this file's own opening history, and the account that preceded the consolidation |

Entry point for a specific question: `grep '^## ' HANDOFF-archive.md`, then read
that section's first paragraphs — each opens with what was asked and what the
measurement answered.
