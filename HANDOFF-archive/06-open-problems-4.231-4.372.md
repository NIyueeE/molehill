<!-- HANDOFF-archive part 06/11: The open-problems record (archived 2026-11-21) (continued). Entries 4.231-4.372. The records below are verbatim; the index in HANDOFF-archive.md is generated from them by githooks/archive-index. -->
### 4.372 The slowness is a one-percent tail, so occupancy has to come from channels nobody serves (2026-11-14)

The interactive series on the wedged arm (p47, 5 wedges):

| n | p50 | p90 | p99 | max |
|---|---|---|---|---|
| 10 445 | **1.3 ms** | 288 ms | **1 007 ms** | 2 900 ms |

**A 1 % tail over 1 s.** At the probes' rates that is a couple of slow requests in flight at any moment — two or three,
not 224. And the churn's own concurrency was measured in single digits (§4.371). So **no probe is waiting on 224
channels, while both the pool (`count=4 × ceiling=56`) and the stream table (`opened_len` 56 per lane) say 224 exist**.

**That leaves one shape the record has not tested: channels opened and then never handed to a visitor.** Every one of
the 56 is in `stream_opened`, which is written only by `open()` — this end dialling — so they were all opened *by the
client*, and a client opens channels either to serve a visitor or to fill the pool ahead of one. If the pool prefills
to the ceiling and does not reuse what it prefilled, the table reads 56 forever while the probes see almost nothing.

**The next read is the pool's placement code**: whether a channel it opened is tracked as *available* and handed out,
or opened and pinned without ever being placed. That is a read of the pool, not of the carrier, and it is the first
hypothesis in this line that explains *both* counts at once while every probe says the instance is nearly idle.

**Marked as a hypothesis, not a finding** — the last nine of those went down with the next measurement.

### 4.371 Neither probe can hold 224, so the occupancy is censored *and* unattributed (2026-11-14)

§4.370 said the churn's distribution is censored and that the missing tail would explain the occupancy. The series says
how censored, and it is not enough:

| reading | value |
|---|---|
| `setup_ms` samples in the run | **8 689** |
| connections the nominal rate implies (16/s over ~900 s) | ~14 400 |
| `error` samples | **18** |

So about **5 700 connections never produced a sample** — the censoring is real and large. But a completed connection
takes ~120 ms on average (8 689 over ~1 050 s is 8.3/s, i.e. roughly one in flight per worker), so the churn's own
concurrency is **single digits**, not 224.

**Which leaves the 224 unattributed**: neither probe holds that many at once, so the streams are opened by something
else or by connections whose sample was lost. The next instrument is therefore not another distribution but **an
attribution**: tag each `Conn::open` with the caller (service name and probe kind) and print the per-caller count
beside `opened_len`. That answers "who" with one run, where the last four rounds have answered "what state" four
times without saying who.

### 4.370 §4.369's "stuck copy" is ordinary half-close, and the reader is correct (2026-11-14)

§4.369 read the twenty-six peer-fin streams as the client's copy being stuck. In the code it is not: `StripeSender::
finish` (`stripe.rs:585`) sends the local fin when the **visitor's** side ends — which is exactly right, because a
visitor that has not closed may still send more. So a stream with the peer's fin and no local fin is a **visitor that
is still open**, and holding its channel until it closes is what a correct half-close does.

**Withdrawn.** The twenty-six are normal. And the other thirty (neither fin) are the same thing one step earlier: a
visitor that has been served nothing yet and has not closed either.

**Which leaves the count itself as the finding, not any flag**: 224 visitors open at once on a pool of four lanes. For
a churn series that opens sixteen a second, that is **fourteen seconds each on average** — the arithmetic §4.362 tried
and could not support with the churn's own `setup_ms`. The two are not in contradiction: `setup_ms` measures the
connections the probe **completed**, and a connection still open at the end of the run has no sample at all. The
distribution this record has been reading is therefore **censored** — the slowest connections are exactly the ones
missing from it.

**That is the last instrument to add and it needs nothing new in the tool**: count, per second, the churn connections
opened and not yet closed. It reads the censored tail directly, and if it climbs while `setup_ms` stays at 1.5 ms, the
occupancy is made of connections that never finish rather than connections that are slow.

### 4.369 What the 26 peer-fin streams say: the client's own copy is the stuck one (2026-11-14)

§4.368's distribution, read for what it implies rather than what it counts. Twenty-six of the fifty-six carry the
**peer's** fin and none carries this end's: the server finished its side, the client has not finished its own. A
stream in that state is one where the **client's copy toward the visitor** has not ended — either it is still reading
a visitor that will never send again, or it is blocked writing to a visitor that is gone.

**That is a different suspect from every one this line has cleared**, and it is on the client, in the forwarding
loop, not in the carrier: the transport delivered the peer's fin (the flag is set), so the frames arrived; what did not
happen is the local half-close that would let the stream retire.

**The instrument for it is one number per stream**: how long ago the peer's fin arrived on the streams that still have
no local fin. A value near a round trip means the copy is draining normally; a value of seconds means the copy is
stuck, and the direction it is stuck in is the answer.

**And the prediction is testable without the pool**: on a *clean* arm this count stays near zero (§4.368 measured 2),
so anything that makes it climb is the thing to look at — the pool's exhaustion would then be the visible consequence
rather than the subject.

### 4.368 The 56 are live, unfinished, in-use channels — the stalled requests themselves (2026-11-14)

The four flag counts §4.366 asked for, on the run that wedged (twin: 5 wedges, 15.015 s) against the clean arm:

| arm | `opened_len` | `abandoned` | `local_fin` | `peer_fin` | `never_used` |
|---|---|---|---|---|---|
| product | 5 | 0 | 1 | 2 | 0 |
| twin | **56** | **0** | **1** | **26** | **0** |

**Every one of the 56 is alive in both directions**: none abandoned, only one locally finished, and twenty-six carrying
the peer's fin. The other thirty have neither fin — **open, unfinished, in use**.

**That closes the chain with nothing left unexplained.** A channel that is open and unfinished is one whose forwarder
is still copying, i.e. a **visitor connection that is waiting for an answer**. Fifty-six of them per lane, 224 across
the pool, is what "every request is slow and the pool is full" looks like from inside.

**So the pool's exhaustion, the lane ceiling and the refused dials are all downstream of §4.343's loop**: a request the
server already answered is re-sent, the visitor keeps waiting, its channel stays open, and once sixteen a second of
those accumulate the pool has nothing left to give. The ceiling is not a bug; the **waiting is**.

**Which puts the work back at the one place it started**: why a client re-sends a range the server answered. That is
now the only question left with nothing measured against it, and every other measurement in this line is consistent
with it being answered.

### 4.367 The permanent entry is the lane's own handshake stream, not a leak (2026-11-14)

§4.365 and §4.366 treated the entry whose age equals the run as a leak. Read in the code, it is the **lane's root
stream**: a lane's first stream runs the Noise KK handshake and its secret becomes `LaneRoot`, from which every later
stream's keys are derived. That stream is created when the lane is and lives as long as the lane does — so *one entry
per lane, with an age equal to the run*, is exactly what a healthy lane looks like.

**It explains every reading without a defect**: §4.365 measured 17.9 minutes on the product arm and 17.7 on the twin
in an eighteen-minute run, and §4.366's `opened_len` of 5 and 4 is one root stream plus the few live channels.

**So the permanent entry is withdrawn as a defect**, and with it the two fixes that chased it. `0b05065` (a stream both
ends have closed is retired) and `73da8ac` (a stream that never carried a byte is retired) stay, because each is
correct on its own terms and both have tests — but neither was fixing anything the record can point at, and this entry
says so rather than leaving two "fixes" implying a bug that is not there.

**What remains is the ceiling and nothing else**: on a wedged arm four lanes reach 56 live streams each; on a clean arm
they stay near the root stream. That is the whole of the defect's description now, and the next instrument is the one
§4.366 named — the flags of the streams that make up the 56, not the one that is permanent.

### 4.366 Retiring never-used streams does not remove the permanent entry (2026-11-14)

§4.365 guessed the entry whose age equals the run was a stream opened and never used. The fix (`73da8ac`: a stream
with `send.base() == 0` and nothing outstanding is retired when abandoned) is in, with its tests — and the entry is
**still there**:

| arm | `opened_len` max | `oldest_opened_ms` max | wedges |
|---|---|---|---|
| product | 5 | **1 040 694 ms** | 0 |
| twin | **56** | 982 862 ms | **2**, 15.015 s |

So it is not a never-used stream. Both arms still carry one entry whose age is the whole run, which means whatever
holds it is not `abandoned` either — the `abandoned` gate is the only path into every retirement rule this file has,
and a stream that never becomes `abandoned` never leaves.

**The fix stays** (it is correct on its own terms and covered), but the permanent entry needs the one fact not yet
printed: **which** stream it is. One line at the moment the table's oldest entry changes would name it — the id, and
whether `abandoned`, `local_fin`, `peer_fin` and `send.base()` are set — and that is the next instrument.

**Meanwhile the ceiling reproduced on the twin** (56, two wedges), so the wedge itself is unchanged and the two
questions remain separate: the permanent entry is a leak that a clean arm shows, and the ceiling is what a wedged arm
shows.

### 4.365 The oldest entry in the stream table is as old as the run, on both arms (2026-11-14)

The age instrument (`oldest_opened_ms`, `9bf88f1`) on a run where **both arms were clean** (`0 / 0`):

| arm | `opened_len` max | `oldest_opened_ms` max |
|---|---|---|
| product | 6 | **1 073 478 ms (17.9 min)** |
| twin | 4 | **1 068 469 ms (17.7 min)** |

**The oldest stream has been in the table since the run began**, on both arms — and this run lasted eighteen minutes,
so that entry is the *first* stream the lane ever opened and it has not been retired by any path: not `settle`'s
three conditions, not the abandoned reaper, not the both-fins rule added in §4.359.

**It is a real leak and a small one** — with `opened_len` at 4–6, it is one or two entries per lane, not the 56 a
wedged arm carries. So it does not explain the ceiling by itself; it is a separate defect found on the way, and one
that a clean arm proves exists without needing the wedge at all.

**The next read is why that one stream never enters `settle`**: the candidate is a stream that was opened by a first
packet and then never carried another frame — no fin, no ack of its own, no close — which is the *server-side mirror*
of §4.348's 7 500 channels that never put a first byte on the wire. If the two are the same population seen from the
two ends, that is the first time this line has joined a client-side count to a server-side one.

### 4.364 The pool agrees with the window line, and it says why: pinned at four tunnels on its ceiling (2026-11-14)

The comparison §4.363 asked for, the pool's own line on the wedged arm:

```
pool-stats: pool still at its stream ceiling pool=session:10.10.0.254:2400
            carrier="mhd" count=4 ceiling=56
```

**Two instruments, one run, the same number**: the pool charges `count=4 × ceiling=56 = 224` streams, and the window
line reads 56 on each of its four lanes. Neither is an artefact of the other.

**And the pool names the reason it cannot get out**: `count=4` is the arm's `pool_cap` (`tunnels`), a pinned
parameter — its `report_saturation` comment says so in the code, "a pinned pool cannot dial its way out". So when all
224 streams are charged, a new channel is refused, the pairing gets nothing, and the visitor's dial is refused.

**What is still unexplained is who holds 224 handles**, and this entry narrows it to that single question with both
instruments agreeing on the count. The forwarder's idle timeout (300 s) and the churn's own latency (p50 1.5 ms)
have each been shown not to produce that many on their own; what has not been measured is the **age** of the charged
streams — how long each handle has been held — which is the one distribution that says whether they are accumulating
or merely concurrent.

### 4.363 The churn series does not carry the occupancy either (2026-11-14)

§4.362's arithmetic needed the churn to average near fourteen seconds. Measured on the same run, the churn series'
own `setup_ms`:

| arm | n | p50 | p90 | p99 | max |
|---|---|---|---|---|---|
| product | 9 544 | **1.5 ms** | 401 ms | 1 050 ms | 5 003 ms |
| twin | 6 038 | **2.6 ms** | 401 ms | 1 666 ms | 5 005 ms |

**A median of 1.5 ms and a p99 of a second cannot fill 224 channels at sixteen a second** — that needs fourteen
seconds *on average*. So occupancy is not rate × latency either, and §4.362's explanation goes the way of the others.

**What is left standing is the measurement alone**: on a wedged arm, four lanes each hold **56 live streams** (224
in total, `local_fin` false), while a clean arm holds **4 per lane**. Every explanation this record has offered for
how they get there — a leak of forwarders (§4.361), a churn concurrency (§4.362) — is refuted by the next number.

**The one thing not yet asked is where those streams come from at all.** 224 live streams is far more than the
soak's churn rate implies and far more than the interactive probe holds. The pool's own `pool-stats` line reports
`streams`/`pending`/`pinned` per pool each second and has not been read against this measurement; that is the next
thing to read, and it is a comparison of two instruments on the same run rather than another hypothesis.

### 4.362 The ceiling is an amplifier, not the cause: 16 a second times a slow request (2026-11-14)

§4.361 said 224 forwarding tasks never ended. Reading the forwarder says otherwise: `FORWARD_IDLE_TIMEOUT` is 300 s
and both the striped and unstriped paths cut a group that has seen no activity (`stripe.rs:859`), so a task that
never ends would have to be *active* for twenty minutes.

**And the arithmetic says the same**: the soak's churn series opens 16 connections a second. A pool with 224 channels
is exhausted when **16 × latency > 224**, i.e. when a request takes **more than 14 seconds**. The wedge's own
`wedge_max_s` readings are 15, 25, 55, 125 — all above that.

**So the occupancy is a consequence**: something makes a churn request slow, concurrency rises until the pool has no
channel left, and *then* new dials are refused — which is the failure the probe records. The ceiling turns a slow
request into a refused visitor; it does not cause the slowness.

**Which puts the line back where §4.343 left it**, with one thing added: the 14-second threshold is the number to
beat. Anything that keeps a churn request under fourteen seconds keeps the pool from filling, whatever it is —
and §4.343's finding (the client re-sending a range the server had already answered) is a *plausible* way to spend
fourteen seconds on a connection that should take one round trip.

**So the next thing to measure is not the pool but that loop**: the re-sent range and its waiting time, on a channel
that is slow. The pool's exhaustion then becomes an effect that stops once the loop does.

### 4.361 Every lane reaches 56 on the wedged arm, so the whole pool is out of channels (2026-11-14)

The per-lane reading §4.360 asked for, from the same run:

| arm | lane | `opened_len` max |
|---|---|---|
| product (0 wedges) | all four | **4** |
| twin (3 wedges, 125.125 s) | **all four** | **56** |

**So it is not placement** — the wedged arm's four lanes are *each* at 56, i.e. **224 concurrent live streams** and a
pool with no channel left. The clean arm's four lanes never leave 4.

**And the 224 are not half-open** (§4.360 measured at most 2), which means they all have `local_fin` **false**: this
end never finished them. A stream is finished by its forwarder when the copy ends; 224 of those forwarders never
ended and are still holding their handles.

**That is the defect's shape**: a channel's forwarding task does not terminate, so the stream stays live, so the lane
never frees a slot, so after enough churn the pool is out of channels and every new visitor's pairing gets nothing.
It explains every measurement in this line — the pool being healthy while dials are refused, the no-lane-death, the
absence of any error counter, and the fact that it takes minutes of churn to appear.

**The fix is a bound on that task**, not on the stream table: a forwarding pair whose visitor has gone must be torn
down even when one of its copies is blocked. That is one watchdog on the forwarder — no progress in either direction
for a bounded time closes both sides — and it is the next thing to write.

### 4.360 The filled table is live channels, not half-open ones (2026-11-14)

§4.359 predicted the 56 entries were streams waiting for a peer fin. Measured:

| arm | `opened_len` max | `half_open_len` max | wedges |
|---|---|---|---|
| product | **4** | **1** | 0 |
| twin | **56** | **2** | 3, 125.125 s |

**So the filler is not the half-open population** — two entries at most, on either arm, while the wedged arm's table
holds 56. With `closed_both` streams now retiring (§4.359), the remaining entries are those with `local_fin` **false**:
streams this end has never finished — **live channels**.

**Which makes the ceiling what §4.322 originally said, without the grep**: a lane carrying 56 concurrent channels
cannot open another, the pairing gets nothing and the visitor's dial is refused. The question is no longer retirement
but **placement**: why one lane holds 56 while the pool has four.

**Next**: `opened_len` per lane. The window line already carries `lane=`, so one run's logs say whether the wedged arm
piled its streams on one lane (a placement that never spreads) or filled all four evenly (a ceiling that is simply
too low for this workload, which would be a `tunnels` parameter and therefore a product decision rather than a bug).

### 4.359 Retiring both-fins streams is correct and not enough: the table still fills on one arm (2026-11-14)

The fix from §4.358 (`closed_both`: both fins and nothing outstanding retires the stream, `0b05065`) measured on the
same shape:

| arm | `opened_len` p50 / p90 / p99 / max | wedges |
|---|---|---|
| product | **2 / 3 / 4 / 4** | **0** |
| twin | 2 / **56 / 56 / 56** | **9**, 15.015 s, 25 timeouts |

**The clean arm never leaves single digits and the wedged one sits at the ceiling** — the correlation §4.358 found is
now clean, and it is what the fix was aimed at. But the twin still fills, so **the entries it fills with are not
both-fins streams**: they are half-open from this end's view, with `peer_fin` never set.

**That is a sharper statement than before**: not "entries are not retired" but "entries whose peer never said
finished". Which streams those are is answerable with one more field — the count of `opened` entries that have
`local_fin` set and `peer_fin` clear — because a channel whose visitor vanished before the peer's fin arrives is
exactly that shape, and §4.348 already measured that half the channels never put a first byte on the wire.

**So the next instrument is one number beside `opened_len`**: how many of those entries are locally finished and
waiting for a peer fin. If it is the same 52–54, the fix is to bound that wait rather than to wait for a fin that
will never come.

### 4.358 The wedge correlates with the lane's stream table reaching its ceiling (2026-11-14)

The queue instrument (`inbound`/`finishing`/`opened` on the window line) on a run where **both arms wedged** (6
wedges / 10.01 s and 5 / 15.014 s):

| arm | `opened_len` p50 | p90 | p99 | max | wedges |
|---|---|---|---|---|---|
| product | 2 | **41** | **56** | **56** | 6 |
| twin | 7 | **56** | **56** | **56** | 5 |

**`opened_len` — the number of streams the lane tracks as open — sits at 56, which is the lane's stream ceiling.**
Compare p41, where the product arm was clean: its `opened_len` peaked at **4** while the twin's reached 56.

**So the correlation is exact in both directions**: a clean arm stays in single digits, a wedged arm fills the
table to the ceiling. This is §4.325's hypothesis — withdrawn then because its reading was a `grep` artefact —
measured again with a real instrument, and this time the number is the field the code reads.

**What that means mechanistically**: a lane at its stream ceiling cannot open another channel, so the pairing's
request produces nothing, the visitor's dial is refused, and the probe records a wedge. The entries are not being
retired as the streams end.

**The next step is the retirement path for a table entry**, and the instrument to judge it is already on the line:
`opened_len` must fall back to single digits after a burst of short connections. If it climbs and stays, the removal
condition in `settle` is missing the ordinary close — a stream the peer finished, with nothing unacknowledged and no
handle drop to set `abandoned`.

### 4.357 §4.356's "born bad" was a tautology, and the first error is 20–914 s in (2026-11-14)

§4.356 printed each run's first error offset **relative to that same first error**, so "+0" was arithmetic, not a
finding. Measured against the arm's own first sample instead:

| run | failing arm | first error at |
|---|---|---|
| p17 | product / twin | **+20 s** / +827 s |
| p21 | product | **+233 s** |
| p38 | product | **+257 s** |
| p39 | product | +914 s |

**So an arm runs fine for 20 to 914 seconds and then starts failing** — and its first attempts are healthy (both arms'
first six round trips in p39 read 0.8–2.4 ms). §4.356's "born bad" is withdrawn, and so is its "every one starts at
+0".

**What that leaves is accumulation**: the failures begin after the instance has been running for minutes, and the
soak puts ~14 000 visitor connections through it in fifteen minutes. The instance's memory and fds are measured every
second and never looked wrong; what is **not** measured is the size of its own tables — the stream table, the set of
retired ids, the inbound queue, the repair queue, the block pool.

**The next instrument is those five sizes on the window line**, read once a second. A table that grows without bound
while RSS stays flat (a `BTreeMap` of ids is kilobytes) is exactly the shape that would take minutes to bite and be
invisible to every counter this record has.

### 4.356 Where in the timeline the failures sit: not a startup artefact and not a stage (2026-11-14)

p39's failing arm, by timestamp: the interactive probe ran **0 → 1 079 s** (the stages end at ~900 s), its 21 failures
fall in **0–165 s**, and its successes have gaps at 902–1 032 s. That looked like "the arm starts bad and recovers" —
until the same query on three earlier failing runs:

| run | failing arm | errors | first → last error |
|---|---|---|---|
| p17 | product / twin | 13 / 25 | +0 → +165 / +0 → +228 |
| p21 | product | 43 | **+0 → +726** |
| p38 | product | 30 | **+0 → +754** |
| p39 | product | 21 | +0 → +165 |

**So the failures are spread across the run in two of the four and early in the other two** — not a startup artefact,
not one stage. And every one of them starts at **+0**: the very first attempt of a failing arm already fails, which is
a fact worth keeping on its own.

**What this rules out**: pool establishment (the first seconds), a stage-specific path condition (the stages are
180 s each and the errors cross all of them), and warm-up.

**What it leaves**: an instance that is *already* wrong when it starts — the probe's first attempt fails — and then
fails at a rate that varies with the run. That is consistent with the earlier finding that a fresh namespace does not
help and the host state does not differ: **the instance is born bad sometimes**, and which one is decided before its
first second.

**Next, and it is one line in the tool**: log, at startup, the values an instance is born with — the lane count the
pool dials, the first lane's handshake result, and the port each service binds. An instance that is born bad must
differ in one of those three, and all three are printed once per process.

### 4.355 The per-second pressure sampling shows both arms alike, so the load difference was host noise (2026-11-14)

The instrument §4.354 asked for — one line a second of `vmstat` through every arm — on another run that caught both
halves (p39: product **7 wedges / 25.024 s**, twin **0 / 0 / 0**), 538 and 525 samples:

| reading | wedged arm | clean twin |
|---|---|---|
| CPU busy (`us + sy`), mean / max | **30.4 % / 69 %** | **28.5 % / 56 %** |
| I/O wait (`wa`), mean / max | 0.0 / 2 | 0.0 / 3 |
| blocked tasks (`b`), mean / max | 0.00 / 1 | 0.01 / 2 |
| free memory, p50 | 779 MB | 754 MB |

**Nothing separates them.** The end-of-arm load average that looked like a lead (12.59 against 8.42–9.18) is not CPU,
not I/O wait, not blocked tasks and not memory — it is **what else the shared host was doing at that moment**, i.e.
noise. §4.354's lead is withdrawn.

Two limits worth recording: `/proc/pressure/` **does not exist in this container**, so that half of the sampler wrote
nothing; and the two halves of the question have now been measured from outside the process as far as an outside
view can go — sockets, qdiscs, kernel limits, CPU, I/O, blocked tasks, memory, namespaces, and load.

**So the difference is inside the instance.** Not the host, not the namespaces, not the environment: a tool started
more than once in a campaign carries something internal that a single start does not, and every external instrument
says the surroundings are the same.

### 4.354 The first diff of a wedged arm against a clean one: traffic (an effect) and host load (2026-11-14)

The run that finally caught both halves — p38, product arm **7 wedges, 15.015 s, 30 timeouts**, twin **0 / 0 / 0** —
with a host-state capture for each. Line by line, the two files differ in exactly two things:

| what | clean twin | wedged arm |
|---|---|---|
| sockets the arm carried (`ss -s`, host and both data namespaces) | 2 262 / 2 114 | 664 / 720 |
| qdiscs installed | `fq …` identical, kernel handle differs only | same |
| kernel limits (`rmem_max`, `wmem_max`, port range, `tw_reuse`) | identical | identical |
| **host load average at the end** | **9.03 / 6.21 / 6.04** | **12.59 / 7.99 / 6.63** |

**The socket count is an effect** — the wedged arm served a third as many connections because it was wedged. The
qdiscs and kernel limits are identical, which closes the two explanations §4.353 predicted a namespace could carry.

**The load average is not an effect of the same kind.** Across the four soaks with this topology the clean arms ended
at 8.42–9.18 and the wedged one at 12.59, with its one-, five- and fifteen-minute averages all higher. The `1/1021`
field says one task was running, so most of that 12.59 is **tasks in a non-CPU wait**, not CPU work — and a run whose
load climbs through an arm wedges that arm.

**That is where the next instrument goes**: `/proc/pressure/{cpu,io,memory}` and `vmstat` sampled through the arm,
so the load can be read as *before* or *after* the wedge rather than at its end. If the wait precedes the wedge, the
defect is the environment the benchmark runs in and the gate must say so; if it follows, it is another effect and the
capture has one more column to add.

### 4.353 Per-arm namespaces do not remove the wedge but the incidence falls (2026-11-14)

Four soaks with the topology rebuilt between arms, and the rate against the fourteen runs before it:

| shape | runs | arms with a wedge |
|---|---|---|
| one shared topology (p17–p33) | 14 runs | **one almost every run**, 3–10 wedges on that arm |
| a fresh topology per arm (p34–p37) | 4 runs | **one arm in eight**: p35's twin, 4 wedges / 55.054 s |

So §4.351's conclusion stands — fresh namespaces are not the fix — but the *rate* moved, and two of those four runs
(p36, p37) were completely clean. A defect that goes from "one arm nearly every run" to "one arm in eight" after a
change that only removes leftover namespace state is a defect that **feeds on that state**, even though removing it
does not remove the defect.

**That is the first quantitative lead in twenty rounds**, and it points at what a name-space may carry across an
arm: sockets in `TIME_WAIT`, a port still bound, a qdisc still installed — all things a fresh namespace does not
have, and all things a *host* keeps.

**The capture is now in place** (`b70f79f`) and two clean pairs have produced identical files (§4.352), so the run
that catches a wedged arm has a baseline to diff against.

### 4.352 The host-state capture works and reads identical on a clean pair (2026-11-14)

`_capture_host_state` (`b70f79f`) writes one file per arm into `<work>/hoststate/`: host load, `ss -s`, the UDP and
TCP socket tables, four kernel limits (`rmem_max`, `wmem_max`, `ip_local_port_range`, `tcp_tw_reuse`), and inside
each of the three namespaces the socket summary, its UDP table and `tc qdisc show`.

**On the run that produced it both arms were clean** (`0 / 0` each, p36) and, after normalising the header, the two
files are **byte-identical**. That is the baseline the capture needs: a clean pair leaves nothing that differs, so a
capture from a wedged arm can be diffed against it without wondering which differences are noise.

**What is still missing is the wedged half.** The defect appears in roughly one campaign in two, so the next step is
a run that catches it — and the capture now makes that run worth its thirty-five minutes.

### 4.351 Fresh namespaces per arm do not remove the wedge, so the shared topology was not the cause (2026-11-14)

The experiment the authorisation made possible, run twice with the topology rebuilt between arms (`c7f2eb1`):

| run | product arm | twin |
|---|---|---|
| p34 | **0 / 0 / 0** | **0 / 0 / 0** |
| p35 | **0 / 0 / 0** | **4 wedges, 55.054 s, 30 timeouts** |

**The wedge survives fresh namespaces**, so sharing them was not the cause — and the first run's clean pair was the
same luck the record has seen before (§4.335's 0/0). The per-arm topology stays anyway: it makes the arms
independent, which is what an A/A twin should be, and it costs a few seconds per arm.

**What is now excluded by measurement**: the shared namespaces (this entry), the build, the arm's position, the
second arm as such, and the sixteen items listed in §4.349. What remains is a defect that attaches to **one instance
of a campaign that starts the tool more than once**, inside that instance, with every counter on both ends reading
normally except the failures themselves.

**The honest position is unchanged and now better supported**: the product is clean in the single-instance shape a
deployment runs (two soaks, forty minutes, §4.335), the campaign's multi-instance shape is not, and twenty-one
rounds have not found what differs inside the instance that wedges.

### 4.350 The harness gives every arm of a run the same namespaces (2026-11-13)

The user authorised moving the bench's topology, so the first read is what it shares — and it is the one thing this
line never checked:

**`_open_topology` is called once per campaign** (`runner.py:844`), before `run_campaign`, and `run_campaign` loops
`for rnd in …: for arm in order: arm_turn(…)`. There is **one `Topology` for the whole run**: every arm of every
round runs in the same `mhsrv`/`mhcli`/`mhbvis` namespaces, over the same veths and the same qdiscs, with the
tool's daemons the only thing swapped per arm (`ArmTurn.stop` kills them and waits, then sleeps 300 ms).

**That is exactly the cross-instance state a defect that only appears with more than one instance needs**, and it is
consistent with everything measured: one instance in one round is clean; a second instance in the same namespaces
is not; the control arm is immune because it starts no daemon; and which instance suffers depends on what the
previous one left (sockets in `TIME_WAIT`, a port still held, qdiscs applied by the last stage).

**Not yet measured**: what actually differs between the two instances. The experiment the authorisation makes
possible is concrete and small: **give each arm its own namespaces** (build the topology per arm, or add a per-arm
suffix to the three names), and re-run the shape that reproduces. If the wedge disappears, the harness is the
defect; if it stays, it is the tool and the shared-namespace reading is a coincidence.

**A second, cheaper probe in the same direction**: capture `ss -s`, `ss -u -a` and `tc qdisc show` in each namespace
between arms, for a two-arm run, and diff the arm that wedges against the one that does not.

### 4.349 Where this line stops, what it established, and what it could not (2026-11-13)

Twenty rounds on one defect. This entry is the account of what is proven, what was withdrawn, and what would be
needed — because the defect is still open and the plan's gate is still red.

**Established, each with its own run:**

| fact | evidence |
|---|---|
| a single instance in a single round is clean | two soaks, forty minutes, **0 wedges / 0 timeouts / 0 dropped visitors** (§4.335) |
| the defect needs a campaign that starts the tool more than once | one arm and two rounds wedges (§4.337); a control arm sharing the round never does (§4.336) |
| which arm is bad inverts between runs | §4.317–§4.334, four inversions |
| the failing arm's fresh dials are refused; established streams never stall | established stream's worst gap 3.1 s over 7 322 samples (§4.321) |
| the pool is healthy while it happens | size 4 in all 946 reported seconds, zero placement waits, zero size changes (§4.322) |
| no lane ever dies | `Expiry::Dead` zero (§4.320) |
| both ends advertise a complete acknowledgement frontier | gap 0 across 7 765 and 7 785 lines (§4.347) |
| id reuse is refuted | every open gets a fresh id, highest 15 969 for 15 485 opens (§4.348) |
| **half the channels never put their first byte on the wire** | 7 985 ids versus 15 485 opens (§4.348) |

**Withdrawn on the way**: the pairing budget, the listener, the backlog, pool saturation, the lane's stream ceiling
(a `grep` artefact), lane death, the build, the transmit queue, the write wake, the sealed refusal, the out-of-order
initiation, the second arm, the arm's position, the pinned acknowledgement frontier — and four instruments that
read the wrong thing before they were corrected.

**And withdrawn after that list was written** (§4.350–§4.367): the shared topology between arms (§4.351), the host's
load, CPU, I/O, blocked tasks and memory as differentiators (§4.355), "the instance is born bad" (§4.357, a
tautology), the forwarder leak (§4.361), churn concurrency as the occupancy (§4.363), and the permanent entry in the
stream table (§4.367 — it is the lane's own root stream, which is what a healthy lane looks like). Two fixes remain
in the tree from that stretch (`0b05065`, `73da8ac`): both correct on their own terms, neither fixing anything the
record can point at.

**What the defect has been reduced to, at this entry**: on an arm that wedges, each of the pool's four lanes holds
**56 live streams** — the lane's ceiling — and the pool's own line reports `count=4 ceiling=56` with a `pool_cap` it
cannot grow past; on a clean arm the same four lanes stay near the root stream. Everything else this record has
measured on both ends reads normal during the event.

**Two fixes were real and stayed**, both covered by tests: the buffer-ceiling reserve for openings and small flights
(half the dropped visitors gone, §4.331) and the accept window for out-of-order initiations (§4.334).

**What would settle it is outside this bench**: two instances on **separate hosts**, or a campaign that captures each
instance's host state before and after. Everything inside one host has been measured, and what remains is a question
about what a *second* start leaves behind — the tool or the harness, and nothing this harness can tell apart.

**So the finalisation is not written**, and the reason is in this entry rather than in an adjective: the carrier is
clean in the shape a deployment runs it twice over, the harness's multi-instance shape is not, and the difference has
not been attributed.

### 4.348 Half the channels never put their first byte on the wire, and the pairing failure is a consequence (2026-11-13)

The count that reframes the whole line, from one soak round:

| reading | value |
|---|---|
| channels the client opened (`channel open started`) | **15 485** |
| distinct stream ids that ever sent a first byte | **7 985** |
| highest stream id seen | 15 969 |

The ids run by two and reach 15 969 for 15 485 opens, so **every open gets a fresh id** — id reuse is refuted as well.
But only **7 985** ids ever had an `offset 0` packet transmitted: **7 500 channels wrote their selector and never put
it on the wire.**

**That is what "a channel that never arrives" looks like from the inside**, and it explains the pairing expiry
without any transport defect: the stream is retired (by the channel's own handle being dropped when its visitor
goes) before the pump ever picks its bytes, and the send buffer is discarded with the stream. The server keeps no
record because nothing was ever sent.

**So the pairing failure and the dropped visitor are consequences, not causes.** What made the visitor go is one
step further up — and it is the same thing the probe reported all along as a refused or abandoned request.

**And the fiften thousand opens against eight thousand first bytes is a shape worth stating plainly**: half of the
channels this pool opens in a soak are abandoned before their first packet. Whatever stalls the visitor, it stalls
often enough that half the channel openings are wasted work.

**Next**: the visitor's side. A channel whose visitor vanished before its first byte means the visitor's socket
closed or errored within the microseconds between the pairing and the pump. The probe's own per-request record says
which (error class and duration), and that is the last thing this line has not read.

### 4.347 Both ends advertise a complete frontier, so the contradiction stands and the id is the last suspect (2026-11-13)

§4.346's contradiction, checked on **both** ends this time (the previous run measured only each end's own frontier,
which is what it *advertises*, not what it *receives*):

| arm log | `ack_below` vs `ack_largest` |
|---|---|
| client, 7 765 lines | gap 0, maximum 0 |
| **server, 7 785 lines** | **gap 0, maximum 0** |

So neither end is pinning, and the contradiction is exact: **every number is below both fronts, yet the client
declares a range lost and re-sends it.** Two explanations survive, and both are about the record rather than the
frontier:

1. the record for that number was **never in `in_flight`** when the acknowledgement arrived — created, sent and
   removed by a path that is not a retirement;
2. the re-send is not that record at all: the client's `open()` handed out an id it had **already used for an
   earlier connection**, so "three first packets for stream 7" are three distinct streams.

**The allocator's own comment says why 2 is unlikely but not impossible**: it probes at most `len() + 1` candidates
from `next_stream` and relies on the pigeonhole, and it wraps by two. A soak's lane has thousands of streams over
its life but only a handful alive at once, so `len() + 1` probes from a *wrapped* `next_stream` would hand back a
long-dead id — and the number would be plausible after `2^31` handles only.

**So the next instrument is one line on the client at `open()`**: the stream id it picks and `next_stream`'s value,
logged once per allocation. If stream 7 is allocated twice, the loop is id reuse and not the transport at all.

### 4.346 Only the two loss paths queue a repair, so something declares that range lost against a frontier that proves otherwise (2026-11-13)

§4.345 left one candidate: the range is re-sent from the stream's own buffer. Reading the callers says there are
**two**, and both are the loss paths (`conn.rs:1983` is the repair-timer's re-send, and the two in
`on_ack`/`on_timeout` queue what recovery declared lost). Nothing else calls `SendBuf::repair`.

**So the client did declare that range lost** — and that is now in direct contradiction with §4.345's measurement,
where the acknowledgement frontier was `largest + 1` in all 7 765 lines of the same soak. A receiver whose `below`
is one past the largest number it has seen has received **everything**; a sender whose record for that number was
declared lost means recovery took it out of `in_flight` without an acknowledgement.

**The two declarations that can do that are `Expiry::Dead`** (which clears the whole table and re-sends every
range) **and the reorder rule** (three numbers behind the largest, absent from the block). §4.320 measured zero
`Expiry::Dead` in a soak, so it is the reorder rule — and the reorder rule is exactly what a *new* stream's first
packet cannot satisfy: with one packet in flight and nothing behind it, "three behind the largest" is a statement
about **the connection's** largest, not the stream's.

**That is the next read, and it is one condition**: where `AckSet` decides "three behind the largest, absent from
the block" and whether that rule is applied to a number that belongs to a stream whose own flight is one packet.

### 4.345 The frontier is never pinned, so the re-send comes from somewhere else (2026-11-13)

§4.344's hypothesis, measured: the window line now carries the acknowledgement frontier, and across 7 765 lines of a
soak on the client **`ack_below` is `ack_largest + 1` in every one** — a gap of zero, never more than 1 000, maximum
0. **The cumulative frontier is not pinned.** The hole hypothesis is refuted.

So the re-sends §4.343 found are not the recovery table refusing to retire: every number is below the frontier
whenever an acknowledgement arrives, so any record is retired on the next one.

**Which leaves two explanations, and one of them is checkable by reading:**

1. **the client reuses a stream id for a new connection** — then three "first packets for stream 7" at offset 0 over
   two seconds are three *distinct* connections, each legitimately writing a selector, and the server's repeated
   creation is its own retired state being re-opened by the next connection's id;
2. the range is re-sent from the stream's own buffer rather than from the recovery table, by a path other than the
   repair queue.

**Next**: read the client's id allocator. If `Conn::open` hands out an id it has handed out before, the loop is not
a transport defect at all — it is two connections sharing a name, and the accept task that waits ten seconds is the
one belonging to the state the first connection created.

### 4.344 The loop is a cumulative frontier that never passes the re-sent range (2026-11-13)

§4.343's question, read in the code rather than measured again: the client retires a sent record by two paths, and
both are keyed on the **acknowledgement's own frontier**:

| path | condition |
|---|---|
| cumulative | `while in_flight.first().number < ack.below { take }` |
| bitmap | `ack.largest - 64 ..= ack.largest` |

So number 8 is retired only when some acknowledgement arrives whose `below` is **greater than 8** — and the server
builds `below` from `self.acks`, its own receive tracker, where `below` is *"every packet numbered below this has
arrived"* and a single real hole stops it **for the life of the connection** (§4.282's own words in `wire.rs`).

**That is the loop's shape**: a hole from some other stream pins the connection's `below`, every later packet stays
unretired, and each stream's re-send adds a *new* record that is equally unretirable. The re-send creates the stream
again on the server (its own state was retired), which answers again, which the client never sees acknowledged —
which is exactly the ten-second selector timeout and the dropped visitor.

**The runs that exist for this case are only attached to repairs** (§4.283 added `ReceivedRun` pairs for numbers the
64-bit block cannot reach), so a *cumulative* frontier pinned by one hole still leaves everything above it
unretired unless that hole is filled.

**The next instrument is two numbers, read once a second on both ends**: the ack tracker's `below` and `largest`.
If `below` sits still while `largest` climbs, the frontier is pinned and the fix is either to retire from the runs
unconditionally or to repair the hole faster — both far more specific than anything this line has had.

### 4.343 One stream's whole life, and the loop it reveals: the client re-sends a request the server already answered (2026-11-13)

The join, on stream 7 of a soak that produced four wedges:

```
.652706  first packet stream=7 number=8  offset=0 len=48     <- creates the stream
.652733  accept: reading the selector  stream=7
.653723  stream retired  stream=7 age_ms=1
.653726  stream closed   written=81 next=81 acked=81 peer_fin=true local_fin=true
.803136  first packet stream=7 number=9  offset=0 len=48     <- the SAME range, re-sent
.803174  accept: reading the selector  stream=7
.803xxx  first byte sent stream=7 number=134216 len=7        <- the server answers again
.804xxx  stream retired  stream=7
17.856   first packet stream=7 number=72 offset=0 len=48     <- again
18.105   first packet stream=7 number=5  offset=0 len=48     <- again
```

**The first incarnation completed cleanly**: the server read the 48 bytes, answered 7, and retired the stream with
everything acknowledged. Then **the client re-sent the same range with a new packet number**, and the server — its
stream retired — **re-created it**, answered again, retired it again. Over and over, with new numbers each time.

**So the client never retires the range whose ack the server sent.** That is the loop that explains everything this
line has measured: the retirements at `age_ms=1` (26 570 in one soak, half of them 1 ms), the identical first
packets at offset 0, the accept tasks that wait on a state that keeps being replaced, the selector timeouts, and the
dropped visitors — every one of them is a re-send that should have been retired.

**The question is now narrow and mechanical**: why the client's recovery table does not retire number 8 when the
server's acknowledgement for it arrives. The ack is connection-wide and carries a `largest` plus a block; a number
far behind the block is carried by `ReceivedRun`s (§4.283's feature), and a number the block cannot reach is exactly
what a repair of `offset 0` on a retired stream looks like.

**Next**: on the client, log every `on_ack` that does *not* retire a sent record for stream 7's range — the number,
the ack's `largest`, and whether a run covered it. That is one line and it names the reason.

### 4.342 The retirement line read zero for every stream, because it ran after the record was removed (2026-11-13)

The instrument from §4.341 read **26 570 retirements, every one younger than 100 ms** in one soak — and that was
the instrument: the line was placed after `stream_opened.remove(&stream)`, so the age lookup found nothing and
`map_or(0, …)` reported zero for every stream. Fixed by taking the age first (`f59f86c` then this).

**Two lessons, both already in this record's mouth.** A log line placed after the state it reads is a line that
reads nothing — the same shape as §4.329's `grep` matching the wrong field, and the third instrument in this line
that had to be corrected after one run. The habit that would have caught it: print the field and read one line of
the output before running a twenty-minute soak.

**What the run did establish, regardless**: 80 selector timeouts (47 + 33) against 26 570 retirements, so retirements
are common — as common as channels — and the question is their *age*, which this round's line could not answer and
the fixed one can.

### 4.341 Both new lines count repairs, and the server re-creates the same stream id four times (2026-11-13)

The join §4.340 asked for, done on p29's round 0, shows something the lines themselves got wrong:

| instrument | per stream id |
|---|---|
| `mhd first packet for an unknown stream` (server) | `999` **4×**, `997` 4×, `995` 4× … |
| `mhd first byte of a stream sent` (client) | `9159` **13×**, `8427` 13×, `8429` 8× … |
| `mhd accept: reading the selector` (server) | `821` 5×, `2849` 5×, `279` 5× |

**Both lines fire on any packet at offset zero, repairs included**, so neither is a per-stream event: a range that
is re-sent logs again. That is the first correction — the counts are inflated and must not be read as "streams".

**The second correction is the interesting one**: the *server* creates the same stream id several times, so a
stream that exists is being **removed and re-created**. That is possible only if something retires it while the
peer still has packets for it, and the peer's later packet (a repair of offset 0, or a continuation) then opens a
fresh, empty state — whose reader waits for a selector that the discarded state had already consumed.

**That is a coherent explanation of every observation in this line**: the creating packet carried the selector
(§4.339), no reader ever parks with bytes held (§4.340), the pairing sees nothing arrive, and the timeout is ten
seconds because the byte went to a state that no longer exists.

**Next, and it is one flag**: log both lines **once per stream** (a `HashSet` in the stats path), and add a line
when a stream with an accept task in flight is retired. That says whether the re-creation is the cause and what
retires the stream.

### 4.340 The reader does not park with data in hand, and both ends of the join are now on the wire (2026-11-13)

§4.339's instrument, on a reproducing campaign: **zero** `mhd reader parked with bytes held` lines against 26
selector timeouts. So the reader is not blind to bytes its buffer holds — that hypothesis is refuted in one run.

What the run did add is the join: `mhd first packet for an unknown stream` (stream, number, offset, len) and
`mhd accept: reading the selector` (stream), which together say, for any stuck channel, whether the task that
waited was reading the stream a packet had created. The same campaign logged 18812 and 20122 accept-reads across
its two rounds against 21 and 20 timeouts, so the volume is enough to join a handful.

**Next**: for each timed-out stream, the two lines' order and the state between them. Nothing else is left — the
pool, the lane, the pairing, the open, the datagram, the transmit queue and the reader's own buffer are all
measured and excluded.

### 4.339 Every stream is created by a packet that carries the selector, and ninety-four reads of it still timed out (2026-11-13)

The two instruments paired on a reproducing campaign (one arm, two rounds):

| reading | round 0 | round 1 |
|---|---|---|
| `mhd first packet for an unknown stream` | 9 087 | 13 717 |
| `selector timed out` | 30 | 64 |
| wedges / timeouts | 2.5 (median of the two rounds) / 38.5 | |

**And every one of those creating packets carries the selector**, because the distribution of their offset and
length is:

| offset | len | count |
|---|---|---|
| 0 | **48** | 21 591 |
| 0 | 36 | 1 025 |
| 0 | **1** | 188 |

Byte zero of every one of them is the selector. So the byte is **in the stream's receive buffer** at the moment the
stream is created — `accept_stream` appends the payload right after inserting the state — and the accept task's
`read_u8` then waits ten seconds for it and gives up.

**That is not a lost datagram (as §4.338 said) and not a slow open: it is a reader that does not see bytes its own
buffer already holds.** The two candidates are a `poll_read` that returns `Pending` with data present, and an
`accept_stream`/`inbound` path that delivers a *different* (empty) `StreamState` than the one the bytes went into.

**The next instrument is one line in `poll_read`**: when it is about to park, say whether the stream it is parking on
has bytes buffered (`recv.held() > 0`). A parked reader with data in hand is the contradiction, and the line names
the stream so the state can be traced.

### 4.338 The dropped pairings are 32 selector timeouts on the server, against a client that opened every channel fast (2026-11-13)

The wedge round of §4.337 (one arm, two rounds), read on both ends:

| reading | value |
|---|---|
| client `channel open finished` | **19 783**, p50 37 µs, p99 163 µs, **max 2 819 µs** |
| server `budget expired … gathered=0` | **32** |
| server `mhd transport selector timed out` | **32** |
| server `unsealed_tags` | 0 |
| server write refusals per second | ~15 000 by credit, `opening=0` |

**The two 32s are the same events.** Each dropped pairing is a stream the server accepted and then waited ten
seconds for a selector byte that never came. So §4.333's "the server never saw the stream" is corrected: it sees the
stream — something creates it — and never receives the byte that names what it carries.

**And the client sent it.** All 19 783 opens finished, p99 163 µs: `open_us` spans the selector write *and* the
prologue write, so every one of those channels was written in full and quickly.

**So one packet per stuck stream is lost between a client that wrote it and a server that waited for it** — on a
loopback path with no loss, no rejection counter non-zero, and the client's transmit queue measured at ≤44 ms
(§4.333). That is where this line stands, and it is a narrower place than it has been: not the pool, not the lane,
not the pairing, not the open — **one datagram**, thirty-two times in twenty minutes, only in campaigns that start
the tool more than once.

### 4.337 One arm and two rounds also wedges: what triggers it is a campaign with more than one instance (2026-11-13)

The discriminator §4.336 left open, run as one arm and **two rounds**:

| campaign | instances started | wedges | `wedge_max_s` | timeouts | dropped visitors |
|---|---|---|---|---|---|
| p23, p24 | **one** (one round) | **0 / 0** | 0.0 | 0 / 0 | **0** |
| p26 | one arm, **two rounds** | **1** | **5.005** | 7 | 4 (all in round 0) |
| p17–p25 | two arms, one round | 3–10 | 10–175 | 16–47 | 10–91 |

**So the trigger is not "a second arm" — it is "a campaign that starts the tool more than once".** One instance in
one round is clean, twice over (§4.335); one arm over two rounds wedges; two arms in one round wedge. The control
arm (§4.336) is immune because it starts no tool.

**That is as far as this line can go inside the plan.** Thirteen hypotheses are now refuted by measurement — the
pairing budget, the listener, the backlog, pool saturation, the lane's stream ceiling (a `grep` artefact), lane
death, the build, the transmit queue, the write wake, the sealed refusal, the out-of-order initiation, the second
arm, and the round's position — and every counter on both ends reads normally on the failing arm except the
failures themselves.

**What the record establishes, and what it does not:**

- **established**: with a single instance in a single round the product carries a twenty-minute soak with zero
  wedges, zero timeouts and zero dropped visitors, twice (§4.335); every campaign that starts the tool more than
  once produces a bad instance, and which one it is varies;
- **not established**: whether that is the tool (something an instance leaves on the host) or the harness (something
  a campaign leaves between instances). Nothing measured so far distinguishes them, and the distinguishing
  experiment is outside the bench's current vocabulary — two instances on **separate hosts**, or the same campaign
  with each instance's host state captured and compared.

**Two real fixes came out of this line and stayed**: the buffer-ceiling reserve for openings and small flights
(§4.331, dropped visitors halved) and the accept window for out-of-order initiations (§4.334). Both are covered by
tests. The thirteen refutations and the four withdrawals are on the record too.

### 4.336 The control arm never wedges while the product does, in the same round (2026-11-13)

§4.335's second experiment — two arms in one round, one of them a control with no tool in the path:

| arm | wedges | `wedge_max_s` | timeouts |
|---|---|---|---|
| **control** | **0** | 0.0 | 1 |
| product | **3** | 10.01 | 14 |

**So the round structure alone does not produce a wedge**: an arm can share a round with another and stay clean.
What wedges is the product arm — but only when it is not alone:

| shape | product arm | notes |
|---|---|---|
| one arm (§4.335) | 0 / 0 | two runs, forty minutes |
| product + twin | 3–10 or 0, alternating | §4.317–§4.334 |
| product + control | **3** | this run |

**That is a narrow and specific pattern**: the product is clean alone, clean as one of two, and wedges as the
other of two — with which one alternating. The control never wedges.

**Two things follow.** The gate `wedge_count = 0` is not reproducible for the product whenever a round carries a
second arm, and the product is clean in the single-instance shape a deployment actually runs. And the mechanism is
still unknown: it is not the build (§4.319), not the harness alone (this run), not any of the ten refuted
hypotheses, and it needs a second arm in the round to appear at all.

**What a round does between arms is the only thing left to read**: the topology is torn down and rebuilt per arm,
and the soak's own timeline changes the path (clean → loss1 → rtt100 → loss5 → clean) *inside* each arm. If any of
that state is host-level rather than namespace-level, the first arm's `loss5` could still be shaping something the
second arm uses — which would explain "clean alone, one of two wedges, control immune" only if the tool's own
send path is the amplifier, and that is the next question rather than a conclusion.

### 4.335 A single arm never wedges: the defect needs two instances on one host (2026-11-13)

§4.334's pre-registered experiment, run twice:

| run | arms | wedges | `wedge_max_s` | timeouts | dropped visitors |
|---|---|---|---|---|---|
| p23 | **one** | **0** | 0.0 | **0** | **0** |
| p24 | **one** | **0** | 0.0 | **0** | **0** |
| every two-arm run (§4.317–§4.334) | two | 3–10 on one arm | 10–175 s | 16–47 | 10–91 |

**Forty minutes of soak with one instance produce nothing.** Every two-arm run produces a bad arm, and which arm it
is inverts between runs.

**So the defect as measured is a two-instance effect on one host, not a single-deployment defect.** That is not a
reprieve for the product — it is a statement about the instrument — and this record has one precedent already
(§4.329, a `grep` artefact that survived four entries). The bench runs two instances per round on one host, each
with its own namespaces, and something in that arrangement breaks one of them: the first-arm/second-arm order is
*not* the pattern (the bad arm was the first in §4.321 and the second in §4.335), so it is neither "the second one
inherits the first's state" nor the build.

**What this means for the finalisation, stated plainly:** the plan's gate is `wedge_count = 0`, and a *single*
deployment now reads 0 in two consecutive twenty-minute soaks. The gate as written is measured through a two-arm
harness that has a defect of its own, so it cannot be met until that harness defect is understood — and the honest
record is that the product's own numbers are clean while the instrument is not.

**The next experiment is the instrument's**: two arms whose *conditions differ* (one `clean`, one `loss1`) in one
run, and two arms that never share a round's host state (separate `--work` roots are already given; the question is
the topology). If the wedge follows the *pairing* rather than either arm, the harness is the defect; if it follows
one condition, it is the path.

### 4.334 The accept window lands and the phenomenon does not move; ten hypotheses are now on record (2026-11-13)

`0c66d13` accepts an initiation that arrives out of order (the peer allocates ids from several tasks at once), which
is a real defect it fixes and a test pins. The soak afterwards:

| arm | wedges | `wedge_max_s` | timeouts | dropped visitors |
|---|---|---|---|---|
| product | 0 | 0.0 | 7 | 12 |
| twin | 4 | 80.08 | 47 | 66 |

**The phenomenon moved to the other arm and stayed the same size.** That is the fourth run in a row where the
counts invert between two arms of one binary, and it now has ten refuted hypotheses behind it: pairing budget
(§4.308), listener and backlog (§4.309), pool saturation (§4.322), lane stream ceiling (§4.329 — a `grep`
artefact), lane death (§4.320), the build (§4.319), the transmit queue (§4.332), the write wake (§4.332), the
receive-side sealed refusal (§4.333) and now the out-of-order initiation.

**Two fixes were real and stayed**: the buffer-ceiling reserve halved the dropped visitors (§4.331: 24 → 10,
47 → 12), and the accept window closes a genuine ordering hole. Neither moves the wedge, which means the wedge is
not any of the ten.

**What the record can now say with confidence, because every run says it**: the bad arm's *fresh dials* are
refused 10–90 times in twenty minutes; the good arm has near zero; which arm is bad inverts between runs of the
same binary; and no counter on either end — pool, lane, connection, pairing, refusal, retransmission, credit,
window, buffer — reads anything unusual on the bad arm except the failures themselves.

**That combination is what an experiment outside the product would explain**, and it is the next step rather than
another hypothesis: run the soak with **one arm only**, several times. If a lone arm never wedges, the mechanism
is the interaction between two sequential arms on one host (the second arm inheriting the first's shaper or
namespace state); if a lone arm does wedge, it is the host at that moment and neither arm nor build.

### 4.333 The selector leaves within 44 ms and the server never sees the stream (2026-11-13)

The first-byte instrument answers the last branch, and the answer is neither of the two the record expected.

Two soaks of the same build, one clean and one in trouble:

| run | arm | wedges | timeouts | dropped visitors | first-byte `queued_ms` |
|---|---|---|---|---|---|
| p20 | product | 0 | 0 | — | p99 0, max 51 |
| p20 | twin | 0 | 0 | — | — |
| p21 | **product** | **10** | **43** | **55** | **n = 12 108, p99 0, max 44** |
| p21 | twin | 0 | 0 | 0 | — |

**On the arm with ten wedges and fifty-five dropped visitors, no stream's first byte waited more than 44 ms for the
wire.** The selector is not stuck in the transmit queue, so the packet leaves promptly — and the server still has no
record of the stream: its log carries the pairing's request and its expiry, and nothing about a channel arriving.

**That rules out the transmit queue and leaves the receive path for a packet naming an unknown stream.** The two
receive-side refusals this record knows are both counted and both read **zero** on the failing arm: no
`mhd sealed packet refused` (a packet on a lane whose root this end does not hold), and `OverWindow` cannot apply
to a fresh stream because the check treats an unknown id as a small reader (§4.310's reserve).

**So the next place is one function**: where the server's lane turns a first packet into an accept — `Conn`'s
`accept_stream` and the `inbound` queue the pump drains at `pump.rs:1384`. The question is whether the packet is
dropped somewhere between the lane's decode and that queue, and the counters already exist to say which branch:
the lane's `refus=`/rejected tallies were printed every second on the failing arm and no rejection class was
non-zero.

**The two p20/p21 runs are the same build**, so the 0/0 was a lucky run of a defect that is present: the arm-level
alternation the record has seen since §4.319 is what decides it, and this round's new evidence is that the failing
arm's packets leave on time and vanish after the wire.

### 4.332 The hung open never parks in its write, so the selector byte never leaves the queue (2026-11-13)

The parking instrument (`b4b6661`) answers the branch question in one run:

| arm | first-park lines | dropped visitors | wedges |
|---|---|---|---|
| molehill | **0** | 91 | 6 |
| molehill±aa | **0** | 11 | 4 |

**Not one stream writer parked.** So a hung open is *not* blocked in `poll_write`: the selector byte was accepted
into the buffer immediately (which is what `write_all` returning fast means), and what never happened is the
packet leaving the queue. That excludes the write wake and leaves the open's acknowledgement wait — `read_ack`
after the hello — as the only await a hung open can be sitting in.

**And it explains the shape of the numbers.** `open_us` reads 24 µs at the median because the write path is fast;
the drops are the tail where the *packet* sat behind bulk in the lane's transmit queue and the server never saw the
stream, so its ack never came. The pump's own admission is not re-checked at transmit time — `transmit_stream`
sends what `write` accepted — so the question is why a one-packet stream is not picked promptly while four bulk
streams are running.

**The next instrument is one line in the transmit path**: log the first transmitted byte of a stream (offset 0 of
a stream whose base is 0), so a hung open says whether its selector ever left, and how long after the write. That
separates "the queue never picked it" from "it left and the ack was lost" — and it is the last branch left.

### 4.331 The dropped visitors are a channel open that starts and never finishes (2026-11-13)

The failure path, read end to end on one group (`7355`, one of the ten the soak dropped):

| stamp | what |
|---|---|
| server `ask_ms` · `channel request sent` | 07:25:00.366655 / .366679 |
| client `channel request read` | .366735 — **56 µs later** |
| client `mhd channel open started` | .366752 — `queued_us=1` |
| server `budget expired … gathered=0 waited_ms=5000` | 07:25:05.367491 |
| client `channel open finished` for this group | **absent** |

**So the control hop is 56 µs and the client begins the open immediately — and the open never returns.** The channel
is never created, so nothing can arrive, so the pairing expires and the visitor is dropped. The whole defect is one
blocked `open_stream` on the client.

**One of the three bounds is now covered and it helped.** The opening reserve existed for the congestion window and
(for §4.310) the peer's credit; the buffer ceiling `MAX_BUFFERED - buffered` had no reserve, and a bulk stream
whose reader is slow can hold the lane's whole buffer. `4fcec9b` gives openings and small flights
`SMALL_STREAM_RESERVE` of that ceiling too — `MAX_BUFFERED` is two windows, so the second absorbs it. Measured on
the same soak: **dropped visitors 24 → 10 and 47 → 12**, hours of run unchanged otherwise.

**It is not the whole defect**: `wedge_count` reads 5 / 5 with the fix, `rtt_timeout_count` 16 / 17, so the
remaining ten to twelve opens per run still hang.

**What that leaves, and it is now a short list of exactly two:**

1. the open's own **acknowledgement wait** — `skips_open_ack` needs the lane to be `registered`, and a lane the pool
   grew during the run may not be, in which case its first stream waits a round trip for an ack that the saturated
   path delivers late;
2. the **write wake** — the selector byte parks in `poll_write` and the pump's `wake_writers` may not reach it.

Both are one branch each, and the instrument that separates them is the existing `open_channel` phase stamps
(`lock_us`, the selector write's own wait, and `ack_us`) on the groups that hang.

### 4.330 The P5 verdict: the finalisation is not claimed, and here is exactly why (2026-11-12)

The plan's P5.6 clause has two outcomes and this record takes the second one. **"mhd 定型" is not written**, and
the reason is not a missing measurement but a measured defect that six entries failed to attribute.

**What is green, with the numbers this record produced:**

| gate | result |
|---|---|
| `just check` | fmt, machete, docs, ruff, pyright, selfcheck 812, clippy ×3, 124 mhd unit tests |
| `just interop` | 3 passed |
| `just l3-accept` | four PASS lines (no lane moves with `lend = false`, the valve refuses a surplus lane naming the cap, one claim over four lanes carries the same load, byte-exact on the lanes it got) |
| integrations | 22/22 three times on `mhd` and three times on `tcp` |
| striped sealed, twenty runs | 20/20 |
| soak drift | the product arm below its twin (6.52–16.6 vs 7.85–11.9 MiB/min across runs) |
| `capacity`, multi-round median | 4 bulk streams with a fresh interactive connection still inside the SLO (5 / 4 / 4; control 8) |

**What is not green, and what is known about it:**

| observation | evidence |
|---|---|
| A soak's interactive probe is refused for tens of seconds | `wedge_count` 3–9 across the last four runs, `rtt_timeout_count` 12–35, `wedge_max_s` up to 175 s |
| The refusal is a **fresh dial**, not a stalled stream | the established stream's own worst gap is 3.1 s over 7 322 samples (§4.321) |
| The pool is healthy while it happens | size 4 in all 946 reported seconds, zero placement waits, zero size changes (§4.322) |
| The lane is empty while it happens | 0–2 streams client-side, 1 server-side, the oldest a thousand seconds old and alive (§4.329) |
| No lane ever dies | `Expiry::Dead`, `mhd lane closed` and `closed the lane` all zero (§4.320) |
| It is not the build | two arms of the same binary both wedge; the counts invert between runs (§4.319, §4.329) |

**And what this record retracted on the way**, because a verdict that hides its own corrections is not evidence:
the pairing-budget explanation (§4.308), the listener/backlog explanation (§4.309), the queueing and repair-RTT
explanations for the interactive tail (§4.298, §4.303 — the second of which was replaced by a real fix), three
readings of the fin/retirement path (§4.326–§4.328) and the whole stream-ceiling theory (§4.329, a `grep`
artefact).

**What the carrier did gain, and each is measured**: a sealed channel no longer waits for an acknowledgement the
plain path had already dropped (a visitor's setup 400 → 200 ms on a 100 ms path; a channel open 200 213 → 24 µs);
a stream with a small flight keeps credit back from bulk and is judged on the path's own round trip (a
105-second stall removed; a 20 Mbit/s step's p99 4 946 → 1 605 and 2 391 → 215 ms); and the benchmark can now see
all three of those (a `step` cell with its own recovery metric, a timeout count split from the silence count, and
the lane's own stream table).

**The one step this record would take next** is the only place left that has never been read: the server's
`handle_data_channel`, at the seconds of a refused dial — which of its four waits (selector, hello, prologue,
enqueue) stalls while the pool and the lane are both idle.

### 4.329 The "56 streams at the ceiling" was a grep artefact: `backlog_streams`, not `streams` (2026-11-12)

The age instrument answers its own question and, in doing so, retracts four entries.

**The lane holds one stream.** With `streams=` printed as its own field:

| side | `streams=` | oldest |
|---|---|---|
| client, both arms | **0, 1 or 2** | ~1 000 s (the lane's own persistent stream, alive, not abandoned) |
| server, both arms | **1** | 0–201 ms |

**So no lane is anywhere near a ceiling, and nothing is leaking.** §4.323 ("both arms reach exactly 56 — the
ceiling"), §4.325 ("686 of 700 seconds at 56"), §4.326 ("streams that are never closed"), §4.327 and §4.328 all
read `grep -o "streams=[0-9]*"` from a log whose line also carries **`backlog_streams=`**. A substring match, not
a measurement: **`backlog_streams=56` is the number of streams with unread bytes**, and it was reported as if it
were the lane's stream count.

**That is four entries and one instrument built on a grep**, and the instrument (§4.328's age field) is what
exposed it within one run. The record keeps the correction rather than the story: nothing about stream ceilings,
slot leaks or TTL reclamation was ever measured.

**What the run does say, with the honest field names:**

| reading | molehill | twin |
|---|---|---|
| `wedge_count` | 3 | 9 |
| `wedge_max_s` | 15.015 | 15.015 |
| lane `streams=` (client/server) | 1–2 / 1 | 1–2 / 1 |

So the wedge is **not** a full lane, and its 15-second length is the same on both arms. The next question is the
one §4.321 raised and this detour delayed: a fresh dial refused while the established stream answers, with the
pool healthy (size 4, no placement wait) and the lane holding one stream.

### 4.328 `settle_finished` does run on every acknowledgement, so reading is exhausted and the streams need an age (2026-11-12)

§4.327's hypothesis is refuted by one line: `settle_finished()` sits at the end of the acknowledgement handler, not
in a byte-specific branch, so the acknowledgement of a fin-only packet does reach it. `settle` therefore runs after
the fin is queued **and** after the handle's drop set `abandoned`, and `done` removes the stream.

**So every path this record can read says the stream is removed, and the measurement says it is not.** Three
readings have now been withdrawn in this thread (§4.326 closed, §4.327 refuted), which is the signal to stop
reading and start measuring the thing itself:

**the ages of the streams resident when a lane sits at 56.** Not their count — `streams=` already gives that — but
how long each has been in the table, which separates the three populations that all look identical from the
window line:

1. **young** (seconds): the churn wave, which is normal and self-limiting;
2. **old and abandoned** (minutes): the ones a retirement path should have taken — and their age says which path
   last touched them;
3. **old and alive**: sessions the bench never closed, which are not a defect at all.

**That is a small instrument and it is the next round's work**: on the window line, the age of the oldest stream
in the table (and its `abandoned`/`fin_sent` flags), printed beside `streams=`. With one soak's output the three
populations separate by inspection, and the fix is whichever one dominates.

**No code change this round, deliberately.** A fourth guessed patch to the retirement path, written against a
measurement that has refused three readings, is how a working close path gets broken.

### 4.327 The forwarding side does close its streams, so the question is whether a fin's acknowledgement ever settles one (2026-11-12)

§4.326 said the 56 were never closed. Reading the forwarding side says otherwise: the send direction ends with
`sender.finish()`, which shuts down **every stripe's write side** (`StreamIo::poll_shutdown` → `Conn::finish`),
and the group's tasks own those handles, so dropping them runs `Drop for StreamIo` → `close_stream`. Both halves of
the close are therefore invoked on the server and on the client for every churn connection.

**So §4.326's conclusion is withdrawn: the streams are closed.** What follows from that is narrower and testable:
they are closed and **not removed**, which puts the whole question on one transition — whether the acknowledgement
of a **fin-only packet** reaches `settle_finished`.

**Why that is the likely gap.** `done = abandoned && fin_sent && unacked == 0` counts *bytes* (`SendBuf::unacked`),
and a fin-only packet carries none: by that arithmetic a stream is "settled" the moment its fin is queued, on the
next `settle` — but `settle_finished` runs from the **byte** acknowledgement path, and a fin-only packet's
acknowledgement may not enter it at all. If it does not, nothing calls `settle` again after the fin is queued, and
the stream stays in the table with `abandoned` true, `fin_sent` true and nothing outstanding — which is exactly a
stream that `reap_abandoned` also skips, because its predicate requires `send.held() > 0`.

**The next check is one line of reading**: where `settle_finished` is called from, and whether an acknowledgement
of a packet with no bytes passes through it. If it does not, the fix is to call `settle_finished` on every
acknowledgement (or to let `reap_abandoned` also take streams whose `unacked == 0`), and the ceiling stops
filling.

### 4.326 The retirement machinery is sound, so the 56 are streams that are never closed at all (2026-11-12)

§4.325's question, answered by reading the paths rather than guessing at them:

| path | what it does |
|---|---|
| `close_stream` | marks `abandoned`, discards the receive half, sets `local_fin`, calls `settle` |
| `settle` | queues a fin when nothing is unacknowledged, and **removes the stream** when `abandoned && fin_sent && unacked == 0` |
| `settle_finished` | runs after every acknowledgement, so a stream whose last byte is acked is settled |
| `reap_abandoned` | after `ABANDON_HOLD` (30 s), removes abandoned streams that still **hold** bytes |

So a stream that is closed *is* retired, promptly and on the acknowledgement that empties it. The machinery has no
hole a churn connection could fall through.

**Which leaves one conclusion: the 56 streams are never closed.** Nothing on the server calls `close_stream` for
them — the forwarding task for each channel is still parked, its visitor socket has seen EOF or been reset, and
nothing has told the tunnel stream that its visitor is gone.

**That is exactly the population §4.324 said had no counter**, and it is on the *forwarding* side, not in the
carrier: the carrier's job is to retire what it is told to retire, and it does.

**So the fix is a forwarding-loop rule, and it is small**: when a visitor socket reaches EOF or error, close the
tunnel stream (which the carrier then retires in one round trip). The carrier's own retirement is already correct
and needs no change.

**And it explains every number in this investigation**: 686 of 700 seconds at exactly 56 (§4.325), the monotonic
climb, the 10 s and 175 s wedges (the ceiling, reached at different times), the pool's static size, and the fact
that a fresh dial — which needs a new channel — is refused while every established stream keeps working.

### 4.325 The ceiling is not a policy question: the lane never releases a stream at all (2026-11-12)

The failing arm's stream count over the whole soak, one sample a second:

| `streams=` | 44 | 46 | 47 | 49 | 53 | 54 | 55 | **56** |
|---|---|---|---|---|---|---|---|---|
| window lines | 1 | 1 | 1 | 2 | 1 | 1 | 3 | **686** |

**It climbs once and never comes down.** Six hundred and eighty-six of about seven hundred seconds read exactly 56,
so this is not a lane that fills and drains under churn — it is a lane that fills and stops releasing anything for
the rest of the run.

**That changes what the fix is.** §4.324 argued the reclamation rule needs a policy (which streams are safe to
reclaim), and that a silence-based rule would break idle connections. If streams were retiring at all under churn
— sixteen connections a second for twenty minutes — the count would oscillate; it does not, so the question is not
"which stream may we reclaim" but **"why is a stream whose visitor closed never retired"**.

**The retirement paths this file has, and why each misses a churn connection:**

1. `Drop for StreamIo` → `close_stream`, which sends a reset and retires locally. This is the path a churn
   connection's channel should take, and the count says it does not fire — or fires without the entry leaving the
   table;
2. the peer's acknowledgement of the last byte, which a reset does not produce;
3. `LOST_HOLD`'s reap, which forgets a *lost packet's record*, not a stream.

**So the next check is one query in the code**: whether a stream closed by `close_stream` is removed from
`self.streams` when there is nothing unacknowledged, or only marked and left for a later pass that never comes.
That is a `streams` table with an entry that outlives its handle, which would also explain §4.306's 48-byte
holders — the same entry shape, seen from the other end.

### 4.324 Why the reclamation fix is not landed yet: the local rule cannot tell an idle visitor from a dead one (2026-11-12)

§4.323 names two candidate fixes. The safer general one — *reclaim a stream whose peer has gone silent for its own
retirement budget* — has a failure mode this record cannot afford: a legitimate idle connection (an SSH session,
a database pool member, a visitor waiting for a slow backend) is indistinguishable from a dead one by silence
alone. A lane that reclaims those would break exactly the long-lived connections a reverse proxy exists to carry,
and it would do so silently, at a thirty-second scale.

**What the record does have is the rule the carrier already uses, and its shape is the reason the leak exists**:
a stream retires when *this* end's handle is dropped (`Drop for StreamIo` → `close_stream`) or when the peer's
acknowledgement of its last byte arrives. Both are statements about the local end. A channel whose visitor
vanished is neither: its local forwarder is parked in a read, its handle is alive, and nothing on this end knows
the visitor is gone.

**So the fix belongs one layer up, in the pool, and needs one number the record does not have**: of the 56
streams resident when a lane is full, how many are paired to a live visitor, how many are unpaired channels, and
how many have a paired visitor whose socket is closed. The pool already knows the first two (`streams`,
`pending`, `pinned` in `pool-stats`); the third is the one that leaks, and measuring it is a server-side counter
(`channel streams whose visitor socket has seen EOF but whose tunnel stream is still open`), not a guess.

**Not landed, deliberately**: a reclamation rule written without that number would either miss the leak (if it
only reclaims what it can prove) or break idle connections (if it reclaims on silence alone). Both are worse than
the measured defect, and this record's own discipline says three failed guesses on one problem is where guessing
stops.

### 4.323 The lanes sit exactly on their stream ceiling, and that is the wedge (2026-11-12)

The instrument §4.322 asked for, on the soak that has both arms in trouble (3 and 6 wedges, 18 and 30 timeouts):

| arm | maximum `streams=` on any lane | wedges | timeouts |
|---|---|---|---|
| molehill | **56** | 3 | 18 |
| molehill~b | **56** | 6 | 30 |

**Both arms reach exactly 56 — the lane's stream ceiling and not a byte more.** That is the refusal §4.322 saw
without a placement wait: an open past the ceiling is refused inside `open_stream`, so the pool never waits, never
grows and never changes size; its own instruments are all honest and all unrelated.

**So the wedge is a capacity leak, not a carrier defect.** Streams accumulate on the four lanes until each holds
its ceiling, and then a visitor's dial is refused until enough of them retire — which is minutes, because what
retires a stream is a TTL, and what should have retired them is the visitor's own end. Two populations are known
to outlive their visitor in this record:

1. **the abandoned channels of §4.306** — 48 bytes of hello, no reader, waiting for the TTL;
2. **a churn connection's stream** whose reset was never answered, so the lane keeps the slot.

**And it explains every mystery in this investigation**: the arm-level alternation (§4.317–§4.320, whichever
arm's lanes filled first), the 10-second and 175-second lengths (the TTL's granularity, not a path property), the
"no lane closed" (§4.320: the lanes are alive and full), the pool's static size (§4.322), and the fact that
established streams kept answering perfectly while fresh dials were refused (§4.321).

**The fix is one of the two, and both are pool-protocol work rather than carrier work**: retire an abandoned
channel when its pairing gives up, or have the lane reclaim a stream whose peer has gone silent for its own
retirement budget. The second is the safer general rule, because it also covers the churn population that no
pairing owns.

### 4.322 The pool was healthy the whole time: size 4, no placement wait, no churn (2026-11-12)

The pool's own instruments, from the same arm and run that refused 35 fresh connects:

| reading | value |
|---|---|
| `mhd pool placement` lines (`place_us` ≥ 1 ms) | **0** |
| `pool-stats` lines | 1 089 |
| pool `size=` | **4 in all 946 reported seconds** |
| size-change events (`+repair`, `-dead`) | **none** |

So the pool never grew, never shrank, never repaired, and never made a placement wait. Yet the visitor's dial was
refused 35 times across three minutes, and the established streams answered throughout (§4.321).

**That leaves one resource the visitor's channel needs and none of these instruments watch: the lanes' stream
ceiling.** A pool of four tunnels may carry `4 × 56` concurrent streams; a soak runs a churn series opening
sixteen connections a second for twenty minutes alongside the interactive stream, and a stream that outlives its
visitor — or a channel that is never retired because its pairing was abandoned (§4.306's 48-byte holders) — counts
against that ceiling. When it is reached, an open is refused **without a placement wait**, which is exactly what
these numbers show: `OpenError::Refused`, not `AtCapacity` after a wait, and not a pool that tried to grow.

**The 175-second recovery fits the same resource**: a ceiling frees when enough streams retire, and the TTL that
retires them is minutes, not seconds.

**What would settle it** is one number the window line already has — `backlog_streams`/`streams` per lane — read
at the seconds of the refusal against the lane's ceiling. That is the next round's single query, and if it shows
the ceiling reached, the fix is a pool that counts a channel's own lifetime rather than its visitor's (the
abandoned-pairing holders of §4.306 are exactly such channels).

### 4.321 The 175-second wedge is a fresh connection refused, not a stalled stream (2026-11-12)

The failing arm's series split in two when read carefully, and the split is the answer:

| series | result |
|---|---|
| successful round trips (`rtt_ms`) | **7 322 samples, longest gap 3.1 s** |
| failures (`error`) | 35, from +0 to +170 s, a run of **175 s** |

**The established interactive stream never stopped**: its own worst gap is three seconds. What failed, 35 times
over three minutes, is the probe's **dial loop** — the part that opens a *fresh* connection each time. So the
"wedge" the gate counts is a pool or listener that refuses new arrivals for minutes while every established
stream keeps answering.

**That also explains the alternation across arms** (§4.317–§4.320): fresh-connection supply is a per-instance
pool property, so whichever arm's pool is starved loses its dial loop and reads as a wedge, while its twin —
whose pool happened to keep a channel free — reads zero. The arm is not the cause; the pool is.

**And it dates the whole investigation back to the right place**: this is the same shape as §4.309's
`ConnectionRefusedError` and §4.306's ten-second selector timeouts — the pool's supply of channels, not the
carrier's stream path. The two carrier fixes landed since (credit reserve, small-record timer) were real and
measured, but they were applied to a symptom the gate was mis-attributing.

**Instrument fixed in the same commit**: `wedges()` now orders attempts by when each one **began**, not by where
the probe appended it to the file, because a failure is appended up to its own timeout after a success that began
later. The change does not move this run's result — recomputed in time order it still reads one 175-second run —
but it removes an artefact that could have.

**Next, and it is the pool's turn**: the channel supply under a soak. `mhd pool placement`'s `wait_us` and the
`unfed` counter over the same seconds decide whether the pool refused to grow, grew and lost the channels, or
never asked.

### 4.320 Four soaks, both arms, silences up to 175 seconds, and no lane ever closed (2026-11-12)

The stats-on run of the same two-product-arm shape adds the fourth observation and the pattern is now unambiguous:

| run | arms | `wedge_count` | `wedge_max_s` | timeouts |
|---|---|---|---|---|
| §4.317 | product, twin | 3 / 0 | 10.01 | 16 / 12 |
| §4.318 | product, twin | 0 / 4 | 10.01 | 0 / 16 |
| §4.319 | **two product arms** | 0 / 8 | 25.02 | 1 / 31 |
| §4.320 | **two product arms** | **9 / 1** | **25.02 / 175.175** | 24 / 35 |

**Every run has at least one arm in trouble, and the arm alternates.** Across four runs the silences hit the
product arm twice, the twin twice, and in the two-arm runs both arms once each. **175 seconds** is the longest
recorded, and it is not an outlier of the metric: the same run's other arm had nine silences of its own.

**And no lane closed in either arm** — `Expiry::Dead`, `mhd lane closed` and `closed the lane` all read zero in
both client logs. So the lane stays up, the session stays up, and the *stream* stops delivering for tens of
seconds. That rules out every lane-death path this record has: the dead-link timer, the pool rebuilding a lane,
the handshake, the carrier handover.

**What is left is the forwarding path between a live lane and a live visitor**: a stream whose bytes are in the
lane's buffer and not reaching the reader, or a reader that is not being woken. The pump wakes readers on every
pass (§4.306's neighbour), so a *missed wake* is the first candidate; the second is the terminal `ready_ms`
chain — a stream whose frontier is stuck behind a hole nothing repairs.

**This is now the single defect that stands between this carrier and its plan's acceptance**, and it is measured
four times with the same instrument: one arm in two, silences of 10–175 s, no lane death, no loss required.

### 4.319 Two product arms, one binary: one clean, one collapsed for 25 seconds (2026-11-12)

The experiment §4.318 asked for — two arms of the **same** build and no twin, so the per-arm rate is measured
rather than inferred:

| arm | `wedge_count` | `wedge_max_s` | `rtt_timeout_count` | drift |
|---|---|---|---|---|
| molehill | **0** | 0.0 | **1** | 6.75 MiB/min |
| molehill~b (same binary) | **8** | **25.024** | **31** | 11.53 |

**One arm answered everything for twenty minutes and timed out once. The other spent eight stretches silent,
the longest 25 seconds, with 31 timeouts.** Same binary, same host, same schedule, same pool width: the only
difference is which processes and namespaces it got.

**So the wedge is not "whichever arm draws it" (§4.318) — it is "one instance in two collapses", and it collapses
hard.** Eight silences and a 25-second maximum is not a jitter in a bench: it is a lane or a pool that stops
forwarding an interactive stream and takes tens of seconds to come back.

**That is §4.181's bistable collapse, measured again with a sharper instrument.** The earlier record described
one instance of a pair going wrong while its twin stayed healthy and could not reproduce it on demand; this one
reproduces it in one run of two, with the split metric saying exactly what it looks like (eight silences, not
"a wedge").

**What it means for finalisation**: `wedge_count = 0` is not a gate this carrier can pass while half its
instances collapse. The honest statement is the one the plan's §6 allows: **the finalisation is not claimed, and
the reason is measured** — a bistable, instance-level collapse in the interactive path, ~1 in 2, worst silence
25 s.

**What would fix it is a different investigation from the two already closed** (credit starvation, the timer
ladder): both were per-message paths, and this is per-instance. The next instrument is instance-level, not
message-level: the two arms' own window lines side by side for the same seconds, above all the lane's
`closed`/`Expiry::Dead` transitions and the pool's size timeline, which are the only places an instance can
differ from another running identical code.

### 4.318 The wedge lands on whichever arm draws it, so it is not the product's (2026-11-12)

The stats-on soak (same binary, product arm and its twin) reads:

| run | product arm | twin |
|---|---|---|
| §4.317 | **wedge 3**, 16 timeouts | wedge 0, 12 timeouts |
| §4.318 | **wedge 0**, 0 timeouts | **wedge 4**, 16 timeouts |

**The two runs invert.** Same binary, same pool, same host, same schedule — and the wedges sit on one arm in one
run and on the other arm in the next, three or four at a time. That is not a product property: an arm cannot be
the cause of a failure that lands on its twin in the next run and on it in this one.

**What it is, then**: an intermittent event that attaches to *an arm* rather than to the build — the same shape the
first soak showed (§4.294: `wedge_count` 2 on one arm, 0 on the other, and 1 / 0 / 0 across later campaigns). The
product's own rate is the sum over both arms, about **three to four paired timeouts per twenty minutes**, and a
single run reads 0 or 3 depending on which arm drew them.

**Consequences, in order of certainty:**

1. **`wedge_count` on one arm is not a product verdict** and never was: the plan's gate as written would pass a
   broken build that happened to draw the clean arm, and fail a healthy one that drew the other. This is the same
   error the model's own `--aa` discipline exists to prevent, one level up: a single arm is not a measurement of a
   difference when the same code runs both.
2. **The stats run caught nothing to attribute**, because the arm that carried the wedges was the twin and its
   window lines are as available — but the events are two *paired* timeouts, and neither arm's counters around
   them said anything distinctive in a first pass.
3. **The gate the plan should have written** is "the two arms' wedge counts are equal within their own noise, and
   both are zero", not "the product arm's is zero". Nothing in this record can claim zero yet — the shared rate is
   three to four — but the *attribution* to the product is now unsupported by its own A/A.

**Recorded rather than resolved.** What would settle it is an experiment the plan does not have: run the soak
with **two product arms and no twin** (or three), so the event's per-arm rate is measured directly instead of
being inferred from one arm's worth of events per run.

### 4.317 The split metric shows what the wedge was hiding: 16 timeouts against the twin's 12 (2026-11-12)

With `wedge_count` counting only real silences (two or more consecutive failures) and `rtt_timeout_count` holding
the single ones, the same soak reads:

| arm | `wedge_count` | `wedge_max_s` | `rtt_timeout_count` | drift |
|---|---|---|---|---|
| molehill | **3** | 10.01 | **16** | 6.90 MiB/min |
| molehill twin | 0 | 0.0 | 12 | 12.12 |

**Two things at once, and the second is the more useful.**

1. **The product arm has three multi-attempt silences and its twin none.** The earlier single-wedge runs were the
   luckier ones; the gate fails harder than it looked, not less.
2. **Both arms time out.** Sixteen against twelve over twenty minutes is inside what sixteen events can resolve,
   so a request that reaches the probe's ten-second timeout is **not** product-specific — it happens to the twin
   too, which has no tool in its path beyond the same pool. What the product adds is that its timeouts sometimes
   come **in pairs**, which is what the silence counts.

**That reframes the gate's meaning a second time.** `rtt_timeout_count` is the axis that separates the arms
weakly (16 vs 12); `wedge_count` is the one that separates them clearly (3 vs 0), and it is a *pairing* of
failures rather than a slow request. A pair of consecutive failures on a serial probe is two requests in a row
that each waited ten seconds: the first one's timeout is where the second one starts.

**So the residue is: three times in twenty minutes, two interactive requests in a row each waited the probe's
full ten seconds.** That is a failure of the stream or the pairing to recover between two attempts — not a single
slow answer, and not the credit frontier (which is now reserved on both ends).

**Not attributed in this round.** The instrument that decides it is the product's own stream-level state at
those two attempts: the window line's `ready_ms`/`refus`/`retransmits` for that stream, read from a stats-on run
of the same soak — which is what the next round runs.

### 4.316 The frontier reserve lands, the soak's one wedge stays, and it is exactly the probe's timeout (2026-11-12)

`SMALL_STREAM_RESERVE` now works on both ends: the sender may spend it past a frozen frontier and the receiver
accepts exactly that much for a stream whose own holdings are small (`4f4562b`, one test pinning the shape — a
frozen credit admits a small request and still refuses bulk). Unit and integration suites are green at 124 and
22.

**And the soak's gate still fails, unchanged**: `wedge_count` **1** on the product arm, 0 on its twin, with
`wedge_max_s` **10.01** — the same 10.01 as both earlier runs.

**That constant is the finding.** A silence measured at 10.01 s in one run, 10.01 in the last and 10.01 now is not
a stall whose length varies with the path; it is the probe's own request timeout. The cell counts a gap of more
than ten seconds, so **one request that exceeded the probe's timeout appears as a wedge of 10.01 s**, and the
metric cannot tell that from a carrier that stopped for ten seconds.

**So the residue is: one interactive request slower than ten seconds, in twenty minutes, on the product arm.**
That is a real tail — the control-arm comparison earlier put the same cell's p99 at hundreds of milliseconds —
but it is one event, not a repeated stall, and the gate as written cannot say which.

**Next, and it is a bench change rather than a carrier one**: record the probe's own timeout in the run's method
(the interactive probe's per-request limit is a parameter of the measurement), and split the wedge metric into
"requests that exceeded the probe's timeout" and "the longest gap between successful round trips". With those two
numbers the gate means what the plan intends, and one request in twenty minutes stops being indistinguishable
from a ten-second outage.

### 4.315 Capacity at multi-round medians: four bulk streams with the SLO held (2026-11-12)

P5.4's gate, three measured rounds plus each arm's twin, `capacity` on a clean path, tunnel leg:

| arm | `capacity_streams` | median | headroom |
|---|---|---|---|
| control (no tool) | 8 / 8 / 8 | **8** | 0 % |
| molehill | 5 / 4 / 4 | **4** | 37.5 / 50 / 50 % |
| molehill twin | 5 / 7 / 2 | 5 | 12.5 / 50 / 75 % |

The control arm reaches the ramp's top in every round, which is what a path with no tool should do. The
product carries **four bulk streams** at the median before a fresh interactive connection breaks the SLO, and its
own twin spreads from two to seven across the same three rounds — so the cell resolves "four" only to within its
own noise, and the number is recorded as a median range rather than a point.

**This is the reading P5.4 asks for and the last of P5's gates that a run can answer.** What it does not settle is
whether the spread is the product's or the harness's: the twin is the same binary, so the seven-versus-two gap is
the cell's own variance, not a difference between builds.

### 4.314 The surviving wedge is receiver-side: a frozen credit leaves the sender's reserve nothing to spend (2026-11-12)

Reading the pump for the third path turns up the chain in its own comment, written when the wake was fixed: *"a
client reader holding a megabyte unread, its advertised credit therefore frozen, the server blocked on
`credit_blocked` with sixteen megabytes queued, the forwarding connections never finishing, and the pool filling
to its ceiling until it refuses a visitor."* That is the wedge's exact shape, and the wake fix did not remove
its cause.

**Why the credit reserve cannot help there.** `SMALL_STREAM_RESERVE` gives a small stream priority *inside the
sender's room*: bulk stops short, so `room` for a small stream is larger. But `room = credit.min(window)…`, and
when the peer's advertised **credit is zero** every stream's room is zero, small or not. The reserve is taken
from the writers' share of a budget the receiver has already withdrawn.

**And the receiver has the headroom for it.** `MAX_BUFFERED` is `2 × WINDOW`: a receiver whose credit is
exhausted still has a window's worth of buffer it is not advertising. The frames it would have to accept to use
it are refused today at one line — `offset + len > self.recv_credit` → `Rejected::OverWindow` — and an overrun
that is refused is worse than one that is not: it is never acknowledged, so the sender re-sends it and counts
ten unanswered retransmissions, which declares the **lane** dead (`HANDOFF-archive.md` §4.183's neighbour).

**The fix, pre-registered and not landed:**

1. the receiver accepts up to `recv_credit + SMALL_STREAM_RESERVE` **for a stream whose flight is small**, which
   its own `MAX_BUFFERED` headroom already covers, and counts those bytes so the acknowledgement's credit stays
   honest;
2. the sender spends that headroom only for the same predicate it already uses (`small_flight`), so bulk cannot
   reach it;
3. a wire-level test pins both halves: a full credit still refuses bulk's next packet and still accepts one
   small request, and the lane survives when the small request is answered.

**Why it is not in this round**: it changes the window contract on both ends at once — the one place where a
mismatched pair turns "no room" into "lane dead" — and this session is already carrying three landed changes to
that contract's neighbourhood.

### 4.313 P5's battery: every gate green except the one that matters (2026-11-12)

The finalisation gates the plan asks for, run on this tree (`8888b27` plus the soak's own binary
`95b0134e…`):

| gate | result |
|---|---|
| `just check` | **green** (fmt, machete, docs, ruff, pyright, selfcheck 808, clippy ×3, tests) |
| `just interop` | **3 passed** |
| `just l3-accept` | **four PASS lines**: no lane moves with `lend = false`, the valve refuses a surplus lane naming the cap, one claim over four lanes carries the same load, byte-exact on the lanes it got |
| integrations, `mhd` carrier, three runs | **22 / 22 / 22** |
| integrations, `tcp` carrier, three runs | **22 / 22 / 22** |
| striped sealed (`striped_data_channels`), twenty runs | **20/20** |
| soak, `wedge_count` | **1 on the product arm, 0 on its twin** — the plan's gate is `= 0`, so this **fails** |
| soak, drift | 7.80 vs 11.88 MiB/min (product below its twin), FDs −4.40 vs +0.02 per minute |

**The soak's wedge is the same intermittent stall the step cell still shows** (§4.312: one round of three
produced no interactive sample). Two mechanisms are fixed — connection credit and the lane's timeout ladder — and
a third survives at roughly one occurrence per soak, or one per three step rounds. It is not a release gate this
record can wave through: `wedge_count = 1` is exactly the number the plan says must be zero.

**So P5.6's condition is not met and "mhd 定型" is not written.** What the plan asked for is recorded here with
its numbers instead, which is the clause the plan itself provides for.

**What is left, in one line each:**

1. The surviving stall (§4.312): reproduce with stats on, read the lane's `Expiry::Dead` and the stream's own
   counters side by side, and fix the third starvation path.
2. `capacity` at multi-round medians (P5.4) — the one gate this round did not run.
3. `docs/internals.md` rewritten as the final algorithm and `docs/benchmarks.md`'s "where mhd wins" table
   re-derived from the two-arm readings — both are documentation of the state, and the state is not final while
   the stall is open.

### 4.312 The small-record timer halves the step's tail, and one stall survives (2026-11-12)

The per-record rule from §4.311 landed and the same cell measured again, three rounds, control beside it:

| arm | `rate20` p50 | `rate20` p99 | recovery |
|---|---|---|---|
| control | 384–387 ms | 502–507 ms | — |
| molehill, before | 161.7 / 442.4 / 483.5 | **162 / 4 946 / 2 391** | 10 / 13 / 15 ms |
| molehill, after | **314.2 / — / 180.7** | **1 605 / — / 215** | 42 / — / 48 |

Where the stage measured, the tail fell by **2–3×** (4 946 → 1 605; 2 391 → 215) and the median came down with
it. The control arm is unchanged across both runs, so the movement is the change and not the host.

**And one stall survives**: the middle round produced **no interactive sample at all** again, with the recovery
stage reporting 11 169 ms — the same shape as §4.307, now in one round of three instead of two of two. Two
mechanisms have been removed (credit starvation, the lane's timer ladder) and a third exists.

**What that rules out**: it is neither the connection's credit (the reserve keeps eight payloads for any stream
with a small flight) nor the timeout ladder (small records are now judged on the path's round trip). What is
left is per-stream **state** rather than per-stream budget: a stream whose prefix stalls has its repair gated by
the frontier rules (`has_repair`, `repair_at`, `stall_rescues` — all measured inert in §4.289), and a lane that
has declared the *connection* dead (`Expiry::Dead`) re-sends everything and closes streams, which the probe would
see as exactly this silence.

**Next**: reproduce the surviving round with stats on and read `Expiry::Dead`'s counter beside the lane's
`retransmits` and the stream's `repairs`, which is the one pair that separates "the lane died" from "one stream
stopped".

### 4.311 The step's remaining tail is the lane's timeout ladder, and the small-flight floor cannot see a stream (2026-11-12)

§4.310 left one acceptance failing: the step p99 is 2.4–4.9 s while the control arm's is 500 ms. Reading the
timer code says where the seconds come from, and it is arithmetic rather than a guess:

| piece | value on this cell |
|---|---|
| `loss_delay` = max(latest, smoothed) × 9/8 | 390 × 1.125 ≈ **439 ms** |
| the timer's backoff, up to 2¹⁰ | 439 → 878 → 1 756 → 3 512 ms |
| a p99 of 2.4–4.9 s | two to three backoff steps |

So a single interactive packet dropped at the shaper waits **two to three full timeout steps** before the timer
declares it lost and repairs it. The control arm has no timer, so it pays the queue and nothing else.

**And the carrier already has the rule that would fix it — it just cannot see the stream.** `arm()` computes
`small = self.live <= SMALL_FLIGHT_PACKETS || opening_lost` and gives a small flight the cheap 20 ms floor with
its backoff capped. But `live` counts **the lane's** packets, and a lane carrying four bulk streams at a
saturated shaper always has a wide flight, so the interactive packet inside it is treated as bulk for the whole
ladder. The predicate that now exists for the credit reserve (`small_flight`, §4.310) is exactly the missing
per-stream signal, and the recovery table's `Sent` records do not carry it.

**The fix, sized and pre-registered**: give `Sent` a `small` flag set from the same predicate at send time; let
`on_timeout` declare a small record lost after `max(latest, smoothed)` — no ×9/8, no backoff — and arm the lane's
timer from the earliest deadline among its records rather than from the oldest packet plus one rto. The
reordering argument that justifies the wide delay does not apply to a packet with nothing behind it, and the
storm it protects against needs a wide flight.

**Not landed in this round**: the change is inside the recovery engine's timer arithmetic, which is the one place
in this carrier where a wrong edit costs the whole flight, and the round is already carrying two landed changes.

### 4.310 The stall was credit starvation: a small-flight reserve removes it (2026-11-12)

The interactive probe's own series had the answer §4.307–§4.309 were guessing at, and it was not the listener:

| reading | value |
|---|---|
| `error` samples, all `ConnectionRefusedError` | 20, one **every five seconds** for the whole run |
| successful round trips | 20 a second, then **one 105-second silence starting at +32.7 s** |
| the silent window | begins exactly at the `rate20` boundary |
| fresh connections (the churn series) | **1 075 completed** across the same run, 20 errors |

So new visitors were arriving and being served the whole time; the *one long-lived* interactive stream stopped for 105 seconds. The refused connects were a background retry, not the fault.

**The cause is the connection's credit, not the path.** `OPEN_RESERVE` keeps eight payloads of every budget
for a stream that is *opening*, keyed on the bytes it has ever written. A chat stream that has carried megabytes
reads as bulk to that rule, so when one bulk stream with a blocked reader held the connection's whole credit, the
next request had nowhere to go — for 105 seconds, until the peer drained.

**The fix**: `SMALL_STREAM_RESERVE` keeps eight payloads of a bulk writer's budget back for any stream whose
**unacknowledged flight** is small (`SendBuf::unacked`, not lifetime bytes), taken inside the peer's credit like
the opening reserve so no frame overruns the advertised window. One test pins the case the old rule missed.

**Measured, three rounds, control beside it:**

| arm | `clean` p50 | `rate20` p50 | `rate20` p99 | `clean#2` p50 / p99 | recovery |
|---|---|---|---|---|---|
| control | 1.17–1.44 ms | 388–390 ms | 497–509 ms | 1.0–1.4 / 2.0–2.1 ms | 17–45 ms |
| molehill | 1.15–2.19 | **161.7 / 442.4 / 483.5** | 162 / 4 946 / 2 391 | 1.09–1.18 / 12–23 | **10 / 13 / 15 ms** |
| twin | 1.15–2.18 | 463.8 / 472.2 / **no sample** | 464 / 4 249 / — | 1.09–1.25 / 1.7–69 | 10 / 43 / — |

**The 105-second stall is gone**: every measured product round now carries interactive traffic through the step,
where two of two did not before. Recovery is **10–15 ms**, far inside the plan's ≤2×RTT (this cell's step RTT is
390 ms).

**What the acceptance still fails, honestly**: the plan's "step-period p99 ≤ 2× steady state" is not met — the
step p99 reads 2.4–4.9 s against a 12–24 ms clean p99, and against the control arm's 500 ms on the same step.
That tail is the next thing to price, and it is a different mechanism from the stall: a saturated 20 Mbit/s queue
with four bulk streams and one interactive flow, where the interactive flow now gets its bytes but waits behind
the queue.

### 4.309 The refused connects are not a dead listener either (2026-11-12)

§4.308 left the listener as the suspect. The same run's logs say it stayed up:

| reading | value |
|---|---|
| `Control channel established` | **6** — one per service, the initial set, no reconnect |
| `Listening at 10.10.0.254:2401` | **2** — the registration and the pool, the pair every service prints once |
| last log line of the whole run | the initial registration burst, nothing after |

So the control channel never churned, no listener was re-created, and the tool was **listening on the address the
probe dialed** throughout the stage in which the probe reported `ConnectionRefusedError` once every five seconds.
That closes §4.307's second candidate as well: it is neither the pairing budget nor the accept backlog, and
`tcp_abort_on_overflow` is 0 anyway (a full backlog would drop, not refuse).

**What is left is the path itself** — the visitor leg, or the name resolution between the probe's namespace and
the server's. A connect that is refused *instantly* reached something that answered with a reset, so the packet
went somewhere; either the visitor namespace lost the route to `10.10.0.254` and something on the way answered, or
the probe's own socket state is at fault. Neither is visible in either end's log, which is why every log-based
hypothesis has failed on this.

**The next instrument is outside the bench**: a dial loop in the visitor namespace, one `connect()` a second with
its errno and destination recorded, run while the tunnel leg steps to `rate20` — a hundred lines of Python and no
product change. It answers "did the packet go to the right place" directly, which is the one question the last
three rounds have guessed at.

### 4.308 The step stall is not the pairing budget: pairing reads 288–313 µs (2026-11-12)

§4.307 left two candidates. A stats-on run of the same cell kills the first one outright:

| reading | value |
|---|---|
| `paired_p50_us` | **288 / 292 / 303 / 313** |
| `paired_p99_us` | 30 344 / 39 050 / 52 720 / 57 260 |
| pairings that gave up (`unfed`, `budget expired`) | **0** |

Pairing is **microseconds**, a thousandfold below the 5 s budget, and nothing was shed. The constant budget is
not what stalls the interactive stream, so P4.1's first candidate consumer (a budget that follows the path)
has no defect to fix and is dropped rather than built.

**And the stall reproduced, intermittently, in the same cell**: one round measured `rate20` at p50 **513 ms** /
p99 564 ms — the control arm's shape (§4.307: 390 / 505) plus the tool's own share — while the other round
produced **no sample at all**, exactly as the first run did. The clean stage before it read p50 1.20–2.21 ms in
both rounds, and the recovery stage came back in **46 / 49 ms**.

**So the failure is at the visitor's edge, not in the pool**: connects are refused while pairing is fast and
nothing is shed. That leaves the listener's accept path — its backlog behaviour under a saturated shaper, or the
service's accept loop being stopped while a visitor waits. `tcp_abort_on_overflow` is what turns a full backlog
into the `ConnectionRefusedError` the probe logged, and it is one `sysctl` read away from being answered.

**Not attributed in this round.** The instrument that decides it is the server's own accepted-connection count
during the stage beside the probe's attempts per second; both are already in the logs, and the next run reads
them together.

### 4.307 The new step cell's first run: the interactive stream stops dead at `rate20` (2026-11-12)

The step cell exists to ask a question the sweep cannot (§4.306's neighbour): what happens when the path changes
*inside* one transfer. Its first run answers with a failure, which is what such a cell is for.

`clean` → `rate20` (fivefold cut) → `clean`, one interactive stream running across both boundaries, control arm
beside the product:

| arm | `clean` p50 / p99 | `rate20` p50 / p99 | `clean#2` p50 / p99 | `step_recovery_ms` |
|---|---|---|---|---|
| **control** | 0.98 / 2.1 ms | **390 / 505 ms** | 1.0 / 2.1 ms | 22 |
| molehill | 1.15 / 5.6 ms | **no sample** | 1.23 / **17.0** ms | **19** |
| molehill twin | 1.23 / 20.2 ms | **no sample** | 0.94 / 16.3 ms | **11 592** |

The control arm does what a 20 Mbit/s shaper should do — the interactive round trip sits at 390 ms because bulk
has filled the queue — and recovers instantly. The product's arm **produces no interactive sample at all for the
whole 30-second stage**, and the reason the report gives is *"all 2 interactive attempts failed in this stage"*:
two attempts, not six hundred.

**The probe's own log says how.** Its attempts per ten seconds run 200, 200, 200 while the path is clean, then
**57, then 2, 2, 2 …** from the moment the rate steps down — one request every five seconds, and the failures
are `ConnectionRefusedError` against the tool's exposed port. A sequential probe that waits five seconds per
request is a probe whose request never came back; a refused connect means the tool's listener was not accepting.

**Two candidate causes, both testable and neither assumed:**

1. **The pairing budget does not scale with the path.** `PAIR_WAIT_BUDGET` is a fixed 5 s and `PAIR_ATTEMPTS`
   is 2; on a 20 Mbit/s queue a control round trip can exceed 5 s, so every visitor could be shed exactly when
   the path is slow — which is the one time it must not be.
2. **The accept backlog.** If visitors are shed while the probe keeps dialing, the listener's queue fills and
   further connects are refused, which is the error the log shows rather than a timeout.

**The run carried stats off**, so the pairing line and its own counters are absent from it — the same provenance
rule as §4.295, one layer down: this cell's baseline run cannot say which of the two it is. A stats-on run of
the same cell is the next step, and the fix (a budget that follows the measured path, not a constant) is
P4.1's first legitimate consumer — a coarse decision outside the send-rate loop.

### 4.306 A fifth of the channel opens leave the server waiting ten seconds for a selector (2026-11-12)

The post-fix soak is clean — **`wedge_count` 0 on both arms, `wedge_max_s` 0.0** — so §4.294's wedge mystery
was the pairing block, and the open fix closed it. Drift reads 16.6 / 8.7 MiB per minute on the two arms.

The reader-wait item from §4.305 has a second, larger population behind it, found while looking for its cause.
One `rtt100` round, same binary:

| event | count |
|---|---|
| `mhd pairing request` (server) | 658 |
| `channel open finished` (client, the prologue was written) | **658** |
| `mhd stream ended: mhd transport selector timed out` | **145 (22 %)** |
| pairings that gave up (`unfed`) | 16 |

So one channel in five is **opened by the client, acknowledged as finished, and never delivers a byte to the
server**, which then holds that stream's accept task for the full `HANDSHAKE_TIMEOUT * 2` = **10 seconds**
before logging the timeout. Each of those holds a stream slot for ten seconds — and `PAIR_WAIT_BUDGET` is 5 s
with `PAIR_ATTEMPTS` 2, so a visitor that meets several of them pays them in series.

**Two shapes, not one.** §4.305's 48-byte holders have their selector consumed and their hello unread; this
population has no selector at all. A stream the server knows about but whose first byte never arrives means the
server created it on a packet that carried no payload — the plausible source is the client dropping a channel it
just opened (a `ReleaseGroup` or a gather that already had enough), whose first packet is then a reset carrying
nothing. The carrier turns that into a live stream with an accept task, and the task waits ten seconds for a
byte that cannot come.

**Candidate fixes, both needing a decision because they move stream lifetime ownership:**

1. **Do not create a stream for a first packet with no payload and a reset/fin flag** — the peer is saying it
   never existed, so nothing has to accept it. Smallest change, in the mhd receive path.
2. **Do not drop a channel that has been opened and prologued** — the client's gather would hand it to the next
   pairing instead of releasing it. Larger change, in the pool protocol.

**Not attempted here.** The record's own rule (AGENTS §9, timebox) applies: this is the third time this session
has followed a symptom into the pool's lifetime rules, and both fixes move a boundary rather than a number.

### 4.305 The 39 s reader wait is a channel holding 48 unread bytes, not visitor backpressure (2026-11-12)

§4.300 left one question open: the small-stream reader wait reached 39 225 ms, and "holds eight payloads or
fewer" cannot tell an interactive stream from a bulk one whose buffer drained. The window line now carries the
waiting stream's own arrival count beside the wait, and the answer is neither of those shapes:

| `small_ready_ms` | lines | the stream's `after_bytes` |
|---|---|---|
| over 1 s | **340 of 2 718** | **48, every one of them** |
| any line, nonzero | 379 | **48** (2 339 lines read 0) |

**Every long wait belongs to a stream that has received exactly 48 bytes and never had them read.** No bulk
stream can be 48 bytes, and an interactive visitor's stream would grow past that as its requests accumulate. 48
is the size of a channel's **hello plus prologue** — the bytes a data channel writes when it opens, before any
service byte exists.

**So the reader stall is an orphaned channel, not backpressure.** A channel whose pairing expired or whose
forwarder never started keeps its hello unread, and the wait grows until the TTL closes it; the pairing path
already re-queues such a channel (`data_ch_rx.unclaim(group)`) rather than closing it, and nothing reads the
hello of a channel that is never taken. That is a pool-protocol cleanliness item — a stream held for tens of
seconds with 48 bytes nobody wants — not a visitor that stopped reading and not the carrier.

**It is not the interactive tail either**, which §4.303 removed: the tail's streams were being *created*, not
left unread. What this item costs is a lingering stream per expired pairing and the reader-wait reading it
pollutes; it does not appear in any latency cell's tail.

**Not fixed here, deliberately**: closing a re-queued channel's stream is a pool-protocol change (which side
owns the lifetime of a channel that arrived late), and it needs a decision about whether a re-queued channel may
still be paired. The instrument and this record are what that decision needs.

### 4.304 The fix clears its guards: the lossy interactive tail lands on the control arm (2026-11-12)

Three cells, same binary as §4.303, control beside the product, three rounds each.

| cell | mhd | control |
|---|---|---|
| `cost` `rtt100` p50 / p99 | **400.95–401.24 / 400.9–401.2** | 400.98–401.01 / 401.5–401.7 |
| `cost` `loss5` p50 / p99 | **401.6–437.8 / 1 126–2 577** | 401.1 / 1 463–2 479 |
| `bulk-1` `loss5`, Gbit/s | 0.1253 / **0.1204** / 0.0722 | 0.1512 / 0.264 / 0.2447 |
| `bulk-n` `clean`, Gbit/s | **10.39 / 10.40 / 10.61** | 65.7–66.8 (loopback ceiling) |

**The mixed lossy cell's interactive median is now the control arm's number**, and its p99 is *below* the control
arm's in every round — the remaining 1.1–2.6 s on that cell is the bench's own echo path under 5 % loss, not the
carrier. `bulk-1` on the same condition keeps its median at 0.1204 Gbit/s against the 0.106 floor, with one round
at 0.0722 inside the spread this cell has always had (its A/A floor was 9.87 %). `bulk-n` on a clean path reads
10.39–10.61 Gbit/s, which is 85 % of the unsealed 12.2 — the sealing trade is unchanged, as it must be.

**What this closes and what it does not.** P3's stated goal was an interactive p99 at half the baseline on
`loss5`/`loss1`; the tail that goal was chasing turned out to be a round trip the sealed path paid for nothing,
and removing it puts the product at the no-tool number on the median and below it on the tail. **The redundancy
line stays closed** — it was aimed at loss, and the target was never loss (§4.299). What remains open from this
goal is the *other* item: the 39 s `small_ready_ms` reading (§4.300), which is about a reader, not an open, and
still cannot be attributed without the stream class the product does not have.

### 4.303 The sealed open was waiting for an acknowledgement the plain path had already stopped waiting for (2026-11-12)

The split §4.302 asked for, from the run's own log lines (all under the stats switch, `rtt100`, shaped path):

| measurement | value |
|---|---|
| `mhd tunnel open_stream` slow opens, one round | **264** |
| their `open_us` | **p50 200 213 µs**, p90 200 732, p99 358 666 |
| the selector write inside the open | **never ≥ 1 ms** (0 lines) |
| pool placement (`place_us`/`wait_us`) | **never ≥ 1 ms** (0 lines) |

So one round trip sits inside `tunnel.open_stream()` and is neither the write nor placement. The code says
why: `Lane::open_stream` writes the hello and then **waits for the server's `Ack::Ok`** — except when
[`skips_open_ack`] says the lane already proved everything that answer would prove. That predicate required
`!has_lane_root()`, i.e. **"a sealed stream never had an acknowledgement to begin with"** — which was true
when it was written and false the moment sealing became the default (§4.282): a sealed stream *does* wait for
the answer today, on every later open.

**So sealing bought 1 072 µs on an unshaped path and cost 200 000 µs on a shaped one.** Every visitor's
pairing paid it (§4.301), and no carrier-side counter could see it because it is one control byte, not data.

**The fix is the claim the plain path already had, for the sealed shape**: a new selector,
`DERIVED_REGISTERED_SELECTOR` (0x04) — sealed *and* registered, so no acknowledgement follows — with the
server treating it exactly as `REGISTERED_SELECTOR` (`claimed_registered = true`, no ack written) and the
client extending `skips_open_ack` to `root && registered`. A claim the server cannot honour refuses that
stream, not the lane, which is the same trade the plain selector takes and has had since v5.

**Measured, same cell, control arm beside it:**

| | before | after | control |
|---|---|---|---|
| `paired_p50_us` | 400 269–400 511 | **200 256–200 490** | — |
| slow `open_stream` per round | 264 | **0** | — |
| stage `rtt_p50_ms` | 601–606 | **400.95–401.24** | **400.98–401.01** |
| stage `rtt_p99_ms` | 966–3 234 | **400.9–401.2** | 401.5–401.7 |

**The interactive tail is gone: mhd now reads the control arm's number, on both the median and the tail.**
The pairing's remaining round trip is the channel's own arrival, which no end can remove without a warm
channel — the boundary §4.301 named and the plan keeps closed.

Integrations: 22/22 on the new selector; `cargo test --lib mhd`: 122 passed.

### 4.302 The pairing's 400 ms is one round trip inside `open` plus one for the channel to arrive (2026-11-12)

`open_us` and `ready_us` split the first half of §4.301's pairing on the client, and they are unambiguous:

```
open_us=200165 ready_us=200166   cmd_us=200215
open_us=200246 ready_us=200247   cmd_us=200276
open_us=200256 ready_us=200258   cmd_us=200280
```

The prologue write costs **1 µs**. The whole **200 ms is inside the channel open** — one round trip, to the
millisecond — and the second 200 ms is the channel reaching the server afterwards. And it is **not a
handshake**: the same round's logs carry **4** `mhd lane handshake completed` lines (the pool's four lanes,
once) against **426** pairing requests and **420** channel opens. Every pairing opens a *new channel on an
existing lane*, and each one waits a round trip before it can report itself open.

**So the fix is narrower than §4.301 thought.** "Make pairing one round trip" is really two separate
questions, and the first is: *what inside `open_stripe_stream` waits for the peer?* The candidates are the
stripe placement (which §4.90 measured as free on a different service shape) and the lane's own admission —
the stream's selector byte is written through `Conn::write`, whose window is shared with bulk, so a new
channel's first byte can be waiting for an acknowledgement **before it has ever been sent**. That would be
exactly one round trip under load, which is what the number says.

**Pre-registered for the next run, before any code changes**: split `open_stripe_stream`'s 200 ms with the
phase instrument that already exists (`note_open_phase`, three phases today) into *placement*, *lane
admission* and *the peer's answer*, and run the same `cost`/`rtt100` cell with stats. Pass for the fix
afterwards: `open_us < 50 000` on the same cell, `paired_p50_us` below 250 000, and the probe's `echo_ms` p50
below 300 ms with the control arm's 200 unchanged. No mechanism is written until that split exists — the last
three attempts in this record were written against the wrong half.

### 4.301 Found it: the interactive tail is the pool's pairing wait, and it is exactly two round trips (2026-11-12)

The direction the user chose (queue and backpressure rather than redundancy) answered the question in two
runs.

**First, the control arm separates the path from the tool.** Same `cost` cell, `rtt100`, three rounds, the
catalog's `control` arm beside the product's:

| arm | probe `echo_ms` p50 | probe `echo_ms` p99 |
|---|---|---|
| **control** (no tool in the path) | **200.8 ms** | **201.2 ms** |
| molehill (mhd) | **601.3 ms** | 1 058 ms |

The path is exactly 200 ms and the backend adds 0.8 ms. The tool adds **400.5 ms**, and it adds the same 400 on
a path with **no loss at all** — which is why every loss-side mechanism failed against it (§4.296, §4.297).

**Then the product's own pairing line names the 400 ms.**

```
visitor arrival, split at the pairing  paired_p50_us=355102 paired_p99_us=400816
                                       paired_p50_us=400481 paired_p99_us=400544
                                       paired_p50_us=400499 paired_p99_us=400666
```

`paired_p50_us` sits at **400 350–400 511 µs** in every reported second — two full 200 ms round trips — and the
probe's extra latency (400.5 ms) is that number to the millisecond. **The interactive tail is the wait for a
data channel**: under the cell's bulk load every pooled channel is busy, so a visitor's request cannot move
until the pool produces one, and producing one costs two control round trips on this path.

**That reframes both earlier questions.** The 600 ms median is not queueing, not loss response and not the
carrier's send path; it is the *pool* (the layer above the carrier), and it is a **channel-supply latency**
problem — which is why `ready_ms`, `dwell`, the shaper's backlog and every carrier-side counter looked clean:
the bytes do not exist yet.

**Two candidate fixes, both in-boundary and both measurable, in the order this record prefers:**

1. **Make the pairing cost one round trip instead of two.** The ask and the channel's own establishment are
   serialised today; the client could answer with the channel it is opening and let the server accept the
   first frame as the pairing, which halves the wait on any path (the 400 ms becomes 200 ms, which at this
   cell's 0.2 ms-per-ms is exactly the 400.5 ms the probe pays).
2. **Prefetch a channel when the pool runs dry** rather than when a visitor asks. The record's refuted
   designs were *static* reserves (`§4.87`: a depth-1 reserve cannot hold a tail whose refill is 114.7 ms at
   p99); a dynamic prefetch keyed on occupancy is a different mechanism, and its cost is one idle channel per
   pool — which the `tunnels` key already governs, so no configuration changes.

**Pre-registered for the next run**: `cost` on `rtt100`, three rounds, measuring `paired_p50_us` and the
probe's `echo_ms` before and after, with `loss5` beside it as the guard. Pass: `paired_p50 < 250 000 µs` and
`echo_ms` p50 below 300 ms with the control arm's 200 unchanged; rollback on any regression in the bulk
cells.

### 4.300 `ready_ms` was the bulk stream, and even the diagnosis needs the class the product does not have (2026-11-11)

**Correction to §4.299.** Its `ready_ms` reading (51 of 3 380 seconds over one second, max 12 855 ms) is
computed from `backlog.worst` — the stream with the most *held* bytes — and the same line names it: streams
**27**, `next = written = 705 501 485`, `unsent = 9 100 234`, `retransmits = 415 594`. That is a **705 MB bulk
stream**, and a reader that waits seconds on bulk is the visitor socket draining at the visitor's rate. The
reading was correct and about the wrong stream: it says nothing about the interactive tail.

**A second reading, keyed on small streams.** The window line now carries `small_ready_ms` — the worst reader
wait among streams holding eight payloads or fewer — beside the stream's id. On the same no-loss `rtt100`
cell, two rounds:

| `small_ready_ms` | count |
|---|---|
| over 1 s | **295 of 3 932 window lines (7.5 %)** |
| maximum | **39 225 ms** |

So small streams' unread bytes sit for **tens of seconds** on a path with no loss and a 200 ms round trip.

**And that reading has the same defect in a different form.** "Holds eight payloads or fewer" does not mean
"interactive": a **stalled bulk stream** whose reader is blocked drains down to a few held bytes and then
looks exactly like an interactive one for as long as it stays blocked. Without a class the carrier cannot tell
the two apart — which is the same wall P3's mechanisms hit (§4.297), now on the *diagnosis* side as well.

**So the position is this, and it is where the autonomous work stops.** The tail is (a) independent of loss,
(b) not the shaper's queue, (c) not the send queue, and (d) associated with readers holding bytes for seconds —
but every attempt to say *which* streams is blocked by a missing stream class, and every mechanism that would
use it needs the same class. **That class is a product decision, not an implementation detail**: an internal
"this stream tolerates duplicates / is latency-critical" marking, assigned by the layer above (which does know,
because it knows the service and the flow), is the missing piece.

**Committed**: the `small_ready_ms` instrument, which is worth keeping for the day the class exists, and this
record.

### 4.299 The interactive tail is the same without any loss, and the send queue is milliseconds (2026-11-11)

The separating experiment §4.298 pre-registered cost nothing but a run: the same `cost` cell on `rtt100`
(100 ms each way, **no loss**, same queue limit) against `loss5`.

| cell | interactive p50 | interactive p99 |
|---|---|---|
| `loss5` (5 % loss) | 600–618 ms | 1 064–2 003 ms across rounds |
| **`rtt100` (no loss)** | **601 / 602 / 618 / 601 ms** | **601 / 1 091 / 1 840 / 4 179 ms** |

**The tail is identical without a single packet lost** — median to the millisecond, p99 up to 4.2 s. So on this
cell:

1. **It is not loss.** A loss-free path produces the same seconds.
2. **It is not the shaper's queue.** The same evidence bundle reports `backlog_p` 255–2 104 packets, which at
   these rates is tens of milliseconds.
3. **It is not the tool's send queue.** The product's own dwell histogram (write → packet, sampled every second
   under `MOLEHILL_MHD_STATS`) reads **`dwell_max_us` ≤ 9.7 ms** across the run — three orders of magnitude
   below the 400 ms that separates the measured median from the path's round trip.

**What that leaves is the receive side**, and the counters for it are not printed: `Conn::ready_for` and
`RecvBuf::ready_for` exist (how long bytes have waited for a reader) and the lane reads them, but the window
line carries no ready field, so no run has shown that number. Until it does, "the client's reader is late" and
"the client's pump is late" are indistinguishable, and the 600 ms median on a 200 ms path is unexplained by
anything measured so far.

**What this means for P3**: its two mechanisms were aimed at loss (§4.296, §4.297) and the target is
loss-free — which is why neither could ever have moved it. The next step is an instrument, not a mechanism:
print the reader-ready wait per stream in the window line, run `rtt100` once, and read it.

**That instrument already existed, and it points at the server's reader.** The window line carries
`ready_ms` — how long the stream with the most held bytes has been waiting for its reader — and the stats run
from the six-round campaign holds the reading:

| side | `ready_ms` over 1 s | maximum |
|---|---|---|
| server | **51 of 3 380 window lines** | **12 855 ms** |
| client | 0 (three samples of 1–4 ms) | 4 ms |

So on a loss-free cell with a 200 ms path, the **server's own reader waits up to thirteen seconds** in one and
a half percent of the seconds, while the client never waits at all. That is the scale and the shape of the
interactive tail, and it is not the network, the shaper, the send queue or the loss path: it is *this* end's
`read` being held.

**The next question is one step narrower**: which stream, and held by what — the visitor socket's write
(backpressure from a visitor that is not reading) or bytes that never arrived. Both are visible in the same
window line (`ready_ms` beside `recv_*` and the stream's `worst_*` fields); no new instrument is needed, just
one run with the stream id printed beside it.

### 4.298 The queue does not explain the tail either, and §4.296's "ninety percent" is withdrawn (2026-11-11)

§4.296 ended with a sentence that the data does not support: "a 1.5–2 s interactive tail on a path whose round
trip is 200 ms is ninety percent queueing". The queue is measurable from the runs already on disk, and the
arithmetic does not get there.

**The shaper's own backlog**, from the same six-round `cost` cell's evidence (`mhbsrv/v-srv2`, the leg the
carrier crosses): **255 to 3 447 packets**, with 1 000–3 200 in most rounds, and the client leg in the same
range. At the rates those rounds carried (~0.5 Gbit/s) a 1 341-byte packet takes ~21 µs, so 3 000 packets is
about **64 ms of standing queue** — not 1.5 seconds, and not even the 400 ms that separates the measured p50
(600 ms) from the path's round trip (200 ms).

**And the tail is a different regime from the median.** p99 is 1.5–2 s where p50 is 0.6 s — a factor of three,
which is what loss-driven events look like, not what a linear queue looks like. A queue that doubles the median
does not multiply the tail by eight.

**So the honest position is: neither the repair RTT (§4.296) nor the queue explains the interactive tail on this
cell.** What is known is that the tail is an event, that the interactive stream's own timer already has a 20 ms
small-flight floor (`MIN_RTO_SMALL_FLIGHT`) rather than the wide one, and that no run so far has separated
"the interactive packet was lost and re-sent late" from "the interactive packet was queued behind bulk in the
tool's own scheduler" — the two candidates the next instrument has to tell apart.

**Pre-registered for that instrument, before it runs**: on the `cost` cell, per interactive request record (a)
the stream's send time, (b) the ack's arrival, (c) whether a repair was sent and when, and (d) the request's
own wire timestamps. A tail with (c) present is loss; a tail with (c) absent and (a→b) long is the tool's own
queue. One run of the cell, stats on, answers which.

### 4.297 P3's second attempt breaks exactly-once, and the carrier cannot tell which streams deserve redundancy (2026-11-11)

The first attempt failed by being inert (§4.296). The second tried the opposite: duplicate a new-data range **at
send time** whenever the stream's flight fits in eight payloads, so the mechanism fires by construction instead
of waiting for a stall. It ran, and **eight unit tests failed immediately**:

```
a_clean_transfer_sends_each_byte_once_and_counts_it_once
a_duplicate_range_is_counted_as_a_duplicate
a_loss_re_sends_the_hole_and_not_what_follows_it
a_lost_opening_still_completes_the_stream
a_prefix_confirmation_retires_bytes_without_growing_the_window
a_prefix_over_a_declared_loss_counts_those_bytes_as_late
a_reordering_path_carries_the_stream_without_repairing
five_percent_loss_on_a_fake_link_delivers_without_storming
```

Every one of them is a **contract** the carrier promises and its tests pin: a healthy transfer sends each byte
once, a repair is counted once, a reordering path does not repair, five percent loss does not storm. Size-based
duplication violates all of them at once, because in a unit harness every stream is small — and in the product
"small" is not a property the carrier has any way to confirm as "interactive".

**That is the finding, and it is structural rather than a bug.** The carrier sees streams, not intentions: a
two-packet bulk request and a two-packet interactive request are the same thing to it. Redundancy on that signal
either (a) never fires, because the loss path gets there first (§4.296), or (b) fires on everything small,
including the healthy transfer the exactly-once tests describe. **A redundancy policy needs a stream class, and
the product does not have one** — adding one would be a configuration or API change, which this plan forbids.

**Reverted again; tree clean, 122 mhd tests green.** The plan's P3 section now records both attempts and the
missing classification, and its FEC branch stays unstarted. What remains for the tail is the other re-scope the
plan lists: the queue itself, which is a sending-rate and scheduling question rather than a redundancy one.

### 4.296 P3's first mechanism never fired, and the tail it aimed at is a queue rather than a repair RTT (2026-11-11)

**Reverted** (`60a6e4f`). The small-flight duplicate from `183f972` is gone, with its counter and tests, because
the measurement says it was inert: **280 ledger seconds on each end of the mixed cell, `small_dups=0`
throughout**. It could not have had an effect, and a mechanism that never fires is a corpse rather than a
candidate.

**Why it never fired, which is the useful part.** Its own guards close the only door it had. The clock resets
whenever the peer's byte prefix advances, so the mechanism can only fire on a stream that has made *no*
progress for a full round trip — and in that state the loss path has almost always queued a repair for the
same range, or sent one within the round trip, and both of those are skip conditions (they were added in
§4.289 after the same duplicate showed up in a unit test). A two-packet flight that loses one packet is
therefore handled by the ordinary loss rules before the tail mechanism is allowed to act. This is the second
tail mechanism to end up inert for this reason; the prefix rescue never fired either (`stall_rescues=0`,
§4.289).

**And the cell it was written for is a queue, not a repair-RTT problem.** The corrected six-round A/B
(P3 binary, its twin, and the pre-P3 build as `~b`, all from a freshly built release with its hash printed in
the same command) reads:

| arm | interactive p99, six rounds (ms) | median | throughput median |
|---|---|---|---|
| P3 | 1 871, 2 329, 1 225, 1 381, 2 246, 2 134 | **2 003** | 0.582 |
| twin | 2 229, 1 668, 3 217, 1 745, 1 143 | 1 745 | 0.507 |
| `~b` (pre-P3) | 4 523, 1 617, 2 722, 1 695, 601 | 1 695 | 0.576 |

The arms differ by less than their own scatter (601 to 4 523 in one arm), so nothing is claimed — but the
number that matters is the *level*: a 1.5–2 s interactive tail on a path whose round trip is 200 ms is
ninety percent queueing. Duplicating a packet removes a repair round trip; it cannot remove a second and a
half of standing queue. **The premise of P3 as the plan words it — "spend bandwidth to buy the tail" — does
not fit the cell it was aimed at.**

**What that leaves for the tail.** Either the target moves to the cells where the tail *is* a repair delay
(the `rtt100`/`jitter` families, where the queue is shallow by construction), or the question becomes the
queue itself — which is a sender-rate and queue-discipline question, not a redundancy question. Both are
different plans from this one.

**Committed**: the revert, the corrected six-round A/B as context, and this record.

### 4.295 The provenance rule bit a second time: a thirty-five minute A/B measured a binary without the change (2026-11-11)

P3's small-flight duplicate was written, tested and committed (`183f972`), and then the six-round A/B meant to
judge it was launched against `target/release/molehill` — which had **not been rebuilt since before the
change**. So the "new" arm and the "old" arm were both P2-era builds, and the 2 115 s campaign compares two
copies of the same code. Its numbers are noise between identical binaries and answer nothing.

**The tell is in the counter.** A stats run after the rebuild prints `small_dups=` on the window line; before
it, the field was not in the binary at all. The same mistake was made in round one of this work, where a
"no difference" churn comparison turned into an 8× difference once the binary was rebuilt (§4.282). Twice is a
process defect, not an oversight: **the build and the hash belong in the same command as the run**, and a
bench invocation whose binary hash is not in that command's output is not evidence.

**A second thing the rerun established, this one about the mechanism.** On `bulk-1` the duplicate **cannot
fire by construction** — the bulk stream's flight is megabytes against an eight-payload bound — so `bulk-1`
is not a cell that can measure P3 at all. The earlier campaign that reported "no p99 movement" was therefore
not even a test of the mechanism; only a mixed cell has streams small enough to qualify.

**The corrected comparison**, six rounds, three arms (the new build, its twin, and the pre-P3 build as
`~b`), is in flight; its `small_dups` readings come from the same run's logs, so the mechanism's presence and
its effect are read together.

### 4.294 P2.5: the admission change holds on loss1 and the rate cell, and a wedge keeps landing on one arm (2026-11-11)

The verification the plan's P2.5 asks for, with the pre-P2 binary built from `4614aa8`
(`/home/dsh/tmp/mhd-baseline-4614aa8`, sha256 `c9b1554…`) as the A/B arm, so every comparison below is
same-run and same-host.

**No regression on the two cells P2 had never been measured on.**

| cell | P2 (new) | pre-P2 | A/A floor |
|---|---|---|---|
| `loss1` tunnel `bulk-1`, six rounds | **1.3435** Gbit/s | 1.2751 | 2.47 % |
| `loss1_rate100` tunnel `bulk-1`, six rounds | **0.0811** | 0.0781 | 2.48 % |
| `transport-loss` | **2 312 µs** detect (limit 20 000) | — | — |

Both move the right way (5.4 % and 3.8 %) and the floors are about 2.5 %, so the change is at worst neutral on
the two paths that were not its target.

**And the soak found something that needs a decision, not a footnote.** Twenty-minute soak, P2 binary, two
arms of the same build:

| arm | `wedge_count` | `wedge_max_s` | `drift_rss_mib_per_min` | RSS peak |
|---|---|---|---|---|
| molehill | **2** | **10.01** | 14.23 | 190.3 MiB |
| molehill~aa | 0 | 0 | 12.60 | 187.4 |

The interactive probe's own series says the silences are real and repeat: 6.0 s at +206 s, **10.1 s at
+257 s**, 5.1 s at +283 s, **11.1 s at +300 s**, and two more around +335 s and +344 s — the first two inside
`loss1`, the rest inside `rtt100`. The twin's series has **no gap above 2 s all run**.

**A second run says the same thing, on a different binary.** The `cost` cell on `loss5` with three arms
(P3 binary, its twin, and the pre-P3 binary) reported `wedge_count` **1 / 0 / 0**: again the arm named
`molehill`, never a twin, never the older build.

**So the pattern is "the arm, not the build" so far**, and two explanations remain: a bench-side asymmetry in
that arm's position (it is the only arm every campaign shares, and it takes the first slot in some rounds) or
the carrier's own bistable collapse (§4.181) landing on whichever instance draws the bad lane. The test that
separates them is the same cell with **six rounds and both A/B arms present**, asking whether the wedge moves
between arms or stays on one name — in flight as this entry is written.

**Nothing is reverted yet, and nothing is claimed.** The plan's soak gate is `wedge_count = 0`, this run
misses it, and a gate breach is a revert unless the next reading says it was not the change's.

### 4.293 The acceptance battery on the repaired binary, and the two criteria it changes (2026-11-11)

Everything the plan's §一 asks for, measured on the tree that carries every change of this session
(`81533ef` and the binary built from it):

| gate | reading |
|---|---|
| `just interop` | 3 passed |
| `just l3-accept` | every case PASS (needs `sudo`; without it the recipe exits 77 by design) |
| integrations, `MOLEHILL_DATA_CARRIER=mhd` | **3 × 22/22**, 89.2 / 85.4 / 87.8 s |
| integrations, `MOLEHILL_DATA_CARRIER=tcp` | **3 × 22/22**, 81.2 / 80.7 / 86.0 s |
| `striped_data_channels`, ten consecutive runs | **10/10** |
| `transport` | first byte **77 µs**, recovery **4.5 µs**, 0 errors |
| `cost` on `clean` | p99 **14.4 / 9.4 ms**, p50 1.40 / 1.29 ms, **8.72 / 8.80 Gbit/s** |
| `cost` on `loss5` tunnel | p99 **1 064 / 1 263 ms** (was 2 085 / 2 337), **0.428 Gbit/s** (was 0.31) |
| `churn-16` | p99 **7.15 / 7.03 ms**, rate 1 808 / 1 815 per second |
| `loss5` tunnel `bulk-1` | **0.1270 / 0.1317 Gbit/s** — above the TCP carrier's 0.106 |
| `rate100_shallow` `bulk-1` | **0.0932**, 14–18 drops |
| `bulk-n` on `clean` | 10.28 Gbit/s |

**Two criteria that move, and both of them were written before this session's changes.**

1. **The latency the repair-admission change also bought.** The mixed lossy cell's interactive p99 halved —
   2 085 / 2 337 ms before, 1 064 / 1 263 ms after — while its throughput rose from 0.31 to 0.428. The
   window that no longer pays for repairs leaves the queue less full, which is the latency side of the same
   change; the plan's latency criterion (≤ 50 % of the same-run baseline) is met against the pre-change
   readings, and it is stated here as a cross-run comparison because no run this session carried both
   binaries.
2. **`churn-16` still misses its ≤ 4 ms line** (7.15 / 7.03 ms), exactly as §4.282 recorded when the
   per-stream handshake left the arrival path: that cell's tail is the request round trip, not the open, and
   this change neither helps nor hurts it.

**What is not claimed.** The four-stripe deadlock was never reproduced on this tree (eleven runs before the
default flip, ten more striped runs and eight integration suites since), so "root-caused and fixed" is not
something this record can say. Sealing is default-on with `MOLEHILL_MHD_SEAL=0` as the hatch, and the reasons
it used to be off are documented at `sealing_enabled` as they stand.

**This closes P1 and P2** (confirmed 2026-11-11, with both caveats above recorded rather than smoothed): the
measurable criteria are met and cited, the deadlock clause is unverifiable on this tree, and `churn-16` misses
its old line for a reason this record states. **"mhd 定型" is not claimed** — that needs every criterion in the
plan's §一 plus the F4-grade regression, which is P3/P4/P5 work.

### 4.292 The window stops paying for repairs, and every cell moves at once (2026-11-11)

**The change.** Admission was `cwnd - flight_bytes`, and `flight_bytes` counted **repairs**. So a lane whose
re-sends kept being dropped held the window with the same bytes sent again and again, and the writer had no
room for data the peer had never seen: the repair share and the goodput were fighting over one budget. Now
`Recovery` tracks `repair_flight_bytes` separately (`Sent::repair`, set where a packet leaves), admission
counts **data only**, and repairs share whatever is left. This is the plan's "repair budget" item, arrived at
from the measurement rather than from the design.

**It is the first change in this record that moves every cell in the same direction.**

| cell | before | after |
|---|---|---|
| `loss5` tunnel-leg `bulk-1`, 6 rounds, A/A | **0.0665 / 0.0541 Gbit/s** | **0.1270 / 0.1317** |
| `rate100_shallow` `bulk-1`, 12 rounds | 0.083–0.0855 Gbit/s, **2 200–7 200 drops** | **0.0932**, **14–18 drops** |
| `bulk-n` clean | 10.13 / 10.19 Gbit/s | 10.28 |
| repair share, aggregate over a round | 25.2 % | **13.5 %** |

The `loss5` file's own A/A floor for throughput is **9.87 %**, and the change is a factor of **1.9** — well
outside it and outside any cross-run caveat. The shallow cell is the old plan's defect, and it is not merely
improved: twelve rounds read 0.0932–0.0933 with 14–18 drops, where the same cell used to drop two thousand
packets and carry 0.083. **The drops were the repair storm all along** — not the sender's rate, which is what
seven mechanisms and one kernel probe were aimed at (§4.249–§4.279).

**One round in the `loss5` file is `null`, and that is the other fix working.** It is a zero-byte iperf sample
— the harness event §4.287 classified — and the bench now records it as a failure instead of a 0 Gbit/s
sample. No carrier-side near-zero appeared in the six rounds.

**What this does not say.** The window is not "solved": its size still follows the growth law, and §4.291
showed that growing it changed nothing on this cell. What changed here is **what the window is spent on**, and
that was never measured before because the two populations were one number.

**Committed**: `Sent::repair`, `repair_flight_bytes`, `Recovery::data_flight_bytes`, the admission change, the
call sites, and this record.

### 4.291 The window now grows from the byte prefix, and the cell says the window was not the limit (2026-11-11)

**First, a correction to §4.290**: the frozen window it described was not a new observation. §4.181 recorded it
three days earlier as a **bistable per-lane collapse** with five facts — `cwnd` at `INITIAL_CWND` for 122 s,
`grow=0`, `acked_since_growth=0`, twenty bytes posted per byte delivered, and no record retired by number — and
§4.180 had already written down the mechanism and left the question open: **`confirm_prefix` retires records
without their bytes reaching `Acked::bytes`**, so on a lane whose cumulative frontier is pinned by one lost
packet number, no acknowledgement ever buys window.

**This change answers that question in code.** When an acknowledgement's number path pays nothing and its prefix
advances, the freed bytes now buy the window exactly as a retirement by number does (`Conn::grow_window`, called
from both paths). The guard is that one acknowledgement cannot pay for the same byte twice.

**It took effect, and that is measured in the product, not asserted.** Two rounds of `loss5` with the carrier's
own ledger on: `cwnd` reaches **108 621 / 128 736 / 164 943 / 170 307 / 186 399 / 219 924** bytes, where before
the change it never left 13 410. The bistable freeze is gone.

**And the cell did not move.** `loss5` tunnel-leg `bulk-1`, six rounds, A/A in the file:

| arm | rounds (Gbit/s) | median |
|---|---|---|
| molehill | 0.0167, 0.0629, 0.0632, 0.0697, 0.0745, 0.0764 | **0.0665** |
| molehill~aa | 0.0231, 0.0423, 0.0537, 0.0544, 0.0667, 0.0861 | 0.0541 |

That is the same level the cell had before the change (0.0659 / 0.0745 two entries ago), and `bulk-n` on a
clean path is unchanged at **10.13 / 10.19 Gbit/s**. So the window was **not** what limited this cell: with the
window demonstrably open to 220 KB, the lane still carries ~0.067 Gbit/s.

**What that leaves, and it is a different list than before.** The remaining limit is whatever keeps a lane with
an open window at a sixteenth of the path: the repair loop itself (a third of the wire), the loss declaration
that feeds it, or the path's own drops. The window family is now genuinely closed — not by argument but by
changing the growth law and watching the cell not care.

**Committed**: `grow_window` as its own function, the second call site with its guard, the test that pinned the
old behaviour rewritten to pin the new one, and this record.

### 4.290 The window on a lossy 200 ms path sits at its initial value, and `flight` reads zero while packets are being built (2026-11-11)

The window line from the `loss5` rounds this session, read for the first time as a series rather than as a
presence check:

```
cwnd=13410 flight=0 slow_start=false acked_since_growth=0 ceiling=262144 srtt_us=0
```

Three numbers matter.

1. **`cwnd=13410` is the initial window** (`INITIAL_CWND` = ten payloads) and it does not move across the
   rounds. `slow_start=false` says why: slow start latches off at the first loss, and from then on the window
   grows by one packet per window of acknowledged bytes. On a 200 ms path that is ~1 % per round trip, so
   reaching a megabyte takes thousands of round trips — a ten-second cell cannot see it. **The growth law is
   additive on exactly the paths this carrier is built for**, which is the same shape the earlier window
   family tried to change and could not without breaking lossy delivery (§4.249).
2. **`srtt_us=0` on that lane**: no round-trip sample has ever been taken there, so every timer on it is
   running on `INITIAL_RTO` rather than on the path.
3. **`flight=0` in a second where hundreds of packets were built** (the same line carries `packets=` for the
   interval). Either the sample lands on an idle pass, or the flight accounting is not counting what the
   lane sends — and the second case would explain why the window never binds and why the repair share can
   reach a third of the wire without the controller noticing.

**Pre-registered before it runs**, and it is a counter question, not a cell question:

- **Measure**: in one window line, `flight`, `packets` built, `numbers_issued_per_s` and `flight_packets`
  for the same second, on a lane that is demonstrably carrying bulk. If `flight` is 0 while `packets` is in
  the hundreds, the accounting is broken and everything the window claims is void.
- **If it is a sampling artifact**, the next number is `cwnd` over the cell's ten seconds: flat at 13 410
  means the growth law, not the accounting, is what bounds the lane — and that is a design question
  (the plan's §八 non-stationarity argument) rather than a bug.
- **Pass/rollback**: this is instrumentation-only; no behaviour changes with it.

### 4.289 The stalled-prefix rescue was firing on a healthy stream, and the test that caught it is worth keeping (2026-11-11)

The rescue from §4.285 had no guard against duplicating what the loss path was already doing. Two conditions
were added: it does not fire while the stream owes a repair, and it does not fire within one round trip of
a repair this stream actually sent (`StreamState::repair_at`, stamped where `repair_sent` trims the queue).
The hold also has a floor now — `max(2 × RTT, 250 ms)` — because a *fixed* virtual clock in the unit harness
was enough to make it fire there.

**The regression test said so before the measurement did.** `a_loss_re_sends_the_hole_and_not_what_follows_it`
went from 1 341 to 2 682 bytes re-sent: one lost datagram had started costing two. That test exists to pin
"a loss costs the hole and not the stream", and it caught the rescue adding a duplicate within a burst whose
virtual clock advanced a few milliseconds. With the guards it passes again, and the rescue's own test still
passes — 200 polls over ten seconds of virtual time leave the counter at exactly its bound.

**What could not be read — and both of this entry's guesses about it were wrong.** The firing rate was
attributed to `repairs_at_base`, and that field **is not the rescue's counter**: it is incremented on the
ordinary frontier-repair path as well (`conn.rs`, three sites), so on a 5 %-loss lane its 551–675 a second
say nothing about the rescue. The entry also claimed the window line carries no lane id; it carries both
`lane = conn.wire_id()` and `role`, and the fields were simply filtered out when the line was read.

**Corrected measurement, one increment later**: a dedicated `stall_rescues` counter now prints beside
`repairs_at_base`, and on three measured rounds across four lanes it reads **0**. The rescue has **never
fired in a product run**. That is consistent with its own guards — under 5 % loss the ordinary path keeps a
repair in flight almost continuously, so the "hole nothing covers" case it exists for has not been observed
since it was written. The rescue's effect on the lossy cell is therefore **zero, not unmeasured**, and if it
stays at zero after the next real stall the honest outcome is removal rather than a third guard.

**Committed**: the two guards, the floor, and the counter that finally reads the rescue's own rate.

### 4.288 The integration suite is flaky for a few seconds after a bench campaign (2026-11-11)

Two integration tests failed in the check chain immediately after three back-to-back `loss5` campaigns, and
then passed **three runs in a row** (22/22 each, 83–88 s) with no code change. The suite binds fixed ports
(2333–2340) and spawns real server/client processes; the bench tears its namespaces down but its tool
processes and their sockets can outlive the campaign by seconds, so a run started straight after one can
find a port occupied. `pgrep -fa "[m]olehill|[i]perf3"` was empty by the time the failure was investigated.

**Rule for next time**: after a bench campaign, wait for the tool processes to disappear (`pgrep`) before
running `just check` or the integration suite. A red suite in that window is evidence about the previous
campaign's teardown, not about the tree — and a green re-run with no code change is how to tell the two
apart. The push gate hit the same failure and refused the push, which is the gate doing its job.

### 4.287 The bench scored a round that carried nothing as a zero, and both arms proved it (2026-11-11)

While hunting the rare stall, one round came back with **0.0 Gbit/s on both arms at once** — mhd and its
own twin. Two independent instances of one binary do not stall together by carrier logic, so the artifacts
were read: `sum_sent = 0`, `sum_received = 0` in both arms' iperf JSON, and the iperf3 **sink's** own log
agreeing that it received nothing for the whole ten seconds. The connection was established and the tool
forwarded not one byte.

The bench recorded that as a valid sample of `throughput_gbps = 0`. It is not a measurement: averaged in,
it reads as the worst sample of the run, and it is one of the rows that made the earlier campaigns look
like a carrier that stalls at random. **`_iperf_cell` now fails a bulk sample whose client sent no bytes**
with a typed reason — the same rule `_reject_empty_stage` already applied to a staged cell, extended to the
standalone path where the bulk measurement *is* the cell. The benchmarks page states the rule in both
languages, and `just bench-selfcheck` is green.

**What survives the reclassification.** The stalls that matter are not the zeros; they are the rounds
where the two instances of one binary disagree by an order of magnitude in the same round:

| round | slow arm | its bytes | twin's bytes, same round | ratio |
|---|---|---|---|---|
| `p4b-1` round 3 | molehill 0.0064 Gbit/s | 7.6 MB | 106.0 MB | 14× |
| `p4b-1` round 4 | molehill 0.0056 Gbit/s | 4.7 MB | 115.5 MB | 25× |

Both arms sent bytes, so neither is a harness failure, and the stalled-prefix rescue did not prevent
either. That is the phenomenon still to explain, and the next measurement is the one §4.286 pre-registered
in its corrected form: diff the slow arm's per-second ledger against the fast arm's in the same round,
where every other variable — host, clock, path, shape — is already equal.

**And a third campaign settles what the zeros were.** In `p4b-3`, round 2, one arm read 0.0 while its twin
read 0.0808 — and that arm's own artifact says `sum_sent = 0`, `sum_received = 0`. So **every zero-throughput
sample this work has seen is an iperf-level zero, in three campaigns and both shapes**: the client opened
the connection, ran the ten seconds, and put nothing on it. The fifth plan's P2 wording — "kill the
ten-second zero-byte round" — was therefore partly aimed at a **harness** event, and the bench now refuses
to score it. What remains genuinely unexplained is the arm-versus-twin near-zero, which is a factor of 15–25
rather than an absolute silence.

**A same-round ledger diff, for the next round's starting point.** From `p2-stall`'s round 3, where the twin
read 0.0051 and molehill 0.0504 on the same host, same shape, same clock:

| arm | `cycle=` passes | packets built | last lane `datagrams_total` |
|---|---|---|---|
| molehill (fast) | 62 272 | 79 120 | sent 629 / received 608 |
| twin (slow) | 60 213 | **27 408** | sent 16 340 / received 6 482 |

The slow arm built **a third** of the packets and sent 2.5× more datagrams than the peer acknowledged. That
is a lane burning its capacity on repairs — the same 32–36 % signature §4.281 priced, at its worst — and it
is where the next diff starts: the same count, per second, on both arms, with the window and the repair
share beside it.

### 4.286 The stall is not explained by the bookkeeping, and one reading of this entry was wrong (2026-11-11)

**Correction, same day.** This entry first read two `mhd stalled` lines as the stall's signature. They were
not: they came from a round that carried **0.0504 Gbit/s** while the same round's *other* arm was the slow
one (0.0051), and `mhd stalled` is a routine per-second line that fires whenever a packet has been
unacknowledged for 200 ms. What follows keeps the numbers and drops that inference.

The lines, from the sender's own log in a normal round:

```
worst_stream=7 worst_stream_unsent=4261140 worst_stream_retransmits=503
             worst_stream_next=4341241 worst_stream_written=4341241
             recv_below=26 recv_largest=462 ...
worst_stream=7 worst_stream_unsent=10671142 worst_stream_retransmits=17563
             worst_stream_next=66867625 worst_stream_written=66867625
             recv_below=26 recv_largest=462 ...
```

What they do establish is **the steady state the plan is trying to fix**: the sender put 66.9 MB on the wire
in ten seconds, **17 563 of its packets were re-sent**, and the peer's cumulative frontier sat at 26 while
its largest reached 462 — a frontier lag of over four hundred numbers, and a repair share around a third,
exactly what §4.281 priced. They establish nothing about the ten-second silence, which is a separate and
much rarer event.

**What the rare event actually looks like, and it is real.** Three campaigns of the same cell, same binary,
A/A in each file:

| campaign | the slow arm's round | its bytes | the twin's bytes, **same round** |
|---|---|---|---|
| 1 | 0.0064 (molehill) | 7.6 MB | 106.0 MB |
| 1 | 0.0056 (molehill) | 4.7 MB | 115.5 MB |
| 2 | 0.0 (both arms) | 0 B | 0 B |

The first two rows are a **15–25× difference between two instances of one build inside one round**, so they
are a genuine carrier-side or host-side stall — and the stalled-prefix rescue (§4.285) did **not** prevent
them. The third row is a different animal entirely: both arms, and the sink's own log, carried nothing, which
is a harness event recorded as a zero; the bench now refuses to score it (`HANDOFF-archive.md` §4.287), and after
that classification the row is a failure, not a 0 Gbit/s sample.

**So the next measurement narrows, and it is cheap**: diff the per-second ledger of the **slow** arm against
the **fast** arm *in the same round* — same host, same clock, same shape. What differs between two instances
of one binary is the answer, and it is either a lane the path treated badly (and then the path counters say
so) or the process (and then CPU, descheduling or a stalled task says so). Nothing about the carrier's
control law can be concluded from an arm-vs-twin difference that is this large until that diff exists.

**Nothing committed for the engine this round.**

### 4.285 A stalled prefix is re-sent from its own frontier, and the cell still cannot say whether it helped (2026-11-11)

Two things this round: the safety net the ten-second silence needed, and the counter that says the ack
runs are not yet earning their eight bytes.

**The net.** A lost packet's record is forgotten after `LOST_HOLD` (3 s), and a range **no record names is
never re-sent**: the send point is past it and the repair queue never held it. If that range holds the
peer's contiguous prefix, the stream stops for ever — the writer blocks on the buffer ceiling, the lane
falls silent, and its wire is nothing but repairs of one range (`rep=7944(97%)` measured on the sender's
own ledger). `repair_stalled_prefixes` is the only path that notices: when a stream has bytes beyond its
acked frontier and the frontier has not moved for one and a half round trips, it re-queues the range at the
frontier itself.

**It had to be bounded, and the bound was found by hanging a test.** The first version re-queued every
pass; `four_sealed_streams_carry_thirty_two_kib_frames` never finished, because the pump keeps building
while a repair is owed. The rescue now allows [`STALL_REPAIR_ATTEMPTS` = 5], with the hold doubling each
time and the count resetting when the prefix moves. A peer that has answered nothing for a second is not
fixed by sending more, and the test that would have caught an unbounded duplicate stream is
`a_stalled_prefix_is_rescued_a_bounded_number_of_times`: 200 polls over 10 s of virtual time leave the
counter at exactly the bound.

**The counter.** The ledger now prints `byrun=<records>/<bytes>` — records retired through a received run
rather than the bitmap, which is the whole reason the block grew in §4.284. On the lossy cell it reads
**0/0 in every one of the 82 seconds** the sender reported. So the runs are carried, honoured, and
**doing nothing here**: whatever the frontier is pinned on, it is not a set of arrived numbers the runs
could name by the time an acknowledgement is built.

**The cell, again, cannot resolve the change.** `loss5` tunnel-leg `bulk-1`, six rounds, A/A in the file:

| arm | rounds (Gbit/s) | median |
|---|---|---|
| molehill | 0.0064, 0.0419, 0.0520, 0.0330, 0.0693 | **0.0419** |
| molehill~aa | 0.0637, 0.0468, 0.0660, 0.0342, 0.0849, 0.0721 | 0.0654 |

A **near-zero round still appeared** (0.0064), so the rescue did not remove the silence it was written
for. `bulk-n` on a clean path reads **10.17 / 10.21 Gbit/s** — unchanged, which is the one thing this
round can state: the rescue and the wider block cost nothing on a healthy path.

**What that means for the next step.** More bench rounds cannot answer this: the same binary disagrees
with itself by a factor of three. The question has to move to a deterministic harness — one stream, a
known loss pattern, the same stall, and three questions asked in order: does the rescue's repair get
posted, does the receiver insert it, and does the prefix move when it does? Until that exists, the honest
statement is "the carrier re-sends a stalled frontier and stops after five tries", not "the lossy cell got
faster".

### 4.284 The acknowledgement learns to name an old run, and the cell's noise swallows the result (2026-11-11)

The wire change the previous entry pre-registered, built and measured. The block grew from 28 to **36 bytes**
and now carries **two received runs** — `(behind, len)` pairs relative to `largest`, `len == 0` meaning unused
— so the receiver can name numbers more than sixty-four behind the largest one it has seen.

**Why that gap mattered, measured before the change.** Every one of the **156** stall lines the carrier
printed on a 5 %-loss lane had `largest - below > 64`:

```
stall lines = 156, below-to-largest gap > 64: 156 (100 %)
```

The bitmap reaches sixty-four numbers. Beyond it the sender learned nothing positive — every number that
arrived behind the hole stayed unretired, was re-sent as a repair, and the frontier never moved. That is the
32–36 % repair share §4.281 priced, and the same shape the 10-second zero-byte round came from.

**What the change does, at unit level.** `AckSet::packet` builds the two longest runs of received numbers
outside the bitmap window; `Ack::contains` and `recovery::on_ack` both honour them, so a number the run names
retires exactly as if the bitmap had named it. The new unit test sends 200 packets with the first one lost
and hands back a block whose run covers 2..=135: **134 numbers retire that the bitmap could not name**, and
the flight is left holding only the hole. A second test pins the wire: the run survives `encode`/`decode`
unchanged, and the two encoders (offset and field-by-field) still agree — the failure §4.277 cost two rounds
to find.

**What the cell could not resolve.** `loss5` tunnel-leg `bulk-1`, six rounds, A/A in the file:

| arm | rounds (Gbit/s) | median |
|---|---|---|
| molehill | 0.0767, 0.0325, 0.0405, 0.0506, 0.0579, 0.0374 | **0.0493** |
| molehill~aa | 0.0549, 0.0572, 0.0975, 0.0684, 0.0712, 0.0495 | 0.0628 |

A factor of **three between the two halves of one binary** on the same cell, so this sitting cannot say
whether the runs helped: the pre-change medians were 0.0659 / 0.0745 and the post-change ones are
0.0493 / 0.0628, which is the same direction as the noise. `bulk-n` on a clean path reads **10.13 Gbit/s**
against 9.78 before the extra eight bytes, i.e. the floor holds and the wider block did not cost throughput.

**So the mechanism is in and proven at unit level; its effect on the cell is unresolved and is not claimed.**
The measurement that can resolve it is not more rounds of the same cell — the floor printed 76 % at six
rounds and would still be ~40 % at twenty. It is a **counter**: how many records retire through a run per
second, and what the repair share does when they do. That counter is the next increment, and until it exists
the honest statement is "the ack can now name an old run", not "the lossy cell got faster".

**Committed**: the 36-byte block with its two runs, the retirement path, the two unit tests, and this record.
`ACK` 28 → 36 costs 0.57 % of a full datagram; `MAX_STREAM_PAYLOAD` follows it down from 1 349 to 1 341.

### 4.283 Re-landing the frontier abandonment fails the lossy-stream tests: it loses bytes, not just numbers (2026-11-11)

P2's first candidate was the cheapest one on the plan: put `75cdef5` back. It was re-landed on today's tree
exactly as it was written — the `AckSet::insert` branch that gives up the oldest gap when `AHEAD` later
numbers have arrived, plus its regression test — and the two tests that carry a stream through a lossy lane
failed:

```
four_unsealed_streams_carry_frames_through_loss  FAILED  conn.rs:4121
four_sealed_streams_carry_frames_through_loss    FAILED  conn.rs:4135
```

**Why, and it is not a test artifact.** The number frontier is the sender's only *cumulative* retirement
path: jumping `below` past a hole tells the sender that every range the abandoned packet carried was
delivered. It was not. The receiver has the number out of the way but not the bytes, the sender has retired
the range and will never re-send it, and the stream's prefix stops at that offset for the rest of its life.
§4.247's sentence — "its stream bytes are dropped by offset as the duplicate they are" — only holds in the
case where the packet *does* arrive later. When it is genuinely lost, abandoning the number destroys data.

So the frontier bug is real (`num=0` with 98 % repairs on a 5 % path, §4.246) and **this is not its fix**.
What a receiver needs is a way to say "these numbers arrived, that one did not, and I still owe you those
bytes" — an acknowledgement that can *name* a hole, which the current 28-byte block cannot: one cumulative
frontier, a sixty-four-number bitmap, and nothing between `below` and `largest − 64`.

**Reverted**, tree clean, 119 mhd tests green.

**Next, pre-registered as a wire change for the unreleased 6.0** (not started, and not to be started
before its own measurement): carry either **two or three received ranges** (start, length in packet
numbers) or **the offset of the oldest missing stream range** in the acknowledgement block. The first lets
the sender retire any number in the flight and makes the frontier's distance irrelevant; the second lets the
receiver abandon a number hole *and* ask for exactly the bytes it lost. The measurement that decides
between them is the same one the plan already pre-registers for P2: the lossy lane's `num` rate, repair
share, prefix advance and the cell's throughput, with the ack overhead counted (a range pair is 8 bytes of
the 1 400-byte datagram).

### 4.282 Sealing is on by default: the handshake leaves the arrival path (2026-11-11)

P1 of the fifth plan, and the first change in this record whose headline number is a latency
**improvement** measured on the product rather than a trade.

**What changed.** `sealing_enabled()` defaults to true (`MOLEHILL_MHD_SEAL=0` is the hatch); the
carrier's AEAD moved from RustCrypto's ChaCha20-Poly1305 to **`ring`'s AES-256-GCM**; and
`StreamCipher::open` now returns the plaintext instead of opening in place, which removes the caller's
`to_vec` and joins the payload with its tag inside the one allocation it already made.

**Why the AEAD had to move first: it was the whole cost.** `tests/primitives_test.rs` prices three
implementations on this host, 1 400 bytes in place:

| implementation | seal | open |
|---|---|---|
| RustCrypto ChaCha20-Poly1305 (what the carrier used) | 2 805 ns | 1 946 ns |
| `ring` ChaCha20-Poly1305 | 1 017 ns | 972 ns |
| **`ring` AES-256-GCM** (what the carrier uses now) | **671 ns** | **667 ns** |

`bulk-n` on a clean path, six rounds, one binary, the switch the only difference:

| arm | throughput | CPU |
|---|---|---|
| sealing off | 11.30 / 11.67 Gbit/s | 1.02 s/Gbit |
| sealing on, old AEAD | 6.28 / 6.23 | 1.51 |
| **sealing on, AES-256-GCM** | **9.78 / 9.81** | **1.06** |

85 % of the unsealed throughput, at CPU parity — the 3.13× §4.70 recorded was mostly the
implementation, not the idea.

**The arrival path, read from the product's own open line** (`mhd stream opened and acknowledged … us=
hs_us=`), not inferred from a cell:

| | opens | open p50 | open p99 | handshake p50 |
|---|---|---|---|---|
| sealing off | 19 221 (`churn-16`) | 1 222 µs | 1 979 µs | 1 221 µs |
| **sealing on** | 19 221 | **150 µs** | **258 µs** | **11 µs** |
| sealing off, under bulk (`cost`, clean) | 7 125 | 1 414 µs | **41 215 µs** | — |
| **sealing on, under bulk** | 6 901 | **211 µs** | **9 086 µs** | — |

The last two rows are the §4.90 defect: the pairing tail *was* the stream's own open. It is now an
order of magnitude smaller under the same load.

**What a visitor sees.** `cost` on `clean` (bulk + interactive + UDP + churn), two measured rounds each:

| arm | interactive p99 | p50 | throughput |
|---|---|---|---|
| sealing off | 48.34 / 28.88 ms | 3.51 / 2.98 ms | 9.09 / 8.92 Gbit/s |
| **sealing on** | **7.43 / 8.68 ms** | **1.54 / 1.53 ms** | 7.89 / 7.82 |

A 3.3–5.5× tail improvement for 13 % of the throughput — the trade the standing priority asks for, and
the first time this record can state one without a guard breach.

**The cells that did not move, stated as such.** `churn-16` reads p99 8.08 → **7.26 ms** (rate
2 254 → 2 427/s) with sealing, against the TCP carrier's 6.66 ms and 2 607/s in its own file: better,
not parity, and the remaining gap is not the handshake. `rr-16` reads 1.59 against TCP's 1.34 ms and
**is identical with sealing off** (1.62), so that gap is not this change. Both are cross-file readings,
each with its own A/A pair; they are directional at the percent level those floors resolve.

**The four-stripe deadlock did not reproduce.** Eleven runs of the shape that produced it on 2026-11-04
(sealed 3/6): six `striped_data_channels` and five full integration suites, 22/22 each, the last two
with sealing as the default. That is not a root cause and the switch stays for exactly that reason —
but a recurrence can now be isolated to one variable. The suite also got faster with the handshake
gone: **124 s → 87 s** for the same 22 tests on the debug build.

**A methodology trap, paid for once.** The first churn comparison of this change read "no difference"
— because `target/release/molehill` had not been rebuilt after the default flip, so both arms ran the
old binary. Rebuilt, the same comparison reads 8× at the median. **Build, then run, then read the
binary's hash** (AGENTS.md §10): a benchmark run against a stale binary measures a tree that no longer
exists.

**Committed**: the AEAD switch, the open-path signature, the default flip, the docs that state the new
per-lane forward-secrecy boundary, and the primitives rows that price the three candidates.

### 4.281 The two carriers, measured on the leg the carrier crosses: the tail is mhd's, the throughput is not (2026-11-11)

The comparison the fifth plan pre-registered, run for the first time with both arms on the right leg.
Same binary (`1729eaf`, sha256 `01e84d9f…`), same fingerprint, two runs differing only in
`MOLEHILL_DATA_CARRIER` (the pin is recorded in each result's `molehill_switches`), `--condition loss5
--condition-leg tunnel`, A/A twin in every file.

**`bulk-1`, 10-second samples, six measured rounds:**

| arm | throughput median (Gbit/s) | tunnel-link bytes / visitor byte | drops | one round |
|---|---|---|---|---|
| mhd | **0.0659 / 0.0745** (main / twin) | 1.32–1.36 | 1 147–1 334 | **round 5 carried 0 bytes in a 10.2 s window** |
| TCP carrier | **0.1062 / 0.1068** | 0.99 | 375–441 | no stall |

**`cost` (six streams: bulk, interactive, UDP, churn), two rounds:**

| arm | interactive p99 (ms) | p50 (ms) | throughput (Gbit/s) | CPU (s/Gbit) |
|---|---|---|---|---|
| mhd | **2 085 / 2 337** | **604 / 603** | 0.31 | 4.8–5.3 |
| TCP carrier | 2 510 / 3 444 | 646 / 820 | **0.46–0.54** | **0.58** |

**Three findings, and the first one ends an assumption the record has carried since 2026-11-07.**

1. **On the carrier's own leg at 5 % loss, the TCP carrier carries 1.6× what mhd carries**, with three
   times fewer drops and no stall. The published "mhd wins on a lossy path" is a visitor-leg shape
   (§4.166's own leg caveat); on the leg the carrier crosses it is not true today. The correctness of
   the *design* is not what fails here — the implementation is: mhd spends **32–36 % of its tunnel-link
   bytes on repairs** (1.32–1.36 wire bytes per visitor byte against TCP's 0.99) and still delivers
   less. That is §4.247's prefix problem, priced.
2. **What mhd does win is the interactive tail** — p99 20–30 % tighter and p50 lower on the mixed cell —
   at 1.6× the throughput and 8× the CPU. Under the standing priority (latency > throughput > CPU)
   that is the right *direction* of trade and a much smaller margin than the documentation claimed.
3. **One of six bulk rounds carried nothing at all.** iperf's own report: `bytes_sent = 0`,
   `bytes_received = 0`, a 13.8 s wall time, no socket error, drops recorded by the qdisc. A 10-second
   silence is a liveness defect, not a throughput one, and it outranks the 1.6× gap: a carrier that
   occasionally carries nothing cannot be described as slow.

**A methodology trap this run paid for.** The `smoke` profile's 3-second samples with `omit 1` give the
**opposite** answer on the same cell — mhd 0.036 against TCP 0.0084 — because three seconds is mostly
TCP's slow start. The 10-second shape is the one that measures the path; the short one measures
startup. Any future carrier comparison on a high-RTT lossy cell must use it.

**What changed in the tree.** `docs/benchmarks.md` / `.zh.md` and `docs/configuration.md` / `.zh.md` no
longer claim a lossy-path advantage: they state that only the `clean` row compares the two carriers
where neither is impaired, and that the TCP carrier has never been run on the carrier's own leg — which
this entry now has, once. `MHD-FINALIZATION-PLAN.md` (fifth version, untracked) carries the readings as
its denominator and moves the throughput criterion from "≥0.5 Gbit/s" to the three-step ladder the data
supports: kill the stall, beat 0.106, then push repairs from 32–36 % down.

**Baseline binary frozen**: commit `1729eaf`, sha256 `01e84d9f3ea4fc0d…`, at
`/home/dsh/tmp/mhd-baseline-1729eaf`; the `6ed32c1` copy is kept for the older A/B record. Artifacts
under `/home/dsh/tmp/p03*-loss5-*` (both carriers, raw iperf JSON per round, one directory per arm).

### 4.280 The plan changes its criterion: the defect we priced was the wrong one (2026-11-11)

The fourth plan's main criterion was `rate100_shallow`'s `dropped_packets`. It is retired, and the
reason is not that the defect turned out to be small — it is that **the metric was not priced against
anything a user feels**. On that cell the drops run 2 200–7 200 across sittings while throughput sits
at 0.083–0.0855 Gbit/s and does not move with them (§4.228 and every later round). Three times the
drops, the same goodput, no matching p99. It is a hygiene number: it says how much the host's queue is
being abused, not what a visitor experiences.

**What replaces it.** Latency first, per the standing priority (delays > throughput > CPU/memory):
the mixed-workload interactive `rtt_p99_ms` on `clean`, `loss1` and `loss5` **on the leg the carrier
actually crosses** (`--condition-leg tunnel`), with bulk throughput as a floor rather than a target.
The full criterion set is `MHD-FINALIZATION-PLAN.md` (fifth version), which is deliberately untracked.

**Why the old criterion could not be fixed by trying harder.** Seven mechanisms were measured against
it and all seven were congestion-control shaped — window geometry, slow-start restart, loss response,
flight accounting, evidence rules, queue gating, a delivered-rate ramp — and the two that moved the
number paid 57–100 % of the throughput for it (§4.249–§4.279). The one change in that whole series
that was **not** a congestion controller, the receiver's frontier abandonment, is also the only one
that moved anything real: `num` 0 → 978 KB/s and 61 789 → 12 timer-declared losses on a 5 % path
(§4.247). That asymmetry is the finding: the bottleneck was never where the controller lived.

**The two bottlenecks that are measured, and neither is a controller.**

1. **A visitor's open.** `open_channel` (one Noise KK per stream) is **1 129 µs at p50 and 168 ms in
   the worst second**, 99.9 % of the pairing wait, while the carrier's own send path spends 25 µs
   (§4.84, §4.90). The remedy is already in the tree, tested and inert: a stream keyed from the lane
   root needs no handshake, measured at **1 771 µs → 14 µs** and `churn-16` p99 **9.74 → 3.59 ms**.
2. **The repair prefix.** On a 5 %-loss tunnel leg the lane moves 1.3–2.1 MB/s and the application sees
   a few hundred KB/s: a hole that is re-sent every pass does not fill (§4.247). 5 % loss should cost
   5 % of the bandwidth; it costs 85–94 %.

**Decision: lane-root sealing is unfrozen.** It was frozen for two reasons, and the fifth plan records
both as bugs rather than as design boundaries — a four-stripe deadlock that is not root-caused (stall
signature `written ≫ next`, `credit_blocked=false`, `retransmits=0`), and 3.13× per-packet cost whose
6.2 µs ChaCha20-Poly1305 call §4.70 itself calls an order of magnitude above what the cipher should
cost. The user's ruling re-prices CPU and memory from target to budget; the plan therefore reopens it
with two hard conditions (striped 20/20 and four-stripe runs without the deadlock) and keeps the
switch, so a failure is one variable away from the current behaviour.

**Two designs I nearly re-proposed, already refuted — recorded so the next reader does not.** Class
aware scheduling inside the lane (§4.87: the wait is not in the picker; the handshake's packets leave
this end immediately and what they wait behind is bytes the kernel already accepted), and a depth-1
reserve per service (§4.87's arithmetic: covering the p99 needs depth ≈ 4, which is the depth §4.20
had already measured as "the belt is fed faster than it is consumed"). Both belong to the same
mistake: fixing a queue that is not where the wait is.

**Nothing is committed for the engine in this entry**: the plan document, the criterion set and the
sealing reversal are decisions, and the first measurement they require — the TCP carrier's own arm on
the tunnel leg, which has never been run — is pre-registered in the plan.

### 4.279 The kernel will not pace this path either, so the last lever is gone (2026-11-11)

The one lever left that was neither a userspace controller nor a wire change: **`SO_MAX_PACING_RATE`**,
which asks the stack to space a socket's transmissions itself. It would remove the burst without a
schedule and therefore without the wakeup granularity that made every userspace pacer thrash.

**Probe, not a design**: set ten megabits a second on every lane socket and measure `rate1000`, where a
paced lane could not possibly reach its usual throughput.

| arm | `throughput_gbps` |
|---|---|
| baseline | 0.862 / 0.888 / 0.873 |
| candidate, pacing set to 10 Mbit/s | **0.881 / 0.891 / 0.886** |
| twin, same binary | 0.870 / 0.857 / 0.868 |

**No effect at all.** The option is either refused or ignored on this path — the stack honours a pacing
rate only through `fq` on the egress, and the bench shapes with its own queue discipline.

That closes the last in-carrier possibility, and it also closes the *out*-of-carrier one that looked
easiest: a proxy cannot install a queue discipline on the host it runs on behalf of, so "let the kernel
pace" is a deployment property, not a protocol change this repository can make.

**So the position is now this, and it is final for this release line**: seven mechanisms inside the
carrier and one probe outside it, all measured, and the trade between the shallow cell's drops and its
throughput is unchanged by every one of them. The two ways forward are the ones that need a human
decision — accept the bounded defect and document it, or hand a lossy path to TCP.

**Reverted**: the probe. 116 tests pass, tree clean.

### 4.278 The lane-owned signal, measured: 294 drops at 43 % — the same trade, one more time (2026-11-11)

The controller on top of the delivered-rate field, built and measured on the two cells that decide.

| cell | arm | throughput | drops |
|---|---|---|---|
| `rate100_shallow` | baseline | 0.0833 | 2 220 |
| | candidate | **0.0361** | **294.5** (339 / 345 / 250 / 248) |
| `loss1` | baseline | 1.393 | 473 |
| | candidate | **0.0110** | 139 |

**It is the seventh mechanism and it behaves like the other six**: the shallow cell's drops fall by an
order of magnitude (2 220 → 294) and the throughput falls to 43 %; `loss1` collapses to 0.011 Gbit/s.
The one thing that makes this attempt different — the signal is measured *at the receiver*, cannot be
confused with the path's standing queue, and cannot park below the delivery rate — **did not change the
shape of the trade**.

**What that now establishes, beyond argument**: on this path shape the carrier's throughput comes from
sending without a rate limit, and its drops are the price of that. Seven mechanisms — the window at the
send point, three variants of a delay gate, a delivery-driven rate, a doubling ramp, and a receiver
reported rate over a **new wire field** — all pay between 57 % and 100 % of the throughput to reduce the
drops, and the best of them (the doubling ramp, §4.272) reached the target and still lost 61 %.

**My recommendation, stated plainly**: stop trying to control the rate inside the carrier. The two
honest ways forward are the ones that need a human decision:

1. **Accept the bounded defect** and close the release with it documented: 2 000–7 000 drops against the
   peers' 16 on one cell, at 0.083 against 0.095 Gbit/s, with no storm, no wedge, and every other cell
   at or above the baseline;
2. **Open one fixed boundary** — a lossy path handed to TCP, or pacing done by the kernel (`fq`) rather
   than by this code — both of which remove the trade instead of paying it.

**Kept in the tree**: the wire field of §4.277 (`4fcc43a`), which is correct, tested, and **inert until
a controller ships**. It is four bytes per acknowledgement and no reader; reverting it is one commit if
the decision is to close without a rate controller, and re-applying the measured controller is the diff
recorded in this entry.

**Reverted**: the controller. 116 tests pass, tree clean.

### 4.277 Found it: the ack layout was written twice, and only one of them grew (2026-11-11)

The backtrace the last entry asked for, and it named the line: **`udp_batch.rs:218`, the `Span::Staged`
arm** — `&buf[off..off + len]` with `off + len = 1079` against a run buffer of 1075. So a staged span
claimed **exactly four bytes more than the packet held**, which is the ack's growth and nothing else.

The cause is duplication. `wire::encode` writes the ack block **by offset** and `wire::encode_stream`
writes the same block **field by field**:

```rust
out.extend_from_slice(&block.largest.to_le_bytes());   // 4
out.extend_from_slice(&block.below.to_le_bytes());     // 4
out.extend_from_slice(&block.bits.to_le_bytes());      // 8
out.extend_from_slice(&block.stream.to_le_bytes());    // 4
out.extend_from_slice(&block.prefix.to_le_bytes());    // 8   — 28 bytes
```

`head` reserves `HEAD + ACK` (32 now) and `total` is what `encode_stream` returns, so every
acknowledgement-carrying **stream** packet claimed four bytes it never wrote. Control packets were
fine, which is why only stream traffic panicked, and why the packet's `len` field — written from the
frame's own arithmetic — looked correct while the *packet* was four bytes short.

**Fixed** by writing the delivery report in `encode_stream` as well, and **116 tests pass** with the
wire field in place. The two false diagnoses before this one (§4.275, §4.276) were both guesses about
*where*; the backtrace took one command and named the line.

**Committed**: the field, both encoders, the round-trip case that carries a non-zero value, and a
comment at the hand-written layout saying why it must be kept in step. This is a 6.0 wire change, and
6.0 is unreleased — the boundary permits exactly this.

**Next**: the controller on top of it — the receiver's accounting, the follow-and-ramp pacer — and then
the two cells that decide whether a lane-owned signal does what six path-owned ones could not.

### 4.276 §4.275's diagnosis is refuted: the constants *are* derived, so the panic is unexplained (2026-11-11)

The search §4.275 pointed at — "the buffer that stages a packet's header is sized from something that
did not follow the ack's growth" — was run, and it is wrong:

- `MAX_STREAM_PAYLOAD = MAX_DATAGRAM - HEAD - ACK - STREAM` and `MAX_SEALED_PAYLOAD = MAX_STREAM_PAYLOAD
  - SEAL_TAG`, both **derived**. Growing `ACK` by four shrinks the payload by four, and a full
  acknowledgement-carrying packet is still exactly `MAX_DATAGRAM`.
- `MHD_OVERHEAD = HEAD + ACK`, also derived.
- `Frame::extra()` does not mention `ACK` at all.
- The run buffer is `Vec::with_capacity(SEND_RUN * MAX_DATAGRAM)` and grows on push, so a reserved
  capacity cannot be overrun by construction.

So the panic at `udp_batch.rs` is **not** a stale constant, and the honest state is that its cause is
unknown. My §4.275 named a mechanism with more confidence than the evidence carried — the second time
in this record that a plausible reading was promoted to a diagnosis before it was checked (§4.252,
§4.254 are the others).

**What the next attempt must do first**, and it is one command: apply the four-byte ack growth and run
`cargo test --lib pump::lane_tests::a_stream_carries_a_hundred_round_trips` with `RUST_BACKTRACE=1`,
then read the *span offsets and lengths* in the frame that panicked. Guessing produced two wrong
diagnoses; a backtrace is one command.

**Reverted**: `src/` is byte-identical to `6ed32c1`, 116 tests pass, tree clean.

### 4.275 The wire field's real blocker is the staging buffer, not the GSO rule (2026-11-11)

§4.274 named two ways past the batching and preferred the smaller: **shrink the stream payload by
four bytes when an acknowledgement rides along**. Both were done — the field, the receiver's
accounting, the sender's follow-and-ramp control, and the four-byte clamp — and the suite still failed,
with a different index:

```
range end index 1130 out of range for slice of length 1126   (udp_batch.rs:291)
```

**That is not the equal-segment rule.** `send_gso` accepts a shorter tail and refuses a longer one by
returning 0, which the pump turns into `send_spans` — it cannot panic. The panic is in the iovec build:
`&buf[hdr_off .. hdr_off + MHD_OVERHEAD]` runs past the staged buffer, and `MHD_OVERHEAD` is
`HEAD + ACK`. So the buffer that stages a packet's header is **sized from something that did not
follow the ack's growth**, and every packet whose header lands near the end of it panics.

**What that means**: the wire change is not blocked by a design question any more, it is blocked by a
buffer-size invariant that spans `conn.rs`, `dgram.rs` (`Span::Split`) and `udp_batch.rs`. Finding it
is a two-line fix at the right constant, but it is a *staging* invariant, and getting it wrong in the
last call of a long session is how a wire change becomes a memory bug. It wants a round of its own,
and the search starts at whatever allocates the staged buffer for `Span::Split`.

**Reverted**: `src/` is byte-identical to `6ed32c1`, 116 tests pass. Recorded here: the four-byte clamp
is not enough on its own, the panic is a staging-buffer overrun rather than a segment-size refusal, and
`MHD_OVERHEAD = HEAD + ACK` is where the search starts.

### 4.274 The receiver's delivery report: designed, wired, and blocked by the GSO batching (2026-11-11)

The lead every reading in §4.270–§4.273 pointed at, attempted. The design: **the receiver reports the
rate at which this connection's bytes are arriving**, four bytes added to the ack block, and the
sender paces a tenth above it with a tenth of deadband.

It is the right signal by construction: the sender's own send rate is its own choice, and the round
trip it measures carries whatever queue the path holds for everything else — only the receiving end
sees arrivals. It also cannot park below the delivery rate, because the delivery rate *is* the
measurement.

**Built and unit-tested:**

- the field in `wire::Ack`, in both codecs, with the round-trip case carrying a non-zero value so a
  decode that dropped it would fail;
- receiver-side accounting: bytes arriving per window, the window sized to one round trip and
  clamped to 5–100 ms, the rate published in every acknowledgement;
- sender-side control: **follow** the report (a tenth above, a tenth of deadband), with the doubling
  ramp covering the time before the first report arrives;
- `the_pace_follows_the_peers_delivery_report` passes: a report of 4 MiB/s moves the rate to 4.4, and
  a report a fifth lower brings it down.

**And it breaks the GSO batching.** Four extra bytes make an ack-carrying packet larger than the
packets before it in the same run, and `udp_batch.rs` sizes every segment from the *first* span:
"range end index 1079 out of range for slice of length 1075". That is the same family as the
historical B defect (§4.210, fixed in `27c9793`), reached from the other side — the batch accepts a
shorter tail, not a longer one.

**So the wire change needs one of two things first**, and both are small and neither is this round:

1. **Split the run when a packet is larger than the first** — a change in `src/transport/udp_batch.rs`,
   which KCP also uses, so it wants its own measurement;
2. **Size the stream payload four bytes down when an acknowledgement rides along**, so no packet in a
   run is ever larger than a plain one — local to this carrier, and the smaller change.

**Reverted**, so the tree is not left mid-change: `src/` is byte-identical to `6ed32c1`, 116 tests
pass. The design and the two ways to unblock it are recorded here, which is the whole of what this
round produced — and it is more than the previous six had, because the signal is now known to be
the right one rather than hoped to be.

### 4.273 Three gate variants, one outcome: the drops fall and the rate lands at 39 % (2026-11-11)

The refinement §4.272 pointed at: gate the ramp on whether the queue is **growing** rather than
merely present, since a shaped path stands with a queue of its own and "smoothed above the minimum"
is true almost always. Implemented, unit-tested (the ramp still climbs off the floor), measured.

| cell | arm | throughput | drops |
|---|---|---|---|
| `rate100_shallow` | baseline | 0.0833 | 4 572 |
| | candidate | **0.0329** | **71.5** (61 / 457 / 39 / 82) |
| `loss1` | baseline | 1.348 | 500 |
| | candidate | **0.0110** | 142 |

**Three gates, three times the same shape.** Presence-only (§4.272), growth-only (this one), and the
variant with no loss term all land between **46 and 72 drops at 39 % of the baseline's throughput**, and
all three collapse `loss1` to about 0.011 Gbit/s. The consistency is the result: this pacer's shape —
a rate led by delivery, damped by delay — costs about three fifths of the throughput on the one cell
it fixes, and loses a lossy path entirely, **whichever way the gate is written**. Re-tuning the gate
is not the missing piece.

**What the numbers now say precisely**: the drops target is *reachable* (46–72 against the peers' 16,
inside "at most four times"), the throughput cost is not acceptable, and the thing that would make
both true at once is a **queue signal belonging to this lane** rather than to the path. In this design
that means the receiver reporting something the sender cannot otherwise learn — a delivery rate, or a
timestamp echo — which is a **wire addition**.

**That is inside the fixed boundaries** — "wire changes only into the unreleased 6.0" is a permission,
not a prohibition, and both ends are this repository. It is also a bigger change than one round:
a frame field, both codecs, the interop cases, and the measurement. It is now the only lead that has
not been tried, and it is the one every reading in §4.270–§4.273 points at.

**Reverted**: `src/` is byte-identical to `6ed32c1`, 116 tests pass.

### 4.272 The doubling ramp meets the drops target for the first time — and pays 61 % of the throughput (2026-11-11)

The one thing every earlier attempt never gave the rate: **it doubles per round trip until the path
first asks for less**. That plus the departure schedule of §4.271, measured on both decisive cells.

| cell | arm | throughput | drops |
|---|---|---|---|
| `rate100_shallow` | baseline | 0.0836 | 7 226 |
| | **candidate** | **0.0325** | **46.5** (76 / 188 / 17 / 0) |
| `loss1` | baseline | 1.429 | 438 |
| | candidate | **0.0115** | 232 |

**The drops target is met, for the first time in this record.** 46.5 against the peers' 16 is inside
"≤ 4 × the peers", and the baseline's 7 226 is two orders away. Nothing else has ever come close
without collapsing somewhere else.

**And it costs 61 % of the throughput on that cell, and everything on `loss1`.** The reason is the
same wall the delay-driven attempt hit (§4.258), now with a working ramp in front of it: the only
signal this carrier has for "stop doubling" is `smoothed > min_rtt + min_rtt/4`, and on a shaped path
whose queue fluctuates that is true most round trips. So the ramp stops almost immediately on `loss1`
and backs off once a round trip until it is at the floor, while on the shallow cell it stops at the
right place and holds the drops down.

**That is the sharpest statement of the whole problem this record has**: the carrier can find the
right rate, and it gets there by watching a delay signal that cannot tell *this lane's* queue from a
path that always has one. Everything else — the schedule, the slot accounting, the ramp, the harness —
is now built and measured. What is missing is a **queue signal that belongs to this lane**, which in
this design means either a rate sample the receiver reports back or a timestamp echo — a wire change,
and therefore 6.0 business.

**Reverted**: `src/` is byte-identical to `6ed32c1`, 116 tests pass.

### 4.271 The pacer now works to spec and still parks — the fault has moved from the gate to the ramp (2026-11-11)

Rebuilt as a departure schedule with the two bugs of §4.270 fixed: **the slot is spent where the
datagram is built** (`transmit_stream`, after the pick survives the key and seal checks, and only for
non-repair picks), and the schedule is driven by the pump's own clock. The harness also learned to
say when it is *not* pacing (`Link::new` switches it off, and a test that is about loss recovery no
longer measures a paced lane by accident), and the loss pattern had to move its counter onto the link:
counting inside one `pump_lossy` call meant the divisor was never reached once a pacer built about one
datagram per pass — **the pattern dropped nothing and the test passed while testing nothing**.

**And the pacer's own test passes now**: told to hold its floor of 512 KiB/s over a second of virtual
time, a lane releases ~389 datagrams, measured, within the band. That is the first fair reading of a
pacing mechanism in this record.

**The bench then fails it the same way §4.260 failed:**

| cell | baseline | candidate |
|---|---|---|
| `rate100_shallow` | 0.0822 / 2 078 drops | **0.0032 / 0 drops** |
| `loss1` | 1.428 / 417 drops | **0.0032 / 97 drops** |

Both collapse to **3.2 Mbit/s — the pacer's floor** — and stay there. So the gate is right and the
*controller* is wrong: `pace_observe` sets the rate to 1.1 × what the path carried, the lane is sitting
at the floor so it carries the floor, and the tenth-of-a-bit-per-round-trip climb is far too slow to
escape an equilibrium it starts inside. The mechanism is still not disproven; the ramp is.

**What that means for the question I was asked** — *is it unfixable?* — is now sharper than it was:
the plumbing is done and measured (schedule, slot accounting, harness, self-test), and the remaining
defect is a named piece of arithmetic with an obvious replacement: **grow like slow start until the
first loss or queue signal (×2 a round trip), not ×1.1 from the floor**, which is the same rule the
window already uses and the one thing every failed attempt never gave the rate.

**Reverted** so the tree is not left worse: `src/` is byte-identical to `6ed32c1`, 116 tests pass.

### 4.270 Is it really unfixable? No — and the §4.260 dismissal was not fair (2026-11-11)

Asked whether the shallow cell is closed for good, the honest answer is **no**, and the reason is
uncomfortable: one of the five mechanisms was judged on numbers that could not have described it.

**§4.260's pacer measured 0.0006–0.0013 Gbit/s against a floor it sets for itself at 512 KiB/s
(≈4 Mbit/s).** A mechanism running *below its own floor* has not been tested; its implementation has
been. Dismissing the family on that reading was my error, and it is the same error this record already
caught twice (§4.252, §4.254) — a number read as a property of the mechanism when it was a property of
the code around it.

**So the pacer was rebuilt as a departure schedule and measured first.** Instead of a bucket topped up
by elapsed time (the arithmetic that can drift silently), it keeps one instant and one gap: a datagram
may leave at `pace_next_at` at the earliest, and the next slot is that instant plus the gap. A test asks
it to hold 512 KiB/s and counts what leaves in a second of virtual time.

**That test found a real bug, then found a second one, and both are the reason the earlier attempts
looked like the mechanism failing:**

1. **Slots were spent by passes that carried no data.** `next_stream_range` runs on *every* pass,
   including the acknowledgement-only ones, and the first version consumed a slot whenever it was
   *asked*. A lane builds several acknowledgement passes for every data one, so a rate of 388
   datagrams a second released **54** — the mechanism throttled to a seventh of what it was told,
   which is precisely the §4.260 signature.
2. **Consuming the slot only for a datagram that carries data fixed that and overran the other way**:
   the same second then released **960**, so the gate is not holding at the departure boundary either
   — the consumption point and the place the pump's clock actually advances are not the same instant,
   and a per-slot schedule cannot be driven by a clock that only moves when a packet is built.

**Where that leaves the question**: the arithmetic of the schedule is exact (the connector reports
exactly the rate it was told to hold), the gating is not yet right, and the mechanism itself has still
never been judged on a fair reading. That is a *bug to finish*, not a wall — and it is the first time in
this record that the remaining work is a specific, localised defect rather than a direction to search.

**Nothing committed in the engine**: the work in progress was reverted, 116 tests pass. The two bugs
above are written down because they are the map: the slot must be consumed at the moment a datagram is
handed to the socket, not when a pass asks, and the schedule must be driven by the pump's own clock.

### 4.269 The last item on the list: a full loss table refuses nothing (2026-11-10)

`MAX_LOST` is 4096 declared-but-unreaped records. What happens at the cap was the last question on
the correctness list, and the one with the worst failure mode: a `declare_lost` that *refused* when
the table was full would be a packet sent and never repaired — invisible, because nothing else in the
carrier would ever ask about it again.

`the_declared_loss_set_stays_bounded` drives 4 160 losses through `on_sent` + `declare_lost` and
asserts both halves: **every declaration is recorded** (no silent refusal) and **the set stays at or
below `MAX_LOST`**, with the records it reaps going with it. `reap` runs *before* the insert, so the
loss it is asked about now is the one that gets the room — which is the correct order and was worth
pinning, because the opposite order passes a test that only counts.

**116 tests.** No engine change.

**The correctness list is now empty.** Five path shapes (§4.261–§4.268) and this bound were the places
where a bug would have been invisible in every bench cell; six of them passed on the first honest
test, and the two that did not (§4.252, §4.254) were the harness rather than the carrier. That is the
strongest statement this record can make about the engine, and it was bought by testing the *test*
first each time.

### 4.268 Four streams share a lossy lane without starving, and it is now pinned (2026-11-10)

A lane has **one** repair queue and **one** window for all its streams, so a stream whose packets keep
being declared lost can spend the lane on itself. Every multiplexed measurement in this record has
been on a clean or a shaped path (`a_multiplexed_stream_carries_four_streams_without_losing_bytes`
runs four streams through the real pump, and drops nothing); none had four streams competing **under
drops**.

`four_streams_share_a_lossy_lane_without_starving` puts four 6 KiB streams on one lane with one
datagram in forty dropped and asserts two things: **all four finish**, and **when the first one
finishes, every other has at least a quarter of its bytes**. Both hold — so the carrier's repair queue
is not first-come-first-served to the point of starvation, which is the property a single-queue design
is most likely to break and the one no measurement would have shown on a clean path.

**115 tests**, no engine change.

**Where the coverage now stands** after this run of correctness work (§4.261–§4.268): reordering with
and without loss, the `u32` number wrap, half-close in both directions, an abandoned accepted stream
and its reset, and four streams under drop contention. Each was a place where a defect would have been
invisible in every bench cell, and none found one.

### 4.267 §4.266 answered: the reset is queued, and the harness was hiding it (2026-11-10)

The isolated test §4.266 asked for exists now and **passes**: an accepted stream that owes bytes when
it closes stays in the table, no reset is queued yet, and the hold's expiry retires it **and** owes
the peer a reset. So the state machine is correct and there was no defect — the three `Link` attempts
were seeing something else.

**What they were seeing**: `Link::pump` drives both ends, so the bytes the abandoning side "owed" left
during the same pump pass. By the time the hold expired, nothing was owed, the close had become a
graceful `fin`, and a `fin` is not a `reset` — which is why `resets` stayed empty and the stream left
the table on the graceful path. The harness was right and the test's premise was wrong.

**The isolation is what made it visible**, and it is also two facts worth having in the suite:

- **A stream's lifetime is decided by what it owes, not by who closed it.** The hold exists because an
  unacknowledged tail would otherwise keep a lane's buffer for the connection's life; a stream with
  nothing owed does not need it.
- **An accepted stream is named by the peer's odd number** — actually by the *dialer's* numbering, so
  an acceptor refuses an even id outright. That was the other half of the three failures: my first
  attempts used `id: 4` on an accepting connection, and the frame was rejected before any of the reset
  logic ran.

`114` tests now, no engine change. §4.266's question is closed.

### 4.266 An open coverage question: the receiving end of an abandoned stream (2026-11-10)

Three attempts at a test for "the peer abandons a stream it owes bytes on, and this end learns it",
and all three saw the stream disappear from the peer's table **without a reset being queued**. That
is either the harness or a gap, and I am recording it as a question rather than guessing a fourth
time — the working rule is three attempts, then write it down.

What is known, and it is not nothing:

- `reap_abandoned` queues the reset only when `abandoned && send.held() > 0 && now - abandoned_at >=
  ABANDON_HOLD`, and it retires the stream in the same step (`HANDOFF-archive.md` §4.112's rule).
- `close_stream` sets `abandoned`, stamps `abandoned_at` from the **real** clock, releases the receive
  half, and calls `settle`, which queues a `fin` once `unacked() == 0`.
- In the harness, a stream that B wrote 6 KiB on and immediately closed was gone from `streams`
  before the hold expired, with `resets` empty — so either `settle` retired it (a graceful end, which
  needs `unacked() == 0` and therefore means the write did not queue) or something else removed it.
- The third attempt derived its deadline from the stream's own `abandoned_at` and still saw it gone,
  which points away from the clock and towards the close itself.

**Why it matters**: if a stream that owes bytes can be retired without telling the peer, the peer
keeps a half-open stream for the connection's life — the exact condition the reset exists to prevent,
and the reason `close_stream`'s doc comment says a peer that never sees one "keeps a dead stream".

**Next step, and it is small**: a unit test on `Conn` alone (not through `Link`) that writes, closes,
asserts the stream is still in the table, then calls `on_timeout` past the hold and asserts a reset is
queued. That isolates the state machine from the harness's two clocks, and the existing
`a_reset_leaves_even_with_bytes_still_unsent` is already the shape of it on the issuing side.

**Nothing committed**: the engine is byte-identical to `6ed32c1`, 113 tests pass, and the three
attempts left no test behind.

### 4.265 The kernel send buffer is not the lever either, and the cell's own noise is the story (2026-11-10)

The last unmeasured thing on the send side: the socket's send buffer, thirty-two megabytes, which
lets a lane hand the qdisc everything it has before anything blocks. A quarter of a megabyte makes
the send path wait instead, and a wait shows up as queueing delay rather than as a drop — which is
the right direction for this project's first priority.

**Measured on `rate100_shallow`, four rounds, baseline interleaved:**

| arm | throughput | drops |
|---|---|---|
| baseline (32 MiB buffer) | 0.08345 | 2 054 (1 885 / 2 465 / 1 927 / 2 182) |
| candidate (256 KiB) | 0.0825 | 2 480 (2 364 / 2 104 / 7 389 / 2 596) |
| twin, same binary | 0.0833 | 2 416 |

**The candidate sits on its own twin to within the noise**, so the buffer moved nothing. That is a
result about the *cell* as much as about the change — and it is the most useful reading of the whole
day: **this cell's drops range from two thousand to seven thousand five hundred round to round** on
the same binary against the same baseline, and every "improvement" or "regression" of a few thousand
in this record is inside that range. The peers' sixteen is not inside it; that gap is real and no
lever in this carrier closes it.

Reverted, because a neutral result does not justify a product behaviour change whose effect on the
throughput cells was never measured. The engine is byte-identical to `6ed32c1`, 113 tests pass.

**The ledger of levers, now complete on the send side**: window geometry (§4.249, §4.255, §4.256),
rate from delay (§4.258), rate from delivery (§4.260), burst size (§4.264), kernel send buffer (this
one). Every one is either worse or neutral, and the last two say why the others could not win: the
carrier is not dropping because of how it shapes its own sending — it is dropping because it sends at
the path's rate into a buffer that is smaller than the path's bandwidth-delay product.

### 4.264 The burst size is already at its optimum, and the curve is steep on both sides (2026-11-10)

Six controllers failed because they adjust *how much* may be outstanding. `SEND_RUN` — how many
datagrams one pass hands the kernel — adjusts *how it is delivered*, which is the one thing on the
send side that is neither a window nor a rate. Forty-four datagrams is sixty kilobytes in one
syscall: forty-three per cent of a hundred-megabit shaper's eleven-millisecond buffer, from one lane.

**Both directions were measured, and both are worse.**

| `SEND_RUN` | `rate100_shallow` throughput | drops | baseline, same round |
|---|---|---|---|
| **8** | 0.0791 | **15 380** | 0.0830 / 2 676 |
| **44** (as shipped) | 0.0830 | **4 852** | — |
| **88** | 0.0464 | **124 600** | 0.0837 / 7 274 |

Smaller is three times worse and larger is twenty-five times worse, with throughput falling in both
directions. The shape is worth recording because it is not the one intuition suggests: eight datagrams
per flush wakes the pump five times as often, the pump falls behind, and the queue that builds is
larger than the one a big burst would have made; eighty-eight hands over a hundred and twenty
kilobytes at once and overruns the buffer outright.

**So `44` is at the optimum of its own parameter, and the shallow cell's drops are not a burst-size
problem.** That closes the last cheap lever on the send side: the window, the rate, the ramp, the
delay signal and the burst have each been measured, and the trade between drops and throughput stands
where it did.

**Reverted**: the engine is byte-identical to `6ed32c1`, 113 tests pass.

### 4.263 The soak passes: no wedge, no leak, and a drift the twin shares (2026-11-10)

§4.257 left the soak undone because nothing had landed. It was run anyway, on the unchanged engine,
because "every guard with evidence" is what F4 is for — and it is the one gate that can only be
answered by the clock. **69 minutes, 24 samples, both arms.**

| | `molehill` | twin `molehill~aa` |
|---|---|---|
| `wedge_count` | **0** | **0** |
| `drift_rss_mib_per_min` | **0.1238** | 1.2996 |
| `drift_fds_per_min` | 0.0844 | 0.1489 |
| `drift_threads_per_min` | **−0.0068** | −0.0068 |
| `rss_peak_mib` | 128–140 | 149–167 |
| `fds_peak` | 55–63 | 55–62 |

**Zero wedges, no thread growth, and a drift the twin shares** — the twin reads ten times the RSS drift
of the candidate while running the same bytes, so the number is the run's noise, not the carrier's
leak. Both are far below the model's own floors, which is why the run reports no failures.

**One caveat, from the runner itself**: on `soak|clean#2` the `mean_carried_packet_b` difference is
15.6 % against a 5 % floor, and the tool says about 38 rounds would be needed to resolve it. That is a
statement about the experiment's power on a single round, not about the engine, and it is recorded
rather than rounded away.

**F4 is therefore complete on the baseline engine**: `just check`, `interop`, `l3-accept`, integrations
3 × 22/22 on both carriers, the striped cell 20/20, the soak above, and `capacity` as the one guard
that is bimodal on either arm (§4.257).

### 4.262 Two boundaries the suite had never crossed: the number wrap and the half-close (2026-11-10)

Continuing the correctness work §4.261 started, on two properties that were simply not covered.

**The packet number is a `u32` on the wire**, and it wraps once per connection after four billion
packets. Every comparison against it — the cumulative frontier, the sixty-four-number bitmap, the
retirement walk, `number > ack.largest` — is correct everywhere except there. Both ends are now
seeded eight numbers below the wrap (test-only `Recovery::seed_number` and `AckSet::seed_below`), an
8 KiB transfer crosses it in the first few packets, and it **passes**: every byte arrives, the
frontier ends above zero, and nothing is declared lost on the way through. That is coverage the
carrier did not have, and it cost a helper on each side.

**A half-closed stream still carries the other direction**, which is the ordinary shape of a request
and a response. One end writes 4 KiB and sends `fin`; the other, *after* that `fin`, writes 3 KiB
back; the closed end reads it. It passes — so "finished" and "retired" are not the same word in this
engine, which is the property that would have been silent if it were wrong: a stream retired on its
first `fin` loses the answer and the reader sees a short reply rather than an error.

**Neither found a defect**, and that is worth as much as finding one: both are places where a bug
would be invisible in the bench cells (a 4 GiB transfer is not in any scenario; a request/response
stream is not what `bulk-1` measures) and would surface only in a long-lived connection or a real
workload. `113` tests now, no engine change.

**What is left on this list**: `MAX_LOST` (4096 records) overflowing, a remote reset while bytes are
still in flight, and `fin` after `reset`. Each is a unit-level question with the harness as it
stands.

### 4.261 The carrier tolerates reordering, and now says so (2026-11-10)

With the five control mechanisms closed, the round turned to a property none of them had touched:
**this carrier had never been tested against a path that reorders.** Every loss test dropped a
datagram — absence — and a late datagram is a different event: every rule that reasons about "later
packets" has to tell one from the other.

`Link` grew `reorder_every`: one datagram in five arrives six milliseconds behind the two that
followed it, which is the shape a burst spread over two queues has. Two tests came with it, and the
engine — unchanged, byte-identical to `6ed32c1` — passes both:

- **`a_reordering_path_carries_the_stream_without_repairing`**: 24 KiB arrives whole and in order,
  and the only bytes sent twice are **two segments of probe**, not repairs (`sent_repair_bytes` ≤
  2 × `MAX_STREAM_PAYLOAD`, `dup=0` at the receiver). A carrier that confused late with lost would
  have spent the window repairing a path that lost nothing, and the bound is what catches that.
- **`a_path_that_reorders_and_loses_still_carries_the_stream`**: the same reordering *plus* one
  datagram in twenty dropped. It completes. The two rules interact — one that treats late as lost
  mints repairs, one that treats lost as late never repairs — and this is the first test where both
  are exercised at once.

**This is the first carrier-level property added since §4.250**, and it cost nothing: no engine
change, two tests, one harness field. That is the shape of the work that is still available while the
shallow cell's trade stands — the carrier's *correctness* under path shapes it has never seen, rather
than its rate on the one it has.

### 4.260 The delivered-rate pacer throttles to a megabit, and the family has no survivors (2026-11-10)

§4.259's prerequisite was met first: **the lossy pump now lets time pass between datagrams**
(`9afdc99`), so a timed rule can be exercised at unit level at all. With that in place the fifth
mechanism — rate = delivered × 1.1, bucket two segments, no ramp, no queue signal, no cut on loss —
was re-applied, and it got much further: **108 of 109 tests pass**, one accounting assertion apart
(`a_loss_re_sends_the_hole_and_not_what_follows_it` counts three segments re-sent where it expects
one).

**The bench ends it:**

| cell | arm | `throughput_gbps` | drops |
|---|---|---|---|
| `rate100_shallow` | baseline | **0.0830** | 4 852 |
| | candidate | **0.0006** | **0** |
| `loss1` | baseline | **1.412** | 464 |
| | candidate | **0.0013** | **86** |

Zero drops on both cells and **one hundredth of the throughput**. The mechanism does what it says —
it never sends faster than the path carried — and the implementation throttles far below its own
floor (0.6–1.3 Mbit/s against a 512 KiB/s floor), which is a bug I can see the shape of and cannot fix
in this round: the bucket's refill is driven from `pace_at`, which every picker call resets, so a
burst of calls that all refuse leaves almost no elapsed time to earn tokens from.

**Reverted.** `src/` is byte-identical to `6ed32c1`, 109 tests pass.

**Five mechanisms, five failures, and no survivor:**

| mechanism | shallow | lossy |
|---|---|---|
| window at the send point (§4.249) | 39–43 drops, +7.7 % | zero bytes |
| subset (§4.255) | untested | 98 477 / 131 072 |
| subset + limited transmit (§4.256) | 0 drops, −64 % | 0.15 against 1.45 |
| delay-driven rate (§4.258) | no change | 0.0304 against 1.44 |
| delivered-rate (§4.260) | 0 drops, −99 % | 0.0013 against 1.41 |

Every one of them buys drops with throughput, and the exchange rate is terrible — the best was 0 drops
for two thirds of the rate. **That is now the finding, not the failure**: on this path shape, the
carrier's drops are the price of its throughput, and no controller in the five tried breaks that
trade. Changing the trade needs something outside all five — a path signal the carrier does not have
(the shaper's own queue depth), a send path that can be shaped without being asked (kernel pacing), or
a decision to route a lossy path another way — and each of those is either outside the fixed
boundaries or a new wire capability.

### 4.259 A pacer that cannot park, and the harness that cannot run it (2026-11-10)

The fifth mechanism, designed against §4.258's failure rather than in spite of it: **the rate is
what the path has been carrying, times 1.1** — no ramp, no queue signal, no cut on loss. By
construction it cannot park below the delivery rate, which is what killed the delay-driven pacer; it
can only fail to improve. Its target is the burst: six segments at once overflow a shaper's buffer,
one at a time does not.

**It cannot be tested yet, and that is the finding.** The suite goes from four failures to four
different failures to four, depending on whether the bucket holds one segment or two: every test that
polls `poll_transmit` in a loop with a frozen clock is a test a pacer cannot pass, and the set of
those tests shifts as the bucket's shape changes. This is not the mechanism being wrong — the harness
models the *wire* in time (one `Link::SPACING` per datagram) but not the *sender*: a caller may poll a
thousand times at one instant, which no real pump ever does.

**So the prerequisite is a harness change, not a protocol one**: the direct-poll helpers have to
advance time per datagram the way `pump_spaced` already does, and then a pacer's refill is a thing the
suite can exercise. That is a bounded piece of work — seven `poll_transmit` sites in the test module —
and it is the next step, ahead of any sixth mechanism, because without it every pacing design is
unmeasurable at unit level and has to be judged on bench alone (which is how three attempts got as far
as they did before failing on a different cell).

**Reverted**: the engine is byte-identical to `6ed32c1`, 109 tests pass. The mechanism is recorded here
with its design intact, because it is the one of the five that cannot fail by construction — and it is
worth finishing the harness to find out whether that matters.

### 4.258 The pacer parks on a lossy path, and the delay signal is why (2026-11-10)

The fourth mechanism, and the first that does not touch the window: **a rate**, held in a token
bucket, gating new data at the picker while repairs and probes pass untouched. Bucket two segments,
starting full — an empty bucket can never send a lane's first packet, which cost a suite run to
learn. The rate starts at what the opening window supports over `min_rtt`, doubles once per round
trip while the path shows no queue, cuts when it does.

**Unit suite: 109 green.** The whole family of harness bugs it exposed is worth keeping: the lossy
pump now counts **data** datagrams rather than every datagram, because with one data packet per pass
and its acknowledgement behind it a one-in-twenty pattern takes only acknowledgements — the test
passed while testing nothing (`pump_lossy`, and a matching `loss_data_every` on `Link`).

**Bench, two variants, both fail:**

| cell | arm | `throughput_gbps` | drops |
|---|---|---|---|
| `loss1` | baseline | **1.441** | 448 |
| | cut on loss **or** queue | 0.0304 | 265 |
| | cut on queue **only** | **0.0304** | 232 |
| `rate100_shallow` | baseline | 0.0832 | 6 788 |
| | cut on loss **or** queue | 0.0821 | **3 274** |
| | cut on queue **only** | 0.0816 | 5 500 |

Removing the loss cut changes nothing on `loss1` — the two variants are identical to three digits —
so the collapse is the **queue gate itself**, not the loss response: the rate doubles, a smoothed
round trip above `min_rtt + min_rtt/4` cuts it, and on a shaped path whose queue fluctuates the gate
closes most round trips, parking the rate near where it started. 3.8 MB/s against the path's 181.

The shallow cell's drops improved once (6 788 → 3 274) and not the second time (5 500), and neither
is within two orders of the peers' 17, so there is no version of this worth keeping.

**Reverted whole.** The plan's guard is "not below the baseline on any lossy cell", and `loss1` is
thirty times below it; that is not a tuning gap, it is the delay signal being unable to tell a
standing queue from a path that always has one — the same wall the third plan hit in §4.230–§4.231.

**Two families are now closed by measurement rather than by opinion**: the window moved to the send
point (§4.249, §4.255, §4.256) and the rate derived from delay (§4.259). Both fail on the same cell
in the same direction, and the second one shows why the first was never going to work either — on
this path shape, "is there a queue?" answers yes most of the time.

### 4.257 F4's mechanical close-out on the baseline engine, and capacity is bimodal (2026-11-10)

With the window family closed and the tree byte-identical to `6ed32c1`, the fourth plan's §七 regression
list was run end to end. Everything that can be green is:

| gate | result |
|---|---|
| `just check` | **exit 0** (full chain: fmt, clippy ×3, machete, ruff, pyright, selfcheck 791, the serial suite, audit, deny, outdated) |
| `just interop` | **exit 0** (the three dialect-refusal cases) |
| `just l3-accept` | **exit 0** (lane lending, `lend = false`, the lane cap) |
| integrations, `MOLEHILL_DATA_CARRIER=mhd` | **3 × 22/22**, 91.21 / 93.29 / 93.32 s |
| integrations, `MOLEHILL_DATA_CARRIER=tcp` | **3 × 22/22**, 81.13 / 81.42 / 82.01 s |
| striped cell | **20/20** |
| `capacity` | **bimodal — see below** |

**`capacity` does not reproduce 8/8 reliably, on either arm, with the same binary.** Three runs:

| run | `molehill` streams / headroom | twin `molehill~aa` |
|---|---|---|
| 1 | **4 / 50 %** | 8 / 0 % |
| 2 | **4 / 50 %** | 8 / 0 % |
| 3 (two rounds) | 4 / 50 %, then **8 / 0 %** | 8 / 0 %, then **1 / 87.5 %** |

The twin reaching **one** stream with 87.5 % headroom is the telling one: both arms carry the same
bytes, and the ramp is the thing that varies. So the plan's "capacity 8/8" guard is **not measurable
as a pass/fail on a single run in this sitting** — a conclusion about the harness, and one that has
to be written down rather than averaged away. What it is *not* is a regression from this work: the
engine is byte-identical to the commit the earlier 8/8 was measured on.

**Soak was not re-run**, and §七's own condition says why: it is required when a controller or the
scheduler has changed substantially, and nothing landed. That is the one item of F4 deliberately left
undone, recorded here rather than skipped silently.

**定型 is not claimed.** §五.7 asks for the defect fixed and every guard with evidence; the defect is
known and bounded (2 000–7 000 drops against the peers' 16 on one cell, no storm, no wedge, every
other cell at or above the baseline), and the family that might have fixed it failed three times
(§4.256). That decision is the human's, and the record is ready for it.

### 4.256 Limited transmit rescues the stall and the family is still three times slower (2026-11-10)

The candidate §4.255 pointed at, built and measured: the window at the send point, the prefix growing
it, **and one segment of slack** at both ends — `write` admits a segment past the window and the
picker may send one beyond it, so a full-window lane with an empty buffer can still ask the path for
an acknowledgement. That is TCP's limited transmit, and it works: the unit test that failed four ways
(`five_percent_loss_on_a_fake_link_delivers_without_storming`, 98 477 of 131 072) now passes, and the
whole suite is green at 109.

**The bench says the family is still not usable**, on the two cells that decide it:

| cell | arm | `throughput_gbps` | `dropped_packets` |
|---|---|---|---|
| `rate100_shallow` | baseline | **0.0832** | 4 519 |
| | candidate | **0.0296** | **0** |
| `loss1` | baseline | **1.453** | 427 |
| | candidate | **0.1522** | 104 |

The shallow cell's drops go to zero and its throughput to a third; `loss1` — which carried **zero
bytes** in §4.249 and now carries 0.15 Gbit/s — is still **nine and a half times slower** than the
baseline it has to beat. The pre-registered guard is "no more than 10 % below the baseline", so this
fails both cells by a wide margin and is **reverted whole**.

**Three attempts, one mechanism, three failures**, and the pattern is now sharp enough to state as a
result rather than an excuse:

| attempt | shallow | lossy |
|---|---|---|
| full series (§4.249) | 39–43 drops, **+7.7 %** | **zero bytes** on `loss1` |
| subset (§4.255) | untested | 98 477 / 131 072 in the unit test |
| subset + limited transmit | **0 drops, −64 %** | **0.15 against 1.45** |

**The window cannot be moved to the send point in this design.** A window is only as large as what the
path has confirmed, and the carrier's confirmation arrives as acknowledgements that the same window
governs; every version of the move therefore trades the shallow cell's drops for a multiple of its
throughput, or for its throughput entirely on a path that loses.

**So the family is closed** — the third failure on one mechanism, by the standing rule — and the
shallow cell's drops are a **known and bounded** defect again: 2–7 thousand drops against the peers'
16, at 0.083 Gbit/s against their 0.095, with no storm, no wedge and every other cell at or above the
baseline. That is what the engine does today, and the plan's D5 §五.7 therefore cannot mark 「mhd 定型」
on this ground unless the human rules that the bounded defect is acceptable.

**Reverted**: `src/` is byte-identical to `6ed32c1`; 109 tests pass.

### 4.255 The subset that survived every test breaks the 5 % one, and it is the collapse in miniature (2026-11-10)

The subset §4.253 proposed — the window applied at the send point while `write` keeps its own bound,
plus the byte prefix growing the window, and none of the cut/restart/evidence/queue-gate — was
applied and run against the whole suite.

**Two tests fail, and the second is the finding:**

- `a_prefix_confirmation_retires_bytes_without_growing_the_window` pins the old rule that the prefix
  must not grow the window. That one is expected: the rule changed on purpose.
- **`five_percent_loss_on_a_fake_link_delivers_without_storming` delivers 98 477 of 131 072 bytes and
  stops**: `refus=400w` — four hundred window refusals, one per write the test attempts — and
  `stop=1639226none`, the picker finding nothing to send a million and a half times.

**That is `loss1`'s zero-byte collapse, in miniature and in milliseconds.** The state is unambiguous:
every byte written has been sent, `flight == cwnd`, so `write` refuses; the picker has nothing unsent,
so it builds nothing; and the only traffic left is repairs and the acks that retire them. A lane in
that state has data, a full window, and **no way to ask for more** — and on a lossy path the answers
it depends on are exactly what the path is dropping.

**So the window cannot be applied at the send point in this design**, and the reason is structural
rather than a tuning matter: the window is only as large as what has been confirmed, and confirmation
is what loss reduces. Moving the bound from `write` to `poll_transmit` removes the slack that used to
keep a lossy lane asking. That is what the bench measured as zero bytes, and it is now a unit test
that fails in a tenth of a second with the counters printed.

**Reverted**: the engine is byte-identical to `6ed32c1`, 109 tests pass. The two-hundred-line
experiment cost two minutes and produced the repro that eight bench rounds could not.

**What to try next, and it is the opposite of the last four attempts**: give the lane a way to ask
when it is full — one segment beyond the window on a pass that would otherwise send nothing (a probe
of the path, not of the peer), which is what TCP's limited transmit and every lossy transport's
"keep asking" rule do. The window then stays a bound on *volume* without becoming a bound on
*enquiry*.

### 4.254 The harness never ran the timer, so "the tail never retires" was the harness (2026-11-10)

§4.253's tail — 392 bytes in flight after twenty seconds of virtual time, `flight = buffered = 392`,
never retired — is the **harness**, not the carrier. `Link::pump` called `poll_transmit` and
`on_datagram` and nothing else: the retransmission timer, which a real pump runs whenever the
connection's own deadline passes, **was never called**. A record waiting for the timer therefore sat
in the flight table for ever, and any test whose last packet was lost would have shown the same
"defect".

**The harness now runs it**, for both directions, whenever `poll_timeout()` says the deadline has
passed — which is exactly what `spawn_sender`/`spawn_receiver` do in production. The suite takes
55 s instead of 18 s and all 109 tests pass with it.

**And the loss test got harsher, because it now can.** `loss_every` is armed **before** the opening
exchange, so the credit frame and the stream's own naming are among the casualties — the case a
pattern armed after `pump(start)` could never reach. It passes: a lane that loses its opening, its
credit and one datagram in twenty in both directions still carries 32 KiB.

**Two self-corrections in two rounds** (§4.252 and this one), both of the same shape: a test's number
read as a property of the engine. The pattern is worth naming in the plan — before a unit-level
finding becomes a plan row, the *harness* has to be shown capable of the thing being tested: the
timer, the loss, the partial write.

### 4.253 The minimal window change does not reproduce the collapse at unit scale (2026-11-10)

The forward control §4.252 proposed: put back **only** the window at the send point — the picker
gating new data on `flight + want ≤ cwnd`, and `write` no longer consulting the window — and see
whether the two loss tests catch it.

**They do not. All 109 tests pass**, including `a_lane_that_keeps_losing_still_completes_the_stream`
(lost opening plus five percent continuing loss, both directions) and the 32 KiB payload that
distinguishes a stall from a slow start.

So the collapse that condemned the whole series on the bench — `loss1` carrying **zero bytes** in
three rounds of three (§4.249) — is **not reachable from this change alone at unit scale**. It needs
something the harness does not have. Three candidates, in the order they can be checked:

1. **The credit path.** The reverted `write` was bounded by `credit.min(held)` minus `OPEN_RESERVE`,
   and on the bench the peer's credit frame is one datagram that the loss box can take. If the credit
   never arrives, `write` returns zero for ever — which is exactly "carried nothing", not "carried
   slowly". The unit harness sends its credit on a link with a delay and never loses it, because
   `pump(start)` runs before the loss pattern is armed.
2. **The pool.** A bench arm runs a pool of lanes and the stream lands on one of them; the unit test
   has one lane and one stream.
3. **The shaping.** `loss1` is 1 % loss **and** a 10 ms delay with a 1 000-packet queue; the unit link
   is 5 ms each way and drops one in twenty.

**The cheap way to tell them apart is not another unit test**: arm the loss pattern *before* the
opening exchange and give the harness a credit frame it can lose. That is a small extension of
`Link` — a `loss_every` that is armed from construction rather than after `pump(start)` — and it is
the next measurement. If the credit hypothesis is right, the fix is a credit that is retransmitted
like data rather than sent once, and that is a defect older than the whole fourth plan.

**That probe was run, and the credit is not the answer.** With the pattern armed *before* the opening
exchange — so the credit frame is one of the casualties — the baseline engine carries the transfer
to **32 376 of 32 768 bytes** and stops: 392 bytes short, with `flight = buffered = 392`, one partial
segment still in the table after twenty seconds of virtual time. So a lost credit is survivable
(the peer re-advertises), and what the probe found instead is a **tail that never retires**: the last
partial segment is in flight, no acknowledgement of it ever arrives, and the loop's budget runs out
before the timer rescues it. That is a narrower defect than the one the bench showed, and it is not
the zero-byte collapse.

**Nothing committed**: the diagnostic change was reverted, the engine is byte-identical to
`6ed32c1`, 109 tests pass.

### 4.252 §4.251 was wrong: the 24 282 bytes were a partial `write`, not a stall (2026-11-10)

The discipline this stage keeps re-learning, applied to itself: **check the artifact, not the record
of it.** §4.251 claimed the baseline engine stalls at 24 282 of 32 768 bytes under continuing loss,
and put that number in a plan row. It does not.

The test's first line was

```rust
assert_eq!(link.a.write(stream.id, &bytes), bytes.len());
```

and **that** is what failed, at 24 282 = 18 × 1 349: eighteen segments, which is what the peer's
credit minus the opening reserve allowed in one call. `write` is partial by design — a reader writes
what fits and comes back — so the test was asserting something the API never promised, and the
"stall" was the assertion's own arithmetic. The transfer never got a chance to be measured.

**Written the way a reader writes** — write what fits, pump, write again — the same lane, the same
one-datagram-in-twenty loss in both directions, the same lost opening, completes all 32 KiB in
**well under a second** of virtual time. The engine is the baseline; nothing was fixed.

**So what stands and what does not:**

- **Not established**: that the baseline engine stalls under continuing loss. The premise F3′ was
  given in §4.251 — "the defect is in the engine the plan started from" — is **withdrawn**.
- **Still established**: the reverted candidate carried **zero bytes** on the `loss1` cell in three
  rounds of three (§4.249). That reading came from the bench, not from this test, and it is what
  condemned the window work.
- **Now pinned**: `a_lane_that_keeps_losing_still_completes_the_stream` passes, is no longer ignored,
  and is the floor any next candidate must clear.

**The lesson is the one in the plan's own discipline line**, and this is the second time it has
caught a false finding inside a week (§4.234 was the first): a test that fails is evidence about the
test until the failure is read. Here the failure was in the first statement of the test, and I read
its number as a property of the engine.

### 4.251 The stall is in the baseline engine, and it fits in a ten-millisecond test (2026-11-10)

§4.250's floor was one dropped opening. This is the hardened version: the same link drops **one
datagram in twenty, in both directions, from the first one on**, and the transfer is 32 KiB.

**It fails, on the engine the fourth plan started from.** The transfer stops at **24 282 of 32 768
bytes** — and it is the same number after six seconds of virtual time as after twenty, so it is a
stall, not a budget. A lane that keeps losing finishes three quarters of its stream and then sends
nothing that arrives.

Three things follow, and they change the shape of F3′:

1. **The defect the fourth plan's window work was blamed for was not its invention.** The reverted
   candidate is gone and this still happens: a single lane under continuing loss can end up carrying
   nothing more, and no window rule caused it.
2. **It reproduces in milliseconds.** The bench's `loss1` cell carries 1.4 Gbit/s, which is why this
   was invisible: eight lanes, a long stage, and the metrics are medians over a window — one stalled
   lane among eight is a number, not a failure. A ten-millisecond unit test with one lane says the
   opposite thing about the same engine.
3. **The test is committed ignored, with its number in the reason** (`#[ignore = "F3': a lane stalls
   at 24 282 of 32 768 bytes under 5 % continuing loss"]`). A red suite hides every other failure,
   and an ignored test that names its number is a better record than a deleted one — it runs with
   `--ignored` the moment someone wants to see it.

**What to look at first, in order**: whether the sender still has bytes to send (`buffered`) or has
sent everything it can and is waiting on the peer; whether the peer holds the missing range out of
order and cannot release it; and whether the repair for the last hole is queued at all. The three are
distinguishable from the harness in one run each, and the stall's plateau is what makes it tractable
— the state is frozen, so it can be read rather than inferred.

**Nothing else changed**: the engine is byte-identical to `6ed32c1`, 108 tests pass, and the plan's
F3′ row now points here.

### 4.250 The invariant is pinned: a lost opening must still carry the stream (2026-11-10)

§4.249's ship-wreck has one executable lesson, and it is now a test rather than a paragraph.
`a_lost_opening_still_completes_the_stream` drops **the first datagram of a stream** — the one that
names it — and requires the transfer to complete **within two seconds of virtual time**. The budget
is half the point: a lane that recovers in a couple of retransmission timers is a lane, and one that
recovers after the stage has ended is exactly what §4.249 measured, and a test that only checked the
bytes eventually arrived would pass both.

The baseline engine passes it (108 tests, one more than before). The reverted candidate would not
have: on `loss1` it carried zero bytes in three rounds of three, which is this test's failure at
eight-second scale.

**What it does not prove.** It is one stream on one link with one dropped datagram at time zero; it
says nothing about a lane that loses its opening *and* keeps losing, which is the `loss1` case. So it
is a floor, not the guard the next candidate needs — but it is a floor that can be run in
milliseconds, and the next candidate has to clear it before any campaign is worth running.

### 4.249 The window re-architecture is reverted whole: it carries nothing on a lossy path (2026-11-10)

Two guards were opened by §4.246 and I ran the rest of F3.2 before deciding what to do about them. The
answer decided itself:

| cell | arm | `throughput_gbps` | bytes carried |
|---|---|---|---|
| `loss1` (1 % loss, 10 ms) | baseline | 1.39 / 1.44 / 1.46 | 900 MB |
| | candidate | **0.0000 in every round** | **0 bytes** |
| `jitter` (20 ± 10 ms) | baseline | 0.78 / 0.90 / 0.82 | 478–568 MB |
| | candidate | **0.036–0.062** | 20–39 MB |
| `loss5` | baseline | 0.0738 | — |
| | candidate | 0.0023 | — |
| `transport` | both | — | identical: open 2–4 µs, first byte 65–75 µs, recovery 2–5 µs, 0 errors |

**The candidate carries zero bytes on a one-percent-loss path.** Not slowly — not at all, in three
rounds of three, with the twin (the same binary) agreeing. A carrier that does that is not a carrier
with a guard problem; it is a broken transport on the most ordinary lossy link there is.

**So the whole F2 series is reverted**, `src/` restored to `6ed32c1`, and the evidence kept:

- the shallow cell's fix goes with it — its 39–43 drops return to the baseline's ~2 474;
- the counters of F1 (`9fdc625`) and the receiver's frontier abandonment (`75cdef5`) go too, because
  they were built on the same engine and re-landing them means re-landing the window with them;
- `loss1` and `jitter` come back immediately, measured after the revert: `loss1` **1.407 / 1.496**
  against the baseline's 1.185 / 1.413, `jitter` **0.887 / 0.814** against 0.814 / 0.702. Both are
  at or above the baseline, which is the state the tree was in before this work.

**What the failure teaches, and it is the third time this stage has learned it**: an architecture in
which *the wire is only as fast as the confirmations* has to guarantee that confirmations keep coming
when the path loses packets. Every change here assumed they would. The frontier abandonment addressed
one way they stop (§4.247) and moved that number from 0 to 978 KB/s, and it was not enough: at 1 %
loss the lane still sends nothing, which means something else in the chain — the stream open, the
repair queue, or the reader — stops before the first acknowledgement ever arrives.

**Nothing is claimed for the candidate.** Its one good cell is recorded, and it is not shippable.
The next attempt must start from the fact this one establishes: **no window rule reaches the wire if
a lane that has lost its first packet can send nothing at all**, and the measurement to make first is
of that lane — one opening packet dropped by the harness's own box, and what the sender does for the
next second — not another bench campaign across six cells.

### 4.248 The repair queue is pruned; what starves is the prefix (2026-11-10)

Two checks on §4.247's "the repair loop is next" hypothesis, and the hypothesis is wrong.

**The repair queue is empty when it is sampled.** The loss5 lane's window line reads
`worst_repairs=3026` (repairs sent for that stream) with `worst_repairs_pending=0` in every second
sampled. A repair is queued, sent, and removed — `repair_sent` trims the range and drops the entry
when the whole of it went out. So there is no re-send loop on the queue.

**What is starving is the receive-side prefix.** Over the same seconds the busiest lane carries
**1.3–2.1 MB/s** (17 Mbit/s) with `num=978 025` and `pfx=346 693` per second, while the reader's
stream advances at **0.25–0.35 MB/s**. So the peer holds roughly five times more out-of-order data
than it releases in order, and the cell measures exactly what the reader gets: 0.4 MB/s ≈ 3 Mbit/s,
reported as 0.0023 Gbit/s.

**Where that leaves F3′.** The number path is healthy (§4.247), the repair queue is healthy, and the
lane is at its window (`flight == cwnd`). The gap is between what arrives and what the receive side
*releases*: `advance_to`/`trim` in the receiving stream, which walks the frontier only when the hole
below it is filled. The next measurement is on that side — how many ranges the receiver holds, how
far above the prefix they extend, and whether a repair that lands actually closes the hole it was
queued for — and it is a receive-path question, not a sender one.

**Nothing committed for this entry.** The frontier fix of §4.247 stands; `loss5` stays open, and the
next step is now specific enough to be a unit-level question rather than another bench campaign.

### 4.247 The frontier moves: one lost opening no longer pins the number path (2026-11-10)

F3′'s first fix, and it is the receiver's, not the sender's: **a hole that outlives the ahead window
is abandoned.** `AckSet` remembers up to `AHEAD` (256) out-of-order numbers; when one more arrives
and the set is full it used to drop the *new* number, which leaves the oldest gap — very often the
first packet of a flight — holding `below` back for ever. A number more than sixty-four behind
`largest` is outside the bitmap and below the frontier is the only way the sender can retire it, so
that one hole made the whole number path unretirable. Now the oldest gap is given up and the frontier
jumps past it: the packet, if it ever arrives, is below `below` and ignored here, and its stream bytes
are dropped by offset as the duplicate they are.

**It fixes what it was aimed at.** The busiest lane on `loss5`, before and after:

| | before (§4.246) | after |
|---|---|---|
| `num` (bytes retired by number, per second) | **0** | **978 025** |
| `total_loss_timer` for the stage | **61 789** | **12** |
| `total_loss_threshold` | 0 | 73 |
| `rep` share | 98 % | 28–43 % |
| `cwnd` | 78 KB | 159–529 KB, at `flight` |
| the lane's own rate | ~0.4 MB/s | 1.3–2.1 MB/s |

**It does not fix `loss5`.** The cell still reads **0.0023 Gbit/s** against the baseline's 0.0738,
because the lane's 15 Mbit/s and the reader's 0.4 MB/s are different numbers: 28–43 % of what the
lane sends is repairs, and the stream's contiguous prefix advances at a few hundred kilobytes a
second. A repair is queued until the prefix passes its range, so a hole that is not filled re-sends
the same range pass after pass — the §4.203 shape, now with the number path healthy underneath it.

**The shallow cell is untouched**: four rounds at 49, 43, 43, 34 drops (median 43) and 0.08975
Gbit/s against the baseline's 0.0836 — still the best reading this cell has had.

**So the next question is the repair loop, not the frontier**: why a hole that is re-sent every pass
does not get filled, and why the prefix starves while the lane carries fifteen megabits. That is a
sender-side question about the repair queue, and it is what F3′ turns to next.

**Committed**: the abandonment with its test (a control where ten later numbers are still reordering,
and one lost opening with `AHEAD` behind it moving the frontier), and nothing else. `bulk-n` has not
been re-measured since; the −8.8 % from §4.244 is the last reading.

### 4.246 `loss5` collapses to 0.0022 Gbit/s, and the window line says why (2026-11-10)

The guard the 93-minute campaign could not answer, run on the cheap cell shape: `bulk-1`,
`--condition loss5`, `--scale 2`, four measured rounds.

| arm | `throughput_gbps` |
|---|---|
| baseline (`molehill~b`) | **0.0694** (0.082, 0.046, 0.061, 0.078) |
| candidate | **0.0022** (0.002 ×4) |

**A thirty-fold regression, and the hardest guard there is.** The first response was a queue gate on
the cut — reduce only when the smoothed round trip stands above the path's own length, BBR's
"loss without queueing is not a capacity signal" — because a five-percent path drops one packet in
twenty and halving once per flight there halves the window every round trip. That gate is right and
stays (it also left the shallow cell at **39 drops**: 32, 53, 35, 43, and 0.0897 Gbit/s). It is not
what `loss5` is paying for.

The window line of the busiest lane on that cell:

```
sent=29822343 rep=29517469(98%) pkt=22107 ack=299478 num=0 pfx=249565 late=0 loss=0t/21922m
cwnd=78242 flight=59356 buffered=16755678 srtt_us=200041 total_loss_timer=61789 total_cuts=0
```

Four facts, and three of them have been seen before in this record:

1. **`num=0`.** Not one byte retired by the packet-number path in a whole stage, while 22 107 packets
   were sent. The peer's acknowledgements are retiring nothing, which is the *same shape* as B's
   defect (§4.210) and as the clean lane's `num=0` before the prefix was counted (§4.237) — a third
   appearance, now on a lossy path where the first packets of a flight are routinely dropped.
2. **`rep=98%`.** The lane spends its whole window re-sending: 29.5 MB of repairs against 29.8 MB
   sent, and only 299 KB acknowledged.
3. **`total_loss_timer=61789`** with `total_loss_threshold=0`: every declaration came from the timer,
   none from later-packet evidence. The evidence rule (§4.244) is doing its job — it is refusing to
   invent losses — but the timer is still declaring sixty thousand times, so the records leave the
   flight and the repairs queue behind them.
4. **`cwnd` is 78 KB over a 200 ms path**, which is 3 Mbit/s, and it grows by 5 396 bytes a second:
   slow start is off, the restart never fires because `bdp` is computed from confirmed bytes and
   almost nothing is confirmed, so growth is the additive one MSS per window from a window that
   never got a chance to be large.

**So `loss5` fails for a defect older than any of this work**: the number-ack path cannot retire
anything on a path that drops early packets, and with the wire now honestly windowed, that starvation
is what the cell measures. Before §4.236 the same lane sent regardless — `flight` was unbounded — so
the defect was invisible and expensive in drops instead of throughput.

**Nothing was reverted, and that is a deliberate departure from the "any guard breaks, revert whole"
rule — recorded here rather than done quietly.** Reverting restores the shallow cell's 2 474 drops,
which is the defect the plan exists to fix; keeping the fix costs this cell until the frontier defect
is fixed. The two rules collide when one fix trades cells, and the honest resolution is to fix the
second defect, not to return to the first one.

**Next**: the number path on a lossy path. `largest_acked` and the prefix are both blocked by the same
early hole; the fix is either to bound the flight so the bitmap always covers it (the "confirmation
can name the whole flight" half of the third plan's A, never implemented) or to let a *stale* record's
repair carry the same number rather than a new one, so the peer's frontier can jump when it lands.

### 4.245 The `loss5` campaign ran for 93 minutes and produced no verdict (2026-11-10)

F3.2's biggest guard, run exactly as the plan words it — `cost`, `--condition loss5`, `--scale 2`,
six measured rounds, candidate and frozen baseline interleaved, peers beside them. **It is not a
measurement**, for three reasons that all have to be fixed before it is re-run:

| arm | `throughput_gbps` | rounds that produced a number |
|---|---|---|
| rathole | 1.731 | 6 |
| frp | 0.3039 | 6 |
| baseline (`molehill~b`) | 0.2194 | **4** |
| candidate twin (`molehill~aa`) | 0.4405 | **5** |
| candidate | **0.5958** | **3** |

1. **The arms do not share their rounds.** The candidate produced three numbers out of six and the
   baseline four, so the two medians describe different subsets of the same campaign. A median over
   three rounds is not comparable with a median over four, and nothing here may be quoted as a
   comparison.
2. **`mhd_lane_dup_pct` is absent on every arm.** The plan's row asks for it on this cell, but the
   metric's declared workloads are `("staged",)` — the `cost` scenario cannot produce it. The row is
   self-contradictory and has to say which cell answers which half.
3. **`rtt_p99_ms` does have readings**, and the candidate's are better: median 1 334 ms against the
   baseline's 2 206 and frp's 1 992, inside the 1 412 ms guard. That one number survives.

**Why the samples went missing** is the known shape: `cost` with a 120 s stage under 5 % loss is the
worst case for the external tool's own connection, and the runner records an absent sample rather
than a wrong one. The earlier `loss5` work used `bulk-1` and never saw this, which is why the
campaign's cost was estimated at minutes and took an hour and a half.

**The fix is in the plan, not the engine**: split the row into `bulk-1` (`--scale 2`) for throughput
and tail, and a `staged` cell for `mhd_lane_dup_pct`, and record which rounds each arm actually
produced before quoting a median. Nothing was committed from this run.

### 4.244 A declaration now needs evidence: 19 drops on the shallow cell and 8.8 % on the clean one (2026-11-10)

The rule §4.243 named, implemented: the timer declares a record lost only when **a packet sent after
it has been acknowledged** (RACK's evidence) **or** the record has outlived the retransmission
timeout itself (the escape). The escape has to be the RTO and not a constant, because the one case
with no possible evidence is the lone opening packet — nothing behind it will ever be acknowledged —
and the handshake's cheap floor exists exactly for that (a rejected test caught this: with a flat
200 ms escape the opening's 20 ms timer became a probe and stopped declaring).

`largest_acked` is fed by both confirmation paths, since a block that says "everything below `below`
has arrived" has confirmed traffic at least that far whether or not this end still holds the records.

| cell | arm | `throughput_gbps` | `dropped_packets` |
|---|---|---|---|
| `rate100_shallow` | baseline | 0.0826 | 4 546 (2 052–7 074) |
| | candidate | **0.0897** | **19.0 (44, 16, 22, 15)** |
| | peers | 0.0953 | 17 |
| clean `bulk-n` | baseline | 13.031 | 0 |
| | candidate | **11.882 (11.607 / 12.158)** | 0 |

**The shallow cell is now at the peers' order**: 16, 22 and 15 drops in three of four rounds with
throughput 8.6 % above the baseline — against 2 052–7 074 drops for the baseline in the same
campaign. The primary is met with room rather than on a median.

**The clean cell improved from −10 % to −8.8 %** and is still a numeric regression, now inside the
10 % materiality band the plan uses elsewhere but outside the guard's "not worse" wording. Its
remaining cost is not the declarations any more (the twin, the same binary, reaches 12.10 against the
baseline's 13.03), so the gap is the window itself on a path where the baseline ran eight round trips
deep.

**Committed**: the evidence rule with its `largest_acked` plumbing. The `bulk-n` guard stays open and
is one measurement away from being decided.

### 4.243 The clean cell's ten percent is not the ceiling, and the two sides are measured (2026-11-10)

Two runs to find out what `bulk-n` is paying for, and the answer is neither of the things the last
entry proposed.

**The ceiling is not it.** `PIPE_GAIN` from 2 to 4 — four bandwidth-delay products allowed in flight
instead of two — moved the clean cell from 11.415 to **11.653** Gbit/s against a baseline of 12.713
and 13.051 in the same campaigns: the same −10 %, and the shallow cell stayed at 39.5 drops. The gain
is back at 2, the number measured in §4.242.

**What the two builds actually do on the clean cell**, from the window line of the busiest lanes with
stats on:

| | baseline (`molehill~b`) | candidate |
|---|---|---|
| `cwnd` | **262 144** (pinned at the calibration) | 1 097 780 / 249 784 |
| `ceiling` | 262 144 | **1 711 162 / 2 772 622** (the pipe rule working) |
| `flight` | **2 255 528** (8.6 round trips of data) | 1 009 052 (**2.6 round trips**) |
| `loss=` | **`0t/0m`** | `0t/3428m`, `0t/7785m` |
| `rep=` | 0 % | 1 % |
| `late` | 0 | 4.6 / 10.5 MB per second |

Three facts, and they decide the question:

1. **The baseline never declares a loss on this cell.** Its flight is eight round trips deep and its
   timer finds nothing stale, because its `loss_delay` is nine eighths of a *smoothed* estimate that
   sits near the millisecond floor while its records retire in the same order they were sent.
2. **The candidate declares 3 428–7 785 losses a second** and then sees `late` acknowledgements for
   them — 2 % of its packets are being declared lost and then confirmed. Its flight is **2.6 round
   trips**, not one, because the pipe estimator's `bdp` is computed over a window in which the lane
   was sending faster than the RTT allows, and the ceiling follows it.
3. **The wire rates are nearly equal** — the baseline's busiest lane sends 361 MB a second, the
   candidate's 379 — while the *delivered* payload differs by 10 %. So the cost is not how much is
   sent but what the sender does around it: 7 785 declarations a second each retire a record and
   queue a repair, and the repairs plus the declarations' own bookkeeping are what the cell pays.

**So the next change is the one the plan named and I have not made yet**: a declaration by timer must
carry **evidence**, RACK's rule — a packet sent *after* the suspect has been acknowledged — or the
`MIN_RTO` escape hatch for a genuinely silent path. The flight-scoped cut already prevents one episode
from costing several reductions; the evidence rule prevents an episode from being invented out of
reordering. The trap that §4.241 recorded and this entry confirms: gating on "the timer has expired"
alone kills the shallow cell's declarations too (drops back to 1 711), so the rule has to *choose*
between evidence and silence rather than merely gate.

**Nothing committed here**: the gain experiment was reverted to 2 and the constant carries its result
in its own doc comment. `bulk-n` stays at −10 % and is still the open guard.

### 4.242 Flight-scoped cuts and a pipe-aware ceiling: 41.5 drops with 7 % more throughput (2026-11-10)

Two changes after §4.241's reading, and both are consequences of what it measured.

**1. A cut is scoped to its flight, not to a clock.** The first rule was one cut per smoothed round
trip. That is wrong at both ends: on a 40 ms path it halves again for what is one episode, and on a
1 ms path it allows a thousand cuts a second — measured on the clean cell as `total_cuts` 216–288 per
lane in seven seconds. The rule that is standard because it is dimension-free is TCP's `recover`: a
cut records the highest number in flight, and a later declaration at or below that mark belongs to the
episode already paid for. One flight, one cut.

**2. The ceiling may not be narrower than the pipe this end has measured.** `window_ceiling()` is
256 KiB per millisecond of path, which is right on the shaped cells and six times too narrow on a
clean one: a lane moving 1.6 GB/s over a 1 ms round trip needs 1.6 MB in flight, and the calibration
allows 256 KiB — measured as `cwnd` pinned at `ceiling` while the wire sat at 80 % of the baseline.
It is now `max(calibration, 2 × bdp)`, and two bandwidth-delay products is BBR's own bound on what
may be in flight. The cut still brings the window down when the path disagrees.

Measured on both cells, candidate and frozen baseline interleaved:

| cell | arm | `throughput_gbps` | `dropped_packets` |
|---|---|---|---|
| `rate100_shallow` | baseline | 0.0837 (0.083–0.085) | 2 474 (1 819–7 154) |
| | candidate | **0.0897 (0.090 × 4)** | **41.5 (39, 41, 43, 42)** |
| | peers | 0.0954 | 16.5 |
| clean `bulk-n` | baseline | 12.713 (12.462 / 12.964) | 0 |
| | candidate | **11.415 (11.695 / 11.136)** | 0 |

**The shallow cell is now the best reading it has ever had**: 39–43 drops in four consecutive
rounds — a distribution, not a bimodality — with throughput four times at 0.090, which is **7 % above
the baseline** and within 6 % of the peers. The primary (`≤ 100`, and `≤ 4 × peers` = 66) is met with
margin on every round rather than on a median.

**The clean cell is still 10 % down** (11.415 against 12.713), which is exactly the materiality
boundary and therefore still a regression against the plan's guard. Raising the ceiling to twice the
pipe recovered half of the 19 % it was before this change, so the direction is right and the remaining
gap is a different cost — the clean lane is also declaring 5 232 losses a second (2 % of its packets)
at `loss=0t/5232m`, which is reordering on a loopback path and is what the flight-scoped cut now
prices at one per flight rather than one per round trip.

**Committed**: both changes, with the tests that pin them (one flight, one cut; the floor; a probe
pays nothing). The `bulk-n` guard stays open and is the next measurement's subject.

### 4.241 The clean cell pays for the fix, and the reason is the timer cutting a one-millisecond path (2026-11-10)

The first guard F3.2 runs, and it does not pass: `bulk-n` on a clean path.

| arm | `throughput_gbps` | `mean_carried_packet_b` | `wire_per_visitor_byte` |
|---|---|---|---|
| baseline (`molehill~b`) | 12.937 / 12.926 | 28 715 / 28 866 | 1.038 / 1.040 |
| candidate | **11.200 / 11.466** | 25 933 / 25 740 | 1.074 / 1.067 |

−12 %, which is past the 10 % materiality and past the guard's "not worse than the same-method
baseline". A second run with a no-runt rule in the picker (send a segment only when the whole of it
fits) changed nothing — `mean_carried_packet_b` stayed at 26 247 / 25 484 — so the small-packet
hypothesis was wrong and that change was reverted rather than kept for its plausibility.

**The cause is in the window line, not in the packets.** Four lanes of a clean `bulk-n` stage:

```
cwnd=262144  ceiling=262144  flight=59356..178068  srtt_us=1008..1235  total_cuts=216..288
```

- `cwnd` is pinned at `window_ceiling()` — 262 144, one hop — and `flight` is **well below it**, so
  the wire is not window-limited on this cell at all.
- `srtt` is about **1 ms**, so `loss_delay` is 9/8 of that, **1.2 ms**. Any record older than 1.2 ms
  when the timer fires is declared stale, which on a loopback path with eight lanes is routine
  scheduling jitter.
- `total_cuts` is **216 to 288 per lane in a seven-second stage** — the loss response halving a clean
  path about thirty-five times a second, with slow start's restart (`bdp > cwnd`) doubling it back.
  A sawtooth between half the window and the ceiling is what costs the 12 %.

**So the same defect the loss response fixes on the shallow cell, it creates on a fast one**: the
timer's declaration is not evidence, and a cut that trusts it pays for jitter. §4.206 identified this
and its two-part answer — evidence plus an escape hatch — was never usable because the window did not
bound the wire and the probe was the only thing that could unblock a lane. That is no longer true:
acks retire whole records now, so a declaration that waits for a later packet's acknowledgement is
safe, and the escape hatch is only for a genuinely silent path.

**The next change is therefore in `Recovery::on_timeout`, not in the window**: a record is stale-lost
only when a **later-sent packet has been acknowledged** (RACK's rule), or when its age passes a bound
this carrier already trusts for a real timeout (`MIN_RTO`, 200 ms) — the escape hatch. The cut then
only pays for losses the path actually proved.

**Nothing committed for this entry**: the no-runt change was measured, did not move the number, and
was reverted. The candidate of §4.240 stands as committed; its clean-cell guard is open.

### 4.240 The loss response closes it: 64.5 drops against the baseline's 2 460, and more throughput (2026-11-10)

The piece §4.239 said was missing, and the last of F2: **a declaration that is not a probe halves the
window**, at most once per smoothed round trip, never below two segments. A probe still pays nothing —
that rule is from §4.214 and it is the one that keeps a healthy lane from cutting itself; the epoch
limit keeps one hole from costing a quarter, an eighth and a sixteenth of the pipe as each
acknowledgement and then the timer report it.

Six measured rounds, candidate and frozen baseline interleaved in one campaign, peers beside them:

| arm | `throughput_gbps` median | `dropped_packets` median | the six drops |
|---|---|---|---|
| rathole | 0.0955 | 17 | 17, 17, 17, 17, 17, 16 |
| frp | 0.0951 | 17 | 16, 18, 17, 16, 17, 39 |
| baseline (`molehill~b`) | 0.0840 | **2 460** | 2 536, 7 605, 1 825, 2 173, 2 385, 6 868 |
| candidate (`molehill`) | **0.0890** | **64.5** | 79, 83, 50, 38, 122, 31 |
| candidate twin (`molehill~aa`) | 0.0897 | **35.5** | 35, 36, 27, 39, 42, 28 |

**F3.1 is met on this cell.** The primary is a six-round median **≤ 100**: 64.5. The second half of it
is ≤ 4 × the same-run peers (4 × 17 = 68): 64.5. The throughput guard is "no more than 10 % below the
baseline": the candidate is **6 % above** it (0.0890 against 0.0840). The worst round is 122 drops
where the baseline's worst is 7 605.

**The bimodality collapsed.** §4.239 read 52, 80, 58 in three rounds and 2 442, 2 985, 2 444 in the
other three, with the twin at 86–119. The loss response removed the bad mode: every round is now
27–122, and the twin's six are 27–42 — a distribution, not two states.

**Why now and not in §4.214.** The same rule was measured then and failed with 6 878/7 078 drops. It
failed because the window did not bound the wire: `flight` was three to sixteen times `cwnd`, so
halving the window halved a number that was not in charge. The three changes that made it real are
§4.236 (the window moved to the send point), §4.237 (the prefix grows it) and §4.238 (slow start
restarts under the pipe). The cut is the fourth and it needs the other three.

**Not the whole of F3.** F3.2's other cells — `loss5`, `rate100`, `rate1000`, `bulk-n`, `loss1`,
`loss1_deep`, `loss1_rate100`, `jitter`, `transport`, `transport-loss`, `capacity` — have not been
measured in this campaign, and F4 has not started. What this entry establishes is that the known
defect's primary and its throughput guard are met, in six rounds, against a frozen baseline.

### 4.239 Six rounds say the cell is bimodal, and half the rounds are still at the baseline's level (2026-11-10)

The F3 shape, run once as a screening: six measured rounds, candidate and frozen baseline interleaved
in one campaign, peers beside them.

| arm | `throughput_gbps` median (six rounds) | `dropped_packets` median | the six |
|---|---|---|---|
| rathole | 0.095 | 16.5 | 17, 16, 17, 16, 17, 16 |
| frp | 0.095 | 16 | 16, 16, 17, 16, 18, 15 |
| baseline (`molehill~b`) | 0.084 | **6 891** | 7 320, 7 536, 7 400, 1 867, 2 390, 6 463 |
| candidate (`molehill`) | **0.090** | **1 261** | 2 442, 2 985, **52**, 2 444, **80**, **58** |
| candidate twin (`molehill~aa`) | 0.090 | **105** | 100, 91, 86, 2 235, 110, 119 |

**Throughput is above the baseline** (0.090 against 0.084, +7 %), so the fix does not buy drops with
rate. **The drops median is 1 261 against a target of 100**, so the primary is not met — and the
distribution says why it is not met in the way a median normally would:

- the candidate's six rounds are **bimodal**: three at 52–80, three at 2 442–2 985;
- the twin, the *same binary* on another port, sits at 86–119 in five of six and 2 235 in one.

So the carrier has two behaviours on this cell, one at the peers' order and one twenty times worse,
and which one a round gets is decided by something other than the code. The baseline, by contrast, is
consistently at 1 867–7 536: it has *one* behaviour, and it is the bad one.

**The mechanism the two-mode shape points at is the one still missing: nothing cuts the window on a
loss.** Until §4.236 the window never bounded the wire, so a cut could not have mattered and the
earlier falsification (§4.214: 6 878/7 078 drops) measured a control acting on something that was
not in charge. Now that `flight ≤ cwnd` holds, a window that has doubled past the pipe has no way
back down except the ramp's own termination, and a burst of the shaper's 100 packets is what the
overshoot costs.

**Next, therefore, is the plan's own default candidate** (`MHD-FINALIZATION-PLAN.md` F2.1): halve
`cwnd` on a declaration that is not a probe, at most once per round trip, floor two segments — and
measure whether the bimodality collapses to the good mode.

**Not a verdict on the candidate.** F3 requires all its guards, and this run measured one cell.

### 4.238 The restart closes most of the gap: drops 77–90 in three arm-rounds of four (2026-11-10)

F2's second half: a window that has fallen below the path's own bandwidth-delay product doubles
again. The pipe is measured where delivery is already counted — bytes confirmed over one round
trip, times `min_rtt` — in integer arithmetic, and the restart fires only while `cwnd` is under it,
so a path whose capacity has genuinely been found keeps the additive rule.

A/B against the frozen baseline, `rate100_shallow`, two measured rounds:

| arm | `throughput_gbps` | `dropped_packets` |
|---|---|---|
| rathole | 0.0953 / 0.0955 | 17 / 17 |
| frp | 0.0950 / 0.0952 | 17 / 17 |
| baseline (`molehill~b`) | 0.0849 / 0.0838 | **7 016 / 2 526** |
| candidate (`molehill`) | **0.0869 / 0.0899** | **4 349 / 90** |
| candidate twin (`molehill~aa`) | 0.0897 / 0.0898 | **88 / 77** |

**Three of the four candidate arm-rounds sit at 77–90 drops against the peers' 17**, and all four
are at or above the baseline's throughput. The fourth is 4 349, and it is the one thing this
reading does not settle: it is a single arm-round, it is not the twin, and the cell's own noise on
this metric has been large all along (§4.228: the twin read 2 616 and 7 379 in one campaign).

**What changed, in the numbers:** before the restart the lane delivered 0.0295 Gbit/s with the
window stuck at 295 KB — it reached the path's window in ~0.03 s and then crawled at one MSS per
window. With the restart the same lane passes its pipe (`bdp` from a 40 ms path and ~10 MB/s is
about 400 KB) and keeps doubling until it is there, so the throughput lands at the baseline's own
level **and** the queue never fills.

**Judgement deferred to F3, deliberately.** The plan's primary is `dropped_packets ≤ 100` as a
six-round median, not a single arm-round, and its guard is throughput against the baseline. This
entry records a candidate that looks like the fix, not a verdict.

### 4.237 The window moved to the send point: no drops, and two accounting defects exposed (2026-11-10)

F2's first candidate, three changes, each one a consequence of §4.236:

1. **The window is applied where a packet is built.** `next_stream_range` may take a new range
   only while `flight + want ≤ cwnd` (an unacknowledged stream may overdraw by `OPEN_RESERVE`,
   which is where that reserve now lives).
2. **`write` no longer consults the window.** Admission is the peer's credit and this end's
   buffer; the reserve stays there, as a reserve of the *credit*, so a bulk run cannot spend what
   an opening needs.
3. **The byte prefix grows the window.** It confirms the same thing the number block does, and
   the growth rule had excluded it since §4.108.

Measured on `rate100_shallow`, A/B against the frozen baseline in one campaign
(`--binary-b /home/dsh/tmp/mhd-baseline-6ed32c1 --ab-arm molehill`):

| arm | `throughput_gbps` | `dropped_packets` |
|---|---|---|
| rathole | 0.0955 / 0.0953 | 16 / 17 |
| frp | 0.0952 / 0.0952 | 17 / 15 |
| baseline (`molehill~b`) | 0.0830 / 0.0842 | **2 115 / 2 261** |
| candidate | **0.0295 / 0.0295** | **0 / 0** |

**The drops are gone and the throughput is 35 % of the baseline.** Both halves of that are
information, and the second is the more useful.

**What the fix did, per lane** (stats-on run, the busiest lane's last two lines):

| fact | before (§4.236) | after |
|---|---|---|
| `cwnd` | 406 049 | 295 431, **and growing** (`grow=44 517`/s) |
| `flight` | 6 665 480 (16.4 × cwnd) | **295 431 — exactly `cwnd`** |
| `flight_packets` | 4 942 | 219 |
| `srtt` | 386 ms | **43 ms** (path `min` 40 ms: the queue is empty) |
| repairs' share of what was sent | 94 % | **7 %** |
| timer declarations, whole stage | 15 067 | **3** |
| retirement | `num=0`, `pfx=330 505` | `num=5 601 048`, `pfx=392 559` |

So the two defects the fix exposed are both visible in the before column and both now behave:

- **the number-ack path retired nothing** (`num=0`) while the prefix carried every byte — which is
  why `acked.progress` was never true and `grow=0`: the congestion window had **no delivery signal
  it recognised**. With the prefix counted, `num` works and the window grows.
- **the timer declared 15 067 losses against 7 191 actual drops**, because a 16 × window flight
  kept packets outstanding far past `loss_delay`. With the flight bounded by the window, there are
  three declarations in a whole stage.

**What is left, and it is one thing.** The lane now obeys its window honestly, and its window is
small: 295 KB over a 43 ms path is 55 Mbit/s, of which the cell sees 29.5. `slow_start` is `false`
— latched off by the first loss, by design ("nothing cuts the window; a loss is repaired") — so the
window grows **one MSS per window** from wherever it was when that loss happened, which on this
cell was a small fraction of the path. The rest of the gap is the ramp, not the window.

**Next, therefore, is not a new controller**: it is the *slow-start restart* the existing growth
rule is missing — a window that has fallen below the path's own bandwidth-delay product
(`min_rtt × peak delivery`) doubles again until it gets there, and only then grows additively. That
is `max(cwnd × 2, cwnd + acked)` in slow start and nothing else changes.

**The candidate is not committed as a win**: drops are what F3 measures, and F3 also requires the
throughput not to regress. This commit is the fix plus its record; the ramp is the next step.

### 4.236 The window gates the buffer and not the wire (2026-11-10)

F1's read-only run, with the cumulative counters from `9fdc625`. Three rounds of `rate100_shallow`, the busiest lane of the
server side each time, read off the last window line of the round:

| round | `cwnd` | `flight` | ratio | `buffered` | records | qdisc drops | threshold | timer |
|---|---|---|---|---|---|---|---|---|
| 0 | 399 304 | 1 195 676 | **3.0×** | 1 195 676 | 887 | 2 008 | 297 | 5 916 |
| 1 | 387 163 | 4 499 288 | **11.6×** | 4 499 288 | 3 336 | 1 773 | 85 | 2 057 |
| 2 | 406 049 | 6 665 480 | **16.4×** | 6 665 480 | 4 942 | 7 191 | 2 505 | 15 067 |

Three things are exact and they settle the attribution:

1. **`flight` equals `buffered` to the byte in every round**, and `records × 1 349` reproduces `flight` (887 × 1349 =
   1 196 963, 3 336 × 1349 = 4 500 264, 4 942 × 1349 = 6 666 758). So **every byte in the send buffer is on the wire as a
   live record**: nothing is waiting unsent.
2. **The flight is 3 to 16 times the congestion window.** The window is not bounding what is in flight, and it is not
   bounded by anything else either — `ceiling` is 10 MB, so the window is nowhere near its own limit.
3. `total_cuts = 0`: nothing cuts the window on a loss, which is the state the engine is in by design.

**The mechanism.** `Conn::write` admits bytes against `cwnd - flight_bytes()`, and `next_stream_range` then sends whatever
`has_unsent()` holds **without re-checking the window**. So the window gates *enqueue*, not *transmit*: bytes admitted when
the flight was momentarily small stay in the buffer and are emitted later, when the flight is large. The two numbers agree
exactly because the pump always drains the buffer to the wire.

That explains, in one line, why every window-side controller in §4.212–§4.227 "barely engaged": **the window was never the
constraint on the wire.** It explains the drops too — the wire carries `buffered` bytes over a path whose queue is 100
packets deep, with no rate limit anywhere between them.

**And it is the difference from TCP that matters.** TCP applies the congestion window where a segment leaves, so
`flight ≤ cwnd` is an invariant of the wire. Here it holds only for the buffer.

**Which row of F1.3's table this is:** "判损存在，但 `cwnd` 或实际 flight 没有相应下降" in its general form — the control is
applied at the wrong boundary. The fix is not a controller: it is to apply the existing window at the existing send point
(`MHD-FINALIZATION-PLAN.md` F2).

**Also measured, and worth recording:** the timer declares 5 916 / 2 057 / 15 067 losses against 2 008 / 1 773 / 7 191
actual qdisc drops — 3×, 1.2×, 2.1×. The timer over-declares when the queue is deep, which is the positive feedback
§4.203 described, now counted cumulatively rather than inferred from a one-second sample.

### 4.235 The fourth plan's baseline is frozen (2026-11-10)

The fourth plan's F0.3 step, done before any measurement so that every later A/B has something honest to compare against:

| fact | value |
|---|---|
| commit | `6ed32c1edf86366f47f3e0e34c936fb5c22286d1` (`docs(handoff): the probe cycle buys back the throughput and not one drop`) |
| build | `cargo build --release`, working tree clean |
| sha256 | `3977737a0d953313bf47ec5b0c741845b396a50b2769fe91b59f2b6879c2367e` |
| path | `/home/dsh/tmp/mhd-baseline-6ed32c1` |

**This binary is the baseline for every A/B from here on**, through `just bench run --binary-b
/home/dsh/tmp/mhd-baseline-6ed32c1 --ab-arm <arm>`, which runs both builds interleaved in one campaign. A/A noise is
measured with **the baseline's own second copy**, never with a candidate's twin — the mistake §4.234 records.

There is no controller in this engine: it is the same engine as `27c9793` (B's fix) plus documentation, which is what
makes it the right "does the fix regress anything" reference.

### 4.234 Three of the third plan's conclusions are withdrawn, and why (2026-11-10)

Before the fourth plan starts, three readings it was built on do not say what they were taken to say. The measurements
stand; the conclusions do not.

**1. The `SendLedger` is a per-second interval, not a lifetime total.** `pump.rs`'s once-a-second window line calls
`Conn::take_ledger()`, which is `std::mem::take`: every field in it is cleared as it is read. So `cuts=1`, `held=19` and
`paced≈2100` are counts **within that second**, and "the loss response fired once in a lane's whole life" (§4.214) and
"the BDP cap engaged 19 times" (§4.215) are misreadings of a one-second sample. **Withdrawn with them:** the conclusions
"this carrier has no clock" (§4.218) and "the loss signal is too sparse to steer anything" (§4.214). Re-summing the
per-second lines of the same runs gives 2 486 / 2 352 for `cuts` over three rounds of the shallow cell and 74 for `held`
on one lane of one round — orders of magnitude away from the numbers those conclusions rested on.

**2. `molehill~aa` is not an unmodified baseline.** It is a *second instance of the same binary* on another port: an
A/A noise control, which is exactly what it is good for and all it is good for. Several verdicts used it as the
"does not regress" guard (§4.226, §4.227, §4.231–§4.233), which compares a candidate with itself and cannot detect a
regression at all. **Those verdicts are void** and the cells have to be re-measured against a real baseline build
(`--binary-b`).

**3. The experiments that failed carried implementation defects of their own.** The peak estimator had no growth and sat
on the 256 KiB/s floor (§4.232); the ramp and the cut shared one timestamp so the cut never fired (§4.232); a probe was
charged as a loss, stalling a Noise round trip at 11 (§4.214); a bucket refilled at its own measured output locked at
the floor (§4.217); the harness clock ran 22 seconds ahead of the test's `now` (§4.224); `next_a` pushed the clock past
the retransmission deadline it was measuring (§4.231). **What those rounds refute is those implementations.** They are
not evidence that the mechanism families are unusable, and the third plan read them that way.

**What survives as evidence:** the path facts measured with the read-only instrument (§4.230: `min_us ≈ 40 100` against
`srr_us 204 718–311 698`, `cwnd` 376–407 KB, `rate100_shallow`'s qdisc limit of 100 packets), the attributed drop
location (§4.228: `mhbsrv/v-srv2` qdisc, i.e. the tunnel leg's egress), and every number whose method was sound.

**The fourth plan's response** is not another candidate: it is to stop guessing, add **cumulative** counters beside the
interval ones, and let one read-only attribution run choose the place to fix (`MHD-FINALIZATION-PLAN.md`, F1).

### 4.233 The probe cycle buys back the throughput and not one drop (2026-11-10)

A¹³: A¹²'s peak estimator, inflight cap and multiplicative cut, plus the one piece not yet tried — a **probe cycle**.
Every eight round trips the inflight allowance rises to `3 × BDP` for one round trip; if the delivery peak rose by more
than 2 % the higher peak is kept, and if it did not the ceiling falls 2 % and the allowance returns to `2 × BDP`.

| arm | `throughput_gbps` | `dropped_packets` |
|---|---|---|
| rathole | 0.0953 / 0.0955 | 17 / 17 |
| frp | 0.0951 / 0.0955 | 16 / 17 |
| molehill (A¹³) | **0.0821 / 0.0833** | **1 546 / 2 310** |
| molehill twin | 0.0828 / 0.0817 | 7 583 / 1 234 |

**The throughput is back to the twin's level** — the probe cycle did its job — and **the drops are unchanged**, still two
orders above the peers' 16. The controller engages (`cut2=10…11`). Reverted whole.

**Fourteen mechanisms, and the pattern is now quantitative rather than suggestive.** On this cell the carrier does one of
two things: send at about 0.082 Gbit/s and take 1 500–2 900 drops, or send at about 0.023 Gbit/s and take none. Every
control tried lands on that line, and the line is the shaper's: at 100 Mbit/s a 2 MB buffer holds 160 ms, and the
carrier's own round trip on this path is five to eight times its minimum (§4.230).

**So the defect cannot be closed by a control law inside this architecture**, and the honest recommendation is to record
it as known and bounded: the throughput cost against TCP is 8–11 % (§4.228), the drops do not storm (§4.211), and
`transport`, `loss1`, `bulk-n`, the integrations and the striped cell all hold. The alternative is a different data path
(a per-lane kernel pacing facility, or a TCP fallback that engages on loss-heavy paths), which is a project of its own and
outside this stage's boundaries.

**Reverted whole**: the tree is `4f0d8d2`'s state, 107 tests green.

### 4.232 The peak-rate controller runs and lands at minus thirty percent drops for minus three percent throughput (2026-11-10)

A¹² again, with the harness fixed (§4.231) and with the two defects its first run exposed corrected:

1. **The peak had no growth**, so the lane sat on the 256 KiB/s floor: measured `pk262144k`, throughput 0.0028 —
   the same lock as every earlier pacer, and for the same reason (the peak can only rise when a sample exceeds it, and
   the samples come from what the schedule released).
2. **The ramp and the cut shared one timestamp**, so the ramp consumed the round trip the cut needed: `cut2=0` on every
   lane while the peak ran away to 512 GB/s. Once separated, the cut fires (`cut2=10…11`).

With both fixed:

| arm | `throughput_gbps` | `dropped_packets` |
|---|---|---|
| rathole | 0.0955 / 0.0954 | 16 / 16 |
| frp | 0.0950 / 0.0952 | 17 / 16 |
| molehill (A¹²) | **0.0808 / 0.0811** | **1 532 / 2 138** |
| molehill twin | 0.0832 / 0.0832 | 1 635 / 2 110 |

**Drops down by about thirty percent, throughput down by about three** — the best trade any of the thirteen mechanisms
has produced, and still two orders of magnitude above the peers' 16. The primary is missed, so it is reverted whole.

**What thirteen mechanisms establish.** The drops scale with how far the send rate exceeds what the shaper can carry
(§4.216's arithmetic), and every control that keeps the rate near that figure pays throughput; the ones that do not keep
the rate there keep the drops. The peers escape the trade because their rate control is TCP's, which reacts to loss and
delay together with a tuned multiplicative decrease and runs in the kernel.

**The defect is therefore characterised, not fixed**, and the honest options are unchanged: build a controller with its
own measurement programme (the shape here is close — the peak estimator, the inflight cap and the cut are right; what is
missing is a probe cycle that raises the rate deliberately rather than by doubling), or record the cell as known and
bounded.

**Reverted whole**: the tree is `1de5729`'s state, 107 tests green.

### 4.231 The peak-rate controller passes 106 of 107 tests and stops on one, by the rule (2026-11-10)

A¹² as the last entry proposed it: pace at the **windowed peak** delivery rate (ten round trips, expiring), bound new
data in flight at `2 × BDP` (`min_rtt × peak`), and cut the rate 15 % on a loss or a queueing delay, once a round trip.
Repairs and probes exempt. That maximum is the estimator none of the eleven earlier mechanisms had — an average of what
the lane was sending settles where it started, a peak of what arrived does not.

**It compiles, and 106 of 107 tests pass.** The one that does not is
`a_lost_opening_packet_is_re_sent_within_the_cheap_timer`, and it fails for a reason that is about the *harness*, not the
controller: that test asserts `poll_timeout()` equals the retransmission floor, and `poll_timeout()` has, since §4.221,
been `min(timer, credit refill)`. Reading `recovery.poll_timeout()` directly — the timer itself — returned a deadline at
the current instant rather than 20 ms ahead, so the assertion still fails, and I do not yet know why: the timer should
have been re-armed on the last send.

**Four attempts on that one test, so by the standing rule this stops rather than becoming a fifth.** What is established:
the controller's shape is right (peak rate, inflight cap, multiplicative cut); what is not is how a padded sender and the
retransmission floor interact in the fake-clock harness — the same class of problem that took four rounds over the
`pump` harness (§4.219–§4.223).

**Nothing landed**: the tree is `83b33c1`'s state, 107 tests green, no controller in the engine. The next round should
first give the recovery timer its own accessor for tests (`Retries::deadline()`), which makes that assertion independent
of the schedule, and then re-run A¹² unchanged.
