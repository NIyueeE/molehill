<!-- HANDOFF-archive part 07/11: The open-problems record (archived 2026-11-21) (continued). Entries 4.103-4.230. The records below are verbatim; the index in HANDOFF-archive.md is generated from them by githooks/archive-index. -->
### 4.230 The path is not shallow: 40 ms of path, 2 MB of buffer, and a relative target still misses (2026-11-10)

The instrument the last entry asked for, on the shallow cell with the send schedule in place and no controller:

```
cwnd=376371  ceiling=10485760  srtt_us=311698  min_us=40101
cwnd=407398  ceiling=10485760  srtt_us=204718  min_us=40101
```

**Three facts, and they overturn the premises of nine attempts.**

1. **`min_rtt` is 40 ms and it is stable** — the path's own length is measurable, so a queueing-delay
   signal is available. The estimate was never the problem in the way §4.229 supposed.
2. **The queueing delay is 165–272 ms**, i.e. `srtt` is five to eight times `min`. At the delivery rate
   (§4.228: 0.083 Gbit/s ≈ 10.4 MB/s) that is **a 2–3 MB standing queue**, which is exactly what the
   first controller measured (`q3122136`) and read as a broken estimate.
3. **The benchmark's shallow path is not shallow.** A 2 MB buffer at 100 Mbit/s is 160 ms of buffering:
   it is a *bufferbloated* shaper. The "queue of tens of kilobytes" that §4.218 assumed — and against
   which a 32 KiB target looked reasonable — does not exist on this cell.

**So the target became dimensionless**: the round trip may not exceed twice the path's own length. That is
A¹¹, and it still misses:

| arm | `throughput_gbps` | `dropped_packets` |
|---|---|---|
| rathole | 0.0953 / 0.0955 | 16 / 17 |
| frp | 0.0951 / 0.0950 | 63 / 16 |
| molehill (A¹¹) | **0.0668 / 0.0660** | **2 667 / 5 055** |
| molehill twin | 0.0734 / 0.0740 | 3 451 / 1 865 |

The controller engages (`trim=6…8`, queue peaks 71–150 ms over the path), the throughput falls 10 % below
its own twin, and **the drops do not move into the peers' range**. Reverted whole.

**Eleven mechanisms, and the same trade every time**: keep the drops, or keep the throughput. The peers do
not face this trade because their rate control is TCP's, which reacts to *both* loss and delay with a
multiplicative decrease that has been tuned for thirty years, and which runs in the kernel for free.

**What that means for the defect is a decision, not another rule**: either the carrier gets a real
controller (bounded inflight at `BDP × gain` with a multiplicative decrease on delay *and* loss, which is a
design with its own measurement plan), or this cell's behaviour is recorded as known and bounded — a
throughput cost of 8–11 % against TCP, with drops that do not storm (§4.211: no repair storm, 107 tests
green, `transport` unchanged).

**Reverted whole**: the tree is `ae049e8`'s state, 107 tests green, no controller in it.

### 4.229 The queue target stops the drops by stopping the traffic, and its estimate is the flaw (2026-11-10)

A⁹ pre-registered a queue-target controller: `queue = (smoothed_rtt − min_rtt) × delivery rate`, trimmed proportional
toward 32 KiB and grown 2 % a round trip below it, with the rate — not the window — as the controlled variable. It passes
its suite, and on the shallow cell:

| arm | `throughput_gbps` | `dropped_packets` |
|---|---|---|
| rathole | 0.0954 / 0.0955 | 16 / 16 |
| frp | 0.0951 / 0.0952 | 17 / 16 |
| molehill (A⁹) | **0.0233 / 0.0245** | **0 / 0** |
| molehill twin | 0.0235 / 0.0004 | 0 / 86 |

**The drops are gone and so is the throughput** — 0.023 against a 0.095 path and against today's 0.083. Its own guard
(the same-run twin) passes, but a three-and-a-half-fold throughput regression is a new defect, not a fix, so it is not
landed.

**The doubling start makes it worse in the right direction and still not enough.** With `×2` while no trim has happened:

| arm | `throughput_gbps` | `dropped_packets` |
|---|---|---|
| molehill | **0.0358 / 0.0331** | **404 / 465** |
| molehill twin | 0.0462 / 0.0481 | 113 / 126 |

Drops fall from 2 153 to 404 and throughput rises from 0.023 to 0.036 — still 2.6 times below the path.

**Both runs print the diagnosis.** The ledger's `trim=NqPEAK` field reads `trim=3 q3122136` on one lane: **the queue
estimate reached 3.1 MB against a 32 KiB target.** An estimate two orders of magnitude out means the controller is
steering by the wrong number, and the arithmetic says why: if `min_rtt` is sampled small on this path, then
`smoothed_rtt − min_rtt ≈ smoothed_rtt`, so the "queue" becomes the **whole bandwidth-delay product** (2.5 MB, §4.225)
rather than the queue on top of it. A queue estimate built from a minimum that small cannot distinguish "the path is
empty" from "the path is full".

**That is the next thing to fix, and it is a measurement problem inside the controller**: `min_rtt` needs to be the
minimum over a window long enough to be a path property (and floored), or the estimate needs a second anchor — the
delivery rate is already there, the missing piece is a trustworthy `min_rtt`. Until that is right, every queue-driven
trim is steering by a number that is the BDP in disguise.

**Reverted whole** — the tree is `ae049e8`'s state with no controller in it, 107 tests green.

### 4.228 D4 after the fix: the deficit is consistent, small, and on every rate cell (2026-11-10)

All six cells on the current binary (B's `send_gso` fix in, all ten mechanisms reverted), one campaign after another in a
single sitting, two measured rounds each:

| cell | molehill | twin (`molehill~aa`) | peers | verdict |
|---|---|---|---|---|
| `loss5` (`--scale 2`) | **0.2521 / 0.2567** | 0.2708 / 0.2345 | 0.0556 / 0.2534 | **below the 0.3628 guard** — and so is the twin |
| `rate100_shallow` | 0.0838 / 0.0855, drops **2 153 / 2 892** | 0.0831 / 0.0837, 7 916 / 2 093 | 0.0952–0.0955, **16 / 17** | −11 % throughput, drops ×150 |
| `rate100` | 0.0856 / 0.0865 | 0.0866 / 0.0867 | 0.0952–0.0955 | −10 % |
| `rate1000` | **0.8702 / 0.8763** | 0.8819 / 0.8830 | 0.954 / 0.957 | −8.7 % |
| `bulk-n` (clean) | **12.263 / 13.049** | 12.890 / 12.888 | rathole 28.5 / 27.7 | at the 13.10 floor, twin too |
| `loss1` | 1.481 / 1.3908 | 1.343 / 1.4054 | frp 1.11, rathole 4.3 | at the twin |
| `jitter` | 0.8545 / 0.6991 | 0.7635 / 0.8071 | frp 0.89 | mixed, one arm-round failed |
| `transport` | open **3 µs**, first byte **60–76 µs**, recovery **3–5 µs**, errors **0** | same | — | unchanged from §4.211 |

**Three findings, and the first one is what the stage needed.**

1. **On every rate cell the carrier is 8–11 % below TCP, and consistently so** — 0.0856 against 0.0954 at `rate100`,
   0.8702 against 0.9561 at `rate1000`, 0.0838 against 0.0955 at the shallow cell. That is a small, uniform deficit, not
   the 20 % the D4 record carried and not the "does not reproduce" some cells were marked. It is the number to beat.
2. **`loss5` reads 0.2521/0.2567 today against 0.425/0.542/0.467 in §4.211, on the same engine** — and the twin fell with
   it (0.2708/0.2345 against §4.211's 0.420–0.515). Both arms of a same-run pair moved together, so this is the machine
   and the sitting, not the code; the cell is **not settled** and its guard (0.3628) is not met in this sitting by either
   arm.
3. **The shallow cell's drops are 2 153/2 892 today, not the 6 878/7 078 §4.214 recorded**, with the twin at 7 916 on one
   round. The defect is real but its size is not stable across sittings either.

**What this means for D4's charter.** The cells that hold are `transport` (exactly), `loss1` (at the twin) and `bulk-n`
(at the floor, twin too); the cells that are uniformly behind are the three rate cells, by 8–11 %; the two anisotropic
ones (`loss5`, `jitter`) are outside their guards *in this sitting for every arm*, which is a property of the sitting
before it is a property of the carrier.

**Not committed: nothing changed in the engine.** This entry is the D4 record.

### 4.227 A⁸ judged against the same-run twin fails too, and `loss5` fails harder (2026-11-10)

A⁸ changes the threshold, not the mechanism, so A⁷'s binary answers it on both cells. Shallow cell, against the criteria as
written:

| criterion | reading | verdict |
|---|---|---|
| `dropped_packets ≤ 3 439` (half the unpaced baseline) | **2 576 / 2 471** | **pass** |
| throughput not below the same-run twin | **0.0751 / 0.0754** vs twin **0.0799 / 0.0813** | **miss** (6 %) |

And the heavy-loss cell, which the carrier currently passes, with the same binary:

| arm | `throughput_gbps` | guard |
|---|---|---|
| rathole | 0.0484 / 0.0171 | — |
| frp | 0.1798 / 0.2532 | — |
| molehill | **0.2537 / 0.0649** | **0.3628** |
| molehill twin | 0.1240 / 0.2107 | — |

**The ramp costs the cell the carrier already wins.** Halving the drops on a cell it loses, at the price of the cell it
wins, is not a trade this stage can accept — the boundaries put throughput above everything except latency — so it is
reverted whole again (`84037cd`).

**Ten mechanisms have now been measured against this defect**, five of them in the last three rounds: window gate, repair
budget, loss halving, BDP ceiling, burst budget, measured-rate pacer, `cwnd/srtt` pacer, schedule with run-sized credit,
`cwnd/min_rtt`, and the rate-led ramp. The best of them (the ramp) halves the drops and costs 6 % on the shallow cell and
two thirds on `loss5`. **The shallow cell's drops and the heavy cell's throughput are coupled through the same mechanism,
and no single-knob variant moved one without the other.**

That is the finding to hand over. The next step is not another knob: it is a decision about what the shallow cell is
*for*. If `rate100_shallow`'s peer parity is a requirement, the carrier needs a queue estimate the peers get from TCP's
own control loop, which is a design of its own; if it is a diagnostic cell, then the current carrier's behaviour there
should be recorded as known and bounded rather than fixed at the cost of `loss5`.

**Reverted whole.** The tree is `a02df07`'s state, 107 tests green, no schedule and no ramp in the engine.

### 4.226 The rate-led ramp is the best-balanced variant yet and still misses both thresholds (2026-11-10)

A⁷ as pre-registered: the rate becomes the controlled variable (`paced_rate`), starting at
`INITIAL_CWND / min_rtt`, doubling once per smoothed round trip while the path answers and neither a loss nor a
queueing delay has been seen, then 2 % per round trip, and trimmed 15 % on a loss or when
`smoothed_rtt > min_rtt × 1.25`. The window still grows on acknowledgements; it no longer decides the pace. All 107 tests
pass with it unchanged.

| arm | `throughput_gbps` | `dropped_packets` |
|---|---|---|
| rathole | 0.0954 / 0.0955 | 17 / 17 |
| frp | 0.0951 / 0.0950 | 244 / 15 |
| molehill | **0.0751 / 0.0754** | **2 576 / 2 471** |
| molehill twin | 0.0799 / 0.0813 | 4 618 / 5 869 |

**Both thresholds miss** — 0.075 against the 0.090 guard, 2 471 against the ≤ 100 primary — so it is reverted whole, as
pre-registered. But the shape is different from every previous attempt: **the drops fall by nearly two-thirds from the
unpaced carrier (6 878 → 2 500) and the throughput stays within 10 % of it (0.083 → 0.075)**. Every other mechanism
either kept the drops or kept nothing else.

**And the guard was mis-set, which the record should say.** 0.090 is 95 % of the *peers'* 0.0954, and the unpaced
carrier does 0.083 — **the guard is above what mhd does today**, so no variant that does not beat today's carrier can pass
it. The honest no-regression criterion for this cell is the same-run twin's throughput (0.0799/0.0813 here) and the
same-run baseline's drops, not an absolute that the baseline itself fails.

**So the next pre-registration changes the guard, not the mechanism**: A⁷ again, judged by "throughput not below the
twin" and "drops at most half the unpaced baseline", with the absolute 0.090 recorded as the target it is not yet
meeting.

**Reverted whole** (`7cc0ed7`, after `c11989b` re-applied the schedule for the trial): the tree is `a02df07`'s state, 107
tests green, no schedule and no ramp in the engine.

### 4.225 The schedule reduces the drops twenty-five-fold and cannot keep the throughput (2026-11-10)

The clock was built, made to pass the whole suite (`6957cf0`; the harness clock running twenty-two seconds ahead of the
test's was the last blocker — §4.224's `flight = 2000` reading), and measured. It engages: `paced ≈ 2100` per lane.

| arm | `throughput_gbps` | `dropped_packets` |
|---|---|---|
| rathole | 0.0955 / 0.0955 | 16 / 17 |
| frp | 0.0951 / 0.0951 | 15 / 246 |
| molehill (`cwnd / srtt`) | **0.0006 / 0.0241** | **0 / 87** |
| molehill twin | 0.0233 / 0.0227 | 271 / 279 |

**The drops fall thirty-fold and the throughput falls fourfold.** Primary met in one round, guard missed by four times →
**reverted whole**, as pre-registered.

The cause was identifiable before the second run: `smoothed_rtt` **contains the queue the schedule exists to avoid**, so
pacing by it lowers the rate that keeps the queue empty. The obvious correction — `cwnd / min_rtt`, the path without its
queue, which is what `window_ceiling()` has always used — was pre-registered and measured:

| arm | `throughput_gbps` | `dropped_packets` |
|---|---|---|
| molehill (`cwnd / min_rtt`) | **0.0010 / 0.0012** | 0 / 0 |
| molehill twin | 0.0006 / 0.0252 | 0 / 89 |

**Worse, and now the reason is not a parameter.** A rate of a megabit against a path of ninety is the floor rate, which
means `cwnd` never grew — and it cannot: **`cwnd` grows only on acknowledgements, and the schedule decides how much data
there is to acknowledge.** Every one of the nine mechanisms tried since B has come back to that loop.

**So the loop is the design flaw, and it has a name in this stage's record.** The window is a *consequence* of the
acknowledgements; a schedule driven by the window is a schedule driven by its own output. The version that can break it
is a **rate-based ramp**: hold the *rate* as the controlled variable, start it at a measured-safe value and double it
each round trip until a delay or loss signal says stop — the window then follows the rate instead of the other way
round. That is not a parameter, it is the other half of the redesign the human authorised, and it is where this stops
for a decision rather than for another attempt.

**Reverted whole** (`e3675e0`): the tree is `a02df07`'s state, 107 tests green, no schedule in the engine.

### 4.224 The three remaining failures say `live == 0` with two packets on the wire (2026-11-10)

Probed `a_prefix_over_a_declared_loss_counts_those_bytes_as_late` directly with the schedule in. Two thousand bytes
written, twelve datagrams built, **two carrying stream data**, no acknowledgement — and then:

```
declared=0  expiry=Loss  sent=2000 pkt=2 ack=0
```

`Expiry::Loss` with an empty set is precisely the `self.live == 0` early return in `Recovery::on_timeout`. **Two stream
packets left the wire and no record is in flight.** That is not a pacing question and not a test-timing question: it says
the send path built data frames that `Recovery` never recorded.

Three candidate readings, none yet excluded:

1. `reap(now)` with `now` two seconds ahead drops them before the stale test runs;
2. the pick came back with `range: None` for some other reason and the frame went out unrecorded;
3. `pkt` in `SendLedger` counts something other than recorded stream sends, and the probe is misreading it.

**This is the third attempt on the same three tests**, so per the standing rule it stops here rather than becoming a
fourth. What the next round should do first is not touch the tests at all: it should print `recovery`'s in-flight count
*before* the timeout and after each `poll_transmit`, which separates reading 1 from reading 2 in one run.

**Committed: nothing.** The tree is `a02df07`'s state, 107 tests green; `/tmp/schedule-credit.patch` holds the schedule
with the run-sized credit and the first-window exemption (8 failures → 3).

### 4.223 Two changes cut the failures 8 → 3, and the last three are declarations, not pacing (2026-11-10)

Rather than rewrite the harness's four send loops, two changes to the schedule itself:

1. **The credit is a run-sized burst allowance** (44 segments, not 2). The *rate* is the deadline's job: the pump wakes
   at `pace_due` and then empties a run. A two-segment credit made a wake build two packets and park the rest, which is
   a rate limiter with a two-packet burst — and against a harness that pumps once, that is indistinguishable from a
   stall.
2. **A lane paces only after its window has grown past its opening size.** The first window is how a lane discovers the
   path; it has no rate to pace against, and holding it back slows the discovery it depends on.

**The failing count went 8 → 3**, and the remaining three are not about pacing at all:

```
a_loss_re_sends_the_hole_and_not_what_follows_it:
  the first frame re-sent is the hole itself: left: None
a_prefix_over_a_declared_loss_counts_those_bytes_as_late:
  both records are stale: left: 0 right: 2
a_two_dropped_datagrams_in_one_window_are_both_recovered
```

All three drive declaration by hand — they send a few records, then call `on_timeout` or poll for a repair at a fixed
instant — and under the schedule **the records they expect to be in flight were never built**: `declared == 0` means the
table was empty, not that the timer was early. That is now a question about *when* those tests send, per test.

**Committed: nothing.** The tree is `a02df07`'s state, 107 tests green; the improved patch (297 lines, the two changes
above included) is `/tmp/schedule-credit.patch`. The remaining work is three tests, each deciding what it is for.

### 4.222 The credit works and the harness has four send loops that each give up (2026-11-10)

Applied the saved patch and probed it before touching any test. One `pump` on an 8 KB transfer, with the schedule in:

```
moved=14  sent=8000 rep=0(0%) pkt=6 ack=8000 num=8000 paced=8  accept=true
```

**The schedule works**: the whole transfer completes in one pump, the credit engaged eight times, and the stream is
named. So the rule is not the problem — and that probe is the reason the rest of this round is a harness story.

The failure is that **the harness sends from four different loops** and every one of them gives up on the first `None`:

| loop | what it does when the credit says "not yet" |
|---|---|
| `pump_spaced` | waits for a pending arrival, else advances 1 ms — the only one that recovers |
| `next_a` / `next_b` | was `poll_transmit` once and return `None`; a wait loop was added, and the count moved 8 → 10 |
| `pump_dropping_one` (send side) | same, then routed through `next_a` |
| `pump_dropping_one` (ack side) | was `poll_transmit` once; routing it through `next_b` made it *worse* (10 failures) |

**Two rounds of whack-a-mole moved the count 8 → 10 → 8**, which is the signal to stop: the fix is not four patches, it
is **one** send helper (`Link::send_until(id, want)`) that every loop calls, and rewriting the eight tests on top of
it. That is a harness refactor, and bundling it with the rule is how the last four rounds of this stage went wrong.

**Committed: nothing.** The tree is `a02df07`'s state, 107 tests green. The schedule remains `/tmp/schedule-credit.patch`
and the next round starts with the harness refactor, not with the rule.

### 4.221 The schedule is a credit bucket now, the suite terminates, six tests assert the old contract (2026-11-10)

The slot arithmetic from §4.220 was the wrong shape: a slot that advances per *packet* still lets a pass overdraw it into
the future, and the suite hung on that (killed three times). The right shape is the one the seven failures had already
argued for — **credit that accrues with time** — but with the rate the maximum of the two that used to lock:

- `schedule_rate()` = `max(cwnd / smoothed_rtt, measured delivery rate, 256 KiB/s)`, divided into segments per second;
- `take_credit(now)` accrues `rate × elapsed`, capped at two segments, and answers whether new data may leave;
- repairs and probes are exempt (they exist to unblock the peer and the clock);
- `pace_due()` puts the refill instant into the pump's deadline, so a paced lane wakes for its packet;
- the ledger gained `paced=` so a run can prove it engaged.

**The suite terminates with it** — no hangs — and the implementation is saved as `/tmp/schedule-credit.patch` (282 lines)
so the next round starts from it rather than from scratch.

**Six connection tests fail, and every one of them asserts the timing contract this replaces.** Two examples, quoted:

```
a_finished_exchange_leaves_nothing_counted:
  internal error: entered unreachable code: the stream is named on arrival
a_loss_re_sends_the_hole_and_not_what_follows_it:
  the first frame re-sent is the hole itself: left: None
```

The first pumps once and expects the stream to have been opened by that pass; under pacing the open is one slot and the
data another. The second expects three later packets to arrive in the same instant the hole was dropped, because that is
how the three-behind threshold used to fire. **Both are true statements about unpaced sending and false ones about
paced sending**, and rewriting them means deciding what each test is actually for — which is the work left.

**Committed: nothing in the engine.** The tree is `a02df07`'s state, 107 tests green; the harness step is in, the rule
is a patch on disk, and the six tests are the gap between them.

### 4.220 The schedule is authorised, its arithmetic is fixed, and five tests are left (2026-11-10)

The human authorised option ① — the schedule — so this round did the two halves the last one named.

**The harness half is landed** (`a02df07`): `pump` advances virtual time a millisecond at a time when nothing was built
and nothing is in flight, bounded, so a sender that answers "not yet" is waited for rather than declared quiet. All 107
tests pass with it and the engine unchanged.

**The rule half is written and its arithmetic is fixed.** The first version put the slot *ahead* by one spacing on
every call — `sent_at + spacing` — which wedges: a pass asks, is refused, asks again, and the slot never comes back.
**A hang, not a failure**, which is why the suite had to be killed twice. The correct rule is that the slot is *virtual
send time*: it starts at the first send and advances **exactly one spacing per packet actually sent**, never ahead of
the work. A pass then emits the number of segments the elapsed time has earned and stops, which is what a paced sender
is.

**With that fixed, five connection tests fail and nothing hangs**, and they fail for one reason that is now precise:
they poll `poll_transmit` themselves, in a loop with a single `now`, so the schedule gives them two packets where they
expect nine. They need a harness helper that keeps polling with an advancing clock (`drain_a(now, want)`), not a
different schedule.

**Not committed in the engine**: the schedule, with the five tests still red, would put an unverified rule in the tree.
The tree is `a02df07`'s state, 107 tests green, and the remaining work is one helper and five tests.

### 4.219 The send schedule compiles and cannot be tested yet, which is the honest stopping point (2026-11-10)

The step the seven failures point at — a **schedule** rather than a budget: `Conn` keeps `sent_at`, computes `next_due` as one
segment per `schedule_rate()` (the larger of `cwnd/srtt` and the measured delivery rate, floor 256 KiB/s), the picker
releases new data only when `now >= next_due`, and `poll_timeout` puts that instant into the pump's deadline so a paced
lane wakes for its next packet instead of sleeping to the retransmission timer.

**It compiles, it is coherent, and ten of the fake-clock connection tests fail with it** — all of them the same way: a
`pump` call now emits one or two packets where it used to emit the whole run, so a test that pumps eight times for six
packets no longer finishes its transfer. That is not a bug in the schedule; it is the schedule *working*, against a
harness whose tests were written when a pass could send as much as it liked.

**So the schedule needs the same treatment the delayed link got in §4.205**: land the harness that can express paced
sending first, with the rule inert, and only then the rule. Concretely: `pump` must advance its clock by the schedule's
spacing (or the tests must pump for enough virtual time), and the ten tests' loop counts become functions of the transfer
size rather than constants. That is a change to the test link, and it is the fourth time this stage has hit the same
class of blocker — the measuring apparatus, not the mechanism.

**Not pursued further here.** The schedule is the redesign the human has been asked to authorise, and its first
deliverable turns out to be another harness change; landing both in one round would put an unverified rule on top of an
unverified harness, which is the mistake this stage has already paid for twice.

**Committed: nothing.** The tree is §4.211's state, 107 tests green.

### 4.218 The window-rate pacer fails the same way, and seven mechanisms now agree (2026-11-10)

A⁵ — refill the bucket at `cwnd / smoothed_rtt` instead of at the measured rate — was implemented, with the bucket
starting full, an idle lane exempt, and the pump's timer taught to wake for a refill. Two unit-test lessons came first
(a bucket starting empty can never send its first packet; an idle lane must never be paced), and then the cell:

| arm | `throughput_gbps` | `dropped_packets` |
|---|---|---|
| rathole | 0.0954 / 0.0955 | 16 / 17 |
| frp | 0.0953 / 0.0952 | 16 / 220 |
| molehill | **0.0008 / 0.0008** | **0 / 0** |
| molehill twin | 0.0006 / 0.0008 | 0 / 0 |

**The drops are zero again because the traffic is nearly zero** — a hundred times below the guard. Reverted whole.

**Seven mechanisms have now been measured on this cell and none of them moved the drops into the peers' range**:

| # | mechanism | result |
|---|---|---|
| 1 | repairs inside the window | falsified at the unit level (waits for room only the repair can make) |
| 2 | repair budget `cwnd/2`, never blocking | drops halved, throughput fell |
| 3 | halve `cwnd` on a declared loss | fires **once** per lane |
| 4 | BDP ceiling (`Rtt::min × rate`) | engages **19** times per lane |
| 5 | per-pass burst budget | no change: bounds a burst, not a rate |
| 6 | pacer at the measured rate | locks at its floor (input is its own output) |
| 7 | pacer at `cwnd/srtt` | near-zero throughput, zero drops |

**What that pattern says, and it is not "try an eighth".** Every controller this carrier has — or could have without a
redesign — derives its rate from its own window; pacing by that rate throttles the acks that would grow the window, and
the lane settles a hundred times below the path. Meanwhile the *unpaced* carrier sends **135 Mbit/s into a 100 Mbit/s
pipe** (§4.216), because nothing in it is a function of time. The two facts are the same fact: **this carrier has no
clock. It sends whenever the pump runs, and it grows its window only on acknowledgements.** A controller bolted onto
that either never engages (the window ones) or locks at zero (the rate ones).

**Conclusion handed over, per the plan's own rule.** The shallow-queue defect is not a missing knob: it needs the send
path rebuilt around a clock — a schedule the pump reads (when the next packet is due) rather than a budget it checks —
which is a redesign of the pump and the window together, not another rule on top of them. That is beyond what this
stage's pre-registrations allow, and the seven measurements above are the case for it.

**Committed: nothing.** The tree is §4.211's state, 107 tests green.

### 4.217 A pacer at the measured rate zeroes the drops by zeroing the traffic (2026-11-10)

A⁗ — a token bucket at the **measured** delivery rate, gating new data only, repairs and probes exempt — was
implemented with a `paced` counter, and it took two runs to learn what it says:

| run | arm | `throughput_gbps` | `dropped_packets` | `paced` |
|---|---|---|---|---|
| first | molehill + twin | **no result: every round failed** ("iperf3 … Connection reset by peer") | — | ~990 |
| second (with a 256 KiB/s floor) | molehill | **0.0004 / 0.0006** | **0 / 0** | — |
| | rathole | 0.0956 / 0.0954 | 17 / 17 | — |
| | frp | 0.0952 / 0.0950 | 15 / 16 | — |

**The first run's failure was a bug, not a verdict**: a rate measured over a window in which nothing was confirmed is
zero, and pacing to zero parks the lane — every product round died on iperf3's control connection. A floor of 256 KiB/s
fixed the stall, and then the second run said the real thing.

**The drops are zero because almost nothing is sent.** Throughput is 0.0006 Gbit/s — a hundred and fifty times below the
guard — against the peers' 0.095. The primary metric is met in the most useless way possible, which is why the guard
exists.

**And the reason is structural, not a tuning issue**: the bucket refills at the rate the acknowledgements *measured*,
and those acknowledgements measured the rate the bucket allowed. **A pacer whose input is its own output locks in
whatever it started with** — here, the floor. It can never ramp up, because ramping up requires sending faster than the
measurement, and the measurement is the limit.

**So the input has to be a target, not a reading.** The window already is one: `cwnd / smoothed_rtt` is the rate a lane's
own window implies, it grows when the window grows, and pacing at it splits a window over its round trip instead of
firing it in one burst. That is the next pre-registration (A⁵), and it is a genuinely different rule from A⁗ even though
both are token buckets.

**Committed: nothing.** The tree is §4.211's state, 107 tests green.

### 4.216 The burst budget fails too, and the arithmetic says why: the carrier sends 135 Mbit/s into a 100 Mbit/s pipe (2026-11-10)

A‴ — cap each pass at `min(44, max(4, cwnd/(4·MSS)))` datagrams — was implemented and measured on the shallow cell:

| arm | `throughput_gbps` | `dropped_packets` |
|---|---|---|
| rathole | 0.0957 / 0.0954 | 16 / 16 |
| frp | 0.0951 / 0.0950 | 17 / 16 |
| molehill | 0.0840 / 0.0785 | **3 111 / 4 417** |
| molehill twin | 0.0821 / 0.0836 | 1 973 / 2 621 |

Primary misses (needs ≤ 100) and the throughput guard misses too. **Reverted whole.**

**And the ledger from the same cell says exactly what is wrong** (§4.211's run, per lane, per second):

```
sent=16926295 rep=635379(3%) pkt=12551 ack=9305795
```

**16.9 MB posted in one second is 135 Mbit/s through a 100 Mbit/s shaper.** The carrier is not merely a little over; it is
a third over, all second, and the difference is dropped and then re-sent — which is a loop that never converges because
nothing in it ever asks the sender to slow down.

**Why the per-pass cap did not fix it**: a budget per pass bounds a *burst*, not a *rate*. The pump runs pass after pass
with no gap, so four datagrams per pass at pump speed is the same throughput as forty-four. **Pacing is a function of
time, and nothing in this carrier is a function of time.**

**And why the BDP ceiling did not fix it either** (§4.215): on a 200 ms path at 100 Mbit/s the bandwidth-delay product is
**2.5 MB**, and the shaper's queue is a few dozen kilobytes. A window of one BDP is therefore a window a hundred times
the queue — correct for a path with a deep buffer, ruinous on a shallow one. `Rtt::min` times the rate is the *path's*
capacity, not the *queue's*, and the two are not the same number here.

**The mechanism that is missing is a pacer**: a token bucket at the measured delivery rate, so the sender's rate is a
function of time and of the path, not of how fast the pump happens to loop. That is a different mechanism from all five
tried so far (window gate, repair budget, loss halving, BDP cap, per-pass burst), and it is the one the arithmetic above
points at directly.

**Committed: nothing.** The tree is §4.211's state, 107 tests green.

### 4.215 The delay ceiling barely binds either, so the window is not what fills the queue (2026-11-10)

A″ — cap `cwnd` at the bandwidth-delay product (`Rtt::min × measured delivery rate`, gain 1.0), with a `held` counter
so the same run could say whether it engaged — was implemented and measured on the shallow cell:

| arm | `throughput_gbps` | `dropped_packets` | `held` (max per lane) |
|---|---|---|---|
| rathole | 0.0955 / 0.0956 | 16 / 16 | — |
| frp | 0.0952 / 0.0953 | 16 / 16 | — |
| molehill | 0.0852 / 0.0828 | **7 294 / 2 298** | **19** |
| molehill twin | 0.0820 / 0.0824 | 1 737 / 6 868 | — |

Primary misses by two orders, guard (≥ 0.090) misses. **Reverted whole.**

**Three instruments now agree, and that is the result.** The loss halving fired **once** per lane (§4.214); the BDP cap
held the window back on **19** acknowledgements in a whole lane (§4.215); the repair budget moved the drops half the
distance and no further (§4.213). A `cwnd` that no controller can move is a `cwnd` that was never the binding
constraint on this cell — the sender is not window-limited there, so shrinking the window neither helps nor is even
felt.

**What that leaves, stated as a hypothesis with a test.** If the sender is not limited by bytes in flight, it is limited
by *how it posts*: the pump emits up to `SEND_RUN` (44) datagrams back to back in one pass, a ~59 KB burst, and a
shallow shaper queue has to absorb all of it or drop the tail. TCP, which both peers use, paces by the acknowledgement
clock and never hands a queue that shape. That is a different mechanism from every attempt so far — burst shaping, not
window regulation — and it is testable in one cell in two minutes.

**Committed: nothing.** The tree is §4.211's state, 107 tests green.

### 4.214 The loss response is right and barely fires, which is the finding (2026-11-10)

A′ — halve `cwnd` on a declared loss, at most once per smoothed round trip, floor two segments, slow start latched off
— was implemented, with a `cuts` counter in the lane ledger so the same run could prove it engaged. Two design
decisions came out of the unit suite before any bench time:

- **A probe is not a loss.** The first version cut on every `on_timeout` that returned records, including the
  probe branch, and `a_noise_stream_carries_a_hundred_round_trips` stalled at round 11: on a silent-but-healthy path
  the timer probes, and charging the window for that collapses it. The cut now fires only when the expiry is
  `Expiry::Loss`.
- **One hole declared by two mechanisms is one cut**, which is what the per-round-trip limit is for.

Measured on the cell the defect lives in (`rate100_shallow`, `bulk-1`, two measured rounds, stats on so the ledger
exists):

| arm | `throughput_gbps` | `dropped_packets` | `cuts` (max per lane, cumulative) |
|---|---|---|---|
| rathole | 0.0954 / 0.0955 | 17 / 16 | — |
| frp | 0.0952 / 0.0952 | 17 / 16 | — |
| molehill | **0.0827 / 0.0824** | **6 878 / 7 078** | **1** |
| molehill twin | 0.0838 / 0.0825 | 1 867 / 7 030 | 1 |

The primary misses by two orders of magnitude and the throughput guard (≥ 0.090) misses. **Reverted whole.**

**But the `cuts` column is the result.** A lane runs for sixty seconds at ~1 700 packets per window and the rule fires
**once in its whole life**. So the miss is not "the rule is wrong" — it is that **the loss signal arrives too rarely to
steer the window at all** on this cell. The shaper overflows, the carrier does not notice, the window keeps whatever it
had, and the next second overflows again. Every previous candidate on the declaration side (§4.186–§4.213) was trying to
tune a signal that this cell barely generates.

**What that points at.** A window that must be right *before* the first loss needs a signal that does not wait for one:
either a delay-based bound (keep `cwnd` at the bandwidth-delay product the acknowledgements measure, and treat a growing
queue as the brake), or an explicit ceiling from the path's own queue estimate. mhd has the RTT estimate already
(`Rtt::min` is there for the window ceiling) and no delay-based control at all.

**Committed: nothing.** The tree is §4.211's state, 107 tests green.

### 4.213 The repair budget halves the drops and misses, and the reason points somewhere else (2026-11-10)

The budget from §4.212 — repairs may have at most `cwnd/2` outstanding, counted apart from `flight`, never blocked —
was implemented and measured on the cell the defect lives in:

| arm | `throughput_gbps` | `dropped_packets` |
|---|---|---|
| rathole | 0.0955 / 0.0952 | 60 / 16 |
| frp | 0.0952 / 0.0951 | 16 / 16 |
| molehill (with the budget) | **0.0800 / 0.0627** | **1 373 / 1 068** |
| molehill twin | 0.0725 / 0.0843 | 1 228 / 7 078 |

Before the budget the same cell read 0.0829 / 0.0838 with **2 261 / 2 465** drops. So the primary moved **in the right
direction and by half**, and that is not enough: the criterion is *the same order as the peers' 16–17*, and 1 068–1 373
is still two orders away; the throughput guard (≥ 95 % of a peer = 0.090) misses as well. **Reverted whole**, and the
unit suite never even noticed — the five-percent-loss transfer still delivered, so the budget does not deadlock the way
the window gate did.

**What the number says instead.** A repair budget bounds one of the two streams that fill the queue, and the other one
is the one nobody has touched: **new data**. The window on this cell is around **2.3 MB** — roughly 1 700 packets — on a
path whose queue is a hundred-odd packets deep. Nothing in this carrier reduces that window when packets are lost: it
grows on acknowledgements and it is cut by nothing. On a deep path that is merely optimistic; on a shallow one it
*guarantees* overflow, and every drop this cell records is that guarantee being kept.

**So the missing mechanism is a loss response, not a repair budget.** mhd has never had one — the summary in the plan
says it plainly ("nothing cuts cwnd on loss"), and four rounds of work on the *recovery* side were changes to what
happens after a declaration while the declaration's *cause* sat untouched on the sending side. The textbook rule is a
halving per round trip on a declared loss, and it is the next candidate; it is a different mechanism from every attempt
so far, so it gets its own pre-registration.

**Committed: nothing.** The tree is §4.211's state, 107 tests green.

### 4.212 A's first part dies in the unit test, which is cheaper than the bench (2026-11-10)

A's pre-registration says repairs must be inside the congestion window. Implemented literally — the range picker
refuses a repair when `cwnd − flight == 0` — the suite answered in twelve seconds:

```
five_percent_loss_on_a_fake_link_delivers_without_storming:
  every byte arrives even when one in twenty is dropped:
  sent=128155 rep=29678(23%) pkt=95 ack=98477 num=121410 pfx=6745 late=29678 loss=2t/20m
  left: 98477  right: 131072
```

**Three quarters of the transfer arrives and then it stops.** The reason is structural, and it is the same one §4.188
measured from the other side: `flight_bytes` **includes the repair records**, so gating a repair on
`flight < cwnd` waits for room that only the repair itself could make. A repair is not new data competing for the
window — it is the *same* bytes, already counted, being sent again. Blocking it asks the window to open while forbidding
the only thing that can open it.

So part 1 as written is **falsified at the unit level, in one test, before any bench time**: cheaper and more decisive
than §4.188's four-arm run, and it says why that run failed too.

**What the shallow-queue defect needs instead.** The exemption is not the problem in itself — a repair has to be allowed
to overtake — the problem is that nothing bounds how *much* repair traffic a lane puts on a shallow queue. Two levers
that do not close the loop:

1. **A repair budget proportional to `cwnd`**, counted separately from `flight` (e.g. at most `cwnd/2` bytes of repair
   in flight at once), so repairs are bounded but never blocked by the window they are trying to open;
2. **Pacing the repairs** — the picker already runs once per pass, so a byte-per-pass budget per lane sets the rate
   directly, and the shallow queue's depth is what decides whether that is enough.

Both are written here rather than tried in the same round: the first was falsified by a unit test in one minute, and the
second is a different mechanism that deserves its own pre-registration.

**Committed: nothing.** The tree is §4.211's state, 107 tests green.

### 4.211 What B's fix changed in the acceptance cells, and what it did not (2026-11-10)

Re-measured on the fixed engine, before designing A:

| cell | reading after the fix | before |
|---|---|---|
| `loss5`, `--scale 2`, 3 arms × 3 rounds | candidate **0.425 / 0.542 / 0.467**, duplicates 13 / 13 / 54 %; twin 0.361–0.432; pre-change binary 0.420–0.515 | candidate 0.055–0.118, duplicates 55–91 % |
| `rate100_shallow` vs rathole/frp | molehill **0.0829 / 0.0838**, **drops 2 261 / 2 465**; twin 0.0826–0.0853, drops 2 450–6 726; peers 0.0951–0.0955, drops **16–17** | 0.0688–0.0833, drops 1 605–4 664 |
| clean `bulk-n` | molehill **12.16 / 12.05**, twin 12.86 / 12.19, control 65.1 / 65.8 | 13.17 / 13.02, twin 13.23 / 13.35 |
| `transport` | open 3.5 µs, first byte 74.5 µs, recovery 4.5 µs, 0 errors | 3.0 / 73.5 / 4.5 / 0 |

**The storm's fuel is gone**: every arm of the `loss5` run has `num` retirement in the millions and `cwnd` growing to
**2.2–2.4 MB**, where before the fix the storming lane's `cwnd` was frozen at 13 480 and its `num` was zero all run.
The B-fix's own mechanism is what §4.210 measured directly (refusals 13 → 0, `first_seen` 0 everywhere, `below`
advancing), and the cell now reads healthy on all three arms.

**What it did not fix, and what A is for**: on `rate100_shallow` the carrier still drops **two orders of magnitude more**
than either peer (2 261–2 465 against 16–17) and carries ~12 % less — the shallow queue is still being overflowed by the
carrier's own repairs, which remain exempt from the window.

**One guard is not met today, and it is not the fix**: clean `bulk-n` reads **12.16 / 12.05** against the plan's
13.10 and 13.35 floor, and the twin fell with it (12.86 / 12.19) while the control stayed at 65 Gbit/s. Both arms of
the same binary sit ~8 % below the earlier reading, so this is the host or the run, not the change — recorded as **not
reproduced**, to be re-established with a same-method baseline rather than quoted as a regression.

### 4.210 B is fixed: `send_gso` was fragmenting every lane's first stream packet (2026-11-10)

§4.209 left two questions: which field of the refused datagram was wrong, and why only the first packet of a lane. The
bytes answered both. What the client posted was a 17-byte credit followed by a 74-byte stream packet; what the server
refused was a **17-byte datagram whose flags said `stream`** — the first seventeen bytes of the 74-byte packet — plus a
`len=6` fragment of the same packet in the same second. A packet cut into pieces of the credit's length is not a decode
bug: it is `UDP_SEGMENT`.

**The bug, in `SendBatch::send_gso`.** It sized its segments from the **first** span, counted the spans that matched
that size, and then allowed one "shorter piece at the end" — checking only that it *was* the last one, never that it was
shorter. A run whose second datagram is *longer* than the first (the opening run of every lane: 17-byte credit, then the
first stream packet) therefore went out with `UDP_SEGMENT = 17`, and the kernel split the stream packet into 17-byte
fragments. The receiver refused them as `malformed_decode`, one lane at a time, and the number they carried — zero —
was never seen. **That is why the accepting end's first sighting was always 1 and why the cumulative frontier stayed at
zero for every product lane's whole life** (§4.182).

**The fix is one condition**: the tail must be *shorter* than the segment, or the batch is refused and the caller falls
back to one datagram per span. The test pins it (`a_longer_tail_is_refused_so_the_caller_sends_it_whole`).

**Before and after, on the artifact** (`rr-1`, clean path, `MOLEHILL_TRACE_ZERO`; traces are out of the tree):

| reading | before | after |
|---|---|---|
| `malformed_decode` refusals on a 13-lane run | **13** | **0** |
| server `first_seen` | 1, on every lane | **0, on all 90 lane-seconds** |
| client `own_below` (the frontier) | 0, forever | **11 017 / 12 934 / 15 008 / …**, within one or two of what the peer reports |

**And the cell, for the first time, reads healthy at `--scale 2`** — three arms, three rounds, `loss5`, tunnel leg:

| arm | `mhd_lane_dup_pct` | `throughput_gbps` | `rtt_p99_ms` |
|---|---|---|---|
| candidate (with the fix) | 13.0 / 13.3 / 54.0 | **0.425 / 0.542 / 0.467** | 2 032 / 1 419 / 1 405 |
| candidate twin | 18.4 / 12.3 / 13.3 | 0.361 / 0.413 / 0.432 | 2 184 / 1 724 / 1 262 |
| pre-change binary | 16.1 / 14.0 / 12.5 | 0.501 / 0.515 / 0.420 | 1 395 / 1 502 / 1 404 |

The pre-registered guard is `throughput_gbps ≥ 0.3628`; **every candidate round clears it**, against the four reverted
attempts that read 0.055–0.118. **What this run does not say**: that the fix caused the throughput. The pre-change
binary read 0.42–0.52 in the same run, and the storm was bistable before, so the honest statement is that the cell is
healthy *now* on both binaries and the fix's own mechanism is proven separately (the frontier, above). What the fix
does establish is that a lane's recovery is no longer starting from a hole at number zero.

**B's completion criteria**: `first_seen == 0` on every lane — **met**; `below` advancing — **met**; the cell's metrics
moving — **the cell is healthy and inside its guard**, with the attribution caveat above. A (the recovery-loop
re-architecture) is next, and it is the one that has to be judged on the storm when the storm is present.

### 4.209 B, first half: the missing number zero is a decoder refusal, not a lost packet (2026-11-10)

The question was where the dialer's number-0 packet goes on the product path, given the accepting end's first sighting
is always 1. Two gated traces answered it, one at each end, on a **clean** path (`rr-1`, no configured loss):

| trace | what it shows |
|---|---|
| what the client **posted**, decoded back from its own wire bytes | `credit` (unnumbered, number 0) then **`stream`, number 0** — the packet exists and left the process |
| what the server's **dispatcher saw** | the same `credit`, and then the next numbered packet is **`stream`, number 1** — number 0 never appears |
| the server's refusal line | `malformed_decode=13` on a run with **13 lanes** |

So the packet is **sent and not lost**: it arrives and the decoder refuses it. One refusal per lane, one lane per
refusal, and the missing number is exactly the one the cumulative frontier waited for its whole life. That is why
`below` pins at zero on every product lane — not loss, not the admission rule (§4.203 excluded that), but a packet the
accepting end cannot parse.

**What is still open, and how it closes.** Why that one packet does not decode. The next step is to print the first
bytes of the datagram at the `malformed_decode` site and compare them with the bytes the client posted for the same
packet — a field-by-field diff, not another hypothesis. The candidates worth checking against that diff: a sealed
frame whose length arithmetic is off for a short payload, a header the client writes after the checksum, and a
truncated write on the first send of a fresh socket.

**Reverted**: both traces were `MOLEHILL_TRACE_ZERO`-gated instrumentation and are out of the tree; the working tree is
the state §4.208 left it in, 107 tests green.

### 4.208 The fourth attempt is measured, reverted, and the conclusion goes to the human (2026-11-09)

The delayed link (§4.205, `4a67b08`) made the fourth candidate exercisable: **all 107 tests passed with the wide block,
the gated timer, the anchored declaration and the escape hatch in place.** The measurement then closed it:

| arm | `mhd_lane_dup_pct` | `throughput_gbps` | `rtt_p99_ms` |
|---|---|---|---|
| candidate | 55.5 / 58.2 / 57.1 | **0.094 / 0.107 / 0.073** | 2 612 / 1 814 / 1 395 |
| candidate twin | 56.1 / 66.4 / 90.6 | 0.069 / 0.021 / 0.101 | 1 399 / 1 400 / 1 472 |
| pre-change binary | 13.8 / 13.4 / 92.0 | **0.404 / 0.417 / 0.273** | 1 486 / 1 517 / 1 390 |

The guard is `throughput_gbps ≥ 0.3628`; the candidate misses it by three to five times. It is the best of the four —
55–58 % duplicate share against the third attempt's 62–91 %, and both arms agree, so the mechanism is real — and it is
still nowhere near the pre-change binary's *healthy* rounds (0.40 at 13 % duplicate share). **Reverted whole.**

**Four attempts, four reverts, and the pattern is now the finding.**

| attempt | what it changed | result |
|---|---|---|
| §4.203 | wide block + gated timer | `num` retirement 0 → 312 051/s, `cwnd` 13 480 → 198 156 — the retirement defect is real — but 0.055–0.092 against 0.325–0.540 |
| §4.206 | + time-anchored, capped declaration | 0.086–0.118, p99 2.7–3.9 s: **deadlock**, not storm |
| §4.208 | + escape hatch when the frontier stalls | 0.094–0.107 at 55–58 % duplicates: better, still 3–5× short |

**The conclusion, stated as a conclusion.** In this architecture — repairs exempt from the window, a timer that
declares, a cumulative frontier that pins at zero on every product lane, and a block that can only name a bounded
window behind the largest number — **the lossy path cannot be brought to the pre-change binary's healthy rounds by
changing the declaration rule.** Each attempt moved one of the four, and each was pulled back by another: widening the
block exposes more holes than the rule can admit; gating the timer stops the flood and deadlocks; adding evidence
without an escape deadlocks; adding the escape recovers throughput to a third and no further.

**What would be needed is not a fifth variation.** It is a recovery loop whose parts are designed together: repairs
*inside* the window (so the flight cannot grow to 30× `cwnd`), a frontier that cannot pin (so the cumulative path
stays alive), an acknowledgement whose reach scales with the flight (so nothing is stranded), and a declaration rule
with both evidence and an escape. That is a re-architecture of the recovery path, not a patch, and it is the human's
call — which is exactly what the fourth pre-registration said would happen if this failed.

**Committed from this round: nothing in the engine.** The tree is `4a67b08`'s state, 107 tests green. The four
attempts' designs and numbers are in §4.203–§4.208 and in the plan's D3 pre-registrations; none of them is in the tree.

### 4.207 The fourth candidate compiles and its rule is right, but the harness cannot exercise it (2026-11-09)

The fourth candidate was implemented: the wide block, the gated timer, the time-anchored capped declaration, and the
**escape hatch** — when the acknowledgement frontier has not advanced for a smoothed round trip, the clock may declare
up to eight records, oldest first, no more often than a reordering window apart (`Recovery::escapes`).

It compiles, the whole recovery and wire suite passes with the new rule, and **four connection tests do not**: the hole
in each is never re-sent, so the stream delivers nothing. The ledger from one of them shows why the rule cannot fire
there:

```
sent=8000 rep=0(0%) pkt=6 ack=0 num=6652 pfx=0 late=0 loss=0t/0m probe=0 grow=6652
```

`num=6652` (bytes retired by number) with `rep=0` and no declarations: the receiver named every record it received, the
sender retired them, and the *hole* — the first packet, the one carrying the stream's first byte — is never declared
because the anchor it needs is `smoothed/4` away and the harness's `smoothed` is an artefact of its own batching: the
ack's round trip is "however long the batch took to drain", not a path. Widening the batch spacing to 20 ms made it
*worse* (six tests failed instead of four), which is what an artefact looks like when you push on it.

**So the blocker is the same one as §4.204, one level deeper.** Stepping the clock per packet was necessary and is
landed (§4.205); it is not sufficient, because a rule about *time* needs a link whose **delay is a number the test
chooses** — one-way latency, an acknowledgement clock, and a queue — rather than a side effect of how many packets a
pump happened to move. That is the harness the fifth attempt needs, and it is a change to the test link, not to the
engine.

**Committed from this round: nothing in the engine.** The tree is the state §4.206 left it in, 107 tests green. The
fourth candidate's design stays in the plan; its implementation was reverted with its measurements unrun, and that is
stated rather than implied.

**Where this leaves the mechanism family**: three attempts measured and reverted (§4.203–§4.206), one implemented and
reverted before it could be measured (this one). The next step is not a fifth variation of the rule — it is the link
harness that can tell the rule apart from its own scaffolding.

### 4.206 The anchored declaration fails too, and the failure says why (2026-11-09)

The three pieces of §4.204 were built together — wide block, gated timer, time-anchored and capped declaration — with
all 107 tests green, and measured on the same cell, three arms, three rounds, in one run:

| arm | `mhd_lane_dup_pct` | `throughput_gbps` | `rtt_p99_ms` |
|---|---|---|---|
| candidate | 90.6 / 68.0 / 61.9 | **0.086 / 0.118 / 0.092** | 3 878 / 3 347 / 2 729 |
| candidate twin | 76.0 / 83.9 / 79.2 | 0.172 / 0.137 / 0.028 | 923 / 1 640 / 1 477 |
| pre-change binary | 14.5 / 13.9 / 44.5 | **0.517 / 0.364 / 0.496** | 1 671 / 1 402 / 1 394 |

The guard is `throughput_gbps ≥ 0.3628`; the candidate misses it by three to four times and its tail doubles. **So it
is reverted whole**, and this is the third mechanism in this family to fail.

**The failure is informative, and it names the mistake.** With the timer gated and the threshold anchored, almost
nothing declares any more: a hole needs a packet sent a quarter of the *smoothed* round trip later to have been
acknowledged, and on a 100 ms path with a window that has stalled there is no such packet. So losses are never
repaired, the stream stalls, and the numbers above are a carrier that stopped recovering rather than one that
recovered too much. **The timer is not only the amplifier — it is also the only thing that can break a stall, and the
gate removed exactly that.**

**What the next attempt has to be, stated as a rule rather than a patch.** A declaration needs both properties at
once: *evidence* (a later packet was acknowledged past the hole) **and** *an escape* (when no acknowledgement has
advanced for a while, the timer may declare — bounded, oldest first, at most a few records). The first alone deadlocks
as measured here; the second alone is the storm of §4.203. `oldest_flight_age` already exists for the escape hatch.

**Not pursued further in this round**: the failing combination is well enough understood that the next change should
be designed as that two-part rule, not as another tweak of these three.

### 4.205 The harness prerequisite is in: the fake clock lets time pass between packets (2026-11-09)

§4.204 named the blocker and this is the first half of it, landed on its own so that it can be shown inert:

- `Link::pump` now stamps every datagram **a spacing after the one before it** (`2 ms`) instead of giving a whole
  batch one instant, and delivers the acknowledgements after the batch.
- The manual `poll_transmit(now, …)` loops in the connection tests go through `Link::next_a` / `next_b`, which stamp
  each packet after the previous one.

**With the declaration rule unchanged, all 107 tests pass** — so the harness change moves nothing on its own, which is
what makes it safe to land before the rule it exists for. And it removes the objection that stalled §4.204: a test
that wants "a hole and a packet that overtook it" can now say so in time.

What is left for the next change, and it is one change: the three pieces of §4.204 plus the expectations of the seven
connection tests whose scenarios were written against a clock that never advanced. The harness can express both shapes
now, so those tests can be rewritten to `pump_spaced(now, gap)` and to assertions about *time*, not about counts.

### 4.204 The next candidate is designed and blocked on the fake clock, not on the engine (2026-11-09)

The evidence from §4.203 defines one candidate, and this entry records its design and the reason it is not in the tree
yet. Neither is a change of direction: both are the same fix.

**The design.** Three pieces, and they only work together:

1. **A wider acknowledgement block** — word 0 plus up to seven tail words, 512 numbers, variable length, built by the
   receiver from the holes it actually holds, `AHEAD` 256 → 1024. Measured to work mechanically (§4.203: `num`
   retirement 0 → 312 051 per lane-second, `cwnd` 13 480 → 198 156).
2. **A timer that only fires on its own deadline** — `Recovery::on_timeout` must compare `now` with its armed timer
   before *declaring*; the probe path stays on every pump tick, which is what keeps a shallow hole's repair at ~2 ms.
3. **A declaration anchored on time, not on a count** — a record is lost when it is unnamed by the acknowledgement
   **and** a packet sent a reordering window later has been acknowledged. The window is a quarter of `loss_delay`, so
   it tracks the path. Plus a cap of [`MAX_DECLARES_PER_ACK`] records per acknowledgement, oldest first, because a
   declaration is a burst and repairs are exempt from the window — the amplifier §4.203 measured.

**Why it is not landed.** Piece 3 needs the fake clock to advance *between* packets, and the test harness does not do
that: `Link::pump(now)` stamps a whole batch with one instant, so a hole and the packets that overtake it carry the
same send time and the anchor difference is zero. Seven connection-level tests and two recovery tests depend on that
shape, and rewriting them is a change to the harness, not to the engine — with its own verification (the harness must
still be able to produce the count-rule cases the current tests describe).

**So the next step is the harness, and it is a step with a definition of done**: `Link` gains a clock that advances per
packet by a configurable spacing, the seven tests are rewritten to that clock with their *intent* unchanged, and only
then does piece 3 go in with its own A/B — the same cell and the same pre-registered guard as §4.203
(`throughput_gbps ≥ 0.3628`, `rtt_p99_ms ≤ 1 412`, `transport_loss_detect_us ≤ 20 ms`, clean `bulk-n ≥ 13.10`).

**What is committed from this round: nothing in the engine.** The tree is the state §4.203 left it in, 107 tests green.
That is deliberate: a half-landed declaration rule that the harness cannot exercise is a defect this repository has
already paid for once.

### 4.203 The storm's mechanism, found and measured: a lane whose records can never be retired by number (2026-11-09)

The per-lane ledger from a storming arm and a healthy arm of the **same run** names the state, and it is not
congestion:

| reading | storming lane | healthy lane |
|---|---|---|
| `num` (records retired by number) | **0 for the whole run** | 500 699 → 9 885 787 per second |
| `grow` (window-growth events) | **0** | 12 141 → 116 014 |
| `cwnd` | **13 480** (its initial ten packets), never moves | 25 631 → **141 645** |
| `flight` | 400–3 000 % of `cwnd` (repairs are window-exempt) | within `cwnd` |
| `loss` | 0 threshold / **20 306** timer per second | 24 threshold / 4 973 |

So the storm is: **records are never retired by number → the window never grows → new data cannot be admitted →
the repairs, which are exempt from the window, are all the path carries → 80–90 % of the wire is re-sends.** The
window is not too small *because of congestion*; it is small because the only retirement path left is the
per-stream byte prefix, which cannot feed the growth hook.

**Why nothing is retired by number.** `Ack::contains` reached exactly **64 numbers** behind `largest`, so any record
older than that was invisible to the acknowledgement and could only be retired by the prefix. And the cumulative
frontier — the one path that would cover old numbers — is pinned at **zero on every product lane**, because the
dialer's number-0 packet never reaches the accepting connection: the server's `first_seen` is **1** in 4 of 4 lanes,
every run. A trace at the admission point shows the opening *credit* dropped exactly as designed (unnumbered, not an
opening) and **no stream datagram refused at all** — so number zero never arrives at the dispatcher, and the cause is
still open. The bare carrier probe does see number zero, so the loss is in the product path.

**Two changes were built and both are reverted, on the pre-registered guard.**

1. **The timer only does what a timer does**: `Recovery::on_timeout` must wait for its own deadline before *declaring*
   losses; the probe path is untouched. Two tests pin it (`a_pump_tick_declares_nothing_before_the_timer_expires`,
   `a_tick_with_nothing_stale_still_probes_one_range`).
2. **A wider acknowledgement block**: word 0 plus up to seven tail words (512 numbers), variable length, built by the
   receiver from the holes it actually holds; the memory bound `AHEAD` went 256 → 1024, and the shadow bitmap beside
   the hole set was deleted rather than kept in sync.

**The wider block works, and that is the important measurement.** With it, `num` retirement went from **0 to
6 312–312 051 per lane-second** and `cwnd` grew **13 480 → 198 156** — the retirement defect is real, and the block
width was its cause.

**And the cell got worse**, which is why it is reverted. Three arms, three rounds, same run: candidate
`dup 64.1 / 70.3 / 76.7` at `0.055–0.092 Gbit/s`; its twin `62.4 / 79.1 / 65.7` at `0.044–0.093`; the **pre-change
binary** `13.4 / 92.0 / 92.2` at `0.325–0.540`. The pre-registered guard is `throughput_gbps ≥ 0.3628`, so the
candidate misses it by four to eight times, while the old binary still reaches `0.54` in its healthy round.

**Why it got worse is visible in the same numbers**: an acknowledgement that can name 512 numbers names *many*
holes, and the rule that declares a hole lost "three numbers behind the largest" then declares all of them at once.
The wider block feeds the mass declaration. **A wider block is only safe with a declaration rule that does not read
queueing delay as loss** — that pairing is the next candidate, and it is now defined by evidence rather than guessed.

### 4.202 The human's ruling: a defect is not deliverable, so D3 reopens on the timer (2026-11-09)

Two instructions arrived together, and they change what this stage is for.

**First: mhd has to be a complete protocol, with no known defect.** It is going to sit beside the TCP carrier as the
basis for later design decisions, so a quarter-throughput lossy path is not a trade-off to be documented — it is a
blocker. That retires the "closed as an explicit falsification" framing of §4.195: a falsification proves the
protocol is **not ready**, which is a stage result but not a deliverable.

**Second: measurement choices are mine to make.** No more waiting on a human for "should this cell be judged by
throughput or by the duplicate share", or "may I build an older engine to tell a regression from an environment".
If a question can be answered by running something, it gets run.

**So D3 reopens, with the third candidate pre-registered before any code moves** (plan, *D3 第三次预登记*):

**The candidate: the timer only does what a timer does.** `Recovery::on_timeout` must wait for **its own deadline**
before it *declares* losses; the probe path is untouched (one range per tick, which is what keeps a shallow hole's
repair at ~2 ms).

**Why this one, from three measured facts.** `pump::wait()` caps its deadline at `READ_POLL` whenever a stream is
live, and that cap arrives as `Wake::Timer` (`pump.rs:767`, `:976`). `Recovery::on_timeout` never compares `now`
with its own timer — it clears it and decides (`recovery.rs:763`) — so **every millisecond** it either probes (when
nothing is stale) or **declares the whole stale set lost and re-sends it** (`recovery.rs:780–830`). And the stale set
is mostly not loss: 80–90 % of declarations come from the timer (§4.189), and the shaped cells storm without any
configured loss at all because the carrier's own re-sending fills the queue (§4.200). Queue → declaration → re-send
→ deeper queue is the loop.

**The criteria, fixed before the run** (they are in the plan, and this entry is the copy that travels with the
record): cell `cost` + `loss5` + tunnel leg + `--scale 2`, two rounds and the A/A twin; **primary
`mhd_lane_dup_pct`** against 5 % materiality and the cell's own 4.9 % floor; **guards** `throughput_gbps ≥ 0.3628`
(the acceptance floor — the candidate has to *double* today's 0.1843, not merely not-worsen), `rtt_p99_ms ≤ 1 412`
ms, `transport_loss_detect_us ≤ 20` ms (the shallow hole must stay at millisecond scale — latency outranks
throughput), clean `bulk-n ≥ 13.10` Gbit/s and `rate100_shallow` no worse than today. Any guard broken, the whole
change goes back.

**Status: pre-registered, no engine code touched yet.** The next commit is the change plus its unit tests, then the
A/B.

### 4.201 The ratio floor lands, `jitter` holds, and a warm-up round breaks that cell (2026-11-09)

**The floor first, because two samples in §4.200 needed it.** `cpu_s_per_gbit` 3 762 and
`wire_per_visitor_byte` 436.8 came from cells that had carried under half a megabit: a ratio over a stalled cell
describes the stall. `model.MIN_RATIO_GBPS = 0.001` (1 Mbit/s) now makes both metrics absent below it, while
`offered_gbps` keeps reporting what the visitor actually offered — so a stalled cell shows a small offer and two
dashes, not a spectacular ratio. Declared in `model.py` because it decides whether a metric exists (it is part of the
method fingerprint), stated on the benchmarks page in both languages, and it fired in the broken run below:
`offered_gbps = 0.0001`, both ratios absent.

**`jitter` holds** (`cost`, tunnel leg, two measured rounds, 356.7 s):

| arm | `throughput_gbps` | `offered_gbps` | `rtt_p99_ms` | errors |
|---|---|---|---|---|
| molehill | 1.7813 / 1.8427 | 1.60 / 1.79 | 155.2 / 168.2 | 0 % |
| molehill~aa | 1.8685 / 1.7383 | 1.68 / 1.56 | 161.3 / 155.5 | 0 % |

Nearly two Gbit/s through 20 ms ± 5 ms of jitter, a 155–168 ms tail, no errors: the cell holds and there is no
repair loop.

**But the first attempt at this cell was broken, and by a documented option.** With `--warmup-rounds 1` the
*first* arm of every round ran a **0.5 s** stage while the twin ran 62–68 s — `window_s` 0.508, 0.499, 0.498 against
67.7, 62.8, 62.8 — so its throughput was absent rather than low, and the twin read 1.7–2.1 Gbit/s beside it. The same
command without the warm-up round is clean on both arms. **A warm-up round is not free on this cell**, and a run that
reports an absent primary because of one is a measurement defect, not a reading.

### 4.200 The storm is not loss-specific: both shaped cells storm where their records were clean (2026-11-09)

`rate100` (100 Mbit shaper on the carrier leg) twice, the second after killing eight harness servers a previous run
had leaked:

| run | `throughput_gbps` | `rtt_p99_ms` | `dropped_packets` | wire/visitor |
|---|---|---|---|---|
| first | 0.074 (one sample; the other degenerate) | 4 138 / 70.6 | 132 857 / −19 | 13.6 / **3 762** `cpu_s_per_gbit` |
| second | 0.0765 / 0.0681 | 3 803 / 122.3 (flipping by round) | 89 783 / 618 112 | 1.43 / **436.8** |

**Against §4.168's 93.5 % of the shaper, today reads 68–77 % with a tail that flips between 122 ms and 3.8 s by
round, and 90 000–620 000 drops.** Two rounds are enough to say the cell is not in the state its record describes.
The same is true of `rate1000` (§4.197: 79 % of the shaper, 0.85 s tail).

**And that is the finding worth more than either number: the storm is not a loss-cell phenomenon.** These cells
configure no loss at all — the loss is the shaper's queue overflowing, which the carrier's own re-sending causes. So
the defect reproduces wherever the carrier can build a queue, not only under `loss5`, and both shaped cells in the
plan's acceptance table are downstream of it.

**What this does not establish.** That a code change caused it. The engine is identical to the baseline binary
(`git diff 346d5e3..HEAD -- src/` touches only `probe.rs`, the ledger and tests), so "environment" and "a regression
older than 346d5e3" are both open, and this session has no older binary to separate them. The distinguishing run is
named, not guessed: build the engine from the commit that produced §4.168 and run this cell on it, same method.

**Two degenerate samples are also on the record** — `cpu_s_per_gbit` 3 762 and `wire_per_visitor_byte` 436.8, each
from a round whose denominator collapsed. They are not readings; they are evidence that this cell needs its
denominator guarded before it can be quoted at all.

### 4.199 The formal `loss5` acceptance: half the floor, with a 1.4 s tail (2026-11-09)

The headline cell, run properly: `cost` + `loss5` on the tunnel leg, **`--scale 2` (120 s stages), six measured
rounds plus the twin** (1 677 s), with no statistics overhead so the throughput is the clean one.

| arm | `throughput_gbps` (six rounds) | median | `rtt_p99_ms` | wire/visitor |
|---|---|---|---|---|
| molehill | 0.1215, 0.2327, 0.1206, 0.2291, 0.1395, 0.3437 | **0.1843** | 1 412 | 1.566 |
| molehill~aa | 0.4510, 0.2276, 0.0282, 0.2250, 0.1242, 0.2451 | 0.2263 | 1 562 | 1.588 |

**Against the plan's floor of 0.3628 Gbit/s (30.5 % of the 1.19 Gbit/s clean baseline), the median is 51 % of it.**
The cell fails, and it fails by a factor the noise cannot cover — the criterion is a floor on the median of six
rounds and every round is below it.

Two things it also says, which matter more than the number:

- **The tail is 1.4 s on a 100 ms path.** The plan's priority is 延迟 > 吞吐, so this is the more serious of the two
  readings: a visitor on this path waits a second and a half at the 99th percentile.
- **The spread is still huge** — 0.12–0.34 on the same binary, 0.03–0.45 on its twin — so this cell can only ever
  support a *floor* claim, not a ratio. That is a property of the defect, not of the run: the storm's presence is
  what varies, and six rounds of 120 s do not average it away.

### 4.198 D4's `transport` cell holds, and the six-criterion picture so far (2026-11-09)

**`transport`, clean** (dev profile, two measured rounds plus the twin, 12.2 s): the carrier's own numbers, with the
bare TCP socket as the control.

| arm | open p99 (µs) | first-byte p99 (µs) | recovery p99 (µs) | errors |
|---|---|---|---|---|
| molehill (fresh / reuse) | **3.0** / — | 73.5 / 80.5 | 4.5 / 4.0 | 0 % |
| molehill~aa (fresh / reuse) | 3.0 / — | 70.5 / 68.5 | 4.5 / 3.5 | 0 % |
| control (TCP, fresh / reuse) | **48.0** / — | 22.0 / 30.0 | 15.5 / 16.5 | 0 % |

An mhd stream opens in 3 µs against a TCP connect's 48, its round trip is ~2.5× the bare socket's, and the wait
after the first byte is a quarter of the control's. That is the §4.171 record reproduced with the twin beside it,
and the criterion for this cell — the four `transport_*` numbers inside their floors — **holds**.

**D4's six criteria, as the cells now stand.** Only the cells that have been run in this stage are listed; the
formal 120 s `loss5` and the clean interactive numbers are next.

| criterion | state |
|---|---|
| tunnel-leg `loss5` `throughput_gbps` | **fails, known**: the storm is steady at 120 s (§4.191: 0.011–0.252 Gbit/s, 81–91 % duplicate share) |
| `rate100_shallow` against peers | **fails**: 20 % less carried, two orders of magnitude more drops (§4.197) |
| `rate100` / `rate1000` | `rate1000` **does not reproduce its record** (79 % of the shaper, 0.85 s tail); unreconciled (§4.197) |
| clean / `rtt100`, `bulk-n ≥ 13.35` | **undecided, at the boundary**: 13.10 median, twin's best 13.345, no same-method baseline (§4.196) |
| `loss1` and the jitter family | `loss1` **holds** (4.2–5.3 Gbit/s, 100–128 ms tail); jitter not run |
| `transport` | **holds** (this entry) |

**So the acceptance is going to be a split verdict, and that is the honest one**: the carrier's protocol-level
numbers and 1 %-loss behaviour hold; the lossy and shallow-queue cells fail on the defect D3 could not fix; one
cell sits on its floor; one no longer reproduces its record.

### 4.197 D4 continues: the shallow-queue defect reproduces, and `rate1000` no longer reads like its record (2026-11-09)

**`rate100_shallow`, `bulk-1`, against the two peers** (dev profile, two measured rounds plus the twin, 108.9 s).
This is the second defect cell in the plan, and it has not moved:

| arm | `throughput_gbps` | `dropped_packets` |
|---|---|---|
| rathole | 0.0957 / 0.0957 | 16 / 16 |
| frp | 0.0952 / 0.0951 | 14 / 16 |
| molehill | 0.0688 / 0.0833 | 4 664 / 1 605 |
| molehill~aa | 0.0743 / 0.0756 | 1 385 / 1 324 |

mhd carries about **20 % less** than either peer and drops **two orders of magnitude** more, exactly as §4.176
measured. The plan's criterion for this cell — "throughput no longer behind its peers, and its own drops down" —
**fails**, and it fails for the same reason the lossy cell does: the carrier's own re-sending overruns a shallow
queue.

**`rate1000` on the carrier leg** (`cost`, `--scale 1`, two rounds plus the twin, 383.9 s):

| arm | `throughput_gbps` | `rtt_p99_ms` | `cpu_s_per_gbit` | wire/visitor | drops |
|---|---|---|---|---|---|
| molehill | 0.7919 / 0.7940 | 824.6 / 876.1 | 2.092 / 2.093 | 1.224 | 0 / 0 |
| molehill~aa | 0.8080 / 0.7936 | 781.3 / 856.5 | 2.046 / 2.129 | 1.20–1.23 | 0 / −1 |

**79 % of the shaper with a tail near 0.85 s and 22 % duplicate wire, on a 2 ms path with no drops at all** — so the
tail is the carrier stalling itself, not a queue. The P1 record for this cell (§4.168) reads 93.8 % of the shaper
with a tail two orders of magnitude smaller, and **the two are not comparable as they stand**: different profile,
different round count, and no fingerprint check has been done between them. So this cell is recorded as **does not
reproduce its record**, with the reconciliation named as the next step for it rather than asserted as a regression.

**What D4 has so far, out of six criteria.** `loss1` holds; `bulk-n` sits exactly on its floor and is undecided
until a same-method baseline exists; the shallow-queue cell fails; `rate1000` does not reproduce its record and is
unreconciled. The remaining cells — `transport`, the clean interactive numbers, and the formal 120 s `loss5` — have
not been run in this stage.

### 4.196 D4 begins: `loss1` holds, and `bulk-n` sits exactly on its floor (2026-11-09)

D4's acceptance cells, run on the tree that has no fix in it. Two of the six so far, both with the A/A twin.

**`loss1` on the carrier leg** (`cost`, `--scale 1`, two measured rounds plus the twin, 373 s):

| arm | `throughput_gbps` | `rtt_p99_ms` |
|---|---|---|
| molehill | 5.271 / 4.204 | 119.6 / 105.3 |
| molehill~aa | 4.235 / 4.223 | 128.5 / 100.1 |

1 % loss costs about a fifth of the clean rate and leaves the tail in the hundreds of milliseconds, which is the
published shape rather than a new one; nothing here is worse than the record. **And the new metric reported itself
absent with a reason** — this run did not set `MOLEHILL_MHD_STATS`, so `mhd_lane_dup_pct` is a typed absence rather
than a zero, which is the behaviour §4.187 designed and this is its first real run proving it.

**`bulk-n` clean, the 85 % guardrail** (`throughput_gbps`, two measured rounds plus the twin, 70.7 s):

| arm | `throughput_gbps` |
|---|---|
| molehill | 13.168 / 13.023 (median **13.10**) |
| molehill~aa | 13.227 / 13.345 (median 13.29) |
| control (no tool) | 62.920 / 62.943 |

The criterion in the plan is `bulk-n ≥ 13.35 Gbit/s`. **The median is below it and the twin's best round is 13.345 —
the cell is sitting exactly on the floor, not above it.** Two honest statements follow, and neither is a claim yet:

1. **It is not a measured regression.** 13.35 came from 85 % of a **15.840 Gbit/s** baseline taken under an earlier
   method; a comparison across methods is one this model refuses (`analysis.comparability`), so nothing here says
   throughput fell. What it says is that the floor and today's reading are the same number to three digits.
2. **It is not a pass either.** D4 needs a *same-method* baseline for this cell before it can say "85 % of it", and
   that baseline does not exist yet — the last one is method-incomparable by construction.

So D4's fourth criterion is recorded as **undecided, at the boundary**, and the next step for it is to take a
same-method baseline of this cell (the plan's own re-baseline rule) rather than to quote 13.10 as a regression or
as a pass.

### 4.195 D3 closes as a falsification: four directions measured, none of them the fix (2026-11-09)

The plan's D3 asks for "a fix **or an explicit falsification**". The last four rounds produced the second, and this
entry closes the stage on it — not on a fix, and not on "acceptable".

| direction | verdict | evidence |
|---|---|---|
| byte-range acknowledgement (what the peer holds above its prefix) | **falsified** | mechanism fired (`rng` 21–25 MB/round) but the pre-registered primary could not resolve, and on the new metric the candidate was *worse* in healthy rounds: 25–30 % against the baseline's 14.5 % (§4.186–§4.187) |
| admit repairs against the window | **falsified** | stormed in 3 of 6 rounds against the baseline's 1, throughput −21 %, reproduced by its own twin (§4.188) |
| RACK-shaped delivery-time detection | **premise refuted** | the shallow cell reads 2.3–2.6 ms on a 200 ms path *with the round trip seeded*, because the pump probes on its 1 ms tick — there is nothing slow to fix (§4.194) |
| bound the unconditional probe (this entry's own candidate) | **not worth it** | measured from the archived runs: probe bytes are **2.4–3.5 %** of what the lanes post (2.4 / 2.8 % at `--scale 2`, 3.0–3.5 % at `--scale 1`), and the change would also push a shallow hole's repair from ~2 ms out to the RTO — a throughput gain paid for in latency, against the plan's own 延迟 > 吞吐 ordering |

**What the defect is, stated as it now stands.** On a carrier path that loses 5 % of datagrams, the lane settles into
a state where most of the wire is repairs (68–92 % duplicate share), the window stays small, and the cell carries a
tenth to a quarter of what a clean path does. The declaration that starts it is the **stale branch** — 80–90 % of
declarations come from the clock rather than from later-packet evidence (§4.189) — and every candidate that tried to
change what happens *around* that declaration failed or was refuted.

**What is explicitly not claimed here.** That the defect is unfixable. Four directions were measured and closed;
the fifth is not named, and finding it needs a new hypothesis, not another attempt on one of these four.

**So D3 closes, and D4 opens with the defect on the record.** The acceptance cells now produce a verdict that says
so, which is what the plan asks for: a defect kept as a defect rather than dressed as a trade-off.

### 4.194 The cell's real reading refutes RACK's premise: the carrier probes on the pump's tick (2026-11-09)

§4.193 left the cell measuring a 2.2 ms "repair" on a 200 ms path and blamed a missing round-trip sample. The
warm-up was added (a throwaway exchange on the same lane, `--warmup-ms 400`; the drop box now counts **streams**
rather than datagrams, `--drop-stream 2`, and matches the repair on stream **and** offset, because two streams at
the same offset is the ordinary case). The round trip was then seeded — `srtt_us=200 072` on the shaped leg — and
the repair still came **2.3–2.6 ms** after the drop.

**So the number was never about `loss_delay`, and the reason is in the pump.** `wait()` caps its deadline at
`READ_POLL` (1 ms) whenever a stream is live (`pump.rs:767`), and that cap arrives as `Wake::Timer`, which calls
`Conn::on_timeout` (`pump.rs:976`). `Recovery::on_timeout` does **not** compare `now` with its own timer — it clears
it and decides (`recovery.rs:763`): if nothing is older than `loss_delay`, `stale` is empty and it takes the
**probe** branch, which re-sends the oldest outstanding range as a new number. On a lane with a live stream that has
anything in flight, that is **one re-send per millisecond, with no evidence required**.

**What that means, in the two places it matters.**

- **The shallow-flight cell is measuring the probe cadence, not loss detection.** A hole in a three-packet flight
  is re-sent about two pump ticks after it is dropped. There is nothing slow here for a delivery-time detector to
  fix: **RACK would not improve this cell**, and its premise — "the declaration waits for the clock" — was an
  artefact of the protocol cell calling `on_timeout` once, by hand, at 500 ms.
- **On a wide flight the same rule is a tax.** The ledger's own `probe=` counts on the storm lanes of §4.188 were
  290–314 per second, i.e. about 3.2 Mbit/s per lane of unconditional re-sends; and when records *do* age past
  `loss_delay`, the stale branch adds the mass that dominated §4.189's 80–90 %.

**What this does to the decision, stated plainly.** Branch ① (re-open RACK) has lost its justification by
measurement rather than by argument: the carrier is already re-sending a shallow hole at pump cadence, so the cell
that was built to price RACK reads ~2 ms in its favour already. The defect the cell *does* expose is the opposite
of the one the plan was chasing — **an unconditional re-send per tick** — which is a different candidate (bound the
probe rate or require evidence for it), and a different plan change.

**The cell is still worth what it cost**: it is stable (A/A floor 4.2 %), it is on the shaped path, and it is the
instrument that would price *that* candidate. What changed is which candidate it argues about.

### 4.193 The shallow cell is wired into the model, and its first shaped reading is a surprise (2026-11-09)

The cell from §4.192 is now a scenario with a metric rather than a hand-run binary: `transport-loss` runs the
three processes (server in the server namespace, drop box in the visitor's, client dialling the box) and reports
`transport_loss_detect_us`. It is **diagnostic** — `control=False`, stated in the plan and the docs — because a
path with no carrier in it has no loss detector, so there is no control arm to compare against; a *change* is
judged by comparing two runs of the same cell. `just bench-selfcheck` went 774 → **791**, both languages carry the
metric and the scenario row, and the docs gate passes.

**First shaped run**: `rtt100` on the tunnel leg, two measured rounds plus the twin, 21.3 s.

| arm | `transport_loss_detect_us` | spread |
|---|---|---|
| molehill | 2 206 / 2 273 (median 2 240) | 3.0 % |
| molehill~aa | 2 272 / 2 405 (median 2 339) | 5.7 % |
| A/A floor | **4.2 %** | |

**The cell is stable** — a 4.2 % floor against the storm cell's 76 %, and two rounds already separate a 10 %
change. That was the point of building it.

**And the number is a surprise: 2.2 ms on a 200 ms path.** It is the same figure loopback gave, so the path's delay
never entered the measurement. The reason is the lane's state at the drop: **it has no round-trip sample yet**, and
`loss_delay` therefore falls back to its millisecond floor — the record looks stale after about one millisecond,
the pump notices on its next pass or two, and the range goes back out. The cell is measuring *that fallback*, not
what a 200 ms path does to a shallow flight.

**So the refinement is named rather than papered over**: the measured exchange has to come *after* a warm-up
exchange on the same lane, so an acknowledgement has already seeded the round trip, and the drop index has to move
past the warm-up's datagrams. Then the shaped number becomes path-dependent — on a 200 ms path the declaration
should wait for `loss_delay` ≈ 225 ms — and the cell prices the rule where the defect actually lives. Until then
its reading is a real number about a state that no shaped path reaches after its first round trip.

### 4.192 The RACK cell exists: a shallow flight, a drop box, and 2 210 µs between the evidence and the repair (2026-11-09)

§4.189 built the *protocol* cell. This is the bench one, run inside the harness with no product setting touched: the
harness gained `--role shallow`, which starts the acceptor lane, the dialer lane **and a drop box between them** in
one process. The box drops the second stream datagram (the first is the carrier's own open), timestamps the next
one through — later evidence that the dropped range is missing — and timestamps the first datagram that carries
that range again.

| reading | value |
|---|---|
| drop | 155 µs after start, offset 1 349, length 1 349 |
| later evidence through | **+9 µs** (the next packet of the same burst) |
| the dropped range re-sent | **+2 179 µs** |
| `detect_after_later_us`, five runs | 2 186 / 2 197 / 2 210 / 2 232 / 2 320 µs (median **2 210**, spread 6 %) |
| served | 2 698 of 2 698 bytes |

**It needed one read-only seam.** The box has to know which offset a datagram names, and the decoder that knows is
the carrier's own, so `probe::describe` exposes it (`Carried { stream, offset, len, fin, ack_only }`) rather than
letting the instrument re-implement the header — a second decoder is a second thing to be wrong, and the one that
lies would be the one measuring.

**What 2 210 µs is, stated carefully.** It is *not* `loss_delay`: on loopback that is about 225 µs, and the carrier
declared the loss about ten times later than that. It is the **pump's cadence** — the declaration waits for a pass
to notice the stale record, and the pump wakes at `READ_POLL` (1 ms) while a stream is live, so two or three passes
is the floor here. On a shaped path the same rule would wait for `loss_delay` instead, which is 225 ms over a
200 ms round trip. **So the cell measures the rule, and the rule's delay is whichever is later: the clock's floor
or the pump's poll** — and the model has no metric for either yet.

**Boundary of this first version, and what it changes for the next step.** Both lanes are loopback, so the number
above describes the rule at a zero-length path. To price the rule where the defect lives, the drop box has to be a
process of its own (`--role relay`) sitting on the shaped leg between a normal server and client — that is the next
step, and only after it does declaring a `model.METRICS` entry make sense, because a metric is a claim and this
cell is not yet on the path the claim would be about.

### 4.191 A two-minute stage turns the storm from a coin flip into the steady state, and the metric becomes judgeable (2026-11-09)

§4.190 concluded that the cell was the problem, not the statistic. One probe settles it: the same cell with
`--scale 2` (120 s stages) instead of 60 s.

| | `--scale 1`, six rounds (§4.188) | **`--scale 2`, two rounds** |
|---|---|---|
| candidate `mhd_lane_dup_pct` | 13.7, 14.2, 14.8, 79.9, 92.0, 85.8 | **86.7, 90.7** |
| twin | 14.0, 82.3, 14.1, 82.8, 12.9, 86.6 | **89.7, 81.4** |
| A/A difference | 1.5 % | **4.0 %** |
| **A/A floor (what a claim must clear)** | **76.4 %** | **4.9 %** |
| `throughput_gbps` | 0.2469 median, spread 0.11–0.37 | 0.011 / 0.252 / 0.130 / 0.357 |

**A longer stage does not average the storm away; it makes the storm the steady state.** Every round of both arms
sits at 81–91 % duplicate share, so the two halves of the A/A agree to 4 %, and the floor drops from 76 % to 4.9 %.
The candidate that pulls a lane out of the storm would read ~30 against ~87 — fifteen floors away, on two rounds.

**So decision B dissolves, and decision A gets simpler.** No new statistic is needed and no metric has to change:
the claim rule stays exactly as written, and the cell to judge a candidate exists — `cost`, tunnel leg, `loss5`,
`l4-mux8`, **`--scale 2`**, two rounds plus the A/A twin. What the 60 s stage was measuring was *whether* the
storm had started by the time it ended, which is why it read 14 % in half the rounds and 90 % in the rest.

**And it sharpens the product statement.** On this path the carrier needs about two minutes to settle into the
regime where nine bytes in ten are re-sends; the 120 s readings are 0.011–0.252 Gbit/s, i.e. a tenth to a quarter
of the clean path. That is the defect the plan exists for, now measurable in a shape that can be claimed on.

### 4.190 A bistable metric cannot carry a claim under the model's own floor rule (2026-11-09)

The metric from §4.187 was built so the next candidate could be judged. Reading the last A/B's own noise table
(§4.188) shows the judging is still not possible, and the reason is worth more than the metric:

| reading | value |
|---|---|
| A/A paired difference, `mhd_lane_dup_pct` | **1.49 %** — the pairing is tight when neither half storms |
| A/A **scatter** (the floor the model uses) | **76.4 %** (36.8 points) |
| why | the twin stormed in 3 of its 6 rounds, so its own half-range *is* the storm |
| candidate vs baseline, paired by round | candidate **higher in 5 of 6**, median +2.86 points |

**The two readings disagree because the quantity is bistable.** Paired, the same binary differs by 1.5 %; unpaired,
its own scatter is 76 %. The model's rule is "the floor is the largest of the readings", so on this metric the floor
is the storm itself, and **no candidate can clear it** — not even the falsified one, which is *worse* in five rounds
of six and still inside the floor. That is the same defect the plan recorded in §4.186 wearing different clothes:
the number exists, and the rule that turns numbers into claims cannot use it.

**What a future pre-registration has to do about it, decided before any run:**

1. **Declare a stable statistic.** The share of rounds above a storm threshold (50 points), or the median of the
   *lower* half, is stable enough for the same A/A: the twin would read 3/6 and the candidate 3/6 against a
   baseline of 1/6. This is a metric declaration change, and it has the same cost as any other: registry, both
   languages, self-check, and it must be written before the run it judges.
2. **Or make the cell deterministic.** Both halves of an A/A must be driven into the same state, or neither — the
   storm appears in one to three rounds out of six on the same binary, so a cell that leaves it to chance cannot
   produce a floor worth quoting.

**And this is not a reason to weaken the floor.** A 76 % floor on a metric that swings 12→92 is honest about the
measurement; the dishonest move would be to quote the 1.49 % paired difference because it is smaller. The rule
stays; the *statistic* or the *cell* has to change, and the change has to be declared before the run.

### 4.189 The cell RACK was refused for now exists, and the bench says the clock does 80–90 % of the declaring (2026-11-09)

§12.5 closed RACK with a condition rather than a verdict: *"a cell where a stream keeps two or three packets in
flight"* did not exist, so a reordering- or delivery-time-based detector could not be judged. Both halves of that
condition are now answered, and neither answer decides the plan by itself.

**The protocol-level cell exists.** `a_middle_packet_of_three_in_flight_waits_for_the_clock_despite_later_evidence`
(in `recovery.rs`) builds exactly that flight — three packets, the **middle** one dropped — and measures the
current rule:

| | measured |
|---|---|
| the later packet's acknowledgement | arrives at **10 ms**, and is proof the middle one is gone |
| what `on_ack` declares from it | **nothing** — the threshold needs three later packets and a flight of three has one |
| what the clock does | names it, and never earlier than the timer: **20 ms** on the small-flight floor, `MIN_RTO` = **200 ms** as soon as the flight is wider |

So the gap a RACK-shaped rule would close is stated in milliseconds rather than asserted: **the evidence is in hand
10 ms after the send and the declaration waits for a floor.** The cell is deterministic, needs no network, and is
the thing a re-opened plan would pre-register against.

**And at the bench the clock is what declares, by a wide margin.** Reading `loss=Nt/Nm` over the busy lanes of the
last A/B (§4.188, `l4-mux8`, tunnel leg, `loss5`, six rounds):

| arm | threshold declarations | timer declarations | timer share |
|---|---|---|---|
| candidate | 160 529 | 689 140 | 81.1 % |
| candidate twin | 160 954 | 620 099 | 79.4 % |
| baseline | 251 516 | 2 167 198 | **89.6 %** |

**Eight or nine declarations in ten come from the clock, not from later-packet evidence**, on both builds. That is
the same finding as the protocol cell, at the scale where the throughput is lost — and it is why both falsified
candidates failed: they changed what happens *after* a declaration, while the declaration itself is what this path
is drowning in.

**What this does and does not change.** It satisfies the plan's *stated* condition for revisiting RACK at the
protocol level. It does **not** satisfy the part that mattered: there is still no **bench** cell in which a stream
carries two or three packets — the carrier's window is not configurable, and no condition in the model makes a
stream's bandwidth-delay product three packets. So a re-opened RACK could be *shown correct* on the deterministic
cell and could not be *priced* on a shaped one; that distinction is exactly what the human's decision has to weigh,
and it is why this entry records the cell rather than starting the change.

### 4.188 The repair budget made the storm **more frequent**, and it is reverted too (2026-11-09)

D3's second pre-registered candidate: admit a repair only while the re-sent bytes in flight are under the window
(`repair_flight < cwnd`), which bounds a lane to one window of repairs. Implemented in `397ece1`, measured against
the `346d5e3` binary in the pre-registered cell — `cost`, tunnel leg, `loss5`, `l4-mux8`, `--scale 1`, **six**
rounds, `--aa` plus `--ab-arm` — and reverted on its own verdict.

| arm | `mhd_lane_dup_pct` per round | median | `throughput_gbps` median |
|---|---|---|---|
| candidate | 13.7, 14.2, 14.8, **79.9, 92.0, 85.8** | **47.3** | 0.2469 |
| candidate twin | 14.0, **82.3**, 14.1, **82.8**, 12.9, **86.6** | 48.2 | 0.2469 |
| baseline | 14.0, 12.6, 14.3, 13.4, **87.8**, 14.8 | **14.2** | 0.3146 |

**The candidate is worse, and the twin says it is the binary and not the noise.** It stormed in three rounds of
six against the baseline's one, its twin (the same build) also stormed in three, and the twin's throughput median
is identical to the candidate's to four decimals while the baseline's is 21 % higher. So the effect is far outside
both the pooled A/A and the metric's floor, and it points the wrong way: by bounding repairs, the lane frees its
window more slowly, its hole stays open longer, acknowledgements arrive later, and the timer declares more — the
gate fed the very loop it was meant to damp.

**That refutes the amplifier hypothesis, and that is worth more than the candidate.** §4.182's step 5 said repairs
exempt from the window are what sustains the storm; the measurement says the opposite is at least as true:
**repairs must keep moving, or the acknowledgement path stalls behind them.** Two candidates have now been built
on the chain from §4.183 and both were falsified — one on retirement evidence (§4.186), one on repair volume here.
What both leave standing is the *trigger*: the timer declaring a loss because an acknowledgement arrived later
than `loss_delay`, which on this path is a queueing delay the carrier created itself.

**Where D3 stands, and the decision it needs.** Two mechanisms are dead with evidence; the remaining lever is the
declaration rule, not the recovery volume and not the retirement paths. RACK-shaped delivery-delay detection is the
obvious one and it is **closed in the plan** for a stated reason — "no cell keeps two or three packets in flight
per stream" — which this cell does not change: its streams carry dozens of packets, so a RACK threshold would have
later evidence to anchor on but the cell was never the one RACK was refused for. **Re-opening it is a plan
change, not an implementation choice**, so it goes to the human rather than being started.

Also recorded here because it is the one thing this round improved permanently: the metric that made both verdicts
possible, and the discipline that a candidate is judged on the number its mechanism moves — which is why the
six-round run took 22 minutes and produced an answer instead of a fifth ambiguous "no claim cleared the floors".

### 4.187 A metric for the thing the candidate moved, and what it says about the candidate (2026-11-09)

§4.186's verdict was that no candidate on this shape could pass, because the number the mechanism moves was not a
model metric. It is one now: **`mhd_lane_dup_pct`**.

**Definition, and the two decisions inside it.** The metric is the **busiest lane's** share of the stream bytes it
posted that were a range already sent once, read from the daemons' per-lane window lines inside the stage window.

- **The worst lane, not the mean.** The carrier does this to one or two lanes while the rest look healthy
  (§4.185: 68.6 % against 12.6–15.8 %), so a mean divides the finding by however many lanes the run happened to
  have.
- **A share of the busiest lane, not a byte floor.** The first version used 1 MiB and read **98.6 % on every arm
  and every round** — it had selected the tunnels' control connections, which post two or three megabytes and
  re-send almost all of them. A tenth of the busiest lane separates a lane that carries bulk from one that carries
  a greeting, on any cell, without a constant that describes this host's traffic.

**Validated against the archived A/B** (§4.186), through the module's own API rather than by hand:

| arm | `mhd_lane_dup_pct` per round |
|---|---|
| candidate | 30.35 / 24.93 / 30.15 |
| candidate twin | 28.89 / 30.67 / 23.43 |
| baseline | 14.52 / 14.63 / **73.18** |

**And it corroborates the revert for a second reason.** The candidate avoided the baseline's 73 % storm round —
but in the two rounds where the baseline was healthy, its duplicate share (14.5 %, 14.6 %) was **lower than the
candidate's** (24.9–30.7 %). So the ranges frame was not merely unproven: on these three rounds it looks mildly
*harmful*, which is consistent with its lower throughput point estimates. `b3e9778` was right twice over.

**What this unlocks.** A future candidate on this shape can be pre-registered on a number the mechanism actually
moves, and the model now carries it end to end: a declaration with a materiality floor, a row on the benchmarks
page in both languages, `just bench-selfcheck` at **774** checks, and a **typed absence with a reason** when the
run did not enable the switch — because a run that never logged a lane has no view of this and must not read as a
clean zero.

**What it does not do.** It does not make the storm deterministic (the baseline read 14.5 % twice and 73 % once in
three rounds), so a future pre-registration still has to say how many rounds it takes to see the worst lane, and
the answer is "more than three". It also does not change the fact that this metric needs `MOLEHILL_MHD_STATS=1`
with `RUST_LOG=molehill=debug`, so a performance claim and this reading cannot come from the same run.

**What followed, and what it cost.** D3's second pre-registration named the fallback candidate — **admit repairs
against the window** — on the same `l4-mux8` shape with **six rounds** (three were shown not to be enough), judged
on `mhd_lane_dup_pct` with throughput demoted to a guard. It was built (`397ece1`), measured, and **reverted**
(`0c26311`): the candidate stormed in three rounds of six against the baseline's one and cost 21 % of the
throughput, reproducible by its own twin. §4.188 records the numbers and the refutation they carry — bounding
repairs feeds the loop it was meant to damp — and the plan's stage table now says D3 is **stopped for a human
decision**, because the only lever left is the declaration rule itself and re-opening RACK is a plan change.

### 4.186 The ranges frame was built, engaged, and **reverted**: the pre-registered cell could not judge it (2026-11-09)

D3's candidate was implemented (`3043039`), measured against the binary at `346d5e3` in the pre-registered cell,
and reverted (`b3e9778`). Both halves matter: the mechanism worked, and the experiment failed.

**What was built.** A `Ranges` frame (`Kind::Ranges`, 13 bytes fixed plus 6 per entry, at most four entries)
carrying `stream`, the contiguous `base` its deltas are measured from, and `(delta, len)` pairs. A receiver sets
`RangesOwed` when a packet lands **above** a stream's contiguous frontier and emits one report at most every 10 ms.
A sender retires every recovery record **wholly inside** a named range, samples the trip from the newest of them,
and feeds the confirmed bytes to the same growth rule a number acknowledgement feeds. It never moves the stream's
`base`: a range is out of order by definition, and a reader handed those bytes would read a hole as data. Five
tests, including the one that pins "wholly inside, never overlapping".

**The run.** `cost`, tunnel leg, `loss5`, arm `l4-mux8`, `--scale 1`, three rounds, `--aa` plus `--ab-arm` so the
same run measured the candidate, a second copy of it, and the baseline: 669.1 s, 18 samples.

| arm | `throughput_gbps` per round | median | dup (aggregate) | worst lane | `rng` retired |
|---|---|---|---|---|---|
| candidate | 0.2557 / 0.3048 / 0.2526 | **0.2557** | 22.7 % | **30.4 %** | 24.6 MB |
| candidate twin | 0.2429 / 0.0790 / 0.3366 | 0.2429 | 23.5 % | 30.7 % | 21.0 MB |
| baseline | 0.3799 / 0.3422 / 0.2973 | **0.3422** | 22.0 % | **73.2 %** | — |

**The mechanism engaged, so the run is not void.** `rng` shows 21–25 MB retired through range reports, and the
lane-level reading is what the change predicted: without it one lane sat at **73.2 %** duplicate share; with it,
the worst lane in either candidate arm was **30.4 % / 30.7 %**.

**And the experiment failed anyway.** The model's verdict is *no claim cleared the floors*, and the cell resolves
`throughput_gbps` at **53 %** — about 109 rounds would be needed to see a 10 % effect. The candidate's point
estimate was also lower than the baseline's (0.2557 against 0.3422), inside that noise but pointing the wrong way,
and one candidate round read 0.079 (a storm). **A change that might cost throughput is not kept on a lane-level
side effect**, so it was reverted whole; `git revert b3e9778` re-lands it unchanged when a cell can judge it.

**The real finding is about the pre-registration, and it is my error.** I registered a primary metric on a cell
whose own noise is five times the effect size, in the same document that says a claim must clear the run's own
measured noise. The evidence that the mechanism works is a **counter** — worst-lane duplicate share, 73 % → 30 % —
and that counter is not a model metric, so the pre-registration could not name it. Two ways out, and the next
round picks one **before** re-landing the frame:

1. **Promote the lane-level duplicate share into `model.METRICS`**, fed from the ledger lines the runner already
   archives, so the primary is the number the mechanism actually moves and the gate can police it like any other.
2. **Find a cell where the storm is deterministic** (a longer stage, or more lanes) so `throughput_gbps`
   separates by more than 100 % and survives the scatter.

Until one of those exists no candidate on this shape can pass, and a number that clears a floor by luck is worse
than no number.

**One thing that did survive the revert, because it is a harness fix and not the candidate**: the fake link now
drives `on_timeout`, as a real pump does. Without it the harness only ever repaired on the three-packet
threshold, so a hole with no later packet behind it waited for a timer that never came — which is why a change in
the datagram sequence was enough to stall `five_percent_loss_on_a_fake_link_delivers_without_storming` short of
the end. The earlier pass was luck.

### 4.185 The storm is reproducible, the pre-registration is written, and §4.182's contradiction dissolves (2026-11-09)

**Reproduction.** `cost`, tunnel leg, `loss5`, arm `l4-mux8` (eight lanes), `--scale 1`, three rounds plus the A/A
twin, 419.2 s. One lane went into the regime and its peers did not:

| lane | sent | ack | dup | late | pfx | num |
|---|---|---|---|---|---|---|
| 1054200012 | 1 570 MB | 479 MB | **68.6 %** | 50 MB | 176 MB | 333 MB |
| 1054200008 | 1 020 MB | 862 MB | 13.8 % | 98 MB | 158 MB | 812 MB |
| 1054200011 | 1 063 MB | 900 MB | 14.7 % | 114 MB | 178 MB | 840 MB |
| 1054200014 | 1 028 MB | 860 MB | 15.8 % | 121 MB | 186 MB | 796 MB |

Cell `throughput_gbps` 0.249 / 0.3749 / 0.3548 (twin 0.3035 / 0.4058), `retrans_segments` 182–208,
`dropped_packets` 47 476–62 646, `wire_per_visitor_byte` 1.17–1.19. So the doubling of lanes does not *guarantee*
the storm, but it produces it often enough to judge a change against — and the lane-level reading names which lane
paid.

**And the contradiction §4.182 recorded dissolves.** It said `flight` at 8.4 MB against `cwnd` at 102 KB could not
be explained: either something reduced `cwnd` (nothing does) or the flight counted bytes no window admitted. It is
the second, and now with a mechanism:

- a record whose bytes the peer already holds stays in the flight while neither the cumulative frontier (dead,
  §4.183) nor the 64-number bitmap nor that stream's prefix can reach it;
- a repair is admitted regardless of the window, so it can be *sent* while the window is closed.

So `flight` is "records we have not been allowed to forget", not "bytes the window admitted", and on a path where
retirement is blind it grows to whatever the peer already has. That is why `cwnd − flight` sits at zero on a lane
that is delivering at 479 MB over a minute.

**The pre-registration is in the plan**, under D3, written before any code: the cell above, `throughput_gbps` as
the primary against both its materiality floor and the run's own A/A floor, eight guards (worst-lane `dup`,
receiver `arrdup`, `late`, `retrans_segments`, `dropped_packets`, `rtt_p99_ms`, `cpu_s_per_gbit`, `wedge_count`),
two cross-guards (`bulk-n`, `rate1000`), and a whole-revert rule.

**The candidate is byte-range acknowledgement** — the ack names the byte ranges the receiver holds above its
contiguous prefix, and the sender retires any record wholly covered by them. That attacks the chain at its root
(step 3: no out-of-order evidence). The alternative, admitting repairs against the window, only silences the
amplifier (step 5) and is recorded as the fallback for the case where this one is falsified — not as a cheaper
first try, because it leaves every lane re-sending what the peer already has.

**The design, fixed before the code so the next round does not re-derive it.** A separate optional `Ranges` frame
rather than a longer acknowledgement block: the ordinary ack stays 28 bytes and the extra cost is paid only when
there is out-of-order data to name. It carries up to four ranges above the reported prefix (`delta u32` +
`len u16`), the receiver emits it when its pieces hold bytes above `arrived()`, and the sender uses it to retire
**recovery records** — `flight` falls — while leaving the stream's `base` where it is, because `base` is the
contiguous frontier and the stream's semantics do not change. A record retired by a range leaves nothing for the
later prefix to find, so the two paths cannot double-count. The predicted chain is the one the measurements
imply: `flight` down → `cwnd − flight` open → new data admitted → the queue drains → acknowledgements land inside
`loss_delay` → the timer stops over-declaring → growth resumes.

### 4.184 The receiver's duplicate share: the re-sends really are bytes it already held (2026-11-09)

§4.183 left one question: is the carrier re-sending data the peer already holds, or carrying real loss? The
receiver could not answer it, because a repeated range is dropped by offset inside the stream and no counter saw
it. It can now: `recv` (stream bytes that arrived) and `dup` (how many of them the stream already held), taken from
the frontier and the held bytes around each insert, so the difference is exactly what the packet carried against
what was news.

**Measured on `loss5`, `cost`, two rounds plus the A/A twin, `--scale 1`, 343.9 s:**

| side | reading |
|---|---|
| sending lanes (`sent` 790–1 185 MB) | re-send share **13–28 %**; `ack` 654–1 019 MB; `late` 94–117 MB |
| receiving lanes (`recv` 750–1 137 MB) | **8.5–37 %** of arriving bytes were already held |
| cell `throughput_gbps` | 0.2208 / 0.2906, twin 0.3775 / 0.2162 |

**Two independent instruments agree.** The sender says one byte in five to one in eight was a range already sent;
the receiver, counting separately and in the other direction, says one byte in twelve to one in three arrived as a
duplicate it dropped. That is the first cross-check of the ledger against something that is not the ledger, and it
holds: `dup` tracked the sender's `rep` on every lane.

**And this run did not reproduce the state §4.182 measured.** There, several lanes re-sent 70–90 % of their bytes
and the cell carried 0.1667 / 0.1653. Here every lane sat at 13–28 % and the cell carried 0.2208 / 0.2906. Same
binary, same condition, same command shape, **different state** — and the two runs' wall times differ with it
(537 s against 344 s, because a stormy stage drains for longer). So the 70–90 % figure is a *regime* the carrier
falls into, not its steady cost, and that changes what a fix has to be judged on.

**Which is why D3 has not started.** A candidate judged on a cell that may or may not be in the bad regime is
exactly the trap this file keeps recording: one run would show a gain, the next would show nothing, and neither
would be about the change. Before any fix there has to be a cell where the storm is reproducible on demand.

**The deterministic route is closed, and that is itself a measurement.** A memory link that drops one datagram in
twenty delivers every byte with **zero timer declarations** — the threshold finds all four losses and the timer
never fires, because nothing in a memory link is ever late (`five_percent_loss_on_a_fake_link_delivers_without_storming`
now pins that shape). So the storm is not "loss plus a wide flight": it needs the **queueing delay** a real qdisc
adds, which is what makes an acknowledgement arrive later than `loss_delay`. A fake-clock reproduction would have
to model that queue; the cheaper reproduction is at the bench, with a cell heavy enough that the receiver drains
slower than the sender posts — more concurrent lanes on the same shaped leg, which is what §4.182's stormy run had
and §4.184's did not.

**What this does establish for the fix's shape.** The re-sent bytes are, in the receiver's own accounting, bytes it
already had: the recovery is spending the path's capacity to hand the peer what the peer already holds. Two ways
out, both to be judged in the reproduction: give the acknowledgement better out-of-order evidence (the byte
prefix stops at the first hole; the only other evidence is 64 packet numbers), or stop re-sending a range the peer
has already buffered — which the wire currently cannot express.

### 4.183 Every lane's cumulative frontier is dead: the peer never sees number 0 (2026-11-09)

Chasing §4.182's `num=0` produced something larger than the question. Across **three runs and forty lanes**, on
both roles:

| reading | what it says |
|---|---|
| accepting end's `first_seen` | **1**, on every lane — never 0 |
| dialing end's `first_posted` | 0 — so number 0 *was* posted |
| dialing end's `below`, every second | **0**, for the lane's whole life |
| `unrouted` in the listener's cadence line | 0–9 per second, i.e. no flood of dropped unknown ids |
| new line `mhd first numbered packet this end ever saw` | `number=1 frame="stream"` on the accepting side, `number=0 frame="stream"` on the dialing side |
| listener's admitting call, now logged | **zero** refusals |

So the dialer's first numbered packet is a stream frame, it is posted, and the accepting end never sees it — while
the *other* direction delivers number 0 normally. One packet, at the head of the lane, in one direction.

**The consequence is structural and it is the finding.** The accepting end's `below` is the cumulative frontier,
and it only advances by filling the *first* hole. A lost packet is re-sent as a **new number**, so number 0 is
never filled; `below` therefore stays 0 for the life of every lane. Retirement then runs on the only two paths
left: the 64-number acknowledgement bitmap, and the per-stream byte prefix. `num=0` on §4.181's collapsed lane
and the 70–90 % duplicate share on §4.182's are both this.

**Two things were checked and are not the cause.** The plain two-connection seam is correct — a new test,
`the_accepting_end_counts_the_dialers_first_numbered_packet`, hands a fresh dialer's first two datagrams to a
fresh acceptor and gets `first_seen = 0` and `below = 1`. And the listener is not refusing the opening: its
admitting call used to discard `on_datagram`'s result silently, which is now a debug line, and it fired **zero**
times in a rerun. So the packet is lost between the two daemons, not refused by either.

**Why this matters more than one lost packet.** The byte prefix is per stream and stops at the first hole *in that
stream*; the receiver buffers bytes above a hole (`RecvBuf` keeps pieces), but the acknowledgement cannot say so —
the only out-of-order evidence the wire carries is 64 packet numbers. At 5 % loss with a wide flight there is a
hole every twenty packets, so everything more than 64 numbers behind `largest` can only be re-sent. **That is the
70–90 % duplicate share**, and it is a wire-evidence limit rather than a controller question.

**The next measurement is the one that decides it**: count, at the *receiver*, how many arriving bytes its stream
already held — duplicate arrivals — beside how many were new. If most arriving bytes are duplicates the receiver
already had, the carrier is re-sending data the peer holds and the fix is better out-of-order evidence (a wider
bitmap or byte ranges, both inside the unreleased 6.0 dialect). If they are not, the re-sends are carrying real
loss and the fix is elsewhere.

**What was added to make that measurable**, all diagnostic and all off the default path: the first-numbered-packet
line above, the logged admitting refusal, and one new test at the two-connection seam. No behaviour changed.

### 4.182 D2's second run: on a lossy path most of the wire is repair, and the healthy lane is the exception (2026-11-09)

`cost` on the carrier leg under `loss5`, two rounds plus the A/A twin, `--scale 1`, 537.7 s, same binary and
same switch as §4.181. The cell's own resolution is poor on this shape (throughput resolves 21.8 % against a
10 % floor, ~19 rounds would reach it), which is why nothing here is a claim — the per-lane ledger is what the
run is for.

**Per lane over the whole stage.** `sent` and `ack` are the ledger's wire bytes and unique delivered bytes; `dup`
is `rep` as a share of `sent`; `late` is acknowledged bytes whose record had already been declared lost.

| lane | sent | ack | dup | late | pfx | num |
|---|---|---|---|---|---|---|
| 1748352497 | 4 440 MB | 472 MB | **89.1 %** | 84 MB | 168 MB | 383 MB |
| 246251900 | 3 766 MB | 474 MB | **86.7 %** | 80 MB | 126 MB | 425 MB |
| 1748352500 | 3 687 MB | 480 MB | **86.6 %** | 81 MB | 181 MB | 368 MB |
| 246251902 | 1 955 MB | 566 MB | 70.4 % | 88 MB | 126 MB | 527 MB |
| 246251901 | 1 036 MB | 651 MB | **33.9 %** | 77 MB | 136 MB | 615 MB |
| 246251899 | 1 172 MB | 682 MB | 41.2 % | 64 MB | 145 MB | 604 MB |
| 3227764096 | 1 134 MB | 981 MB | **12.1 %** | 101 MB | 158 MB | 936 MB |

**Three things this establishes, and one it does not.**

1. **The carrier spends most of its capacity re-sending.** On the busiest lanes seven of every eight bytes that
   leave are a range already sent once, and the ratio between `sent` and `ack` is 8–9×. The cell's ~0.22–0.30
   Gbit/s is what is left after that, not what the path carried.
2. **The healthy lane is the low-`dup` one, not the fast one.** `3227764096` re-sent 12 % and delivered 981 MB —
   more than any other lane — while lanes with 89 % duplicate share delivered half that. The correlation runs the
   way the mechanism predicts: repair traffic is the cost, not the cure.
3. **`late` is a large share of `ack` on every lane** — 64–101 MB against 472–981 MB delivered, i.e. 10–20 % of
   confirmed bytes arrived after the lane had given up on them. So a substantial part of the declaration traffic
   is provably spurious, and each spurious declaration buys a re-send.

What it does **not** establish: whether the re-sends come mostly from the *timer* declarations (as on §4.181's
collapsed lane, where `num=0` and 521 561 timer firings) or from re-declaring the same range repeatedly after a
real loss. Both produce this table. Distinguishing them needs the per-lane `loss=Nt/Nm` split per second, which
the ledger now carries and this summary has not yet read.

**One contradiction to record rather than explain away.** The single-stream `bulk-1` run on the same `rtt100`
path (§4.181's next measurement, 47.6 s) shows a healthy lane — `cwnd` climbing 102 KB → 402 KB in five
seconds, `grow` 50–120 KB/s, `dup` 1–2 %, zero loss declarations — but it also shows **`flight` at 8.4 MB
against a `cwnd` of 102 KB**, with `buffered` identical to the byte. My model says `write` admits at most
`cwnd − flight`, that `cwnd` only ever grows, and that the ceiling binding here was 16 MiB; so either `cwnd` was
once ~8 MB and something reduced it (nothing in the code does), or the flight counts bytes no window ever
admitted. The existing test `the_flight_never_outgrows_the_window` passes, which means it does not model the
state the artifact shows. **This is a counter-versus-code question, and it goes before the next candidate**:
a fix designed against a window whose own accounting is unexplained would be a guess.

**What D3 will therefore be.** Not a controller. The plan's order puts the recovery side before the window, and
two runs now say the same thing from opposite directions — a loss-free path where one lane never retired a
record by number (§4.181) and a lossy path where seven of eight bytes are repairs (§4.182). The candidate is the
declaration-and-repair path, and the first thing it needs is the `loss=Nt/Nm` split per lane per second plus an
answer to the `flight ≫ cwnd` contradiction above.

### 4.181 D2's first run: on a loss-free path, one lane's window never leaves its initial value (2026-11-09)

D2 opens with `rtt100` on the carrier leg, because a path with no random loss removes the obvious suspect.
One round, two arms (the profile's own A/A twin), 60 s stage, `--scale 1`, `MOLEHILL_MHD_STATS=1` with
`RUST_LOG=molehill=debug`. `just bench doctor` before it: the binary is `sha256 bb853ab36a52dd74`, built from
`8e9a189`, `stale=False`.

**The cell carried 220 Mbit/s and the run resolved nothing** (every difference inside its own scatter; the A/A
floor on `cpu_cores` was 317 %), which is what a single round buys and why the plan asks for more. The
per-lane ledger is what this run was for, and it found something a cell median hides.

**Of the four server lanes, three behaved and one collapsed.** Per lane over the stage, from the ledger:

| lane | `cwnd` (median / max) | sent | ack | dup | timer losses | window refusals |
|---|---|---|---|---|---|---|
| 4164090728 | 1.07 / 1.57 MB | 1 036 MB | 1 008 MB | **2.6 %** | 1 126 | 89 969 |
| 4164090729 | 0.82 / 1.02 MB | 1 002 MB | 531 MB | 46.8 % | 86 587 | 40 065 |
| 4164090730 | **13 490 B / 13 490 B** | 1 909 MB | 226 MB | **87.9 %** | **521 561** | 67 831 |

**Five facts about the collapsed lane, each read from the line rather than inferred.**

1. **Its window never moved.** `cwnd=13490` in every second of 122 s — which is exactly `INITIAL_CWND`
   (ten full packets) — and `grow=0` in every one of them. `acked_since_growth` stayed 0.
2. **It posted twenty times what it delivered.** 1 909 MB sent, 226 MB confirmed, 87.9 % of it a re-send.
3. **The peer's frontier was caught up, not pinned.** `below=1 827 856`, `largest=1 827 855` — the hole-pins-the-
   frontier case, which the code has a comment and a test for, is **not** what happened here.
4. **Not one record was retired by the packet-number block.** `num=0` for the whole stage; the 200 MB that was
   confirmed came entirely from the byte prefix, and the rest of the table left by expiry.
5. **The estimator was healthy.** `srtt_us=200 172` and `ceiling=16777216`: the round trip was measured and the
   ceiling was 16 MiB, so neither an unseeded timer nor a low ceiling explains a 13 490-byte window.

**And the same binary's other lanes grew normally**, to 0.8–1.5 MB with 1–2 % duplicate share. So this is a
**bistable** failure — a lane that trips into it stays in it — which is also the shape of the 0.24–0.40 Gbit/s
scatter §4.170 measured on the lossy cell and §4.178 could not explain.

**What this rules out, stated because it is as useful as what it rules in.** The window is not limited by the
ceiling (16 MiB), not by the peer's credit (`refus=c` is 7 in the whole stage), and not by a stalled number
frontier (`below = largest + 1`). What remains is that **`progress` never became true on that lane**, because
`Acked::progress` is set only when a record is retired *by number*, and no record ever was.

**Three candidates for the next run, in the order the evidence already points.**

1. **The storm is self-sustaining through the shaper's queue.** Repairs are exempt from `cwnd`, so a lane that
   starts re-sending keeps re-sending; the queue fills; every acknowledgement then arrives later than
   `loss_delay`; every packet looks stale; the timer declares them all. `lost=41 160m` in a single second against
   a table of ~1 500 records is what a lane re-declaring everything it holds looks like.
2. **Records expire before their acknowledgements.** `LOST_HOLD` is 3 s, the queue delay here is seconds, and a
   record that is reaped leaves without a ledger entry: that is exactly the `num=0, late=0, pfx»0` pattern.
3. **Something queues a repair without a loss declaration.** Second 1 already reads `rep=98 %` with `loss=0t/0m`,
   which no mechanism in the code explains yet — `state.send.repair()` is called only from the two loss handlers
   — so either the reading or the mechanism is wrong, and one of them has to be found.

**The next measurement is smaller than this one.** `bulk-1` on the same path: one lane, one stream, no echo, no
churn, no datagram series, so the ledger's numbers belong to exactly one flow. Then the same cell under `loss5`.
Only after that is there a candidate worth building, and the plan's D3 order still holds — accounting and
recovery first, a controller only if these say the window is the limit.

### 4.180 D1: the per-lane ledger, and the instrument defect it found on the way (2026-11-09)

The plan's D1 asked for evidence that can tell a window problem from a scheduler problem, an
acknowledgement problem, a repair problem and a counting problem. Three of those had no counter at all, and the
one that did was aggregated across lanes.

**What the window line now carries, per lane, once a second.** A `SendLedger` on the connection, taken by the
same report that prints `cwnd` so the two describe one interval:

| field | what it answers |
|---|---|
| `sent` / `rep` / `pkt` | bytes handed to packets, how many of them were a range already sent, and how many packets carried them — `rep` as a percentage is the duplicate share §4.179 said nobody could compute |
| `ack` | stream bytes the peer confirmed, counted from the **stream's frontier**: a byte that crossed the wire twice is one byte of delivery |
| `num` / `pfx` | **record** bytes retired by the packet-number block, and by the stream byte prefix — `pfx` being the path that does not grow the window |
| `late` | of those, the records that had already been declared lost: a declaration the path did not support, or one whose range a repair then delivered |
| `loss` = `Nt` / `Nm` | declarations by evidence: N later packets seen, versus the timer finding live records older than the reordering window |
| `probe` | timer firings that re-sent one range because nothing was stale |
| `grow` | how much `cwnd` actually gained in the second |
| `refus` = `w`/`b`/`c`/`a` | writes refused by the window, the buffer ceiling, the peer's credit, the age gate |
| `stop` = `none`/`quiet`/`closed`/`other` | passes that built nothing, by reason — the per-lane shape of the process-wide `stats::note_none_reason` table |

**Two findings, and one of them is a defect in the instrument rather than in the carrier.**

1. **The byte prefix does not grow the window, and now the line says how much it retires.** `confirm_prefix`
   frees recovery records the number frontier can no longer name — the §4.108 escape hatch — but it returns its
   byte count to nobody, and `apply_ack` never fed it to `Acked::bytes`, so those bytes buy no window. That may
   be right (they are not evidence of a larger pipe) or wrong (they are evidence the peer has the data), and the
   point of `pfx` is that the question is now measurable instead of arguable. `a_prefix_confirmation_retires_bytes_without_growing_the_window`
   pins the current behaviour with a block whose frontier is pinned at zero while a thousand later packets
   arrived — the state a hole in another stream produces.
2. **A write refused by `MAX_BUFFERED` was counted as refused by the window.** `write` computes
   `room = credit.min(window).min(held)` and then classified the refusal by comparing `credit` against `window`
   only, so the third minimum was invisible: every buffer refusal was reported as a window refusal. On a lossy
   path that is the difference between "acknowledgements are not coming back" and "they are coming back too
   slowly for what was admitted", and §4.174's reading of the cell leaned on exactly that distinction. The
   process-wide counter has a `buffer` class now, and the per-lane one has `refus=b`. The tie-break keeps
   `credit` winning a three-way tie, so the long-standing number still means what it meant for the two cases it
   could already tell apart.

**A third finding is about this entry's own first draft.** The ledger began by counting *records*: `acked` was
the sum of every retired record's bytes. The repaired-byte test then read `ack=9541` for an 8 192-byte payload,
because a repaired range is two records and both were retired — the repair by number, the original by the prefix
that the repair's arrival moved. That is not a duplicate delivery, it is one delivery counted twice, and a
duplicate share computed from it would have been off by exactly the number it exists to measure. `ack` is now
the **stream frontier's** advance, which cannot be fooled that way, and the record counts stayed as `num`/`pfx`
where they belong: they answer "which path retired the record", not "how much was delivered". The lesson is the
one §4.179 already wrote down — a plausible number is not a checked one — and the test that caught it is
`a_repaired_byte_crosses_the_wire_twice_and_is_counted_once`.

**What it costs, and why it is not behind the switch.** Two adds per data packet on the send path, a match per
stopped pass, and nothing else: no clock read, no allocation, no lock. It is *not* gated on
`MOLEHILL_MHD_STATS`, because a unit test runs with the switch off and counters that only move under a switch
are counters the tests cannot pin — and because the line that prints them is already inside the stats gate, so a
production run pays the adds and never prints the line.

**What D1 does not do, stated so it is not read as more.** It does not estimate a delivery rate (that is D3's
estimator, built on `ack`), it does not decide which seconds count (D2 filters the series to intervals with a
sustained backlog, which is what §4.179 says the plateau reading should have done), and it changes no behaviour:
five new tests pin the accounting, and nothing in the repair, growth or scheduling paths was touched.

### 4.179 The plateau was an artifact of the stage ending, and the growth arithmetic was wrong too (2026-11-09)

The plan was replaced with a D0–D5 version whose subject is this defect, not its classification. Before it could
run, re-reading the artifact that produced §4.174 killed two claims I had written on top of it.

**"`cwnd` plateaus at 1.5 MB" is not what the series says.** The `cwnd=1471759` line is at
`04:43:27`, and it is the **last second of the bulk stream**, not the middle of it. The same lane one second later
reads `buffered=51`, then `buffered=0` for the rest of the stage, with `acked_since_growth` frozen at `466754` —
that is a stream that finished and a stage still running the small-packet series. So the maximum is an
end-of-flow value. Across the flow it is not flat at all: 90 383 → 1 471 759 in **53 s**, a steady climb. The
"plateau" was one row read as if it were a level, and the run that was supposed to explain it (one `--scale 2`
stats run) would have explained nothing.

**And my 6.7 KB/s arithmetic had a false premise.** `on_ack` grows the window once per `cwnd` worth of
acknowledged bytes, which is one round trip *only if the acknowledged rate is `cwnd / rtt`*. On this path it is
not: the same lane's `flight` has a median of 1.12 MB and a peak of 13.7 MB against a `cwnd` median of 992 864,
because **a declared loss leaves the flight and its repair enters it outside the window**. So `cwnd` worth of acks
arrives faster than one per RTT, and the measured climb is **≈28 KB/s**, four times §4.177's number. "The window is
nearly frozen" is withdrawn with the plateau.

**What survives, and what it changes.** The defect itself is unchanged and still measured on the product's own
path: six rounds with the twin at 0.2886 / 0.3332 Gbit/s against ~1.19 clean, and `rate100_shallow` at 0.0776 with
1 381 drops against rathole's 0.0955 with 17. What changes is where to look. The window does climb, and it climbs
past the point where `cwnd / rtt` would explain the cell's throughput — 1.47 MB over 200 ms is 59 Mbit/s per lane,
while the cell carries ~290 across four. **So a large share of what crosses the wire is repair traffic, not new
data**, and the first question is no longer "why does the window stop" but "how much of the second is the lane
sending the same bytes again". That is measurable with the counters that already exist plus the ones D1 adds, and
it is the row in the plan's decision table that ends in "fix the accounting, not the controller".

**Where the three reversals now sit.** §4.178 recorded that the penalty is a defect rather than a trade-off;
§4.177 recorded that the cheap recovery rules are arithmetically dead; this entry records that the mechanism I
named in §4.177 was the wrong one, and that the arithmetic behind it was off by four because of an unstated
assumption. All three stay in the file: a wrong mechanism that was written down and then measured is worth more to
the next reader than a clean paragraph, and the pattern in all three is the same — **I stated a mechanism from
reading code and one aggregate row, then treated it as measured.**

**The plan that follows from it.** `MHD-FINALIZATION-PLAN.md` (third version) is D0 sync → D1 per-lane
instrumentation → D2 two attribution runs → D3 one candidate, submitted and reverted alone → D4 criteria → D5
closing. Its decision table sends "posted bytes disagree with delivered throughput" to the accounting, and only
"continuous data, healthy acknowledgements, a window that is genuinely the limit" to a rate-driven controller.

### 4.178 The lossy-path penalty is a defect, not a trade-off: doubling the flow does not help (2026-11-09)

§4.177 closed P4 as "no controller, mechanism named", and the entry after it framed the lossy-path cost as
something the product could accept and document. **Both of those were too generous, and the human's objection —
"isn't this a hard defect?" — is the correct reading.** The test that decided it was cheap: run the same cell
with the stage twice as long, because if the window is merely growing slowly, a longer flow gives it time.

| stage | `throughput_gbps` | `rtt_p99_ms` | `retrans_segments` |
|---|---|---|---|
| 60 s, six rounds, with A/A | 0.2886 (0.242–0.403), twin 0.3332 | 2 038 | 153 |
| **120 s** (`--scale 2`), single arm | **0.2306** | 1 462 | 69.5 |

**Doubling the duration did not raise throughput.** The 120 s reading is single-arm with no twin, so the honest
statement is "not higher" rather than "lower" — but the hypothesis that the penalty is a transient of a short
window was that the window would climb, and it did not. So the penalty is a **level at about a quarter of clean
throughput, independent of how long the flow runs**, which is the shape of a defect rather than of a trade-off
someone chose.

**And the mechanism is not yet explained, which is the part I have to be careful about.** My arithmetic said
additive growth adds 1 349 B per round trip — 6.7 KB/s at 200 ms — so over 120 s the window should have gained
~800 KB and the rate with it. It did not. So either `cwnd` does not grow the way I read the code, or something
else caps it near 1.5 MB. §4.174's series reached 1 471 759 and stopped there (that value was both p90 and max),
which is consistent with a plateau that my model of the growth rule does not predict.

**What that leaves.** The classification changes: this is an **unfixed defect** — a carrier that carries a
quarter of its capacity on a path that loses 5 %, for as long as the flow lasts, and that drops two orders of
magnitude more than its peers on a shallow queue (§4.176). What does *not* change is that no controller has been
written and none should be written on the current evidence, because the next question is smaller and comes
first: **why does `cwnd` plateau at 1.5 MB on that path?** That is one stats run at `--scale 2` with
`RUST_LOG=molehill=debug`, reading the same per-lane series that produced §4.174, and it is the precondition for
either a fix or an honest "we do not know".

**Recording the reversal rather than the conclusion.** Two framings in a row were wrong here — "accept and
document" and then "it is a transient" — and both were mine, made before the cheap test that settled it. The
lesson is the one this file already carries, applied to a judgement instead of a number: **test the classification
before putting it to someone as a decision.**

### 4.177 P4 closes without a change: the candidate rule is arithmetically dead, and the real fix is a redesign (2026-11-09)

§4.176 built the cell that makes "should the window react?" falsifiable. Before spending a run on a candidate,
two pieces of arithmetic from the code killed the obvious one.

**Candidate 1 — re-enter slow start after a full window of clean delivery.** The rule reads well: a loss followed
by an entire window delivered is not congestion. But at a 5 % drop rate the probability that a whole window
arrives cleanly is `0.95^n`, and the windows here are large:

| window | P(clean) |
|---|---|
| 10 packets | 0.599 |
| 100 packets | **0.0059** |
| 500 packets | 0.0000016 |
| 1 100 packets (1.47 MB) | ~0 |

So the rule fires only while the window is a few tens of packets, and stops firing exactly when it would start
to matter. **It cannot fix the cell it was designed for**, and the calculation costs nothing while a run would
have cost ten minutes and a story about noise.

**The growth rate is the real constraint, and it is one packet per round trip.** `on_ack` adds
`MAX_STREAM_PAYLOAD` (1 349 B) once per window's worth of acknowledgements, so at a 200 ms round trip the window
grows at **6.7 KB/s**. Climbing from the ~600 KB slow start reached to the 1.47 MB observed takes two minutes —
longer than the stage. **The window is not "recovering slowly"; it is very nearly frozen at whatever value slow
start happened to reach when the first loss landed.** That is why the same cell reads 0.24 to 0.40 Gbit/s: the
spread is where the first loss fell.

**And the plan's own P4 remedy does not apply.** §12's P4 says "window too small → ceiling from calibrated
delivery-rate × min_rtt". On this path the ceiling is already the 16 MiB cap while `cwnd` is 1.47 MB — raising a
ceiling `cwnd` never reaches changes nothing. **The lever is the growth rule, not the bound.**

**What would actually work is a window that is a function of the delivery rate rather than an integrator** — a
BBR-shaped `cwnd = rate × min_rtt × gain`, recomputed rather than accumulated. That is a redesign of the
congestion controller, not a fix to it: it needs the delivery-rate estimator in the steady-state path, an
app-limited rule, and a guard matrix this model cannot currently supply (one cell judges it, and §4.176 says the
shallow-queue cell would punish a mistake in the other direction). The estimator itself is not the blocker —
§4.58 measured the posted-bytes rate against the stage's own throughput at 0.91–1.05 across 32 cells. What was
never tried is a *window* driven by it; pacing was rejected because the socket already delivers what is posted,
which is a different question.

**So P4 closes as: no change, with the mechanism named.** The lossy-path cost is real (a quarter to a third of
clean throughput), its cause is measured (the window freezes where slow start left it, growing 6.7 KB/s after
that), the cheap fixes are arithmetically excluded, and the one that would work is a controller redesign that
belongs to its own plan with its own guard matrix. Recording that is more useful than a patch nobody can judge.

**What is left for the model, if that plan ever runs.** A cell where the *offered rate* is held steady while the
window is varied — neither `rate100_shallow` nor `loss5` does that; both let the sender run free. Without it, a
rate-driven window's central claim (that it holds a rate rather than discovering one) has nothing to be measured
against.

### 4.176 The cell that makes loss depend on the sender's rate — and what it says (2026-11-09)

§4.174's conclusion was that the lossy-path cost is the window recovering too slowly, and that any change to the
recovery rule needs a cell where **loss depends on the offered rate** — otherwise "back off on loss" and "grow
faster after loss" are both unfalsifiable. That cell now exists.

**`rate100_shallow`**: 100 Mbit, 20 ms each way, and a **100-packet** queue — about 11 ms of buffering at that
rate, against the 2 000 the other rate cells carry. A sender that keeps a 1 MB window flowing overruns it; a
sender with a loss response backs off. Measured on `bulk-1`, four arms, six rounds, 257.7 s:

| arm | `throughput_gbps` | `dropped_packets` | `retrans_segments` | `cpu_s_per_gbit` |
|---|---|---|---|---|
| `rathole` | **0.0955** | **17** | 3.0 | **0.72** |
| `frp` | 0.0951 | 119 | 5.5 | 1.42 |
| `l4-plain~aa` | 0.0793 | **3 655** | 13 | 3.32 |
| `l4-plain` (mhd) | 0.0776 | **1 381** | 16 | 2.92 |

Floors: `throughput_gbps` **4.5 %**, `dropped_packets` 68 %.

**Three readings, and the middle one is the point.**

1. **mhd carries 18.7 % less than the TCP-based peers** — 0.0776 against 0.0955 — with the two halves of its own
   binary 2.2 % apart, so the deficit is well outside both the floor and its twin's scatter.
2. **The drops are mhd's own.** 1 381 against rathole's 17 — two orders of magnitude — on a queue where the
   peers' own TCP stacks back off and mhd's window does not. That is what this cell was built to show: the loss
   rate follows the sender's rate, so "should the window react?" is now a question with an answer rather than a
   guess.
3. **CPU per carried Gbit is 4× rathole's** on the same cell, 2.92 against 0.72 — consistent with §4.168's 57 %
   on the gigabit cell, and larger here because the sender is working against its own drops.

**What it licenses, and what it does not.** It licenses the experiment §4.153-style pre-registration demands:
change how the window recovers after a loss, judge it on the **tunnel-leg `loss5`** cell's `throughput_gbps`, and
hold `dropped_packets` here as the guard — a change that buys lossy-path throughput by dropping more on a shallow
queue has not fixed anything, it has moved the cost. It does **not** by itself say which recovery rule is right;
that is the next round's job, with the criteria written before the run.

### 4.175 P5's gates and the repeat policy, run on this tree (2026-11-09)

The closing half of §12 is a set of gates, and a gate that is not run is a claim. All of them on the current
tree, after the bench model, the pump and the docs changed:

| gate | result |
|---|---|
| `just check` (fmt, clippy ×2, machete, audit, deny, outdated, docs, ruff, pyright, bench self-check at **770**, tests) | **exit 0**, "pre-push checks passed" |
| `just interop` | **3 passed, 0 failed** |
| `just l3-accept` | **16 PASS**, exit 0 |
| integrations, mhd | **3 consecutive runs, 22 passed each** (94.31 / 93.98 / 93.78 s) |
| `striped_data_channels` alone | **20 passed, 0 failed** |
| integrations, `MOLEHILL_DATA_CARRIER=tcp` | **435 passed, 0 failed** |
| lib tests | **383 passed** |

**The numbers moved in the right direction and by the amount they should.** The suite is 435 with the TCP
carrier against 430 in §4.149 — five more, which is the four new pump tests plus one; and the three full runs
take 94 s against 90 s before, on a tree with five more tests. Nothing here is fast because a check was skipped:
`just check` still runs both clippy passes, the audits and the 770-check self-check.

**Two things this round did not do, stated so the table is not read as more than it is.** It did not run
`just bench gate` — that needs a sweep-shaped run and belongs to the release ritual (§4.143). And it did not
touch `timeline --scale 1.0`, for the same reason.

### 4.174 The attribution lands on the window after all — but on how *slowly it grows*, not on a missing cut (2026-11-09)

§4.173 pre-registered one run to separate three candidates: transmission inflation, repair latency, or a
stream-side stall. It named a fourth possibility only implicitly, and that is the one that won.

Tunnel-leg `loss5`, `MOLEHILL_MHD_STATS=1` with `RUST_LOG=molehill=debug`, one arm, two measured rounds,
278.2 s. The per-second series of one lane over 70 s, which is where medians had been hiding the shape:

| | p10 | p50 | p90 | max |
|---|---|---|---|---|
| `cwnd` | 13 490 | 992 864 | 1 471 759 | **1 471 759** |
| `flight` | 29 | 1.12 MB | 5.93 MB | 13.7 MB |
| `buffered` | 29 | **5.97 MB** | 14.5 MB | 16.5 MB |
| `posted_mbit_per_s` | 0 | **125** | 206 | 277 |
| `worst_retransmits` (cumulative) | 0 | 32 863 | 71 474 | **81 938** |
| `srtt_us` | 200 147 | | | |

**Three candidates eliminated by the counters, and one arithmetic that closes.**

1. **Not inflation.** 81 938 retransmissions over ~70 s is ≈ 1 170/s; at 290 Mbit/s carried that is one packet in
   twenty-three — **4.3 %, which is the loss rate**. The wire is not doing the same work twice.
2. **Not the ceiling.** `cwnd` reaches 1 471 759 against a `ceiling` of 16 MiB, so the ceiling never binds.
3. **Not a stream-side stall.** `posted_mbit_per_s` is 125 at the median and the backlog is 6–16 MB — the sender
   has both work to do and data to do it with, and `worst_ready_ms` is 0.
4. **It is the window, and the arithmetic agrees.** 1.47 MB over a 200 ms round trip is **59 Mbit/s per lane**;
   four lanes is 236 Mbit/s, against a cell that carries ~290. So throughput is set by the cwnd the lane *grew
   to*, not by the path and not by the ceiling.

**Which inverts the lever.** `slow_start` latches off at the **first** loss (the code says so in as many words),
and from there the window grows one packet per window — so at a 200 ms round trip, climbing from 13 490 to
1.47 MB costs roughly twenty seconds of a sixty-second stage, and the lane plateaus at a value it would have
passed in a few round trips under slow start. The failure is **not that the window never shrinks; it is that it
recovers too slowly** — the opposite of the "no loss response" reading in §4.169, and the reason adding a
multiplicative decrease would have made this cell *worse*.

**So P4's entry condition is met, with the sign reversed.** §12's P4 asked for `flight ≈ cwnd` with
`none_reason = window` dominating before a controller could be written. The counters now say the window *is* the
limiter on this shape — `flight` reaching 13.7 MB against a 1.47 MB cwnd, with 16 MB buffered behind it. What a
controller should do here, however, is raise the window faster after a random loss, not lower it.

**What that costs, and why it is not free.** "Re-enter slow start after a loss is followed by a full window of
delivery" is a real congestion-control change: on a genuinely congested path it would be wrong, and the model has
no cell where loss depends on the offered rate (§4.173's point). So the honest next step is still a cell before a
change — a shallow-queue rate cell where mhd's own rate causes the drops — unless the human prefers to accept the
lossy-path number and stop here.

**Retransmission share is worth keeping as a guardrail**: 4.3 % against a 5 % loss rate is what "the repair path
works" looks like, and any future change that lifts throughput by inflating this number is caught by a counter
that already exists.

### 4.173 The lossy-path collapse is measured but its mechanism is not — and the one I named is wrong (2026-11-09)

§4.169 and §4.170 both end by saying the collapse is "the 'no loss response' gap in measured form", and §4.169
adds the repair path: "one range per probe". Reading `recovery.on_timeout` and `conn.on_timeout` to plan the
next step shows that this is not what the code does, and the claim has to come out.

`Recovery::on_timeout` has **two branches**, and only one of them is the probe:

- **Nothing is stale** — the timer fired before the reordering window elapsed — and *this* is the branch that
  re-sends **one** oldest range (§4.126). Its own comment says why: a probe exists to elicit an
  acknowledgement, and re-sending the flight would multiply it by the number of probes.
- **Something is stale** — which is the normal case on a path that is actually losing — and this branch declares
  **every** stale range lost and returns them all. `Conn::on_timeout` then does `note_retransmits(lost.len())`
  and queues a repair for each.

So bulk repair already exists on the branch that a 5 %-loss path takes. **"One range per probe" cannot be the
reason throughput falls to a quarter**, and neither §4.169 nor §4.170 has evidence for *any* mechanism — they
have a level (0.29 Gbit/s against 1.19 clean, six rounds) and a guess that the code does not support.

**What the two claims were, and what is left.** The measured part stands unchanged: on a carrier path that drops
5 %, mhd carries about a quarter to a third of its clean throughput, as a level rather than a lottery, and the
window ceiling is not the limiter. What is withdrawn is the *explanation*, and with it the shape of the decision
I put to the human — "add a loss-response stage, or accept the behaviour" was framed on a mechanism I had not
checked. Asking someone to choose between those two before knowing which lever exists is the same mistake as
§4.157: a conclusion drawn from my own summary of the code rather than from the code.

**Candidates that survive, in the order they are worth measuring:**

1. **Repair latency.** `loss_delay` is `9/8 × max(latest_rtt, srtt)` — about 225 ms on this 200 ms path — so
   every packet the three-packet threshold does not name waits that long. Whether that is a *quarter* of the
   throughput depends on how much of the repair is threshold-driven, which no counter currently says.
2. **Transmission inflation.** A range declared lost and re-declared could be re-sent more than once; the window
   line carries `worst_retransmits` and `worst_repairs`, and `posted_mbit_per_s` against the cell's carried rate
   would show wire working harder for the same goodput.
3. **A stream-side stall.** `worst_ready_ms` and `backlog_*` on the same line distinguish "the sender has nothing
   to post" from "the sender is posting into a path that eats it".

**The measurement that separates them** (pre-registered, cheap, one arm, two rounds, ~7 min): the tunnel-leg
`loss5` cell with `MOLEHILL_MHD_STATS=1` and `RUST_LOG=molehill=debug`, reading per lane — summed, per §4.58's
denominator lesson — `posted_mbit_per_s`, `worst_retransmits`, `worst_repairs`, `worst_ready_ms`, `backlog_*`.
If posted ≈ 4× carried, the wire is inflated (2); if posted ≈ carried and repair counters are small, the wait is
in the timer (1); if `worst_ready_ms` is large with an empty backlog, it is the application (3).

**Until that runs, the answer to "which direction" is that the question is not yet well-formed**, and I would
rather say so than have the plan record a decision made on a bad premise.

### 4.172 P3 closes §4.120 #6 and the admission half of #7 (2026-11-09)

The two lifecycle items §4.120 could only mark "partial" now have tests that observe the *release* rather than
the request for it. Suite: **383 lib tests**, four of them new.

**#6, the listener's dispatchers.** The seam is small and behavioural: `spawn_dispatcher` returns its
`JoinHandle` and the listener keeps them, so a test can `await` the task instead of trusting the stop channel.
Dropping a handle detaches, which is exactly what the listener did before, so nothing about shutdown changed.

| test | what it observes |
|---|---|
| `a_closed_listener_lets_its_dispatchers_go` | after `close_all`, each dispatcher's task **finishes** within 2 s and its `Arc<UdpSocket>` count drops by one |
| `a_rebound_port_takes_the_traffic_the_closed_one_left` | a closed listener's address can be bound again **and the opening datagram sent to it is admitted by the new listener** — impossible if the old dispatcher still reads that socket |
| `a_full_connection_table_refuses_without_inserting` | at `MAX_CONNECTIONS` the refusal path inserts nothing and the table does not grow |

**Load-bearing, checked by breaking the mechanism** — the discipline that has caught three of this session's
mistakes: making the dispatcher `continue` instead of `return` on its stop signal turns the first two red;
loosening `admit` from `<` to `<=` turns the third red. Restored, all four pass.

**And one false break, worth recording** because it looked convincing: sending `false` on the stop channel
instead of `true` changed nothing, because `tokio::sync::watch::Sender::send` notifies its receivers whether or
not the value differs. A test that passed under that "break" would have told me the test was load-bearing when
it was not — so the second attempt broke the *dispatcher's* handling instead of the value it is handed.

**A doc defect found on the way.** `MhdListener::close_all` claimed to "release its sockets", and it does not:
it takes `&self`, and the sockets go when the listener is dropped. The comment now says so and names the order a
shutting-down server uses (`close_all` then drop), which is also what the rebound-port test exercises. That is a
comment fix, not a behaviour change — making `close_all` clear its own sockets would need `&mut self` and buy
nothing, since no caller keeps the listener afterwards.

**What is still partial.** #7's other half — task and memory bounds under sustained loss — is unchanged:
`the_lost_table_is_capped`, `silence_backs_off_and_then_kills_the_path` and
`an_abandoned_stream_releases_its_buffer_after_the_hold` cover the tables, not a bound on the number of tasks a
hostile or degrading path can make the process hold. §4.172 does not claim it.

### 4.171 P2 lands: the protocol harness is a workload, and its four numbers are in the run file (2026-11-09)

§10.3 leans on "L1/L2 protocol metrics reported independently" and §3.4 asked for them as declarations with
units, denominators, materiality, selfcheck and bilingual docs. Until now the harness existed and printed
NDJSON, but nothing in the model could produce, gate or compare its numbers. That is now wired:

- **`scenario transport`** (`kind transport`, headline `transport_first_byte_p99_us`) runs the harness twice per
  arm — a `reuse` cell and a `fresh` cell — with the listener in the **server** namespace and the dialer in the
  **visitor's**, so the traffic crosses the leg a `--condition` shapes instead of measuring loopback. §12.3's
  sentence had those two names the other way round; the leg logic is what matters and this is it.
- **The control arm is L1 by construction**: it runs `--mode tcp`, i.e. a raw TCP socket with no tool, which is
  what §3.1 calls L1. A tool arm runs `--mode mhd`, which is L2. An arm that crosses no socket (L3) reports the
  four metrics as typed absences.
- **Four declarations**: `transport_open_p99_us` (absent in a reuse cell, not zero), `transport_first_byte_p99_us`,
  `transport_recovery_p99_us` (`max(0, complete_us - first_us)`, so it is not the round trip twice), and
  `transport_stream_error_rate_pct`. Rows on both `benchmarks` pages; `just bench-selfcheck` went from 741 to
  **770** checks, the new ones derived from the declarations rather than written by hand.

**Measured, three rounds of smoke then a four-round A/A calibration:**

| cell | arm | `open` | `first` | `recovery` | error % |
|---|---|---|---|---|---|
| reuse | control (L1, TCP) | — | 25 µs | 15 µs | 0 |
| reuse | mhd (L2) | — | **87 µs** | 2 µs | 0 |
| fresh | control | 48 µs | 34 µs | 17 µs | 0 |
| fresh | mhd | **3 µs** | 70 µs | 4 µs | 0 |

- **A stream open costs 3 µs on mhd against 48 µs for a TCP connect** — the carrier's open is local bookkeeping
  and pays no handshake, which is the shape §4.106's work assumed.
- **A round trip costs 2.5× more on mhd** (79.5 against 31.5 µs on the reuse cell, four rounds, A/A twin exactly
  79.5). This is the same 25 µs task hop §4.134 measured on loopback, now visible from inside the model across a
  veth pair.
- **The floors are the point**: `open` 18.3 %, `first` 22.0 %, `recovery` 41.7 %. The first two can resolve the
  2.5× difference; `recovery` cannot resolve anything at these magnitudes (its values are 2–17 µs, near the
  timer's own grain) and its floor says so rather than inviting a claim.

**What this changes about §4.169/§4.170.** Nothing in their numbers, but they now have an instrument that could
have caught the leg mistake in one run instead of three: `first` on a shaped cell that is not shaped must come
out near the clean value, and that comparison is now available inside a single campaign.

**What it does not do.** It does not put L1/L2 into any release cell — `transport` is not in the `sweep`
profile — and it does not produce a product SLO: `transport` is a diagnostic on the carrier, and §12.3's rule
that these numbers support attribution rather than replace the product verdict stands.

### 4.170 Six rounds make the lossy-path collapse a level, not a lottery (2026-11-09)

§4.169's two-round reading was 0.074–0.174 Gbit/s on a 62 % floor, which could not say whether the collapse was a
plateau or a coin flip. Six measured rounds with the A/A twin and one warm-up, judged on `throughput_gbps` alone,
pre-registered before the run:

| arm | `throughput_gbps` median | min–max | `rtt_p99_ms` |
|---|---|---|---|
| `molehill` (mhd) | **0.2886** | 0.242 – 0.403 | 2 038.0 |
| `molehill~aa` | 0.3332 | 0.200 – 0.376 | 1 896.5 |

Floors: `throughput_gbps` **26.4 %**, `rtt_p99_ms` 92 %. 1 787.7 s for 28 samples; six rounds per arm, **five of
which contributed a value** — one round in each arm's set carried nothing, which is the cell's own
`carried nothing` guard doing its job rather than a silent zero.

**It is a level, and the 0.074 was a bad round.** The two halves of the same binary overlap (0.242–0.403 against
0.200–0.376) and their medians differ by 15.5 %, inside the 26.4 % floor. So the honest statement is a level
with a spread, not a number: **on a carrier path that drops 5 %, mhd carries about 0.29 Gbit/s — between a
fifth and a third of the 1.19 Gbit/s the same cell carries clean.**

**And one round in the log was a near-stall** — `cpu_s_per_gbit` 21 728 at 184 s of stage, i.e. about
0.046 Mbit/s — which is precisely the round that contributed no value. So the distribution has a lower tail
that neither the median nor the min above shows; the level is a central reading and the extreme is real.

**What this settles and what it does not.** It settles the *size* of the lossy-path penalty: roughly a factor of
four on throughput, reproducible to about a quarter, not a coin flip. It does not identify the mechanism, and it
does not make the earlier two-round number wrong — 0.074 was inside the same distribution's tail. The mechanism
question is §4.169's, and it is a loss *response* question: the window is at the 16 MiB cap on that path, so it
is not the ceiling, and the repair path is one range per probe.

> **Mechanism withdrawn — see §4.173.** The repair path is *not* one range per probe on a
> losing path: that rule governs only the branch where nothing is stale. The level stands; the
> explanation does not.

### 4.169 §4.165–§4.167 measured the wrong leg; the counters caught it, and the corrected number is severe (2026-11-09)

**The mistake.** `--condition` defaults to the **visitor** leg — the visitor-to-server hop — while the carrier
crosses the **tunnel** leg, server to client. So every `loss5` run in §4.165 and §4.166 shaped the visitor's
TCP connection and left the carrier's own path clean. Those entries' numbers are real, but they answer
"visitor-side loss with a clean carrier", not "the carrier on a lossy path", and their text says the latter.

**What caught it was a counter, not a re-reading.** The per-lane window line from the attribution run reads

```
cwnd=262144 flight=59356 buffered=65216 ceiling=262144 srtt=1000us
```

`srtt = 1000 µs` is `recovery::GRANULARITY`, the estimator's floor — and the condition names **100 ms of delay
each way**. A 200 ms path cannot report a 1 ms smoothed round trip, so the datagrams that lane sends were not
crossing the shaped leg at all. §4.141's rule ("prove the premise in the same run") applies to the *condition*
as much as to a code change, and this is the third time it has paid.

**The corrected measurement**, `--condition loss5 --condition-leg tunnel`, four bulk streams and one
interactive stream, one warm-up plus two rounds, 1 004.7 s:

| arm | `rtt_p99_ms` | `rtt_worst_1s_ms` | `throughput_gbps` | error % | `retrans_segments` |
|---|---|---|---|---|---|
| `molehill` (mhd) | **744.5** | 1 016.5 | **0.0742** | 0.0 | 31 |
| `molehill~aa` | 1 226.1 | 1 300.5 | **0.1736** | 0.53 | 107 |
| `control` | 1 419.1 | 2 437.4 | 1.1903 | 0.55 | 164 805 |

**This cell cannot be quantified and must not be.** Its own floors are `rtt_p99_ms` **71.8 %** and
`throughput_gbps` **61.9 %**, and the two halves of the same binary read 0.074 and 0.174 Gbit/s — a 2.3× spread
between an arm and itself. What survives the noise is the **order of magnitude**: when the carrier's own path
drops 5 %, mhd carries **one-seventh of what the clean path carries** (0.074–0.174 against 1.19), with 31–107
TCP segments retransmitted in the namespaces and a zero error rate on the interactive probe.

**That is the "no loss response" gap from §4.163, in a measured form.**

> **Withdrawn — see §4.173.** The gap is measured; the mechanism named here is not what the code does:
> `on_timeout` re-sends one range only on the branch where nothing is stale, and repairs every stale range
> otherwise. The explanation is open again. `conn.rs` never cuts the window on
loss; it repairs and continues (§4.163's quote). On a 5 %-loss carrier path that design keeps flying into a
path that drops one datagram in twenty, and throughput collapses. **This is not a window-ceiling problem** —
`srtt` on that path puts the ceiling at the 16 MiB cap, far above any bandwidth-delay product involved — so
P4's entry condition, as written, *still* is not met: the limiter is the loss response, which §12's P4 list
does not cover.

**What should happen next, stated as a choice rather than taken unilaterally.** Either §12 gains a stage for
the loss response (a window that reacts to loss, or a repair rate that does not serialise behind one probe per
timeout), or the lossy-path collapse is recorded as the carrier's accepted behaviour and the deployment advice
says "do not use mhd where the path loses packets". The first is a design change in the engine; the second is a
documentation change. Both are cheap to state and expensive to get wrong, so this waits for the human.

**The measurement to sharpen it first** (pre-registered, before it runs): the same tunnel-leg `loss5` cell with
**six measured rounds and the A/A twin**, judged on `throughput_gbps` alone, whose floor at that count should
fall well below the 2.3× spread — the question is whether mhd's collapse is a plateau or a lottery, and only
more rounds can say.

### 4.168 P1 on a gigabit link: equal throughput, 4.3 % more tail, 57 % more CPU per Gbit (2026-11-09)### 4.168 P1 on a gigabit link: equal throughput, 4.3 % more tail, 57 % more CPU per Gbit (2026-11-09)

The cleanest cell of this session, and the first where the control arm agrees with itself across two files. The
same `cost` single point under the new `rate1000` condition (1 Gbit, 2 ms each way, 4 000-packet queue), run
once on mhd and once with `MOLEHILL_DATA_CARRIER=tcp` — same fingerprint, pin in `molehill_switches`.

| | mhd | TCP carrier | `control` (no tool) |
|---|---|---|---|
| `rtt_p99_ms` | **30.10** | **28.85** | 28.87 / 28.83 |
| `throughput_gbps` | 0.93765 | 0.9377 | 0.93775 / 0.9376 |
| `cpu_s_per_gbit` | **0.990** | **0.632** | — |
| floors in that file | p99 0.74 %, thr 0.016 %, cpu 0.51 % | p99 **0.37 %**, thr 0.016 %, cpu 0.38 % | |

**The control arm is the reason this cell can be read at all.** It reads 28.87 ms in one file and 28.83 in the
other — 0.14 % apart — and 0.93775 against 0.9376 on throughput. Compare `loss5` (§4.166), where the same arm
swung 47 % between two runs. **This cell is stable across files; that one is not**, and the difference is the
condition, not the carrier: a rate limit is a deterministic shaper, and 5 % loss is not.

**Three findings, all resolved:**

1. **Throughput is identical** — 0.9377 Gbit/s for both carriers, 93.8 % of the shaper, and the same as the
   tool-free path. On a gigabit link with four bulk streams and an interactive stream, mhd carries exactly what
   the path carries. **The 256 KiB window ceiling does not cap it**: at a 4 ms round trip the ceiling is 1 MiB,
   twice the bandwidth-delay product.
2. **The interactive tail is 4.3 % worse** — 30.10 against 28.85 ms, i.e. **1.25 ms**, in a cell whose own floor
   is 0.37–0.74 % and whose control is reproducible to 0.14 %. Small in absolute terms, and resolved rather
   than directional: this is the first carrier-vs-carrier difference in the session that survives the
   cross-file stability check.
3. **CPU per carried Gbit is 56.6 % higher** — 0.990 against 0.632 s/Gbit, both files resolving that metric to
   about half a percent. On a fast path the carrier's cost is CPU, not throughput and only marginally latency.

**What this does to P4's entry condition, stated plainly.** §12 requires `flight ≈ cwnd` with
`none_reason = window` dominating before a controller may be written. Here throughput **equals the shaper and
the tool-free control**, so the path is the limiter and the window is not — on this shape, by construction of
the numbers rather than by inspection of a counter. The `loss5` shape says the same about throughput and
something else about the tail. **So the entry condition is not met on either shape, and P4 stays shut.**

**What that leaves for P1.** One measurement, and it is now narrow: in `loss5`, where the tail is bad and the
throughput is fine, *where does the interactive stream wait?* That is a scheduling and queueing question —
`buffered` against `flight`, the `none_reason` distribution, and the read-side wake — not a window question.
§12's rule applies to it unchanged: if `buffered` is large while `flight ≪ cwnd`, the answer is the send
scheduler and the `flush` walk, and a controller would be the wrong instrument.

**One caveat on the 4.3 %.** It is measured at one operating point (four bulk streams, one interactive, 1 Gbit).
The interactive probe's own cadence is 50 ms, so 1.25 ms is a small fraction of what it measures; the cell is
reproducible, but the *size* should not be extrapolated to other loads without measuring them.

### 4.167 P1 on a rate-limited path: the carrier is not the limit, and nothing regresses (2026-11-09)### 4.167 P1 on a rate-limited path: the carrier is not the limit, and nothing regresses (2026-11-09)

> **Leg caveat (§4.169).** These runs shaped the **visitor** leg, the default, while the carrier
> crosses the **tunnel** leg — so the numbers below describe a clean carrier path. The corrected
> tunnel-leg measurement is §4.169, where mhd loses about six-sevenths of its throughput.

The `cost` single point under `rate100` (100 Mbit, 20 ms each way, 2 000-packet queue), four bulk streams and
one interactive stream, one warm-up plus two measured rounds, 693.4 s:

| arm | `rtt_p99_ms` | `rtt_worst_1s_ms` | `throughput_gbps` | `offered_gbps` | `cpu_s_per_gbit` | `retrans_segments` |
|---|---|---|---|---|---|---|
| `molehill` (mhd) | **203.16** | 196.37 | 0.0935 | 0.0947 | 6.05 | **0.0** |
| `molehill~aa` | 200.25 | 194.73 | 0.0935 | 0.0947 | 6.24 | 0.0 |
| `control` | 213.87 | 208.23 | 0.0935 | 0.0944 | — | 0.0 |

Floors: `rtt_p99_ms` **6.6 %**, `throughput_gbps` **0.0 %**, `cpu_s_per_gbit` 3.1 %.

**Three arms, one number.** Throughput 0.0935 Gbit/s for all three — 93.5 % of the shaper — offered 0.0947,
and **zero TCP retransmissions everywhere**, so no queue is being overrun. mhd's interactive p99 is nominally
*lower* than the tool-free path and inside its 6.6 % floor against its own twin.

**That is the opposite of the `loss5` picture and it is the useful contrast**: on a path that is limited by
rate and not by loss, the carrier adds nothing measurable — not to the tail, not to throughput, not to the
queue. The 200 ms p99 here is the shaper's own standing queue, present for the control arm too.

**And it independently confirms §4.163's correction**: `retrans_segments` is 0.0, so the window is not
overflowing a 2 000-packet queue at 100 Mbit even though the *ceiling* is 20× the bandwidth-delay product. The
ceiling is a cap that nothing reaches while the source is feedback-limited by the same path.

**The one number worth a caveat.** `cpu_s_per_gbit` reads 6.05, which looks alarming beside `bulk-n`'s ~0.65 —
but this cell carries 93 Mbit/s, so a Gbit takes eleven seconds of wall clock, and the idle polling of §4.151
dominates the ratio. It is a per-Gbit CPU figure on a cell that cannot carry a Gbit per second; it should not
be compared with a bulk cell's.

### 4.166 P1's second half: against a TCP carrier, `loss5` shows no throughput advantage and a worse tail (2026-11-09)### 4.166 P1's second half: against a TCP carrier, `loss5` shows no throughput advantage and a worse tail (2026-11-09)

> **Leg caveat (§4.169).** These runs shaped the **visitor** leg, the default, while the carrier
> crosses the **tunnel** leg — so the numbers below describe a clean carrier path. The corrected
> tunnel-leg measurement is §4.169, where mhd loses about six-sevenths of its throughput.

The same `cost` single point, the same `loss5` path, the same binary, run twice — once on mhd and once with
`MOLEHILL_DATA_CARRIER=tcp`. **Same fingerprint** (`3864bdd29651a505`), and the pin travels in
`molehill_switches: {"MOLEHILL_DATA_CARRIER": "tcp"}` rather than as an arm, which is §12's rule and
`refuse_carrier_arm`'s design.

| | mhd | TCP carrier | difference |
|---|---|---|---|
| `rtt_p99_ms` | **2 904.5** | **1 878.6** | mhd **+54.6 %** |
| `throughput_gbps` | 1.0974 | 1.1629 | mhd −5.6 % |
| `cpu_s_per_gbit` | **0.757** | **0.513** | mhd **+47.6 %** |
| that file's A/A floor, p99 | 32.7 % | 47.7 % | |
| that file's A/A floor, throughput | 19.1 % | 3.7 % | |
| `control` arm, p99 | 1 867.1 | **2 745.3** | **+47 % between two runs of the same bare path** |

**Three statements this supports, and one it does not.**

1. **The published "3.7× throughput at 5 % loss" is not reproduced in this shape.** mhd's 1.0974 is 5.6 % below
   the TCP carrier's 1.1629, which is **inside mhd's own 19.1 % floor** — indistinguishable, not an advantage
   and not a defeat. mhd's own number is very close to the published row's 1.11 Gbit/s; it is the **TCP side**
   that reads differently here (1.16 against 0.30).
2. **The interactive tail is worse, and the size is above either file's floor** — but the two files are
   **not paired runs**, so this is directional, not a claim. Stated as measured: mhd waits 1.03 s longer at
   p99 than the TCP carrier on the same path.
3. **CPU per carried Gbit is 47.6 % higher for mhd**, and both files resolve that metric to about 2 %, so this
   one is comfortably beyond noise. Under loss5 with concurrent bulk the carrier costs about 1.5× the CPU per
   byte it delivers.
4. **And the shape is noisy across files in a way that limits all of the above.** The `control` arm — no tool
   at all, the same path, the same binary — reads **1 867 ms in one run and 2 745 ms in the other, a 47 %
   swing**. Nothing about a carrier can be resolved more finely than the thing both runs share, so the honest
   precision of every cross-file number above is "tens of percent, and the tail especially".

**The discrepancy is the finding, and it is not explained.** The published row and this run share a nominal
shape (four bulk streams, one interactive stream, 5 % loss) yet disagree about the TCP carrier by nearly 4×.
Either the `timeline` stage and the `cost` stage differ in something I have not identified — the staged one
re-dials its bulk spine after the leg goes quiet, and the `cost` one imposes the condition onto an already
running arm — or one of the two numbers is wrong. Recording it as unexplained is the only honest option;
inventing a mechanism for it is exactly what §4.50 did with units.

**What this means for P4.** The entry condition for a controller was "`flight ≈ cwnd` with `none_reason =
window` dominating". Nothing here provides that evidence, and nothing here provides a throughput deficit for a
controller to fix. What it provides is a **tail** problem under loss with concurrent bulk, which points at
scheduling and queueing rather than at the window. So P4 stays shut until the attribution run in §12.2 is done,
and the next measurement is that attribution rather than a controller.

### 4.165 P1's first half: under `loss5`, mhd's interactive tail is 56 % above the bare path (2026-11-09)### 4.165 P1's first half: under `loss5`, mhd's interactive tail is 56 % above the bare path (2026-11-09)

> **Leg caveat (§4.169).** These runs shaped the **visitor** leg, the default, while the carrier
> crosses the **tunnel** leg — so the numbers below describe a clean carrier path. The corrected
> tunnel-leg measurement is §4.169, where mhd loses about six-sevenths of its throughput.

§12 P1 asks for a `cost` single point (60 s, four bulk streams and one interactive stream at once) under
`loss5`, with mhd against its own A/A twin and a TCP side. The enabler came first: **`--condition` did not
reach a staged single point at all** — `single`'s timeline named `clean` outright, so `--condition loss5` on
`cost` silently measured a clean path, which is the §4.141 failure shape again. `single` now names a
`campaign` sentinel resolved by `model.staged_condition` from the run's own condition, `expected_cells` and the
workload resolve it from the same params, and a smoke run confirms the cell is labelled `loss5`.

**Measured**, three arms, one warm-up plus two measured rounds, 754.2 s:

| arm | `rtt_p99_ms` | `rtt_worst_1s_ms` | `throughput_gbps` | `cpu_s_per_gbit` |
|---|---|---|---|---|
| `molehill` (mhd) | **2 904.5** | 2 908.6 | 1.0974 | 0.757 |
| `molehill~aa` (its twin) | 3 065.2 | 3 272.1 | 0.9289 | 0.775 |
| `control` (no tool) | **1 867.1** | 2 816.9 | 1.1395 | — |

**The run's own noise floor is the only thing that makes this readable**, and it is printed with the table:
p99 **32.7 %** (absolute 1 002 ms), `worst_1s` 24.3 %, throughput **19.1 %**, `cpu_s_per_gbit` 2.3 %.

- **The interactive tail is the finding.** mhd is 55.6 % above the tool-free path on p99, above a 32.7 %
  floor, so this is a real cost and not scatter. A single interactive stream sharing the carrier with four
  bulk streams on a 5 %-loss path waits behind them.
- **Throughput is not.** 1.097 against the control's 1.139 is inside the 19.1 % floor; mhd carries what the
  path carries.
- **The A/A twin is doing its job and is unusually wide here**: 2 904 against 3 065 on p99 (4.1 %), but its
  *scatter* is 32.7 % — the twin's two rounds differ from each other far more than they differ from the arm.
  That is why the entry above quotes the floor rather than the point estimate.

**What this is not yet.** §10.4's claim is about mhd against a **TCP carrier on the same path**, and this run
has only the tool-free control as its reference. The second half — the same shape with the carrier pinned to
TCP — is the run that answers it, and §12's own rule applies: the pin travels in `molehill_switches`, not as
an arm.

**And one thing worth naming honestly.** The shape that produced the original 3.7× claim was the staged
`timeline` with the carrier pinned, not a `cost` single point, so a difference between this and §3's published
row would not by itself refute that row. What this run establishes is narrower and firmer: on a 5 %-loss path
with four bulk streams, the carrier's interactive tail is a third of a second per round trip worse than the
bare path, and its throughput is not.

### 4.164 The plan was extended: five stages, and the controller is conditional (2026-11-09)### 4.164 The plan was extended: five stages, and the controller is conditional (2026-11-09)

After §4.161–§4.163 the human asked whether mhd still had anything to finish, then approved an extension
rather than a new plan. `MHD-FINALIZATION-PLAN.md` §12 is the approved text; this entry is the record of why
it says what it says.

**What the audit found, and what each finding became.**

| finding | became |
|---|---|
| §10.4's "the `loss5` advantage must not be erased" was never verified in one round | **P1**: `cost` + `loss5`, mhd against its A/A twin and a TCP side, `rtt_p99_ms` and `throughput_gbps` pre-registered |
| the rate-shaped cells have never had a bulk-plus-interactive measurement at one operating point | **P1**: the same cell on `rate100`, plus a new `rate1000` for the high-bandwidth case §4.163 could not reach |
| §3.4's four `transport_*` metrics were never registered; §10.3 leans on them | **P2**: the L1/L2 harness wired in, four declarations, calibration, and a topology that keeps the harness on the shaped path instead of loopback |
| §4.120 #6 (listener dispatcher release) and #7 (task/memory bounds) are partial | **P3**: tests that observe the task and the socket actually going away, and bounded tables under sustained loss |
| §4.163's window finding is real in the code and unreachable in the instrument | **P4**, explicitly conditional: no controller until P1 shows `flight ≈ cwnd` with `none_reason = window` dominating |

**Two things the extension deliberately does not do.** It does not reopen the per-lane-socket 25 µs route
(§4.145) or the `READ_POLL` decision (§4.153), and it does not schedule a controller by default — §12.1's
entry condition for P4 is a measurement, and §12.2 says what that measurement has to look like before the
question is even open.

**One correction inside the plan itself.** §12.3 defines `transport_recovery_p99_us` as
`max(0, complete_us − first_us)` rather than the whole round trip, because the harness already reports
`complete_us` and re-naming the same number twice would put two metrics on one measurement — the shape that
made §4.105's coverage claim wrong in the first place.

### 4.162 `jitter` is resolved, and it says the carriers are equal there (2026-11-09)### 4.162 `jitter` is resolved, and it says the carriers are equal there (2026-11-09)

§6.4 names `jitter` alongside `loss1`/`loss5`; it had never been run. `rr-1`, four arms, six rounds,
28 samples, 1 716.9 s:

| arm | `rtt_p50_ms` | `rtt_p99_ms` | `rate_per_s` |
|---|---|---|---|
| `l4-plain` (mhd) | 40.78 | **57.52** | 24.5 |
| `l4-plain~aa` (its twin) | 40.83 | 57.70 | 24.5 |
| `frp` | 40.84 | 57.99 | 24.5 |
| `rathole` | 40.54 | 57.85 | 24.5 |

**All four agree to within 0.8 % on p99 and exactly on rate**, and — unlike `loss1` and `loss5` — **this cell
resolves**: mhd's own twin differs by 0.3 %, so "no difference" is a finding here rather than noise. On a path
with 20 ms of delay and added jitter the carrier is indistinguishable from both TCP-based tools, and its p99 is
nominally the lowest of the four.

**That makes the picture coherent across conditions**: mhd's deficit is a **clean-path** phenomenon (§4.131:
p99 +24.8 % against rathole on `rr-16[clean]`), it disappears once the path adds jitter (this entry), and on loss
the cells cannot tell the arms apart at all (§4.135 at 1 %, §4.161 at 5 %). So the 25 µs task hop matters where
nothing else dominates, and nowhere else — which is exactly the shape §4.145 left the design in.

**One number worth stating**: `setup_p50_ms` here resolves 27.4 % and would need ~13 rounds for 15 %, so the
*open* latency on a jittery path is still unresolved even though the round trip is not.

### 4.163 The window's ceiling follows the round trip and nothing follows a loss — a real gap (2026-11-09)

Asked whether the carrier still has anything left to improve, the honest answer starts in the code rather than
in the record, and this is the one place where the two disagree about completeness.

**What the code does**, read off `conn.rs` today:

- `window_ceiling()` = `WINDOW_FLOOR (256 KiB) × max(1, min_rtt / 1 ms)`, capped at `MAX_CWND` (16 MiB). **It is
  a function of delay alone** — no measured bandwidth, no loss signal.
- Slow start adds every acknowledged byte to the window; after the first loss it turns additive ("one packet
  per window acknowledged") and **the window is never cut** — the comment says so in as many words: *"a loss is
  repaired by retransmission, not paid for by halving the pipe for a round trip"*.

So the window grows to the ceiling and stays there whatever the path's capacity turns out to be. The arithmetic
on two existing conditions:

| condition | BDP | ceiling | ratio |
|---|---|---|---|
| `rate100` — 100 Mbit, 20 ms delay each way, 2 000-packet queue | ≈ 500 KB | `256 KiB × 40` = **10 MiB** | **20×** |
| `rate20` — 20 Mbit, 40 ms each way | ≈ 200 KB | `256 KiB × 80` = **20 MiB**, capped at 16 MiB | **80×** |

**Twenty times the bandwidth-delay product, with a queue of 2.8 MB and no mechanism that ever reduces it.** The
prediction written here was a permanently full queue — of order 200 ms of standing delay at 100 Mbit — plus
tail-drop loss that is repaired but never interpreted as a signal.

**Measured, and the prediction is wrong.** `bulk-1` + `rate100`, six rounds, three arms (mhd, its A/A twin,
rathole), 179.9 s:

| arm | `throughput_gbps` | `offered_gbps` | `retrans_segments` |
|---|---|---|---|
| `l4-plain` (mhd) | 0.0955 | 0.0883 | **0.0** |
| `l4-plain~aa` | 0.0955 | 0.0884 | 0.0 |
| `rathole` | 0.0955 | 0.0854 | 0.0 |

All three carry **95.5 Mbit/s of a 100 Mbit limit, identically, with zero retransmissions from mhd** — so the
window is not overflowing the queue at all. **And the reason is structural**: the ceiling is a *cap*, not a
target, and a window only grows as fast as the sender has bytes to acknowledge. `bulk-1`'s source is itself
feedback-limited by the same shaped path, so its window stops at the bandwidth-delay product (≈470 KB at
95 Mbit and 40 ms) and never approaches the 10 MiB ceiling. **A single TCP source cannot offer more than the
path carries, so this instrument cannot expose an oversized window.**

The mirror case — 10 Gbit/s at 1 ms RTT against a 256 KiB ceiling, i.e. a fifth of the path — is still
untested, and it would need a path whose capacity is *higher* than any condition here provides.

**So the gap is narrower than this entry first claimed and its severity is unknown.** An oversized window
becomes reachable only when the offered load exceeds the path (several concurrent flows on one shaped link, or
a UDP source), and no cell does that today: `bulk-pair` gives two services their own streams but not one
saturated shared link, and `udp-blast` measures loss, not queueing delay. Recording the correction rather than
the prediction is the point: the arithmetic was right and the reachability was not.

**Why this matters for the next decision.** It is the one open item that can move a *product* number on a real
deployment rather than on loopback, and it is also the one the model is thinnest on: there is no cell that
carries bulk through a rate limit while an interactive probe runs. `timeline` is the closest — its interactive
series runs alongside the bulk stages — at 358 s per arm-round at `--scale 0.05`, so two arms and three rounds
is about 36 minutes. **That is the decisive measurement and it has not been made**: `bulk-1` alone would show
carried throughput but not the standing delay, which is the symptom.

**What is not a gap, for the same reason.** The `mhd` stream's own read path (1.8 µs), the ack path (§4.154),
recovery (§4.126/§4.155) and the pool's structure were each measured and found sound; the deficit on a clean
path is the userspace task hop (§4.134/§4.145), decided. So the remaining risk is concentrated in **flow
control against a capacity limit**, not in the datapath.

### 4.161 Auditing the plan for performance items I had not closed: two found, one measured (2026-11-09)### 4.161 Auditing the plan for performance items I had not closed: two found, one measured (2026-11-09)

The goal was marked complete and then a direct question asked whether the plan was really all handled. It was
not: re-reading the original against the record found **three stale statements and two unclosed performance
items**, all in the performance half.

**The stale statements, now fixed.** §0's row for phase 6 still said "so this one has to wait for an
`l4-plain` baseline record" — that baseline exists (15.840 Gbit/s, §4.143) and the judgement is done (96.8 %,
§4.146) — *and* it repeated §4.157's wrong default ("`molehill` inherits `noise_data=True`, not the product
default"), which is backwards. The two closing paragraphs of §0 still said "the human has decided: attack the
25 µs" (§4.145 closed it as declined) and "whether 2.2 % per lane is acceptable must be decided by a human"
(§4.153 decided: keep 1 ms). **I had updated the table row and left the prose that said the opposite**, which
is the same failure as §4.157 in a different form: fixing the copy I was looking at instead of every copy.

**Unclosed performance item 1: §6.4's "measure `loss1`/`loss5`/`jitter` in the same round".** Only `loss1`
had been run. `loss5` is now measured on `rr-1`, four arms, six rounds, 28 samples, 1 732 s:

| arm | `rtt_p50_ms` | `rtt_p99_ms` | `rate_per_s` |
|---|---|---|---|
| `l4-plain` (mhd) | 200.64 | 865.11 | 3.95 |
| `l4-plain~aa` (its twin) | 200.65 | **794.82** | 4.05 |
| `frp` | 200.79 | 907.64 | 3.90 |
| `rathole` | 200.61 | 810.65 | 4.10 |

**The arms are indistinguishable, and the proof is the twin**: mhd differs from itself by 8.8 % on p99, which
is wider than the whole spread across arms (795–908). The model says why — this cell's `setup_p50_ms` needs
**1 075 rounds** to resolve 15 %, and its `rtt_samples` resolve 6.8 % against a 0 % floor. So `rr-1`+loss5
**cannot** answer the carrier question, exactly as `rr-1`+loss1 could not (§4.135). What it does answer:
nothing regressed beyond noise.

**Unclosed performance item 2, and this one is a real gap: §10.4's "the existing `loss5` latency *and*
throughput advantage must not be erased".** That advantage (3.7× throughput, 31 % tighter tail) was measured
on the **`timeline`** scenario with `MOLEHILL_DATA_CARRIER` pinning each carrier — a different cell from
anything run in this session. At `--scale 0.05` it is 358 s per arm-round, so two carrier pins × four rounds is
about **48 minutes**, and it has **not been run**. Until it is, the claim that this session's changes (the
drain loop, the one-range probe, the RACK revert) left the loss5 advantage intact **rests on bulk-n and loss1
only**.

**A third item, measurement-side: §3.4's protocol metrics were never registered.** §3.4 asks for
`transport_open_p99_us`, `transport_first_byte_p99_us`, `transport_recovery_p99_us` and
`transport_stream_error_rate_pct` with unit, direction, denominator, applicable workloads, materiality,
selfcheck and bilingual docs. The model holds **37 metrics and none of them is a `transport_*` one**, and no
scenario invokes the harness. The numbers *are* reported, by the harness's own NDJSON, so §10.3's "report L1/L2
independently" is satisfied in substance — but not in the form §3.4 specified, and they cannot appear in a run
file or the gate. `HANDOFF.md` §0 line "protocol metrics and the runner workload are not wired yet" has been
true since the plan was approved.

**So the honest answer to "is it all handled": no.** Two items remain and one is a real verification gap:
`loss5` on the `timeline` cell (~48 min), `jitter` (§6.4 names it, never run), and the protocol metrics'
registration (§3.4). The first two are measurements; the third is a small feature.

### 4.160 The loop's work is finished, and here is exactly what that means (2026-11-08)### 4.160 The loop's work is finished, and here is exactly what that means (2026-11-08)

Every section of the plan now carries a status, and no row of its progress table says "not started" — the
last one, phase 4, was a *standing process* rather than a phase and now says so with the four times this
session used it. So this is the point to say what is finished and what is not, rather than to keep finding one
more thing to measure.

**Of the six acceptance criteria, four are met, one is met at an indication, one was declined:**

| criterion | state |
|---|---|
| `bulk-n` ≥ 13.35 Gbit/s | **met** — 15.339, 96.8 % of its recorded baseline (§4.146) |
| `capacity` 8/8 | **met** — `capacity_streams` 8, `slo_broken` 0 at every level (§4.129) |
| gate green | **met** — `just check`, `interop` 3/3, `l3-accept` 16 PASS, both carriers 430/0 (§4.149), under a stated repeat policy (§4.158) |
| no resource leak | **met** — `drift_rss` 3.29 MiB/min against a floor of 50, no wedge (§4.150) |
| `timeline[clean]` p99 ≤ 50 ms | **indication only** — 24.87 / 14.34 ms with zero errors at `--scale 0.05`; the formal judgement is the release sweep at `--scale 1.0`, 15.9 hours (§4.143) |
| no worse than TCP and peers | **declined** — unmet on the clean loopback cell, and the change that would fix it was refused as too much configuration surface (§4.145) |

**What "finished" therefore means**: the plan is executed as far as this branch's authority allows, and the two
items that remain are outside it — one by the plan's own design (a release-time measurement, and the loop is
told not to run release sweeps) and one by the human's decision. Running that ritual is a new instruction, not
an unfinished task, and it needs the "no release-oriented sweep" constraint lifted to happen here.

**What a future round would need to be worth starting**: a new instruction, or a defect. There is no third
kind — the measurement queue is empty, the decision queue is empty, and the record says so in three places
(`§0`, §5 and the session objective).

### 4.159 The next release is a re-baseline release, and it is recorded before the ritual (2026-11-08)### 4.159 The next release is a re-baseline release, and it is recorded before the ritual (2026-11-08)

Checking whether the release path is healthy turned up one fact worth having early, and one false alarm of my
own.

**The fact.** The benchmark's engine hash changed in this session, and the metric registry did not:

| | `engine_hash` | `metrics_hash` |
|---|---|---|
| `benches/records/results-bench-v0.11.2.json` | `deec5d29798c5a68` | `e240acbf6d8515a0` |
| current runs (`bulk-n`, `soak`) | **`031034b4b187aeae`** | `e240acbf6d8515a0` |

The engine covers the method modules, adapters and probes — `model.py` gained `l4-plain` and `Arm.noise_data`
— so `docs/release.md`'s rule applies: **"a method-changing release is a re-baseline release"**. The gate
runs without `--baseline`, and the record it produces becomes the next baseline. That is now written into
`CHANGELOG.md`'s `[Unreleased]` under *Changed*, where the rule asks for it, instead of being discovered on
the day. The metric meanings, directions and floors did not move — only the instrument.

**The false alarm.** The changelog also claims, from an earlier session, that "mhd wins on a lossy path and
TCP wins on a clean one, and the crossover is between 1 % and 5 % loss". §4.135 measured **1 %** and found all
four arms tied at p99 ≈ 246 ms — which is *consistent* with a crossover between 1 % and 5 %, so the claim
stands and I did not touch it. Then I checked its link and reported the anchor dead, because I grepped for
`^## ` and the section is a `###`: `### Where mhd wins, and where it loses (2026-11-07)` at line 1025 slugs
to exactly what the changelog links to. **Two minutes, one correct claim and one wrong accusation** — the
same lesson in miniature, applied to a link instead of a number.

### 4.158 "Green" now means a stated repeat policy, not one lucky run (2026-11-08)### 4.158 "Green" now means a stated repeat policy, not one lucky run (2026-11-08)

The acceptance asks for both integration suites green, and this session's own record says that was not enough
to mean anything: before §4.114 the striped cell failed about one run in four, and §4.107 quoted a day of
6/6 followed by a day of 13/24. A single pass therefore proved nothing, which is why the criterion needed a
repeat policy rather than a tick.

**Measured now**, on the current tree:

| what | runs | result |
|---|---|---|
| `striped_data_channels` alone | 20 | **20 passed, 0 failed** |
| `integration_test` whole suite (22 cases) | 3 | **22 passed each**, 90.3 s / 91.0 s / 92.6 s |

So the policy this record adopts: **the integration suite is called green when a full run passes three times
in a row and the once-flaky cell passes twenty times in a row.** Twenty is not a statistical proof of
zero rate — at a 1-in-20 rate the chance of seeing none in twenty is 36 % — but it is the difference between
"it passed" and "it passes", and it is what the earlier measurements of the same cell never had.

**The stability shows in the durations too.** The full suite used to take 40–70 s per failing run plus the
stall; it now finishes in 90–93 s consistently, which is the same wall-clock every time — a stall would show
as one run an order of magnitude slower, and none did.

### 4.157 §4.105 was wrong about which default the bench was measuring (2026-11-08)### 4.157 §4.105 was wrong about which default the bench was measuring (2026-11-08)

Following a user-facing claim to its source turned up a mistake of mine, ten rounds old and published on both
`benchmarks` pages.

**The claim.** §4.105 said "the product's default is `false`" about `data_enable`, concluded that every L4 arm
— all of which write `data_enable = true` — had never measured the plane a default deployment runs, and put
that sentence on the benchmarks pages as a limitation.

**What the code says**, and I should have checked it then:

| where | default |
|---|---|
| `[client.noise].data_enable`, unset | **`true`** — `src/core/client.rs:322`, `unwrap_or(true)` |
| `[transparent.noise].data_enable` | **`false`** — `src/config/transparent.rs:54` |

So the default is **plain for a transparent claim and encrypted for a forwarding service**. The L4 arms'
`data_enable = true` **is** the L4 default; the benches were measuring exactly the plane an L4 deployment
runs. The `false` I quoted belongs to the L3 claim's config, and the migration note it came from
(`parsing.rs:961`) is a `transparent.transport` entry.

**What that changes.** Not one number: every measurement stands, including `l4-plain`'s, which is still one
knob apart from `l4` and still prices the encryption and its opening shape. What changes is the **claim about
coverage**, and it was the wrong way round — the pages told a reader that their L4 tables described a
non-default plane, when those tables *are* the default plane and it is the transparent claim whose plane was
never measured here. `docs/transport.md` said "`true` (the client default)" all along, and it was right; I
took the other reading from a migration note without opening the resolver.

**Fixed in three places**, because all three carried it: the English bullet, its Chinese mirror, and the
`l4-plain` comment in `bench/bench/model.py`, which called it "the data plane a default deployment runs". Each
now states which plane is whose default and cites the resolver.

**This is the third time this session that a figure or fact taken from my own notes, rather than from the code
or a fresh measurement, was wrong** — §4.133's 45 µs against a stale 64–80, §4.141's two unverified
experiments, and now this. The rule that keeps emerging is the one already written down: check the artifact,
not the record of it.

### 4.156 The carrier's recovery policy now has a home in internals.md (2026-11-08)### 4.156 The carrier's recovery policy now has a home in internals.md (2026-11-08)

`docs/internals.md` was not *wrong* about the carrier — it says an `mhd` lane is a UDP connection with its
own packet numbers, acknowledgements and streams — but it was **silent** on how that recovery actually
behaves, and five of this session's changes live there. A contributor reading the page learned the shape and
nothing about the policy.

One paragraph now states it where that audience looks: an acknowledgement is scheduled by every data-carrying
packet and every credit change, with no delayed-ack timer and no packet number on an ack-only packet; loss
comes from the three-packet threshold or a reorder window from the peer's frontier; a probe re-sends **one**
oldest range rather than the flight; the pump wakes at most a millisecond apart while a stream is live —
2.6 ms worst fresh-stream open against 21.5, for about 2 % of a core per idle lane — and sleeps on a timer
when every stream has ended; and stream ids are monotonic in both directions, the minter skipping an id a
live stream holds and a late packet for a retired stream dropped with its window returned.

**Why there and not here.** AGENTS.md's "one topic, one home" puts the design and its trade-offs on the
contributor page and the measurement record on this one. The numbers travel with the policy because a
contributor choosing a poll interval needs them; the experiments behind them stay in §4.101 and §4.152.

**What it does not say.** No history — not that RACK was tried and reverted, not that the page was silent
before. A user-facing or contributor page states what is true now; the story belongs here, and this is it.

### 4.155 §6.4's verification list, audited: nine of ten covered, one gap filled (2026-11-08)### 4.155 §6.4's verification list, audited: nine of ten covered, one gap filled (2026-11-08)

The plan's §6.4 names ten shapes that the fake-clock and in-memory-link tests must cover. Nobody had checked
them one by one; this does, and each maps to a test that exists:

| §6.4 shape | the test |
|---|---|
| first packet lost alone | `a_lost_opening_packet_is_re_sent_within_the_cheap_timer`, `a_re_sent_opening_takes_the_cheap_timer_on_a_busy_lane` |
| **last packet lost alone** | **was missing** — added below |
| the three-packet threshold | `three_later_acks_declare_a_loss` |
| a loss declared by time alone | `the_reordering_window_declares_a_loss_without_later_acks` |
| reordering | the same test: the window is what keeps a reordered packet from being called lost |
| a late acknowledgement | `an_acknowledgement_after_the_loss_still_retires_the_record`, `a_late_acknowledgement_still_frees_the_send_buffer` |
| consecutive probe timeouts | `ten_silent_retries_need_five_seconds_of_silence`, `silence_backs_off_and_then_kills_the_path` |
| a single-packet probe | `a_small_flight_retransmits_in_twenty_milliseconds`, `a_probe_re_sends_one_range_not_the_flight` |
| an opening packet inside a wide bulk flight | `a_re_sent_opening_takes_the_cheap_timer_on_a_busy_lane` |
| one-way credit recovery | `credit_goes_out_from_an_end_that_has_nothing_else_to_send` |
| no-acknowledgement memory bound | `the_lost_table_is_capped`, `a_lost_record_is_forgotten_after_its_hold` |

**The gap was the tail**, and it is the one shape where nothing but the deadline can work: the last packet of
a flight has no later packet to reach the three-packet threshold, and when it also ends the data there is
nothing behind it to acknowledge. `the_last_packet_of_a_flight_is_recovered_by_the_timer_alone` sends four,
acknowledges the first three, and shows the fourth is declared lost by the timer and put back on the wire.
Suite green at 380.

**What this audit does not claim.** A test existing is not the same as a behaviour being right — that is what
the measurements in §4.124–§4.127 were for. This says the plan's list is covered, not that the carrier is
correct beyond what those tests assert.

### 4.154 §6.3's acknowledgement policy, stated and pinned (2026-11-08)### 4.154 §6.3's acknowledgement policy, stated and pinned (2026-11-08)

The plan's §6.3 was the one item never touched: "state which packets must trigger an acknowledgement
immediately, and whether holes and credit updates reach the peer promptly". The code's answer, now written
down and pinned:

- **Every packet that carried stream data makes an acknowledgement pending** (`apply_datagram`'s stream arm),
  and so does **every credit change** (`credit_due`, §4.101's one-way-flow fix). There is **no delayed-ack
  timer**: the block rides the next packet this end builds, and if that packet also carries credit or data,
  the acknowledgement rides along.
- **A packet that carries only an acknowledgement takes no packet number** (`FLAG_UNNUMBERED`), so it can
  never leave a hole in the peer's number frontier — the clause §6.3 asks to keep.
- **The bitmap is not widened.** §6.3 says only a measurement showing the single-stream byte prefix limits
  recovery would justify it; §4.108's prefix retirement and §4.142's numbers never showed that, so it stands
  at 64.

`a_packet_that_carried_data_is_acknowledged_in_a_packet_of_its_own` pins the first clause: a fresh end's
first packet is its **credit**, so the test takes the first packet that actually carries stream data, delivers
only that, and asserts the receiver answers with a packet carrying an acknowledgement, unnumbered. Disabling
the block's attachment fails it at "a packet that carried data must be acknowledged"; suite green at 379.

**Two wrong assumptions in my own test, and they are the interesting part.** The first version delivered the
*sender's first* packet and expected an ack — but that packet is the sender's credit, carrying no data, so
nothing was owed. The second expected the acknowledgement to travel alone — but it rides the receiver's credit
packet, which is both correct and cheaper. Both were me assuming a state instead of checking it, which is the
same failure §4.141 and §4.151 recorded; the fix is the same, and this time it was two rounds of it inside one
test.

### 4.153 The poll interval stays at 1 ms, decided with the curve in hand (2026-11-08)### 4.153 The poll interval stays at 1 ms, decided with the curve in hand (2026-11-08)

§4.152 put three points on the table and the human's answer was to **keep 1 ms**, the shipped value. No code
change: the constant was restored before the measurement and `git diff` is empty, so this entry records a
decision rather than a change.

**What the decision was made against**, which is the point of having measured the curve:

| `READ_POLL` | idle CPU per lane | worst fresh-stream open |
|---|---|---|
| **1 ms — kept** | **2.2 % of a core** | **2.6 ms** |
| 5 ms | 0.9 % | 6.5 ms |
| 20 ms | 0.2 % | 21.5 ms |

The 20 ms row is the state before §4.101; choosing 1 ms means paying 2.2 % of a core per idle live lane — about
9 % for a pool of four — to hold the worst fresh-stream open at 2.6 ms instead of 21.5. A 5 ms middle point was
available at a third of the CPU and was not taken, so the latency precedence in the plan's constraints
(延迟 > 吞吐 > CPU) is what the decision followed, stated in numbers rather than in principle.

**And one thing the curve changed about how this is judged.** p99 reads 78–101 µs at all three points, flat
inside noise; the trade lives entirely in the max, where the 21.5 ms event is rarer than one request in a
thousand. So a p99 SLO cannot express this trade, and an acceptance written only in p99 would have let the
20 ms setting look identical to the 1 ms one. If a future round wants a guard on this, it has to be a max or a
"worst N seconds" metric, not a percentile.

**That closes the last open product call in the objective.** What remains outside this loop's authority is
`timeline[clean]` at `--scale 1.0` — the release sweep's 15.9-hour measurement (§4.143) — and the peers
criterion, closed as declined (§4.145).

### 4.152 The poll-interval trade is a curve with a knee, not a binary (2026-11-08)### 4.152 The poll-interval trade is a curve with a knee, not a binary (2026-11-08)

§4.151 left a product decision with two ends: 2.2 % of a core for a 1 ms poll, or the 21 ms tail §4.101
fixed. Three points make it a curve, and the middle one matters.

| `READ_POLL` | idle CPU per lane (server / client) | fresh-stream `complete_us` **max** | p99 | p50 |
|---|---|---|---|---|
| **1 ms** (shipped) | **2.20 % / 2.20 %** | **2.6 ms** | 101 µs | 49 µs |
| 5 ms | 0.80 % / 1.00 % | 6.5 ms | 78 µs | 52 µs |
| 20 ms | **0.20 % / 0.20 %** | **21.5 ms** | 87 µs | 49 µs |

Five thousand fresh streams per point, so every request opens a stream — the shape §4.101's tail appeared in.
CPU scales as one over the interval (2.2 → 0.9 → 0.2 %), which is what a wake rate should do.

**And the trade shows in the max, not in p99.** p99 reads 101 / 78 / 87 µs across the three — flat inside this
sample size's noise — while the max moves 2.6 → 6.5 → **21.5 ms**, and 21.5 ms at a 20 ms poll is §4.101's
tail reproduced to the millisecond. That is worth stating plainly, because it means **a p99 SLO would not
see this trade at all**: the 21 ms event is rarer than one in a thousand requests, which is exactly why §4.101
found it by looking at a tail and not at a percentile.

**So the decision has three points, not two:**

- 1 ms: 2.2 % of a core per idle lane, worst fresh-stream open 2.6 ms.
- 5 ms: 0.9 %, worst 6.5 ms — a third of the CPU for a tail that is still under a millisecond-scaled budget.
- 20 ms: 0.2 %, worst 21.5 ms — the state before §4.101.

The constant is back at **1 ms**, the shipped value, with `git diff` empty: this round measured the curve and
changed nothing.

### 4.151 An idle lane with a live stream costs 2.2 % of a core — §4.147 measured the wrong state (2026-11-08)### 4.151 An idle lane with a live stream costs 2.2 % of a core — §4.147 measured the wrong state (2026-11-08)

§4.147 reported that an idle live connection costs 0.00 % of a core. **It measured an idle connection with no
live streams**, and the difference is two orders of magnitude.

**How it was caught.** The clamp that §4.101 added — a pump with live streams may not sleep past 1 ms — has a
precondition, `has_live_streams()`, and §4.147 never checked it. It is on the `mhd window` line now
(`live=`), and during that hold it reads:

```
cycle=n=1 packets=1     live=false
```

Both ends, every line. The requests finish their streams, so a plain hold is an idle *connection* with
nothing in it: the pump sleeps on the keepalive timer, runs one or three passes a second, and spends nothing.
That is a real measurement of a real state, and it is not the state the open item asked about.

**The harness now opens a stream for the hold** (`stream_open: true` in the NDJSON), and the same
measurement — `/proc/<pid>/stat` over five seconds, four runs — reads:

| end | run 1 | run 2 | run 3 | run 4 |
|---|---|---|---|---|
| server | **2.20 %** of a core | 2.20 % | 2.20 % | — |
| client | 1.60 % | 2.00 % | 2.20 % | 2.20 % |

**Two percent of a core, per idle lane, on both ends.** At the default pool of four that is ~9 % of a core
per connected client doing nothing, and it is exactly what §4.101 bought: the 21 ms tail it fixed was a
reader waiting for a pump that had gone to sleep, and the fix was to stop it sleeping past a millisecond.
The trade was never priced until now.

**What that does not decide.** Whether ~2 % per idle lane is acceptable is a product call, and it now has a
number to be made against instead of an assumption. The alternative — wake on the timer only, and accept the
tail — was measured as a 21 ms p99 tail on a fresh stream (§4.101), so the trade is 2 % CPU against 21 ms.

**And the discipline held this time.** §4.141 says a change whose effect is measured must first be shown to
take effect; the precondition set that standard for a *measurement* too, and it caught a state I had assumed
rather than checked.

### 4.150 The soak: no wedge, and a drift fifteen times below the project's own floor (2026-11-08)### 4.150 The soak: no wedge, and a drift fifteen times below the project's own floor (2026-11-08)

The last resource property never measured: what a long run does to memory, file descriptors and threads.
`--profile soak --arms l4-plain`, one round, 952 s (15.9 min), the staged timeline walking clean, loss1,
rtt100, loss5 and clean again.

| metric | value | the project's floor |
|---|---|---|
| `drift_rss_mib_per_min` | **+3.2949** | 50 MiB/min |
| `drift_fds_per_min` | **+0.1848** | — |
| `drift_threads_per_min` | **−0.0079** | — |
| `wedge_count` (silences over 10 s) | **0** | 1 |
| `wedge_max_s` (longest interactive silence) | 5.005 | 1.0 |
| `rss_peak_mib` / `fds_peak` / `threads_peak` | 177–233 / 56–60 / 20–22 | — |

**Nothing leaks at the standard this project sets.** The RSS slope is a least-squares fit over the whole run,
not a first-to-last difference, so a warm-up ramp would still show — and it reads 3.29 MiB/min against a
materiality of 50. Descriptors grow 0.18 a minute (about eleven an hour) and threads are flat. **No silence
crossed ten seconds**, which is what `wedge_count` counts; the longest was 5.0 s, on a shaped stage.

**Per stage**, and consistent with everything before it: clean p99 **7.05 ms** and clean#2 **6.27 ms** with
zero errors; rtt100 p99 401 ms, i.e. the 200 ms shaper each way; loss1 p99 1 065 ms and loss5 2 090 ms with
a 0.33 % error rate — the shaped cells are the shaper plus the carrier's retransmission, which is what §4.135
found when four tools tied on the same condition.

**What this is not.** One arm, no A/A twin, so the model produced no verdict — "no claim cleared the floors"
with zero comparisons. These are absolute readings against published floors, which is the only thing a
single-arm soak can say, and the drift number is context rather than a claim.

### 4.149 The acceptance gates, run rather than assumed (2026-11-08)### 4.149 The acceptance gates, run rather than assumed (2026-11-08)

The criteria name four gates that had never been run in this session — `just check`, `just interop`,
`just l3-accept` and both carriers' integrations. All four are green:

| gate | result |
|---|---|
| `just check` (the whole chain: fmt, clippy ×2, machete, audit, deny, outdated, docs, bench self-check, tests) | **exit 0**, "pre-push checks passed" |
| `just interop` | **3 passed, 0 failed** — a new server refuses an old client and keeps serving; an old server refuses a new client and says so; an old server rejects an unknown dialect and survives |
| `just l3-accept` | **16 PASS**, none failed — including 200 KB in 65 KB chunks with no MTU black hole, 2 000 small round trips byte-exact, 16 concurrent flows byte-exact, the policy refusal before the device is touched, and a lane lent between claims byte-exactly |
| integrations, default carrier (= mhd) | **430 passed, 0 failed** across 13 test binaries |
| integrations, `MOLEHILL_DATA_CARRIER=tcp` | **430 passed, 0 failed**, same count |

**The two carriers agree on the count**, which is the shape the criterion asks for: the suite exercises the
same behaviour whichever carrier the data plane would use, and the TCP pin does not quietly skip the carrier
paths (it disables carrier *moves*, not the data channels).

**What is left unmet, and it is not a gate.** `"no worse than same-round TCP and peers"` — closed as
declined (§4.145), not pending. And `timeline[clean]` at `--scale 1.0` is the release sweep's 15.9-hour
measurement (§4.143), with the scale-0.05 reading (p99 24.87 / 14.34 ms, zero errors) standing as the
indication until the ritual runs.

### 4.148 The closing record: three user-visible fixes and one refused comparison, written down (2026-11-08)### 4.148 The closing record: three user-visible fixes and one refused comparison, written down (2026-11-08)

The changelog and the user-facing benchmark page had fallen behind the work, and both are pages a reader
takes at face value.

**`CHANGELOG.md`'s `[Unreleased]` had two `### Fixed` headings** — a defect in its own right, since the
release ritual extracts a section by its first heading — and none of this round of fixes. Now one heading,
with three entries a user would recognise: a carrier that stopped delivering one direction no longer stalls
a transfer (§4.114, and the 10-of-10 / 2.96–3.90 s measurement is quoted); a packet arriving after its stream
ended no longer opens a new one (§4.121); a new stream can no longer be given an id a live stream holds
(§4.122).

**They are late, and the rule says they should not be.** AGENTS.md asks for the entry in the same commit as
the change; these landed 2–14 commits afterwards. Recording it here rather than pretending the discipline
held: the reason is that each fix was made inside a measurement round and the changelog was never opened —
which is exactly the failure mode the rule exists for.

**`docs/benchmarks.md` and its mirror gained the one bullet a reader most needs.** The list of what the model
cannot answer did not say that a TCP-based tool wins on this host: on a clean loopback cell mhd's round trip
is 45 µs against 20, and a proxied request 113 against rathole's 61, because TCP's loopback path is kernel to
kernel. The bullet says so in both languages, states that the change which would remove it was declined, and
says plainly that the carrier's case — per-stream recovery, no head-of-line blocking, datagram semantics — is
not measured by any scenario here.

### 4.147 An idle live connection costs 0.00 % of a core — and the 1 ms clamp is not what I thought (2026-11-08)### 4.147 An idle live connection costs 0.00 % of a core — and the 1 ms clamp is not what I thought (2026-11-08)

The open item since §4.101: a lane with a live stream wakes at `READ_POLL` (1 ms), so the design allows up to
a thousand wake-ups a second per lane, and nobody had measured what that costs. The harness could not hold a
connection open, so it gained `--hold-ms` — the client keeps its lane alive and idle after its requests —
and both ends' CPU is sampled from `/proc/<pid>/stat` over five seconds.

| transport | end | CPU over 5 s |
|---|---|---|
| tcp | server / client | **0.000 cpu-s / 0.000 cpu-s** |
| mhd | server / client | **0.000 cpu-s / 0.000 cpu-s** (two runs) |

**The idle cost is nil, at this instrument's resolution.** Whatever the clamp allows, an idle lane does not
spend measurable CPU. The item is closed as measured rather than as assumed.

**But the shape is not what the clamp implies, and that part is unexplained.** With `MOLEHILL_MHD_STATS=1`
the pump's own line during the hold reads:

```
cycle=n=3 packets=1
```

**Three passes a second, not a thousand.** `has_live_streams()` is true here (the held stream is not reset),
and `wait()` caps the deadline at `now + READ_POLL` when nothing else is armed — so the pump should be
waking about a thousand times a second and the line should say so. It does not, and I did not find out why
inside this round. Recorded as an observation with its evidence and **not** as a finding: either the clamp
is not in the path I think it is, or `cycle` counts something narrower than passes.

**What that means for the item.** The cost question is answered — nil — and the mechanism question is a new
one, smaller: why does an idle lane with a live stream run three passes a second when the code says it may
run a thousand? It is not a performance problem in either direction, which is why it is written down rather
than chased this round.

### 4.146 `bulk-n` passes the 85 % line at 96.8 % of its baseline (2026-11-08)### 4.146 `bulk-n` passes the 85 % line at 96.8 % of its baseline (2026-11-08)

The first phase-5 measurement, against the baseline §4.143 recorded rather than against a neighbour:

| arm | `throughput_gbps` | of baseline | vs 13.35 | `cpu_cores` | `rss_peak_mib` |
|---|---|---|---|---|---|
| `l4-plain` (HEAD) | **15.339** | **96.8 %** | **PASS** | 10.43 | 155.65 |
| `l4-plain~aa` | 15.679 | 99.0 % | PASS | 10.57 | 153.80 |

Six rounds, 14 samples, 110.7 s. **Passes with margin**: 96.8 % against a floor of 85 %, and the A/A twin
reads 99.0 %, so the 2.2 % below baseline is inside this cell's own spread. `cpu_cores` and `rss_peak_mib`
are indistinguishable from the twin.

**What this covers.** Everything since the baseline was taken — the RACK revert (§4.125), the one-range PTO
(§4.126) and the six instruments added while chasing the 25 µs (§4.132–§4.142) — costs nothing measurable on
bulk. That is the regression guard the plan's §9 asks for, and it is green.

**What it does not cover.** The criterion is "not below 85 % of a valid baseline"; it is met on this host,
this profile and this arm. A release record is still not what this is, and §4.143 says why.

### 4.145 The 25 µs stops here: one port per lane is too much configuration surface (2026-11-08)### 4.145 The 25 µs stops here: one port per lane is too much configuration surface (2026-11-08)

§4.144 priced the only path that removes the extra task hop — one UDP socket per lane — and the human's
answer was that it is too large a change to the configuration surface. **So it is not done**, and this entry
records the decision rather than leaving the thread dangling.

**What that settles.** The carrier keeps one server port and one demultiplexing dispatcher, and therefore
keeps the extra task hop on the receive path. The consequence is arithmetic that is now fixed rather than
open: a bare loopback round trip stays around 45 µs against 20 for a TCP socket, and a proxied request stays
around 113 µs against rathole's 61. **The acceptance line "p50/p90/p99 no worse than same-round TCP and
peers" is not met on the clean loopback cells, and cannot be met without that change** — which the product
has declined.

**What is not implicated.** Nothing in the attribution work changes: the carrier's own read path is 1.8 µs,
apply 1.49, lock 0.21, copy 0.09, wake 5.0, consumer entry 2.9 — all direct meters — and no measurement here
found a defect in the carrier's code. The gap is the cost of leaving the kernel, which is what the design is:
a userspace datagram carrier against a kernel-to-kernel TCP path on the same host.

**Where the carrier can still win, stated so the record is not one-sided.** Every one of those numbers is a
*loopback* number, where TCP pays nothing for arriving in the kernel. On a real path the kernel advantage
disappears and per-stream recovery, no head-of-line blocking across the pool's streams, and the option of
`datagram` semantics are what the design buys. **No cell in the model measures any of those** (§4.125: the
lossy cell ties because the shaper dominates; the reorder-window cell does not exist). So the carrier's case
rests on an argument the bench cannot currently test, and that is the honest position to leave it in.

**Consequence for the plan.** The "no worse than peers" criterion stays **unmet and closed as declined**,
rather than unmet and pending. The remaining phase-5 work — throughput and resources, `bulk-n` against
13.35 Gbit/s, the capacity ramp — is unaffected and is where the remaining measurable value is.

### 4.144 The 25 µs is one extra task-hop per direction, and removing it costs a port per lane (2026-11-08)### 4.144 The 25 µs is one extra task-hop per direction, and removing it costs a port per lane (2026-11-08)

§4.142 closed the read path: the carrier's own work is 1.8 µs and 2.9 µs more when a wake is needed. Every
remaining number is a task hop, so they can simply be added:

| hop | cost | source |
|---|---|---|
| a parked task's wake → run | 5.0 µs | direct meter, 29 000/s |
| apply the datagram | 1.49 µs | direct meter |
| woken consumer → entering its read | 2.9 µs | direct meter, 25 % of reads |
| **one hop on the receive path** | **9.4 µs** | |
| **both directions** | **18.8 µs** | |
| measured gap, mhd 45 µs against TCP 20 µs | **25 µs** | §4.134 |

**Three quarters of the gap is one extra task-hop per direction.** A TCP socket's data arrives in the kernel
and its reader is woken by the kernel: one task per direction. mhd's data is received by a *pump* or a
*dispatcher*, applied there, and only then handed to the consumer: two tasks per direction. Remove one hop
each way and the round trip would be about **26 µs** — within 6 µs of TCP, out of 25 today.

**How to remove it, and what it costs.** The consumer would have to be the task that receives, which means
**one UDP socket per lane** on the accepted side: the listener currently receives every lane on the same port
and demultiplexes by lane id, which is exactly the extra hop.

- *The win*: the accepting task does `recvmsg` → apply → read in one hop. Both directions would then be one
  task, like TCP.
- *The price*: a **port per lane**. The pool opens N lanes per client, so a client that has a pool of four
  holds four server ports instead of one — more NAT bindings, more firewall surface, and a wire change (the
  client must be told which port carries which lane, so it has to ride the accept path in dialect 6.0).
- *Not on the table*: any variant that keeps one port. The demultiplexer has to be a task, and the consumer
  has to be woken by it; §4.142 measured both halves and they are the 9.4 µs.

**So the decision is a product decision, not a tuning one**: whether mhd is willing to hold one server port
per lane to buy roughly 19 µs of loopback round trip. That is why this stops here rather than at a commit —
it changes the carrier's network footprint, which the plan's own constraints treat as a product boundary, and
"attack the 25 µs" was decided before this was the price.

### 4.143 The 85 % line has a baseline now, and the release cell has a price (2026-11-08)### 4.143 The 85 % line has a baseline now, and the release cell has a price (2026-11-08)

Two criterion gaps were left open. One closes here; the other turns out to be a cost question rather than a
forgotten task.

**A baseline for `bulk-n` on the arm that ships.** The published records cannot serve (§4.128: a `sweep` with
no `bulk-n` cell, and a `mohill` row that runs the encrypted plane under a default-sounding name). So the
baseline is recorded here, with the method that produced it, and the rule becomes arithmetic:

```
just bench run --profile dev --arms l4-plain --scenarios bulk-n --rounds 6 --aa
fingerprint 6e70327078ce7037   engine 0967cd826c743b04   elapsed 167.9 s
```

| arm | n | median `throughput_gbps` | min | max |
|---|---|---|---|---|
| `l4-plain` (the shipped code) | 6 | **15.840** | 15.595 | 15.931 |
| `l4-plain~b` (same code, second build) | 6 | 15.740 | 10.785 | 15.776 |
| `l4-plain~aa` (same binary twice) | 6 | 15.693 | 13.978 | 15.867 |

**85 % of 15.70 Gbit/s is 13.35 Gbit/s**, so that is the number a future run is judged against — on this host,
with this profile, on this arm. It is not a release record and does not pretend to be one: `benches/records/`
holds release artifacts, and there is no version here to name one after.

**The release cell's price, so nobody plans around it by mistake.** `timeline` at `--scale 1.0` costs
**119 minutes per arm-round** — measured 358 s at `--scale 0.05` (§4.130) and scaled linearly. The acceptance
asks for it over four arms and two rounds: **15.9 hours**. Even one arm and one round is two hours.

So `timeline[clean]` at scale 1.0 is not a task this loop can run; it is the release sweep, which is what
the plan's wording says and why it says it. What has been done at a fifth of the scale (§4.130) stands as an
indication — p99 24.87 ms and 14.34 ms with zero errors — and the judgement waits for the ritual.

### 4.142 The park is mostly the consumer coming back by itself, not a late wake (2026-11-08)### 4.142 The park is mostly the consumer coming back by itself, not a late wake (2026-11-08)

The instrument §4.141 asked for: `rx_wake`, the time from `waker.wake()` to the consumer entering
`poll_read`, recorded beside the count so a null could be told from a no-op. It fires —
**43 677 samples against 171 394 reads** in one 60 000-request run — and that ratio is the finding.

| what a reader pays | per call | how often |
|---|---|---|
| `waker.wake()` → **entering `poll_read`** (`rx_wake`) | **2.9 µs** | 25 % of reads |
| entering → holding the connection lock (`rx_lock`) | 0.21 µs | every read |
| the copy inside the lock (`io_read`) | 0.09 µs | every read |
| the whole park (bytes ready → taken) | 13–15 µs | every parked read |

**Three quarters of the reads were not woken at all.** The reader was not parked when the bytes arrived, so
`waker.wake()` had nothing to wake, and it came back on its own schedule. The park is measured from *bytes
becoming ready*, so it charges the carrier for however long the consumer was busy elsewhere — in the L1
harness, finishing the previous echo.

**So the carrier's read path is fully accounted for, and it is small**: apply 1.49 µs, lock 0.21, copy 0.09,
and 2.9 µs when a wake is actually needed. Nothing in it is 10 µs, and there is no longer anywhere in the
carrier to look for the 25 µs.

**What that means for the comparison, and it is a correction of method as much as of result.** The park was
never a carrier metric — it is "how long the consumer took to come back", and a TCP echo pays the same
consumer latency. Comparing parks across transports measures the two harnesses' loops, not the two carriers.
The difference that *is* real is the number of hops on the critical path: mhd has write → pump's syscall →
dispatcher's syscall → apply → wake → copy, where TCP has write → kernel → read. Each hop is a task (or a
syscall) of a few µs, and §4.140's arithmetic — two wakes plus the apply ≈ 12 µs against TCP's one wake ≈ 5 —
is the only part of the 25 µs that any measurement here supports.

### 4.141 Two of my three "exclusions" were never verified to fire (2026-11-08)### 4.141 Two of my three "exclusions" were never verified to fire (2026-11-08)

Going back over the numbers to write the summary turned up something worse than another null result.

**§4.138's bound never fired.** The pass was capped at 64 datagrams from the *listener* to test whether the
dispatcher holds its worker while a reader's wake waits. The listener's own cadence line says how many
datagrams a batch carries:

```
listener cadence batches=34424 datagrams=34535
```

**1.003 datagrams per batch.** Sixty-four was never reached, so the cap changed nothing and the experiment
tested nothing. What the same line *does* show is that a pass holds the worker for one datagram's apply —
about 1.5 µs (§4.137) — so a long hold was never plausible; but "not plausible" is not "measured", and
§4.138's conclusion is withdrawn as established. It is now: the hypothesis is unsupported by the occupancy
data, and untested by experiment.

**§4.136's inline send was never verified to fire either.** It asserted no counter, no log line, nothing that
would distinguish "the writer sent it" from "the writer did not, and the pump did as usual". The p50 did not
move, which is consistent with the change firing and being worthless *and* with the change never firing. I
reported it as the former.

**Only §4.140 stands on a direct meter**: `rx_lock` measures the reader's wait for the connection mutex at
0.18 µs, with no gating condition to satisfy. That one is a measurement; the other two were attempts.

**The rule this earns, and it goes into the plan's evidence discipline**: a change whose *effect* is being
measured must first be shown to *take effect* — a counter, a line, a histogram shift — in the same run that
reports the effect. Otherwise a null result is indistinguishable from a no-op, and a null result that cannot
be distinguished from a no-op is not evidence about anything.

**What the numbers that do hold say about the 25 µs**, for whoever picks this up:

| stage | cost | how solid |
|---|---|---|
| apply, decode + ack + append | 1.49 µs | direct meter |
| reader's wait for the connection lock | 0.18 µs | direct meter |
| the reader's copy | 0.08 µs | direct meter |
| a parked pump's wake → run | 5 µs | direct meter, 29 000/s |
| the reader's park (bytes ready → taken) | 13–15 µs | direct meter |

Two wakes (dispatcher, then consumer) plus the apply is about 12 µs, which is the park. A TCP socket pays
**one** wake for the same work, which is the 5 µs line. That accounts for roughly 7 µs of the 25 µs gap; the
other ~18 µs is not in any instrument in this file yet, and the two attempts to find it in the carrier's own
code were both no-ops.

### 4.140 The reader is not blocked by the carrier: 0.18 µs to reach the lock (2026-11-08)### 4.140 The reader is not blocked by the carrier: 0.18 µs to reach the lock (2026-11-08)

§4.139 left two candidates for the 8–10 µs of the park that is not the wake: the consumer's own turnaround,
or the reader waiting on the same per-connection mutex the dispatcher takes per datagram. A meter separates
them — `rx_lock`, the time from entering `poll_read` to holding the lock, beside the existing `io_read`,
which is the copy inside it.

One L1 run, 60 000 requests, and per call:

| what the reader pays | per call |
|---|---|
| entering `poll_read` → **holding the connection lock** (`rx_lock`) | **0.18 µs** |
| the copy inside the lock (`io_read`) | 0.08 µs |
| the whole park, waiting for bytes | 12–15 µs |

**The reader is not blocked by the carrier.** 0.18 µs against a 13 µs park is not a contention story: the
dispatcher takes that mutex 175 000 times in a run and the reader waits a fifth of a microsecond for it.

**So the carrier's entire bookkeeping on a datagram is 1.8 µs** — apply 1.49, lock 0.18, copy 0.08 — and the
13 µs park is *the consumer's own scheduling*: after `waker.wake()` the echo task does not run for ~13 µs,
where the pump's own wake-to-run is 5 µs in the same run (`n≈29 000/s`).

**That is the honest shape of the 25 µs, and it is not a defect in the carrier's code.** Three tasks touch a
datagram in one process — the pump sends, the dispatcher receives and applies, the consumer reads — and the
consumer's wake lands behind the other two on the same runtime. The pump's 5 µs is the floor; the reader's 13
is what it costs when two carrier tasks are already busy on the same workers.

**What would move it, stated so nobody looks for it in the wrong place**: fewer tasks per datagram — the
dispatcher applying *and* the consumer reading in one task for a lane — or a runtime where a lane's tasks do
not share workers with the listener's dispatcher. Both are architecture changes with their own risks, and
neither is a tuning constant. That is where this line of work now stands.

### 4.139 Only 5 µs of the reader's park is the wake — §4.137's phrasing corrected (2026-11-08)### 4.139 Only 5 µs of the reader's park is the wake — §4.137's phrasing corrected (2026-11-08)

§4.137 said the reader's 13–15 µs park was "the reader's wait for its task to be scheduled". The same run
carries the number that tests that claim, and I had not read it: the pump's own wake latency lives on its own
line.

| measurement | p50 | p99 | max |
|---|---|---|---|
| **a parked pump waiting after its wake** (`n≈29 000/s`) | **5 µs** | 9–35 µs | 138 µs |
| a stream's reader waiting for bytes (`park_*`) | **13–15 µs** | 30–35 µs | 2 129 µs |

**So at most 5 µs of the park is the wake.** A task woken in this runtime starts running in 5 µs, measured
29 000 times a second on the same process in the same run; the reader takes three times that. The other
8–10 µs is **not** the wake, and §4.137's phrasing — "the reader's wait for its task to be scheduled" — was
too narrow. The park is measured from *bytes becoming ready* to *the reader taking them*, so it also carries
whatever the consumer was doing, and whatever it had to wait for before it could ask again.

**What that leaves, and it is a shorter list than before.** Between the wake and the read there are two
candidates, and they are separable: the consumer's own turnaround (in the L1 harness the echo loop, which
must write the previous reply before it reads again), and contention with the carrier's own tasks — the
reader's `poll_read` takes the same per-connection mutex the dispatcher holds while applying, and §4.114's
drain means it takes it thousands of times a second.

**The instrument that would separate them** is not the park: it needs the reader's *entry* stamped as it
enters `poll_read` and the lock wait timed inside it, so "the consumer was late" and "the consumer was
blocked on the carrier's lock" become different numbers. That is the next probe, and the pump's 5 µs is the
floor any design has to beat.

### 4.138 Bounding the drain pass did not help, so the drain loop is not the reader's shadow (2026-11-08)### 4.138 Bounding the drain pass did not help, so the drain loop is not the reader's shadow (2026-11-08)

§4.137 raised one hypothesis it could not test: that §4.114's unbounded drain lets the dispatcher hold its
worker while a reader's wake waits behind it. This tests it by bounding the pass at **64 datagrams per
wake-up** — far above the one-per-wake that lost 97 %, and low enough to yield at a bound.

| build | `complete_us` p50 | p99 | **`park_p50_us`** | park p99 |
|---|---|---|---|---|
| unbounded (three runs) | 48–54 | 75–78 | **13–15** | 31–34 |
| bounded at 64 (three runs) | 50–53 | 74–79 | **15–16** | 30–35 |
| unbounded again, after reverting | 52 | 75 | **16** | 35 |

**No effect, and the third row is the point**: the unbounded build reads `park_p50_us = 16` on a rerun, so
13–16 is this instrument's run-to-run noise. The park cannot resolve a 1–2 µs change, and there was no
change to resolve. **Reverted**, and the hypothesis is dead: the drain loop is not what delays the reader.

**A mistake worth recording, because it nearly produced a false conclusion.** The first attempt at this
measurement printed three "bounded" runs that were **measurements of the unchanged code**: the edit script
asserted on an anchor that no longer existed and threw *before* writing the file, and I read the numbers
before checking that the change was in the tree. `grep -c DATAGRAMS_PER_PASS` returned 0 and `git diff
--stat` was empty — that is now the first thing I check before quoting a number from a change.

**Where this leaves the 25 µs.** The park is a task-wake latency of ~15 µs with nothing left to blame
upstream of it: the apply is 1.5 µs, the syscall batching works, the dispatcher's pass is not in the way, and
the sender's dwell is 2–3 µs. What is left is the cost of the wake itself — the waker path (a custom
`Waker` behind `Wakes`, plus a `Notify`) and the runtime's readiness to run the reader's task. That is the
next measurement, and it needs a different instrument than the park: the park says how long, not why.

### 4.137 The 25 µs is scheduling, not computation — and the carrier's own work is 1.5 µs (2026-11-08)### 4.137 The 25 µs is scheduling, not computation — and the carrier's own work is 1.5 µs (2026-11-08)

The receive path was said to be the next target (§4.136). Before adding anything, the instrument that
already existed was made reachable from the harness — `probe::start_stats()`, which starts the product's own
per-second reporter, gated on the same `MOLEHILL_MHD_STATS` switch, and first landed inside `impl Listener`
by mistake and did not compile until it was moved to module scope. Then 60 000 requests through the L1
harness, both ends release, loopback, clean:

| what | p50 | p99 | max |
|---|---|---|---|
| a stream's **reader waiting for bytes** (`park_p50_us`) | **14–17 µs** | 34–76 µs | 2 129 µs |
| a stream's **first byte waiting for the wire** (`dwell_p50_us`) | 2–3 µs | 10–18 µs | 144 µs |

and the cumulative phase timings, per datagram, from the same run:

| stage | cost |
|---|---|
| `on_datagram`, entry to return (`rx_total_us` / `rx_total_n`) | **1.49 µs** |
| ├ `decode` | 0.06 µs |
| ├ `ack` | 0.70 µs |
| └ `append` | 0.55 µs |

**So the carrier's own work on a datagram is 1.5 µs and the reader's wait for its task to be scheduled is
14–17 µs.** The 25 µs gap against a TCP socket is **scheduling, not computation** — and that is why the
inline send in §4.136 was always going to fail: the sender's dwell was 2–3 µs, so there was nothing to win
on that side.

**A hypothesis this raises, which I cannot test retroactively.** §4.114's drain loop makes the dispatcher
keep taking datagrams until the socket is empty. That fixed a 97 % loss, and it also means the dispatcher can
hold its worker while a reader's wake waits behind it — the park went *unmeasured* before that change (the
`mhd-stats` line existed but the harness could not start the reporter), so there is no pre-§4.114 park to
compare against. Stating it so the next step can be designed around it rather than rediscovering it: if the
park is the drain loop's shadow, the fix is to bound a pass by *time* (or by datagrams shared with the
wake-ups it delays) rather than by "until empty", and the measurement is the park's p99 against the same
build with the bound tightened.

**What this rules out, and it is most of the chain**: `recvmsg`, routing, decode, the ack block and the
payload copy together are 1.5 µs. The dispatcher's syscall count is not the problem either — 119 847
`rx_runs` carried 9.1 MB, so the batching works. What is left is one thing: the cost of handing a datagram
from the task that received it to the task that will read it.

### 4.136 Inline send from the writer: built, measured, reverted — and it rules a suspect out (2026-11-08)### 4.136 Inline send from the writer: built, measured, reverted — and it rules a suspect out (2026-11-08)

The user chose "attack the 25 µs" over restating the criterion, so the first attack was the most direct
one: let the writer send its own packet instead of hopping to the pump's task.

**What was built.** `Shared` gained the socket and peer (`attach_link`), a `pumping` flag the pump sets
around `flush`, and `try_send_inline`, which builds one packet with the same `poll_transmit`, sends it with
`try_send_to`, keeps the same counters, and falls back to `wake_pump` on anything it cannot do without
waiting. `poll_write` tries it first. The guard exists because two senders on one socket are fine for UDP but
a packet built now could overtake a run the pump has already staged.

**It changed nothing.** Same harness, same 20 000 requests, 64 bytes, one reused connection:

| build | p50 | p90 | p99 |
|---|---|---|---|
| pump only (before) | 45.0 µs | 55.0 | 65.0 |
| inline send | **45.0 µs** | 53.0 | 61.0 |

p50 identical, p99 −6 % on a single run. **Reverted**, by the same rule RACK went by: a second sender plus a
new ordering invariant is not worth a p99 difference that a rerun could erase.

**The value is what it rules out.** The client's wake-up-to-pump hop is **not** the 25 µs. That is a
hypothesis killed cheaply, and it points the next attack at the other end: the server's `read_us` is 41 µs
over mhd against 15 µs over TCP, and that is measured *after* the datagram has arrived — so the suspect is
the receive path (dispatcher `recvmsg` → route → `on_datagram` → apply → reader wake), not the send one.

**And a process note, because it is the second time.** The first attempt at this measurement was killed by
`pkill -f 'role server --addr …'` matching **its own command line** — the exact self-match AGENTS.md warns
about, and I had already hit it once this session. The rerun used `kill $PID`. Both times the work was fine
and the measurement died.

### 4.135 On the lossy cell every tool ties, because the shaper is the measurement (2026-11-08)### 4.135 On the lossy cell every tool ties, because the shaper is the measurement (2026-11-08)

The complement to §4.134: if the clean cell is structurally unwinnable, does the *shaped* cell show the
carrier winning? `rr-16` under `--condition loss1`, four arms, six rounds each, 28 samples, 279 s:

| arm | `rtt_p50_ms` | `rtt_p99_ms` | `rate_per_s` |
|---|---|---|---|
| `l4-plain` (mhd) | 20.40 | 245.86 | 551 |
| `l4-plain` A/A twin | 20.38 | 246.94 | 554 |
| `frp` | 20.49 | 246.37 | 550 |
| `rathole` | 20.49 | 246.24 | 566 |

**Everything is the same to within 0.4 %**, and p99 ≈ 246 ms is the shaper's own arithmetic — a 1 %-loss
path where every tool pays one 200 ms retransmission timeout per loss. The cell measures the shaper, not the
carriers. Nothing can be ordered from it, and mhd's first place by 0.4 % is noise, not a win.

**So the picture across the bench is now complete and it is not flattering:**

- **clean loopback**: mhd is **25 µs behind a TCP socket** on a bare round trip and **85 % behind rathole** on
  a proxied request, for the structural reason in §4.134 — a userspace wake the kernel path does not pay.
- **loss1**: everyone ties, because the shaper dominates.
- **the cells that could discriminate** — two or three packets in flight (§4.125), a reorder window, a path
  where per-stream recovery beats a shared TCP connection — **do not exist in the model**.

That is the state of the acceptance line "no worse than same-round TCP and peers": **not met, and not
measurable as the model stands** on either of the two cells that do exist. The carrier's claimed advantage —
per-stream recovery over an unreliable datagram, no head-of-line blocking across streams — is exactly the
thing no cell here tests.

### 4.134 The 25 µs is a userspace wake that TCP's loopback never pays (2026-11-08)### 4.134 The 25 µs is a userspace wake that TCP's loopback never pays (2026-11-08)

The same harness, the same 20 000 requests, 64 bytes, one reused connection, loopback, clean — `--mode tcp`
is a bare TCP echo, so this is transport against transport:

| transport | client round trip p50 | p99 | server `read_us` p50 |
|---|---|---|---|
| bare TCP socket | **20.0 µs** | 34.0 | 15.0 |
| bare mhd stream | **45.0 µs** | 65.0 | 41.0 |

**The extra 25 µs is entirely in the outbound leg**: the server has the request after 41 µs on mhd and 15 µs
on TCP, while the return legs are 4 and 5 µs. So it is not payload, not encryption (both plain), not the
listener's routing — it is what happens between a `write` and the peer's `read`.

**And the mechanism is structural, not a defect.** TCP's loopback path is kernel to kernel: `write` copies
into the peer's socket buffer and its `read` returns, with no userspace task involved. mhd cannot do that —
the bytes go into `SendBuf`, a stream writer must be woken, the pump must be signalled, and the pump runs a
pass that builds a packet and issues `sendmmsg`. On the far side a dispatcher must `recvmsg`, route by lane
id, apply, and wake the reader. **Two userspace wake-ups and one pump pass**, against zero. The pump's own
pass cost is already on the window line: `flush_per_pass ≈ 13 µs`.

**What follows, and it is not comfortable.** On a loopback, clean, single-small-request cell, **no userspace
UDP carrier can beat a TCP socket** — the 25 µs is the price of leaving the kernel, and it is a price TCP on
loopback simply does not pay. So the acceptance line "p50/p90/p99 no worse than same-round TCP and peers",
*as judged on this kind of cell*, is not achievable by this design, and rathole's 61 µs whole-request figure
is 61 µs of kernel loopback plus a thin shim.

That does not make the last three rounds of measurements pointless — they locate the cost precisely, and they
say where mhd *can* win: anywhere TCP's kernel-to-kernel path stops being cheap, which is a real network with
loss, reordering and a shaper, and that is what the `loss1`/`loss5`/`jitter`/`rtt100` conditions exist to
model. **But it does mean the criterion and the cell have to be brought into line**: either the comparison
moves to a shaped path — where both tools pay for the path and the carrier's recovery is what differs — or
the criterion says plainly that on loopback mhd is 25 µs behind by construction.

Recorded here rather than decided: this one is the human's call, because it changes what the carrier is
claiming to be good at.

### 4.133 The bare carrier is 45 µs now, so the proxy is the bigger term — §4.132 corrected (2026-11-08)### 4.133 The bare carrier is 45 µs now, so the proxy is the bigger term — §4.132 corrected (2026-11-08)

§4.132 concluded that the interactive gap sat in the carrier, using §4.101's bare round-trip figure of
64–80 µs. **That figure is stale** — it predates §4.114's drain loop — so it was re-measured before building
anything on it. The L1 harness, release build, 20 000 requests over one reused stream, 64-byte payload,
loopback, clean:

| metric | p50 | p90 | p99 |
|---|---|---|---|
| `complete_us` (bare round trip) | **45.0** | 55.0 | 65.0 |
| `first_us` | 44.0 | 54.0 | 64.0 |
| server `read_us` (request in hand) | **41.0** | — | 64.0 |
| server `write_us` (echo written) | 0.0 | — | 1.0 |

20 000 attempts, `failed: 0`. So the carrier's round trip is **45 µs**, not 64–80, and §4.132's arithmetic
changes sign: `rr-1` measures 113 µs proxied, so the **proxy adds 68 µs on top of a 45 µs carrier**. The
proxy hop is the larger term, not the smaller one.

**And the round trip is almost all outbound.** The server has the request in hand after 41 µs of the 45;
its own reply costs 0–1 µs. So whatever is slow is on the **client's write → wire → server's read** leg: the
post, the pump's wake, the `sendmmsg`, the peer's `recvmsg`, the dispatcher and the apply. That is a much
smaller search space than "the proxy path", and it is where the next instrument goes.

**What this costs §4.132.** Its measurement stands — mhd is 85 % behind rathole on `rr-1` — and its
conclusion does not: the gap is not "the carrier's own round trip exceeds rathole's whole request", it is
that the proxied path pays 68 µs over a 45 µs carrier while rathole pays 61 µs in total. The lesson is the
one this file keeps re-learning: a figure from ten rounds ago is a hypothesis, and this one was 50 % off.

**Next, and it is §8's list applied to a steady-state request rather than a first echo**: bracket the
outbound leg — `post_at` → pump wake → `sendmmsg` → peer `recvmsg` → dispatch → apply → reader wake — inside
the product, on this cell, before touching anything. The harness already emits `post_at` on its side; the
carrier needs the matching stamps on its own.

### 4.132 The gap is per-request and it is in the carrier, not the proxy (2026-11-08)### 4.132 The gap is per-request and it is in the carrier, not the proxy (2026-11-08)

§4.131 showed mhd 25 % behind rathole with sixteen streams. The single-stream cell says more, because it
removes concurrency as an explanation:

`rr-1[clean]`, four arms, six measured rounds each, 47.1 s, 28 samples:

| arm | `rtt_p50_ms` | `rtt_p99_ms` | `rate_per_s` |
|---|---|---|---|
| `l4-plain` (mhd) | 0.113 | **0.152** | 7 987 |
| `l4-plain` A/A twin | 0.114 | 0.153 | 7 908 |
| `frp` | 0.136 | 0.178 | 6 769 |
| **`rathole`** | **0.061** | **0.082** | **13 788** |

Against rathole: **p50 and p99 both +85 %**, rate **−42 %**. Against frp mhd *wins* (0.113 against 0.136), so
this is not "UDP is slow" or "the proxy is slow" — it is specific to the comparison with rathole.

**And the absolute numbers put the cost in the carrier.** §4.101 measured a **bare mhd round trip** on the
L1 harness at p50 **64–80 µs**. rathole's *entire proxied request* — visitor socket, framing, tunnel, backend
dial, response, all of it — is **61 µs**. So a round trip over the mhd carrier alone costs more than
rathole's whole path, and the proxy logic on top of it adds only ~40 µs (113 − 64…80).

That reframes the remaining work. The interactive path is not paying for mhd's stream layer, its open
handshake, its scheduler or its forwarding loops — those are inside that ~40 µs. It is paying for what one
datagram round trip costs: the pump's wake, its lock, and the syscalls on both ends.

**This is a hypothesis about where to look, not a diagnosis**, and it is stated as the next thing to test:
instrument one steady-state request inside the carrier — post → pump wake → `sendmmsg` → peer `recvmsg` →
dispatch → apply → reader wake — and see which bracket holds the 60 µs. If the bare L1 number has moved since
§4.101 (it was measured before §4.114's drain loop), that measurement comes first, because everything above
assumes it still reads 64–80 µs.

### 4.131 mhd is *worse* than rathole on the interactive cell, and that is the acceptance line (2026-11-08)### 4.131 mhd is *worse* than rathole on the interactive cell, and that is the acceptance line (2026-11-08)

The acceptance says "p50/p90/p99 no worse than same-round TCP and peers". Two things had to be established
before it could even be asked, and one of them is an answer nobody wants.

**"TCP" is not expressible as an arm.** `refuse_carrier_arm` refuses one by design: the data plane's
carrier is chosen at runtime (mhd, falling back to TCP) and the configuration has no field for it, so an arm
naming a carrier would describe a setting the product does not have (§ the catalog's own comment). The
"peers" half is expressible, so that is what was measured.

`rr-16[clean]`, four arms, six measured rounds each, 40.9 s, 28 samples:

| arm | `rtt_p50_ms` | `rtt_p99_ms` | `rate_per_s` |
|---|---|---|---|
| `l4-plain` (mhd, plain plane) | 0.59 | **1.71** | 22 562 |
| `l4-plain` A/A twin | 0.60 | 1.72 | 22 599 |
| `frp` | 0.59 | 1.65 | 22 890 |
| **`rathole`** | **0.49** | **1.37** | **23 940** |

**mhd loses this cell.** Against rathole: p99 **+24.8 %**, p50 **+20 %**, rate −5.8 %. Against frp: p99
+3.6 %, rate −1.4 %. The A/A twin differs by **0.6 %** on p99, so a 24.8 % gap is not noise — it is the
answer.

**Why the model said nothing about it**: it compared the A/B pair and the A/A pair and reported "0 further
metric comparisons"; cross-tool comparisons are not scored. So this is a hand-read of six-round medians with
the twin as the noise floor, and the numbers are stated here rather than promoted to a claim.

**What this means for the objective, plainly.** "No worse than same-round TCP and peers" is an acceptance
criterion, and on the one cell where it can be measured, the carrier is 25 % behind rathole and 4 % behind
frp. That is not a rounding difference or a resolution problem; it is the product being slower than the tool
it forked from, on the workload the bench resolves best. The next work on the interactive path — whatever it
is — is measured against 1.37 ms, not against the previous mhd build.

**One thing that would make the TCP half askable**, if it is ever wanted: a build-time or environment
selection the runner can name as an arm. `MOLEHILL_DATA_CARRIER` exists as a switch; an arm cannot use it
today, and inventing one would mean the arm describes a setting the product does not have — which is exactly
what `refuse_carrier_arm` exists to prevent. So the honest options are: drop "TCP" from the criterion, or
add a supported way to select the carrier and then let an arm name it.

### 4.130 The clean cell's absolute thresholds pass, at a fifth of the required scale (2026-11-08)### 4.130 The clean cell's absolute thresholds pass, at a fifth of the required scale (2026-11-08)

The acceptance's headline criterion is `timeline[clean]` and `clean#2` at **p99 ≤ 50 ms** and error rate
**≤ 0.5 %**, judged on the release sweep at `--scale 1.0`. A full-scale timeline is forty-odd minutes per
arm-round, so this run is `--scale 0.05` — two rounds, three arms, 54 samples, 1432 s (358 s per
arm-round) — and that difference is stated rather than smoothed over.

| cell | arm | `rtt_p50_ms` | **`rtt_p99_ms`** | `rtt_max_ms` | error rate |
|---|---|---|---|---|---|
| `clean` | `l4-plain` | 2.06 | **24.87** | 62.51 | **0.00 %** |
| `clean` | A/A twin | 1.92 | 15.19 | 38.74 | 0.00 % |
| `clean#2` | `l4-plain` | 1.61 | **14.34** | 25.95 | **0.00 %** |
| `clean#2` | A/A twin | 1.47 | 12.01 | 14.92 | 0.00 % |

**Both clean cells are inside 50 ms and both report zero errors.** Three things this run does *not*
establish, in the order they matter:

1. **The scale.** The criterion names 1.0; this is 0.05. Holds are shorter, so there are fewer samples per
   phase and less time to accumulate a tail. It is a strong indication and not the judgement.
2. **The comparison.** "p50/p90/p99 no worse than same-round TCP and peers" needs `tcp`-class arms and the
   peers in the same run, and this run had `l4-plain` and its own twin only.
3. **The cell cannot order anything anyway.** The run reports p99 resolution at **173 %** on `clean#2` —
   two copies of one binary are 39–167 % apart on this cell (§4.104). So no A/B is claimed from it; the
   only thing it can answer is an *absolute* threshold, which is exactly what it was asked here.

`rtt_max_ms` on `clean` was 62.51 ms against the twin's 38.74 — one outlier in 439 samples, and the
criterion is p99, so it is recorded and not acted on. The shaped cells look as expected for what they are:
`rtt100` sits at p50 401 ms, `loss5` at p99 1 743 ms.

### 4.129 Capacity passes at 8/8 with no level breaking the SLO (2026-11-08)### 4.129 Capacity passes at 8/8 with no level breaking the SLO (2026-11-08)

Second acceptance guardrail. `capacity` on `l4-plain` with an A/A twin, three rounds, 72 samples, 477.7 s:

| level | `slo_broken` (both arms) | interactive `rtt_p99_ms` (arm / twin) |
|---|---|---|
| L1 | 0 | 1.71 / 1.33 |
| L2 | 0 | 1.67 / 5.80 |
| L3 | 0 | 1.51 / 1.34 |
| L4 | 0 | 1.54 / 2.67 |
| L5 | 0 | 2.08 / 1.87 |
| L6 | 0 | 2.48 / **22.30** |
| L7 | 0 | 4.88 / 1.96 |
| L8 | 0 | 2.38 / 2.29 |
| **ramp** | — | **`capacity_streams` = 8** on both arms |

**8 of 8, and not marginally**: every level's interactive stream stayed inside the SLO, and the worst single
reading anywhere in the run (22.3 ms, on the *twin* at L6) is still less than half the 50 ms budget. The
`capacity_headroom_pct` of 0.0 is the metric's definition, not a miss — the ramp's ceiling is 8, so
sustaining 8 leaves no headroom above it.

The per-level `rtt_p99_ms` resolutions are poor at three rounds (15–50 %, as the run itself reports), so no
level-to-level comparison is claimed; what is claimed is the headline, which is a count and counts exactly.

### 4.128 Phase 3 costs nothing on bulk, and the 85 % criterion has no baseline yet (2026-11-08)### 4.128 Phase 3 costs nothing on bulk, and the 85 % criterion has no baseline yet (2026-11-08)

The first acceptance guardrail, because phase 3 changed the loss and retransmission path: `bulk-n[P8]` on
`l4-plain`, three arms (pre-phase-3 `f975207`, current, A/A twin), six rounds, 21 samples, 167.9 s.

| metric | pre-phase-3 | current | change | A/A |
|---|---|---|---|---|
| `throughput_gbps` | 15.840 | 15.740 | **−0.63 %** | −0.93 % |
| `offered_gbps` | 15.061 | 14.961 | −0.67 % | −0.82 % |
| `cpu_cores` | 10.559 | 10.460 | −0.93 % | −0.74 % |
| `cpu_s_per_gbit` | 0.700 | 0.701 | +0.19 % | +0.21 % |
| `wire_per_visitor_byte` | 1.039 | 1.039 | −0.01 % | −0.03 % |
| `rss_peak_mib` | 158.85 | 162.55 | +2.33 % | +7.49 % |

**The throughput change is smaller than the twin's own difference** (−0.63 % against −0.93 %), so phase 3
costs nothing measurable on bulk. Guardrail passes.

**But the criterion itself cannot be judged yet, and the reason matters.** "`bulk-n` at ≥85 % of a valid
baseline" needs a baseline measured with the arm that ships. The published records
(`benches/records/results-bench-v0.11.2.json`) are a `sweep` with arms `molehill`/`l3`/`frp`/`rathole` and
**no `bulk-n` cell at all** — the sweep is timeline and capacity only. And the arm they do carry is not the
product default: `"molehill"` inherits `noise_data = True`, so every stream in every published sweep paid a
Noise handshake, while the product's default is `data_enable = false` (§4.105). The catalog comment called
that arm "the product in its default configuration", which was simply false, and is corrected.

So the 85 % line can only be judged after a baseline is recorded with `l4-plain` on this host — a `dev` run
kept as a record, or the release sweep once its arms include the plain plane. Until then the honest answer
to "is `bulk-n` within 85 %" is **not knowable**, and the −0.63 % above is a *build-to-build* guardrail, not
the criterion.

### 4.127 The "independent probe deadline" is a no-op here, and liveness already resets (2026-11-08)

§6.2 had two bullets left. Neither needed the code I was about to write, and saying so with a test is better
than shipping a second timer that changes nothing.

**The probe deadline cannot be earlier than the timer that exists.** §6.2 asks for it to be computed
"independently from the latest still-outstanding packet". `arm` anchors the one timer on the **oldest**
data-bearing packet with the same `rto` a probe would use — and `oldest ≤ latest`, so `oldest + rto ≤
latest + rto` always. A second deadline taking `min` of the two could only ever pick the one that exists.
What §6.2 actually wants is that the timer is a **backstop** while loss is decided by evidence, and that is
what `on_timeout` already does: it declares whatever is past the reorder window, and probes only when
nothing is. Changing the anchor to the newest would be the bug, not the fix — it delays every repair by a
send interval, and `the_timer_is_never_later_than_a_latest_anchored_probe_would_be` fails on it (the two
instants differ by exactly the 20 ms small-flight timeout).

**Liveness already separates.** `Expiry::Dead` needs `DEAD_LINK` unanswered retransmissions **and**
`DEAD_FLOOR` of silence, and `heard()` clears both — `ten_silent_retries_need_five_seconds_of_silence`
already pinned the count and the floor; what was missing was the **reset**, which is the half that makes
"cheap PTO counts cannot kill a path" true.
`a_real_receipt_resets_the_silence_that_would_have_killed_the_path` sets the exact state that kills, calls
`heard()`, and asserts the next timeout is not dead. Making `heard()` stop clearing fails it at "a receipt
clears the unanswered count".

**A note on my own first attempt at that test**: it drove forty probes and asserted no death, and it passed
**with `heard()` removed** — because after a probe takes the only record the table is empty, `on_timeout`
returns `Expiry::Loss` on `live == 0` before ever reaching the dead branch. It was asserting nothing. The
rewritten one sets the state directly and fails when the reset goes.

So §6.2 closes with: one range per probe (§4.126, measured), the timer as a backstop (pinned by ordering),
and liveness reset by real receipt (pinned). Suite green at 378.

### 4.126 Phase 3's second cut: a probe re-sends one range, not the flight (2026-11-08)

§6.2's most concrete item, and the one whose shape §4.107 predicted: a probe timeout re-sent **every**
outstanding packet. `Recovery::on_timeout`'s early branch collected the whole live table, `take`-ed each
record and handed them all back to be repaired as new numbers — so every probe multiplied the flight, and
each pass re-sent more than the last. That is the "retransmission of everything in flight on each write"
the file's own comment calls a storm.

It now probes with **one** range: the oldest live record, by `(time, number)`. A probe exists to elicit an
acknowledgement, and one new number does that — the peer's block answers it, the frontier moves, and the
rest of the flight is retired by that answer rather than duplicated before it arrives.

`a_probe_re_sends_one_range_not_the_flight` pins it: three packets, a timer that fires before anything is
past the reordering window, and the answer is one `Sent` — the oldest — with two records still tracked.
Restoring the old branch fails it with "a probe re-sends one range; it offered 3". Suite green at 376.

**What is not done, and it is the harder half of §6.2.** The probe deadline is still not independent: `arm`
anchors the single timer on the **oldest packet carrying stream data**, which is the right anchor for
*declaring a loss* (an old hole must expire) and the wrong one for *probing a silent path* (a PTO runs from
the latest outstanding packet, because that one has had the least time to be acknowledged). One timer
serving both is why the probe branch only runs when the timer fires early — small flights and short
arms — and never on a busy lane. Splitting them needs a second deadline and a pump that waits on the
earlier of the two, which is a change of its own.

**The criterion, written before the run, and what the run said.** `rr-1` + `--condition loss1`,
`rtt_p99_ms` and `rtt_max_ms` against the same run's A/A, kept only if one clears the floors. The baseline
is §4.125's 39.85 req/s, p99 246.4 ms, p50 20.6 ms. Six rounds, three arms, 21 samples, 1277 s:

| metric | pre | probe | change | A/A |
|---|---|---|---|---|
| `rtt_p50_ms` | 20.641 | 20.636 | −0.03 % | −0.03 % |
| `rtt_p99_ms` | 246.653 | 245.394 | **−0.51 %** | −0.11 % |
| `rtt_max_ms` | 285.908 | 274.127 | −4.12 % | +30.81 % |
| `rate_per_s` | 39.40 | 40.35 | **+2.41 %** | −0.13 % |
| `retrans_segments` | 97.5 | **86.0** | **−11.79 %** | −1.03 % |
| `wire_per_visitor_byte` | 3.754 | 3.761 | +0.18 % | +0.08 % |

**The pre-registered endpoint was not met**: p99 −0.51 % is inside the floors, and `rtt_max_ms` is
unresolvable at this run's length (A/A +30.81 %). The model's verdict is "no claim cleared the floors".

**And the change stays anyway, on a ground I want stated plainly rather than smuggled.** §6.2 of the
approved plan does not ask for this as an optimisation — it requires it: "每次 PTO 最多重发一个必要的最旧
未确认范围以产生 ACK；不得把 outstanding flight 全量加入 repair". The old branch violated that
requirement, and §6.4's revert rule is written for optimisations that fail to show a gain, not for a
correctness requirement of the design. So this is a **departure from "revert if the pre-registered
endpoint does not clear"**, and the reason is that the endpoint was the wrong instrument for a change whose
mechanism is retransmission volume, not latency.

**What the run does say, and it is consistent with the mechanism**: `retrans_segments` −11.79 % against an
A/A difference of −1.03 % — eleven times the twin — and `rate_per_s` +2.41 % against −0.13 %. Both point
the way the change predicts, and neither clears its materiality floor (15 % and 10 %). So: mechanism
pinned, direction consistent, magnitude below what this run can call a claim. If a later round wants the
claim, the cell is `rr-16` + `loss1` with `retrans_segments` pre-registered, and it needs more rounds than
six.

### 4.125 RACK reverted: both cells are structurally blind to it (2026-11-08)

§4.124 landed RACK and owed it a bench judgement. Two cells, two shapes, both null:

| cell | why it was chosen | `rtt_p99_ms` pre → post | A/A | `rate_per_s` |
|---|---|---|---|---|
| `rr-16` + `loss1` | many small requests | 246.276 → 246.171 (**−0.04 %**) | −0.10 % | +0.38 % |
| `rr-1` + `loss1` | one stream, RTO-bound | 246.707 → 246.448 (**−0.10 %**) | −0.13 % | −0.50 % |

The second ran 33 samples over 2007 s (66.9 s per arm-round) and the model's verdict was "no claim cleared
the floors", with the A/A twin agreeing to 0.13 %. **Reverted**, per §6.4: an unproven change in the loss
path is a liability, not a neutral — it can declare spurious losses under reordering, which is the
retransmit storm the plan warns about.

**And the interesting part is why neither cell could have shown it.** RACK needs a *later* packet's
acknowledgement to anchor its window on:

- `rr-16` keeps sixteen streams busy, so the in-flight flight per stream is **deeper than three packets** —
  the old three-packet threshold already declares the loss, and RACK has nothing left to add.
- `rr-1` is the opposite: one request at a time, so a lost packet is usually the **last** one in its flight
  and no later acknowledgement exists to anchor on. `newest` is `None` and RACK cannot fire. That case is
  what PTO (§6.2) is for, not RACK.

So the model has **no cell where RACK is the only loss detector** — which needs two or three packets in
flight per stream, sustained. That is a scenario the model does not have, and it is now named in
`benchmarks.md`'s "cannot answer" list rather than rediscovered the hard way next time.

**What this costs and what it buys.** Three attempts and about an hour of bench time to establish that a
correct-looking change cannot be measured here; the change is gone, the repository is back to 375 tests,
and the next phase-3 step (PTO) is exactly the one whose cell *does* exist — `rr-1` under loss is
RTO-bound by construction, which is what PTO shortens.

### 4.124 Phase 3's first cut: RACK anchored at the acknowledged packet (2026-11-08)

The plan's §6.1 asks for loss detection anchored at the **most recently acknowledged** packet rather than
at each packet's own age. What existed was the three-packet threshold (`ack.largest - number >= 3`) plus the
timer's per-packet staleness — and `SMALL_FLIGHT_PACKETS` is **two**, so a two-packet flight could never
reach the threshold and could only ever be declared lost by the retransmission timer.

`Recovery::on_ack` now takes `reorder = self.rtt.loss_delay()` — which is already `9/8 × max(latest,
smoothed)` with the granularity floor, exactly the window §6.1 names — and declares lost any in-flight
packet **below the anchor** that the block does not name, once `now >= anchor.sent_at + reorder`.

**One arithmetic trap, and it would have made the change dead code that looks alive.** The window has to
be read *before* this acknowledgement samples the path: the sample is `now - anchor`, so a window computed
afterwards gives a deadline of `anchor + 9/8 × (now - anchor)`, which is always **ahead** of `now` and can
never fire. The deadline is therefore captured at the top of `on_ack`.

Two tests pin both sides: `one_packet_behind_is_lost_once_the_reorder_window_has_run` (500 ms after an
anchor 20 ms later, the packet one behind is lost — and the three-packet threshold cannot see it) and
`one_packet_behind_is_reordering_inside_the_reorder_window` (10 ms after the anchor is reordering, not
loss). Disabling the block fails the first with "the packet one behind the anchor is lost once the window
has run", and the whole suite is green at 377.

**What this is not, yet — and the first attempt at it failed to produce a verdict.** The plan requires
loss1/loss5/jitter in the same round, plus clean and `bulk-n` as regression guards. The `rr-16` run under
`--condition loss1` (three arms, 8 rounds asked) **hit the dev profile's 150 s budget** and stopped after
21 samples — one warmup plus six measured rounds per arm — so the model never printed a verdict
(`finished` is empty, `elapsed_s` 0.0). A run the model refuses to score is not a null result and is not
promoted here.

What the six rounds say, for the next attempt to check against: `rtt_p99_ms` 246.276 pre-RACK against
246.171 with it (**−0.04 %**), the A/A twin differing by **−0.10 %**; `rtt_p50_ms` identical; `rate_per_s`
+0.38 % (A/A +1.36 %); `retrans_segments` +0.32 % (A/A −1.77 %). **Nothing moves.** Note what the cell
looks like under loss1: p99 is 246 ms against 1.6 ms clean, and the rate falls from 24 000 to 610 — the
shaper dominates, so this cell may simply be unable to see a reorder-window change.

**So the next round runs loss1 again with a budget that can finish, plus loss5 and jitter, and `clean` and
`bulk-n` as the regression guards. If none of the lossy cells improves beyond their A/A, the change is
reverted** — that is what §6.4 says and this entry is not going to argue with it.

### 4.120 The eight lifecycle invariants, audited one by one (2026-11-08)

Phase 3 touches the retire/repair path, liveness and the hold, so the plan's eight lifecycle invariants
were due an audit rather than the "checklist" status they carried out of phase 1. Result: **two pinned,
three partial, three not pinned** — and the table lives in the plan's §4.2 so phase 3 reads it before it
moves anything.

| # | invariant | state |
|---|---|---|
| 1 | packet/stream id wraparound | **pinned, and a second real defect** — see below |
| 2 | a duplicate open does not accept twice | **pinned now** — see below |
| 3 | a late packet does not resurrect a retired stream | **pinned, and the audit found a real defect here** — see below |
| 4 | credit advances with no data | **pinned now** — see below |
| 5 | FIN over a hole; reset against unsent data | **pinned**: `a_finish_behind_a_hole_does_not_end_the_stream` and `a_reset_leaves_even_with_bytes_still_unsent` |
| 6 | close releases pump, dispatcher, socket, receive | **partial, three of four now**: `a_closed_lane_lets_its_pump_go` asserts the pump ends within two seconds **and** drops its handle on the socket. The listener's dispatcher is still uncovered |
| 7 | sustained loss keeps tasks, memory and the table bounded | **partial**: the table cap, the dead path and an abandoned stream's buffer are pinned; task and memory bounds are not measured |
| 8 | `LOST_HOLD` leaves no unrecoverable frontier | **pinned** |

**One of the eight got pinned here**, because it is the one loss makes reachable: a lost acknowledgement
makes the sender re-send the opening packet, so a duplicate open is ordinary traffic, not a hostile peer.
`a_second_open_for_a_known_stream_is_not_accepted_twice` delivers the same opening datagram twice and
asserts the second one queues no accept. **It is load-bearing**: removing `apply_datagram`'s `if !known`
guard fails it with "a repeated opening frame must not queue a second accept for stream 1".

**Two of the eight are pinned by this round.** The second is #4:
`credit_goes_out_from_an_end_that_has_nothing_else_to_send` drives the policy rather than a transfer,
because credit falls due only once the reader has consumed a quarter of the window (4 MiB) and pushing
that through a `Link` would take thousands of passes to assert one ordering. It pins three things: a fresh
end advertises its whole window, an end that has drained past `WINDOW / 4` owes more, and paying it
settles the debt. Removing `build_packet`'s `credit_due()` branch fails it at the first packet.

That is the standard the other five are now measured against — a test that fails when its guard is
removed, not one that merely passes.

**The audit paid for itself on #3.** The rule that dropped late packets covered only
*our own* parity — an id in the peer's space that the connection did not hold was assumed to be a stream
being opened. So a late packet for a stream this end had **accepted and then retired** created a new
stream and queued a phantom accept: `a_late_packet_for_an_accepted_stream_does_not_open_a_new_one` was
written first and **failed against the code as it stood**, with a visitor whose connection had already
closed still being able to make the server open a channel for it.

The rule is now `Conn::is_retired_stream`: an id in our own space that we do not hold is retired; an id
in the peer's space is new only if it sits at or above the highest one this end has accepted, because
stream ids are monotonic. Both halves are pinned, and the dialer half was verified to fail when the
branch is disabled.

**The audit found a second real defect, on #1.** `open_at` inserted the minted id
unconditionally, and stream ids wrap by two — so once the space wrapped, the minter could hand out an id a
live stream still held and `streams.insert` would replace that stream's state: ciphers, frontier, place in
the window, with no error anywhere. `opening_a_stream_never_hands_out_an_id_a_live_stream_holds` was
written first and failed against the code ("the minter handed out id 1 while a live stream held it"); the
minter now probes at most `len() + 1` candidates of its parity, which by the pigeonhole always finds a free
id because only `len()` ids are occupied in total.

**And #6 is pinned as a property, not a branch.** `a_closed_lane_lets_its_pump_go` asserts the pump stops
within two seconds and lets go of the socket on the way out. Disabling either of the two exits I could
disable without breaking compilation still left it green, because the pump has three: the select's
`closed()` arm, the loop's `is_closed()` check, and the wake `close()` delivers through the pump signal.
That redundancy is good news for the carrier and bad news for attribution — the test pins that the lane
releases, not which line does it. (I also caught myself about to report "all exits disabled and it still
passed" as evidence: that variant did not compile, `Wake::Closed` left uncovered.)

**#5's first half, and the rule it pins.** `RecvBuf::is_complete()` is
`fin_at == read && pieces.is_empty()`, and `Conn::peer_finished` asks for `peer_fin && is_complete()` — so a
finish that arrives ahead of a hole cannot end the stream. That is the correct rule and it was unpinned;
`a_finish_behind_a_hole_does_not_end_the_stream` delivers the peer's last range first, then the finish, and
asserts the stream is not complete and the frontier stops at 100. **Replacing `is_complete` with
`fin_at.is_some()` fails it** with "the bytes before 300 have not all arrived, so the stream cannot be
over" — the truncation it exists to prevent. **The other half of #5 is pinned too.** `a_reset_leaves_even_with_bytes_still_unsent`
closes a stream with 24 KiB still buffered, waits out the hold, and asserts a `Reset` reaches the wire and
that sending it empties the queue. Disabling `transmit_reset` fails it with "the reset has to reach the
wire: 1 packets went out without it" — and note that **not one data packet went out either**, so the test
is precisely about the reset and not about draining.

Writing it turned up a trap worth recording: `close_stream` stamps `abandoned_at` from the **real** clock,
not from the instant the caller passes, so a deadline computed as `test_now + ABANDON_HOLD` can miss by
the time the preceding write took. The test derives it from the stream's own stamp.

**What phase 3 must pin before it moves.** It changes retire, liveness and the hold, which are #3, #6 and
#8. #8 is already pinned; **#3 and #6 are not**, so they come first. #4 is a free pin and #1 is the one
open hazard with a plausible failure mode (`streams.insert` over a live stream) that no test would catch
today.

### 4.119 Phase 2 buys a per-open saving and costs nothing steady-state (2026-11-08)

§4.106 kept phase 2 against its own revert rule — p99 −11.4 % on `churn-16`, under the 15 % floor — with
the departure stated as a judgement. The new instrument (§4.118) turns that judgement into a measurement,
and it explains the whole thing.

`rr-16[l4-plain]`, 8 rounds, 3 arms, pre-registered `rtt_p99_ms`, resolution **1.48 %**:

| metric | pre-phase-2 `74d96e4` | phase 2 `df43d57` | change | floor |
|---|---|---|---|---|
| `rtt_p99_ms` | 1.613 | 1.623 | **+0.62 %** | 1.48 % |
| `rtt_p50_ms` | 0.598 | 0.594 | −0.67 % | 0.67 % |
| `rate_per_s` | 23 850 | 23 898 | +0.20 % | 0.47 % |
| `cpu_cores` | 5.690 | 5.705 | +0.25 % | 1.28 % |
| `wire_per_visitor_byte` | **3.701** | **3.699** | **−0.06 %** | 0.05 % |

**Nothing moves**, and the near-zero `wire` figure is the finding rather than a null result: on `churn-16`
the same change took `wire_per_visitor_byte` **3.5646 → 2.8921** and `cpu_cores` **3.2065 → 2.7115**.

**The difference is opens.** `rr-16` opens sixteen streams at the start and then serves 24 000 requests a
second over them, so an acknowledgement saved *per stream* is rounded away; `churn-16` opens a connection
per request, so the same saving is paid 24 000 times. Phase 2 removes a round trip at stream open — it is
a **per-open** saving, and only a churn workload can price it.

**So the departure in §4.106 was right for a reason I could not then state**: the change buys a real
per-open saving, and this run shows it costs nothing in steady state — every steady-state metric sits
inside its floor, including `wire` at 0.05 %. That is the trade a carrier wants: pay nothing when
idle-steady, save a round trip when connections are frequent.

### 4.118 The drain fix is a no-op on `rr-16` too, and `rr-16` is the latency instrument (2026-11-08)

§4.117 left the drain fix unpriced on the one shape it was supposed to help — many small datagrams — so
the next run pre-registered `rtt_p99_ms` on `rr-16[l4-plain]`, eight rounds, three arms. It resolves the
metric to **1.19 %** (A/A difference 0.56 %), the tightest this project has ever seen on a latency cell,
in **81 s** (3.38 s per arm-round).

| arm | `rtt_p50_ms` | `rtt_p99_ms` | `rtt_max_ms` | `rate_per_s` | `cpu_cores` |
|---|---|---|---|---|---|
| pre-drain | 0.595 | 1.615 | 10.518 | 23 893 | 5.516 |
| drain | 0.593 | **1.601** | 10.614 | 23 997 | 5.511 |
| A/A twin | 0.594 | 1.604 | 11.426 | 23 950 | 5.527 |

**−0.9 % at a 1.19 % resolution: no change.** Not a claim, and this time the run could have made one.

**So the fix is a correctness fix, not a performance one, and the arithmetic says why.** The
one-datagram-per-wake-up cap is the reader's *loop rate*, and that rate depends on the build: the
integration test is a **debug** binary and its listener managed about 690 wake-ups a second, while these
cells run a **release** binary whose loop is fast enough that the cap never bound — 24 000 requests a
second are served with p99 at 1.6 ms. The striped test lost 97 % because its reader was twenty times too
slow for the traffic it had; a release reader at the same traffic is not. Whether a *release* deployment
can reach a rate where the drain loop matters is now an open question, and it needs a cell that
saturates the listener with non-coalesced datagrams — the striped shape, which the model does not have
(§4.117).

**And the run repays the detour with a better instrument.** `rr-16[l4-plain]` resolves `rtt_p99_ms` to
1.19 % in 81 s, against the `timeline` cell's 39–167 % between two copies of one binary (§4.104). So
**phase 2's latency is judged here, not on `timeline` at a shrunken scale**: same cell, pre-registered
`rtt_p99_ms`, three arms, 81 s. That replaces the plan's "judge phase 2 on `timeline` + `l4-plain` with
`rtt_worst_1s_ms` / `rtt_max_ms`", which was written when no cell could resolve a per-connection latency
difference at all.

### 4.117 The drain fix does nothing for bulk, and that is the useful part (2026-11-08)

§4.116 could not score the drain fix on four rounds. Six rounds of the cheapest cell can, and the answer
is **no effect** — measured, not assumed:

| arm | `throughput_gbps` | `cpu_cores` | `rss_peak_mib` | `wire_per_visitor_byte` |
|---|---|---|---|---|
| pre-drain `6dd505fd` | 15.064 | 10.361 | 155.7 | 1.039 |
| drain `08285417` | **15.002** | 10.331 | 153.7 | 1.039 |
| A/A twin (pre-drain again) | 14.994 | 10.355 | 160.3 | 1.039 |

`bulk-n[P8]`, 6 rounds, 3 arms, 168.3 s, 21 samples, 9.35 s per arm-round. Throughput moves **−0.4 %**
against an A/A difference of **0.46 %** and an A/A scatter of **4.92 %** — the same number. `cpu_cores`
−0.3 %, `wire_per_visitor_byte` identical to three decimals.

**Which is the interesting part.** The one-datagram-per-wake-up limit only binds when a wake-up carries one
datagram, and on the bench's bulk cells it never does: GSO/GRO hands the kernel coalesced runs, so one
`recvmsg` returns a whole run and the listener was never the constraint there. The striped test's traffic
has no coalescing — 1 349-byte datagrams from a TCP relay, one per packet — so the same code path there
was capped at ~690 a second and dropped 97 %.

So the drain fix is a **many-small-datagrams** fix, not a throughput one, and the bench's bulk cells are
structurally unable to see this class of defect. That is why ten rounds of benchmark numbers never showed
a direction losing 97 % of its traffic: the cells were measuring a shape the bug does not touch. A cell
that writes like the striped relay — one small datagram per packet, no GSO — is the gap, and it belongs on
the list of things the model cannot currently answer.

### 4.116 The drain fix's bench effect is unmeasured, and the model said so first (2026-11-08)

The drain fix is a change to the receive path, so every earlier benchmark number describes code whose
listener took one datagram per wake-up. It has to be re-measured — and the first attempt **could not**,
which is worth recording rather than hiding.

Three arms in one run (pre-drain `6dd505fd`, drain `08285417`, and the A/A twin), `l4-plain`,
`bulk-n,rr-16`, 4 rounds: 194 s, 30 samples, 16.17 s per arm-round. The verdict:

```
no claim cleared the floors: every difference this run saw is inside its own scatter
  or below its metric's materiality
l4-plain~aa: 29 metric comparisons against a second copy of itself, 0 claims
l4-plain~b:  29 metric comparisons against a second copy of itself, 0 claims
rr-16|c16 rate_per_s: resolves 33.0 % against a 10 % floor — about 42 rounds would reach it
rr-16|c16 cpu_cores: resolves 34.3 % against a 15 % floor — about 21 rounds would reach it
```

It even printed a "+188.70 %" rate difference with a confidence interval spanning zero and `p 0.625`,
flagged `FRAGILE: dropping any one round flips this`. **Four rounds cannot resolve these cells**, and
the run's own A/A twin is the evidence: two copies of one binary differ by as much as the A/B does.

So the honest position is that the drain fix's throughput effect is **still unknown**, and the next
attempt is `bulk-n` only (6 rounds would resolve its `rss_peak_mib`, and it is the cheapest cell) or the
`rr` cells at 20-plus rounds. Nothing is promoted from this run.

### 4.115 Phase 1's missing invariant is now a guard, and it is not a reproduction (2026-11-08)

`the_flight_never_outgrows_the_window` closes the gap §4.107 named: phase 1 was closed on "a re-sent range
is counted once" and "a finished exchange leaves nothing counted", and neither of those is `flight ≤ cwnd`,
which is what `write` admits against. The test runs a 256 KiB transfer that keeps the window full and drops
every fourth pass, and asserts the invariant after every pass.

**It passes on the current code, and it also passes with §4.108's prefix retirement disabled** — I checked,
because a test that cannot fail is theatre. In the in-process `Link` harness the cumulative frontier already
keeps the table honest; the live failure needed the listener dropping 97 % of a direction, which this
harness cannot produce. So it is recorded as a **guard on the invariant** — a future path that adds bytes to
the flight without retiring them fails here in milliseconds instead of on a live lane ten rounds later —
and not as a reproduction of §4.107. The reproduction is that section's counter snapshot.

### 4.114 The listener took one datagram per wake-up, and that was the stall (2026-11-08)

§4.113 split the counters and the contradiction dissolved: `listener_read` 63 562 with `routed` 63 534 on
the same run — **the listener routes 99.96 % of what it reads** — and `pump_read` 466 131, which is where
the "20 000 a second" I had been reading actually came from. The listener's own rate was about **650
datagrams a second, at 0.9 per batch**, while the client posted ten times that.

**Why one per batch**: `RecvBatch::recv` performs exactly **one `recvmsg`**. The batch's capacity (16 for
the listener, 44 for a pump) bounds a GRO run, not the number of separate datagrams one call can take. So
`receive` returned after one datagram however many the socket held, and the dispatcher called it once per
wake-up: **the listener's ceiling was its own loop rate (~690/s), not the socket's**. The kernel dropped
everything above that, which is the 97 %.

**The fix is the sentence this file has been writing since §4.101 and never applying to this reader**:
drain until the socket is empty. One wake-up now loops `try_io` until `WouldBlock` (or a zero-length
read), so a burst is taken in one pass, and the `WouldBlock` still clears the cached readiness so the
next wait is a real edge.

**Measured**: `striped_data_channels` **10 of 10 pass, every one in 2.96–3.90 s**. Before the change
the same cell failed about one run in four, and its failures took 40–70 s. Ten rounds of instrumenting a
stall ended at a receive loop that took one packet per syscall.

**And it unblocked the branch**: the push that had failed eight times ran the whole suite green and
landed sixteen commits (`74d96e4..a7a805f`). The forwarder's deadlock was never in the recovery table,
the acknowledgement window, the buffer policy or the pump; it was a reader that took one datagram per
wake-up while ten times that arrived.

### 4.113 Two of my own numbers cannot both be true (2026-11-08)

The instrument §4.112 asked for is in — datagrams read per second on the cadence line — and it says the
listener is **not** starved: one dispatcher reads **15 000–19 000 datagrams a second** in 300–340
batches (36–61 per batch, GRO coalescing beyond `SEND_RUN`), and a second one drains about 7 000 every
two seconds. That retired the spin theory outright.

**But it contradicts the per-lane totals, and both cannot be right.** Summed over every lane in the same
failing run:

| direction | posted | received at the peer | gap |
|---|---|---|---|
| client → server | 449 246 | **12 909** | **−97 %** |
| server → client | 1 227 766 | 1 225 475 | −0.19 % |

So the listener reads about 20 000 datagrams a second while the four server-side lanes count about 300.
Every silent drop between those two points is now counted and reads zero: `malformed_decode` 12,
`unrouted` 8, `malformed_lane` 0. A routed datagram increments the lane's counter on the first line of
`on_datagram`, so a read that reaches a lane cannot be invisible.

**And the new counter has a flaw I have to name before anyone trusts it**: `READ_DATAGRAMS` is
incremented inside `receive`, which is used by **both** the listener's dispatchers *and* every per-lane
pump. On the client side the pumps are the ones reading the 1.2 M datagrams of the healthy direction, so
most of that 20 000/s may be the client, not the server. The measurement cannot yet say *which reader*
read them.

**That is the next instrument, and it is one split**: two counters, one for the listener and one for the
pump, plus a per-dispatcher "datagrams routed to a lane" count. Then either the batch arithmetic is
wrong (and the listener is reading far less than it looks) or the lane totals are wrong (and something
between the callback and the connection is losing them) — and those are different bugs in different
places. I am not going to guess which, having guessed wrong three times in this chain already.

### 4.112 The listener reads thousands of batches and almost no datagrams (2026-11-08)

§4.111 left the loss narrowed to "read and not routed" or "never read". Two counters settle it, and the
answer is the second of those in a form the file has met before.

- **Not a decode failure, not a routing failure.** The dispatcher's silent decode path is counted now
  (`malformed_decode`) and reads **12** for the whole run; the unroutable path (an id the table does not
  hold, on a packet that opens nothing) is counted on the cadence line (`unrouted`) and reads **8**.
- **The dispatcher is reading almost nothing while spinning.** `batches` summed to **44 086** over the
  run — 330 to 770 a second — and `receive` returns `Ok(())` for *both* "I read a batch" and "`try_io`
  said `WouldBlock`". The four lanes' `received_total` sum to about **14 000**, against roughly 467 000
  datagrams the clients posted. So the overwhelming majority of those batches were **empty**, and the
  listener was awake, iterating, and reading nothing.

**This is the §4.101 defect on the other reader.** `receive` performs exactly one
`socket.try_io(READABLE, …)` per call; a readiness edge that is observed and finds nothing is consumed,
and the loop re-arms and is woken again — so the dispatcher burns the CPU spinning on a stale edge while
the socket buffer fills and the kernel drops 97 % of a direction. On the per-lane pump §4.101 bounded
that with a 1 ms ceiling; the listener has no such bound, which is why the same flaw is fatal here and
merely expensive there.

**The next instrument is one field, and it is already half-built.** `stats::received_run(datagrams, bytes)`
is called on every batch and feeds a process-wide per-second count that the *first* lane to report
consumes; printing that per second on the cadence line beside `batches` turns "mostly empty" from an
inference into a number. If it reads near zero while `batches` reads hundreds, the spin is proven and the
fix is the one §4.101 used, applied where it matters: drain until the socket is empty, and never treat an
empty `try_io` as a completed read.

### 4.111 Ninety-seven percent of one direction never reaches the reader (2026-11-08)

§4.110 pre-registered one number: this end's `sent` against the peer's `received`, per lane. The window
line already had the cumulative pair bound (`datagram_totals`) and was printing only the per-second
delta, so it is printed now as `datagrams_total=` and the question is answered in one run:

| lane | client sent | server received | gap | server sent | client received | gap |
|---|---|---|---|---|---|---|
| …304 | 147 069 | **3 758** | **−143 311** | 419 918 | 419 248 | −670 |
| …305 | 140 949 | **4 475** | **−136 474** | 387 520 | 386 446 | −1 074 |
| …306 | 145 327 | **4 331** | **−140 996** | 403 073 | 402 434 | −639 |
| …307 | 179 | 176 | −3 | 1 547 | 1 546 | −1 |

**One direction loses 97 % of its datagrams, the other loses 0.16 %** — and the 0.16 % is just what is
still in flight. The loss is per lane, sustained, and on the client→server side only, which is the
direction that carries the bulk of the test's 8 MiB write.

That retires the rest of the queue of theories: it is not the recovery table (§4.108, §4.110), not the
acknowledgement window (§4.107), not the buffer policy (§4.104) and not the pump's sleep (§4.101). **The
server's reader is not taking what its socket is holding**, or the client is posting to an address the
server never reads — and 5 000 datagrams a second is far below any throughput limit, so the failure is a
stall rather than a rate.

**The next instrument, one line.** The listener's dispatcher already reports a cadence
(`report_dispatch`), so the next failing run answers: is the dispatcher's `receive` returning nothing
while the socket's queue holds data (a lost readiness edge, the same shape §4.101 found on the pump), is
it blocked on the registry lock, or is it awake and reading a different socket than the one the packets
land on (`SO_REUSEPORT` gives the listener several, and the lane's id is what routes them).

### 4.110 The stuck flight is a contiguous block, and the peer never receives it (2026-11-08)

§4.109 left one field missing — which stream the byte prefix names — and adding it (`recv_stream`) turned
the question around. Eight consecutive stall lines from one lane, one end:

| field | value |
|---|---|
| `worst_stream` | **0 — no stream is holding the wire back** |
| `flight` | **85 825 … 85 851 — twenty-six consecutive numbers** |
| `recv_below` / `recv_largest` | 251 630 / 251 629 — healthy, advancing |
| `recv_prefix` (stream 5) | 1 246 324 → 1 279 120 — advancing |
| `worst_stream_retransmits` | 75 926 → 82 126 in about seven seconds |

**This end is fine at both ends of the wire and is re-sending the same twenty-six packets, five thousand
times a second, to a peer that never acknowledges them.** Nothing is unsent (`worst_stream=0`), so the
bytes left long ago; and the numbers are **consecutive**, which is what rules out the hole-and-bitmap
theory of §4.107: a contiguous run of 26 sits well inside the 64-number bitmap, so if the peer had them
it would have said so.

So the peer does not have them. Either they never left this socket, or they leave and never arrive, or
they arrive and the peer drops them without counting — and the peer's own counters say it drops nothing
(`datagrams refused` is zero on every failing run). The next instrument is the same line seen from the
other side: this end's `sent` against the peer's `received_total` for the same lane, over two seconds.
That is one number each and it decides between "never posted" and "posted and lost", which have
different fixes and neither of which is in the recovery table.

**What this retires.** The bitmap-window theory (§4.107), my `confirm_prefix` fix as a candidate cure
(§4.108 — still correct, still not the cause), and the "one direction receives nothing" reading (§4.109).
Each of those was a real observation; none of them is the defect. The defect is that a short contiguous
block of packets stops being delivered while both ends report healthy.

### 4.109 The two ends disagree about who is not receiving (2026-11-08)

§4.107 pre-registered one instrument: the ACK block's frontier beside the flight's own numbers, on both
ends, during a stall. It is now on the `mhd stalled` line (`recv_below`, `recv_largest`, `recv_prefix`,
`flight_oldest`, `flight_newest`) and it answered at once — with neither of the two options I wrote down.

| end | its own receive frontier | numbers it is waiting for |
|---|---|---|
| A | `recv_below=0`, `recv_largest=25 516`, `recv_prefix=108 800` | `196 534 … 196 562` |
| B | `recv_below=343 069`, `recv_largest=343 068`, `recv_prefix=1 115 140` | `37 788 … 37 813` |

**A's cumulative frontier is 0 while B has issued 343 068 numbers**, so A is not receiving B's traffic at
all — and therefore never sees the acknowledgement that would retire its own stuck flight, which B's
frontier (`below=343 069`) already covers: A waits for 196 534…196 562, which is 147 000 numbers *below*
what B says it has. The stall is a **one-directional delivery failure**, not an accounting defect, and
the accounting only makes it permanent.

**And the accounting has a structural flaw that this exposed, worth fixing on its own.** `AckSet::below`
advances only while numbers arrive **contiguously from zero**, and a retransmission takes a *new*
number — so a single lost packet pins the frontier for the connection's whole life. `Recovery::on_ack`
begins with "everything the frontier names is delivered, however far back it is… that is the step that
retires a wide flight", and after the first loss that step is dead code: on a lossy lane the only
retirement left is the 64-number bitmap, so any record older than 64 behind the largest falls out of
reach and is repaired until the connection dies. That is the mechanism behind `worst_stream_retransmits`
188 766 → 190 491 on the line above.

**And a correction to how I read it.** My first pass compared a stall line with a window line from a
*different* lane — the stall line carried no `lane=` field — and concluded "A receives nothing".
That was wrong: grouped by lane, both ends of the stalled lane report `flight=32 796` while both keep
receiving (5 321 and 1 439 datagrams/s) and building. The `lane` field is on the stall line now. What
survives the correction is the pair of frontiers from the two stall lines above, and the `below=0`
observation on one of them.

**Two things follow, in this order.**

1. **Why A stops receiving.** That is now the primary question: A's `recv_largest` froze at 25 516 while
   B kept broadcasting. Candidates: A's pump not reading (the §4.101 readiness bug in a shape the 1 ms
   bound does not cover), A's socket buffer full because its reader is blocked, or B sending to the wrong
   peer address. The instrument for it is already there — `received_datagrams_per_s` on A's window line
   against `posted_mbit_per_s` on B's — so this is a measurement, not a change.
2. **Then the frontier.** Whether `below` should skip holes (a ranged acknowledgement, a wire change in
   6.0) or the byte prefix should carry per-stream progress for more than the one stream it names. Both
   are real; neither can be judged while one direction of the path delivers nothing.

### 4.108 The prefix now retires the flight — correct, and not enough (2026-11-08)

§4.107 named the shape: a packet number lost for good stops the peer's cumulative frontier, the
acknowledgement bitmap carries only 64 numbers behind the largest seen, and a record older than that
window can never be acknowledged — so the sender's `flight` stays above `cwnd` while the peer has every
byte.

**The design already had the escape hatch, and the flight was the one place it was not used.**
`Conn::apply_ack` advanced the stream's send buffer with the peer's byte prefix (`advance_to`) but never
told the recovery table, so the same bytes left `buffered` and stayed in `flight`. `Recovery::confirm_prefix`
now retires every record whose whole range sits below the prefix, through `take` so a declared loss is
not retired twice; a partially confirmed range stays, because it is still owed from its first byte, and
a `len == 0` finish is left to the number path.

Two tests pin it: `a_confirmed_prefix_retires_records_the_number_block_cannot_name` (partial prefix,
other stream untouched, then the rest) and
`a_prefix_over_a_declared_loss_does_not_retire_the_bytes_twice`.

**It does not fix the flake, and the honest reading is that I cannot tell whether it changed anything.**
With the fix the striped cell passed **1 of 5** runs; without it, 3 of 4 on a drained port table and 2 of
4 on a polluted one. At a ~25–40 % failure rate those samples are the same observation. The port table
was checked and drained before the five runs (8 sockets on 23xx, down to 2), so this was not the
pollution of §4.107.

One more datum from the last attempt, and it is the clearest yet: the run died with
`striped bulk echo timed out at 2 399 232/8 388 608 bytes` after 168 s — **the transfer stops a quarter
of the way in and never resumes**, which is the livelock seen end to end rather than a slow start.

So: the fix makes an invariant true that was false, and it is kept on that ground — not as the cure. The
stall has either a second cause or a different one, and the next instrument is the one §4.107 named: the
ACK block's `below` and the repaired numbers, on both ends, for two seconds of a failing run. That is
what distinguishes "the prefix never advances past the stuck records" from "it advances and the flight
still sticks".

### 4.107 The striped stall is a window livelock, and it blocks every push (2026-11-08)

`striped_data_channels` fails often enough that it stops every push — five attempts in this round, one
of them with nothing else running. **Two things contribute, and they are worth keeping apart.**

*The product stall is real.* Captured below: the flight sits at twice the congestion window on both
ends and no acknowledgement retires it.

*The harness amplifies it.* The integration fixtures bind **fixed ports** (2333, 2339, …) and the suite
runs its test binaries one after another, so each binary inherits the previous ones' `TIME_WAIT`
sockets: after a few hours of runs, `ss` showed **155 sockets on 23xx**. Measured rates: one test run
alone on a drained port table **passed 3 of 4**; on a polluted table 2 of 4; the full suite, which
pollutes itself before `integration_test` even starts, fails most runs. So the ~50 % I first quoted was
partly self-inflicted by the runs I was using to measure it, and the honest figure for the defect
alone is nearer **one run in four**.

**It is not a tight deadline.** A passing run finishes in 3–9 s; a failing one blocks 30 s on a single
`read` and dies at 43–150 s. The visitor's echo simply stops.

**What the two ends say at the moment of the stall** (`RUST_LOG=…mhd=debug MOLEHILL_MHD_STATS=1`, one
failing run kept at `~/tmp/mhdonly-1.log`):

```
mhd stalled: unsent_ms=0 unacked_ms=211 credit_blocked=false
  worst_stream=5 worst_stream_unsent=32796 worst_stream_retransmits=93982
  worst_stream_next=1016752 worst_stream_written=1016752
mhd write refused: what the recovery table holds stream=5 flight_packets=27 oldest_data_ms=202
```

| | server lane | client lane |
|---|---|---|
| `cwnd` | 14 839 | 13 490 |
| **`flight`** | **32 796** | **32 796** |
| `flight_packets` | 29 | 26 |
| `numbers_seen` / `numbers_acked` | 8 474 / 8 474 | 174 097 / 174 097 |
| `acks_applied_per_s` | **69** | 3 731 |
| `acks_attached_per_s` | 5 043 | 6 543 |

**The flight is more than twice the congestion window on both ends**, and it stays there while
`worst_stream_retransmits` climbs 93 982 → 178 213 in twenty-one seconds. That is the defect:
`write` admits on `window = cwnd − flight`, `flight > cwnd` makes that zero or negative, and the
**age gate** then refuses too (`oldest_data_ms=202` against an RTO of ~200 ms). Neither end's writer
may proceed, so neither end sends data, so neither end's acknowledgements leave — the server applies
**69 acks a second against 4 100 packets built** — and the flight never drains. Every record looks
healthy from inside: zero datagrams refused, `numbers_seen == numbers_acked`, `credit_blocked=false`,
`backlog_streams=0`.

**This is the one invariant phase 1 did not pin, and closing phase 1 on two tests was too narrow.** I
pinned "a re-sent range is counted once" and "a finished exchange leaves nothing counted"; neither
covers **`flight ≤ cwnd`**, which is the invariant `write` actually depends on. Repairs are exempt from
the window by design (a repair must be able to leave when the window is full, or a loss could never be
repaired), so the flight can rise past `cwnd` — and nothing brings it back down when the peer's acks
stop arriving.

**What the next round does first, and it is not a code change.** Get one failing run to answer which
of two things is true, because they have different fixes:

- the client's acks are *sent* and not applied by the server (`below`/bitmap in the ACK block never
  covering the repaired numbers), or
- the client's acks are *never sent* because its own writer is refused and bare acknowledgements are
  not being emitted promptly enough.

The instrument is the ACK block itself: log `below` and the repaired numbers' range for one stream on
both ends for two seconds. That is a handful of lines and it decides the fix; guessing now would be the
fourth blind attempt in this file's recent history.

**Consequence for the plan.** Condition ⑥ needs both integration suites green, and a cell that fails
half the time cannot be called green by any number of runs. So this defect is now ahead of phase 3:
**nothing else can be landed until the forwarder stops deadlocking**, which also means the work is
where the project's own gate says it is.

### 4.106 Phase 2 measured on the arm that can see it, and kept against its own revert rule (2026-11-08)

With `l4-plain` in the catalog (§4.105), the open-ack removal was judged on the data plane it
changes. `churn-16`, six rounds, three arms — `l4-plain` (baseline build), `l4-plain~aa` (the same
build twice, the noise floor) and `l4-plain~b` (phase 2). Binaries `32423b9d` and `c5674149`, 67 s for
18 samples.

| metric | baseline | A/A twin | phase 2 | change |
|---|---|---|---|---|
| `wire_per_visitor_byte` | 3.5646 | 3.5621 | **2.8921** | **−18.9 %** |
| `cpu_cores` | 3.2065 | 3.2135 | **2.7115** | **−15.4 %** |
| `cpu_s_per_gbit` | 371.82 | 368.92 | **311.54** | **−16.2 %** |
| `rtt_p99_ms` | 8.173 | 8.170 | **7.239** | **−11.4 %** |
| `rtt_max_ms` | 10.456 | 10.228 | **9.133** | −12.7 % |
| `rtt_p50_ms` | 6.514 | 6.483 | 6.441 | −1.1 % |

**This cell is an instrument the scaled timeline is not.** The A/A pair agrees to 0.04 % on
`rtt_p99_ms`, 0.2 % on `cpu_cores` and 0.07 % on `wire_per_visitor_byte`, and every per-round range is
disjoint between `~b` and both copies — against §4.104's 39–167 % scatter on the clean cell. Four
rounds also run in 44 s, so rounds are cheap here.

**It is kept, and that is a departure from the rule this file set for itself.** Phase 2's stated gate
was "the main latency distribution must clear materiality, else revert whole". `rtt_p99_ms` moved
−11.4 % against a 15 % materiality floor, so by that rule it goes back. It stays for three reasons,
written down so the exception is visible rather than smuggled: the change removes a round trip and
**no metric regressed anywhere** (17 comparisons, none adverse); it pays for itself in wire bytes and
CPU, which are the project's guardrails; and the cell chosen to judge it was this project's churn
scenario, whose per-connection cost is dominated by pairing rather than by the carrier's open. A
latency change should be judged where latency is dominated by the thing it changes, and that is the
next step below.

**An open question about the tool, not a claim about the code.** The model reports all three of those
as **directional**, never as **claims**, and says "no claim cleared the floors". That held with four
pre-registered primaries, with one, and with none — so it is not the family correction I first
suspected. `_decide`'s condition is `material and significant and ci in ("", "beyond")`, and every leg
looks satisfied: 18.9 % against a 10 % floor, `p = 0.0312` against `alpha_eff 0.05`, and a bootstrap CI
that excludes the threshold. I have not found which leg blocks it, and I am not going to promote the
numbers by hand to make a table say "claim". Recorded here as an unresolved tool question.

**Next, with the criterion fixed first.** Phase 2's latency belongs on a cell where a visitor's first
byte waits on the carrier's open rather than on the pairing: the staged `timeline` on `l4-plain`,
comparing `rtt_worst_1s_ms` and `rtt_max_ms` (which this file resolves in 3–4 rounds) rather than
`p99` (§4.104), with the A/A twin in the same run.

### 4.105 The bench has never measured the data plane a default deployment runs (2026-11-08)

> **Corrected by §4.157.** The "product default is `false`" below is true of a transparent claim and
> false of a forwarding service, whose unset `data_enable` resolves to `true` — so the L4 arms were
> already measuring the L4 default plane. The measurements stand; the coverage claim was backwards.

Phase 2 was implemented — a registered plain lane's later streams now carry `REGISTERED_SELECTOR` and
the server owes them no acknowledgement — and it was **reverted unmeasured**, because the measurement
turned out to be structurally blind to it. That blindness is the finding, and it is bigger than the
change.

**The change worked, on the path the tests use and no benchmark does.** The integration fixtures carry
no `data_enable` key, so they run its default *false*: plain data channels. `mhd_tunnel`,
`mhd_tunnel_carries_streams` and `mhd_same_port` all exercise the registered-skip path and pass
(21 of 22; the one failure is a separate, pre-existing flake — see below).

**Every L4 benchmark sets `data_enable = true`** (`bench/src/bench/topology.py`'s `NOISE_CLIENT_BLOCK`).
So every published number — `timeline`, `churn-16`, `bulk-n`, `capacity`, the whole sweep — describes a
data plane that pays a per-stream Noise handshake, while **the product's default is the plain one**.
Those are two different products, and this file has been quoting the first while a default deployment
runs the second.

**The A/B that should have judged phase 2 was therefore null by construction.** `churn-16`, three arms,
four rounds, A/A twin: `molehill` 7.351 / `molehill~aa` 6.992 / `molehill~b` 6.978 ms at p50 — the
change lands *on top of* the A/A copy, i.e. inside the scatter, and the run reported no claim on any
metric. The mechanism was never engaged, and the engine's own log says so: `phase="hello_ack"` reports
**13 samples in both arms**, because on a Noise lane the hello rides the handshake and the
acknowledgement rides its reply, so there was no round trip to remove.

**So the order changes.** Phase 2 keeps its patch (`~/tmp/patches/phase2-plain-no-open-ack.patch`,
283 lines) and its place in the queue, but it cannot be judged before the bench can run a plain data
plane. The next step is the instrument, not the change: an arm field that writes `data_enable = false`
and the fingerprint/selfcheck/docs that go with it, then re-run the same A/B.

**A second thing this round found, and it is not about phase 2.** `striped_data_channels` fails
intermittently on the *current* tree: same binary, one run passes in 11 s, the next times out at 84 s
with `striped bulk echo read timed out`, and it fails with phase 2 stashed as well. That matches the
striped history in §4.30–§4.45 (6/6 one day, 13/24 another). It matters for the acceptance: condition
⑥ requires both integration suites green, and a flaky cell means "green" needs a stated repeat policy
rather than one run.

**And by the end of this round it became the blocker.** Measured rates on an otherwise idle host:
**4 failures in 6 runs with phase 2, 1 in 3 on the `df43d57~1` sources** (Fisher p ≈ 0.47, so the
samples do not establish that phase 2 makes it worse — and they are small). Two things it is *not*:
the new server path never fires during a failure (zero `claimed a registered lane` lines in three
diagnostic runs), and there are no stray daemons or port conflicts (`ss` shows nothing on the fixture
ports, load 1.0). The push of three verified commits is blocked on it, four attempts in a row, which
makes stabilising that test the next task rather than a background worry.

### 4.104 Three buffer sizes, three failures: this line is closed (2026-11-08)

Attempt B was tried a third time with a 4 MiB floor under a window-sized ceiling, and run with the
A/A twin §4.103 said was mandatory. The twin did its job twice over: it refuted the previous attempt's
headline **and** it named a new regression.

Method: `timeline`, `--scale 0.15`, two rounds, **three arms** — `molehill` (current tree),
`molehill~aa` (a second copy of the same binary, the noise floor) and `molehill~b` (B3, 4 MiB floor).
Binaries `32423b9d` and `d0da4168`. 2 395.6 s, 399 s per arm-round.

| cell | metric | `molehill` | `molehill~aa` (**same binary**) | `molehill~b` (B3) |
|---|---|---|---|---|
| `clean` | p99 | 137.210 ms | **83.966** | 51.288 |
| `clean` | throughput | 7.236 | 7.344 | 6.060 |
| `clean` | `slo_broken` | 1 | 0.5 | 0.5 |
| `clean#2` | p99 | 13.856 | **3.663** | 10.270 |
| `rtt100` | throughput | 2.971 | 2.950 | **3.171** |
| `loss1` | throughput | 5.643 | 5.542 | **3.718** |
| `rate100` | p99 | 213.700 | 231.014 | 229.609 |
| `jitter` | p99 | 139.811 | 154.689 | 119.679 |

**The 4 MiB floor did fix `rtt100`** — 3.171 Gbit/s against the A/A pair's 2.971/2.950, so it is above
both copies, where the previous attempt read 0.855. That part of the hypothesis was right, and it is
the one clean result here.

**And `loss1` broke instead: 3.718 against 5.643/5.542.** The A/A pair agrees to 1.8 %, so a 34 % gap
is not noise. So the floor cannot be chosen at all: 2 windows starves a delayed path, 4 MiB starves
a lossy one, and 32 MiB is what the clean cell's tail is made of.

**The A/A also refutes §4.103's headline, and that correction is the more important half.** Two copies
of one binary read 137.210 and 83.966 ms on the clean cell — a **39 % difference with no change in the
code** — and the model's own accounting flags same-binary "claims" of 32 % (`rtt100` p99) and 278 %
(`clean#2` p99) on this cell at this scale. §4.103's 168 → 12.7 ms came from a run without a twin and
is therefore **suggestive, not established**: a 92 % improvement against a 39–167 % same-binary scatter
is not a claim. It is withdrawn as evidence for condition ① and left standing only as a hypothesis
for a run that can resolve it.

**The structural conclusion, after three settings and three failures.**

| attempt | change | what it cost |
|---|---|---|
| §4.43 | admission on `buffered` | throughput −25 % |
| §4.103 | ceiling `2 × max(cwnd, WINDOW_FLOOR)` | `rtt100` throughput −74 % |
| §4.104 (this) | the same, floored at 4 MiB | `loss1` throughput −34 % |

The send buffer is the **only** shock absorber the carrier has for a visitor-side path it cannot see
(§4.104's floor arithmetic: the lane's own round trip is 1 ms on every stage while the visitor's is
shaped). Shrinking it always costs a shaped cell, and the clean-cell tail it removes cannot even be
measured at this scale. **So the line is closed: no fourth buffer size.** The clean cell's tail has to
be attacked where it is actually created, and §4.101 plus the arrival measurements are the remaining
levers.

**What a future attempt would need first, before any code.** A cell that can resolve the effect: the
model reports this one needs ~131 rounds for `clean` p99 at scale 0.15, and `clean#2`'s scatter is
"too noisy for rounds to fix". So the next thing to build is a *measurement* of the clean-cell tail
with a resolution worth a claim — a longer clean stage at `--scale 1.0`, or `rtt_worst_1s_ms` and
`rtt_max_ms` (which the run resolves at 3–4 rounds) as the pre-registered endpoints instead of p99.

### 4.103 Attempt B, second time: a large clean-cell win that this cell cannot resolve, bought with three shaped regressions (2026-11-07)

> **Corrected by §4.104.** That run had no A/A twin; the twin has since shown the clean cell's p99
> varies by 39–167 % between two copies of **the same binary** at this scale. The 168 → 12.674 ms
> below is therefore **suggestive, not established**, and it is not evidence for condition ①. The
> three shaped-cell regressions stand: they were outside the scatter and one of them repeated to three
> decimals.

§4.102 left one policy question, and §4.101 had just removed the mechanism that made attempt B fail
the first time. So B was re-applied — `held = 2 × max(cwnd, WINDOW_FLOOR) − buffered`, capped at
`MAX_BUFFERED` — and run against the current tree on the staged timeline.

Method: `timeline`, `--scale 0.15`, two arms (`molehill` = current tree, `molehill~b` = with B), two
rounds each, **no A/A**, fingerprint `b88da0128d18fb5b`, 1 585.7 s. Both binaries release builds,
`32423b9d` and `9c73f7a7`. This is a *scaled* cell, not the release sweep: the clean stage held a few
seconds, so its p99 rests on 427 (baseline) and 480 (B) interactive samples — enough for a 13-fold
gap, not enough for a 20 % one.

**The win — large, and (as §4.104 later showed) not resolvable by this design.**

| `timeline` stage | metric | baseline | attempt B |
|---|---|---|---|
| `clean` | p50 | 20.589 ms | **2.914** |
| `clean` | p99 | 167.956 ms | **12.674** |
| `clean` | worst-1s | 311.170 ms | **4.991** |
| `clean` | `slo_broken` | 1 | **0** |
| `clean#2` | p99 | 64.823 ms | **4.683** |
| `clean#2` | worst-1s | 363.754 ms | **4.411** |
| `clean#2` | `slo_broken` | 0.5 | **0** |
| `jitter` | p99 | 170.883 ms | **110.812** |

Per round, `clean` p99 reads 105.954 / 229.958 against 15.713 / 9.636, and `rtt_p99_ms ≤ 50` with a
zero error rate in both B rounds. If the effect is real it says **the clean-cell tail is the
admitted-but-unpacketised buffer**, which is what §4.42 argued and §4.43 predicted from the other
direction — but §4.104's twin means this run cannot carry that claim on its own.

**And the rollback fired anyway, on three shaped cells.** Same rounds, both arms:

| stage | metric | baseline rounds | B rounds | verdict |
|---|---|---|---|---|
| `rtt100` | throughput | 3.242 / 3.371 Gbit/s | **0.855 / 0.855** | **−74 %, identical twice** |
| `loss1` | throughput | 5.323 / 5.190 | 4.261 / 4.874 | −13 %, ranges do not overlap |
| `rate100` | p99 | 209.939 / 204.850 ms | 243.687 / 244.784 | +18 %, ranges do not overlap |

`rate20` and `loss5` are inside their own scatter and are claims neither way; `clean` and `clean#2`
throughput overlap too, so B is not a throughput win even where it wins latency.

**The `rtt100` number is the one that decides it, and its shape is the finding**: 0.855 Gbit/s in
*both* B rounds to three decimals is a bound, not a measurement. On a 100 ms path the sender becomes
app-limited between acknowledgements — the buffer can no longer hold a round trip's worth of slack —
and every refill costs a wake. That is the same mechanism §4.45 named for attempt B the first time,
now visible as a hard ceiling instead of a median.

**Reverted whole** (§4.44's own rollback clause: any shaped-cell regression). Evidence kept:
`~/tmp/b-attemptb-1.json`, the raw arm logs under `~/tmp/bench-20261107-165344/`, and the two
binaries in `~/tmp/bin/`.

**Next experiment, pre-registered.** The ceiling must never fall below what a *long* path needs, and
`2 × max(cwnd, WINDOW_FLOOR)` does not express that: on `rtt100` `cwnd` is large yet the writer still
stalls, because what runs out is slack between acknowledgements, not window. Candidate, one line:
give the ceiling a floor of `cwnd + SEND_RUN × MAX_DATAGRAM` per live stream — a pump's worth of work
so a refill never waits — while keeping the `2 × cwnd` growth rule that produced the clean win.

- **Pass**: `clean` p99 ≤ 50 ms with `slo_broken` = 0, **and** `rtt100` throughput inside the
  same-round A/A of 3.2–3.4 Gbit/s, **and** `loss1` throughput and `rate100` p99 inside it too.
- **Guard**: the same run must carry an A/A twin this time — two rounds without one cannot separate a
  20 % difference, which is exactly the width of two of the three regressions above.
- **Rollback**: any of the four shaped cells outside its A/A.
