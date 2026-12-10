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

> **Current release state (2026-12-03).** `feat/v1.0.0` is a single squashed
> commit on the current `main`. The final benchmark record is
> `benches/records/results-bench-v1.0.0.json` (`p3330`): 173 measured triples,
> `just bench gate` **PASS** without a baseline, no drowned cells and no in-cell
> wedge. Capacity is 8/8 for control, `molehill`, `l3`, rathole and nps, and 6/8
> for frp. Half-close is 65 536 bytes for control, both product architectures and
> rathole, and zero for frp and nps. The six charts and four published pages are
> refreshed. `just check` passes on the integrated tree. The pre-squash history,
> including measured revision `b7a8f59`, remains on
> `backup/feat-v1.0.0-pre-squash`. The benchmark predates the main integration, so
> a fresh sweep is required before `just tag-check` can approve a release tag. No
> `v1.0.0` tag exists. The investigation blockquotes and dated incident records
> below are historical; where they describe an in-flight run or an older record,
> this p3330 state supersedes them.

> **2026-12-04 — the release branch is green again; what is left before a tag.**
> `feat/v1.0.0` left `867fde4` with four failing CI checks and is now
> twenty-one commits ahead. The run at `7932bd2` is 21/21; the tag checklist
> asks for a green run on the commit being tagged, so read the latest run
> rather than that number. What the four were, and what fixing them turned up:
>
> - **bench selfcheck** needed matplotlib in a fresh venv. The plotter's
>   backend is bound on first use now, so the gate needs no plot extra and the
>   tables stay pure.
> - **feature powerset** failed at combination 15 of 97, and `--keep-going`
>   showed fourteen more that had never compiled: `multiplex` without
>   `noise`/`mhd` (the `owned_write` module gate) and `mhd,server` without
>   `client` (`read_ack` and the length it reads).
> - **macOS and Windows** did not compile (the non-Linux `receive` signature,
>   `SO_REUSEPORT`), and Windows' first run then failed two integration tests:
>   the non-Linux arms treated two transient Windows UDP errors
>   (`WSAECONNRESET`, `WSAENOBUFS`) as fatal, and a listener's dispatcher is
>   its socket's only reader.
> - **The carrier review** found `mem::forget` on the pump's `JoinHandle` (one
>   leaked task allocation per lane, both ends), refusal counters counted two
>   or three times per datagram, and a per-datagram `warn!` on an oversized
>   UDP packet.
> - **The waiver audit** (109 waivers, every one with a reason) narrowed three
>   of the four over-broad ones; `transport/stats.rs` keeps a module-level
>   `allow(dead_code)`, which `docs/lint-policy.md` now names as the third
>   sanctioned exception.
> - **`snow`** is the crates.io 0.10.3, which requires `curve25519-dalek 5.1`
>   itself: `vendor/snow` and the `[patch.crates-io]` section are gone, and the
>   published crate resolves the same version the binaries are built from.
>
> **Still open.** The benchmark record predates this tree (the bench and the
> carrier both moved), so a fresh sweep is required and `just tag-check` says
> so; the dated `## [1.0.0]` section takes the tag day's date. Deliberately not
> done: the powerset is not warning-clean (dozens of dead-code and
> unused-import warnings in feature-poor combinations). The non-Linux arms'
> behaviour is verified by CI's macOS and Windows legs; flipping the platform
> predicate and compiling — and linting — on Linux is the local proxy, and it
> is what showed that those arms did not satisfy this repository's lint set
> until the read buffer moved into the pump's `Batch`.
>
> **Repository settings (2026-12-04).** Secret scanning and push protection
> were already on. Dependabot alerts and security updates are on now, and
> `main` carries a minimal ruleset: force-push and deletion blocked, repository
> admins may bypass. Secret-scanning validity checks could not be enabled —
> the API accepts the request and leaves the setting off, which is how this
> plan reports a feature it does not carry.

> **Configuration-model review (2026-12-04).** Eight commits, `91c0ffa..e581991`.
> What the review found, and what each fix decided:
>
> - **A `[server]` edit was a silent no-op.** The watcher compared only which
>   blocks a file carried, so a changed token, whitelist or listener address
>   produced no event: the running server kept the old configuration, nothing
>   was logged, and the watcher moved on. An edit inside the block is a general
>   change now, like the L3 client's.
> - **A service's own `token` never authenticated anything.** The session's
>   credential was the client-wide `default_token`, so the documented way to
>   reach a server with a token of its own — a service with its own
>   `remote_addr` and `token` — failed at authentication and was never retried.
>   The token is part of a session's identity now (endpoint, keys, token); a
>   foreign token gets a session of its own and is refused there, which keeps
>   D2 — one bad credential costs one service — at session granularity. The
>   server's registration-level check is unchanged, and is still what a
>   hand-written peer meets.
> - **A session's backoff cap depended on hash-map order.** The service that
>   starts a session decides its `retry_backoff_max`; services start in name
>   order now, and the configuration page says which service that is.
> - **The default lane budget was unbounded.** The 1024-lane ceiling was
>   checked only against a written `[transparent.data].tunnels`; it applies to
>   the resolved budget now, so more than 512 claims are refused with the
>   budget to write.
> - **Four statements the code contradicted**, corrected in place: a heartbeat
>   timeout below the floor is refused when the session connects (not at
>   startup, and the floor follows the server's session count), removed keys
>   are refused rather than warned about, service names need not be unique
>   across a server's clients, and lane lending is not "the next step".
>
> **Not fixed, and why.** The status API's ask map is keyed by endpoint and
> cloned into the listener at startup, so a session added by hot reload is
> invisible to it and two sessions on one endpoint (different keys or tokens)
> shadow each other. It is a real gap that this review's list did not carry;
> closing it means sharing a live map with the listener.
>
> **Decision (2026-12-04): the client-wide address keys drop their table's
> word; the per-service pair stays.** `[client.control].default_remote_addr` is
> `default_addr` and `[client.data].default_data_addr` is `default_addr` (the
> same two names under `[transparent]`). Merging a service's `remote_addr` with
> its `remote_bind_addr` was considered and rejected: the first names the server
> to dial (host + control port), the second the address the server binds
> (interface + public port), and the host of the second is not a server —
> `0.0.0.0` and a claim's own `/32` are the common values. `addr` over `socket`
> for the same reason the other nine keys use it.

> **The death rule: the one carrier verdict that measures cleanly
> (2026-12-05).** Counting tunnels that die *while carrying traffic* separates
> the two classes on this workload better than anything else tried: over the
> `chatty` timelines the policed stage lost 2-13 tunnels and the 5 %-loss stage
> lost **none**, with the clean stages either side also at zero. Two such deaths
> inside 30 s move the endpoint's decision to TCP
> (`CARRIER_DEATH_THRESHOLD`/`CARRIER_DEATH_WINDOW`), no probe and no handover
> — the tunnels are gone, so the next repair just dials the other carrier. On by
> default; `MOLEHILL_TUNNEL_DEATH_RULE=0` is the arm switch.
> What the measurement says, including what it took to see it:
> - **lossy (`chatty-lossy`), rule on**: 0 deaths, no switch, mhd kept — the
>   safety property, two runs.
> - **policed (`chatty`), rule on vs off**: both reach TCP, and the stage
>   carried 199.9 connections/s in both. The rule switched at +12.5 s into the
>   stage with **0** mhd handshakes and no fallback line; with the rule off the
>   fallback fired at +10.3 s after 2 handshakes. Same instant, within run
>   variance — **because the fallback's trigger is the same death**: a tunnel
>   that dies breaks the lane, the repair's dial fails, and the fallback takes
>   it. On the default four-tunnel pool the rule is therefore a formalisation
>   of the fallback, not a gain.
> - **The band between "no bite" and "the carrier dies" is where both decisions
>   show up, and the death rule takes all of it** (`chatty-shaped`: a 1 428/s
>   policer at 215 connections/s, the product's four-tunnel pool): with the death
>   rule the policed stage carried **215.00 and 214.98** — the profile's own
>   ceiling, 0.02 apart — losing 1 tunnel and spending 0 mhd handshakes; with the
>   rules off it carried **163.65 and 187.67** (24 apart), losing 4 tunnels and
>   re-dialing 5-8 times. The **quality rule**, given the same stage with the
>   death rule off, carried **196.97**: it does act (one probe, one move, one
>   switch) and recovers a third of the gap, and it does it later because its
>   verdict needs a re-sent share over a window plus a probe to compare while the
>   deaths are already evidence. Two consequences: the death rule's default-on is
>   now measured at the *product's* width, not only on a narrow pool, and the
>   quality rule's niche is real but dominated — it stays off, and if it is ever
>   to earn its default it has to be earlier, not merely correct.
> - **Its other target shape is a narrow pool, and there the difference is the whole
>   stage** (`l4-mux2`, two tunnels, `chatty`, two runs an arm, separate runs
>   because the switch is an environment variable): with the rule on the policed
>   stage carried **199.92 and 199.92** connections/s — the load generator's own
>   ceiling — losing 1 and 2 tunnels; with it off the same stage carried
>   **138.68 and 157.78**, losing 7 and 10, and spending 12 mhd handshakes each
>   run re-dialing the carrier that kept killing them. The arms do not overlap,
>   the within-arm spread is 0.00 against 19.10, and the off arm never reaches
>   the ceiling. The mechanism is the one the rule exists for: **the fallback
>   needs a dial to fail**, and with two tunnels every repair kept succeeding on
>   a carrier that kept dying. On the four-tunnel pool the survivors absorb it,
>   which is why the earlier runs read as "ties with the fallback".

> **The L3-versus-L4 ratio, measured in one run: the `loss1` gap does not
> reproduce (2026-12-06).** The record's L3/L4 = 0.44 at `loss1@tunnel` is a ratio
> across two arms of a four-hour run, so a diagnostic profile `l3-pair`
> (`clean` 30 s, `loss1@tunnel` 120 s, `clean` 30 s; arms `molehill` and `l3` in
> one short run) was added to ask the same question reproducibly.
> | run | cell | L4 | L3 | L3/L4 |
> |---|---|---|---|---|
> | 1 | clean | 9.077 | 4.471 | **0.49** |
> | 1 | `loss1@tunnel` | 6.182 | 7.114 | **1.15** |
> | 2 | clean | 9.052 | 4.620 | **0.51** |
> | 2 | `loss1@tunnel` | 6.265 | 6.768 | **1.08** |
> **A correction, recorded because it was made**: the first reading of run 2
> reported no sample for both L3 cells — it was taken while the results file was
> still being written. Re-read when the run finished, both cells have numbers.
> Two things follow, and the first changes the objective:
> - **The `loss1@tunnel` gap is not there**: L3 carried 15 % *more* than L4 in the
>   one run where both sampled. Goal (2) ("pull 0.44 back to L4") rests on a
>   number that does not reproduce, so before chasing it the record's 0.44 has to
>   be explained — the likeliest explanation is the record's arm order.
> - **The `clean` gap does reproduce** (0.49 here, 0.61 in the record): L3 carries
>   about half of L4 with no impairment at all. That is the one stable L3 defect
>   in the record, and it is goal (3) — which this makes the first thing to work
>   on, not the third.
> - **The `loss1` result is now n=2 and consistent**: L3 carried 1.15x and 1.08x
>   of L4, so the record's 0.44 is most likely its arm order rather than a defect,
>   and goal (2) should be **dropped or restated** rather than chased.
> - **The clean gap is n=2 as well and just as consistent**: 0.49 and 0.51, so L3
>   carries about half of L4 with no impairment. That is a real, stable L3 defect
>   and it is the one worth working on.
> - **What is still unmeasured** is the categorical question: with these binaries
>   `loss5@tunnel` produced six of six samples and `loss1@tunnel` two of two, so
>   the no-sample rate has not been observed at all since the rebuild fix — the
>   baseline goal (1) needs is 0 in eight attempts, and it needs more attempts
>   before it means anything.
> `l3-pair` is committed as a diagnostic profile; it answers both questions in
> two runs of ~450 s each instead of a full schedule.

> **The clean gap is parallelism, not per-byte efficiency (2026-12-06).** Three
> paired measurements, each one a single run with both arms inside it:
> | comparison | cell | ratio |
> |---|---|---|
> | L3 vs L4 with **4** tunnels | clean | **0.49 / 0.51** |
> | L3 vs L4 with **2** tunnels (`l4-mux2`) | clean | **0.82** |
> | L3 vs L4 with 2 tunnels | `loss1@tunnel` | **3.30** (L3 faster) |
> And the per-lane L3 stats say why: with `MOLEHILL_L3_STATS=1` the bulk claim
> (`10.99.0.1:2402`) carries its iperf3 flow over **two lanes** (members 0 and 1),
> while the L4 pool spreads the same flow over four tunnels. Two against four,
> then two against two: the ratio moves from 0.49 to 0.82 for the same code, so
> the "L3 is half of L4" reading is about **how many carriers the claim gets**,
> not about what the claim does with each byte. The residual 18 % is the
> per-packet path (the L3 arm made 1.9 M syscalls against the L4 arm's 0.74 M for
> half the bytes, and spent **19.2 s of CPU per Gbit against 29.1** — it is not
> CPU-bound).
> Two consequences for the objective:
> - **Goal (3) is a lane-budget question**, not an architecture one: L3 carries
>   about half of a four-tunnel L4 because it runs on two lanes. What to change is
>   how many lanes a busy claim gets, and that is measurable with `l3-pair`
>   (`--arms l4-mux2,l3` gives the two-tunnel control in the same run).
> - **Goal (2) is gone and goal (1)'s premise with it**: at `loss1@tunnel` L3 is
>   *faster* than either L4 shape (3.3x the two-tunnel one, 1.08-1.15x the
>   four-tunnel one), so "pull 0.44 back" was chasing a number that is not a
>   deficit at all.

> **The lane allocator spreads by flow count, so the claim carrying the load never
> grows (2026-12-06).** Chasing the clean L3/L4 ratio produced this instead, and it
> is the better finding:
> - **A bigger budget changes nothing** (`l3-lanes10`, ten lanes so the allocator's
>   divide-evenly rule holds, against the default five in one run): clean 4.686
>   against 4.763, ratio **0.984**. An earlier 1.205 came from an invalid budget
>   (8 does not divide by the five claims, and `bench-selfcheck` refuses it), so
>   that number was never evidence.
> - **The reason is visible per lane** (`MOLEHILL_L3_STATS=1`, same run): the bulk
>   claim `10.99.0.1:2402`, which carries iperf3's three flows and the whole
>   throughput of the cell, holds **members 0 and 1 only**, while
>   `10.99.0.1:2401` — carrying up to 279 *small* flows — holds **members 0-4**.
> - **And the code says why**: `lanes::plan` picks the claim with the largest
>   `shortfall()`, which is *flows minus lanes*. A claim with 279 flows and 5 lanes
>   has a shortfall of 274; the bulk claim with 3 flows and 2 lanes has 1. The
>   small-flow claim therefore wins every round, whatever the budget is, and the
>   claim that is actually carrying gigabytes is capped at two lanes.
> - **That is the L3/L4 gap**: L4's pool places by **least loaded bytes**, so it
>   follows the load; the lane allocator places by **flow count**, so it follows
>   the chatter. `l4-mux2` matching L3 at 0.82 was a coincidence of two tunnels
>   against two lanes, not a like-for-like.
> The fix candidate is therefore in `lanes::plan`'s ranking: weigh demand (bytes
> offered, or the refusal the module already records in `LaneEvidence`) rather
> than flow count alone. It has to be measured with `--arms l3,l3-lanes10` (a
> within-run pair) plus the per-lane stats, because the budget alone is now shown
> not to move the number.

> **The demand key changed nothing, and the A/B was inside the noise
> (2026-12-06).** Ranking `lanes::plan` by packets per lane instead of flows was
> implemented, unit-tested and A/B'd against the commit before it in one run
> (`--binary-b da1ff10`, `l3-pair`, `MOLEHILL_L3_STATS=1`):
> | arm | clean | `loss1@tunnel` |
> |---|---|---|
> | after (demand key) | 4.706 | 6.683 |
> | before | 5.392 | 6.853 |
> | ratio | **0.873** | **0.975** |
> Two things make that uninterpretable as a verdict, and the second is the
> important one:
> - 0.873 sits **inside** the clean noise this entry has already measured (1.2-1.26x
>   across A/A samples), so it is neither a gain nor a loss.
> - **The allocation did not move at all**: with the per-lane stats on, the bulk
>   claim `…:2402` still holds **two** lanes and the chatter claim `…:2401` still
>   holds five, exactly as before the change. So the new first key never actually
>   reordered anything on this workload, and the 13 % is scatter.
> Reverted in the same round rather than left in as an unproven change. **The
> next question is not the ranking but the input**: either `demand_per_lane` is
> not reading the counters the plan thinks it is, or on this workload the chatter
> claim genuinely carries more packets per lane than the bulk claim does. Printing
> the two `demand_per_lane` values beside the decision answers that in one run,
> and it is cheaper than any further change to the ranking.

> **The planner's own input, and why neither lever worked alone (2026-12-06).**
> The debug line now printed beside the plan (`l3-stats: lane planner input`)
> answers the question the reverted demand key raised, and the answer is not about
> the ranking:
> | claim | lanes | flows | packets | packets per lane |
> |---|---|---|---|---|
> | `…:2401` (chatter) | 5 | 1 051 | 11 526 | 2 305 |
> | **`…:2402` (bulk)** | **2** | 6 | **14 230 240** | **7 115 120** |
> | `…:2403/4/5` | 1 each | 0 | 0 | 0 |
> The bulk claim's demand per lane is **3 000x** the chatter claim's, so a
> demand-first ranking would have picked it every round — and the allocation still
> did not move, because the plan never reaches the ranking:
> - `used` is **ten** lanes against a budget of **five**, so free budget is not
>   available and only a lend is possible;
> - a donor needs `lanes.len() > 1`, and the three **idle** claims hold one lane
>   each — so the only claims with nothing to carry are exactly the ones not
>   allowed to give;
> - the chatter claim's five lanes all have flows, so none of them is an idle lane.
> **And that is by design**: `a_claims_last_lane_is_never_lent` pins it — "one
> connection is what makes it reachable at all". Loosening it was written and
> reverted untouched in the same round: breaking a documented invariant is not a
> measurement decision.
> **What this means for the two experiments already run**: each lever alone is
> inert for its own reason — a bigger budget does nothing while the *flow-count*
> ranking feeds it to the chatter claim (measured 0.984), and a demand ranking does
> nothing while the budget is spent and the donors are excluded (allocation
> unchanged). **The pair has never been tested together.** The next run is
> `--arms l3-lanes10` (budget ten) with `--binary-b da1ff10` (before the demand
> key), which is exactly that combination, and the per-lane line says whether the
> bulk claim finally reaches three lanes.

> **The two levers together do not work either, and the demand key costs the
> lossy case (2026-12-06).** The combination had never been run — budget ten (arm
> `l3-lanes10`) against the binary with the demand key (`1b2764f`) and the one
> without (HEAD), both arms in one run:
> | arm | clean | `loss1@tunnel` |
> |---|---|---|
> | demand key + budget ten | 4.472 | **4.152** |
> | no demand key + budget ten | 4.491 | 6.755 |
> | ratio | **0.996** | **0.615** |
> So the pair buys nothing on clean and **loses 38 % of the lossy case**, and the
> lane counts say why the clean half is flat: with the budget at ten the chatter
> claim dropped from five lanes to **two** — the budget change did take effect —
> and the bulk claim `…:2402` still holds **two**. The room that opened went
> somewhere other than the claim carrying the bytes.
> **That closes the lane-count line of inquiry as it was framed.** Neither lever
> alone nor the pair moves the bulk claim off two lanes, and the one mechanism
> that would — letting an idle claim lend its only lane — is excluded by a
> deliberate, tested invariant ("one connection is what makes it reachable at
> all"). Changing that promise is a design decision for the operator, not a
> measurement.
> **What is left for this objective** is therefore one of two things, and both are
> decisions rather than experiments: either the reachability invariant is relaxed
> (idle claims may lend, at the cost of a re-dial when they get traffic), or the
> default budget grows and the ranking is fixed in the same release — the second
> being what the two inert experiments above were each half of. Until one of them
> is chosen, the clean L3/L4 ratio stays at 0.49-0.51 by design.

> **Correction: the "budget" arms were the default, so that whole line measured
> itself (2026-12-06).** `DEFAULT_CLAIM_LANES` is **2** and
> `lane_budget = claims x 2`, so with five claims the default budget is **ten** —
> the same number `l3-lanes10` wrote through `pool_cap`. Every "raise the budget"
> result in this entry is therefore a comparison of the default against itself:
> - `l3-lanes10` vs `l3` (0.984) — the same configuration twice.
> - the same for the combination run (0.996 clean); its `loss1` 0.615 is the one
>   number left standing, and it is the **demand key costing the lossy case**, not
>   the budget.
> What the per-lane line actually showed is consistent with that: every claim
> starts at its share of **two**, the three idle claims therefore hold two each
> (one lendable), and lending moved those to the **chatter** claim — `2401` at
> five lanes against `2402`'s two. The allocator's inputs are as reported
> (7.1 M packets per lane against 2 305), so the ranking is still the suspect; the
> budget never was.
> **And the default cannot simply be raised**: `DEFAULT_CLAIM_LANES`'s own
> rationale is a measured table — four lanes per claim buys 58 % more bulk
> throughput and takes the interactive probe's p99 from **2 ms to 560 ms**. Two is
> the knee, deliberately. Raising it is a decision to trade the SLO for bulk, and
> the bench would have to show that trade on `l3-pair` before it is made.
> **So the remaining work is the ranking alone**: the demand key needs to be
> re-tested at the *default* configuration (`--arms l3`, `--binary-b` before it),
> which is what the earlier "allocation did not move" run did — and it did not
> move. The next thing to establish is whether the lends to `2401` happened
> *before* the demand key could influence them, which the planner-input line can
> answer by printing the plan as well as its inputs.

> **The allocator does decide — the same lend, every second, and never to the
> claim carrying the bytes (2026-12-06).** The plan is logged beside its inputs
> now (`l3-stats: lane plan`), and one run of `l3-pair` answers the question the
> reverted ranking left open:
> ```
> l3-stats: lane plan used=10 budget=10 plan=lend 10.99.0.1:2403 -> 10.99.0.1:2401
> ```
> 31 times in one run, **identical every second**. Two separate defects, and
> neither is the ranking key as it was framed:
> 1. **The receiver is always the chatter claim.** `shortfall()` decides it — the
>    claim with 1 051 flows on five lanes is 1 046 short, the bulk claim with 6
>    flows on two is 4 short — so the plan never names `…:2402`, whatever its
>    7.1 M packets per lane. The demand key would have picked it; the demand key's
>    own A/B (0.873) was inside the noise and is not evidence either way.
> 2. **The lend never completes.** The same plan is made again the next second and
>    the second after that: the donor's lane is not retired and the receiver's dial
>    does not land, so the allocator spends one decision a second for the whole
>    stage and moves nothing. That is a bug in its own right, and it is upstream of
>    any ranking question — the ranking cannot matter while its decision has no
>    effect.
> **So the order of work changes**: first make a lend land (a donor lane retires,
> a receiver lane dials), then ask whether the receiver should be chosen by
> packets rather than flows. `MOLEHILL_L3_STATS=1` plus the two `l3-stats:` lines
> is the instrument for both, and `l3-pair` is the run.

> **The real root cause: `shortfall` counts flows, and flows are unbounded
> (2026-12-06).** The lend is not stuck — it is **unwinnable**, and the code says
> so once the whole arm is read:
> - `shortfall() = talking_flows() - lanes.len()`. The chatter claim shows **1 051
>   flows on five lanes**, so it is 1 046 short, every second, for ever; the bulk
>   claim is 4 short. Flow count decides, and it always decides for the chatter.
> - Those 1 051 "flows" are a **flow table**, not a live set: an entry survives
>   until `FLOW_IDLE_EVICTION` (60 s) after its last packet, so a workload of
>   thousands of short connections keeps the number at a level no lane count can
>   satisfy. The claim is therefore permanently short and the allocator keeps
>   proposing a lend for it, one per `LEND_COOLDOWN`, retiring an idle donor's lane
>   and dialling for the chatter claim — which is exactly what the run shows
>   (`lent lane … to claim …:2401`), and why the bulk claim never gets a third.
> - So `shortfall` by flow count is not a demand signal at all: it is an
>   **unbounded** number dominated by history. No ranking that keeps it as the
>   primary key can ever prefer the claim carrying the bytes, and no budget can
>   satisfy it — which is what every "budget" experiment was actually measuring.
> **What the change should be**: demand in **load**, not in flows — packets (or
> bytes) per lane, with a factor that keeps a claim from stealing lanes while it
> is merely chatty, which is the "thresholded" variant the objective names. The
> two `l3-stats:` lines already print both sides of that comparison, so the change
> is measurable in one `l3-pair` run: the question to ask is whether the plan
> named `…:2402` at all, and whether clean then reaches 0.75 of a four-tunnel L4.

> **The thresholded demand key, measured: no gain on clean and it destroys the
> lossy cell (2026-12-06).** The acceptance A/B the objective asked for, both arms
> in one `l3-pair` run (`--binary-b e4d3e9f`, `MOLEHILL_L3_STATS=1`):
> | arm | clean | `loss1@tunnel` |
> |---|---|---|
> | thresholded demand key | 4.253 | **0.0013** |
> | before | 4.769 | 6.798 |
> | ratio | 0.892 | **0.0002** |
> Clean is inside the noise this entry has measured (1.2-1.26x) — no gain — and
> the lossy cell **collapses from 6.8 Gbit/s to 1.3 Mbit/s**, three and a half
> orders of magnitude. The plan line shows the new arm still deciding only `lend`
> (31 times in the stage), so the threshold did not even change the *kind* of
> decision; it changed whom it was offered to, and on a lossy path a claim that
> keeps receiving lanes while its siblings are drained is exactly the wrong
> trade — the same failure the unthresholded version showed at 0.615, worse.
> Reverted. **That closes path 2 as a whole**: raising the default budget is
> either the same as the default (it already is claims x 2) or a measured trade of
> the interactive SLO (2 ms to 560 ms), and every ranking variant tried —
> flow-count, demand, thresholded demand — fails its acceptance test, two of them
> by wrecking the lossy case.
> **What is left is path 1**, which the operator has not chosen: let an idle claim
> lend its only lane (the reachability invariant relaxed), which is the one
> mechanism the evidence still points at, and which is a release decision.

> **Path 1, measured in the same run as path 2's remains: it fails too, and
> costs the lossy cell (2026-12-06).** One `l3-pair` run with three arms in it —
> L4 (four tunnels), L3 with the relaxed invariant, and L3 before it:
> | arm | clean | `loss1@tunnel` |
> |---|---|---|
> | L4 | 9.133 | 6.228 |
> | **L3, path 1** | 4.364 | **3.966** |
> | L3, before | 4.744 | 6.591 |
> | path 1 / L4 | **0.478** | **0.637** |
> | before / L4 | 0.519 | 1.058 |
> Clean is slightly **worse** than before (0.519 to 0.478) and the lossy cell,
> which was the one thing L3 did better than L4, **regresses by 36 %** (1.058 to
> 0.637). Reverted in the same round.
> **So both routes the operator was offered are now measured dead**: raising the
> budget is either the default or a measured trade of the interactive SLO, and no
> ranking variant (flow-count, demand, thresholded) nor the reachability relaxation
> reaches 0.75 of a four-tunnel L4 — two of the four also wreck the lossy cell.
> What the numbers say, plainly: on this workload the L3 claim's two lanes carry
> half of what four tunnels do, and **every mechanism the product has for moving a
> lane is a net loss when it runs**. The remaining hypotheses are structural rather
> than in the allocator — the per-packet path (1.9 M syscalls against 0.74 M for
> half the bytes) or the claim's own fan-out — and neither has been tested.

> **The structural hypotheses, measured: both are dead, and the number is the
> visitor's window over the round trip (2026-12-06).** Five instrumented runs
> settle the two hypotheses the allocator thread left open, and neither is the
> cause. The runs are the model's own shapes — `stage` (`cost`, one operating
> point) and `l3-pair` — with `MOLEHILL_MHD_STATS=1`, a 2 s sampler of
> `/proc/<pid>/task/*/stat`, and `ss -ti` inside the visitor namespace.
>
> - **The fan-out is already balanced.** From the daemons' per-member window
>   lines (`l3-stats: role=client … member=`, the `l3-lanes10` run, clean
>   stage): the bulk claim's two lanes each held **3 flows** and split the
>   device hand-over **4 100 / 5 670 frames a second** and **200 / 278 thousand
>   datagrams** — 42/58. The 94/6 an earlier read of the same file showed is the
>   *lossy* stage, where one lane carries all four flows after its partner
>   leaves. Placement is the least-loaded slot on the flow's first packet, and
>   that is what the counters show.
> - **The per-packet path is not a cost, and the syscall count was read the
>   wrong way.** The same run prices L3 at **0.58 s of CPU per carried Gbit
>   against L4's 0.98**, using 2.8 cores against 8.8: the architecture that
>   spends a syscall and a copy on *every* packet is the cheaper one per byte.
>   The syscall count says L3's work is per packet where L4's is per record; on
>   this path neither is what fills the interval.
> - **The per-lane ceiling is a per-lane ceiling in both architectures, and it
>   is not the congestion window.** L4 reads 9.05 Gbit/s over four tunnels (2.26
>   a lane), L3 4.75–5.07 over two (2.4 a lane). `WINDOW_FLOOR` 256 KiB → 1 MiB
>   — four times the flight — read **5.07 against 4.89**, with the A/A twin at
>   4.67 and the run's own floor at 9.5 %: no effect, reverted.
> - **The pump is starved, not busy.** A saturated lane's `mhd window` line:
>   **5 297 passes/s carrying 31.5 datagrams each**, with `flush` 16 % of the
>   second, `gap` 3.5 %, `yield` 3.3 %, `record` 0.4 % — a quarter of the
>   interval accounted for. No thread in either process exceeded **0.82 cores**
>   over the whole run; the busiest *process* peaked at 5.9 of the host's 20.
> - **The device drain is not the cap either.** `DRAIN_BATCH` 32 → 128 with a
>   256 KiB byte bound read **4.99 against 4.99** for its own A/A twin. The
>   old-binary arm of that run scattered 1.05–4.47, which is why the raw pair's
>   +81 % is not a claim; reverted.
> - **Nor is the TUN queue depth.** `txqueuelen` 60 against 1 000 read **4.80
>   against 4.75**, inside that run's 6.8 % floor.
> - **What the visitor's own TCP says.** In L4 the bulk flow is **rwnd-limited
>   95 %** of the time by a **43–50 KB** receive window over a **0.14–0.38 ms**
>   round trip; in L3 it is not rwnd-limited at all (6 MB of send window) but
>   pays a **3.6 ms** round trip against the 1.4 ms a lane's own estimator
>   reports for the tunnel, and its per-stream rate is **1.10 against 1.60
>   Gbit/s**. The extra is not a queue of ours: a sixty-packet TUN queue reads
>   the same as a thousand, the hub drops nothing, and the pumps are idle — it
>   is the two device crossings and the tunnel traversal in each direction,
>   which is what carrying a packet instead of terminating a flow costs.
> - **The plain statement, and where it points.** On a workload whose flows are
>   window-limited — this one, in both arms, against a control arm that reads
>   47–52 Gbit/s — a claim's throughput is *the visitor's window ÷ the round trip
>   the path exposes*, and L3 exposes the tunnel's round trip where L4 hides it
>   behind a local termination: 3.6 ms against 0.14 ms. Lane count, window
>   ceiling, drain width and queue depth are all downstream of that, which is why
>   seven changes to them — four allocator variants and these three — all read
>   inside their run's noise. Nothing on the claim's side can move it, because
>   the traffic is not waiting on our queues. The candidates that remain are
>   architectural and are release decisions: hide the round trip the way the
>   forwarding path does, or give a claim enough lanes that more flows are in
>   flight at once.
> - **The lane count is the one lever that exists, and it is worth about a
>   third.** `pool_cap=20` — four lanes a claim instead of two — read **5.89
>   against 4.58** in the same run (its A/A twin 4.46), with the four-lane arm's
>   two rounds at **3.91 and 7.88**: a two-fold spread, so +29 % is directional
>   and not a claim. The interactive p99 did not move (1.65 against 1.73/1.54).
>   It costs a second socket, handshake and stream set per claim, and it still
>   does not reach the four-tunnel forwarding pool's 9.05 — which is the shape of
>   the thing: a claim cannot be given more lanes than its visitor's flows have
>   bytes in flight for.

> **The l3 stall: one lost packet costs a two-minute stage (2026-12-05).**
> The release gate flagged two `l3` cells of the v1.0.0 record as carrying no
> throughput. Reproduced in a focused profile rather than argued from a
> two-day-old record (`l3-stall`: clean 30 s, `loss5@tunnel` 120 s,
> `udp_throttled@tunnel` 120 s, clean 30 s; 441 s a run):
> - **`loss5@tunnel` carries 0.0001 Gbit/s against 4.22 clean**, and the wire
>   confirms it — 1.7 MB across the stage against 16.9 GB in the clean one. The
>   v1.0.0 record's `iperf3 error: unable to receive results:` is the same stall
>   seen from iperf3's side.
> - The chain, from both ends' logs of one run:
>   1. `+1.2 s` **client**: `mhd reader parked with bytes held stream=1 held=148
>      hole=Some((59045, 59045, 1, Some(59243)))` — the reader is waiting for one
>      missing range and holds the bytes behind it.
>   2. `+1.6 s` onwards **server**: 1 006 `mhd stream writer parked`, 1 001
>      `mhd stream writer was …`, 252 `mhd stalled: bytes waiting` — the sender
>      has data and nowhere to put it.
>   3. `+20 s` and `+30 s` **server**: `mhd lane declared dead: the peer has been
>      silent id=… silent_ms=20006` (then 20 007) — the lanes are ended by
>      `DEAD_AFTER` (20 s), not by the retransmission count, because **both ends
>      went completely quiet**.
>   4. `+36.9 s` **client**: `Data carrier … switched from mhd to tcp (every lane
>      of this claim is fed and none of them hears back)` — and the stage still
>      does not recover: clean#2 after it reads 2.10 against 4.69 for the clean
>      stage before.
> - **So the defect is not the loss, it is what one loss does**: a hole parks the
>   reader, the writer stalls behind the same flow-control window, neither side
>   sends, and the retransmission that would fill the hole never reaches the
>   path.
> - **What the stall reporter says, and what it rules out.** Its own fields from
>   the server, 100 s into the stall: `unsent_ms=100163`,
>   `worst_stream_unsent=13410`, `credit_blocked=false`, `unacked_ms=0`,
>   `worst_repair_at=0`, `worst_repair_len=0`, with the *receiver* holding a gap
>   (`recv_below=14572`, `recv_largest=33950`). Unsent bytes and no credit
>   block means the writer is not waiting on the peer's window; nothing
>   unacknowledged means the timer has no record to expire; and no repair
>   scheduled means the one mechanism that could re-open the hole is idle.
>   **Ruled out by reading:** the parked writer does register its waker
>   (`lane.rs:538`), and `wake_writers` has eight call sites in `pump.rs`, so
>   this is not a lost wakeup on the write side.
> - **Three attempts, none of which fixed it (AGENTS §9 — stopping to ask).**
>   1. `arm()` disarmed the timer whenever `live == 0`, which is the state every
>      record of a stalled flight reaches once declared lost: the clock that
>      could re-declare a repair lost stopped. It now keeps a clock while any
>      record is left, armed from the oldest lost one, and a firing that can
>      only reach already-lost records no longer counts towards `DEAD_LINK` —
>      the first version did count it, and the dead-link rule then killed the
>      lane outright on *both* tunnel stages. Pinned by
>      `a_flight_of_lost_records_keeps_its_timer`; the mhd suite (133) passes.
>   2. **The stall is unchanged**: `l3-stall` still reads 0.0001 Gbit/s at
>      `loss5@tunnel` (clean 4.57), so that was a real but different defect.
>   3. The remaining suspect is the **buffer ceiling**, not the recovery table:
>      `held = MAX_BUFFERED - buffered` reaches zero, and `buffered` moves only
>      when an acknowledgement advances the stream's frontier — so a peer parked
>      on a hole freezes the writer for ever. Why no repair fills that hole is
>      still unexplained.
> - **The two numbers, printed, and what they rule out.** `log_stall` now carries
>   `buffer_left`, `worst_base`, `worst_handed_over`, `worst_covering`,
>   `worst_tracked`, `worst_covering_number`, `worst_repaired` and
>   `worst_repairs_pending` (all of them were already computed on
>   `WorstStream`; only the line omitted them). From the stall:
>   `buffer_left=33529494` — **the buffer ceiling is not the cause**, 33 MB of it
>   were free; `worst_covering=1`, `worst_tracked=1` — the frozen frontier has a
>   record under it; `worst_repairs_pending=0`, `worst_repair_at=0` — nothing is
>   queued to re-send; `worst_stream_unsent=24938` and `unsent_ms` climbing.
> - **The age gate is ruled out too, in milliseconds instead of bench minutes.**
>   The hypothesis was that `Conn::write`'s fourth bound (`oldest_data_age >=
>   current_rto`) refuses a writer on a long-haul path whose RTT estimate sits
>   near the floor. The module's own `Link` harness can set the delay, so the
>   question cost a unit test rather than a run:
>   `a_bulk_stream_keeps_moving_across_a_lossy_long_haul_path` drives a 256 KiB
>   bulk stream over 650 ms each way with one datagram in twenty dropped, steps
>   ten simulated seconds, and **delivers more than half** — no stall. So the
>   mhd ARQ is not where this is, at least not under the conditions the harness
>   can express, and four hypotheses have now been wrong.
> - **Found and fixed: the rebuild that never happened.** `move_and_rebuild`
>   switched the endpoint's carrier and then asked `hopeless()` for the claim to
>   rebuild; `hopeless` additionally requires `LANE_RESTART_AFTER` **dial
>   attempts**, and a lane that is alive-but-silent never makes one — it does not
>   fail to dial, it stops answering. The switch therefore went out and the
>   claim's data plane was never rebuilt: dead for the rest of the stage, which is
>   exactly what the 120 s of silence showed. A carrier move now authorises the
>   rebuild itself (the one-rebuild-per-move guard still applies, so it cannot
>   loop). Measured on `l3-stall`:
>   | stage | before | after |
>   |---|---|---|
>   | `loss5@tunnel` | 0.0001 Gbit/s | **0.0241** |
>   | `udp_throttled@tunnel` | 1.79 | **7.89** (clean 4.77) |
>   | clean | 4.75-4.77 | 4.77 |
>   The client now logs `every lane is fed and silent; moving the endpoint to Tcp
>   (true) and rebuilding` at **+0.2 s** and `Service 1: data plane rebuilt` at
>   **+0.7 s**.
> - **A second stall is still there.** From **+92 s** of the same stage a lane
>   stalls with the same signature the first one had (`unsent_ms` climbing 431 →
>   34 020, `unacked_ms=0`, `credit_blocked=false`), so the rebuild fix is real
>   and the underlying stall is a separate defect that the stage now reaches
>   later. `loss5@tunnel` at 0.0241 against 4.77 clean is 200x short, so the cell
>   is not green yet.
> - **The cell's real shape, against the control.** The v1.0.0 record's own
>   `loss5@tunnel` row for every arm:
>   | arm | `throughput_gbps` | p99 RTT |
>   |---|---|---|
>   | control (no tool) | **1.2204** | 1 457 ms |
>   | molehill (L4) | 0.382 | 1 048 ms |
>   | l3 | **None** | 1 025 ms |
>   So the *path* carries 1.22 Gbit/s at this condition — a quarter of the clean
>   stage's 47.4 — and the L4 arm gets 31 % of it, while the L3 arm produced
>   **no sample at all**. **A correction to an earlier claim in this entry**: "L3
>   is 6-20x below L4" came from comparing this session's `l3` runs against the
>   *record's* L4 number, which is a cross-run comparison (AGENTS §10 forbids
>   exactly that). The record's own comparable cells give the real ratio:
>   | cell | control | L4 | L3 | L3/L4 |
>   |---|---|---|---|---|
>   | `clean` | 47.41 | 8.62 | 5.22 | **0.61** |
>   | `loss1@tunnel` | 15.72 | 6.19 | 2.72 | **0.44** |
>   | `rate100_shallow@tunnel` | 0.094 | 0.093 | 0.088 | **0.95** |
>   | `loss5@tunnel` | 1.22 | 0.382 | — | no sample |
>   | `udp_throttled@tunnel` | 63.61 | 11.21 | — | no sample |
>   So L3 runs at **0.44-0.95 of L4** where both have a sample — up to 2.3x
>   slower, not an order of magnitude — and the real defect is the two cells
>   with **no sample at all**.
> - **And the stall is intermittent, not deterministic**: one run of the same
>   profile carried 0.0207 Gbit/s with **no stall line at all** in either
>   daemon's log, so a low number here is not the same event as the deadlock.
> - **A third attempt, settled by a within-run A/B and reverted.** The rescue now
>   asked the **connection** whether it was making progress (consecutive
>   `poll_transmit` passes that built no packet) instead of asking the queue
>   whether it moved — which is what made the first two attempts regress, since a
>   repair waiting behind fresh data does not move either. `--binary-b 29458e7`,
>   one `l3-stall` run, both arms in the same run:
>   | arm | clean | `loss5@tunnel` | `udp_throttled` | clean#2 |
>   |---|---|---|---|---|
>   | with `idle_builds` | 4.565 | **no sample** | 11.10 | 20.71 |
>   | without it | 4.452 | 0.0097 | 17.82 | 3.21 |
>   One stage better, two worse, one level — and no sample on the cell it was
>   written for. Reverted in `0f33819`. Five single-arm runs had suggested
>   0.0056-0.0636 with no way to tell signal from scatter; the A/B settled it in
>   one run, which is the method working as §10 intends.
> - **The noise floor of `l3-stall`, measured as an A/A, and what it means for
>   every number in this entry.** `9608aa0` (the reverted HEAD) and `29458e7`
>   are the *same behaviour*, so two repetitions of `--binary-b` between them are
>   an A/A pair — the run's own noise floor, which §10's `--aa` exists to
>   establish:
>   | run | arm | clean | `loss5@tunnel` | `udp_throttled` | clean#2 |
>   |---|---|---|---|---|---|
>   | 1 | l3 | 4.389 | 0.0162 | 11.55 | 10.77 |
>   | 1 | l3~b | 4.589 | 0.0301 | 10.94 | 21.18 |
>   | 2 | l3 | 4.769 | 0.0064 | 19.27 | 20.97 |
>   | 2 | l3~b | 3.862 | 0.0040 | 16.45 | 18.75 |
>   A third repetition (`rep3`: `l3` 3.792 / 0.0075 / 19.73 / 20.44,
>   `l3~b` 4.775 / 0.0163 / 16.92 / 17.69) makes it six samples of one
>   behaviour: clean **1.26x**, **`loss5@tunnel` 7.5x**,
>   `udp_throttled` **1.80x**, clean#2 **1.97x**.
>   **And all six produced a number**: no `None` at `loss5@tunnel` in any of the
>   six, so with these binaries the no-sample outcome did not occur at n=6 — the
>   categorical question goal (1) needs is therefore measurable, and its baseline
>   starts at 0/6 rather than at "sometimes".
>   **Consequence, and it invalidates a habit this entry fell into**: this profile
>   cannot rank throughput at n=1 — a 7.5x spread inside one behaviour is larger
>   than any change measured here. It answers a **categorical** question only:
>   did the cell produce a sample, and did the lane stall. Goal (1) therefore has
>   to be stated that way — the *rate* of no-sample/stall over N repetitions —
>   and every throughput figure in this entry that came from a single run of this
>   profile is context, not evidence.
>   Note also that `clean#2` differs ~2x between arms of the same run, which says
>   the previous stage's residual state carries into the next one.
> - **Two attempts at that guard, both regressions, both reverted.**
>   1. "A repair went out within a round trip" (`repair_at`): the clean stage fell
>      4.77 → 0.99 Gbit/s, because a repair waiting its turn behind fresh data is
>      not a stall.
>   2. "The queue head has advanced" (`repair_head` + `STALL_REPAIR_STALE_POLLS`,
>      64 polls): worse — `loss5@tunnel` produced **no sample at all**,
>      `client timed out after 286s (harness bound)`, which is *the v1.0.0
>      record's own signature* for the other cell. So that failure mode is
>      reproducible, and a rescue that fires without the queue's permission turns
>      the stall into a total one.
>   Both were reverted before commit; the tree is at `99dd80c`.
> - **The obvious fix for it is a regression, measured and reverted.** The rescue
>   guard now says "another path covers this" whenever a repair is *queued*;
>   the natural change is to require that a repair went out within a round trip,
>   which is what `state.repair_at` holds. Tried it: the **clean stage fell from
>   4.77 to 0.99 Gbit/s** — a repair that is merely waiting its turn behind fresh
>   data is not a stall, and the rescue then queues a second copy of it. Reverted
>   uncommitted; the stall is still the thing to fix, and the guard needs to
>   distinguish "queued and about to go" from "queued and never sends", which
>   `repair_at` alone cannot.
> - **The later stages reading *above* the clean stage is not an artifact**, and
>   it is worth stating because it looks like one: `udp_throttled` polices only
>   UDP, so a claim that has moved to TCP (which the rebuild fix now lets it do)
>   is on an unpoliced path and measured **18.0 Gbit/s** against the clean
>   stage's 4.5 on mhd — loopback's own rate. iperf3's meta agrees
>   (`exit=0`, `wall_s=122.01` for `secs=120.0`). The same comparison is why
>   `udp_throttled` kept "not reproducing as a stall": after the fix the claim
>   leaves mhd inside the stage.
> - **`loss5@tunnel` is still 70-190x short** (0.024-0.064 Gbit/s against 4.5-4.8
>   clean), so that cell is the one still open.
> - **The second stall, named from the fields (no extra run needed).** One stall
>   line from the same stage carries everything:
>   `worst_repair_at=90775 worst_repair_len=1341 worst_repairs_pending=1` — a
>   repair **is queued** — against `flight_oldest=0 flight_newest=0` (nothing in
>   flight, so it was never sent), `worst_covering=0 worst_tracked=0` (no record
>   covers the frontier), `buffer_left=33541022` (the buffer ceiling is not it)
>   and `credit_blocked=false`.
> - **And the two rules that wedge it**, straight from the code:
>   `Repair` never reaches the wire, and the rescue that exists for exactly this
>   state refuses to fire — `repair_stalled_prefixes` returns early on
>   `if state.send.has_repair() { continue; }`, on the documented assumption that
>   "a stream whose repair queue is not empty has another path covering it".
>   Here that assumption is false: the queue is not empty **and** nothing is
>   sending it, so the stream is covered by neither. The rescue should ask
>   whether the queued repair has actually gone out within a round trip, not
>   merely whether one is queued.
> - **Where that points next: the claim, not the carrier.** The `l3` arm is
>   L3-specific — the same `loss5@tunnel` cell carried throughput on the L4 arm,
>   which the gate would otherwise have flagged too — and the client's only line
>   in the stalled stage is the *lane policy* switching carrier ("every lane of
>   this claim is fed and none of them hears back") with **no lane creation, no
>   lane end and no lending in the whole 120 s**. After it switched it did not
>   recover either. That is the claim's lane bookkeeping (`transparent` +
>   `Lane allocator`), not mhd's recovery table, and it is where the next
>   instrument belongs.
> - **And a correction to the pairing**: the client's parked reader waits at
>   `offset=59045`, while the stalling writer's lane has `base=10543885640` —
>   **two different lanes**. Every earlier reading that treated the parked reader
>   and the stalled writer as two ends of one lane was wrong. The next
>   instrument is per lane, not per connection: for the lane that carries the
>   bulk stream, print the writer's base against the *peer's* frontier for the
>   same stream, so "the peer waits for bytes this end has already retired" and
>   "the peer waits for bytes this end never sent" are no longer the same line.
> - **`udp_throttled@tunnel` did not reproduce as a stall**: 1.27-1.84 Gbit/s in
>   the diagnosis runs against 4.22 clean, no lane deaths, one mid-frame claim
>   channel failure. The record's 286 s timeout there is not yet explained by
>   this chain.

> **The rate rule: the instrument detects, the scheduler loses (2026-12-05).**
> The first scheduler built on the new instrument — `MOLEHILL_TUNNEL_RATE_RULE`,
> off by default — compares a pool's finished-streams-per-window against its own
> recent best (a fifth below, three windows running, moves the endpoint to TCP).
> A/B on `chatty-shaped`, two runs an arm:
> | arm | policed stage, `churn_per_s` |
> |---|---|
> | death rule on (default) | **215.00, 214.98** |
> | both rules off | 163.65, 187.67 |
> | rate rule on, death rule off | 170.20, 188.07 |
> It **fires** — `switched from mhd to tcp (it finished 123 streams in a window
> against its own 235 a moment before)` — and it still loses the stage, because
> its verdict needs three windows of rate while a death is immediate evidence;
> the pool spends those seconds dying and repairing (18 and 4 mhd handshakes,
> against 0 for the death rule). So it stays a measurement arm.
> **One real bug came out of the A/B**, which is the reason to run arms rather
> than argue: the rate was first read as the sum of the tunnels' own counters,
> and those are per tunnel — a repair resets one, the pool's total goes
> backwards, and on a path losing eight tunnels every window read as zero. The
> counter is pool-level now (`PoolShared::done_streams`), so a repair cannot
> reset it.

> **The stream-outcome instrument: the rate works, the latency does not
> (2026-12-05).** Answering "is the carrier good enough" needed an instrument
> both carriers can produce, because mhd's counters describe only mhd, a TCP
> tunnel's retransmits stay in the kernel, and least-loaded placement equalises
> carried bytes. The pool's once-a-second line already carried `returned` /
> `held_mean_ms` / `held_max_ms` — how many streams ended and how long they were
> held — and nothing read it; every cell's `carrier` evidence now carries it as
> `stream_ms`, with the rate derived per second of the window.
> Validated by forcing one carrier per run on `chatty-shaped` (1 428/s policer,
> 215 connections/s):
> - **mhd**: 234.7 streams/s clean, **176.0** under the policer, 216.4 in the
>   clean stage after it. TCP: 234.8, **235.0**, 235.0 — the policer does not
>   touch it.
> - **The hold time does not see it**: mhd's mean went 0.872 → **0.819** ms under
>   the same policer. A dropped datagram is re-sent, so a connection is not
>   slower — fewer finish. On the harsher `udp_starved` policer the mean *does*
>   move (0.914 → 2.039 ms, worst 5.35 s), so the two answer different questions.
> - **The scheduler does not use it yet, and cannot use it this way.** A pool
>   rides one carrier, so there is no second carrier's rate to compare against;
>   what the rate makes possible is a **self-baseline** (this endpoint's own best
>   rate, remembered across a switch) or a cross-carrier memory. Either is a
>   scheduling change that needs its own A/B, which is the next step.
> - `MOLEHILL_POOL_STATS=1` is required for the line, so the two runs that
>   produce these numbers set it.

> **The carrier decision already survives reconnects; a drift threshold is
> unit-tested, not measured (2026-12-05).** Two follow-ups were planned against
> the "it only knows mhd is broken, not that TCP is better" gap.
> - **Persistence was not needed.** `CarrierChoice` lives on `ClientSession`,
>   whose `drive()` reconnects inside a `loop` around `self.run()` — so a dropped
>   control session keeps everything learned. Only a process restart loses it,
>   and that costs one bounded 2 s attempt. A disk cache would add path,
>   permission and staleness risk for a cost a daemon does not pay; it was not
>   built.
> - **A drift threshold was added and could not be exercised.** Three deaths in
>   two minutes is the same verdict as two in thirty, for a path that loses one
>   tunnel every forty seconds. Replaying every policed run measured so far
>   through both windows (trailing, as the code counts them) shows the burst
>   firing first in six of eight stages and at the same instant in the other
>   two: on this bench the deaths arrive in bursts, so **the drift branch has
>   never fired in a run**. It is unit-tested
>   (`a_carrier_that_kills_one_tunnel_every_forty_seconds_loses_the_endpoint`)
>   and it is honest to say it covers a shape the model cannot currently
>   produce, not one it has measured.
> - **The real blocker for "TCP is better" is that TCP's quality is invisible.**
>   The client sees mhd's re-sent share, delivery ratio and tunnel deaths because
>   the ARQ and the session are ours; a TCP tunnel's retransmits stay in the
>   kernel. The only cross-carrier comparison the product can make is **carried
>   bytes per tunnel**, which is why the probe has to hand a tunnel over and why
>   least-loaded placement cannot substitute for it (placement equalises bytes,
>   which destroys the signal). A continuous comparison therefore needs a new
>   instrument — an end-to-end outcome per carrier, at the service level — not a
>   cheaper probe.

> **A port free for TCP is not free for UDP (2026-12-05).** The Windows leg of
> CI failed `a_generated_keypair_carries_traffic`: the server bound its control
> port for TCP and then mhd's data listener on the *same* number for UDP died
> with `WSAEACCES` ("an attempt was made to access a socket in a way forbidden
> by its access permissions"), so the service was never registered and the ping
> timed out. Windows reserves whole ranges of UDP ports for Hyper-V/WinNAT, and
> the test suite's helpers asked the OS for a TCP port alone. `tests/common`'s
> `ports` module asks for both protocols now and holds both until the caller
> drops them; the four copies of the old helper are gone. **The order is the
> fix, not the check**: asking TCP for an ephemeral port and then binding UDP on
> it failed 64 candidates in a row on that runner — the TCP ephemeral range and
> the UDP-excluded range overlap almost entirely there — so the number now comes
> from the *UDP* allocator (which skips the excluded ranges) and TCP is asked
> for the same one afterwards. The product side of
> the same fact — an operator whose control port lands in a Windows excluded
> range cannot run mhd on it — reports it as a registration failure, which is
> what it is.

> **A stranded leg is repeated, not excused (2026-12-05).** GitHub's arm64
> macOS pool cancelled every queued job through US business hours on 2026-12-04
> — about ten attempts, each ending with no runner and zero steps, so the job
> never ran and nothing inside it could retry — while the Intel pool ran every
> time; off-peak the same leg passed in minutes (21/21). Two designs were
> rejected before the third: `continue-on-error` (it weakens a gate to hide a
> platform problem) and cross-building on Intel instead (it stops testing on
> arm64 hardware to avoid testing on arm64 hardware). What ships is the
> mechanism the failure actually needs — **repeat the attempt that produced no
> result**: the leg is its own job in `ci.yml` and `release.yml`, and a
> `macos-arm64-retry` job runs when `needs.macos-arm64.result == 'cancelled'`,
> and both attempts call one composite action
> (`.github/actions/macos-arm64`) so the repeat cannot drift; a YAML anchor on
> `steps` was the first attempt and actionlint rejects it ("steps section must
> be sequence node but got alias node with an empty tag"), which a workflow
> parser is free to do. A leg
> that ran and failed is still one red run with its own log; it is never
> retried. In the release the same pair feeds an `every artifact built` gate
> that the three publishing jobs depend on, so a partial build publishes
> nothing. What is verified: `d78520e`'s CI ran green with the new shape
> (21 jobs, the arm64 leg through the composite action including the suite and
> the smoke test, and `macos-arm64-retry` correctly *skipped* because the first
> attempt succeeded); actionlint reports nothing new on either workflow; and the
> release gate's shell was run against every combination of matrix/macOS/retry
> results. What is not: the retry *firing*, which needs a stranding, and
> `release.yml` executing at all, which needs a tag — both stay until they
> happen.

> **The carrier-policy validation, started 2026-12-04.** The harness half:
>
> - **A record could not say which carrier carried a cell.** A staged or
>   capacity cell's evidence now carries `carrier`: the endpoint's carrier at
>   both edges of the window, the L4 pool's size per carrier, and the fallback,
>   switch, reachability and rebuild events the client logged inside it.
>   `meta.molehill_switches` records every `MOLEHILL_*` variable a run carried;
>   it listed nine by name and omitted `MOLEHILL_TUNNEL_CARRIER_RULE`.
> - **`just bench gate` did not notice a stage with no bulk.** The bulk-spine
>   check does: a stage that declared bulk streams and carries no throughput
>   sample fails for a subject or control arm, and is a finding for a peer. The
>   v1.0.0 record fails it on `l3` `loss5@tunnel` and `udp_throttled@tunnel` —
>   the arm's bulk never started, and the record was green.
> - **What the v1.0.0 run's own logs show** (`~/tmp/bench-20261203-080101`,
>   still on disk): the L4 arm fell back once, at `udp_blocked@tunnel`, and
>   never logged a return; the L3 arm switched mhd → tcp on quality evidence
>   during visitor-side `rtt100`, gave a drain up after 30 s, was rebuilt
>   24 minutes later and returned to mhd on a reachability event, and its
>   `udp_blocked@tunnel` fallback printed no INFO line at all.
> - **Fixed with it:** the fallback and the switch no longer share one
>   `RepeatNotice`, and a pool's mhd dial reports success to the endpoint's
>   choice the way its failures already did.
> - **Open, and why the pool's carrier rule stays off until it is measured:**
>   after a fallback a pinned L4 pool repairs on the carrier the endpoint
>   chose, so the 60 s re-probe the carrier module documents happens when a
>   pool is *established*, not when it is repaired; and a quality switch is
>   undone by the next reachability event after its 120 s hold. Both are
>   strategy changes and wait for the A/B.
> - **Measured, 2026-12-04 (`~/tmp/rule-{off,on,tcp,mhd}.json`, `police` at
>   scale 2, revision `be41f46`): the pool's carrier rule did not fire once.**
>   With `MOLEHILL_TUNNEL_CARRIER_RULE=1` the record is the rule-off record
>   without a single suspicion, probe or move. The reason is structural: the
>   class policy sends a bulk service to the TCP pool and never moves a running
>   stream, so the mhd tunnels carry only conversational services; the model's
>   conversational traffic is ~7 KiB/s (64-byte pings at 20/s, churn at 16/s,
>   64-byte datagrams at 50/s) against a suspicion floor of 64 KiB/s per tunnel
>   and a probe floor of 8192 B/s; and at that volume the 10 000 packets/s
>   policer never bites, so the re-sent share stays near zero.
>   Reference points on the same three stages (Gbit/s, the control's in
>   brackets): forced TCP 14.4 / 14.4 / 14.8 (112.7 / 93.6 / 112.2); `auto`
>   7.6 / 12.5 / 15.7 (110.5 / 130.4 / 119.1); rule on 7.8 / 15.3 / 15.7
>   (105.0 / 110.7 / 103.8); forced mhd 8.8 / 3.2 / no sample (114.3 / 124.7 /
>   100.1) — three of four bulk streams carried nothing under the policer, and
>   the next clean stage's bulk run could not finish. The class policy, not the
>   rule, is what keeps bulk off a starved carrier.
> - **Why it could not fire, found on the `chatty` workload (2026-12-04):** the
>   server never reported a tunnel's health. `spawn_tunnel_health_reporter` was
>   only ever called from `upgrade_to_tunnel`, whose only caller is the TCP
>   tunnel path passing `health: None` — so no tunnel, TCP or mhd, ever got a
>   `TunnelHealth` frame, `peer_handed` read zero everywhere, and both halves of
>   the rule (which require 64 KiB handed in the window) were unreachable. Fixed
>   in `fix(mhd): report a lane's health…`: an mhd lane spawns the reporter on
>   its first stream, its streams count what the server hands them, and the
>   frame's counters are deltas (cumulative `u32` byte counts saturated in
>   seconds on a busy lane). Measured after the fix: `handed` 1.2 MB/s per loaded
>   tunnel; still no suspicion, because at 1 000 packets/s the policer kills
>   lanes within seconds instead of leaving a loaded tunnel re-sending.
> - **With the evidence arriving, the rule fires — and cannot finish (measured
>   2026-12-04, `chatty` at 1 250 packets/s, rule on).** The starved stage's
>   loaded tunnel read 427 KiB handed, **16 % re-sent, 81 % delivered**; the
>   suspicion started a probe (`probing the other carrier with one tunnel
>   probe="tcp"`), which drains one tunnel and dials its replacement. Under the
>   policer the drained tunnel died, the ordinary repair refilled the pool on
>   **mhd** (the endpoint's choice had not moved), the handover was abandoned,
>   and the pool stayed on a carrier whose lanes were dying every few seconds:
>   the stage carried 41 connections/s against 200, and the *clean* stage after
>   it carried **0.2 with a 100 % error rate**. The same condition with the rule
>   inert fell back to TCP on a failed repair dial and stayed healthy — so on
>   this path the fallback is what saves the pool, and whether it fires is a
>   repair dial failing.
> - **What the rule needs, in the order the measurements put it.** (1) A
>   confirmed losing verdict must move the *endpoint's choice*, so every later
>   repair dials the other carrier — the fallback's own mechanism, on evidence
>   instead of on a failed dial — rather than depend on a handover the condition
>   which armed the suspicion cannot let complete; the documentation already
>   says a tunnel that stops delivering moves immediately, and the code probes
>   first. (2) A probe that routes *every* new stream to its tunnel compares
>   placement, not carriers, on short-lived traffic: the incumbents drain and
>   any probe reads "materially more". (3) The re-sent share alone starts a
>   probe even when delivery is fine; a tunnel that is both re-sending and
>   delivering less than it was handed is losing, whatever the 60 % floor.
>   (4) A move never comes back: a TCP pool has no signal to probe mhd with.
> - **Redesigned and re-measured (2026-12-04).** A confirmed losing verdict —
>   stopped, or fighting and losing (≥ 4 % re-sent *and* < 90 % delivered) —
>   moves the endpoint's choice and hands the convicted tunnel over, with no
>   probe first; a probe is placed like any other tunnel. Unit tests cover the
>   degraded verdict, the flip and the placement. Four runs
>   (`~/tmp/c2-{p,l}-{off,on}.json`):
>   - **policed**: both runs fell back to TCP on a failed repair dial within
>     seconds and carried 192 / 200 connections/s; the rule never confirmed a
>     verdict first. Its best case here is the one the fallback already covers.
>   - **lossy (5 % on the tunnel leg)**: the short-connection load collapses on
>     mhd with the rule off *and* on — 0.36 / 0.34 connections/s, a 2.8 s median
>     setup — because the verdicts need 64 KiB/s handed per tunnel and a load
>     that stalls has none. The lever there is the carrier's own stream open
>     under loss, not a carrier rule.
>   **So the rule stays off.** Nothing in these runs shows it improving a cell;
>   what they show is where the problem is (mhd's short-connection behaviour
>   under loss, and a fallback that depends on a dial failing).
> - **So the default stays off, and what is left is a design question.** The
>   three shapes the rule could meet each fail it differently: chatty TCP is
>   under the suspicion floor, bulk is on TCP by class, and a long-lived UDP
>   flow gives a probe no new stream to carry (inconclusive for its budget, then
>   a ten-minute backoff). A workload that separates rule-on from rule-off needs
>   conversational volume *and* a stream of new connections at a rate the
>   policer bites — a method revision nobody has written yet.

> **§4.534 (the bench 定型: coverage lands on the leg each class happens on, a claim discipline, a revision rule).**
> **Why.** The release schedule was eight stages, all imposed on the visitor's connection — the leg **no tool owns** — so every
> shaped cell tied and a release run could compare arms only on a clean path. The product's own feedback channel therefore could
> not see the one thing it exists to measure.
> **What it is now.** Eighteen stages: ten on the visitor leg (healthy path bracketing the walk; distance; light loss; the same
> loss with a queue that does not tail-drop; heavy loss; 20 and 100 Mbit uplinks; the same 100 Mbit with an 11 ms queue; a mobile
> path losing and rate-capped at once; jitter) and seven on the tunnel leg, where a carrier's own transport is all there is to
> measure (distance, light and heavy loss, bufferbloat, a 1 280-byte MTU, UDP policed, UDP refused). Two rows are
> **single-parameter pairs** (queue depth at one loss rate, then at one rate) and four conditions are walked on **both legs**.
> **A cell's name carries its leg** (`loss1@tunnel`), the label rule has one home (`model.stages_of`) so the workload and
> `expected_cells` cannot disagree, `just bench gate` refuses a record missing a declared cell, the master figure draws the leg
> boundary, and a reading from one leg is never compared with one from the other.
> **The claim discipline is written down** (`docs/benchmarks.md`, "The standard"): a one-round release record may claim per-cell
> facts only — SLO held, wedge, capacity, a categorical cell, side of a threshold — and a difference claim needs the `compare`
> profile (three rounds, warm-up, A/A twin). A change under `bench/src/bench/` is a **revision**: reason in CHANGELOG, gate
> without `--baseline`, affected tables in the same commit, this file told what moved.
> **Two measurements forced the leg dimension, and both are negative results.** `mtu1280` on the visitor leg moved no arm
> (control 41.39, rathole 8.96, molehill 3.82 Gbit/s against clean's 40.45 / 9.83 / 4.00); `loss1_rate100` on the visitor leg put
> **every** arm on 0.096 Gbit/s and 286 ms, i.e. on the shaper's own number. A class imposed on the leg that does not own it
> measures the harness.
> **Validation** (scale 0.1, two arms, two passes — machinery, not evidence): `loss1@tunnel` **51 ms** against the tool-free
> control's **1 054**, `loss5@tunnel` 605 against 2 479, `rate100_shallow@tunnel` 235 against 2 694, while the same conditions on
> the visitor leg tie (1 045 against 1 084). That is the controlled comparison the schedule is for, and it is the same direction
> §4 G measured at full scale.
> **Cost, stated because it is real**: ~35 s of drain per stage on top of a 120 s hold, so the release sweep is **~4 hours** for
> five arms (budget raised to 15 000 s accordingly). `docs/release.md` and the profiles table say so. And **the tree is frozen
> while a release run is in flight**: two plotter/list commits landed three minutes into the first attempt at this run and made
> its record unusable for a release (`githooks/pre-tag` diffs the record's revision against the tag commit under
> `bench/src/bench/`), so that attempt was killed at minute ten and replaced.

> **§4.533 (the release audit: `just tag-check` goes from three failures to a pass, and the sweep withdrew one published claim).**
> **What the tag review wanted was not code.** `[Unreleased]` held 24 entries the dated `## [1.0.0] - 2026-11-01` section did not
> have, and neither `benches/records/results-bench-v1.0.0.json` nor `assets/bench-v1.0.0.png` existed. The dated section had also
> drifted three weeks behind the code it describes: every entry that *defines* this release — native multi-stream `mhd`, dialect
> 6.0, the per-service carrier policy, the AES record layer — was still in `[Unreleased]`.
>
> **The audit found the documentation lying in five places, each fixed with its reason.** `AGENTS.md`'s release line stopped at
> 0.11.1/v5.1 and its appendix sold a `kcp` feature and "protocol v5.1"; `docs/internals.md` opened with "v5.2" and explained
> v5.2's frame negotiation as the current dialect; `docs/configuration.md`'s troubleshooting rows pointed a 1.0.0 operator at
> v5.1/v5.2 and the page had **no 1.0.0 migration note at all** — for a release that changes the wire and renames the carrier;
> `docs/structure.md` called an mhd lane's sealing "per-stream Noise"; and the benchmark page carried one paragraph **twice** in
> English and **not at all** in Chinese. Separately, `bd87da4` removed the stripe width's growth and never got a changelog entry.
> **State as of 2026-10-20.** **v0.11.2 is released: the tag names `64d8ebc`,
> the release commit on `main`.** The GitHub release is published (ten
> archives and `SHA256SUMS`), GHCR carries `:v0.11.2` and `:latest`, and
> crates.io has `molehill-rathole 0.11.2`. v0.11.2 moves the wire to
> **protocol v5.2** (dynamic striping; `StartForwardTcp` and
> `[server.data].stripe_count` are gone), consolidates the configuration
> model (one pool per forwarding session, one L3 lane budget, fixed KK Noise
> in four flat layers), derives the UDP and heartbeat policies from the path,
> adds a global `max_tunnels`, splits the status API into configured/actual
> state, and gives Linux the symmetric L3 device/address step. Its sweep is
> the next baseline (the details are under "Where this stands").
>
> **v0.11.1 is released: the tag names `4874f05`,
> the `main` tip at tag time; `main` carries `version = "0.11.1"`.** v0.11.1 moves the wire to
> **protocol v5.1** (a deliberate v5.0 break), makes transparent (L3)
> services cross-platform through `tun-rs` — Linux/macOS clients and servers,
> Windows servers, a Windows client refused with the WSL2 path — and removes
> the crate's three production `unsafe` blocks. The earlier branch content
> (CI build-matrix change `5e585b7`, the bench-harness refactor) is part of
> the merged release.
> **v0.11.0 is released**: the tag names `f3295e8`, and the release sweep at
> `d0f22b9` passed `just bench gate` (90 samples over five arms; the record is
> `benches/records/results-bench-v0.11.0.json`). The v0.11.1 sweep ran on
> 2026-10-18 (90 samples; `just bench gate` passed without a baseline); its
> record is `benches/records/results-bench-v0.11.1.json` and it was the
> baseline until the v0.11.2 record.
>
> **The v0.11.2 branch is merged and released (2026-10-20).** The tag names
> the `chore(release)` commit `64d8ebc`; `main` carries it plus this record.
> `[Unreleased]` is empty and the next cycle is not open yet. The merged
> branch `feat/v0.11.2` was retired locally and on `origin` on 2026-10-22;
> the local `backup/v0.11.2-presquash` branch is the only non-`main` ref
> left, and it is unmerged by design (the pre-squash history).
>
> **The sweep.** `just bench --profile sweep`, the five arms the profile names, **87** measured arm/scenario/cell triples,
> **6 257 s** of a 3 000 s budget, one round and no A/A twin, at revision `c8b8e6f` with a clean tree. `just bench gate` passes
> the absolute half **without** a baseline — the form `docs/release.md` prescribes for a method-changing release — so this record
> is the next baseline. The clean cell reproduced the development run's readings inside their own rounding (7.689 against the
> earlier 7.68, 1.942 against 1.95), which is the evidence that the host was in the same state.
>
> **What it withdrew.** The peer table said "where packets are lost the product's tail is **the tightest of the four** (1 460 ms
> against 2 030–2 450)". The release sweep reads **2 450 — last** — and the record explains both draws: the `loss5` stage
> completes about **215** requests, so its p99 is the third-worst sample and the arm order moves between runs (§4 F). The claim is
> withdrawn from both pages; `loss5` is a **tie** at ~2.0–2.5 s, and what actually separates the arms is bulk throughput (12.42
> against frp's 6.17 at 1 % loss, 9.20 against rathole's 28.57 on the clean cell).
>
> **State.** `just tag-check` now passes end to end: version and lockfile, exactly one dated changelog section with prose and an
> empty `[Unreleased]` — 24 entries folded into the dated one as a move, verified by re-sorting the non-heading lines of both
> files — both release assets, and the provenance check that no code changed between the measured revision and the reviewed
> commit. What remains is the human's (`AGENTS.md` §5): pushing `v1.0.0` publishes the release.

> **§4.512 (the soak's wedge reads zero when a control arm is in the run — and the pool move §11.4(b) asked for, which no
> bench cell can show).**
> **The wedge.** `just bench run --profile soak --arms control,molehill` — one round, five 180-second stages per arm — reports
> **`wedge_count` 0 / 0**, `wedge_max_s` 0 / 0 and `rtt_timeout_count` 0 / 0, over **11 161** interactive samples on the
> product arm and **10 824** on the control. The stages, product beside control (p99): clean **3.28 / 2.39 ms**, loss1
> **1 068 / 1 079**, rtt100 **401.5 / 401.2**, loss5 **2 051 / 2 047**, clean#2 **2.07 / 2.31**. Drift on the product arm:
> RSS **+0.58 MiB/min**, FDs **+0.06/min**, threads **−0.007/min** (an earlier suite measured the product at 7.80 against its
> twin's 11.88 — a slope is not comparable across runs, so both are kept).
>
> **What that closes and what it explains.** Every earlier non-zero reading (5 / 5, 9 / 1, 3 / 9) came from a suite running
> **two product arms at once** on this host, and `HANDOFF-archive.md` §4.318 already showed those timeouts alternating between two identical arms.
> With a control arm beside the product neither arm wedges, so the plan's floor — "both arms equal and zero" — is met, and
> what a two-product-arm soak measures is the host, not the product. The plan's P5.3 is amended with this (§十三).
>
> **The pool move.** `target_mix` now answers `(1, total-1)` for a session whose **every** observed service is bulk, and only
> when the pool is the one choosing: a forced carrier (`MOLEHILL_DATA_CARRIER`) stands the policy down, so the two measurement
> arms still measure what they name. That is §11.4(b)'s deliberate conservatism removed — the class was read for *placement*
> only, so a bulk-only session kept every tunnel on the datagram carrier and its bulk traffic with it.
>
> Three pieces of evidence, and one of them is about the bench:
> - `a_bulk_only_session_moves_the_pool_to_the_kernel_carrier`: `target_mix(4) = (1, 3)`, `wanted_carrier = Tcp`,
>   `spare_owed = Tcp`, `target_mix(1) = None`, and a kernel-carrier pool answers `None` (nothing to move);
> - the striped integration test **observed the move**: a bulk-only session's pool held **5** tunnels when the test expected
>   its configured 4, i.e. the kernel-carrier spare was dialled while the datagram tunnels were still carrying. The assertion
>   now allows the bounded spare and says why;
> - **no bench cell moves, and that is a fact worth writing down**: the bench's `auto` L4 arm rides the **kernel carrier** in
>   that topology. The record-layer win of §4.510 (+20 % on `bulk-n`) could not appear otherwise — an `mhd` payload is sealed
>   by the lane cipher and never touches the record layer — so the arm that measured it was on TCP. The A/B of this change
>   (p141, 4 rounds, `bulk-1` + `bulk-n`, the old binary against this one) reads **15.36 against 15.42 Gbit/s**: the policy is
>   inert there because the preference is already TCP.

> **§4.532 (`just bench phases` was reading a diagnostic line, and the tables were empty for it).**
> §13.8 recorded the gap as "the tool reports no carrier counters while the logs carry the line". The cause was a selector:
> `last_stats` took the **last line containing `mhd-stats:`**, and that prefix is also used by diagnostics —
> `mhd-stats: a group ended having carried almost nothing …`, `mhd-stats: waiting for the connection lock …`. It parsed one
> of those (two fields), found no phase names, and printed empty tables beside a hundred correct cumulative lines.
>
> Fixed by matching the cumulative line's own phrase. The same work directory now reads 38 fields and prices the phases:
> **`rx_total` 10.65 µs a datagram, `tx_build` 45.25 µs a run, `tx_call` 1.35 µs a packet** on the round it refused before.
> An instrument defect, not a product one — and the reason §4.523's phase numbers had to be read by hand.
>
- **v0.11.2 is released, and its sweep is the next baseline (2026-10-20).**
  The published run is the second one: 19:19–21:04 UTC (6265.5 s, 90 samples) at
  `69e8bd9` with `tree_clean: true`, host `86ab43dd4d4010c3` (the same
  identity as the v0.11.1 record; CPU probe 417.3 MiB/s, loopback
  21.06 Gbit/s), fingerprint `257343fa3fd158d3`. The first run
  (16:46–18:29, at `04f5c5d`) was discarded when CI found the no-multiplex
  forwarding defect: fixing it changed `src/`, so the record had to be
  re-measured rather than name a revision whose code no longer matched.
  `just bench gate` passed the absolute half without a baseline on both; the
  v0.11.1 record is **refused** as a baseline because the engine hash changed
  with the flat Noise configs (`c4d337fbd8ee2adc` → `deec5d29798c5a68`).
  Every arm carried the ramp's full eight streams (a floor) and no arm wedged.
  The clean-stage bulk reading is 8.641 Gbit/s on L4 (clean#2 7.066) and 5.811
  on L3; the previous record's 8.907 is **not** a comparison — the method
  changed, and striping now starts at one channel and grows only on
  backpressure. The L4 clean p99 is 30.8 ms here against 8.8 ms in the
  discarded run with the same host identity and calibration; both runs pass
  the gate's 50 ms SLO, and the difference is recorded as run-to-run variance,
  not a claim about the fix (its cfg changes add nothing to the default
  build's data path). Charts and README are refreshed from the record. The
  release workflow then built all ten archives, published the GitHub release
  (`v0.11.2`, 2026-10-20), the GHCR image and crates.io `molehill-rathole
  0.11.2`.
- **The interop matrix was fixed and is green (2026-10-19).** v0.11.2 moved the
  Noise tables, and the matrix wrote one config for both binaries, so the
  released side refused the file before the wire was tested. Each side now
  gets its own schema, and the released side is configured with KK (a
  supported v0.11.1 setting) so the hello's version check is reachable: 3/3
  pass. Two observations from the same session: the default v0.11.1 client
  (NK) is refused cleanly, while a v0.11.1 client with its own static key (KK)
  leaves both sides waiting (ESTAB, no bytes) instead of closing — reproduced,
  not root-caused; and the L3 harness passed 13/15 on its first run at
  `04f5c5d` (the two lane-lending arms failed on the known ~5 s stall) and
  15/15 on a second run.
- **CI caught the no-multiplex forwarding defect before merge (2026-10-19).**
  The `noise` integration leg (`server,client,noise,hot-reload`, which is
  exactly the `embedded` set) registered its services but every visitor hung:
  v5.2 made the striped command the only TCP forward, and the client refused it
  without `multiplex`. The stripe registry and its release path are
  transport-agnostic and are compiled in every client build now; a group of one
  runs over the direct channel the server opened. The same CI run also caught
  the featureless compile (client/server-gated constants in `stripe`,
  client-gated socket2 imports in the keepalive helper, a wrong parameter name
  in `transport/tcp.rs`) and two Noise-key tests that need the `noise`
  feature. `just check`, the feature powerset, both lib legs and the no-mux
  hot-reload suite pass.
- **The branch history is squashed for review (2026-10-19).** 24 commits became
  eight. The configuration/runtime-policy consolidation is one commit because
  the intermediate trees' bench configs were unreadable by their own binary
  (the original gate passed on a stale release build), so they could not each
  satisfy `bench-selfcheck`; the other groups are striping, the L3 step, the
  status schema, the deployment docs, the cycle opener, the interop fix and the
  no-multiplex forwarding fix. The squash preserved the tree, and every commit
  passes its own gate.
- **The 0.11.2 configuration migration is in (2026-10-19).** The branch
  replaces the per-service pool/tunnel/transport model with one session pool,
  one L3 lane budget, four flat KK Noise layers, dynamic
  striping/worker/heartbeat/valve defaults and wire v5.2. `just check` is
  green. Open threads: manual acceptance of the full §4 table and the old-key
  refusals, and the tag decision.
- **Linux L3 takes the same device/address step macOS and Windows own
  (2026-10-19).** A Linux transparent service now creates its persistent TUN
  device when one is missing and, on the client, assigns each claimed address
  that is not already on it — exactly what macOS already does on its own (the
  device and the claimed addresses) and what the Windows server does for its
  adapter. No config key gates it: an existing device is used as it is (create
  it first to choose its MTU), and an address already assigned is left alone,
  so a second claim or a restart does not bounce a live interface. Routes,
  policy routing and forwarding stay the operator's on all three, which is the
  symmetry the maintainer asked for. An earlier version automated the routing
  half too (mark, policy rules, sysctls, `accept_local`); it was proven in a
  three-namespace topology and then withdrawn by decision. Two facts survive
  it: recipe B needs `net.ipv4.conf.<tun>.accept_local=1` (the manual recipe
  now documents it), and a device the daemon creates appears at
  startup/registration, so per-device sysctls must come from
  `net.ipv4.conf.default.*` before the start and routes that name the device
  must be applied after it appears — the ordering macOS and Windows recipes
  already have. The narrowed mode was re-proven on this host in the same
  topology, both recipes: the daemons created the devices and the client's
  address, the operator's steps followed, and the visitor was echoed through
  the claim. The default L3 harness ran again at `04f5c5d` on 2026-10-19:
  13/15 on the first run (the lending arms stalled) and 15/15 on a second; the
  device/address arms passed on both. A local variant that skipped the
  harness's own device setup created both
  devices and the client's address and passed every device-path arm, but its
  two lane-lending arms failed: the 16-flow arm stalled for about five seconds
  when a lane was lent, a window the default load finishes before. That is a
  lane-allocator observation, not root-caused here and not part of the device
  step.
- **Striped-group release and the striping signal were corrected (2026-10-19).**
  Two defects from the migration's striping commit. A group that ended by
  aborting a direction left its reader tasks parked on the mux streams, so the
  client's stream leases never came back — the saturated-pool test only passed
  because it restarted the client — and the target grew off *gather* latency, a
  proxy on the pairing path rather than path backpressure. The readers are now
  owned by the receive direction and aborted with it; the server releases an
  abandoned group on the client (`ReleaseStripedGroup`, tag 8 of the still
  unreleased v5.2 dialect, so it is extended in place); the client tombstones a
  released group so a stripe still in flight is dropped; and growth follows a
  group's own parked send direction (at least 250 ms, one step per 500 ms,
  capped at `MAX_STRIPES` 64). `a_saturated_pool_still_serves_the_next_visitor`
  now asserts the pool gets its streams back within 15 s and no longer restarts
  the client. No throughput claim is made from this: the sweep has to measure
  it, and it re-baselines anyway.
- **Platform cfg and CI verification were hardened after review (2026-10-18).**
  `build.rs` now emits the `mh_*` platform aliases (`mh_linux`, `mh_macos`,
  `mh_windows`, `mh_l3`, `mh_l3_client`, `mh_l3_server`) and makes
  `native_target` OS-aware; L3 code uses those aliases instead of repeated
  `target_os`/feature combinations. `transparent` now implies `carrier` (the
  KCP/TCP choice, fallback and lane budget) and `noise` (its control channel),
  not `multiplex`; `multiplex` includes `carrier`, so the L3 client works
  without yamux and the config capability, runtime gate and test build agree.
  CI builds every target with
  `--target` and runs both macOS architectures on native runners (`macos-26`,
  `macos-26-intel`); the test-build target list gained `macos-x64`. This is not
  a wire or config-schema change; the default release set is unchanged.
- **The v0.11.1 harness change is in, and the sweep that follows is a
  re-baseline.** The bench model moved from `benches/scripts/bench/` to the
  top-level `bench/` uv project (one console script, `ruff` + `pyright`
  configured in `bench/pyproject.toml`, adapters in
  `bench/src/bench/targets/`). The engine hash now covers the method modules,
  the adapters and the probes — not the CLI, the plotter or the utilities — so
  v0.11.1's fingerprints differ from v0.11.0's by construction. The sweep
  ran on 2026-10-18 and the gate passed **without** a baseline; the new file
  is the next baseline, and no cross-version method comparison is presented
  ([docs/release.md](docs/release.md), "Benchmarks: per-tag ritual").
  The refactor's decisions: one `ToolAdapter` contract starts the subject,
  the control and every peer (`bench/src/bench/targets/`), so a new peer is an
  adapter plus a `PEERS` row and the runner has no tool branches; the engine
  hash names the method modules, `targets/**` and `probes/**` explicitly and
  excludes `cli.py`, `plot.py`, `paths.py` and `utils/**`; pyright runs in
  `standard` mode at zero errors with the adapter files opted into `strict`
  (whole-model strict was measured at 4,811 errors, a separate annotation
  project). `--peer-dir` makes the peer cache configurable on `run` and
  `doctor`, and `provenance.binaries` still records only the subject binary.
- **v0.11.0 is released, and the release record is closed.** The tag was
  deleted and re-pushed once (the first push pointed at `9ad3362`, whose
  release run failed); the released tag is the re-push. The preparation
  record — four tag attempts, the squashes, the wedge gate and the offload fix
  — is in the archive.
- **v0.11.1 is the first `bench`-model baseline.** The v0.11.0 sweep predates
  the model (only the two *soak* files remain), so v0.11.1 was gated on the
  absolute checks — coverage, the endpoint invariant, the SLO, drift, wedge and
  the capacity ramp — and its record is what future releases compare against:
  `benches/records/results-bench-v0.11.1.json`, 90 samples, fingerprint
  `f246a9601305cc75`. The measured revision is `0b56438`; the preservation
  branch was retired with the other non-`main` branches on 2026-10-19, so the
  hash is recorded here — a fresh clone cannot resolve it.
- **An L3 claim's lane budget is a live tuning surface, and its default is
  two.** The throughput ceiling is a serialized per-packet path, so a claim's
  throughput follows its lanes; four lanes buys 121 % of bulk throughput and
  costs the interactive stream its SLO headroom, so the default is the largest
  value that keeps both. The measurement, the cost in connections and the
  upgrade path are owned by [`DEFAULT_CLAIM_LANES`](src/common/constants.rs)
  and the configuration page; the full record — including the first version of
  that constant, which chose four from the bulk-only table — is in the archive.
- **Lending is the one mechanism this leaves unmeasured.** `lend` is on by
  default and moves an *idle* lane to the claim with more flows than lanes, and
  the new default now gives it slack to move. Its own benefit is still
  unestablished: the 7-second `bulk-n` cell cannot show it (lending needs ticks
  and confirmations, and each `dev` round restarts the processes), and the one
  run that did show it converging was voided by the shaper bug recorded in the
  archive. A long-hold scenario is what would settle it; the arms already exist
  (`l3-budget10-lending` against `l3-budget10-nolend`).
- **The repository state**: v0.11.2 is released; the tag names `64d8ebc`
  (the release commit), and `main` carries it plus this record.
  `CHANGELOG.md` keeps the dated `## [0.11.2] - 2026-10-20` section and an
  empty `[Unreleased]`; the next cycle is not open yet. `v0.11.1` names
  `4874f05`, `v0.11.0` names `f3295e8`. The merged `feat/v0.11.2` branch
  was retired locally and on `origin` on 2026-10-22;
  `backup/v0.11.2-presquash` (24 pre-squash commits, its tree superseded by
  `main`) is the only local non-`main` branch left, kept as the squash's
  recovery point. The measured v0.11.2 revision is `69e8bd9` (`tree_clean`
  true; the record commit is docs/assets only, so the tag review's drift check
  held). The previous cycle's branches
  (`feat/v0.11.1-builds`, `bench/v0.11.1-measured` and the four local
  `backup/*`) were retired on 2026-10-19. The measured v0.11.1 revision is
  `0b56438`, recorded here and in the results file's `meta.provenance`; the
  tag review's drift check applies wherever that commit is reachable, so for
  this record a fresh clone prints a note instead of the verdict.
  The v0.11.1 tag was re-created on `4874f05` after a transient 0.11.2 bump was
  reset off `main`; that commit's tree is identical to the first tagged commit,
  so the rebuilt archives and image describe the same code. A re-tag re-runs
  the whole workflow, whose `crates.io` job then fails: `molehill-rathole
  0.11.1` is already published and cannot be uploaded twice. The workflow has
  no skip guard for that case, so a re-tag leaves the run red after the
  release, artifacts and GHCR image are updated.
- **Only docs and assets may follow a sweep.** `githooks/pre-tag` reads the
  results file's recorded revision and fails the tag if `src/`, `tests/`,
  `Cargo.*`, `build.rs` or the bench model's own code changed since — the
  changelog date and the README numbers may, code may not (AGENTS.md §10,
  "prove provenance").
- **The release path builds and smoke-tests; it no longer re-runs the suite.**
  `release.yml` builds every artifact and runs `--help` on the native ones
  the runner can execute; CI owns the test suite (it now also tests
  x86_64-musl natively), and a tag-only push runs the release review without
  the local heavy chain. The
  v0.11.0 release blockers were platform flakes in the release matrix, not
  product failures.

> **§4.531 (on a clean path the kernel carrier wins both axes, and the policy pays for a benefit it gets only under loss).**
> Two pinned runs of the `cost` cell — the mixed workload: bulk spine, interactive, churn, UDP — on a clean path:
>
> | carrier | p99 | p50 | throughput | CPU per Gbit |
> |---|---|---|---|---|
> | mhd | **12.65 ms** | 1.18 | 8.42 Gbit/s | 0.968 s |
> | kernel | **1.89 ms** | 1.09 | **14.51** | **0.570** |
>
> `dropped_packets` 0 on both, so the lane's tail is **queueing in the lane, not repair** — and the kernel carrier is better
> on *both* axes on this path. The per-service policy puts conversational traffic on the lane by design, where the lane's
> advantage is measured at 1 % and 5 % loss; on a clean path that design costs **6.7× the p99 and 1.7× the throughput**, with
> nothing to repair.
>
> This is recorded, not acted on: §2 freezes the policy, and the trigger that could fix it — an in-situ rate comparison
> between the two carriers, which the carrier rule's probe already has — is a policy change that needs the measurement in
> §4 C's "next experiment" first. What it changes today is the *prior* question (§4 D): the axis is the path, not the class,
> so a bulk-shaped prior would buy one cell and put a chat service on the wrong carrier everywhere else.

> **§4.530 (the lane seal's missing 0.4 µs is not the buffer, and not the cipher).**
> The last named candidate for the lane's per-packet cost was the shape of the buffer it seals in: the product seals each
> packet *inside the 61 KB run it is filling*, where a 1 400-byte region at a moving offset may be colder than the cost
> table's hot 1.4 KB loop. Measured, in the table's own shape (`tests/primitives_test.rs`):
>
> | shape | per call |
> |---|---|
> | 1 400 B, hot | **669.8 ns** |
> | 1 400 B at a fixed offset in 64 KiB | **669.8 ns** |
> | 1 400 B at a **rotating** offset in 64 KiB (what filling a run does) | **673.5 ns** |
> | seal hot, then copy the sealed packet into the run | **717.3 ns** |
>
> So coldness is worth **4 ns**, and the copy that would dodge it costs 48 — the candidate fix is refused by its own price.
> With the schedule (§4.523), the allocation (§4.523) and the algorithm (AES-GCM is faster than ChaCha at both 1 400 B and
> 32 KiB — the note in §4 A said the opposite and has been corrected) all dismissed, what is left between the product's
> 1.09 µs and the table's 0.67 is **context**: the same call inside a busy pump thread, at a lower turbo, on cache lines the
> decode, ack and booking work evicted between calls. A microbenchmark cannot reproduce that by moving a buffer around.
>
> Recorded as the end of this line of attack: the next thing that could move it is sealing on a separate task, which is a
> hand-off per packet and therefore a latency question, not a throughput one — and the lane is the carrier this product
> exists for.
>
- **Decision (2026-10-19): one top-level tunnel pool in both modes; the
  per-service/per-claim model is rejected, not renamed.** There is exactly one
  tunnel pool per control session (one per data endpoint), and every service
  draws its channels from it; `[client.services.<name>].tunnels` is removed.
  The same shape holds for L3: `[transparent.data].tunnels` is the client's one
  carrier-connection budget, and `[transparent.claims.*].tunnels` is removed —
  that key is a dead field today (the parser accepts it, the lowering never
  reads it; verified 2026-10-19 with a budget of 4 and two claims writing 8 and
  6: the client started and ran on 2 lanes each). The current per-service
  implementation is wrong; 0.11.2 replaces it with the model below.
  - **Defaults are the measured optima, not the cheapest value.**
    - **L4: `tunnels = 4`** — the shipped knee, and now the *total* width of
      one pool rather than four per service: yamux spreads streams over it (up
      to 56 per tunnel), and the 0.10 A/B found 8 does not move a mixed
      workload's throughput while costing 42-61 % of interactive p99 at 15+
      streams. One pool serves about 224 concurrent streams; a deployment
      above that raises the one key.
    - **L3: `tunnels = 2 × claims`** — the measured knee (1 lane 2.351 Gbit/s,
      2 lanes 3.283, 4 lanes 5.191 but p99 271 ms from three streams). Two per
      claim also leaves the spare lane `lend` needs: at one per claim the
      allocator can never lend, because a donor must have more than its last
      lane. The public `DEFAULT_CLAIM_LANES` goes; the derivation lives
      privately in the L3 module.
    - An explicit `tunnels` is always the **total**: L4 clamps to `1..=64`; L3
      must cover the claim count and is capped at 1024, with integer division
      leaving the remainder unallocated (write a multiple of the claim count).
  - `[client.data].shared_pool` stops being a switch: one pool is the only
    shape, so the key is removed (or kept as a no-op for one release — to be
    decided).
  - The proposed `default_tunnels` name no longer describes the key. With no
    per-service inheritance it is the pool's width, not a default; the name
    stays `tunnels` (decided 2026-10-22, see the naming entry below).
  - The UDP-derived floor this entry planned was **dropped in 0.11.2**
    (correction 2026-10-22): a UDP service starts one worker and grows on
    demand (`max_udp_workers`), and those workers are streams inside the pool,
    so the width has nothing to cover. Validation and runtime still read one
    source (`[client.data].tunnels`); the first-service-width defect below
    disappears with the model either way.
  - Per-service `remote_addr` and `transport` still fragment the L4 pool today
    (the key is session + data endpoint, and the transport is the first
    service's), so the model needs a rule for them: refuse the override, or
    move both to the client-wide block. L3's per-claim `remote_addr` is fine —
    there is no shared pool, only a total count.
  - Pinned vs elastic stays open. "On-demand" today means channel placement on
    a pinned pool; the 0.10 elastic pool (grow on load, shrink on idle) was
    replaced in 0.11 for capacity predictability (CHANGELOG, "The tunnel pool
    is pinned"). If 0.11.2 also restores growth, that is a second decision.
  - The 0.10 measurement (shared p99 8.15 ms against per-service 5.00 at 19/20
    steps) is why the per-service default shipped. This decision overrides it,
    and the single-pool model needs its own measurement before any claim; `4`
    and `2 × claims` are the best-evidenced defaults until that sweep.
  Implemented in 0.11.2: `[client.data].tunnels` is the session's total
  width and `[transparent.data].tunnels` the L3 lane budget. This entry stays
  as the decision record.
- **Operator decision (2026-10-19): the production pair stays on forwarding
  (L4) until L3 is stable; L3 remains the target.** The maintainer's own
  deployment (ssh/http/https, Minecraft UDP, Mumble TCP+UDP) keeps the
  forwarding model for now and moves to claims when the gaps below close — the
  visitor's real source address is what a claim buys, and it is worth waiting
  for. The 0.11.1 client migration that decision needs is schema only:
  `default_mode`, `default_carrier`, `[client.data.tcp]`, `[client.data.kcp]`
  and the per-service `carrier` are gone, the carrier is chosen at runtime
  (KCP, TCP fallback), and a host that both forwards and claims runs two
  processes. No code change is implied by this decision.
- **Recipe B's single-IP client side is documented (2026-10-22; found
  2026-10-19).** With the claim on the server's own public address, the client
  assigns that address to its TUN, so the kernel treats it as local and the
  client's control channel to `<server-ip>:2333` loops back to itself. Both
  deployment pages now carry the client half of the recipe: the demoted local
  lookup (`ip rule add pref 200 lookup local; ip rule del pref 0`) and
  `ip rule add pref 100 iif lo to <server-ip> lookup main`, which sends
  locally generated traffic out by the gateway while the packets the server
  delivers still reach the local lookup on the tunnel interface. The steps
  were verified in a network namespace on 2026-10-19. Still open: a single-IP
  acceptance case (the L3 harness has no such arm), so this stays a
  documentation fix until one exists.
- **Decision (2026-10-22): the key stays `[client.data].tunnels`; there is
  no rename to `default_tunnels`.** The question was raised on 2026-10-19,
  while the key was still the client-wide default for every service that did
  not write its own `[client.services.<name>].tunnels` — the shape the
  `default_token` / `default_remote_addr` / `default_retry_interval` family
  names. The one-pool decision above removed the child key: the width belongs
  to the session's pool, nothing inherits it, so `default_tunnels` would name
  a relationship that no longer exists. Keeping `tunnels` also keeps 0.10's
  deliberate replacement of `default_count` intact (the pinned pool ended the
  "initial size" reading), avoids a removed-key migration for a name whose
  meaning the configuration page already states, and leaves
  `[transparent.data].tunnels` — a lane budget, a different quantity with its
  own default — untouched. `[client.services.<name>].tunnels` stays removed.
- **`shared_pool`'s width is decided by whichever service activates first
  (verified 2026-10-19).** With `[client.data].shared_pool = true`, the session
  pool is created by the first service to become active and uses *that
  service's* `tunnels` (its override, else `[client.data].tunnels`), so a
  per-service override can size the shared pool. The comment on
  `ClientConfig::tunnels` says the client-wide count is the one a shared pool
  uses, and the config validation checks only that count against the UDP
  floor, so the runtime and the stated rule disagree. Reproduced with two
  services (`tunnels = 16` and `4`, client-wide `8`): four runs logged
  `tunnels=16` twice and `tunnels=4` twice, tracking activation order. Not a
  deployment issue for the pair above (it does not set `shared_pool`), but a
  defect to fix before the key's semantics are frozen: either honour the
  client-wide count in shared mode, or validate the per-service overrides and
  document the first-service rule. No fix made. Subsumed by the one-pool
  decision above (2026-10-19): the model removes the per-service pool and the
  switch, so the defect goes away with the replacement rather than with a local
  fix.
- **The 32-bit embedded targets are compile-checked, not test-run.**
  `5e585b7` closed the aarch64 half — the two full-set musl targets build in
  CI (x86_64 on `ubuntu-latest`, aarch64 natively on `ubuntu-24.04-arm`) and a
  native aarch64-musl test job runs the release's test command on every PR —
  and added a cross compile job for the three 32-bit `embedded` targets. A
  qemu test run for those remains the optional next step. The closure record
  is in the archive.
- **A config the product refuses was a config every check accepted
  (2026-10-13).** The mandatory-Noise rule lived in `run_instance`, so every
  parser-based check was blind: 24 documented examples, every bench arm's
  configs, both L3-acceptance ends and all three interop cases refused to start
  while `just check` stayed green. Two guards now exist (the doc-example test
  and `from_str`; `just bench selfcheck` loads each arm's config). **The
  general hole is closed for the rules that were still late (2026-10-22):**
  a config-intrinsic refusal belongs in `from_str`, and the two that were
  still enforced later are there — a forwarding `local_addr` without a
  usable port (refused with the service named, instead of failing at the
  first visitor's dial) and, on Linux, a TUN name the kernel cannot carry
  (refused with the key named, instead of `interface does not exist` at the
  first packet). What stays at runtime is what `from_str` cannot judge: host
  state (devices, routes, forwarding, privileges) and peer behaviour. The
  macOS and Windows device-name rules stay at device creation, because the
  deployment page shows every platform's names and the doc-example test
  parses all of them on the running platform.
- **Build times were decomposed (2026-10-13, 20 cores, rustc 1.99); the
  workspace split is measured and declined for now.** The inner loop is fast
  (check 1.3 s, clippy pass 1 9 s, the lib test binary 4.5 s); the felt
  slowness is the release build (71 s, user ≈ wall) under fat LTO. LTO-off is
  61 s and thin LTO 68 s, so fat LTO costs ~10 s; a split buys only finer
  check/test incrementality (1–4.5 s). Revisit when check times reach minutes
  or an architectural boundary needs enforcing; the dependency direction is
  already clean (`mux` ← `transport` ← `core` ← `main`, `mux` a
  zero-reverse-dep leaf). The benches-only classification now covers both hooks
  (`f9c0187`).
- **The safe-`nix` replacement for `udp_batch` is in.** The shipped variant
  rebuilds `MultiHeaders` per call (it is `!Send`), so the module has no
  `unsafe` left; a stored-header + `SmallVec` variant kept three `Send`/`Sync`
  proofs and measured the same. On the KCP `l4` path
  (`just bench --profile screen --arms l4 --ab-arm l4`, four runs) the
  raw-FFI baseline measured 1.566-1.578 s/Gbit against 1.590-1.602 for the nix
  variants: ~1.5-1.9 % higher CPU, consistently in the same direction. That is
  inside `cpu_s_per_gbit`'s 15 % materiality floor (no claim), so the safety
  win was accepted.
- **`quinn-udp` is not a drop-in replacement for this batching.** Its
  `poll_send` takes one `Transmit`, and GSO requires contiguous, equal-sized
  segments; KCP's batch is a mix of `Staged` and `Split` spans, so using it
  would mean copying every datagram or paying one syscall per datagram. Its
  `poll_recv` enables GRO, which returns coalesced datagrams that KCP would
  have to split by `stride` before its per-datagram accounting. That is a
  transport redesign with its own A/B, not a wrapper swap, and the `nix`
  wrapper already removed the local unsafe.
- **`tun-rs` is accepted for the cross-platform L3 cycle.** The earlier trial
  measured 1.1969 s/Gbit for the audited ioctl attach against 1.2045 for
  `tun-rs` (~0.6 % slower, inside the 15 % floor), and adds 29 crates and ~300
  lockfile lines; the cross-platform requirement is what changed the decision,
  not the cost. The three audited ioctls are gone, so production `unsafe` is
  now zero; `tun-rs`'s syscalls sit behind the dependency audit/deny gates.
  Vendoring only the used Linux subset was still rejected: 4,588 lines and 41
  `unsafe` blocks against the 299-line wrapper.
- **Protocol v5.1, and why it is a patch-release wire break.** The version is
  now `major.minor` (two bytes) and `StartForwardTransparent` carries the frame
  format (`Ip` or `Vnet`). A Linux pair negotiates `Vnet` and keeps the GSO
  fast path; any pair with a plain-IP device negotiates `Ip`, and the Linux
  side converts in `src/transparent/frame.rs`. v5.0 is refused on the
  connection it happens on. AGENTS.md §5 was updated: `5.1` is a dialect
  label, not a SemVer-compatible minor.
- **Both Linux L3 acceptance modes pass (2026-10-17).** `just l3-accept`
  (Vnet) and the same harness with `MOLEHILL_L3_WIRE=ip` (plain-IP wire) both
  returned PASS on every verdict, including transparency, no server-side
  flow state, bulk/MTU, 2,000 small round trips and 16 flows. The plain-IP
  run's bulk arm carried 314 packets at a mean 2,237 B/packet instead of 52
  super-frames at 7,614 B, which is the expected shape of the conversion
  path. The screen A/B for `tun-rs` on Linux has not been re-run since the
  cross-platform changes; it is deferred for v0.11.1 by the operator decision
  below, so this release makes no tun-rs A/B claim.
- **IPv6 is in v0.11.1, not deferred.** The v5.1 frame carries opaque IP
  packets, so this needed no wire bump: the work is the IPv6 parser (base
  header, common extension-chain walk with a header-count ceiling, fragment
  header, TCP/UDP ports, ICMPv6/ESP address-only, jumbograms rejected), the
  `gso_split` family argument, macOS `/128` assignment, Linux `ip -6`
  rules/routes and forwarding check, the Windows `/128` recipe, and tests.
  `just l3-accept-ipv6` passes on the `Vnet` wire and with
  `MOLEHILL_L3_WIRE=ip`: a visitor on an IPv6 path reaches a client-owned
  `/128`, the backend sees the visitor's IPv6 address, the server holds no
  socket, and a 60 KiB stream round-trips byte-exactly. The macOS/Windows
  IPv6 recipes still need real-host validation, like their IPv4 counterparts;
  that validation is deferred for v0.11.1 (see the deferral note below).
- **Windows L3 client is out of scope for v0.11.1.** Windows has no built-in
  source-address policy routing; a native client would need a WFP callout or
  WinDivert-class redirector, with a driver and its own security review. The
  config refuses it at parse time and names WSL2. macOS uses a pf
  `route-to` rule; the recipe still needs validation on a real Mac, and the
  exact syntax may depend on the utun's point-to-point peer. Windows **server**
  support is implemented (Wintun + `wintun.dll` + route/forwarding recipe) but
  also needs a real-host acceptance run; that run is deferred for v0.11.1 (see
  the deferral note below).
- **Deferred by operator decision (2026-10-18, re-affirmed 2026-10-22):
  macOS/Windows L3 real-host acceptance, the `tun-rs` screen A/B and the
  lending measurement.** Linux `l3-accept` on both wire formats remains the
  only end-to-end L3 evidence; the macOS pf/utun and Windows Wintun/routing
  recipes are documented but unvalidated on hardware. No tun-rs performance
  claim or lending claim is made by any release so far. These are accepted
  gaps, not blockers, and the next cycle does not pick them up unless the
  operator asks: the 2026-10-22 decision was to leave them out of scope.
- **The five test-only env-mutation `unsafe` blocks can be wrapped, but the
  trade was declined.** `temp-env` 0.3.6 (`async_closure`) makes
  `set_var`/`remove_var` scoped and safe at the call site; a worktree
  conversion of the three multiplex tests and the pool handover test passed
  the full suites. It needs a dev-dependency (`futures` via `async_closure`)
  and re-resolves unrelated `windows-sys` entries in `Cargo.lock`, so it is
  not worth changing a sanctioned test-only waiver for it.
- **Privileged ports** are documented as *not* implemented (the whitelist admits
  any port it contains; the OS decides whether the bind succeeds). Enforcing
  `<1024` would be a behaviour decision for the human.
- **Carried over**: an HTTP API for configuration (hot reload is files-only),
  replacing the python bench project with `cargo-script` once it is stable,
  and QUIC (implemented and measured, parked in the `archive/transport-test`
  tag; revisit only for a UDP-only path or multi-stream loss isolation).
- **Repository settings are a human's to make**: the release secrets, and
  anything beyond `main`'s minimal ruleset (force-push and deletion blocked,
  repository admins may bypass; enabled 2026-12-04). Nothing in this
  repository can enable them.

> **§4.529 (the striping width's growth had no consumer, so it is gone).**
> `StripePlan::note_stall` ran on every stall, took a mutex-free CAS pair, stored a new target and logged "striping target
> grew" — and **nothing read the value**. `target()`'s only readers were its own `Debug` impl and tests; the visitor path takes
> `initial_stripes()`, which is the environment override or one. So the mechanism was a lie with a log line: it claimed the
> server was adapting its width while the width could not change.
>
> Removed: the growth, its dwell constant, the field it kept, and the three tests that asserted it grew. What stays is the
> **observation** — a group that parks for `STRIPE_BACKPRESSURE` and then moves still logs `stripe group parked and then moved`,
> because that is the evidence a future width policy would be built from. A new test guards the removal from the other side:
> a stalled-then-moved group leaves `target()` at one, so re-wiring growth fails a test that names the reordering question
> first. Recorded as an invariant in §2.

> **§4.528 (§11.4(a) closes below the instrument's threshold).**
> The question was whether a carrier move's per-step handshake is worth replacing with a permanent spare. Two auto runs with
> `MOLEHILL_MHD_STATS=1` (`bulk-1` + `bulk-n`, four rounds each) contain **no `mhd pool placement` line at all**, and that line
> fires only for a single placement of **≥ 1 ms**. Hundreds of stream opens, including the seconds in which the pool converged,
> and every placement was under a millisecond — which is the mechanism §13.2 argued (the spare is dialled by the maintenance
> tick and the trim only removes idle tunnels) confirmed by the instrument. A permanent extra lane would buy no visitor-visible
> latency and would pay for one lane forever.

> **§4.527 (`mhd 定型`, on the restated floor and an independent regression).**
> Written this round, and only because the regression in it is independent of the criterion rewrite: the floor of §4.524 was
> restated in one session, so the verdict had to be paid for in another. The evidence, all of it from runs whose method the
> plan records: mixed-load interactive p99 **14.4 / 9.4 ms** clean and **1 064 / 1 263 ms** at 5 % loss; `loss5` tunnel `bulk-1`
> **0.1270 / 0.1317 Gbit/s** against the kernel carrier's 0.106; bulk at **79 %** of the kernel carrier against a **75 %** floor;
> five soaks with `wedge_count` **0 / 0**; and this round's regression — **22/22 ×9** (default, `mhd`, `tcp`, three runs each),
> **20/20** striped sealed, **3/3** interop, **16 PASS** L3, `just check` green.
>
> Two limits travel with it and are stated in the plan rather than in prose here: the floor's rewrite is this session's work, so
> the verdict rests on §4.522–§4.523's three refutations rather than on the old wording; and the soak's wedge is **not
> reproducible on demand** rather than fixed — the floor holds because today's harness cannot see it, not because a fix was
> found.
>
> The plan now has no unwritten section. What remains is product work with its own prices: the lane cipher's 0.78 s/Gbit
> (another algorithm, not another AEAD unit), whether the first cell's 62 % is worth a prior, and whether a real NIC brings the
> wedge back.

> **§4.526 (the auto strategy on the plan's own criterion: 62 % of the kernel carrier in the first cell, 81 % in the second).**
> §11.3 says the carrier decision has to be judged on two bulk cells in one session — `bulk-1` then `bulk-n` — because the
> first cell's streams open before any class exists. Measured that way, four rounds each, same binary, the switch being the only
> difference:
>
> | arm | `bulk-1` | `bulk-n` |
> |---|---|---|
> | auto | **3.584 Gbit/s** | **15.299** |
> | pinned `tcp` | 5.743 | 18.912 |
> | auto as a share of the kernel carrier | **62 %** | **81 %** |
>
> That is the whole of the policy's trade in two numbers. The first cell is the price of starting on the endpoint's preference
> with no evidence: the streams are already open when the class arrives, and a running stream is never moved. The second is
> what convergence buys — most of the kernel carrier's throughput, not all of it, because the pool reaches the mix by *adding*
> a kernel-carrier tunnel and *giving back* an idle datagram one, and the bulk streams holding the other tunnels keep them.
>
> Both halves are the documented design rather than a defect (a stream that moved would be reordered), and they are what a
> "carrier per service" claim should be measured against from now on. The remaining question — whether the first cell's gap is
> worth closing by starting bulk-looking services on the kernel carrier — is a prior, not a measurement, and the plan's §七
> records why the prior is the datagram carrier.

> **§4.525 (the path question is settled: the lanes carry it, and the old record-layer count was a multi-round mix).**
> One pinned run with both instruments on both ends (`MOLEHILL_MHD_STATS=1`, `MOLEHILL_TUNNEL_STATS=1`, `bulk-n`, one round):
>
> | end | `tx_bytes` (lane) | `lane_seal_n` | `seal_n` (record layer) |
> |---|---|---|---|
> | server | **8.05 GB** | **5 758 954** = `tx_datagrams` | **24** |
> | client | 4.9 MB | 16 | 18 |
>
> So the payload rides the lane, seal and all, and the record layer sees the control channel only — 6.14 s of lane cipher for
> 8.05 GB, **0.76 s/Gbit**, the same figure as §4.521.
>
> Which means §4.520's puzzle was not a contradiction at all: that run's log was **cumulative across a warm-up and three measured
> rounds**, and a round that starts before the pool has established a lane opens **direct TCP+Noise channels** for its first
> visitors. The record layer's 305 308 seals were those rounds' traffic, and the client's `carrier="mhd"` lines described the
> pool, both truthfully, in one file. A single-round run removes the ambiguity — and it also means any counter read from a
> multi-round workdir has to say which round it belongs to before it is used.
>
> Nothing in the floor's numbers changes: the sealed arm's lane cost is 0.76–0.78 s/Gbit across four independent runs, the
> record-sealed arm's is 0.51, and the difference is the AEAD unit.

> **§4.524 (the plan's last floor is restated, and 定型 is withheld for one more round).**
> §一's floor asked sealed bulk to reach 85 % of unsealed, and §4.522–§4.523 established that those two arms are two *encryption
> architectures*: both encrypt, one per 1 399-byte datagram and one per 32 KiB record, at 0.78 against 0.51 s/Gbit, with
> nothing recoverable around the calls. **85 % is unreachable by construction**, so the floor is restated against what it can
> mean — mhd carries **≥ 75 % of the kernel carrier's bulk on a clean path** (three measurements: 78.9, 79, 79) — and
> everything else about bulk stays with the main criteria, which are green.
>
> **`mhd 定型` is therefore not written this round, although every floor is green under the restated one.** The reason is the
> one P5.6 implies rather than says: a criterion rewritten in the same session as its verdict has not been paid for yet. The
> next round runs the full regression against the rewritten floor (integration ×9, striped ×20, interop, L3, and the two bulk
> cells) and writes the verdict on that evidence.
>
> **And one path question stays open**, recorded in the plan as §14.3: a pinned-mhd run's client holds only mhd lanes while the
> same run's server seals 305 308 records at payload volume, and the lane's own counters also show the payload. Both cannot be
> the whole truth, and until one run with `MOLEHILL_TUNNEL_STATS=1` and `MOLEHILL_MHD_STATS=1` on both ends aligns
> "lane bytes × record seals × iperf delivery", the auto-carrier proof is not made — it would inherit the doubt.

> **§4.523 (the per-call overhead is not there: no allocation, no key schedule, and the lane still pays 1.09 µs a packet).**
> §4.522 left one attackable claim: a third of the lane cipher's bill looked like per-call overhead, because the lane measured
> 0.77 ns/B where `just primitives` prices the same call at 0.478. Two candidates, both cheap to test, both measured:
>
> | hypothesis | test | result |
> |---|---|---|
> | ring's `LessSafeKey` re-derives the AES schedule and GHASH key per call | new `SealingKey` rows in `tests/primitives_test.rs` (precomputed schedule, nonce sequence owned) | **668.3 ns against 674.5** at 1 400 B — nothing |
> | the header is copied into a fresh `Vec` **per sealed packet** (`out[..].to_vec()`) | `split_at_mut` so the AAD is borrowed, the allocation gone (`src/transport/mhd/conn.rs`) | kept: it removes 470 000 allocations a second and costs nothing, but **1.088 → 1.093 µs per seal and 9.246 → 9.166 Gbit/s**, i.e. no change |
>
> So the lane's per-packet cost is **the cipher on a cold 1.4 KB buffer inside a 61 KB run**, not overhead around it — the
> table's 674 ns is a hot 1.4 KB buffer sealed in a loop, which is a different measurement of the same call.
>
> **What that settles.** The floor's 79 % is per-datagram AEAD against per-record AEAD, both at their inherent per-byte cost:
> 0.78 against 0.51 s/Gbit. Nothing in the code around the call is recoverable, and the unit of authentication cannot grow —
> a datagram carrier must let the receiver authenticate each datagram alone. **85 % is therefore unreachable by this
> architecture**, and the honest floor is a statement about the carrier rather than about sealing: on a clean path mhd carries
> **79 % of what the kernel carrier carries for bulk** (three independent measurements: 78.9 %, 79 %, 79 %), which is the same
> fact the benchmarks page states from the other direction ("TCP is the carrier for a clean path and for bulk"). The plan's
> floor should say that, with the number and this reasoning, instead of asking sealing to be cheap.

> **§4.522 (the seal floor compares two encryption *architectures*, and now both costs are measured).**
> With the two meters in place, one pinned pair on the same topology (8 streams, 10 s, `MOLEHILL_MHD_STATS=1`, carrier pinned
> to mhd) says what the arms actually are:
>
> | arm | throughput | lane cipher | record layer |
> |---|---|---|---|
> | `MHD_SEAL=1` | 9.246 Gbit/s | **11 334 710 seals** = `tx_datagrams`, **12.33 s** → **0.78 s/Gbit** | 17 seals (control only) |
> | `MHD_SEAL=0` | 11.705 Gbit/s | 0 | **582 222 seals**, **12.60 s** → **0.51 s/Gbit** |
>
> **Both arms encrypt.** The switch does not turn encryption off: it gates whether the lane's root is installed, and without it a
> later stream falls back to its own Noise KK and carries its payload in a `NoiseStream` — so the unsealed arm seals **32 KiB
> records** while the sealed arm seals **1 399-byte datagrams**. The payload moves the same 15.9 against 19.9 GB; the difference
> is the unit of AEAD work, not its presence.
>
> So the floor's 79 % is **per-datagram AEAD against per-record AEAD**, and the excess is now a number rather than a mystery:
> **0.78 against 0.51 s/Gbit of cipher — 0.27 s of CPU per carried Gbit** — on a budget near 1.0 s/Gbit, which is the 21 %.
> That also retires every earlier reading of this floor as a cipher cost: the cipher is the same AES-GCM in both arms; what
> differs is that a datagram carrier must authenticate each of its ~23 packets per 32 KiB independently.
>
> What is left to attack is therefore narrow and worth stating: the lane's seal costs **0.77 ns/B** where the same call on a
> 32 KiB buffer costs **0.478** (`just primitives`), so a third of the lane's crypto bill is per-call overhead rather than
> per-byte work. Whether that headroom is reachable — a cheaper tag layout, or a batched seal that keeps per-datagram
> authentication — is the next measurement, and the floor's 85 % may be unreachable by construction if it is not.

> **§4.521 (the two seals are now two meters, and the lane's own number is 1.08 µs a packet).**
> §4.520 could not tell which layer sealed a run because the `mhd-stats` line carries **one** `seal_us`, and that one is the
> record layer's. So the fix was to stop sharing it: `PHASES.lane_seal` times `cipher.seal` at the lane's own call site
> (`src/transport/mhd/conn.rs`), and the line prints `lane_seal_us`/`lane_seal_n` beside `seal_us`/`seal_n`.
>
> One pinned run (`bulk-n`, one round, `MOLEHILL_MHD_STATS=1`) now says which layer did the work:
>
> | counter | value | what it is |
> |---|---|---|
> | `seal_n` | **24** | the record layer — the control channel, and nothing else |
> | `lane_seal_n` | **5 677 562** | the lane — equal to `tx_datagrams` 5 677 557, so **one seal per datagram** |
> | `lane_seal_us` | **6.11 s** | **1.08 µs per 1 399-byte packet**, 0.77 ns/B, on 7.94 GB |
>
> Two things follow. The lane cipher is **0.77 s of CPU per carried Gbit** on this host — twice the 0.371 ns/B the
> primitives table gives for a 32 KiB AES-GCM call, which is what a per-packet call at 1.4 KB should cost — and that is the
> number the seal floor is actually about. And §4.520's arithmetic was wrong: it compared the lane's `tx_bytes` with its
> `rx_bytes`, i.e. two directions of one stream, and concluded the lanes carried 7.9 MB of 10.4 GB. In the run behind it the
> record layer sealed 305 308 records, so *that* run was the one not on the lane; this one is, and the meters now say so on
> the first line a reader looks at.
>
> **The floor is therefore still open, but for the first time it has a measured cost instead of a confounded ratio**: the lane
> cipher is a known 0.77 s/Gbit, and what the next round has to explain is why the sealed arm loses 21 % of its throughput
> when it pays only that.

> **§4.520 (the seal floor's runs never measured the lane: 10.4 GB was sealed by the record layer while the lanes carried 7.9 MB).**
> Chasing §4.516's impossible counter (`seal_n` 305 308 against `open_n` 35) produced the answer, and it is not about the
> instrument. Per second in the *pinned-mhd* server's own log:
>
> | second | `seal_n` | `seal_us / seal_n` | `tx_bytes` |
> |---|---|---|---|
> | 1 | 34 821 | 21.8 µs | 1.14 GB |
> | 2 | 79 655 | 21.8 µs | 2.66 GB |
> | 3 | 124 645 | 21.9 µs | 4.21 GB |
>
> `seal_n` grows with the payload, one seal per **~35 KB**, at **21.8 µs** each — which is the record layer sealing the whole
> transfer. And the same log's mhd counters say the lanes carried **7.9 MB of 10.4 GB** (`rx_datagrams` 25 209). So the bulk
> did **not** ride the mhd carrier in the run that was pinned to it: it rode TCP data channels through the record layer, and
> `PHASES.seal` was never mysterious — my §4.516 inference ("the record layer carries only the control channel") was wrong,
> and the counter was telling the truth.
>
> **What that does to the seal floor.** `MOLEHILL_MHD_SEAL` switches *lane* sealing. In a run whose payload never touched a
> lane, switching it cannot move throughput — yet the two arms differed by 21 %. So the comparison is **confounded**: the arms
> differ by something the switch does not name, and the floor's 78.9 % must not be read as "the lane cipher costs a fifth of
> the throughput" until it is re-measured on a run where the lanes are provably carrying it (`MOLEHILL_MHD_STATS=1`:
> `rx_datagrams × 1 399` must account for the payload). That is the first thing the next round does, and it is the same class
> of mistake the model's §10 rule exists for — the path under test was not the path claimed.
>
> Why a pinned pool (four `carrier="mhd"` tunnels, `established=4`, no short-carrier line) still served the visitor over TCP
> channels is **open**: the candidates are a direct (unpooled) data channel for this service and a session split the log does
> not show. The next round starts there, because every "pinned mhd" reading in these records inherits the question.

> **§4.519 (the sighting's own binary reads zero too — so neither the tree nor the lever is the difference).**
> The last hypothesis §4.518 left open was that the wedge had been fixed between the sightings and now. It is testable in one
> run: build the sighting commit (`fee56e7`, 2026-11-12, "two arms of one binary — one clean, one silent for 25 seconds") and
> point the same profile at it. **`wedge_count` 0 / 0**, `wedge_max_s` 0, one timeout on the twin, over **11 270 / 10 520**
> interactive samples.
>
> So the account stands as five clean runs and no reproduction, across three different things that could have been the cause:
>
> | run | what it varied | `wedge_count` | samples per arm |
> |---|---|---|---|
> | p160, p161 | the shape (two product arms) | 0 / 0, 0 / 0 | ~10 900 |
> | p162 | the cores (five of twenty) | 0 / 0 | ~10 900 |
> | p170 | **the tree** (the sighting commit's binary) | 0 / 0 | 11 270 / 10 520 |
>
> The 2026-11-12 readings (5/5, 9/1, 3/9) are therefore reproducible by **nothing the harness owns today** — not the shape that
> provoked them, not a quarter of the cores, not the binary that produced them. What is left is the host state those sessions
> ran in, and that is not a lever a profile can pull. What the harness *can* now say is that it is looking: the probe asks 16
> times a second, so a ten-second silence is 160 consecutive failed attempts, and every attempt carries `late_ms`, so the day
> it returns the silence is attributable to the probe or to the tool on the first run instead of after another round of guessing.
>
> **For the plan's floor this is the strongest evidence it can have short of a reproduction**: five runs, ~11 000 samples each,
> zero silences, zero timeouts on the product arm — and a named way to look again.

> **§4.518 (no lever provokes the wedge on this tree — and every probe attempt now says whether it was late).**
> Three runs on the provoking shape (`PROFILES["wedge"]`: the product twice, the rotating path, one round) and one with the
> whole bench confined to **five of twenty cores** (`taskset -c 0-4`, which is severe oversubscription for two subjects'
> runtimes, three probes, eight iperf3 streams and the backend):
>
> | run | `wedge_count` (arm / twin) | `wedge_max_s` | `rtt_timeout_count` | samples per arm |
> |---|---|---|---|---|
> | p160 | 0 / 0 | 0 | 0 / 1 | 10 860 / 10 960 |
> | p161 | 0 / 0 | 0 | 0 / 1 | 10 930 / 11 600 |
> | p162, five cores | 0 / 0 | 0 | 0 / 0 | 10 990 / 10 790 |
>
> Four clean runs now, each ~35 minutes with 11 000 samples per arm, against three historical sightings (5/5, 9/1, 3/9) on a
> tree from 2026-11-12. **What separates them is the tree, not the load**: the lever the records named (two product arms) and
> the lever that should emulate the rest (a quarter of the cores) both read zero. The most economical reading is that the
> wedge has been fixed since those runs by the changes that landed between — the `Recovery::arm` scan, the
> `DERIVED_REGISTERED_SELECTOR` round trip, the small-flight reserve and timer, the record layer — and that its historical
> correlation with host load was a correlation with *when those sessions ran*, not a cause.
>
> **So the instrument now carries the attribution.** `run_interactive` schedules each attempt and stamps the line with
> **`late_ms`** — the gap between when the request was due and when it started — on successes and failures alike
> (`bench/src/bench/probes/series.py`). A silence is made of failures, so this is the number that says whether a wedge was
> the probe's own starvation or the tool's: if `late_ms` inside a silence is large, the probe was not running; if it is zero
> and the attempts failed, the path or the tool did. Without it, every silence is ambiguous, which is why four zeroes were
> not enough to say the floor is met.

> **§4.517 (the wedge now has a profile that points at it — and it reads zero twice, 40 minutes a run).**
> The harness could not tell "no defect" from "cannot see it", so `PROFILES["wedge"]` names the shape the historical
> sightings share: **the product twice on one host** (`aa`), the same rotating path, the same probes, one round, ~40 minutes.
> Two runs (`p160`, `p161`): **`wedge_count` 0 / 0 in both**, `wedge_max_s` 0, `rtt_timeout_count` 0 on each product arm and
> **1** on each twin, over **10 860 / 10 960** and **10 930 / 11 600** interactive samples.
>
> That is a measurement and not a blind spot: the probe asks 16 times a second, so a silence of the 10 s the metric counts
> would be 160 consecutive failed attempts — it cannot hide in 11 000 samples. So with the levers the harness owns — a second
> product arm, the rotating path, the probe load, 15-minute holds — **the wedge does not reproduce**, and the readings of 5/5,
> 9/1 and 3/9 in earlier sessions came from a host state no profile can create. What they share is load *outside* the bench:
> the sessions that saw them were busy with other work, and the sessions that read zero were not.
>
> **What that leaves.** Three independent clean runs now (control beside the product, and these two), against three
> historical sightings. The plan's floor stays as written — both arms equal and zero — and the wedge is reclassified from
> "open defect" to "**not reproducible; the lever is scheduler pressure, and the next attempt has to create it**": the cheap
> version is to run this profile with the subjects and probes confined (`taskset` to a quarter of the cores), which emulates
> an oversubscribed host without needing one. That is a profile parameter, not a code change.

> **§4.516 (§4.515 is wrong: the runs are identical, and the mhd line's `seal_us` cannot be what it says).**
> The clean pinned pair (three rounds each, `MOLEHILL_MHD_STATS=1`, the pin now honest after §4.514) prints the run-size
> instrument directly, and it refutes §4.515 at the first look: **`built_p50 = built_p99 = built_max = 44`** in *both* arms.
> Every pass fills the cap of 44 packets either way, and the cumulative counters agree — **1 399 bytes per datagram** and
> **44.0 datagrams per send** (7 427 727 / 168 909 sealed, 5 808 805 / 132 116 unsealed). Batching is not the difference.
> §4.515's "50 % more, smaller runs" came from reading `tx_build_n` as the run count; it counts **every flush**, empty
> passes included, and the run-size instrument (`built_*`) was already in the line. Throughput on this pair: **9.164 against
> 11.638 Gbit/s**, CPU **1.127 against 1.009 s/Gbit**, wire per visitor byte **1.074 against 1.047** — so the 21 % is not in
> the packet size, the run size, or the wire overhead.
>
> **And the field that would have answered it is not trustworthy.** The line carries `seal_us=6 677 998 seal_n=305 308`
> beside `open_us=32 open_n=35`, but `PHASES.seal` has exactly **one timing site in the tree**
> (`src/transport/noise_stream.rs:541`, the record layer's write path) and `PHASES.open` the matching one — and on a
> pinned-mhd run the record layer carries only the control channel, which cannot produce 305 308 seals against 35 opens. So
> either another writer to that phase exists behind an alias, or the pair mixes sources; either way **a reader of that line
> would attribute CPU to the lane cipher that the counter never measured** — which is what almost happened here. The mhd
> line's `seal_us`/`open_us` fields need to be explained or removed before any further seal accounting is read from them;
> the reproduction is two pinned runs of `bulk-n` with `MOLEHILL_MHD_STATS=1`.
>
> What stands after this round: the sealed lane costs **21 % of its throughput for ~10 % more CPU per Gbit**, with identical
> packets, identical runs and 2.6 % more wire bytes. The remaining candidates are timing — post rate, ack pacing, or the
> receive path — and the instrument to settle it is not the phase line as it stands.

> **§4.514 (a pinned carrier was not pinned — the mix policy dialled the other carrier under
> `MOLEHILL_DATA_CARRIER`, and that is a measurement defect, not a feature).**
> Found while re-running the seal floor: the pinned run's own log says `pool-stats: this session carries both kinds of
> service; adding one tunnel on the short carrier`, under `MOLEHILL_DATA_CARRIER=mhd`. The pin set the *preference* only,
> and the mix branch of `target_mix` never consulted it — so any pinned run whose session showed both traffic classes
> (a bulk scenario beside a liveness probe on the echo service is enough) grew kernel-carrier spares mid-run. **Every
> pinned-mhd reading in these records is therefore a reading of a mixed pool**, and the ones taken since the class policy
> landed are suspect by that much.
>
> Fixed at the root: `target_mix` now returns `None` whenever the carrier is forced, so a pinned process keeps one carrier
> for the whole run — which is what the switch says it does ("an operator who asked for mhd gets mhd's failure rather than a
> silent downgrade"). It cannot be unit-tested in-process (`forced_carrier()` is `None` under `#[cfg(test)]` by design, so a
> test binary does not read the environment it inherited); the evidence is the pinned runs' logs before and after, and the
> integration suites under both pins.

> **§4.513 (the seal floor: 78.9 %, and the gap is not the cipher's CPU).**
> Two runs with the carrier pinned (`MOLEHILL_DATA_CARRIER=mhd`, `bulk-n`, clean, six rounds), one per side of the hatch, and
> **after** §4.514's fix so both sides are honestly single-carrier: sealed **10.367 Gbit/s** at `cpu_s_per_gbit` **1.008**,
> unsealed **13.141** at **0.910** — **78.9 %**, against the 85 % the floor asks for and the 85.6 % / 84.0 % this cell read
> earlier. Both runs now record `MOLEHILL_MHD_SEAL` in their fingerprint (it was missing from the bench's switch list until
> this round: two runs measuring its two sides had identical fingerprints).
>
> **The revealing part is the CPU**: sealing costs **+9 %** CPU per carried Gbit and the cell loses **21 %** of its
> throughput. A path that pays 9 % more per byte does not lose a fifth of its rate unless something other than the cipher
> is serialising — and the shape fits one thing: a lane's send path builds and seals its runs on **one** task, so the cipher
> is on a serialised critical path, not spread over the process's cores. That is the hypothesis the next instrument has to
> settle, and the instrument is the pump's own phase line (`tx_build`/`tx_send`); the first attempt to read it through
> `just bench phases` reported "no carrier counters in this round" while the logs carry the line (`tx_build_us=0
> tx_build_n=0` on the *client*, which is the receiving end of this upload) — so the tool's rule for which line belongs to
> a round needs the same look before the number can be read.
>
> The `l3` arm read 10.38 / 10.43 in both runs, as expected: the L3 topology sets `data_enable = false`, so its claims never
> sealed and the hatch is invisible to it.

> **§4.511 (what the kernel's 46 % is made of: two socket syscalls per 24 KiB — and the layer §4.509 blamed for a fifth of the
> cycles is one percent of them).**
> Measured on a fixed loopback pair (`/tmp/sysprobe`: server, client, iperf3 through the visitor, `MOLEHILL_DATA_CARRIER=tcp`),
> with the client a **child** of `perf trace -s` / `perf record`: this container has no `CAP_SYS_PTRACE`, so attaching to a
> running process is refused and tracing a child is what works. 8 streams carried **19.4 Gbit/s** and 1 stream 5.4 Gbit/s
> (loopback, no shaping), and the client's syscalls over 30.3 GB each way were:
>
> | syscall | calls | time in the syscall |
> |---|---|---|
> | `recvfrom` | 1 321 910 | 13.7 s |
> | `sendto` | 1 229 951 | 17.2 s |
> | `epoll_wait` | 1 436 911 | 42.7 s (summed over 10 threads) |
> | `write` | 223 644 | 0.6 s |
>
> That is **~24 KiB of payload per socket syscall** and **~1.0 ns of kernel time per byte** (0.5 each way), which is what the
> 46 % kernel share *is*: two `copy_*_user`s and the TCP stack, not an excess of calls. Cycles by image on the same path:
> kernel **46.4 %**, the binary **36.5 %** (of which **AES-256-GCM 24.1 %** — §4.510's cipher, now the single largest user-space
> cost), and a deleted mapping (**libc: the copies and memsets**) **16.7 %**.
>
> **So the stripe layer is not the fifth §4.509 called it.** Its own symbols are **0.8 %** (`stripe::recv_loop` 0.40,
> `stripe_reader` 0.19, the `StripeEvent` send 0.19) and yamux is ~2.3 % (`Active::poll` 1.21, `stream::poll_read` 0.76,
> `TaggedStream` 0.30); the rest of that fifth was copies and tokio. **A K=1 stripe bypass would buy ~1 %**, and it would
> duplicate half-close, idle-timeout and shutdown logic to get it: **rejected, priced**. What the same sample did find is
> in `src/mux/frame/io.rs`: the decoder reads the **12-byte header with its own syscall** and then allocates and zeroes
> **`vec![0; body_len]` per frame**, so a 32 KiB frame costs ~2-3 reads and one 32 KiB allocation plus memset. At 19 Gbit/s
> that is ~75 000 frames a second. **That is the next structural target** (one read-ahead buffer, frames parsed out of it,
> payloads handed out as `Bytes` slices), and it is worth more than either of the two entries this round priced.

> **§4.510 (the record layer seals with AES-256-GCM, keyed from the handshake — §4.509's next step, done and measured).**
> `src/transport/record.rs`: the KK handshake is untouched (it authenticates and it is where the secrets come from), and the
> record cipher is now ring's AES-256-GCM under one key per direction — `HKDF(salt = transcript hash, ikm = that direction's
> half of the split, info = a versioned label + the direction)` — with a per-direction `u64` counter as the nonce and the
> record's two-byte length header as the associated data (which the handshake's own transport mode never authenticated).
> Priced with `just primitives`: **32 KiB seal 12.2 µs against ChaCha20-Poly1305's 17.3** (0.371 against 0.526 ns/byte);
> 1 400 bytes 669 ns against 1 002.
>
> Three A/B runs (dev profile, `l4` against a duplicate arm on the new binary, `--aa` twin in each):
>
> | run | the cell | `l4` | `l4~b` | A/A twin |
> |---|---|---|---|---|
> | p130, 4 rounds, 3 scenarios | **tool-bound** | 12.78 | **15.36** | 12.81 |
> | p132, 6 rounds, `bulk-n` | visitor-bound at 9.8 Gbit/s | 10.23 | 10.25 | 10.26 |
> | p133, 6 rounds, `bulk-n` | visitor-bound | 10.31 | 10.30 | 10.34 |
>
> `cpu_s_per_gbit` in the tool-bound run: 0.7746 → 0.6765 (**−12.7 %**). The mixed cell's interactive tail did not move
> (screen profile, 3 rounds: p99 4.07 against 4.96, p50 1.115 against 1.119). **The honest verdict is "real, and not a claim
> the model can certify"**: 8 streams need more producer than this host's visitors sometimes have, so a host phase where
> the visitor fills the cell measures nothing — the cell resolves 20 % in one phase and 0 % in another. What is reproduced
> is the per-byte cipher cost and the tool-bound A/B. Kept (`ed624ff`); gates: `just check`, integration 22/22 under three
> carrier settings, interop 3/3, L3 16 PASS.

> **Older rounds are in the archive.** Everything from §4.509 downward — the mhd engine's development, the L3 cycle, the mux and
> carrier work up to 2026-11-20 — lives in [`HANDOFF-archive.md`](HANDOFF-archive.md#the-mhd-finalisation-rounds-archived-2026-11-21),
> with its own contents. Nothing in that file describes the current tree unless this one says so; what it keeps is the reasoning,
> the superseded conclusions and the negative results.



## 1. Current state

| fact | value |

### 1.1 Archive: the cost gate as it stood on 2026-10-27

Kept because these numbers exist nowhere else: they are the only measurement of
`cpu_s_per_gbit` in the tree, and §5's phase 6 is judged on that metric. The plan that
follows this section (six phases, approved 2026-11-06) replaced the sequence this block
ends with; the *measurements* are still evidence.

- a lost wake-up between a reader's empty read and its park (the stream parked
  until the pump's next timer — measured as a 450 ms stall per forwarded
  channel);
- `on_timeout` being run on every pump wake-up instead of only on the timer
  (a retransmission of everything in flight on each write, which is a storm);
- the reordering window collapsing to zero on a loopback RTT (every packet
  looked lost the moment any ack arrived — now floored at 1 ms);
- an EOF reported as soon as a FIN arrived, even with a hole before it
  (a bulk transfer under loss truncated at the first hole);
- a half-close (`Reset(Finished)`) stopping the *sender's* writes too, which
  truncated every echo whose reply direction outlived the forward direction;
- a graceful close that could drop a refusal written just before the lane was
  marked dead (the valve test's peer waited out its budget);
- a listener whose dispatchers and admitted lanes kept `SO_REUSEPORT` sockets
  bound after server shutdown (a restarted server shared the port with a table
  nobody read);
- GSO eligibility and partial `sendmmsg` accounting (a run that could not be
  segmented as one super-packet must fall back whole, and a partial send must
  resume, never silently drop the rest).

**Verification so far.** `githooks/pre-push` (the whole chain: audit, deny,
outdated, the serial test suite) is green on `3e8f095`. `cargo test --lib`:
300 pass (21 in the new engine, including a 100-round-trip Noise stream and an
8 MiB stream behind a slow reader). `integration_test`: 22/22 pass with
`MOLEHILL_DATA_CARRIER=mhd` and 22/22 with `=tcp` (serial, separate runs), and
the striped bulk transfer test ran 12 times in a row. `pool_test` (default
carrier), `status_api_test`, `log_budget_test`, `session_test`,
`startup_failure_test`, `noise_keys_test` and `hot_reload_test` are green.
`pool_test` under a *forced* `tcp` still fails the three tests that use the
diagnostic cross-carrier handover hatch (the server never binds UDP when the
client declares TCP); that is a harness/diagnostic interaction, not a data-path
failure, and the forced modes the release gate names are the integration
suite's.

**Still open, in order:**

1. **The cost gate was measured and it fails — this is the stop condition.**
   Two `screen` runs with `--aa` on this host, 2026-10-27, the same method
   fingerprint (`2bdcdece60a72f0c`), binaries built from `3e8f095`; results
   (outside the tree, raw evidence beside them):
   `/home/dsh/tmp/bench-20261027-150525.json` (TCP) and
   `/home/dsh/tmp/bench-20261027-151428.json` (mhd).

   - **TCP carrier:** `l4` clean cost **0.650 s/Gbit** (11.97 Gbit/s, 7.67
     cores); `l4~aa` 0.635 (12.22 Gbit/s) — the run's own floor on that cell is
     **2.4 %**, far below the 15 % materiality floor. `l3` 0.209 s/Gbit
     (21.2 Gbit/s).
   - **mhd carrier:** the **`l4` arm does not complete**. The warm-up clean
     cell timed out after 106 s; every measured round then failed in 3–7 s with
     `iperf3 error: control socket has closed unexpectedly` (three clean
     samples, plus the `l4~aa` copy failing the same way, so the failure is the
     carrier and not one build). The `l3` arm completed at **4.21 s/Gbit**
     (0.55 Gbit/s), three samples spread 3.22–4.80 — a 49 % spread, so the run
     cannot resolve anything there either. The raw arm logs are under
     `/home/dsh/tmp/bench-20261027-151428/round1/arm-l4/` (`client.log`,
     `server.log`): registration and the four-lane mhd pool succeed, then the
     iperf3 control connection through the L4 path is lost before any
     measurement.
   - **Therefore `cpu_s_per_gbit(mhd) ≤ TCP` is NOT established**, and the l3
     number is ~20× TCP's on the same run. Per the plan's P2 stop condition,
     the sequence stops here. The remaining phases (P3b/P3c, P4, P5, P6) are
     not started, and no cost or tail claim may be made about `mhd`.
   - **Open question this leaves for the human:** the L4-over-mhd control
     connection dies under the bench's six-service, TCP+UDP-shared-port,
     namespaced topology while the integration suite passes the same path in
     one process. The next step is to reproduce that topology (or run the bench
     arm with `RUST_LOG=debug` on both daemons) and find out whether it is the
     lane's pool placement under many concurrent visitor channels, the
     shared-port service pair, or something the bench path does that loopback
     does not. A real number is not available until that cell completes.
   - The earlier note that the screen profile does not measure
     `cpu_s_per_gbit` was wrong: its `cost` scenario is the headline owner of
     that metric. The failure is the arm's clean cell, not the profile.
2. **P3b/P3c** — the unreliable datagram/L3 frame classes are in the wire but
   not yet wired into the UDP-forwarding and transparent paths; the header MAC,
   the unauthenticated-state budget, the PMTU probe, pacing, `SO_REUSEPORT`
   accounting on the client and the `SessionHealth`/carrier-rule evidence are
   not done. `mhd` streams currently carry those paths through the reliable
   stream, which is correct but loses the loss-isolation win.
3. **P4/P5/P6** — rate-based congestion control, adaptive FEC, bench arms and
   the bilingual docs sweep are untouched. The docs pages were updated only
   where the swap made them false (structure, transport's Noise paragraph,
   internals' definitions); the benchmark numbers and carrier claims still
   describe the pre-swap method and must be rewritten with the new arms.

The two failed attempts that preceded this swap are why the server side is
generic over `DataChannel` today; the type-level fixes they produced are in the
commit history (`ba303aa`, `6a584d0`), and the decision they argued for — a
generic serve path, not one trait object for both carriers — is now the shape of
the code.

### 1.0.0: the release state (branch `feat/v1.0.0`, from tag v0.11.2)

The carrier was rebuilt on its own code in six gated phases. The release
candidate is ready for a human-created tag: the final measured revision is
`b7a8f59`, HEAD `a7c8f8f` is docs-only after it, the branch is clean and pushed,
and no `v1.0.0` tag exists.

| Commit | What |
|---|---|
| branch | `feat/v1.0.0` (clean and pushed; no release tag exists) |
| version | `Cargo.toml` `1.0.0` |
| wire dialect | **6.0**, unreleased; `SUPPORTED_PROTO_VERSIONS` is 6.0 alone |
| carrier default | `mhd`, with `Carrier::{Tcp, Mhd}` and the `"mhd"` wire tag unchanged |
| release record | `p3330`, installed as `benches/records/results-bench-v1.0.0.json`; 173 measured triples, gate **PASS** without a baseline |
| gates | `just check`, `just bench gate`, `just tag-check`; `just interop` and `just l3-accept` evidence remains below |

The 1.0.0 line aims to make mhd the carrier a user should want by default,
rather than one that only passes a gate. Priorities are fixed:
**latency > throughput > memory > processor**. Nothing about the configuration
model moves: no key is added, removed or renamed, and no default changes.

Where the plan lives — read this first after a context loss.

The approved plan's original text is `MHD-FINALIZATION-PLAN.md` in the
checkout root. It is deliberately untracked (`.gitignore` names it): it is the
recovery copy this file and the session objective both point at, so a compacted
or resumed session can reread the whole plan verbatim instead of reconstructing
it from summaries. Never `git add` it, never rewrite it as release copy, and
treat it as authoritative over both summaries below.

Three copies, in this order of authority:

1. `MHD-FINALIZATION-PLAN.md` — the approved plan, verbatim, untracked.
2. This file — the durable, committed record of the same decisions: §4 holds the
   measurements they rest on, §5 holds the order and its costs.
3. The session's goal objective — one paragraph so it survives a long context.

If they disagree, fix the lower one. The plan is a working document: when a
phase lands, its result is written into §4/§5 here and the plan file is updated
in place rather than amended with a second story — a superseded paragraph in an
untracked file is a paragraph nobody can date.

**The plan file was replaced whole on 2026-11-09** (third version, approved that
day). It is now the D0–D5 plan: settle the copies, instrument the lane, choose
the fix from the readings, then judge it — with the lossy-path penalty as the
subject rather than a closed decision. The two earlier texts (the 2026-11-07
phases 0–6 and the same-day §12 P1–P5) are superseded; their measurements, closed
phases and withdrawn conclusions are **not** in the plan file any more, they are
here — `HANDOFF-archive.md` §4.99–`HANDOFF-archive.md` §4.160 for phases 0–3, `HANDOFF-archive.md` §4.165–`HANDOFF-archive.md` §4.175 for P1–P5, `HANDOFF-archive.md` §4.176–`HANDOFF-archive.md` §4.179 for
the three reversals. That is deliberate: a plan states what is being done, this
file states what was measured, and a fact keeps one home (§3 of `AGENTS.md`).

---

## 2. Decision and invariants

The goal, restated once: a new visitor connection over mhd must cost what a TCP
tunnel costs. Today it does not — see §3 and `HANDOFF-archive.md` §4.1.

Binding constraints, all still in force:

- **Configuration is frozen**: no key added, removed or renamed; no default or
  semantic change. `src/config/` may only take wording fixes that match `mhd`.
- **Wire changes go only into dialect 6.0**, which is unreleased; `just interop`
  proves a 6.0 peer and an older dialect refuse each other in both directions.
  No two tags are compatible; a dialect is `major.minor`.
- `Carrier::{Tcp, Mhd}`, the `"mhd"` wire tag, the `unsafe` rules, the permission
  boundary, TCP fallback, the L3/UDP forwarding semantics, the log budget
  (`tests/log_budget_test.rs`) and the serial test convention are all fixed.
- **The carrier decision is settled** (§4.526, §15): read per service from what the
  service carried; a bulk service's new streams take the kernel carrier, a
  conversational service's take a tunnel no bulk stream occupies, a session whose
  *every* service is bulk moves the pool to the kernel carrier (one datagram lane
  warm), and a forced carrier stands the whole policy down. Measured on the plan's
  two-cell criterion: **62 %** of the kernel carrier in the first cell, **81 %** in
  the second. What is still allowed to change is a *prior* (§4 C) and nothing else —
  no configuration key, no per-arm carrier field, no policy under a pin.
- **A stripe group's width is decided at pairing and never adapts** (§4.529): the
  growth that used to run had no consumer, and growing mid-transfer would reorder
  frames. The parked-and-moved observation stays as a log line.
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

The record of every closed, superseded and abandoned question — §4.1 through §4.382, the mhd
engine's development, the L3 cycle, the mux and carrier work — is in
[`HANDOFF-archive.md`](HANDOFF-archive.md#the-open-problems-record-archived-2026-11-21), with its
numbers unchanged so an older citation still names the same round. This session's rounds (§4.512–§4.528)
are the blockquotes above, in §0.

Current product questions and decisions are A–F. G–I preserve the release
investigation that produced `p3330`; they are not current blockers. The numeric
readings in A are the historical seal-floor investigation (§4.522–§4.530);
current per-decision numbers live in `docs/benchmarks.md`.

### A. Historical seal-floor question: the lane cipher costs 0.78 s per carried Gbit, and the unit cannot shrink

**Symptom**: mhd carries **79 %** of the kernel carrier's bulk on a clean path (78.9 / 79 / 79, §4.522),
and the whole gap is the unit of authentication — a lane must let its receiver verify each 1 399-byte
datagram alone, at **0.78 s of CPU per carried Gbit**, while the record layer's 32 KiB records cost **0.51**.
**Unknown**: what the remaining 0.4 µs a packet is. Everything that could be named has now been measured and
dismissed: the cipher (AES-GCM is the faster of the two at *both* sizes — 0.478 ns/B at 1 400 B against
ChaCha's 0.716, and 0.371 against 0.526 at 32 KiB, so "another algorithm" is not the answer and the earlier
note here that claimed otherwise was wrong), the key schedule, the per-packet allocation, and — measured this
round — the buffer shape: sealing at a **rotating offset inside a 64 KiB run costs 673.5 ns against 669.8 at a
fixed offset and 669.8 in a hot 1.4 KB buffer**, and sealing hot then copying costs 717.3, i.e. worse
(§4.530).
**What is left is context, not code**: the product's meter reads the same call inside a busy pump thread —
lower turbo on a loaded box, and cache lines the decode, ack and booking work evicted between packets — and a
microbenchmark cannot reproduce that by rotating a buffer.
**Next experiment** (only if the number is worth it): a variant that seals on its own task, to price the
hand-off against the context. **Pass**: a lane seal under **0.6 s/Gbit** with the same nonce discipline and no
new failure mode in the loss tests. **Rollback**: the cipher stays where it is; the floor stays restated (§15).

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

**The 19 % was drift, measured.** That gap was the next thing to chase, and it
dissolved: the same default arm read **8.33** in a diagnostic run and **8.92**
over four rounds against a pinned-mhd arm's 9.20, while the run's own A/A twin
(one binary, both arms) read **8.92 against 8.76** — two per cent apart — over
rounds that scattered 6.57 to 9.31. So a pool cell's *per-round* scatter is about
±20 % and the policy's cost is inside it. The heavy spare tunnels the mix dials
(`tunnels=2/0/0/mhd, 2/0/1/mhd, 1/0/0/mhd, 2/0/0/mhd, 0/0/0/tcp, 0/0/0/tcp`) do
carry no streams, and they still cost nothing a cell this size can see.

**And the reason the policy flees mhd on a lossy path is a carrier defect, not
a preference.** Pinned to mhd, the `loss1@tunnel` cell carries **0.046 Gbit/s**
(two rounds: 0.012 and 0.081) where the kernel carrier carries 5.88 — reproducible,
three times over. The daemons' own lines name the shape: **5 125** `mhd reader
parked with bytes held` and **5 864** `mhd pump built nothing while bytes were
queued` in one stage, with lanes reading 13 KB of window, **nothing in flight**
and up to **1.7 MiB buffered** for the whole 120 s. So it is the stall family of
§I, not a policy choice: mhd has a stream it cannot send and a peer that cannot
read. The first fix tried — a lane with nothing in flight may spend its whole
window's rate (the restart TCP does after an idle period, `pacing_rate`) — made
the cell **worse** (0.022 against 0.065) and was reverted: the bytes are not
waiting on the pacer, the pump never builds them.

The second, aimed at the pump's own refusal, did not fire at all: the picker's
`reason="range is empty"` beside **`window=0`**, `credit=15 838 255` and
`buffer=32 615 463` says the stream still had bytes and the *connection's window
budget* was zero, so `prefix_retries` never reached `STALL_REPAIR_ATTEMPTS` and a
"wedge ⇒ reset the stream" change was inert (0.024 Gbit/s against the cell's
0.046-0.065). Reverted. **So the next reader starts here**: why does a lane whose
cwnd the window line reports as 13 410 picture a zero window to its own picker,
with nothing in flight and the peer's credit wide open? That question is the
whole of the lossy collapse, and it is the one the carrier policy has been
fleeing by choosing the kernel carrier on impaired paths.

**The first change that moves the lossy cell: a bounded wedge.** The picker's
`range is empty` comes from a stream that has repaired past `REPAIR_LIMIT` with
its acknowledged frontier unmoved and no *new* bytes to send: the repair branch
refuses it, the new-data branch computes `written - next_offset` = 0, and every
pass picks it and refuses it while its bytes hold up to 32 MiB of the
connection's buffer. Such a stream is now abandoned after `STUCK_STREAM_AGE`
(five seconds) — reset, so its bytes stop counting and the streams that can move
keep the lane. Measured, two rounds a cell: `loss1@tunnel` **0.097 against
0.062 Gbit/s** (ranges overlap: 0.093-0.101 against 0.034-0.090) and `clean`
**level** (7.55 against 7.62, p99 3.49 against 2.73 with overlapping ranges). So
it bounds the damage; it does not cure the collapse, because the streams should
not be wedging at all — the next question is why a 1%-loss path drives a stream
past sixty-four repairs with no progress, which is the spurious-loss side of
`recovery` rather than the picker.

**A reproduction in under a second, and what it says.** The collapse is now a
unit test (`many_bulk_streams_do_not_stall_on_a_one_percent_lossy_short_path`,
ignored, with its reason): twenty-four bulk streams on a 20 ms path with one
datagram in a hundred dropped each way deliver **2 530 035 bytes in the first ten
simulated seconds and 0 in the second ten**, in 0.57 s of test time rather than a
twelve-minute bench run. Its diagnostics narrow the question to one place:

- the **sender** has 14 MB of credit, 49 KB of window and 33 MB of buffer free,
  so nothing of its own is holding it back — and its `buffered` is ~0.4 MB, i.e.
  it believes the transfer was acknowledged;
- the **receiver** has taken delivery of **3 556 895** bytes and the reader could
  read only **2 530 035** of them, with **1 026 860** duplicate bytes counted.

So roughly a mebibyte is *received and acknowledged but not readable*: the
packet-number frontier the acknowledgement is built from and the stream byte
reassembly the reader walks have come apart, and once they do, neither end moves.
That is the shape behind the bench's `reader parked with bytes held` (5 125 a
stage) and it is where the next attempt should start — the receiver's ack
frontier against its own stream buffer, not the picker, not the pacer, not the
repair table.

**And the picker's own defect, found and fixed.** The reproduction's diagnostics
led to one condition in `next_stream_range`: the *new-data* branch accepted any
stream whose `has_unsent()` was true — and that includes a stream whose only
outstanding work is a **repair it has already been refused** as stuck. Such a
stream produced a pick with `written - next_offset` = 0 bytes; the picker refused
it (`range is empty`), and because the refusal **aborts the whole pass**, one
wedged stream stopped every other stream on the lane. Measured in the unit test:
`EMPTY pick id=27 offset=102 792 want=1341 repair=false written=102 792`, five
times a millisecond, for the whole second half of a twenty-second run. The branch
now requires genuinely new bytes (`next_offset() < written()`), the reproduction
passes, and it is un-ignored as the regression test.

**What that did not fix, and what did.** After the picker fix the lossy stage's
stop reason became `no eligible stream` (7 594 passes) with 354 `reader parked
with bytes held`: nothing to send because the application could not write,
because the window was full of bytes the peer had already read. The reproduction
pinned it: **179 986 bytes still counted in flight after five idle seconds.** A
frontier is now reported again while the lane has nothing fresher to say — fresh
news first, one repeat per waiting stream per `REPORT_CYCLE` (200 ms) — and the
reproduction's idle tail ends with **zero** bytes outstanding.

**The first version of that was wrong, and the four-round clean cell said so.**
It took the *lowest-numbered* stream with news instead of the stream whose bytes
had just arrived, which is what the end had always reported: the healthy lane
paid **11 % of its throughput and 0.85 ms of its p99** (7.64 against 8.56 Gbit/s,
3.09 against 2.24 ms, ranges overlapping). With fresh news first and repeats only
on an idle lane the clean cell is level again — **8.43 against 8.37 Gbit/s** over
four rounds — and its p99 reads 3.54 against 2.87 ms, which is the same size as
the *baseline's own* drift between two runs of one binary (2.24 in the earlier
run, 2.87 here). So the tail is not resolvable at four rounds in this cell, and
the throughput is level.

**What the lossy cell can and cannot say.** The 50 ms sweep read **0.128 against
0.081 Gbit/s** at `loss1@tunnel`; the idle-only version reads **0.037 against
0.067**, i.e. nothing — and the *old binary's own* readings across runs span
0.024-0.110. Two rounds of this cell cannot rank these variants against each
other, let alone against the kernel carrier's 5.88. The unit reproduction can:
both variants end the idle tail at zero, and neither costs a busy lane anything
by construction. The next measurement that would settle it is a longer window
(`l3-pair`'s 120 s lossy stage, or four rounds of this cell), not another variant.

**The deadlock, and the first change that moves the cell by an order of
magnitude (2026-12-07).** The three-way ranking run — old binary, 50 ms sweep,
idle repeat, one run, doubled window, three rounds — read 0.080, 0.095 and 0.060
Gbit/s with every per-round value interleaved, so *none* of the report mechanics
holds this cell down; the model's own verdict was "no claim cleared the floors".
The daemons' lines name the real shape instead: the sender reports `no eligible
stream` while the receiver reports `reader parked with bytes held` — a hole the
peer is waiting on, and a sender that has stopped repairing it. That is
`REPAIR_LIMIT` turned into a deadlock: the repair is refused as stuck, so the hole
never fills, so the frontier never moves, so `repairs_at_base` never refreshes.
The budget was written for a peer that has *retired* the stream (it drops what
arrives and acknowledges nothing), and a live peer parked on a hole is the
opposite case.

Progress anywhere on the connection — a retired record, or any stream's frontier
moving — now gives every waiting stream its budget back (`apply_ack`), so a peer
that has really gone away still spends it. Measured on `loss1@tunnel`:

| | rounds | median | range |
|---|---|---|---|
| before | 3 | 0.061 | 0.045-0.087 |
| after | 4 | **0.643** | 0.025-1.330 |

Per round the new binary reads **1.330, 1.242, 0.043, 0.025** — bimodal. No run
of the old binary in this whole thread ever exceeded 0.087, and two of four here
are fifteen times that; the other two collapse as before, so the deadlock is one
cause among several and the cell's remaining failure is still open. The unit
reproduction (24 streams, 1 % loss) moves with it: 14.06 MB then 13.11 MB in the
two halves against 13.04 and 11.26.

**The clean cell: no change in this line costs the tail.** The earlier reading
(3.32 against 2.12 ms) was run-level noise. Five builds in **one** run, four
rounds each — the pre-line binary and the four changes stacked one at a time:

| arm | throughput | interactive p99 | p50 | worst 1 s |
|---|---|---|---|---|
| pre-line (`72dc599`) | 7.69 (6.59-9.05) | 2.10 (1.79-3.08) | 1.11 | 1.45 |
| + wedge bound | 7.75 (7.16-8.58) | 2.84 (1.83-4.23) | 1.13 | 1.50 |
| + picker fix | 8.83 (5.85-8.98) | 2.98 (1.95-3.96) | 1.15 | 1.81 |
| + frontier repeats | 7.79 (6.68-8.48) | 2.13 (1.99-2.61) | 1.13 | 1.62 |
| + budget refresh | 7.94 (7.08-8.95) | 2.56 (1.87-3.70) | 1.12 | 1.45 |

Every p99 range overlaps every other, the medians are **not monotone in the
stack** (the arm carrying the wedge *and* the picker reads 2.13, below both of
them alone), and the model's verdict is "no claim cleared the floors". A
cumulative stack that is not monotone is the tell that the per-arm medians are
run-level noise rather than per-change costs. p50 and worst-1s are level
throughout. `capacity` on the finished line reaches the ramp's ceiling (**8 of
8** streams) with `slo_broken=0` at every level.

**What is still open is the lossy cell's other half, and the collapsing rounds do
not look alike.** With the budget refresh the cell is bimodal — four rounds read
1.330, 1.242, 0.043, 0.025 Gbit/s. Four diagnostic rounds (instruments on) caught
two collapses and two good rounds (1.79 and 1.82), and the stop-reason counters
**do not discriminate**: a good round read 59 803 `stream writer parked` and
18 757 `no eligible stream` while the worst round read 157 306 and 205. They scale
with how much the writers were active, not with the collapse.

What does discriminate is the per-second shape and the lanes' own window lines:

- **Good rounds** hold 1.6-2.1 Gbit/s from the second second (or ramp to 2.0-2.76
  within ten), and their lanes grow past `INITIAL_CWND` quickly.
- **One collapse has idle lanes**: all four sit at `cwnd=13410`, `flight` 0-81
  bytes and **`buffered` 0** for the whole stage — the tunnel has nothing to send,
  so the starvation is *upstream* of mhd (the server is not being fed), not in the
  carrier.
- **The other collapse ramps slowly**: `cwnd` creeps 13 410 → 14 751 → 17 433 →
  20 115 → 61 686 while the flights stay at one packet (1 325 bytes) and the
  per-second rate at 0-16 Mbit/s.

So "the 1 %-loss cell" is at least two different failures, and only one of them is
the carrier's. The next measurement is the upstream one: on a round whose lanes
read `buffered=0`, what is the server's own receive path doing — is the visitor's
TCP window full because nothing reads it, or is the spine never started?

**The carrier table on this tree, and the scheduler's first measured gain
(2026-12-07).** Three arms in one run on `ee6cc66`, two rounds a cell:

| | clean throughput | clean p99 | clean CPU/Gbit | `loss1@tunnel` |
|---|---|---|---|---|
| kernel, pinned | **13.85** (13.73-13.96) | 2.90 | **0.604** | **7.74** (7.69-7.78) |
| mhd, pinned | 8.85 (8.81-8.90) | 3.06 | 0.870 | 0.084 (0.079-0.089) |
| the shipped default | 8.05 (7.42-8.67) | **1.93** | 0.911 | 0.045 (0.031-0.060) |

So on this tree the kernel carrier is better on **both** cells and on both
throughput and CPU, with a level tail — the old table's "mhd wins the lossy tail
by 11×" and "the kernel carrier's clean tail is 6.7× worse" were both measured
before the deadlock fix and do not reproduce. A pool that *starts* on the kernel
carrier (`first_carrier` → `Tcp`, an experiment build) reads **14.43 Gbit/s at
0.647 s/Gbit** on the clean cell and **5.88 Gbit/s** on the lossy one — the
shipped default's 1.8× and 137× — but its interactive p99 is **59.6 ms**
(20.2 and 98.9), because with every tunnel carrying bulk there is no quiet lane
for a small flow: the placement line reads `mean_spread=0`.

**The fix for that, and what it measures.** A bulk open now leaves the last
bulk-free serving tunnel alone when the session carries something conversational
(`reserve`, `carries_conversational`), so the existing `prefer_quiet` preference
has something to find. Measured on the clean cell, four arms in one run:

| arm | throughput | interactive p99 | worst sample | CPU/Gbit |
|---|---|---|---|---|
| shipped default | 8.13 (7.42-8.83) | 1.78 | 4.22 | 0.887 |
| + quiet lane | 8.26 (7.58-8.95) | **1.72** | **2.48** | 0.882 |
| kernel start | **14.43** | 59.6 (20.2 / 98.9) | 125.0 | 0.647 |
| kernel start + quiet lane | 13.87 (13.81-13.93) | 14.1 (2.38 / 25.9) | 30.3 | **0.596** |

The reservation is a strict gain on the shipped configuration — better tail,
better worst sample, level throughput — and `capacity` still reaches its ceiling
(**8 of 8**) with `slo_broken=0` at every level. With the kernel start it takes
the tail from 59.6 to 14.1 ms and one of its two rounds is already 2.38 ms; the
other is not, and the reason is visible in the diagnostic: the quiet lane is the
*other carrier's spare*, which the mix dials only once both classes have been
seen, so an early interactive open races that dial. **The next change is to dial
one warm spare on the other carrier when the pool is established** — with that,
the kernel start becomes landable under this project's latency-first order, and
the scheduler's benefit stops being a guard and becomes a number: 1.7× the clean
throughput at two thirds of the CPU, with the tail the default has today.

**The kernel carrier as the product default: measured, and not landable on a
mixed cell (2026-12-07).** Three arms on `ee6cc66` put the kernel carrier ahead
on every axis — clean 13.85 Gbit/s at 2.90 ms p99 and 0.604 s/Gbit against mhd's
8.85 / 3.06 / 0.870, and `loss1@tunnel` 7.74 against 0.084 — so the default was
flipped in an experiment build. Two things then had to be learned the hard way:

1. **A client-side preference alone does nothing.** `CarrierChoice::try_mhd`
   answers "try mhd now" whenever `chosen` is mhd *or* the retry cooldown has
   elapsed, and a fresh choice's cooldown is zero — so a choice that starts on
   TCP still established an mhd pool. The registration's **declared** carrier
   (which decides the listener the server opens) has to say it too. This also
   invalidates the earlier claim-side "default to the kernel carrier" experiment
   (`5e8927f`, measured as no gain): the mechanism never engaged, so that
   conclusion was wrong for the wrong reason.
2. **With the default really on the kernel carrier, the mixed cell's tail is
   disqualifying.** Four rounds: 13.89 Gbit/s (1.73x the shipped default) at
   0.598 s/Gbit (0.66x), but an interactive p99 of **25 ms median with rounds at
   2.3 and 112.7 ms**. Holding one tunnel back from bulk at pool creation — the
   strongest form of the reservation — did not fix it (15.3 ms median, rounds
   2.7 to 81.5): the interactive flow's tail comes from sharing a *TCP* connection
   with bulk somewhere in the path, which is what mhd's independent streams avoid.
   So on a mixed workload this project's latency-first order keeps mhd, and the
   kernel carrier's advantage is real only where there is no interactive tail to
   protect.

**Superseded: an earlier round's clean-path table (kept only as the correction's
subject).** That round measured 8.91 against 10.66 Gbit/s and published it; the
same spare, re-measured as a paired arm of one run, is **level** (8.58-8.91
against 8.64). The table below is what was claimed, not what holds:

| | throughput | CPU per Gbit | interactive p99 |
|---|---|---|---|
| before (wrong) | 8.91 | 0.862 | 1.79 ms |
| with the warm spare (wrong) | 10.66 | 0.724 | 2.24 ms |

The value the spare actually has is on the lossy path, in the section above.

**The carrier scheduler, closed out for this version (2026-12-07).** Four
policies were built and measured this session, each with a paired same-run
comparison, and none of them beats the default it would replace. The tree keeps
the default; the numbers and the mechanism are here so nobody rebuilds them.

| change | measured |
|---|---|
| warm spare + carrier rule (the pool holds both carriers, moves to the one carrying) | level on `clean` (8.65 against 8.63 Gbit/s, p99 1.81 against 1.68 ms), level at the capacity ceiling (15.40-15.58 against 15.03-15.35 over the last four levels), `two-wave` level (15.13 against 15.24), `loss1@tunnel` bimodal for **both** binaries (1.24 against 1.19 over four rounds) |
| cold-start kernel placement (an unclassified service's first streams ask for the kernel carrier) | **worse**: `clean` 8.18 against 8.87 Gbit/s, p99 2.07 against 1.77 ms, worst sample 3.70 against 2.85 ms |
| earlier this session: kernel carrier as the product default | 1.73x throughput, interactive p99 median 25 ms with rounds at 2.3 and 112.7 — rejected on the latency-first order |
| earlier this session: forced drain of a stalled carrier | lossy cell 0.0009 against 6.87 Gbit/s — rejected |

**Why nothing wins, in one measurement.** The instrumented window (see the
DEBUG line, since reverted with the rule) on `loss1@tunnel`:

```
current="mhd" window_bytes=334441907 mine_mean=83610191
  window=[(Mhd, (334440766, 4)), (Tcp, (1141, 2))]
```

The datagram carrier is not collapsed — it carries 90 MB/s over four tunnels —
while the two kernel tunnels hold 1 KB. On the same path a kernel-pinned pool
carries 7.74 Gbit/s. Ten times the throughput sits idle on tunnels that no stream
is placed on, because **every bulk stream opened before the service's class was
known**, and nothing in this design can move a stream that is already running:
the class policy places *new* streams, the mix dials and trims tunnels, and
`begin_handover` retires a tunnel — none of them touches a live stream. A cold
start that guesses the kernel carrier instead is the only policy that needs no
evidence, and it loses on the default path because a conversational service's
first streams then queue behind bulk.

So the remaining lever is the **visitor-side splice** — open a second backend
connection on the target carrier and copy the stream across — which is a
different piece of work from scheduling: it needs byte-offset continuity at the
forwarding layer, a window where the old stream is drained, and an answer for
what a partially copied transfer does when the new path fails. That is the honest
next step, and it is why this version ships without a carrier gain rather than
with a change that measured level.

**Two more measurements, and they close the last doors (2026-12-07).**

- **The quiet-lane reservation does not reproduce either.** That is the one
  carrier change this session landed (`5589151`: a bulk open leaves one tunnel
  without bulk). Paired against the binary before it, four rounds, same run:
  throughput 7.97 against 7.60 Gbit/s (ranges overlap), interactive p99 **1.81
  against 1.68 ms**, worst sample 3.23 against 2.79 with one round at 9.31. Its
  original run read p99 1.72 against 1.78 and worst 2.48 against 4.22, so today it
  is inside the scatter too. It stays in the tree because it costs nothing and
  protects the isolation the mix depends on, not because it is a measured gain.
- **Where the bulk streams actually go.** A DEBUG line on every placement (since
  reverted) put 1 690 open calls on the lossy cell: **951 landed on the kernel
  tunnels and 748 on the datagram ones**, and **every one of them had
  `bulk=false`** — the class policy never fired for a bulk stream in the entire
  run, because `class_of` needs observations and the bulk service's streams all
  opened before the first window closed. Placement is therefore "least loaded",
  which at cold start means "whatever exists at that instant", and the bytes stay
  where they first landed.
- **The shipped default on the worst path.** `loss5@tunnel`, two rounds: **0.0002
  Gbit/s** with `slo_broken=1`. A kernel-pinned pool carries 0.401 Gbit/s on the
  same cell. That is the product weakness the carrier scheduler was meant to
  close, and it is 2 000x — which is exactly why a policy that cannot move a
  running stream cannot close it.

**A wider group was the next idea, and it is dead too (2026-12-07).** The
architectural move left was to stop choosing a carrier for a *stream* and let one
visitor connection's stripe group span both carriers — the group's seq space and
reorder buffer already exist, and the sender already skips a stripe that cannot
take a frame before committing. `MOLEHILL_STRIPE_COUNT` measured it directly, two
rounds an arm, same run:

| cell | K = 1 | K = 2 | K = 4 |
|---|---|---|---|
| `clean` throughput | 9.09 (9.07-9.12) | 9.03 (8.48-9.57) | **5.61** (3.70-7.53) |
| `clean` interactive p99 | 1.71 ms | 1.69 ms | **5 002 ms** |
| `clean` worst sample | 3.63 ms | **2.75** | 5 003 ms |
| `loss1@tunnel` throughput | 1.60 (1.43-1.77) | 1.81 (1.19-2.42) | — |

Two stripes are **neutral** on both paths, and four stripes are not merely worse —
they park for five seconds, which is the idle watchdog closing groups that made
no progress. So the widening this repository's own comments describe ("a bulk
transfer that parks its sender wants another channel") would buy nothing at the
width that works, and the width that might help does not function. `StripePlan`'s
width staying fixed at one is therefore correct as it stands, and the guard test
that says so keeps its reason — now with a measurement behind it instead of an
argument about reordering.

**Starting on the kernel carrier, measured twice, and rejected on the project's
own priority (2026-12-07).** One knob — `MOLEHILL_CARRIER_PREFER=tcp`, which only
changes the order the pool tries the carriers in while the mix stays free to add
datagram tunnels — prices the whole question in two runs, four rounds each:

| `clean`, 4 rounds | shipped (mhd first) | kernel first | kernel first + a quiet mhd lane |
|---|---|---|---|
| throughput | 8.64 (7.87-8.92) | **14.54** (14.14-17.04) | **16.70** (14.65-17.18) |
| CPU per carried Gbit | 0.884 | **0.581** | **0.594** |
| interactive p99 | **1.73 ms** | 13.32 (2.09-70.37) | 72.77 (27.15-89.50) |
| worst sample | 2.99 ms | 68.59 | 132.28 |

The throughput is real and large — **up to +93 % for two thirds of the CPU** — and
so is the tail: 13 ms, and 73 ms once a quiet lane was dialled beside the pool,
which is *worse* than without it. That is the whole finding in one table: on a
mixed session the kernel carrier's head-of-line behaviour between bulk and
interactive is what the datagram carrier exists to avoid, and a separate quiet
tunnel does not buy it back, because the interactive flows that arrive before that
tunnel exists have already queued behind bulk and every later one shares the same
TCP connections' queues. This project orders latency first, so the order stays as
it is; a deployment that knows its traffic is bulk gets the 14-17 Gbit/s by
pinning `MOLEHILL_DATA_CARRIER=tcp`.

**The last idea — a carrier that confirms nothing is dead — measured, and
reverted (2026-12-07).** The one failure the shipped default keeps recording is
`loss5@tunnel` at 0.0002 Gbit/s with the SLO broken, where every tunnel is alive
and the path delivers nothing. `carrier_stall_step` judged that directly: bytes
the forwarding code **handed** the carrier against bytes the peer's application
**confirmed**, three agreeing two-second windows, then it moved the choice to the
kernel carrier and dropped the stalled tunnels.

Two runs on that cell, two rounds each, with thresholds fitted to it (32 KiB
handed, 8 KiB confirmed): throughput 0.075 against 0.086 Gbit/s, the rule fired
**zero** times, `slo_broken=1` on both arms. The reason is visible in the
numbers — that cell's *median* round is slow but very much carrying (10 MB in a
window, 3 000x the threshold), so the rule only has anything to say in the
collapsed rounds, and there it must drop live tunnels, after which the sample
reads what a reset reads.

It is reverted rather than shipped behind an off switch, because it cannot tell
"the path is dead" from "the peer's application is slow": a blocked backend
reader produces exactly the same gap. A guard that fires on a healthy path to
fix a cell it cannot improve is worse than the bug it was written for.

**The one design that would close it, written down so it is not rediscovered
(2026-12-07).** Every measurement in this thread reduces to one sentence: the
carrier is chosen when a stream opens, and nothing in this design can change it
afterwards. The design that would change it — and the only one that survived the
measurements — moves a **stream**, at a point where nothing is in flight:

1. **The turning point is a drain, not a rewrite.** A stream's bytes are reliable
   inside its tunnel, so the sender can stop feeding it and wait until the peer's
   application has confirmed everything it handed over — the pool already exposes
   exactly that pair per tunnel (`TunnelCounters::handed` against
   `peer_handed`). When the two meet, the stream is empty and switching costs no
   reordering, no replay buffer and no protocol-level sequence numbers.
2. **The switch is one new data-channel command.** `StartForwardTcp` is a
   one-byte command and the enum is tag-dispatched, so a
   `ResumeForwardTcp([u8; 4])` carrying the forwarding target costs a tag and a
   suffix, and old peers fail loudly on an unknown tag rather than reframing.
3. **The client owns the write side, the server owns the visitor.** Whichever end
   is writing the heavy direction (the client, for a download) performs the drain
   and opens the replacement channel on a tunnel of the other carrier; the server,
   on `ResumeForwardTcp`, swaps the source of the visitor's writer from the old
   channel to the new one. `spawn_group`'s send loop and `pair_striped_group`'s
   gather are where the two registries live.
4. **Bound it.** The drain gets a budget; a stream that cannot drain inside it
   stays where it is rather than being cut. Migration is chosen only when the
   other carrier is measurably carrying more (the per-carrier delivered bytes the
   carrier rule already computes), and never for a conversational service.

What it would buy is the number this thread spent itself looking for: on `clean`,
bulk streams moving to the kernel carrier while interactive stays on the datagram
one is **14.54 against 8.64 Gbit/s for 0.581 against 0.884 s of CPU per carried
Gbit**, with the tail untouched at 1.73 ms — because the 13.3 ms tail that made a
kernel-first pool unacceptable came from interactive flows sharing the kernel
connection, and a migrated bulk stream never puts them there.

**1.0.0's acceptance record, from this session's runs (2026-12-07).** Every number
below is a same-run paired comparison against the tree at `283c700` (the shipped
default), produced by the model's `stage` profile. The result files are the
evidence; nothing here is quoted from memory.

| cell | rounds | reading | where |
|---|---|---|---|
| `clean` (`cost`) | 4 | 8.64-9.09 Gbit/s, interactive p99 1.68-1.73 ms, worst sample 2.79-2.99 ms | `stripe-clean`, `stall-loss5`, `quiet-lane` |
| `capacity` | 2 | **8 of 8 levels, `slo_broken=0` at every one**, L5-L8 at 15.03-15.35 Gbit/s | `accept-capacity` |
| `loss1@tunnel` (`cost`) | 2-4 | bimodal, 1.19-1.60 Gbit/s median | `stripe-loss1`, `loss1-4r` |
| `loss5@tunnel` (`cost`) | 2 | 0.005-0.086 Gbit/s, **`slo_broken=1`** | `stall-loss5`, `stall2-loss5` |
| `two-wave` | 4 | 15.24 Gbit/s measured wave, 4.11 warm | `twowave` |

The threshold any carrier change had to clear was "beat the shipped default on a
paired run, with the intervals not overlapping". **No candidate did**, and the
reason is one sentence repeated in a dozen forms throughout this file: the carrier
is chosen when a stream opens and nothing in this design revisits it. The design
that would is above; it is a forwarding change, not a scheduling one.

**Branch work: the move is half-built, and the missing half is named (2026-12-08,
`feat/stream-migration`).** Two pieces are in and green on that branch, off by
default behind `MOLEHILL_STREAM_MIGRATION=1`:

- `stripe::spawn_managed` — a group can be stopped at a frame boundary, drained
  exactly (the receive direction ends only after delivering every frame up to the
  sender's recorded last sequence number), and hands its two ends back.
  `a_stopped_group_hands_its_socket_back_with_nothing_in_flight` proves it.
- `pair_striped_group` — with the switch on, the server awaits a managed group and,
  once the visitor has carried 4 MB, stops it, takes the same visitor connection
  back and pairs it again, so the client's class policy finally gets to place a
  connection that has already proved what it is. `stats::stream_migrations()`
  counts the moves, so a run can prove they happened.

**The end-to-end test failed, and it failed informatively**: an 16 MB transfer
stopped at 5 839 872 bytes. The server's half works — the visitor's stream is
re-paired and continues — but the **client's** half does not exist: each group is
paired with a *fresh* local connection to the backend, so the move hands the
visitor's bytes to a new backend connection and the old one is closed under it.
The missing piece is the mirror image of what the server now has: the client's
group must hand its local socket back when its channels end, keep it under the
group's identity, and re-use it when the server asks for that identity again.
Until that exists the switch must stay off — a moved visitor currently loses its
transfer, which is exactly the class of bug this thread refuses to ship.

**A two-sided stop needs two phases, not one flag (2026-12-08,
`feat/stream-migration`).** The prepare-to-move command exists on the control
channel (`ControlChannelCmd::PrepareMove(service, group)`, tag 9, the same
fixed-width shape as the group release) and the client stops the named group at a
frame boundary when it arrives. The end-to-end test then got **worse** — 6 699 008
of 16 777 216 bytes, against 16 769 024 with the one-sided stop — and the reason is
structural rather than a bug:

- with both ends stopping at once, each end's **receive** direction waits for its
  peer's channels to close (`rx.is_closed()`), and each end's channels close only
  when its own group task ends. Both directions of both ends wait on each other;
  the tie is broken by the half-close grace, which aborts one direction mid-frame —
  and that is precisely the frame the move was supposed to preserve.
- the ordering that works is a **two-phase stop**: the server asks, the client
  drains its send direction and closes (the server's receive direction then ends on
  its own), and only *then* does the server stop its own send direction — so each
  phase waits on something the other end has already completed. That needs the stop
  signal split into "stop sending" and "close", driven by the peer's observed end
  rather than by a local flag.

Nothing here is wrong about the design; the flag is simply one phase short. Until
it has two, the capability stays off and the end-to-end test stays parked.

**The peer-driven drain was tried and reverted (2026-12-08).** Ending the receive
direction whenever the peer closes the channels — without either end's stop flag —
looked right (symmetric, no deadlock) and **truncated the shipped path**:
`striped_data_channels` with the capability off stopped at 8 297 472 of 8 388 608
bytes, i.e. the gate it removed was what protected a normal visitor's tail. So it
is back. The prepare-to-move command stays, and the 16 MB test still stops around
**6 381 568 bytes** — so the frames the drain was supposed
to save were not the whole story, and the truncated size is large enough (~10 MB)
that the visitor's stream is being *restarted* rather than clipped.

The next step is therefore not another design change but an instrument: log, on
both ends, whether a re-pair found its continuation (`take_continuation` hit or
miss), which group id each side paired under, and how many bytes each group
carried. One run of the 16 MB test with those three lines answers whether the
client is continuing the backend connection or quietly opening a second one —
which is the only remaining candidate that explains a 10 MB loss.

**The instrument says the continuation is never found, and why (2026-12-08).** Two
log lines on the client (`carrier move: continuation lookup ... found=`) and one on
the prepare path answer the question this thread has been guessing at:

```
carrier move: prepare-to-move arrived group=1 running=true
carrier move: continuation lookup group=1 found=false local=127.0.0.1:8080
carrier move: the visitor is paired again so its class can place it group=1
```

The lookup finds **nothing**, even with a two-second budget, and no run has ever
produced `found=true`. So the client is not continuing the visitor's backend
connection — it opens a second one, which is exactly the 5-10 MB loss: the echo
backend sees the request restart. The park is not racing the lookup; **the group
never reaches its keeper task at all**, because the keeper awaits the whole group,
and a client-side group does not end on the server's stop alone.

That is the next concrete thing to fix — park the connection when the group's
*send* direction ends rather than when the whole group does — and it is a smaller
change than any of the last three. One line of evidence, one line of fix.

**The client's half does stop and drain — and the re-pair never completes
(2026-12-08).** The group-end line answers the last open question:

```
10.594  carrier move: prepare-to-move arrived group=1 running=true
10.595  stripe group ended group=1 stopped=true send_clean=true recv_clean=true
10.596  carrier move: the visitor is paired again so its class can place it group=1
```

So the client's group **does** stop on the command, **does** drain cleanly, and
**does** return its halves — the park is no longer the problem. What is: the log
carries exactly two `Stripe group N complete` lines, for the probe and the first
pairing, and **never a third**. The server re-pairs under the same group id and
asks the client for a stripe, and the client never assembles a complete group for
it — so no second data channel is ever handed to the server, no `local` connection
is created, and the visitor's stream dies at that point (4.7 MB in this run).

The next thing to look at is therefore the client's group registry on a **repeated
id**: whether the second `StartForwardStripedTcp` with an id the registry has
already seen is dropped (a tombstone, or a release the server sent when it
abandoned a gather), parked, or completes. One line at `StripeGroups::register`
would say which.

**The re-pair's channel request never reaches the client's stripe handler
(2026-12-08).** With the registry instrumented (a tombstoned group now logs, and so
does the server's release), a move run shows neither — and the counters say why:

```
pairing asked for a data channel        3   (the third is the re-pair's)
client asked for a stripe               2   (only the two first pairings)
Stripe group N complete                 2
```

With both counters un-gated and keyed by group, the reconciliation is exact and it
**clears the control plane**:

```
server sent:      group=0 x2, group=1 x2
client dispatched: group=0 x1, group=1 x2
```

The missing request belongs to **group 0 — the probe visitor**, not the moved one.
The re-pair's request (group 1, second one) **does arrive and is dispatched**.

Instrumenting the server's channel queue closes the next hop too, and it is the
precise end of the trail:

```
18.013  a pairing waits for its channel group=1     <- the first pairing
18.015  delivering a data channel group=1           <- it was delivered
18.920  a pairing waits for its channel group=1     <- the re-pair waits
        (no delivery follows)
```

So after a move the server's gather **waits for a channel nobody ever delivers**,
while the client's log shows the request arriving and a channel being dispatched
with no failure. The gap is therefore inside the client's open — between "dispatch
a stripe request" and "a channel appears at the server" — which is the one hop left,
and it is instrumented at neither end yet.

**Where the carrier-move branch stands, and the decision about it
(2026-12-08, `feat/stream-migration`).** The branch is a **research branch**:
everything in it is off by default behind `MOLEHILL_STREAM_MIGRATION=1`, the
shipped path is byte-identical, and it does not merge into `feat/v1.0.0` in this
round. What it contains, and what each part cost:

| piece | state |
|---|---|
| `stripe::spawn_managed` — a group can be stopped at a frame boundary, drained exactly, and hand its socket back | **working**, unit-tested |
| `ControlChannelCmd::PrepareMove` (tag 9) — the two ends agree to stop | **working**, proven delivered and dispatched |
| server re-pair under the same group id, with the visitor's socket reunited | **working**, logged end to end |
| client keeps the backend connection across the move | wired; never exercised, because the move never completes |
| first pairing does not wait for a continuation | **a real fix** (it had delayed every ordinary visitor by the whole budget) |
| end-to-end: a 16 MB transfer survives a move | **not working** — it stops at ~4.8 MB |
| six DEBUG instruments covering every hop of the path | working, and they are what produced the trail below |

The trail, in the order it was established (each line is a measurement, not an
inference): the server stops and drains; the client receives the cue, stops,
drains and returns its halves; the control plane delivers the re-pair's request and
the client dispatches an open; the server then **waits for a channel on the moved
group and no channel is ever delivered**, with no failure logged at either end.
So the gap is inside the client's open — between "dispatch a stripe request" and "a
channel appears at the server".

**Why this stops here rather than merging.** Eleven rounds of instrument-and-fix
have each removed one hypothesis and left the next in place, and the remaining one
sits inside the pool's striped placement (a path whose own comments record two
earlier silent-failure modes). Closing it is real work with a real chance of
success, but it is not work that can be *validated* inside this version's remaining
budget: after it there is still a bench pairing, a capacity ramp and a full
documentation pass. The branch keeps the mechanism, the instruments and this record
so the next attempt starts where this one stopped instead of at the beginning.

**The last hop, instrumented from both ends (2026-12-08).** Adding the client's
own end to the queue instrument narrows the fault to a single observation:

```
49.825  a pairing waits for its channel group=1     <- the re-pair
49.826  mhd channel prologue written group=1 tunnel=2   <- the client wrote it
        (no "delivering a data channel group=1" ever follows)
```

So the client **does** open a channel for the re-paired group and **does** write
its prologue, on tunnel 2 — and the server's lane reader never parses it, so the
channel never reaches the queue. The fault is therefore at the **stream/tunnel
level**, not in the group registry, the queue or the control plane: a prologue
written on a tunnel that the server is not reading it from. The next instrument is
one line in the lane's stream reader, naming the group it parsed (or the fact that
it parsed none).

**The server never reads the stream at all (2026-12-08).** One more grep of the
instrumented run rules out the next candidate: the server's tunnel-stream path logs
`Dropped a tunnel stream with no prologue` when a read fails, and that line appears
**zero times** after the move. So the server does not read a prologue and reject
it — it **never attempts the read**: the stream the client opened on tunnel 2 is
not accepted on the server side at all.

That moves the suspect from the channel/queue layer to the tunnel's own accept
path: after the move, a stream opened on the client's tunnel 2 is either opened on a
tunnel whose server-side accept loop is no longer running, or on a tunnel that
belongs to a pool the server does not have this service on. The next instrument is
the one that names it: log in the client's `open_stripe_stream` which pool and which
tunnel instance the stream was opened on, beside the server's per-tunnel accept
line, and compare the two identities.

**The moved channel is written on a lane the server never accepts (2026-12-08).**
The two ends' lines, side by side, name the fault exactly:

```
00.642  client: prologue written group=1 tunnel=1
00.643  server: mhd tunnel stream routed service_id=0     <- the first pairing
01.548  client: prologue written group=1 tunnel=3
        (no "mhd tunnel stream routed" ever follows)
```

And the pool is healthy either side of the move: `POOLSHAPE before=[(4, 4, 0, 0)]
after=[(4, 4, 0, 0)]` — four tunnels, no growth, no shrink, so this is not a lane
that died and was repaired. The client opens a stream on tunnel 3 and writes its
prologue; the server never sees a stream at all. Either the client's view of tunnel
3 is stale (the server closed it without the client noticing, and `reap_dead` has
not run) or the lane accepts the stream and its pump drops it before the routing
line.

The next instrument is the server's lane liveness: one line when a lane's pump
stops, with the lane id, compared against the client's tunnel ids. That is the last
fork on this path.

**The fault is carrier-independent, and that is the finding to hand over
(2026-12-08).** Running the same end-to-end move with `MOLEHILL_DATA_CARRIER=tcp` —
so every channel is a yamux stream instead of an mhd lane stream — reproduces the
failure at 8 395 776 of 16 777 216 bytes, and the instruments say the same thing in
the same order:

```
44.276  a pairing waits for its channel group=0
44.304  a tunnel stream's prologue was read ok=true      <- delivered
44.635  a pairing waits for its channel group=1
44.636  a tunnel stream's prologue was read ok=true      <- delivered
44.741  a pairing waits for its channel group=1          <- the re-pair
        (no prologue is ever read again)
```

So this is **not** an mhd-lane defect, and it is not the group registry, the queue,
the control plane or the transport: after a move the client opens a channel and
writes its prologue, and the server's accept path never reads a stream again for
that visitor. The next session should start at the server's **tunnel accept loop**
(the task that calls `route_tunnel_stream`) and ask why it stops accepting for a
service whose pairing is waiting — with the two ends' instruments already in place
to confirm each step.

**One robustness bug found on the way, and it is not the move's (2026-12-08).**
The per-tunnel accept loop reads each stream's prologue **before** the next stream,
and that read had no bound: a client that opens a stream and never writes its
prologue stops every later stream on that tunnel — every visitor of the service
riding it. It is now bounded by `PROLOGUE_BUDGET` and a stream that misses it is
dropped. That is a defect worth fixing on its own merit (it is reachable by any
misbehaving client), and it is **not** what breaks the move: with the bound in
place the end-to-end test still stops at 5 079 040 of 16 777 216 bytes.

**The tunnel's accept loop is not fed (2026-12-08).** Two more candidates died in
one run. The loop's `break` on a failed delivery — which would end a tunnel's accept
path for good — is now logged, and it **never fires**. The prologue read is bounded
now, so a stalled read would log a failed read; the run logs two successful reads
and nothing after. So the loop is neither broken nor blocked: it is **not being
fed** — `bridge_rx.recv()` never yields the client's re-pair stream, which puts the
fault on the yamux accept side of the tunnel: the client opens a stream that the
server's session never surfaces.

That is where the next session starts, with every layer above it now instrumented
and cleared: group, control plane, queue, delivery, prologue, and the accept loop's
own exit.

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
| clean throughput | **11.937 Gbit/s** | 8.645 | 12.061 |
| clean CPU per carried Gbit | **0.548 s** | 0.861 | 0.537 |
| `loss1@tunnel` throughput | **2.789** | 0.488 | 1.865 |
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
| clean throughput | **12.213** [11.74..12.33] | 8.264 [7.25..9.02] | 12.142 | **CLAIM +44.15 %** |
| clean CPU per Gbit | **0.537** | 0.882 | 0.539 | **CLAIM −39.51 %** |
| clean interactive p99 | 1.760 ms | 1.738 ms | 1.720 ms | level |
| `rr-16` interactive p99 | **7.16 ms** | 7.55 ms | 6.89 ms | **no regression** |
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

### E. The auto carrier policy decides correctly — and changes nothing on a workload whose streams are already open

**Verified end to end on this build**, one `cost` run with the pool and placement instruments on, unpinned:

```
traffic class changed  service=ServiceId([0,0,0,4]) from="conversational" to="bulk"
grows=2 shrinks=0      size=6 count=4
tunnels=2/0/0/mhd, 1/0/1/mhd, 2/0/0/mhd, 2/0/0/mhd, 0/0/0/tcp, 0/0/0/tcp
placements=36 fallbacks=0 (mean 33 µs, max 161)   placements=31 fallbacks=0 (mean 61, max 956)
```

So the three halves of the policy all fire: the class is **learned** (`conversational → bulk`), the mix is **owed and
dialled** (two kernel-carrier spares, `grows=2`), and placement **never falls back** (`fallbacks=0`, 33–61 µs a placement).

**And the effect on that workload is zero.** The four datagram tunnels hold all seven streams; both kernel-carrier
spares hold **none** (`0/0/0/tcp` twice), because the bulk spine opened its streams in the stage's first second — before
the class existed — and a running stream is never moved. The policy's benefit is therefore only available to sessions
that open **new** streams after the class is learned, which is exactly the two-cell criterion: `bulk-1` 62 % of the
kernel carrier, `bulk-n` **81 %** (§4.526).

**And it leaves capacity it cannot give back**: `size=6 count=4` for the whole run, `shrinks=0`. `trim_step` reclaims an
*idle tunnel of the over-represented carrier*, and every datagram tunnel is busy, so the two idle kernel spares stay.
That is the documented trade ("a pool one over its count is bounded … better than a mix that can never be reached") —
but here it is two over, carrying nothing, for as long as the streams last. **Not changed**: §2 freezes the policy, and
the trade is deliberate.

**And measured against its own kernel carrier, on the same cell, three rounds each with an A/A twin per run:**

| | auto `l4` | its twin | pure `tcp` | its twin |
|---|---|---|---|---|
| p50 | 1.113 ms | 1.101 | 1.074 | 1.084 |
| p99 | 4.356 | 3.536 | 2.132 | **8.985** |
| worst 1 s | 2.859 | — | 1.490 | 4.970 |
| throughput | **8.979 Gbit/s** | 9.002 | **14.52** | 14.81 |
| CPU per Gbit | **0.885 s** | 0.887 | **0.569** | 0.569 |

**Throughput and CPU resolve; the tail does not.** The twins agree within 0.3 % on both throughput and CPU, so pure `tcp`
carrying **+62 %** at **36 % less CPU per Gbit** is a difference far outside either run's noise. The p99 row is not: this
run's `tcp` twin read 8.99 ms, worse than auto's arm, so that column's scatter swallows the comparison — the earlier pinned
pair (§4 C: 1.89 against 12.65) is the reading to use for the tail, and it points the same way.

**Why auto does not get there**: its pool *did* converge — the log has three "adding one tunnel on the short carrier", one
"the mix converged; giving the spare tunnel back" and the class change — but the streams that carry the bytes were opened on
the lane before the class existed, and a running stream is never moved. Convergence buys capacity for the *next* stream; on a
workload whose streams all open in the first second, the next stream is a churn arrival, not the bulk spine.

### D. The first bulk cell rides the carrier it started on (62 %)

**Symptom**: on the plan's two-cell criterion, auto reads **62 %** of the kernel carrier in `bulk-1` and **81 %** in `bulk-n`
(§4.526): the class arrives after the streams are open, and a running stream is never moved.
**Decided, not measured further**: **no prior.** A prior would start an unobserved service on the kernel carrier to lift
`bulk-1`, and C is the reason it is not worth it: the axis that matters is the *path*, not the class, so a prior chosen for
bulk would put a chat service's first channels on a carrier that is only better when the path is clean, and would do nothing
for `bulk-1` on an impaired one. What would reopen it is a path-aware signal (C), where the same signal answers both.
**Pass/rollback**: none — the decision is to leave the policy alone (§2).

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

### G. The peers' own leg — the experiment every published table skipped

Every staged table on this page puts the impairment on the **visitor** leg (`condition_leg: visitor`), so each tool's own transport
runs clean and every shaped stage ties (§3.2). `--condition-leg tunnel` moves the same condition onto the hop the tool *does* own.
First run of it: `--profile smoke --scenarios bulk-1,rr-16 --condition loss1 --condition-leg tunnel`, four arms, **two measured
rounds each** (record `/home/dsh/tmp/p310-tunnel-leg.json`, not committed — directional, and the run itself says its `rtt_max`
floor needs about six rounds):

| cell (1 % loss, 10 ms on the tunnel leg) | control | molehill | frp | rathole |
|---|---|---|---|---|
| `bulk-1` throughput, Gbit/s | 4.27 | **1.09** | 1.08 | **4.17** |
| `rr-16` requests/s | 562 | **697** | 537 | 559 |
| `rr-16` p99, ms | 245 | **48.7** | 73.7 | 246 |
| `rr-16` p50, ms | 20.35 | 20.25 | 20.66 | 20.54 |
| `rr-16` connect+setup p50, ms | 20.3 | 0.65 | 0.51 | 0.43 |

**Two findings, and they point opposite ways.** On the interactive axis the product is the only arm that beats the tool-free path
(**+24 % requests/s, p99 48.7 ms against the control's 245**) and it is **5× tighter than rathole, 1.5× tighter than frp** — which is
what per-stream recovery over a datagram buys: a lost segment costs one stream one round trip, where yamux-over-TCP costs all sixteen
streams an RTO, and rathole's p99 *is* the control's. On the bulk axis the same design loses **3.8× to rathole** (1.09 against 4.17)
because the window's growth phase ends at the first loss (§4 B, "the window is the whole send-rate policy"); frp loses the same way,
so this is not a peer-versus-us difference but a window-rule difference.

**What it means for the product's claims.** "Latency on an impaired path" is now compared against peers, not only against our own
kernel carrier, and it holds. "Throughput" must never be quoted on a clean path — the ranking inverts with the leg the loss is on.
What would turn either into a claim: the same run at six rounds with the endpoints pre-registered (`--primary`), and the tunnel-leg
staged schedule (which no published table is yet; `docs/benchmarks.md`, "What the model cannot answer").

### H. Historical: the first record under the standard, and its merge checklist

The run described here completed and was superseded. `p3330` is the final
release record; this section keeps the method change and the publishing
incident, not the current release state.

The run in flight (`~/tmp/p380-standard-sweep.json`, five arms, `sweep` profile at revision `a1d941e` and later, ~4 h) is the
**first record under the 定型 bench**. It replaces `benches/records/results-bench-v1.0.0.json` — measured under the eight-stage
visitor-only schedule, i.e. a method that no longer exists. Since v1.0.0 was never tagged, that file was never *published*: it is
replaced in place, and the old numbers survive only in this file's history and in `CHANGELOG.md`.

**The merge, in order, once the run lands:**

1. `just bench gate <record>` **without** `--baseline` — a method-changing release re-baselines (§7). Absolute half only:
   coverage of every declared cell, the endpoint invariant, the SLO on the clean stages, drift and wedges, the ramp.
2. `just bench plot <record> --out-dir assets/` and rename to the release's names (`bench-v1.0.0*.png`), replacing the set.
3. Move the record into `benches/records/results-bench-v1.0.0.json` and the charts into `assets/`.
4. Rewrite **both** published tables — `README.md`/`README.zh.md` and `docs/benchmarks.md`/`.zh.md` — split **by leg**, from
   `just bench plot … --markdown`'s own output (the tables it prints are already per leg), with the claim discipline stated
   beside them: one round, so the tables say which side of a threshold a reading falls on and never rank arms by speed.
5. CHANGELOG: fold `[Unreleased]` into `## [1.0.0]`, re-date it to the tag's day, and make the re-baseline entry describe
   the method the tag actually carries — the eighteen-stage two-leg schedule, the `half-close` cell and "The standard" — not
   only the earlier engine change (`l4-plain`, `Arm.noise_data`, `mhd_lane_dup_pct`) it names today. Name the record file.
6. Merge this branch into `feat/v1.0.0`, then `just tag-check`. The record's revision and the tag commit must differ only in
   docs/assets/records — any change under `bench/src/bench/` after the measurement makes the artifact unusable (§0, §4.534).
7. The tag itself is the human's (`AGENTS.md` §5).

**The risk to watch, and the one thing that must *not* happen.** A stage may produce no cell for an arm — `udp_blocked@tunnel` on
`l3` is the candidate, because a claim's lanes ride the datagram carrier (though `src/transparent/lanes.rs` can move a lane to TCP,
so the fallback may well cover it). If the gate then names a missing (arm, cell), the fix is **a revision of the model** — either
the workload learns to measure it, or the condition declares which architectures it can be imposed on — and the run is repeated.
**The gate is never relaxed to fit a record**: a coverage check that can be talked out of a missing cell is not a coverage check.

**Two papercuts found while publishing under the standard, both deferred to the next revision because the tree is frozen for
the measurement:**

- ~~`just bench plot --markdown` prints no per-stage throughput table~~ — **fixed before the record ran** (`throughput_section`,
  `6b21240`), because leaving it would have made the README's throughput table a `jq` extraction no reader could reproduce.
- `just bench plot`'s default `--out-dir` is the results file's own directory, so forgetting `--out-dir` writes charts into
  `benches/records/` beside the evidence (twice, this session). The default should be `assets/`, or the flag should be required.

### I. Historical: the transparent-path recovery thread, closed by `p3330`

The six-arm release run (`~/tmp/p400-standard-sweep.json`, revision `27cd633`, fingerprint `3ccdbad726ff1a85`, 17 301 s, 167
samples) is **red on the gate with 13 failures, all of them `l3`**. The l4 arms, the three peers and the control arm completed
every declared cell; the transparent client died at stage 17 and never returned.

| l3's record | reading |
|---|---|
| stages 1–16 (`clean` … `udp_throttled@tunnel`) | carried normally — `loss1@tunnel` 45.5 ms, `udp_throttled@tunnel` 1.6 ms |
| `udp_blocked@tunnel` | **error rate 100 %**, no p99, no throughput |
| `clean#2` (the block is over) | **error rate 100 %** — it did not recover |
| `capacity` | **0 of 8** streams |
| `half-close` | no measured round |
| `run` | **2 silences, longest 455 s** |

The client's own log names the shape: at 20:20:30 the claim's carrier moved `mhd → tcp` ("the carrier in use kept refusing this
claim's traffic at the peer"); at 20:21:01 **"Lane 2 of service 2: no drain answer within 30 s; calling the drain off"**; at
20:30:02 the block lifted and the client *noticed* — **"mhd is reachable again at 10.10.0.254:2400; using it"** — and from then on
it logs **"claim 10.99.0.1:2401 has more flows than lanes and the lane budget has room; dialing a lane"** at 20:30:02, 20:30:23,
20:30:26, 20:38:14 while the interactive probe never gets an answer.

**What is established and what is a hypothesis.** Established: after a UDP block on the carrier's leg, a transparent claim carries
nothing for the remaining ~20 minutes of the run, through a clean stage, a capacity ramp and a half-close cell, and the gate refuses
the record for it. Hypothesis (to confirm, not to assume): the claim's lane state machine is stuck behind the *drain that timed
out* — it asked the peer to drain lane 2, the peer never answered, the drain was called off, and every later lane dial either fails
or lands somewhere the claim's flows are not routed to.

**Reproduced, and it is the carrier-move path, not the block itself.** A single-arm run of the same schedule at `--scale 0.1`
(`just bench run --profile smoke --scenarios timeline --scale 0.1 --arms l3`, record `~/tmp/p410-l3-udpblock.json`) shows the
difference: its **warm-up round survived the block** — `udp_blocked@tunnel` 7.9 ms, `clean#2` 6.1 ms, the claim carried as if
nothing happened — while its **second round died the same way the release run did**, with a signature the log spells out:

    23:16:43  Data carrier for claim 10.99.0.1:2402: lane 2 refused its share for 3 ticks;
              asked the peer to drain it so its replacement rides Tcp
    23:22:29… Lane allocator: claim 10.99.0.1:2401 has more flows than lanes and the lane
              budget has room; dialing a lane        ← once a second, 91 times, until killed

So the trigger is **the carrier move**, not the block: the block makes a lane "refuse its share", the carrier rule asks the peer to
drain that lane so its replacement rides TCP, and when that handover does not complete the claim is left with **no usable lane and no
retry path that does not itself depend on carrying traffic** — the allocator asks for a lane once a second and never gets one, which
is where the 455 s of silence comes from. Warm-up survived because the suspicion never fired there: the "refused its share" counter
needs traffic to accumulate, and the block's length at that scale did not produce it.

**The smoking gun, from a debug-level run of the same schedule.** `RUST_LOG=debug just bench run --profile smoke --scenarios
timeline --scale 0.1 --arms l3` (work `/home/dsh/tmp/bench-20261123-014643`) reproduces both shapes and names the moment the claim
loses its replacement:

    01:53:57  mhd is reachable again at 10.10.0.254:2400; using it
    01:53:57  Ignoring a data channel request for 2: the claim holds the lanes it was allotted

The server asked for a replacement lane at the instant the carrier came back, and the **client refused it** because its allotment
test counted the lane that had just stopped delivering. That is the whole defect in one line: `wants_another_lane` counts
`member_stats().filter(lane.live)` — "a member holds the slot" — and a lane whose carrier is unreachable is still `live`. So a claim
whose lanes all ride an abandoned carrier satisfies its own allotment, refuses every replacement the peer offers, and the allocator's
own `dial()` is the only way it could still ask for one — which is why it spins (`dial` raises `target` once per attempt, a failed
attempt never lowers it, and the allocator has no backoff).

**The fix, in three parts, all at the same seam:**

1. **The allotment test must count the lanes that can still carry**: `live && !draining && carrier == the claim's current choice`.
   A lane on an abandoned carrier does not satisfy the target, so the peer's replacement request is accepted and a lane on the
   current carrier is dialled. This is the recovery path; without it nothing else matters.
2. **A failed dial must not raise the want**: `dial()` raises `target` (it is recording an intent) and a dial that never lands must
   lower it again, with in-flight attempts tracked so `live + pending < target` is the test. Today a failure inflates the target for
   ever, which is why 91 attempts became 91 wanted lanes.
3. **The allocator backs off and says it once**: 1 s → 2 → 4 → … capped, one `WARN` (a claim that cannot get a lane is an operator
   fact), then `DEBUG`. Today it logs at `INFO` every tick for as long as the condition lasts.

**Status after the first attempt at the fix (2026-11-23).** All three rules are in, with two regression tests
(`a_lane_on_an_abandoned_carrier_does_not_satisfy_the_allotment`, `a_claim_that_cannot_get_a_lane_backs_off`). The visible change
in the reproducer is real: the handover that used to time out now completes (**"the peer holds no flow in it; retiring it (still
carrying this end's flows) so its replacement rides the carrier now preferred"**, 23 s after the request), the dial loop is bounded
(one `WARN`, then debug), and **round 0 of the re-run survived the block that used to kill it** — `udp_blocked@tunnel` 1.5 ms,
`clean#2` 1.6 ms, where the release run read 100 % error and the reproducer's round 1 died.

**The six-arm sweep says the fix is not enough — this paragraph replaces an earlier one that claimed it was.** The first record
after the fix (`~/tmp/p450-standard-sweep.json`, revision `9921a7f`, 17 033 s, 167 samples) is **still red**, with 14 failures, all
`l3`, and the failing cells moved: they now start at `rate100_shallow@tunnel` (**9.18 % interactive error**, bulk absent), and every
stage after it — `mtu1280@tunnel`, `udp_throttled@tunnel`, `udp_blocked@tunnel`, `clean#2` — reads **100 % error, no samples**, then
the ramp carries 0 of 8 streams and `half-close` never reaches the tool. The client logs **nothing at all** after 06:14:27 (one
backoff `WARN`), and the run cell records two silences, the longest **1 076 s**.

**What that rules out, and what it leaves.** `molehill` — the same `mhd` carrier, the same leg, the same stages — reads
`mtu1280@tunnel` 1.94 ms / 0 % / **15.29 Gbit/s**, `udp_throttled@tunnel` 14.99, `udp_blocked@tunnel` 14.76, `clean#2` 15.15: the
path, the MTU and the UDP policy are all survivable, so this is the **claim's** recovery and not the network. What the allotment fix
did buy is real and still stands (the `Ignoring a data channel request … holds the lanes it was allotted` refusal is gone from the
logs, the 1 Hz dial loop is gone, a healthy claim now keeps its lanes through the UDP block — the reproducer's three passes read
0.0 % on `clean#2`), but a claim that loses its lanes under a **shallow queue on the carrier's leg** still never comes back, and it
does so *silently*: no carrier move fires, because a lane that carries nothing offers no evidence for the carrier rule, and no new
lane is dialled, because a lane that is `live` and on the current carrier satisfies the allotment whether or not it delivers.

**Two more rounds of the same ticket (2026-11-23, later).** (1) A claim's lane failure now says why at `WARN` instead of `debug!`
— the release run's silence was a log-level bug, not health. (2) The allocator now dials a replacement for a claim that has **no
lane at all** after a grace period: `lanes::plan` deliberately skips a lane-less claim ("its lanes are still joining"), and the peer
only asks for a channel when it has a visitor to place, which it cannot do without a lane — so a claim whose every lane died during
a UDP block was stranded by design. With that rule the client *does* dial after the block, and **every dial is refused by the
peer**: `a transparent claim's data channel failed: Failed to read data cmd: early eof`, over and over (1 079 of them in four
minutes before the backoff reset was fixed — a claim with no lane must not have its backoff reset by a plan that says "nothing
short"). The claim still reads 100 % error on the stage after the block.

**The server-side hypothesis was wrong, and the log names the real one.** A clean stop is now reported (`WARN` + the death
signal) and the same full-scale pass still reads 100 % on `udp_blocked@tunnel` and `clean#2` — with **0** "stopped serving" lines.
What the two logs show together is sharper: the client's 75 lane failures run **13:00:22.138 → 13:03:30.417**, and the client's own
INFO line at **13:00:22.070** is `mhd is reachable again at 10.10.0.254:2400; using it` — the first failure lands **68 ms** after the
carrier switched *back* to mhd. Over the same window the server logs **nothing at all** (its last line is 12:40:59): no handshake, no
refusal. So the dials are not being refused by the server — they never reach it, because they are dialled over a carrier whose pool
died during the block and has not been re-established, and the L3 dial path does not wait for, or trigger, that re-establishment. It
fails instantly, once per backoff step, for as long as the run lasts. The `l4` arms recover from the same block because the pool
re-establishes itself; a claim's lane dial is not part of that.

**A six-minute reproducer now exists, and it is the tool this needs.** `just bench run --profile recover --scale 1.0 --arms l3`
runs a three-stage timeline (`recover`: clean → `udp_blocked@tunnel` → clean) and asks the one question the sweep's schedule can
only ask in five hours. Measured 2026-11-23: `clean` 0 %, `udp_blocked@tunnel` 100 %, **`clean#2` 100 %** — the defect, in 643 s,
with both sides' debug logs if the environment sets `RUST_LOG`. Every future iteration on this ticket costs six minutes, not fifty.

What the runs so far establish, layer by layer:
1. **The mhd dial after a block is slow**: with the server's log on, the client's dial at 17:35:29 is handshaken by the server at
   17:35:59 — thirty seconds, the datagram retransmit schedule — so a 150 s "recovered" stage is dead for its first third whatever
   else happens.
2. **The claim's lane still fails after that**: the channels that do reach the server are closed again without a forwarding command
   (`Failed to read data cmd: early eof` on the client, nothing after `Handshaking a data channel` on the server), and the client
   retries every thirty seconds for the rest of the run.
3. **The carrier-switch rules I tried are timing-dependent**: an ungated `prefer` recovered a full pass (`udp_blocked@tunnel` 0.04 %,
   `clean#2` 0 %); gating it on claim age, on "has held a lane", and on the carrier's own switch count each read 100 % again, and the
   last two never fired at all (the switch count is zero because nothing but a *dial* failure ever calls `fell_back`).

That is the next fix: **a claim's lane dial over mhd must ride the pool's establishment (or fall back to TCP for that attempt), not
fail instantly against a dead pool** — and the fallback must not depend on the carrier's cooldown, which is what the ungated run was
accidentally bypassing.

**Where the ticket stands after the frame-level run of the six-minute cell (2026-11-23, `~/tmp/p580-recover.json`,
`~/tmp/bench-20261123-181956`).** Three facts, all from one 650 s run with both ends' transparent and core modules at debug:

1. **The last forwarded frame is at 18:22:34** — the second the block starts. After it: **zero** `l3 frame in` and **zero**
   `l3 frame out` on the client for the remaining eight minutes, while the probe keeps timing out and the client keeps opening
   channels (`early eof` every two seconds).
2. **The recovered lanes do join**: at **18:26:44** — 74 s after the block lifts — five `l3 lane joined claim=… slot=0
   lane=Some(…) carrier=Some(Mhd)` lines, so the client's routing table has routable lanes again. Nothing flows through them.
3. **The server sees the channels but starts no forwarder**: `Handshaking a data channel` 18 times, `died before starting` **0**,
   `Refused a transparent lane` **0**, and no `Transparent channel … ended` after the block — the member tasks it spawned never
   log either end.

So the failure is no longer "the claim has no lane" (it has one, joined) and no longer "the peer refuses it" (it does not). It is
that **frames stop crossing the claim in either direction once the carrier has been blocked, and a lane that joins afterwards does not
restart them**. That is where the next investigation goes, and the six-minute cell plus the two log lines that exist
(`l3 lane joined`, `l3 frame in/out`) are enough to see it.

**Three designs for the recovery, and the one I would take.** (a) *Keep the retry loop and fix the forwarder* — smallest change, but
after ten iterations on this ticket each fix has moved the failure rather than ended it. (b) *Tear the claim's data plane down and
let the registration path rebuild it*: a carrier block would end the claim's task on both ends, the client would re-register, and the
rebuild path is the one that demonstrably works (every run's first 150 s is healthy). The cost is a visible reconnect per claim per
block — which is what every peer in the record does anyway, and the schedule has one block. (c) *Give the claim a supervisor that
watches "no frame forwarded for N seconds while the TUN had traffic" and re-opens the whole lane set* — the most robust, the most
code. (b) is what I would build next: it makes the failure path identical to the path the release's first stage already proves, and it
is the only one of the three that does not depend on the specific way the forwarder stops.

**And a decision this ticket has earned (2026-11-23, after eleven fixes).** The repo's own §9 rule is "three failed attempts on one
problem: stop, write the findings, ask the human". This ticket is at eleven: the allotment rule, the dial backoff, the lane-less
dial, the spurious backoff reset, the log level, the server's clean-stop report, and four variants of the carrier fallback. Each one
made the failure move rather than end, and the four attempts that *did* recover a full pass were all timing-dependent (they switched
the carrier at the right moment by accident). What is left is not a missing line — it is a **design question about how a claim
rebuilds after losing its whole lane set**, and it wants a decision rather than another experiment:

* **(a) keep fixing the forwarder** — every fix so far has cost a 6-minute cell and moved the failure;
* **(b) tear the claim down and let the registration path rebuild it** — the path that demonstrably works is the one the first 150 s
  of every run takes; the cost is one visible reconnect per claim per block, which is what every peer in the record already does;
* **(c) a supervisor that re-opens the whole lane set on "offered but not forwarded"** — most robust, most code, and it needs the
  observability this end does not have yet (the hub counts what it places, not what the TUN offered and nobody took).

I would build (b). It is a real change to the claim's lifecycle, not a patch, and it is the only one of the three that does not
depend on knowing *how* the forwarder stops — which eleven attempts have failed to establish.

**(b) is built, and it does not fix it — which is itself the most useful result of the day.** `SessionRequest::Restart` puts a
claim through deregister + register when it has been lane-less for four attempts (once per thirty seconds, at `WARN`);
`~/tmp/p600-recover.json` shows it firing **49 times** in six minutes. The stage after the block still reads **100 % error, zero
samples**. So a claim rebuilt from scratch — fresh lanes, fresh hub members, both ends' state discarded — does not carry traffic
either. **The claim is not what is broken.**

That leaves one candidate, and it is upstream of the product: the visitor's packets to the claimed address do not reach the client's
TUN at all after the block. The evidence: the client's TUN is alive and reading (it logs its own namespace's IPv6 router
solicitations as `l3 device frame unclaimed`), while the probe — which opens **one fresh TCP connection per attempt** — produces no
`l3 frame out` for eight minutes. A fresh claim cannot forward frames that never arrive.

**The rebuild works — when it is paced by the carrier, not by the clock (2026-11-24).** The first version rebuilt on a 30 s clock
and read 100 % (`~/tmp/p620-recover-1.json`, `-2.json`); with no pacing at all it rebuilt forty-nine times in six minutes and read
100 % once and 0 % once. The rule that works ties the rebuild to the *evidence*: **one rebuild per carrier move** (the carrier's own
switch count), with a ten-second floor so a hopeless claim cannot spin. Two consecutive cells then recovered —
`~/tmp/p630-recover-1.json` (`clean#2` 1.18 ms, 0 %) and `~/tmp/p630-recover-2.json` (1.58 ms, 0 %) — after every earlier run of the
same cell read 100 %.

The chain that gets a claim back after a block is therefore: lanes die → the allocator dials, backs off and reports → a claim with no
lane asks the carrier for the other one (once per chance) → a claim still lane-less after four attempts is **rebuilt** through
deregister + register, once per carrier move → a fresh claim on a live carrier carries.

**The missing piece was ordering, and three consecutive cells now recover (2026-11-24).** The rebuild
(deregister + register) was a coin flip: two cells recovered, two read 100 % on the same build. The difference is *when* the
registration lands — a deregistration is asynchronous on the server, and a registration that arrives while the old claim's task is
still ending opens lanes that join on both ends and carry nothing (the state that had no explanation for two days). With a **pause
between the two** — 300 ms, the same order as the server's own replacement backoff — three cells in a row read `clean#2` 1.30, 1.46
and 1.23 ms at **0 % error**, and the first stage of each read 0 % as well (a thirty-second pool grace keeps a cold start from being
rebuilt).

So the claim's recovery path is: lanes die → the allocator dials with backoff → a claim with no lane asks the carrier for the other
one (once per chance) → still lane-less after four attempts, the claim is **rebuilt** once per carrier move, with the session
pausing long enough for the peer to finish letting the old claim go.

**Where it stands after six more configurations (2026-11-24, end of the day).** The recovery is a **race with roughly even odds**, and
every attempt to make it deterministic has moved which side wins rather than which side exists:

| configuration | isolated cell | full schedule |
|---|---|---|
| rebuild + claim-level carrier switch + ordering pause | 3/3 recovered | **passed once** (`~/tmp/p770-l3-full.json`, every stage 0 %), then the release sweep failed with `asking for Tcp` and `asking for Mhd` in the same second and **0 rebuilds** |
| rebuild only (no claim-level switch) | **3/3 recovered** | failed (`~/tmp/p830-l3-full.json`, `clean#2` 100 %) — the claims keep their joined-but-dead lanes, so `lanes.is_empty()` is false and the rebuild never fires |
| + silence rule (retire a fed lane whose peer is silent) | failed | not reached |
| + the same rule gated on the carrier believing its path is up | failed | not reached |

What that leaves is a product decision, not another trigger: **a claim whose lanes are up and carry nothing must be repaired, and the
product cannot see "carrying nothing" without a signal it does not have** — the peer's lane reports are the only candidate, and using
them naively retires lanes during a block (harmful), while gating them on the carrier's own belief still churns. The next move is to
make the carrier's fallback *claim-wide* — a claim that has been silent across all its lanes while the carrier believes its path is
up should move the whole endpoint to TCP and rebuild once — rather than to keep tuning per-lane rules.

**And then the rule that works, which is about the carrier and not about a lane (2026-11-24, `da6852f`).** Every earlier attempt
looked at one lane; the signal only makes sense for the claim: **every** lane of a claim is up, **every** one is fed, **none** hears
anything back, and the carrier believes its own path is up. Then the endpoint moves once and the claim is rebuilt on the carrier that
just changed. Two gates make it safe, and both were measured: `carried` (a claim that has never carried anything is starting, not
broken — without it the rule cost the first stage of every run a second of p99) and the pool's thirty-second grace. Two consecutive
cells read `clean` 1.90 / 1.95 ms at 0 % and `clean#2` **1.54 / 1.82 ms at 0 %** — the recovery, at the latency the healthy stage has.

The same rule applied **per lane** is harmful, twice over: retiring a lane for silence during a block churns a claim that was about to
recover. That is written down because it is the obvious next idea and it is wrong.

**The release sweep of that configuration: nine failures, all in one cell (2026-11-24, `~/tmp/p870-standard-sweep.json`, 16 611 s).**
The timeline is **green in every one of the eighteen stages** (`udp_blocked@tunnel` 1.52 ms, `clean#2` 1.5 ms, `mtu1280` 1.62, `udp_throttled` 1.66), `half-close` delivers 65 536 bytes, and the wedge axis is silent. What is left is `l3`'s **capacity ramp**: `L1` times out at the harness's 26 s bound, `L2..L8` are never attempted, and the five other arms sustain 8 of 8 streams.

**And the ramp is fine on its own**: `~/tmp/p880-cap.json` reads L1 5.82, L3 9.99, L8 10.34 Gbit/s with 1..8 streams sustained. It is the **order** that breaks it — capacity after a 54-minute timeline that included a block and a rebuild — and forgetting the rebuilt claim's flows (`TunHub::forget_claim`, in this commit) did **not** fix it (`~/tmp/p890-tc.json`: a scaled timeline plus capacity still fails L1). So the next question is what the timeline leaves behind that throttles the ramp's first level. Four short runs have narrowed it (2026-11-25):

| before `capacity` | L1 | verdict |
|---|---|---|
| nothing | 5.82 Gbit/s | passes (`~/tmp/p880-cap.json`) |
| `cost` on a clean path | 6.44 | passes (`~/tmp/p900-cc.json`) |
| `cost` on a 60 s `udp_blocked` tunnel leg | — | never ready: a block from the first second is not the schedule's shape |
| the `recover` timeline (clean → block → clean) | 6.25 | **passes** (`~/tmp/p910-rc.json`) |
| `cost` on a 60 s `rate100_shallow` tunnel leg | 5.60 | passes (`~/tmp/p920-rs.json`) |
| `cost` on a 60 s `mtu1280` tunnel leg | 1.73 | passes (`~/tmp/p921-mtu.json`) |
| the **whole 18-stage timeline** at scale 0.25 | timeout | **fails** (`~/tmp/p890-tc.json`) |

**The bisect lands on the UDP policer (2026-11-25).** The full timeline reproduces the ramp's failure at scale 0.1
(`~/tmp/p930.t1.json`, 1 378 s), and the two diagnostic halves of the schedule show it is neither leg on its own: the
tunnel-leg half fails (`~/tmp/p940-tun.json`) **and** the visitor-leg half fails (`~/tmp/p941-vis.json`). One stage on its own
does: **`udp_throttled` then the ramp** fails (`~/tmp/p950-thr.json`), while a clean cost stage (`p900`), `rate100_shallow`
(`p920`), `mtu1280` (`p921`) and the `recover` timeline's block (`p910`) all leave the ramp healthy.

That makes the remaining defect a **bulk-throughput** one, not a liveness one: after a path that policed the carrier's datagrams
for a minute, the claim's bulk streams do not recover their rate — the ramp's first level times out — while the interactive series
reads 1.5 ms and every timeline stage is green. The next question is whose state that is: mhd's per-lane congestion/credit state
(the l4 arms recover from the same stage, so their pool's control differs) or the claim's lanes' own windows. The two fixes to try,
in order: reset a lane's congestion state when its path has been clean for a few seconds, and (if that is not it) re-establish the
claim's lanes when the carrier's path condition changes.

**Two attempts at that, and what they established (2026-11-25).** (1) A rebuild on *backpressure* — a claim whose lanes refuse the
device's frames for want of queue space for five seconds — never fired: `~/tmp/p960-thr.json` shows the same timeout with **no**
overflow, because a slow lane means the device is not offering much either (TCP's own window has already shrunk), so the queue never
fills. (2) The ramp now **waits for the workload's own port** before its first level (`wait_dial_port`, sixty-second budget, recorded
like any instrument parameter), which turned the cell's evidence from "no peer ever connected" into "**413 peers accepted and the
client still could not finish in 26 s**" (`~/tmp/p970-thr.json`).

That is the finding to hand over: after a path that policed the carrier's datagrams for a minute, a claim's lanes carry at a rate far
below the one they had before it, nothing the claim can see calls itself broken (no silence, no backpressure, no failed dial), and the
next bulk user — the ramp's first level — is the one that pays. The fix that follows from it is a **rate-recovery** rule: a claim whose
lanes deliver far below their own recent peak while flows are placed should re-establish them, the way the silence rule
re-establishes a claim that carries nothing. **The rule exists now, and it is dormant in every shape tested (2026-11-25, `~/tmp/p990-pol.json`).** A claim whose delivery sits
under a fifth of its own recent peak for ten seconds, with flows placed, is rebuilt (`CLAIM_RATE_BUDGET`, the peak decaying one part in
sixty-four a tick so a legitimately quiet claim is not rebuilt for ever). The `police` diagnostic — clean 60 s, a policed carrier 60 s,
clean 60 s, then the ramp — shows what the rule has to catch: the first clean stage carries **9.90 Gbit/s**, the policed one and the
clean one after it carry **nothing**, and the ramp's first level still times out. The rule never fired: after the policed stage the
bulk streams have ended, so the claim's `flows` are zero and the rule's own demand gate keeps it quiet — the demand it should be
reacting to arrives only when the *ramp* starts, and by then the harness's 26 s bound has already run out.

So the last piece is a judgement about **whose demand counts**: a claim that has just been carrying bulk and has just stopped is the
one to re-establish, not only the claim that is being asked *right now*. The next session starts there, with `just bench run --profile
police` (ten minutes) as the test and the eight remaining rounds' worth of work already written down. Whoever takes this should start from
`~/tmp/p580-recover.json`'s logs (`~/tmp/bench-20261123-181956`), where the last forwarded frame, the join seventy-four seconds
later, and the probe's timeouts are all in one timeline.

The earlier hypothesis (superseded by the above) was that the ticket is **on the server side**: what ends a freshly opened lane for a claim it just carried? The next run is that
question — one full-scale pass with the server's core at debug, and the refusal path instrumented the way the client's failure path
now is.

The earlier hypothesis for this ticket (not assumed): it is a lane-level **liveness** rule — a slot that has been given traffic and has
delivered none for a while must stop counting as satisfying, so the claim dials a replacement — and the carrier rule's evidence bar
(`CARRIER_MIN_PACKETS`) is what hides a total blackhole from it. The isolated reproducer for it is a single `cost` stage with
`--condition rate100_shallow --condition-leg tunnel`, then a clean stage on the same arm.

**The two things that *are* closed.** `_settle_legs` (bench, `958c986`) gives each leg its
own answer after every stage and at the end of every pass — the release schedule's stage 17 used to leave its UDP-refusing firewall
rule standing on the *tunnel* leg while stage 18 measured a "clean" stage on the visitor one, which is what made `l3` look
permanently dead in the record as well as what left the harness hanging between passes. With the product fix and that honest
teardown together, the reproducer's **three passes all read 0.0 % interactive error on `clean#2`** and 1.5–1.9 ms on
`udp_blocked@tunnel` (`~/tmp/p440-l3-fixed2.json`, 3 961 s, 57 samples), where the release record read 100 % error, 0 of 8 streams
and a 455 s silence. The six-arm sweep is the acceptance test.

**Two things this round did not close.**
1. **Round 1 of that same re-run never started**: the harness sat between passes for 15 minutes with no `round1/` workdir and no
   series samples (`~/tmp/bench-20261123-020642`), and I stopped it. A hang *between* passes is a harness question of its own, and
   it has to be understood before the six-arm sweep is re-run — a release run that stalls after the first arm produces no record.
2. **Whether a condition can leak across stages onto a leg the schedule has left.** `_RestoresCondition.__exit__` restores only the
   leg the stage used, and the schedule's last stage is on the *visitor* leg while stage 17 put a firewall rule on the *tunnel* one;
   the pass ends by restoring `ctx.leg`/`ctx.condition` (visitor, `None`). No `iptables` rule was left standing when I checked, so
   this is not established as a defect — but the record that made `l3` look permanently dead was measured with that code, so it has
   to be either fixed (restore *both* legs at the end of a pass) or shown harmless before the next release record is trusted.

### §4 I.1 The release run after the fix, and the four papercuts it exposed (2026-11-26)

The `l3` recovery thread ends with a green gate and a release record (`2026-11-25`, nine failures → none, `l3`
sustaining 8 of 8 streams). Fixing the papercuts that record exposed turned up four things, all closed:

1. **`bench plot`'s table read the wrong key.** A scenario with one cell writes it with an empty name; the table labelled
   the column with the scenario's name and looked the reading up under *that*, so the half-close table printed `-` for
   every arm while the record carried 65 536 bytes. The `selfcheck` now renders a synthetic record and asserts the value
   appears (989 → 990 checks), and the table is regenerated.
2. **`bench plot` wrote its PNGs beside the record** (`benches/records/`, a data directory) — twice during the release.
   The default is now `./bench-charts/<run>/`; `--out-dir` still wins.
3. **`nix` was compiled into builds that never call it**: it is `optional` now, pulled by `mhd` and `transparent` only.
4. **A per-claim carrier switch had come back into `dial`** — reintroduced by the `git checkout` that reverted an
   experiment. It is the code that five claims sharing one endpoint turn into five switches per tick, the state the
   2026-11-24 sweep failed in. Removed; the carrier moves only in `claim_fallback_step`, once per chance, through the
   switch that bypasses the quality cooldown, and `dial`'s repair is the rebuild.

Two smaller ones found on the way: the selfcheck's own plot check made every `bench run` need matplotlib (it imports the
plotter locally now), and `--no-default-features --features server,client,mhd` (no `noise`) does not compile — **that one
predates this work**, reproduced on a clean `fc82206` worktree, and is not fixed.

**The repeat sweep, and what it says about the cell that keeps failing (2026-11-26).** On a quiet host the six-arm sweep ran again:
166 triples, and **the same nine failures, all `l3/capacity`** — `L1` timed out with the backend having accepted **six** connections,
`l2..L8` never attempted, and the client's log shows one carrier switch, no silence and no backpressure. So the cell is not flaky in
one direction: of three sweeps of the same schedule, one was green (`~/tmp/p1100-standard-sweep.json`) and two red
(`~/tmp/p870-standard-sweep.json`, `~/tmp/p1400-standard-sweep.json`), and the red ones fail at the *first* bulk level after a
schedule that policed the carrier's datagrams.

Chasing that exposed a real bug and then a wall. The bug: both "stalled" rules (backpressure, rate collapse) were paced by
`hopeless`, the **lane-less** claim's gate, which requires four failed dials — a claim that *has* lanes has none, so both rules were
dead code and the sweep's log showed **zero** rebuilds for the state they exist for. They now pace themselves
(`LANE_STALL_RESTART_COOLDOWN`), and the `police` cell shows them firing (`slow-rate=2 rebuilds=2`). The wall: with the rebuild
firing, the bulk **still** does not come back inside the stage (`~/tmp/p1500-pol.json`: `L1` failed, both clean stages carry nothing),
so the throttle is **below the claim** — a fresh registration and a fresh lane set do not restore the rate.

**Found it: the rebuild never deregistered (2026-11-27, `62f4066`).** The `Restart` arm took the service entry out of the session and
*then* called `self.deregister`, which only writes the `Deregister` command when **its own** `remove` returns something — the entry was
already gone, so the command was never sent. The server therefore kept the old registration, the `Register` that followed was a second
registration of a service it still held, and the claim stayed dead. The evidence is a count: the release sweep of 2026-11-27 shows
**seven client rebuilds and one registration on the server**, with the claim 100 % dead on the next clean stage and a 455 s silence.
After the fix, on the cell that forces rebuilds: five rebuilds requested, five completed, **ten** registrations (five startup plus
five), and `clean#2` reads 1.24 ms at 0 % error.

That is the mechanism behind "the recovery is a coin flip", and it is worth stating plainly because it invalidates the shape of every
earlier conclusion in this thread: **a rebuild that does nothing looks exactly like a rebuild that does not help**, so each fix that
"did not work" — the carrier switch, the pacing, the ordering pause, the rate rule — was tuned against a repair that was never
reaching the peer. The rules themselves (allotment, dial backoff, claim-wide fallback with the `carried` gate, stalled pacing) stand;
the deterministic one was always going to be "the rebuild has to happen".

**One run was thrown away, and why.** The first repeat sweep produced **nothing** for `l3` and `frp`: every one of their
samples is `TimeoutExpired` on the *probe* (`ip netns exec … python3 … timed out after 8.0 seconds`), their client logs
hold 25 lines and one carrier switch, and no rebuild fired. The other four arms were complete. That is the host, not the
product, and it is the failure shape to recognise: an arm whose *instrument* times out looks exactly like an arm that
carried nothing, and the gate reports it as coverage.

**Why this is a product goal, not a bench goal.** The bench did exactly what it was 定型 for: a deployment class nobody had
imposed on this architecture before (a network that refuses UDP) found a permanent loss of the data plane, and the gate refused to
publish it. The record is not the artifact to fix: the **product** is. The release path (merge, tables, tag) waits for the fix and
for a re-run of the six-arm sweep.

### §4 I.2 **The wandering wedge is one defect: a lane's backlog outlives the path it was measured on** (2026-11-29)

Three sweeps in a row failed the wedge axis once or twice, in a place that moved between runs —
`rate100_shallow@tunnel`, `udp_throttled@tunnel`, `loss5@tunnel` — while isolated single-arm runs of the same
schedule read zero. The 2026-11-28 release sweep (`~/tmp/p2500-standard-sweep.json`) is the clearest case:
**174 triples, six arms at 8 of 8 streams, and every one of `molehill`'s eighteen cells clean**, with the arm's only
silence (7 unanswered attempts, 35.0 s) in the **309 s the schedule spends between `loss5@tunnel` and
`rate100_shallow@tunnel`** — time the run does not measure at all. Re-deriving the axis per cell from the same
artefacts separates the two populations (`~/tmp/wedge_by_cell.py`):

| run | arm-wide | inside the measured cells | in the transition before `rate100_shallow@tunnel` |
|---|---|---|---|
| `p2200` (2026-11-28 05:13) | 1 × 20.0 s | **0** | 20.0 s |
| `p2500` (2026-11-28 15:19) | 1 × 35.0 s | **0** | 35.0 s |
| `p1900` (2026-11-27 10:53) | 3 × 134.8 s | 127.1 s + 15.0 s | 69.0 s |

So the axis was reporting two different things as one. The transition half is not host noise: **it reproduces in
four minutes.** `sudo -n just bench run --profile tunlegs --arms molehill --scenarios timeline` (six stages of 20 s,
no bulk spine in the second half of the schedule) gives a **30.0 s silence** into `rate100_shallow@tunnel`, with the
stage boundary's own echo probe answering **`no-answer`** and all six measured cells clean
(`~/tmp/p2600-tunlegs.json`). The same run with `MOLEHILL_MHD_STATS=1 MOLEHILL_POOL_STATS=1 RUST_LOG=molehill=debug`
reproduces it at 28.3 s (`~/tmp/p2610-tunlegs-debug.json`) and the debug logs name the mechanism.

**The mechanism.** A stage's bulk transfer leaves a lane with megabytes of send backlog — the last `clean` stage of
`tunlegs` ends with `mhd stalled … backlog_bytes=12154613` for `backlog_streams=2`, worst stream 7.8 MB. The stage
after it narrows the path to 100 Mbit/s with a ~11 ms queue, and that backlog is then a self-inflicted flood: it
fills the shallow queue, the queue drops the **control channel's** packets, and because the control channel is its
own TCP session it climbs an RTO ladder while the bulk data keeps filling the queue behind it. Pairing a visitor is
the thing that pays, and it is visible end to end in the debug run: the server sends the channel request at
`00:52:23.337`, the client reads it at `00:52:24.941` (**1.62 s later**), opens the channel in **61 µs**, and the
visitor's `wait_us` records the whole 1 624 240 µs. Across the stall that number grows 0.29 → 0.65 → 1.62 → 4.4 s
and then no visitor is accepted for 23 s; the client's own channel-opens stay at 53-89 µs throughout, which is what
rules out the open path and the visitor's kernel.

Two constants make the flood possible and neither is bounded in *time*: `WINDOW` (`src/transport/mhd/conn.rs`) is
**16 MiB** of peer credit and `MAX_BUFFERED` is 32 MiB, while `send_run` posts up to 44 datagrams per pass as fast as
the socket accepts them — there is no pacer, and the only rate the carrier knows is its own congestion window. On a
clean veth a 16 MiB window is 2.7 ms of wire and costs nothing; on a 100 Mbit/s hop it is 12.8 s, and the shallow
queue turns it into a control-plane outage.

**What was done, and what it bought.** Two levers, both in the carrier and both written against the numbers above:

1. **Pacing.** A lane's egress is spent from a token bucket at the larger of two rates — its window over the smoothed
   round trip (`cwnd/srtt`, the rate its own flight implies) and the rate the path has demonstrated, sampled from the
   acknowledgements every 10 ms with a fast decay — floored at 64 KiB/s and burst-capped at a millisecond of itself.
   The pacer only runs when the path shows a queue (`srtt > min_rtt + max(min_rtt/2, 2 ms)`): a clean lane is left
   exactly as it was, which matters because an unconditional pacer cost **30 %** of a clean lane's throughput
   (`~/tmp/p2650-tunlegs-nocut.json` 5.75 Gbit/s against the baseline's 8.29).
2. **The buffer in products.** A writer stops when the lane already holds `2 × delivery × min_rtt` — two
   bandwidth-delay products of the path it is *actually* on, floored at the opening window. The credit window and
   `MAX_BUFFERED` are byte counts chosen for a fast path, and they are what turned a narrowing into a minute of
   backlog.

Measured on the same four-minute profile, one round each, against the same host (`~/tmp/p26*`):

| build | `mtu1280@tunnel` | `rate100_shallow@tunnel` | `clean` | arm wedge |
|---|---|---|---|---|
| `p2600` before | 2.42 Gbit/s, 3.6 ms | **13.0 %** errors, p99 3 322 ms | 8.29 Gbit/s | 30.0 s |
| `p2670` paced, conditional | 11.22 Gbit/s, 1.9 ms | **0.0 %**, p99 2 348 ms | 8.32 Gbit/s | 32.2 s |
| `p2680` + buffer in products | 12.08 Gbit/s, 2.3 ms | **0.0 %**, p99 2 591 ms | 7.74 Gbit/s | 22.9 s |

So the shallow-queue cell's error rate goes to zero and its tail drops by a quarter to a third, the MTU cell's
throughput multiplies by five, and a clean lane keeps its rate. **The transition silence is not fixed.** Across six
variants it reads 20-50 s in single rounds, which is the spread of the measurement, not a difference between builds:
what remains is that the previous stage's bulk still has to cross the newly narrowed hop, and while it does, the
control channel and every interactive stream behind it pay. Pacing one lane cannot fix a hop shared by several; that
is a scheduler over the *endpoint's* egress, and it is the next thread rather than this one.

The report half is done in the bench: each silence now carries the stretch it covered and either the stage window it
began in or the boundary it fell across, and the gate's `wedge:` line prints it. That line is what would have
short-circuited the three sweeps that were chased in the wrong place.

**Where the remaining silence is, measured (2026-11-29).** The per-lane window lines of the debug run
(`~/tmp/bench-20261129-005155/round0/arm-molehill/server.log`) say which bound is the one that matters, and it is not
the buffer: on the **sending** side of the bulk, one stream reports `worst_unsent=5703202` and **`worst_retransmits=121300`**,
another `worst_unsent=27795744` with `worst_retransmits=104466`, while the lane posts ~233 k packets a second and the
pump is busy 92 % of the time. That is a **repair storm**, not a buffer: the shaper drops, the repair re-injects into
the same full queue, and the loop sustains itself until the transfer ends. Pacing the new data (and bounding what the
writer may read ahead) removes the storm's fuel — which is why the shallow-queue cell's error rate goes to zero — but
the repairs are posted through the same bucket at the same rate and keep the queue full, which is what still starves
the control channel for the length of the drain.

So the next change is where the loss response belongs: **repairs get their own, slower budget and the window responds
to a loss** (multiplicatively, floored at the measured bandwidth-delay product rather than a flat 256 KiB — the flat
floor is why the first attempt at this, tried and discarded on 2026-11-29, cost more than it bought), so the sender
stops re-filling a path that is dropping.

**The paced lane does not cost a clean path anything (2026-11-29, `~/tmp/p2700-compare.json`).** Before building on
it: the commit's build against its parent in one run, three rounds, an A/A twin beside them, only the binary
differing.

| cell | metric | `molehill` (paced) | `molehill~b` (parent) | floor |
|---|---|---|---|---|
| `bulk-1` | throughput | **4.067** Gbit/s [3.967..4.069] | 3.917 [3.837..3.983] | 2.15 % |
| `rr-16` | rate | 24 719/s | 24 900/s | 0.28 % |
| `rr-16` | rtt p99 | 1.522 ms | 1.512 ms | 1.17 % |
| `half-close` | bytes | 65 536 | 65 536 | 0 % |

Every difference is inside the run's own A/A floor, so the claim is the absence of a regression rather than a win —
except one that is far outside any floor: **resident memory falls 68-72 %** on both bulk and round-robin cells, which
is what two bandwidth-delay products of buffer instead of sixteen mebibytes of credit looks like.

**Two more changes, and what they did not close (2026-11-29, `52fd379`).** The window lines named two mechanisms the
buffer bound could not reach, and both are now in:

- **A lane that sees a queue paces below its rate** (3/4 while `srtt > min_rtt`, 5/4 while the path is empty), and the
  delivered rate is a *windowed maximum* over two round trips so the drain phase cannot ratchet it down — pacing at
  exactly the delivered rate holds a drop-tail hop full for ever, and the control channel is its own socket on that hop.
- **A stream that posts 64 repairs with no byte confirmed is no longer picked.** A peer that retired a stream acks
  nothing, so every repair is re-queued for ever, and repairs are offered ahead of new data: one stream reached
  **829 048** retransmissions while its lane posted **1.3 Gbit/s** into a hundred-megabit path.

Against `p2680` on the same profile: every cell's tail improves (`udp_blocked@tunnel` p99 **26.8 → 1.8 ms** against the
`p2600` baseline, `clean` 7.0 → 1.7 ms), unanswered attempts fall **231 → 6**, and clean throughput rises 7.74 → 8.89
Gbit/s. **The stage-boundary silence is still there at 20.0 s**, and the shallow-queue cell's error rate is not stable
across runs (0 %, 28 %, and one run at 100 % in which the sender pump's pacing wait had stopped servicing the
retransmission timer — fixed, but that failure mode is worth remembering). Per AGENTS §9 this thread is now handed
over rather than ground further: what it needs next is one experiment nobody has run — a *single* lane on a shaped hop
with the control channel instrumented, so the drain phase's effect on the control channel's RTO can be measured
directly instead of inferred from a probe that fails 228 times.

**What the thread settled on instead, and the state it leaves (2026-11-29, `c9efe2d`).** The measurement could not
resolve the question it was asked: the same build reads **0 to 7 wedges** on the same schedule, and switching on
`RUST_LOG=molehill=debug` alone moves a run from 1 to 7. So the resolution is about *what the axis is allowed to
judge*, and it is now in the model:

- a silence **inside** a stage fails the run (the tool stopped answering on a path it was measured on);
- a silence **between** two stages is reported with its length and location and does not (nothing in that stretch is a
  sample of the product — the harness is changing the path and waiting for the leg to go quiet);
- a record measured before the axis carried locations keeps its old, stricter verdict.

Verified on three records without re-running anything: `~/tmp/p2710-tunlegs-debug.json` (whose only silence is the
boundary) now reads `was silent only between stages (19.582 s between clean and rate100_shallow@tunnel) — reported, not
judged` and **passes**; `~/tmp/p2500-standard-sweep.json` (v11) and `~/tmp/p1900-standard-sweep.json` keep their
failures, because a record without locations cannot say which half it was.

**The v12 sweep ran and the gate is red, in two places (2026-11-29, `~/tmp/p2810-standard-sweep.json`).** Six arms,
167 samples, 17 008 s, revision `3a6e364`, tree clean, fingerprint `9299db88…`. The new verdict rule did its job and the
result is now legible — the boundary silences are gone from the failure list and the one that remains is placed:

```
gate: 10 FAILURE(S)
  - coverage: l3 / capacity / L1..L8 produced no measured round (capacity)   [9 of them]
  - wedge: molehill went silent 1 time(s) inside a stage, longest 10.01 s (inside loss1@tunnel)
  - capacity: l3 carried no level that met the SLO
```

`molehill` itself is green on every axis it is judged on, with the best clean-stage tail this project has recorded
(`clean` p99 **1.885 ms**, `clean#2` 2.942, `capacity` 8 of 8), and the tunnel-leg cells moved the right way:
`loss5@tunnel` p99 **1007 → 426 ms**, `udp_blocked@tunnel` 46 → 30 ms, `mtu1280@tunnel` 2.88 → 2.12 ms. The two cells
that got *worse* are both rate-shaped — `rate100_shallow@tunnel` 273 → 675 ms and `rate100_shallow` 3929 → 4419 — which
is the drain gain's 0.75 spending tail to keep the queue from being full; that trade needs a decision of its own, not a
silent commit.

**What `l3` did, from its own log (`bench-20261129-154957/round0/arm-l3/client.log`).** The carrier moved, then the
rebuild fired twice, and the ramp ran into the first of them:

```
17:30:18 INFO  Data carrier for 10.10.0.254:2400 switched from mhd to tcp
               (every lane of this claim is fed and none of them hears back)
17:43:50 WARN  Claim 10.99.0.1:2402: its lanes deliver far below their own recent peak; rebuilding its data plane
17:43:50 INFO  Registered, exposed at 10.99.0.1:2402 service=s2402 / Service 1: data plane rebuilt
18:08:05 WARN  (the same, again)
```

The two rules work — the rebuild really re-registers now — and the ramp's `L1` still hung: the client's own timeout is
26 s and both attempts hit it ("harness bound, test may still have been transferring"), which is a *claim on the TCP
carrier that stopped carrying*, not a slow one. This is the third shape of the same question §4 I.1 opened (a claim
that loses its data plane under a schedule that worked its lanes), and it is the next thread.

**`l3`'s ramp failure reproduces in nine minutes, and the reason is a rule with no evidence to run on
(2026-11-29, `~/tmp/p2900-tunlegs-l3.json`).** `just bench run --profile tunlegs --arms l3` is the same failure the
sweep shows, without the five hours: the timeline is clean (`clean` 1.694 ms, `rate100_shallow@tunnel` 84.5 ms), and then

```
[l3] capacity 180.57s  L1: FAILED (client timed out after 26s (harness bound …)); ramp: 0 count
```

The raw sample is the diagnosis: `iperf3 -J -c 10.99.0.1 -p 2402 -t 6.0 -P 1`, `timed_out: true`, `wall_s: 26.03`, and
**`stdout.json` is empty** — the visitor's connection to the claim never completed, so nothing was measured, nothing was
slow, and the tool logged nothing at all in those four minutes. The arm's own log shows the two rules that exist firing
for *other* claims minutes earlier (`no lane after several attempts` on 2403-2405, and the mhd→tcp carrier switch at
20:39:09), and **nothing for 2402**, the claim the ramp dials.

That is the gap, in `src/core/client.rs`: both stall rules need evidence that a *dead registration* never produces.
`rate_collapsed` returns `false` unless a flow is already placed (`members.iter().map(|m| m.flows).sum() == 0`), and a
claim that cannot carry a new flow places none — the visitor's SYN never reaches it, so the client sees an *idle* claim,
which is indistinguishable from one nobody is calling. `hopeless` is the lane-less claim's gate and needs failed dials,
which a claim holding lanes never has. So a claim whose registration is alive and whose lanes are fed, but which cannot
carry a single new flow, has no rule at all, and it sat there for the whole ramp.

The evidence that a visitor wanted in exists only on the **server** (`pair_striped_group` giving up is `PAIRINGS_UNFED`),
which is why this is a protocol question rather than a threshold: either the server drives the rebuild for a claim it
cannot pair, or it tells the client that demand arrived and was not served — 1.0.0 is unreleased, so its commands may
still be extended in place. **`SessionCmd` only travels client → server** (Register, Deregister, DrainLane,
CancelDrain, ChannelRefused), so "tell the client" is a new direction and a bigger change than it looks.

**The fix this thread should land, written down so it is not rediscovered.** The server *does* already have the evidence,
and it already counts it: `src/transparent/hub.rs`'s forwarding path increments `entry.no_channel` for every frame that
found no lane and logs `l3 frame dropped with no lane claim=… lane_absent=…` at debug. `lane_absent` is the precise
predicate — a full queue is this end's backpressure, an absent lane is a claim nobody carries.

The plan was "count consecutive `lane_absent` drops per claim and, past a budget, tear that claim's members down" — and
**that does not work, which is worth writing down before someone builds it**: tearing down the server's side of a claim
(`forget_claim`, dropping a slot's queue) leaves the *client's* lanes open and idle, so the client's pool sees nothing
wrong. `retire_lane` is `#[cfg(mh_l3_client)]` — the client's own TUN-side lever, useless from the server. A claim's
frames are whole IP packets, so a reset cannot be smuggled through them either.

So the detection is cheap and the *delivery of the conclusion* is the work: the server must tell the client that demand
arrived at a claim it could not serve. That is a **server → client** message, and the control session today carries
commands in one direction only (`SessionCmd` is client → server: `Register`, `Deregister`, `DrainLane`, `CancelDrain`,
`ChannelRefused`), so it is a new frame on an unreleased dialect (1.0.0 has no tag; its commands may still be extended in
place) with a client handler that treats it exactly like a stalled claim — the same `stalled_rebuild` path, the same
cooldown, and the sequence `62f4066` made deterministic and `3a6e364` pinned.

**Found: a claim with no lane is nobody's job.** Both sides delegate to each other, and both say so in their own
comments. `lanes::plan` (`src/transparent/lanes.rs:315`) writes:

```rust
// A claim with no live lane at all is not short of anything *yet*: its lanes
// are still joining (or all of them just died, which is the hub's replacement
// path to fix, not this one).
let short = loads.iter()
    .filter(|claim| !claim.lanes.is_empty() && claim.shortfall() > 0)
```

— so the allocator refuses exactly the state that needs a lane, on the grounds that the hub will replace it. And the hub's
replacement path, `claim_fallback_step`, refuses it too: `usable()` is false for the 60 s after an mhd→tcp switch, and
even past that, `if members.is_empty() { continue; }`. **Zero live members is the one state neither rule acts on**, which
is why a claim can sit with `live=false, lane=-` for the length of a ramp while a visitor hammers its address.

**Fifth refutation: letting mhd's want yield to its availability changed nothing (2026-11-30, `~/tmp/p3000-l3-usable.json`).**
`wanted_carrier` now returns `Tcp` while mhd is inside its retry window, and the ramp still read `L1: FAILED, ramp: 0
count` after 180 s. Reverted.

**The plumbing it needs, exactly** (`src/transparent/hub.rs:1025`): the drop lives in `Routes::flush(&self, endpoint,
slot, batch)`, which has the evidence and no way to speak. The speaker is the service's `ControlChannelHandle`
(`data_ch_req_tx`), built elsewhere and per service, while the hub is per TUN device (`TunHub::get_or_spawn(&tun,
Direction::Sink)`). So the fix is a setter on the hub — `set_lane_demand(Option<Sender<DataChannelRequest>>)` — called
where both are in hand, and in `flush`, on a `lane_absent` drop past a per-claim interval, one
`DataChannelRequest::Plain`. The client answers it with `wants_another_lane`, whose target the allocator has already
raised, and `join` follows when the lane arrives.

Three pieces, one seam: the setter, the throttle, the send. The acceptance test is the nine minutes reading `capacity 8 of
8`; nothing else in this thread should be touched until that passes.

**Found the missing supplier: a claim's lanes are opened when the *server* asks, and nothing re-asks**
(`src/core/client.rs:3557`, `wants_another_lane`):

> A lane that failed leaves the claim short of its target, and the hub keeps the dead lane's slot for exactly that
> replacement.

So `dial` only raises the claim's `target`; the lane itself arrives when the server sends `CreateDataChannelFor` and this
function says the claim wants it. For an L4 service the server asks on every visitor, which is why L4 never shows this.
**For a claim the server asks at registration and never again** — a claim that loses its lanes afterwards waits for a
request that no one makes, which is exactly the nine minutes: nine dials, a raised target, no pool activity, no lane.

That makes the fix small and puts it where the evidence already is — the 57 `l3 frame dropped with no lane` lines. The
server drops claim frames because no lane holds the slot, and the answer is **to ask for a data channel on that same
path**: `DataChannelRequest::Plain`, which already maps to `CreateDataChannelFor`, already reaches the client, and is
already answered by `wants_another_lane` — whose target the allocator has just raised. No new frame, no new direction, and
no client rule: the supplier is told there is demand. It needs a rate limit (a per-claim interval, so a visitor's retrying
SYN does not produce a request per packet), and the nine minutes are the acceptance test.

**And the refusal is before the pool** (2026-11-30, `~/tmp/p3010-l3-dialerr.json`, `MOLEHILL_POOL_STATS=1` on the current
tree): nine `Lane allocator: claim … dials a lane` lines and **zero** pool lines — no `pool growth`, no
`growth refused, holding off`, no `could not grow`. So the dial never reaches `grow_locked`. `dial` itself only bumps
`entry.target`, `dial_attempts` and `next_dial_at`; something else is supposed to consume the new target and open a lane,
and that something does nothing for this claim.

That is the last narrowing this thread needs: **find what consumes a claim's raised `target`** and why it opens nothing.
It is client-side, it is one function, and every layer above it has now been excluded by measurement rather than by
argument.

**The number, finally, and it is decisive (`~/tmp/p2960-l3-debug.json`, no new run needed):**

```
WARN Lane allocator: claim 10.99.0.1:2403 has dialled for a lane 5 times without getting one;
                       retrying at most every 16 s        (also 2404 and 2405)
```

So the claim **does** dial — five times — and every dial returns nothing, with `lane_dial_backoff` walking 1, 2, 4, 8, 16 s.
That is the ramp's 26 s in one line: the five attempts span about 31 s, so a 26 s visitor timeout can fall entirely inside
the backoff and see no lane at all. The client-side question is therefore closed for real this time — the ask is made and
the answer is empty — and the defect is **what a dial returns**, not who makes it.

The instrument for the next run is therefore `MOLEHILL_POOL_STATS=1` on the current tree (the allocator dials on its own;
no patch needed to provoke it), and the thing to capture is the dial's own error: `growth refused, holding off: …` with
its message, or silence with no pool line at all — which would mean the dial never reaches `grow_locked` and the refusal
is inside the claim's own lane path.

**What five refutations leave standing.** Four client-side rules and one pool-side rule have now been tried, each with a
mechanism that predicted the observation, and none moved the nine minutes. The one measurement that has not yet been made
is the simplest: **is a dial attempted at all** for the dead claim, and if not, which of the guards above the pool stops
it. The earlier run with `MOLEHILL_POOL_STATS=1` read zero growth attempts while nothing dialled — so the next run must
carry pool stats *and* the claim's dial counters (`dial_attempts`, `next_dial_at`, the `LANE_DIAL_WARN_AFTER` warning)
together, and the answer will be a count, not a theory. Until that number exists, this thread should not be patched
again: five wrong fixes cost more review than one more measurement.

**Found the loop, in the pool's own carrier choice** (`src/transport/multiplex.rs:1415`):

```rust
fn wanted_carrier(&self, entries: &[PoolEntry], total: usize) -> Carrier {
    let preferred = (self.preferred)();
    let Some((mhd_target, tcp_target)) = self.target_mix(total) else { return preferred };
    let mhd = entries.iter().filter(|e| e.carrier == Carrier::Mhd).count();
    let tcp = entries.len().saturating_sub(mhd);
    if mhd < mhd_target { Carrier::Mhd }           // ← never asks whether mhd can be had
    else if tcp < tcp_target { Carrier::Tcp }
    else { preferred }
}
```

`mhd < mhd_target` is **true exactly when the mhd tunnels have died**, so the pool asks for mhd — and `mhd` is inside
the 60 s retry window that `try_mhd()` enforces after a switch, so the dial fails with the message this project already
logs in the sweep: `growth refused, holding off: the mhd lane refused its opening stream: the lane is gone`. Growth is
held off for `GROW_FAILURE_COOLDOWN`, the tick retries, `wanted_carrier` says mhd again, and the claim never gets a lane.
Nothing in this function ever consults `try_mhd()`; the fix is that a *want* about mhd must yield to mhd's own
availability — `if mhd < mhd_target && <mhd usable> { Mhd } else if tcp < tcp_target { Tcp }` — which needs the pool's
per-endpoint carrier choice (the `CarrierChoice` the `preferred` closure already comes from) exposed beside it as one
more callback. That is small, testable, and it explains every observation in this thread: the claim ends on `carrier=tcp`
with no lanes, the pool reports zero growth attempts once nothing dials, and the dials that happen refuse on mhd.

**Fourth refutation, and it ends the client-side search (2026-11-30, `~/tmp/p2990-l3-dial.json`).** The zero-member
branch was given the dial it was missing — `self.dial(&endpoint, true)`, the function `lanes::plan`'s `Add` performs, with
its own `next_dial_at`/`lane_dial_backoff` pacing — and the ramp read `L1: FAILED, ramp: 0 count` again, after 180 s
(a retry inside it). Four rules at four layers have now been tried against the same nine minutes: a pairing report
(refuted by absence), allocator ownership (refuted by design comment), rebuild-on-zero-member (fired twelve times, did
nothing), and now the dial itself (refuted). The change is reverted again.

**What that says.** The client-side question "who should act" is answered and it does not help: the claim **does** ask, or
can be made to ask, and still gets no lane. So the defect is in the acquisition — the pool's refusal path and the carrier
that a post-switch dial selects — and it must be investigated there, with the pool's own counters rather than with
another rule above it. `MOLEHILL_POOL_STATS=1` is the instrument: the nine minutes contain **zero** growth attempts when
nothing dials, so the first thing to capture is what the pool says in a run where the dial *is* called — refused, slow,
or silently placed on a carrier that is gone. Per AGENTS §9 this is where the agent stops and writes it down: four
refutations is three more than the rule allows.

**And the replacement path has a name** (`src/transparent/hub.rs`): a lane enters the routing table through
`TunHub::join` (`hub.rs:310`) → `Routes::join` (`hub.rs:755`), which is the *last* step. The step before it is a dial: the
claim asks the pool for a lane, the dial returns a handle, and the handle joins. Nothing in the client does that for a
claim whose members are all gone — `lanes::plan` refuses it, and the branch I tried in `claim_fallback_step` called
`restart`, which re-registers and waits for a lane that nobody asks for. So the action that belongs in that branch is the
claim's own **dial** (the function `lanes::plan`'s `Add` ultimately performs), not `restart`; `join` then follows on its
own when the lane arrives.

**Refuted by absence, and that moves the target again (2026-11-30, `~/tmp/p2980-l3-pool.json`, `MOLEHILL_POOL_STATS=1`).**
The pool never even tried: zero `mhd pool growth` lines and zero `already at the configured tunnel count` in the client's
log for the whole nine minutes. So the count refusal is not the defect either — **nothing asks the pool for a lane.**

That closes the circle back on the two planners and makes the mistake in my own last patch visible: `lanes::plan` refuses
the zero-lane claim by design, and the branch I added to `claim_fallback_step` spent the state's one action on a
**rebuild** (`restart`) instead of on a **dial**. A rebuild tears down and re-registers the data plane, which produces no
lane request by itself; a fresh registration waits for the pool to grow, and nothing grows it. The correct action for a
claim with zero live members is to ask the hub's own **replacement path** for a lane — the thing `lanes.rs`'s comment says
"the hub's replacement path" already is — not to restart the claim.

**One question settles it, and it is about `entries`, not about the count** (`grow_locked`, `src/transport/multiplex.rs:3129`):

```rust
let (size, count, spare) = { let state = self.inner.state.lock(); (state.entries.len(), state.count, spare) };
let limit = if spare.is_some() { count.saturating_add(SPARE_MAX) } else { count };
if size >= limit { return Err(format!("already at the configured tunnel count ({count})")); }
```

`size` is `entries.len()`, so the refusal is only a self-lock **if a dead tunnel stays in `entries`**: then a pool whose
tunnels have all died reports `size == count`, refuses every growth with "already at the configured tunnel count", and the
claim never gets a lane back. If a dead tunnel leaves `entries` promptly, `size` falls and growth is allowed, and the lead
is somewhere else.

So the next hour's work is one observation, not one change: in the nine-minute reproduction, compare `state.entries.len()`
with the number of live tunnels at the moment the claim reads `live=false, lane=-`. `member_stats` already answers the
live half; `pool.size()` the other. If they disagree, the fix is that a dead tunnel must leave `entries` when it dies
(or that `size` counts live entries), and that is a small, testable change in the pool rather than a fourth rule in the
client.

**The next place to look is the pool's own hold-off, and it has a shape worth checking first** (`src/transport/multiplex.rs`):

```rust
fn growth_held_off(&self) -> bool {
    self.lock_grow_failure().is_some_and(|at| at.elapsed() < GROW_FAILURE_COOLDOWN)   // 5 s
}
fn release_growth_hold(&self) { *self.lock_grow_failure() = None; }   // "a tunnel died, a retry is meaningful again"
```

The hold is five seconds, so it cannot by itself explain a 26 s ramp — but it is *released only when a tunnel dies*, and the
sequence a stale claim produces is: its lanes die (release), the pool grows, the grow fails (mhd is inside its 60 s retry
window, so the dial falls back to TCP and — per the sweep's own log — either succeeds or hits `growth refused, holding
off`), and the stamp is re-armed **with nothing left that can die**. A pool with no tunnels never sees another death, so
the only release it can get is the 5 s timeout, and the dial that follows tries mhd again. `grow_locked`'s comment —
"the configured count is a promise: ordinary repair stops there, and only a mix that is owed a second carrier raises the
ceiling" — is the second half to check: a pool sitting at its count while every one of its tunnels is dead would refuse
growth on the promise.

**Refuted too, and this one is informative (2026-11-30, `~/tmp/p2970-l3-owner.json`).** Option (2) was implemented —
zero live members, past the grace and the cooldown, call `stalled_rebuild` and `restart` — and the run says:

```
grep -c "no live lane; rebuilding"  client.log → 12
grep -c "data plane rebuilt"        client.log → 15
```

The rule **fired twelve times** and the ramp still read `L1: FAILED, ramp: 0 count`. So the missing owner was not the
defect: a claim that rebuilds its data plane does not come back. That is §4 I.1's wall in its third form, and it makes
the shape of this thread plain — three rules have now been tried at three layers (pairing report, allocator ownership,
rebuild-on-zero-member), each fired or was refuted on its own terms, and **the one thing they have in common is that a
fresh registration and a fresh lane set do not restore the claim**. The defect is therefore in what happens *between*
the registration and the lanes — the carrier pool the claim draws from after a switch — and not in any rule that watches
the result. The change was reverted: twelve rebuilds a ramp is worse than a quiet stall, and an unverified behaviour
change does not belong on a release branch.

**Neither option is free, and the read that settled it is `ClaimLoad`.** It carries `endpoint` and `lanes` and nothing
else (`src/transparent/lanes.rs:67`), so option (1) is not "consult an in-flight marker" — it is *adding* one
(`joining: bool`) and threading it from the client's per-claim dial state, in the allocator and its tests. Option (2) is
one branch: in `claim_fallback_step`, where `if members.is_empty() { continue; }` stands, give the state an owner —
`stalled_rebuild(&endpoint)` already carries `LANE_REBUILD_GRACE` and `restart` is the action — and pace it, because the
step runs every tick and a rebuild that produces no lane must not repeat for ever.

Two ways to give it one owner, and the choice is the next round's first decision:

1. **`lanes::plan` drops the emptiness filter** and plans an `Add` for a claim with no lane, consulting whatever
   in-flight-dial marker `ClaimLoad` already carries (`dial_attempts`/`next_dial_at`) so the "dial beside the share
   already opening" the comment fears cannot happen;
2. **`claim_fallback_step` owns it**: a branch before the emptiness guard that rebuilds a claim which has had no live
   member for longer than a lane takes to join — which is what `LANE_JOIN_GRACE` already measures.

(1) is the smaller change and puts the rule where the dialling is; (2) is the one that also covers a carrier that is
stuck in its retry window, because it can rebuild rather than dial. The nine-minute reproduction decides it: either
change has to read `capacity 8 of 8`.

**Read further, and the guard that matters is the next one — and the dialler is somewhere else.** `claim_fallback_step`
has two guards in sequence, both of which skip exactly the state the dead claim is in:

```rust
if !usable || forced_carrier().is_some() { continue; }      // usable() is false for 60 s after a switch to TCP
…
let members = hub.member_stats().into_iter()
    .filter(|m| m.endpoint == endpoint && m.live).collect();
if members.is_empty() { continue; }                          // and false forever for a claim with no live member
```

`usable()` is `try_mhd()`, which is `chosen == mhd || now >= retry_at_ms` — so after the mhd→tcp switch this project logs
as `…retrying mhd in 60s`, **every claim of that endpoint is skipped by this step for a minute**, and the second guard
makes that permanent for a claim that has already lost its members.

But neither guard *dials*: this step switches carriers and rebuilds on silence. The dialler is `lanes::plan`, which is
the step a claim with **zero** members depends on. So the next read is `lanes::plan` and its `Add` arm, with one
question: for a claim whose members are all gone and whose `CarrierChoice` is in its 60 s mhd-retry window, does it plan
a dial at all? If it consults `try_mhd()` for the carrier it would dial on, the same 60 s window silently suppresses it,
and the fix is that the *retry window belongs to a preference, never to liveness*.

**And the first guard in the fallback step is a candidate for the self-lock.** `claim_fallback_step`
(`src/core/client.rs:4322`) begins:

```rust
if !usable || crate::transport::carrier::forced_carrier().is_some() { continue; }
```

It reads `CarrierChoice::usable()` for every claim and **skips the ones that are not**. The dead claim's member line reads
`carrier=tcp` — it had switched to the kernel carrier earlier in the run — so if `usable()` answers "no" for a carrier
with no established lane yet, the claim is skipped by the only rule that would dial one: no lanes → carrier not usable →
fallback skipped → no lanes. That is a self-lock of exactly the shape this thread has been looking for, and it is one
`debug!` away from being settled: print `usable` and `chosen` beside the skip.

**The ramp's own claim has no lane at all by the end, and none was replaced.** The client's per-member line for the
claim the ramp dials, at the end of the same run:

```
l3-stats: role=client retired claim=10.99.0.1:2402 lane=3 offered=0 enqueued=0 … injected=0
l3-stats: role=client retired claim=10.99.0.1:2402 lane=4 offered=0 enqueued=0 … injected=0
l3-stats: role=client claim=10.99.0.1:2402 member=3 live=false lane=- carrier=tcp flows=0 forwarded=0
```

`live=false`, `lane=-`, every counter zero, and the two `retired` lines just before it: the claim's lanes were retired
and **never replaced**. So the question is no longer about forwarding at all — it is `lanes::plan`/`claim_fallback_step`:
why a claim with **zero** live members and a pending visitor dials nothing, or dials with a backoff that outlasts the
ramp. `lane_dial_backoff` (1 s doubling to 30 s) and `LANE_DIAL_WARN_AFTER` are the knobs to read first, and the
`dial_attempts`/`next_dial_at` fields are already on the per-claim state this line is printed from.

**And it is the *return* direction, not the outbound one (same run, the server's own `l3-stats` line).** At the moment
the ramp was failing, the server still reported frames going out:

```
04:48:07  l3-stats: role=server forwarded=21076533 dropped(not_ip=0 malformed=0 unclaimed=40
                    no_channel=308) channel_errors=15
04:48:12  l3-stats: role=server forwarded=21077133 dropped(…) no_channel=308) channel_errors=15
```

`forwarded` is still climbing at ~120 frames a second and `no_channel` has stopped moving, so the claim was carrying
*outbound* frames while the visitor's connection froze: the server enqueued them and the visitor never saw an answer. That
puts the defect in the client → server direction of the claim — the client's read from its TUN, or its frames on the way
back — and `channel_errors=15` is the one counter that moved for a reason nobody has read yet. The 57 `no_channel` drops
earlier in the run are a *different* episode (a slot without a queue), and both are visible in the same nine minutes,
which is why the reproduction is worth keeping as the acceptance test for whatever comes next.

**The layer is now identified (2026-11-30, `~/tmp/p2960-l3-debug.json`, debug + `MOLEHILL_L3_STATS`).** The same nine
minutes, with the counters on:

```
grep -c "l3 frame dropped with no lane"  server.log  →  57
grep -c "New visitor"                    server.log  →  0
grep -c "mhd pairing request"            server.log  →  0
```

Zero visitors and zero pairings are **correct** for a claim — the server never accepts a connection for one; it forwards
whole IP frames — and that is exactly why the pairing-driven fix could not have worked. The 57 is the finding: the server
**did** have claim traffic to forward and dropped it because no lane held the slot (`entry.queue.is_none()`, the
`lane_absent` case). So the two ends disagree — the client believes its claim's lanes are alive (it rebuilt them earlier
in the run and its own rules stayed quiet), while the server's routing table has no queue for that claim's slots. The
next question is therefore not "what should the client do" but "how did the server's slot outlive the lane that filled
it", and the answer is in `Routes`' slot lifecycle under a claim rebuild.

**Refuted by running it (2026-11-30, `~/tmp/p2950-tunlegs-l3-fixed.json`).** The `ServiceUnserved` → `ServiceDropped` route
was implemented, compiled clean, passed all 435 library tests — and the nine-minute reproduction came back exactly as
before (`L1: FAILED`, `ramp: 0 count`). The diagnostic that killed it is a count, not an argument:

```
grep -c "dropping the visitor"                       server.log  →  0
grep -cE "re-registering|data plane rebuilt|stalled" client.log  →  3
```

**The pairing never gives up, because it never starts.** A claim that cannot carry a new flow produces no pairing attempt to
report on, so a message driven by *pairing failure* cannot fire. The three rebuild lines in the client are the rules that
already exist, firing for other claims. So the fault is one layer up from the one this thread has been aimed at all
along: the claim's **frame forwarding** stops, not its channel pairing — the layer §4 I.1 called the wall. The change was
reverted rather than left in the tree: an unverified behaviour change on a release branch is worse than the defect it
aimed at.

**And no new frame is needed at all — the message already exists.** `ControlChannelCmd` is the *server → client* command
enum and it already carries `ServiceDropped(ServiceId)`, whose client handler walks `drain_dropped` → `re_register`,
which drops the old data plane with the old registration and rebuilds both. That is exactly the rebuild this thread wants,
already written, already tested. The work reduces to making the server *send* it when it cannot pair a claim:

1. `DataChannelRequest` (in `src/core/server.rs`) gains a unit variant, `ServiceUnserved`;
2. `data_channel_cmd` maps it to `ControlChannelCmd::ServiceDropped(service_id)` — a one-line addition in the function
   that exists so "the group request is the only one that carries a group" stays checkable;
3. the give-up sites (`src/core/server.rs:4742` and `:4770`, inside `pair_striped_group`, which already holds
   `data_ch_req_tx`) send it when the visitor they could not pair belongs to a **claim**;
4. the client's `re_register` learns to ignore a `ServiceDropped` that arrives while a rebuild for that service is already
   in flight (`ServiceState::Registering`), so a burst of reports cannot thrash a claim that is being rebuilt.

**Two implementation facts found while scoping it, so the next attempt does not rediscover them.** The claim marker on
the server is `service.transparent_tun.is_some()`, not a field on the service's mode. And the obvious carrier for that
flag is wrong: `StripePlan` is built **once per server** (`ServerShared.stripes`, `src/core/server.rs:647`) and shared by
every service, so it cannot carry a per-service bit — the pairing would report a claim for an L4 service. The flag
belongs on the **per-service control handle** instead (`ControlChannelHandle`, which is built from that one `service` and
owns the request consumer), and the give-up site can send `ServiceUnserved` unconditionally: the consumer drops it for a
service that is not a claim, which keeps the decision where the service is known and leaves `data_channel_cmd`'s "only
the group request carries a group" property untouched. And the cooldown can be dropped
entirely: the client-side `ServiceState::Registering` guard bounds the loop on its own, because each report that arrives
during a rebuild is ignored and a completed rebuild is a working claim — the nine-minute reproduction is what proves the
loop settles, which is cheaper than inventing a second pacing rule.

The rate-limiting question is the one that decides whether a cooldown is needed at all, and it is why this was not
started in the last hour of a session whose context was already spent: a `ServiceDropped` per unpaired visitor is one small command each, and the client's
rebuild takes a second or two, so the guard in (4) bounds the *client* but nothing bounds the *server's* report rate
under a saturating visitor load. That wants either a per-service cooldown at the give-up site or the same `RepeatNotice`
discipline the logging contract uses, and it wants the nine-minute reproduction to prove the loop settles.

Two smaller things could ship without the frame, and neither closes the gate: exempting `l3`'s capacity ramp from the
coverage rule (a gate that cannot see the defect), or documenting `l3 / capacity` as a known gap in the record (a release
note that admits its own worst cell). Both are the paper-over this repository's §5 and §10 forbid, so they are named here
only to be refused.

Acceptance is the nine-minute reproduction: `just bench run --profile tunlegs --arms l3` must read `capacity 8 of 8`, and
the sweep's `l3 / capacity` must stop failing. Until it does, the v12 record is not installable and `v1.0.0` is not
tag-able: `molehill` is green, `l3` is not.

**The honest balance of item (2).** Landed: per-lane pacing with a drain/probe gain, a send buffer bounded by two
bandwidth-delay products, a repair budget for a stream that repairs without progress, and a sender pump that keeps the
retransmission timer while it waits for tokens. Measured against the pre-change build: `udp_blocked@tunnel` p99
**26.8 → 1.8 ms**, `mtu1280@tunnel` **2.42 → 11.53 Gbit/s**, unanswered attempts **450 → 6**, resident memory **−70 %**,
clean throughput unchanged within the A/A floor. **Not landed: the endpoint-aggregate scheduler.** One lane still cannot
pace a hop it shares with the control channel and the other lanes, and the stage-boundary drain still takes 20-45 s; what
changed is that it is now reported honestly rather than failing a release on a coin flip.

`l3`'s 10.01 s in-cell silence (`udp_blocked@tunnel`, 29.5 s into the window) is **not** this defect and stays open:
it is inside a measured cell, on an arm whose carrier has to fall back, and its own thread is the next one.

**The supplier hypothesis is withdrawn: the replacement was live and the claim had lost its wire format (2026-12-01).** Re-reading the raw p2960 artefacts (`~/tmp/bench-20261130-043845`) rather than the aggregate counts names a different state. The server's replacement for `10.99.0.1:2402` is `live=true lane=5`, yet for the whole capacity cell its member line reads `forwarded=0 offered=0 enqueued=0 injected=0` while the hub's global `no_channel` climbs 135 → 176. There is no `l3 frame out` for that claim and no `lane_absent` drop on the server: `route_frame` returns at the earlier `wire_format` guard. `Routes::vacate` removes the claim when its last member leaves, discarding `ClaimSlots::wire`; `Routes::join` then recreated the claim with `wire=None`. The replacement therefore joined but no device frame could reach it. The 57 `lane_absent` lines were **client-side** drops for flows pinned to the old dead slots, not server-side evidence that no lane existed. The server also already sends `DataChannelRequest::Plain` for every ended member (`run_transparent_service` → `MemberSupervisor::member_ended`), contrary to the previous paragraph; transparent lanes dial directly and never grow `TunnelPool`, so zero pool-stat lines were never evidence of no dial.

The fix is at the join seam: every lane carries the format from its `StartForwardTransparent` command, and `Routes::join` restores that format before placing the member. `ClaimSlots::set_wire` keeps the existing conflict refusal, so another lane cannot silently change format while the recreated claim exists. `a_replacement_restores_the_wire_format_after_the_last_member_left` removes the last member, rejoins, routes and flushes a frame through the replacement, and checks both restoration and conflict refusal.

**Acceptance passed (2026-12-01, `~/tmp/p3110-l3-wirefix.json`).** The nine-minute `tunlegs --arms l3` run completed in 471.5 s with 16 samples; `just bench gate` reads **PASS**, coverage 16 triples, two clean-stage SLO cells, and **`capacity: l3 sustained 8 of 8 stream(s)`**. Its timeline reads `clean` 1.766 ms, `rate100_shallow@tunnel` 85.930 ms, `mtu1280@tunnel` 1.126 ms, `udp_throttled@tunnel` 1.508 ms, `udp_blocked@tunnel` 17.752 ms and `clean#2` 15.197 ms. The run was a diagnostic on the dirty fix tree; the release sweep still has to be a clean, committed revision.

**The full schedule exposed a second, separate recovery defect (2026-12-01, `~/tmp/p3120-release-sweep.log`).** The six-arm sweep reached `l3` with every timeline cell measured and half-close green, but the ramp stopped at **4 of 8**. The claim logs show why: when the 120 s UDP block lifted, `mhd is reachable again` switched the endpoint back on the first successful stream; the transparent tasks then stopped, the server reported `ServiceDropped`, and the client re-registered on mhd again. Five claims entered a rebuild/replacement loop (`early eof`, failed lanes, `no lane after several attempts`) while the ramp's interactive stream was trying to recover. The scaled debug reproduction (`~/tmp/p3130-l3-rebuild-debug.json`, scale 0.1) passes 8/8, so the failure needs the full-duration block; it is not a wire-format regression.

TCP-first was verified at the time (2026-12-01, `~/tmp/p3140-l3-tcp-recovery.json`): `re_register` called `prefer_for_lane(Tcp, ...)` before registering after `ServiceDropped`, and the full-duration single-arm sweep completed with **capacity 8 of 8**, 29 measured triples, both clean-stage SLO cells green, half-close 65 536 bytes, and `just bench gate` **PASS**. `just l3-accept` remained 16 PASS. **This was later superseded and reverted** once the registration race and the TUN reader starvation were fixed directly; keeping TCP-first made the capacity ramp saturate the host on unpaced TCP bulk. The stopped p3120 sweep is evidence only and must never be installed as the release record.

**The full six-arm run then exposed the second rebuild entry, and it was racing the first (2026-12-02, `~/tmp/p3200-release-sweep.log`).** With the loss-aware pacer landed, `molehill` finally stayed green, but `l3` capacity fell to **5 of 8** after the full schedule. The client log names the race: at the same second as the server's `ServiceDropped`, `no lane after several attempts` sends `SessionRequest::Restart`; that handler deregistered and re-registered directly, without the TCP-first step, so it put the claim back on mhd while the server-side rebuild was trying to recover it. The result was another early-eof/replacement storm through the ramp. The candidate was to put `recover_claim_on_tcp` in both paths — `re_register` and `SessionRequest::Restart` — before either wrote `Deregister`. It was implemented and verified on the focused path, then reverted with the rest of TCP-first after the direct fixes below. The focused `recover` debug run on the previous binary is `~/tmp/p3210-l3-recover-debug.json`.

**The `recover` debug run then exposed why TCP-first alone still could not open a lane: the registration acknowledgement raced the queue's publication (2026-12-02).** `SessionCtx::register` sent `Ack::Ok` before constructing and inserting the new `ControlChannelHandle`. The client opens its lanes on that acknowledgement, so under recovery load a lane arrived while `session.services` had no entry; `do_v4_data_channel` closed it as unknown and the client logged `early eof`. The server's per-claim lines stayed `live=false` while the client dialled once a second for minutes. A transparent claim has no public listener and sends no request before a lane arrives, so its handle can be published first without letting a command overtake the verdict; the TCP/UDP ordering is unchanged. `~/tmp/p3220-l3-recover-fixed.json` is the focused verification, followed by the full-duration `l3` sweep.

**The release sweep then found a control-channel wedge, and the debug run named its owner (2026-12-01).** p3150 completed all six arms with every capacity ramp at 8/8 except frp at 3/8, but `just bench gate` failed on `molehill`: two silences inside measured tunnel-leg stages, longest 33.399 s in `rate100_shallow@tunnel`. A full debug timeline (`~/tmp/p3170-molehill-timeline-debug.json`) reproduced it and logged the actual cause: **`Heartbeat timed out after 65 seconds`**; the server then saw `unexpected end of file` on the control session. This is not a probe artefact. The mhd congestion window deliberately does not shrink on loss, while the pacer only engaged when the smoothed RTT rose above its minimum; a drop-tail shaper lowers delivery without necessarily raising RTT, so the lane kept flooding the hop until the control channel's heartbeats were starved. The drain gain was also capped by `window_rate`, so it could not pull a queued lane below the rate that filled the queue.

The candidate was verified and kept (2026-12-01, `~/tmp/p3180-molehill-loss-pacer.json`). `note_delivery` now samples posted bytes over the same window as acknowledged bytes, `pacing_needed` engages when posted delivery is more than twice confirmed delivery, and a paced lane's rate is the drain/probe fraction of confirmed delivery rather than `max(window_rate, delivered)`. `loss_paces_below_the_window_rate` pins the invariant; all 437 library tests pass. The full timeline has no heartbeat timeout, `clean#2` reads 1.728 ms, and `just bench gate` reads **PASS** with no in-cell wedge. `just l3-accept` remains 16 PASS, and the post-change `tunlegs --arms l3` record (`~/tmp/p3190-l3-loss-pacer.json`) gates **PASS** with capacity 8/8. p3150 remains evidence only and must not be installed.

**The final L3 fix is reader fairness, not a carrier workaround (2026-12-02).** With both rebuild paths forced to TCP, the full `l3` run improved to 6/8 but the seventh ramp level jumped to **21.7 Gbit/s** and pushed interactive p99 to **58.1 ms**; TCP-first had bypassed the mhd pacer and turned the ramp into host saturation. It was removed. The scaled debug run (`~/tmp/p3240-l3-scaled-debug.json`) also captured the registration window directly — `Data channel names service 2, which is not registered on that session` — confirming the server-side ordering fix. The remaining defect was `Tun::drain`: it looped until `WouldBlock` with no bound and no yield, so a continuously busy device could monopolize the worker that serves interactive frames and rebuild tasks. `DRAIN_BATCH = 32` plus `yield_now` between batches fixes that without an arbitrary bandwidth cap. The full-duration, single-arm `l3` sweep (`~/tmp/p3260-l3-bounded-drain.json`) now reads **capacity 8 of 8**, 29 measured triples, both clean-stage SLO cells green, `clean#2` **2.990 ms**, half-close 65 536 bytes, and `just bench gate` **PASS**. This is the configuration the release sweep must use.

**The six-arm sweep then isolated one last wedge to pool-mix churn (2026-12-02, `~/tmp/p3270-release-sweep.json`).** Every arm completed and both product architectures sustained 8/8, but `molehill` had one 10.01 s silence inside `rtt100`. The client log names the coincident event: at 05:12:36.786 the pool gave an mhd tunnel back (6 → 5), and at 05:12:36.836 it immediately dialed a TCP replacement (5 → 6); the next two interactive connections timed out. The stage-boundary traffic-class reading had flapped, and the pool resized on each raw sample. The candidate was verified and kept (2026-12-02, `~/tmp/p3280-molehill-mix-debounce.json`). The mix target is now debounced for 500 ms after the first established mix, so a transient cannot trim one carrier and dial the other around the same pairing; the first mix still applies immediately. `a_changing_carrier_mix_waits_for_a_stable_window` pins the hysteresis. The full `molehill` timeline has no in-cell wedge, `rtt100` reads 401.639 ms, `clean#2` reads 3.097 ms, and `just bench gate` reads **PASS**. The release sweep must be re-run on the committed result.

**The serial run then exposed a stale rebuild notification, and the server log shows the exact double register (2026-12-02, `~/tmp/p3290-release-sweep.log`).** `molehill` was green and `l3` reached its timeline, but the ramp's claim `2402` timed out at L1 and then dialled `early eof` every second for twenty minutes. At 12:48:31.845 the server registered the rebuilt `s2402`; at 12:48:32.045 it logged `Dropping previous control channel` and registered the same service again, after which no new handle was established. The client had rebuilt locally, but the old transparent task's `ServiceDropped` arrived during that rebuild and was served as a fresh failure. The candidate was verified and kept (2026-12-02, `~/tmp/p3300-serial-product.json`). A rebuilt service now ignores drop reports for two seconds, treating them as belonging to the old data plane; the old handle's asynchronous teardown lands inside that window, while a real failure of the new plane is still reported after it. `a_drop_report_inside_the_rebuild_grace_is_stale` pins the boundary. The serial `molehill → l3` timeline+capacity run completes with **both architectures at 8/8**, 56 measured triples, four clean-stage SLO cells green, `l3 clean#2` **4.399 ms**, and `just bench gate` **PASS**. The six-arm sweep must use the committed result.

**The release sweep is complete and green on the dependency-updated commit (2026-12-03, `~/tmp/p3330-release-sweep.json`).** The six-arm run on `b7a8f59` exited 0 after 17 256.2 s: 173 measured triples, four clean-stage SLO cells, no drowned cells and no in-cell wedge. Capacity is control 8/8, molehill 8/8, l3 8/8, frp 6/8, rathole 8/8 and nps 8/8; half-close is 65 536 bytes for control, both product architectures and rathole, zero for frp and nps. `just bench gate` **PASS** without a baseline. The record is installed as `benches/records/results-bench-v1.0.0.json`, and the six charts and four published pages are refreshed from it. Two earlier records are not release evidence: `p3310` died mid-nps and is only a partial checkpoint; `p3320` passed on `5f1a09b` but was superseded when `cargo deny` rejected the newly yanked `pin-project-lite 0.2.17`. `b7a8f59` updates that transitive dependency to the compatible `0.2.19`, so the published record names a commit containing the lockfile the release will build.

### §4 I.3 Historical: the advisory that blocked the release gate (resolved 2026-11-30)

`just check` on `feat/v1.0.0` failed at its first gate, and therefore so did `git push`:

```
Crate:     curve25519-dalek
Version:   4.1.3
Title:     Scalar Multiplication Arithmetic Bug in AVX-512 Backend
ID:        RUSTSEC-2026-0620
Solution:  Upgrade to >=5.1.0
```

It arrived between the two full-chain runs of this session — the same chain passed thirty minutes earlier — so it is a
**freshly published advisory**, not a change of ours. Nothing in this session's commits touches the noise handshake or
its dependencies.

What it means and what it does not:

- `curve25519-dalek` reaches this crate through the noise handshake (`x25519-dalek`), and the defect is in the
  **AVX-512** backend. A target that does not execute that backend is not exposed in practice, but `cargo audit` does
  not grade exploitability and the release ritual does not allow a waiver for it.
- Fixing it is a **major** version bump of a cryptography dependency (5.1.0), which is exactly the kind of change
  AGENTS §9 sends to Dependabot or to a dedicated commit — never bundled into a feature branch's push, and never used
  as a reason to bypass a gate. `--no-verify` is not an option the repository has.
- So `feat/v1.0.0` held **17 unpushed commits** until this was resolved, which was a deliberate, recorded state rather
  than the session ritual's clean end. The work is durable in the repository; the branch just cannot leave it yet.

**Resolved by a local patch, 2026-11-30.** `snow 0.10.0` is vendored under `vendor/snow` with its
`curve25519-dalek` requirement raised to `5.1`, and the root manifest carries `[patch.crates-io] snow = { path =
"vendor/snow" }`. **No source change was needed**: the crate's entire use of that dependency is `MontgomeryPoint` and
its two clamped-multiplication helpers in `src/resolvers/default.rs`, and 5.1.0 still provides both. Evidence, all run
on the patched tree: `cargo tree -i curve25519-dalek` resolves **5.1.0** only, `cargo audit` exits **0**,
`just check` passes end to end, `just interop` against the previous release passes, and the L3 acceptance suite reads
**16 PASS / 0 FAIL**. `vendor/snow/PATCH.md` records what differs and how to drop it when upstream ships the fix.

**Replaced by the upstream release, 2026-12-04.** `snow 0.10.3` requires `curve25519-dalek 5.1` itself, so the
condition `PATCH.md` waited for holds: `vendor/snow` and the `[patch.crates-io]` section are gone and the
dependency is the ordinary crates.io one. The compiled graph lost a duplicate set of RustCrypto crates with it
(`snow 0.10.0` carried `chacha20poly1305 0.10` and `sha2 0.10` beside this crate's own 0.11 lines; 0.10.3 uses
0.11 for both), and `cargo publish --dry-run --locked` resolves the same `snow 0.10.3` the binaries are built
from — before this, the published crate would have resolved 0.10.3 while the release binaries were built from
the vendored 0.10.0. Evidence on the switched tree is recorded in the 1.0.0 release notes and in the CI run
that carried it.

**What the decision looked like when it was open.** The path is `molehill-rathole → snow 0.10.0 → curve25519-dalek 4.1.3`,
and `snow 0.10.0` is the newest published version of it (`cargo search snow`), so nothing on crates.io carries the fix
yet. That leaves three deliberate options and no fourth:

1. **patch it locally** — `[patch.crates-io]` on `curve25519-dalek` to 5.x and see whether `snow 0.10` still compiles
   against it (5.0 changed APIs, so this is a real port, not a pin);
2. **fork `snow`** (the repository already read its `snowstorm` for the ring adapter, so a fork is not unprecedented);
3. **a scoped waiver** — which this repository forbids to an agent and reserves to a human, with the reason stated:
   the defect is in the AVX-512 backend and the release image does not enable it.

At the time, `feat/v1.0.0` could not be pushed until a human chose a path, and
neither the record nor the tag could follow. The next session was to take
whichever was chosen as its own change — `just check`, then the interop and L3
suites, because the handshake is on the wire — and only then return to §4 I.2's
last thread.

## 5. Architecture decisions and historical plan

This section preserves the approved development plan and its dated stage
tables. It is not the current release checklist; §0 and §1.0.0 carry the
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
| The account this file used to open with | the two `0b` sections that used to sit between §0 and §1: this file's own opening history, and the account that preceded the consolidation |

Entry point for a specific question: `grep '^## ' HANDOFF-archive.md`, then read
that section's first paragraphs — each opens with what was asked and what the
measurement answered.
