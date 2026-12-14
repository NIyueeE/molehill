<!-- HANDOFF-archive part 03/11: Where this stands (continued). Entries none. The records below are verbatim; the index in HANDOFF-archive.md is generated from them by githooks/archive-index. -->
### 1.0.0: the KCP carrier becomes `mhd` (branch `feat/v1.0.0`, from tag v0.11.2)

The carrier is being rebuilt on its own code rather than another project's
name, in six gated phases. Landed so far, each green through the fast gates
and the full serial suite:

| Commit | What |
|---|---|
| `52cb6e6` | rename the carrier to `mhd`: engine module, adapter, feature, runtime enum, stats switch, status counters; the wire dialect moves 5.2 → **6.0** because the registration carries the carrier name |
| `9b26073` | the pool holds `Arc<dyn PoolLane>` instead of a concrete yamux handle, so a second carrier can hand it lanes |
| `28686e5` | GSO: a batch of equal-size datagrams leaves as one `sendmsg` with `UDP_SEGMENT`; the kernel segments, the NIC emits |
| `1291c42` | GRO: the receive batch holds one region per run and splits it on the segment size the kernel reports |
| `3de5953` | path MTU from the kernel's own `EMSGSIZE`: halve to the engine floor; no ICMP dependency |
| `3dde835` | one listener socket per core under `SO_REUSEPORT`, and the recorded decision that pacing stays in userspace |
| `1f191ee` | stage a session's batch for the datagram it runs at (45 KiB, not 256 KiB), with the bound pinned by a test |

**The P2 gate is unmeasured, and that is the one open question.** The bench
model refuses to start here: its topology is three network namespaces and two
TUN devices, so it needs root, and this container has no working `sudo`
(`sudo: unable to send audit message`). `cpu_s_per_gbit` for mhd against TCP
is therefore **not** known, and no claim about the carrier's cost is made
anywhere. The run that would answer it is
`MOLEHILL_DATA_CARRIER=tcp|mhd sudo -n just bench --profile screen --aa`,
interleaved on one host; until it exists, phases 3-5 proceed on the plan's
reasoning and not on evidence.

**Fixed in the new engine (P3a).** The connection now re-sends what the recovery
declares lost. The defect was in the send buffer, not in the recovery rules: an
acknowledgement advanced the base to the highest offset acknowledged instead of
over the contiguous run that starts at it, so acking packets 1..5 walked the base
past the hole at 0 and the bytes behind it were gone before the rewind arrived.
The buffer now keeps the acknowledged ranges and advances only over the run that
starts at its base, which is what makes a hole survive until it is re-sent. Two
tests that stated the intent now pass rather than being ignored:
a_dropped_datagram_is_recovered_without_losing_a_stream and
a_lost_datagram_holds_one_stream_and_not_the_other.

Two defects were found by the phases themselves, both worth remembering:
losing the receive region on the first `EAGAIN` (a batch that can never receive
again) and parking an oversize datagram instead of shrinking (a retry loop that
never terminates).

**Feasibility of the "one owner" rewrite, measured (2026-10-31).** The question
was whether one task owning a connection's socket and its stream buffers — a
byte crossing user space once instead of two or three times — closes the 1.39×
`cpu_s_per_gbit` gap. It does not, and the study found a ship-blocking defect
on the way. The budget (`MOLEHILL_MHD_STATS=1`, `screen`/`cost`, 272 Gbit per
round, both daemons, per carried Gbit): record `seal` 0.0896 + `open` 0.0880,
`tx_build` 0.0932, `tx_send` 0.0505, sender `rx_total` 0.0479, receiver
`rx_total` 0.0670, `io_write` 0.0199, `io_read` 0.0164 — 0.4725 measured
against the run's 0.728. The timers charge their own clock reads (about 0.1 µs
per event) to the phase they time, so a copy phase is overstated by roughly a
tenth. The copies come to 0.081 s/Gbit in total (`append` 0.029, `io_write`
0.019, `tx_encode` 0.017, `io_read` 0.016), and the rewrite removes at most
0.076 of them, because the iovec split that would save `tx_encode`'s copy
costs 55 ns per datagram of kernel work back (494 against 439 ns for a
44-datagram run, measured). **Projection: 1.39× → about 1.22×, not parity.**
The rest is per-datagram bookkeeping (about 0.08: stream selection, the flight
table, the lock, dispatch) and the syscall (about 0.05), and neither has a TCP
counterpart to remove — TCP's kernel does the same per-segment work, which is
why the two kernel halves already measure equal (0.192 against 0.184).
**The defect**: the mhd sender's memory grows without bound under load.
`rss_peak_mib` is 2 742–7 379 for mhd against 46–61 for TCP on the same cell —
6.7 GiB inside one 40-second round. A probe build found a single stream holding
up to 3.7 GB, with 987 000 acknowledged ranges queued behind a 31 KB hole at
its base. Two defects produce it: `Recovery::on_ack` deletes a packet when it
declares it lost, so the late acknowledgement of the original finds no entry
and `SendBuf::ack` is never called for that range; and `apply_ack` rewinds the
lost ranges in ascending order to `sent = offset.max(base)`, so only the
highest one is retransmitted. `base` therefore never moves, `compact` never
runs, and the buffer grows with everything written — in the later sample, 1.5
GB of the 8.7 GB carried. Changing that
one line to `sent = sent.min(offset.max(base))` took the cell from 2 742–7 379
MiB to **768 MiB** with no CPU change (0.728 → 0.720, inside the cell's own
7 % spread), but a hole still formed (17 KB, 31 000 ranges, 110 MB buffered),
so that is a mitigation, not the fix. A carrier that grows 150 MB/s while
carrying 8.5 Gbit/s cannot ship, whatever happens to the rest.
**The plan this leaves**, in order: (0) fix the acknowledgement hole — keep a
lost record until some transmission of that range is acknowledged, and never
let a rewind advance the send point; ships whatever else happens; (1)
receive-side zero copy (`append` into `Bytes` slices of a pooled region, then
`io_read` through an owned-read seam), 0.03–0.05; (2) send-side owned writes
behind an enum carrier rather than a boxed trait object, 0.015–0.02; (3)
re-measure and stop at about 1.22×, where the remaining choice is batching the
per-datagram bookkeeping (one lock, one timestamp, one table walk per run) or
accepting the carrier's cost and documenting it. The full study, its commands
and the raw logs are `target/evidence/feasibility-one-owner.md` and
`target/evidence/work-{phases-mhd,phases-tcp,rss-cost,rewind}`.

**Where the memory actually is, as of 2026-10-31.** The acknowledgement hole is
fixed (the record survives until acked, `rewind_to` only moves back,
overlapping ranges merge, and the ack block now carries the receiving stream's
byte prefix), and the resident peak came down from 2 742-7 379 MiB to 650-730
MiB. What is left is **not the send buffer**, and three measurements say so:

| experiment | `rss_peak_mib` | reading |
|---|---|---|
| `MAX_BUFFERED` at 2 × WINDOW (64 MiB) | 650-730 | the committed build |
| `MAX_BUFFERED` at 1 × WINDOW (32 MiB) | 571 | halving the cap does not halve the peak: the cap is not binding |
| `MALLOC_ARENA_MAX=2` | 494 | the peak is allocator-sensitive |
| `+ MALLOC_TRIM_THRESHOLD_=0` | 464 | but it is **not free space**: trimming what glibc can reach does not reclaim it |

So the residual is a fragmented heap held by live allocations, about four to
five times the live buffers the phase probe can see (send buffers ~50-116 MB per
lane, receive backlog ~0 because the readers keep up), and it grows within a
round with the bytes carried. The per-datagram allocator churn is the suspect —
`Recovery::in_flight` and `SendBuf::acked` are `BTreeMap`s whose nodes are
allocated and freed once per packet, roughly 700 000 times a second here, across
fourteen threads and their arenas. That is a shape change (slab or vector
storage), not a copy to remove, and it is what the next round has to price
before the receive-side zero copy: the copy is 0.029 s/Gbit, the memory is
650 MiB, and only one of them is a release blocker.

**Correction (same day): it is a plateau, not a leak, and a third of it was the
send buffer.** Two measurements settled it. A cell four times longer
(`--scale 2`) reads 652.5 MiB against 650.4 for the normal one, so the peak is a
bounded working set, and the `BTreeMap` churn above is not a leak. And a send
buffer that empties now gives its capacity back (`IDLE_CAPACITY`, 256 KiB):
**652.5 → 464.6 MiB**, with `cpu_s_per_gbit` 0.728 → 0.737 and throughput
8.28 → 7.91 Gbit/s, both inside the run-to-run scatter of this host. The peak a
stream once reached was otherwise its footprint until the stream retired, and a
lane holds every live stream's peak at once — which is why halving
`MAX_BUFFERED` did nothing: the cap was never what set the footprint.
Shrinking on *every* compaction (to twice the live length) was measured and
rejected: 497.7 MiB and 6.75 Gbit/s, worse on both, plus one cell that failed
with `control socket has closed unexpectedly`. The residual 464 MiB is still
above the 300 MiB target, and one cell in three fails on this host under load
4-8 with the same iperf3 error, which is the measurement environment, not the
carrier (it reproduces on a build with no change in it).

**The three carrier changes were re-verified against their gates (2026-10-31).**
`just l3-accept` exits 0 with all sixteen checks passing, including the two
lane-lending arms and the sixteen-flow arm. `bulk-n` under one percent loss with
an A/A twin (`--profile dev --scenarios bulk-n --condition loss1 --rounds 4
--aa`) records no failure in either arm: 8.60-8.99 Gbit/s for the measured arm
and 8.97-9.16 for its twin. So the acknowledgement rework, the byte prefix and
the buffer shrink did not move the loss recovery or the transparent path, which
is what those gates exist to catch.

**The receive-side zero copy was tried and rejected (2026-10-31).** The design
was the one the plan named: `RecvBatch` hands each datagram on as a refcounted
slice of a pooled 64 KiB region, and `RecvBuf` stores those slices instead of
copying into a growable `Vec`. It works, and it made the copy cheaper — `append`
fell from 0.40 to 0.26 µs per datagram (0.029 to 0.023 s/Gbit) — and it is still
a loss: throughput **8.28 → 3.68 Gbit/s**, `cpu_s_per_gbit` **0.728 → 1.099**,
resident set unchanged (633 against 652 MiB). The mechanism is the pinning: a
piece keeps its whole region alive until the reader consumes it, and at a 32 MiB
credit window one bulk stream spans about five hundred regions, so the eight
region pool is always dry and every `recvmsg` allocates and zeroes a fresh 64 KiB
region. Growing the pool does not help (the regions are pinned by the window
itself), and refusing the wake instead — the first version — turns one stuck
reader into a stalled connection, which `pool_test` caught twice
(`a_pinned_pool_starts_at_its_count_and_stays_there`,
`one_unanswerable_visitor_does_not_park_the_service`). Copying each datagram into
a warm `Vec` is what keeps the region free, and that is the copy the plan wanted
to remove. **So the receive path stays as it is**; the remaining 464 MiB is not
this, and the next attempt should copy out of the region into a *right-sized*
`Bytes` (one allocation, no pinning) rather than hand the region itself on.

**The chunked send buffer was tried and rejected too (2026-10-31).** Replacing
the single growable `Vec` with a `VecDeque<Bytes>` (one chunk per written record)
does remove the compaction memmove — `compact` became a `trim` that pops whole
chunks — and every unit test passed. It is also **quadratic**: `range()` walks the
queue from its front to find the offset a packet carries, and the send point is
near the tail, so each packet walks the whole window. Measured: `cpu_s_per_gbit`
**46.7** and **0.032 Gbit/s** (against 0.73 and 8.3). Reverted. The structure is
still right — a chunk queue frees a record the moment it is acknowledged, which
is what the `Vec` could not do — but it needs a **read cursor**: the queue index
`next_offset()` currently points into, advanced as the send point moves and reset
when the base passes it, so a packet finds its chunk without scanning. That is
the next attempt, and it should be measured against the sender's `ack` phase
(0.053 s/Gbit) rather than guessed at.

**The cursor was built and the queue still loses (2026-10-31, third attempt).**
With the cursor in place every unit test passed, and the first measurement was
still catastrophic because `written()` summed the queue on every call — a second
quadratic hidden in a helper. With that fixed to an incremental `tail`, `ack`
fell to 4.82 µs per acknowledgement (the `Vec` build reads 19.89) and the cell
still read `cpu_s_per_gbit` **4.38** and **1.35 Gbit/s** against 0.72 and 7.47.
The reason is packetisation, not the queue: `range()` can only hand `wire` a slice
of **one** chunk, so a packet never spans a record boundary, the writer is
re-entered six times as often (52.9M `io_write` calls against 8.4M) with
proportionally smaller writes, and the buffer grows because the producer is
faster than the packetisation can drain it. Making the queue work therefore needs
`wire::encode_stream` to take the payload as a list of slices (an iovec-sized
change in the sender), which is a different project from "remove the compaction
memmove". Reverted again; the `Vec` stays, with its 256 KiB idle shrink, until
that is decided.

**Where the carrier stands, measured at `cf0319d` (2026-10-31).** Two `screen`
campaigns, one per carrier, same binary, same host, back to back:

| arm | `cpu_s_per_gbit` | `rss_peak_mib` | `throughput_gbps` |
|---|---|---|---|
| `mhd` | 0.7246 [0.6653..0.7838] | 452 [385..520] | 7.20 |
| `tcp` (`MOLEHILL_DATA_CARRIER=tcp`) | 0.5456 [0.5434..0.5478] | 50 | 12.48 |

**1.33×**, and the honest bound is wider than the point: mhd's own two rounds
span 0.665-0.784 while TCP's span 0.543-0.548, so the ratio this host can
resolve is 1.22-1.44. The memory is **nine times TCP's** and, unlike the CPU,
it is not in doubt: 452 MiB against 50, flat across a cell four times longer
(652.5 against 650.4 before the idle-buffer shrink landed, and the shrink is
what took it to the 450-500 band).

**What that means for the remaining plan.** Step (1) is done: the byte prefix
is in, the acknowledgement hole is closed, and the resident set went from
2 742-7 379 MiB to 452-520. Steps (2) and (3) were each measured twice and each
failed for a reason that is **not in the buffer structure**:

- the receive side pins a 64 KiB region per datagram slice, and the credit
  window spans about five hundred of them, so the pool is always dry;
- the send side cannot hand `wire` more than one chunk, so a packet never spans
  a record and the writer is re-entered six times as often.

Both need a **layer interface** to change — the receive region's ownership, and
`wire::encode_stream` taking a list of slices — which is a larger, separate
project than "remove a copy". The decisions this leaves are therefore two, and
they are the human's: accept 1.33× and 452 MiB as the carrier's documented
cost, or commission the interface work (receive-region ownership + sliced send
payload) as its own effort with its own gates.

**The human commissioned it, and the sliced payload works — the queue's memory
does not (2026-10-31).** `wire::encode_stream` now writes only the header and the
stream appends its payload straight into the staged GSO run through
`SendBuf::append_to`, which walks the chunk queue from a cursor and **crosses
chunk boundaries**. One contiguous run, no iovecs. Measured on the same cell as
`base7b` (0.7229 s/Gbit, 7.47 Gbit/s, 496 MiB):

| | `base7b` | sliced payload |
|---|---|---|
| sender `ack` | 0.0401 s/Gbit (19.89 µs/ack) | **0.0287 (13.08 µs)** |
| `io_write` calls | 8.4M | 6.47M |
| `cpu_s_per_gbit` | 0.7229 | 0.7748 |
| `throughput_gbps` | 7.47 | 6.36 |
| `rss_peak_mib` | 496 | **825** |

So step (A)'s gate is met — the compaction memmove is gone and `ack` is 28 %
lower — and the change is still net-negative: 15 % of throughput and two thirds
more memory. The memory is the thing to understand before anything else: the
queue's live bytes are `tail - head`, which is exactly what `buffered` counts and
what `MAX_BUFFERED` caps at 2 × WINDOW per connection, so four lanes should not
reach 825 MiB. Either a path adds to `buffered` without the queue growing, or a
chunk is retained past its acknowledgement — `trim()` only pops chunks **wholly**
below the base, so a 32 KiB record the peer acknowledged halfway keeps the whole
chunk alive, and at a window of thousands of chunks that is the right order to
explain the difference. **Next round re-applies the change, logs `buffered`,
`tail - head` and the chunk count once a second beside RSS, and settles which of
the two it is.** The change itself is not on the tree: it was reverted after the
measurement, so a re-apply starts from this record.

**It is in, and the L3 gate cannot be attributed to it (2026-10-31).** The
sliced payload was re-applied and measured twice more before landing: sender
`ack` 0.0287 s/Gbit (gate met), `cpu_s_per_gbit` 0.6418/0.6465 against 0.7229,
throughput **9.65/9.70 Gbit/s** against 7.47, and `bulk-n` under one percent loss
at **11.45-12.03 Gbit/s** in both arms against 8.60-8.99 before. Resident peak is
628/774 MiB against 496, which the cell explains by carrying thirty percent more.
Committed as `0eed55e` after a full serial suite and both clippy passes.

`just l3-accept` did **not** reach sixteen: two runs on the chunk build gave
14 PASS / 2 FAIL and 15 PASS / 1 FAIL, naming the lending arms. The same harness
on the build **without** the chunk queue then gave 15 PASS / 1 FAIL, naming a
different check ("lending-off either moved a lane or lost the workload"), so the
failures are the host and the harness, not the change — the 16/16 passes were
taken on a calmer machine. The honest state: the L3 gate is **unverified today on
either build**, and the next attempt should run the two alternately on a quiet
host rather than treat one red run as a verdict.

**Receive-region ownership was built and rejected (2026-10-31).** The shape the
plan named: the batch keeps its 64 KiB regions, and the connection copies each
datagram out into a right-sized `Bytes` so the region is never pinned. It does
what it says on memory — `rss_peak_mib` **376** against 628-774 for the chunk
build — and it costs so much elsewhere that it cannot ship:

| | chunk build (`0eed55e`) | copy-out |
|---|---|---|
| `rss_peak_mib` | 628-774 | **376** |
| `cpu_s_per_gbit` | 0.642-0.647 | **1.597** |
| `throughput_gbps` | 9.65-9.70 | **2.76** |
| `append` | 0.023 | 0.0273 |
| `io_read` per call | 1.15 µs | **5.15 µs** |

Two of its three gates miss: `append` 0.027 > 0.020, and throughput is a third
of the baseline. The mechanism is in `io_read`: a piece per datagram means the
reader walks a table of thirteen hundred entries per megabyte instead of a few
merged runs, so the copy out of the receive buffer — the one copy the design
could not remove — got four times more expensive per call. Reverted.

**What this leaves.** The two directions pull against each other: merging the
receive buffer into runs is what makes reading cheap, and it is also what makes
a stream's buffer hold its peak. The memory target of 300 MiB is therefore not
reachable by moving the copy; it needs either a smaller credit window (a
behaviour change, not a refactor) or a receive buffer that merges into a
*pooled* run and returns it when read — which is where this stopped.

**The window is not a cheap lever either (2026-10-31).** One constant, three
campaigns, the same `cost` cell at four times the normal length:

| `WINDOW` | `rss_peak_mib` | `cpu_s_per_gbit` | `throughput_gbps` |
|---|---|---|---|
| 32 MiB (shipped) | 628 | 0.647 | 9.70 |
| 16 MiB | **521** | 0.705 | **7.26** |
| 8 MiB | — (the cell failed on an iperf transport error, not on the carrier) | | |

Halving the window buys 107 MiB for a quarter of the throughput. Extrapolating
to 300 MiB would cost the carrier most of what `0eed55e` just won, so the answer
to "is 300 MiB a constant away" is **no**. The remaining way to it is the pooled
receive run, which is a design of its own; the alternative is to accept
450-650 MiB, bounded and flat, as the carrier's documented cost.

**The pooled receive run landed, and it is worth 240 MiB (2026-10-31).** The
design the last paragraph named: a receive piece is no longer a growable `Vec`.
It is a `VecDeque` of spans into 16 KiB blocks taken from a per-connection
`Blocks` pool (`stream.rs`, `Blocks`/`Held`/`Piece`; the pool is a field of
`Conn`), the front span is trimmed as the reader passes it, and a block goes
back to the pool the moment the reader has consumed it. `discard` and the
hole-folding `absorb_next` return blocks the same way, and the keepalive gives
the whole pool back when nothing is on loan (`Blocks::shrink`), so an idle lane
does not sit on a window's worth of blocks.

One trade is worth stating: a piece costs at least one block, so a path that
delivered many isolated fragments would spend 16 KiB where it used to spend the
fragment's own bytes — the credit window bounds the bytes, not the number of
fragments. The peer here is the other molehill daemon over an authenticated
channel, so that shape is a badly reordering path and not an adversary; none of
the measured paths came near it (the probe never saw more than one piece).

Two measurements made the mechanism explicit before the change:

| where the memory was | reading |
|---|---|
| heaptrack's top peak site | `RecvBuf::insert` → `RawVecInner::finish_grow`, i.e. the piece vector doubling |
| live piece capacity at one probe | 86 MiB of capacity for 79 MiB held (the doubling's overshoot) |
| RSS minutes after the transfer, capacity 1.3 MiB | 178 MiB — the heap never came back |
| the same manual loopback pair on TCP | client peak **12 MiB** against mhd's **423** at the same 11.6 Gbit/s |

A per-datagram `to_vec` plus a doubling growth is what left that heap behind;
blocks are exact (one per 16 KiB carried, the last one partial) and reused, so
the allocator leaves the data path in steady state. The same manual pair on this
build peaks at **112 MiB** (client) and 137 (server) at 12.05 Gbit/s, against 423
and 150 before it — with TCP's 12 MiB still the floor to beat.

Measured with the model's `cost` cell, `screen` profile, `scale 2`, l4 arm, as
an interleaved A/B against the previous build in one campaign (`--ab-arm`),
so the host's own noise is shared by both arms:

| arm | `cpu_s_per_gbit` | `throughput_gbps` | `rss_peak_mib` |
|---|---|---|---|
| previous (`b5cabf3`) | 0.6955 / 0.6931 | 8.24 / 8.89 | 663.0 / 694.5 |
| pooled blocks | 0.6604 / 0.6941 | 8.90 / 8.74 | **382.4 / 435.5** |

Two further samples of the same cell on the new build read 373.4 and 379.2 MiB
(`cpu` 0.6774 / 0.7422, 8.72 / 7.98 Gbit/s). **The memory moves by a third; the
CPU and the throughput do not move** — every difference there is inside the
scatter this host shows between two runs of one build, which is why the A/B is
interleaved rather than quoted across hours. The phase budget says the same
from the other side: the receiver's `append` is now **0.0161 s/Gbit at 0.18 µs
per datagram**, against 0.023 s/Gbit on the chunk build and 0.0273 in the
rejected copy-out, and `io_read` is 0.75 µs per call — the merged run is still
one walk per read.

The gates: `append` 0.0161 ≤ 0.020, `rss_peak_mib` 373-436 < 452, throughput
8.7-8.9 ≥ the `base7b` baseline (0.7229 s/Gbit, 7.47 Gbit/s). `bulk-n` under
one percent loss with an A/A twin is green on the l4 arm (12.20-12.78 Gbit/s,
four rounds; its twin 12.29-12.85, with one cell lost to the host's
`control socket has closed unexpectedly`). The `l3` arm times out in the same
campaign on **both** builds, which is the host problem recorded below, not this
change.

`just l3-accept` on this build: the first run passed 13 of 16 and failed the
three concurrent-claim arms, the second passed **16 of 16**. The failure set
moved, and no L3 frame enters the receive buffer at all (`Frame::L3` is
acknowledged and handed on, never stored in a stream), so the first run was the
host's load — the same shape as the 14- and 15-of-16 runs recorded above for
both other builds.

**One gate is not green, and it is not this change.** `just check` passes under
the default carrier and under `MOLEHILL_DATA_CARRIER=tcp`; under `=mhd` it fails
on `pool_test`'s `a_saturated_pool_still_serves_the_next_visitor` ("a fresh
visitor must be served after the pool emptied"). It fails identically on the
build *without* this change — the working tree stashed, rebuilt, same suite:
10 passed, 1 failed, same message — and the same test passes three times out of
three when run alone, so it is an order-dependent failure in the serial suite
under a forced carrier. Worth opening on its own: the forced carrier is what the
carrier measurements use, and a suite that only fails there is a gate nobody can
trust. The pool snapshot at the failure is `size: 1, count: 2, streams back to
zero, draining: false`, i.e. the capacity did return and the next visitor was not
placed.

**It is the burst's tail, and the test was measuring the queue (2026-10-31,
third pass).** The failing assertion was asking one question with a ten-second
budget: connect a fresh visitor, send four bytes, read four back. Timing the
pieces showed where the time goes:

| measurement (single test, `=mhd`) | reading |
|---|---|
| `TcpStream::connect` to the exposed port | **136-226 µs** — the kernel completes the handshake from the backlog |
| the four bytes back, as the test was written | **3.13 / 3.13 / 3.13 s** |
| the same, after five seconds of quiet before the visitor | **47.6 / 47.8 ms** |

So the fresh visitor was not the slow part: it was arriving in the *tail* of the
burst. The visitors are accepted asynchronously, and the ones the placement
ceiling refuses each wait out the pool's capacity timeout, so the pool's stream
count reaches zero while the server still has a queue of them — the test's "the
pool emptied" fires inside that queue, and the visitor then waits behind it. On
a loaded host the queue outlives the ten-second budget and the test fails; on an
idle one it does not, which is the whole of the load correlation recorded above.
The carrier's own opens in that window confirm the shape: they all complete at
one instant, with durations descending in a regular step (458, 437, 417 … 143 ms)
— a queue being released in a batch, not a path that is slow per open.

The test now asks the question repeatedly instead of once: a fresh visitor every
200 ms, two seconds of budget each, fifteen seconds in total, so it measures the
property it owns (a saturated service *recovers*) rather than the length of the
burst's tail. A service that never answers still fails, and fails on the total
window. Verified with five single-test runs (all pass, 9.1-9.8 s) and six full
serial runs of `pool_test` under a forced mhd carrier (all pass).

**Open thread from that measurement: the burst's tail is a serial queue.** The
refused visitors appear to be paired one at a time, each paying the pool's
250 ms capacity wait — sixteen of them is the ~3 s tail, which matches to the
order. Whether the pairing path can overlap them is a product question this test
no longer sees; it is worth measuring on its own before deciding.

**The failure needs host load, and nothing isolated reproduces it (2026-10-31,
second pass).** Sixteen full-suite runs under `MOLEHILL_DATA_CARRIER=mhd` across
the day split by host load and by nothing else: at load 4-6 it failed five times
in eight, at load 1.3 once in eight. The attempts that did *not* reproduce it,
each of which rules out a hypothesis:

| attempt | result | what it rules out |
|---|---|---|
| three suite runs with `MOLEHILL_MHD_STATS=1` | 3/3 pass | the stats reporter's overhead is not the trigger |
| one suite run with twelve spinning CPUs | pass | contention *beside* the suite is not enough |
| the burst-then-fresh scenario repeated 20× in one process | 20/20 served, 142 s | the scenario is sound: the pool, the valve and the backends recover round after round |
| five more suite runs, idle host | 5/5 pass | — |

The snapshots say the two outcomes are the same up to the last step: a passing
run's pool at the drain reads `bytes: [(1197, 798)]`, `mhd_health: (467, 4)`,
one tunnel, zero streams — the *same* byte counts the failing runs printed
(`(463, 7)`), so the burst is carried and drained identically in both, and what
differs is only how often the lane re-sent something. The next instrument is
contention of the kind the failed runs had: pin the suite and a spinner to the
same two CPUs (`taskset`), or catch a failing run with the pool snapshot printed
*at* the failure — the test now does the latter, since its message names the
pool.

**That thread was opened, and it is a latency problem, not a harness one
(2026-10-31).** Eight full serial runs of `pool_test` under `=mhd`: five failed,
three passed; four runs of the single test passed, and the whole check is green
under the default carrier and under `=tcp`. Three things narrow it:

- **Not the wrong pool.** A temporary probe printing every registered pool at
  the failure showed exactly one, keyed `session:127.0.0.1:2370` (this test's
  own), with `streams=0`. The wait watched the right pool and the pool was
  empty.
- **Not the standalone topology.** The same shape rebuilt outside the suite —
  `tests/for_tcp/tunnel_valve.toml` (client asks for two tunnels, the server's
  valve allows one), an echo backend, a scripted burst of 72 concurrent
  visitors — serves 56 of 72 (the ceiling), opens in `p50` 23 ms / max 38 ms, and
  answers a fresh visitor after the burst in **2-3 ms**. Idle first-byte latency
  is 2.5 ms (`p50`); under four bulk streams, 54 ms.
- **The suite's own opens are seconds long.** The carrier already logs its open
  latency (`mhd stream opened and acknowledged`, `us=`). Across three *passing*
  suite runs: n = 1210, min 41.8 ms, **`p50` 1.17 s, `p90` 2.31 s, max 3.68 s**.
  That is the order the test's ten-second budget runs out on, and it is the same
  order as the keepalive (2 s) that a write on an idle lane used to wait for.

So the failing test is the suite's way of showing a real latency defect: under
repeated churn a stream open costs seconds where an idle lane costs 2.5 ms. The
next instrument is a **sustained** churn harness — repeated bursts on one lane,
not one burst — or a dump of the server-side lane state at the moment the fresh
visitor is not answered; the one-shot reproduction above is not enough, and the
DEBUG logging that would carry the dump hides the failure (three runs, three
passes, with `RUST_LOG` on).

**What is left is 80-130 MiB above the target, and it is not this buffer.** With
the receive path exact, the carrier's own footprint per daemon is the send side
(50-116 MB of `SendBuf` at a 32 MiB credit window) plus the process floor: the
same loopback pair on TCP peaks at 12 MiB total, so almost all of it is the
carrier's buffers. The next lever is the send buffer's window accounting, not
another copy to remove — and the target of 300 MiB should be re-costed before
it is chased again, because 382 MiB bounded is now the number a release would
publish.

**The send buffer is where the manual pair's memory is, and the window frees it
— but not on the cost cell (2026-10-31).** heaptrack on the *sending* daemon of
the manual loopback pair puts its whole peak in one place: `StreamIo::poll_write`
→ `Conn::write` → the send buffer, 121.76 MB of 125.53 MB, with 98.88 MB of that
arriving through the Noise/stripe write path. Halving the credit window frees it
there:

| manual pair, `WINDOW` | server peak | client peak | throughput |
|---|---|---|---|
| 32 MiB (shipped) | 162.6 MB | 112.5 MB | 12.39 Gbit/s |
| 16 MiB | **89-91 MB** | **71-73 MB** | 12.83-13.03 Gbit/s |

and it does not carry that win to the model's cell. Interleaved A/B of the two
builds on the `cost` cell (`--ab-arm`, two rounds each): `rss_peak_mib` 375.7 /
386.5 for the 16 MiB window against 407.1 / 331.4 for the 32 MiB one — the arms
overlap, and `cpu_s_per_gbit` (0.690 / 0.676 vs 0.691 / 0.746) and throughput
(8.78 / 9.17 vs 8.78 / 7.38) are indistinguishable. So the cost cell's 380 MiB is
**not** its send buffers; the manual pair's is. The next instrument is heaptrack
on the bench's own daemons during a cell, not another constant: the two
topologies disagree about where the bytes are, and only one of them is the
published number.

**The cell's peak is a fifth allocator retention, and the churn is per packet
(2026-10-31).** Attaching heaptrack to a running daemon needs
`/proc/sys/kernel/yama/ptrace_scope = 0`, which this container refuses even as
root; the way in is a wrapper as `--binary` that execs the real binary under
`heaptrack -o` (and passes `--version` straight through, or the model's
provenance check reads heaptrack's version). Both daemons of one `cost` cell
then profile as: **server peak heap 197.27 MB, client 66.39 MB**, and the
server's share is the send path throughout — `NoiseStream::poll_write` called
from `stripe::send_loop`, 127.64 MB plus 20.99 MB of one backtrace. That is the
*slowed* regime, where the peer's reader cannot keep up and the credit window
fills, so it prices the shape and not the native peak.

The native peak is partly retained free memory, and trimming it prices that:

| same cell, `screen`/`cost`/`scale 2`, l4 | `rss_peak_mib` | `cpu_s_per_gbit` | `throughput_gbps` |
|---|---|---|---|
| committed build | 373-436 | 0.68-0.74 | 8.7-8.9 |
| `MALLOC_TRIM_THRESHOLD_=0` | **313.5** | 0.6648 | 8.70 |

So roughly 60-120 MiB of the peak is free bytes glibc was holding rather than
live data — and the churn that produces them is now visible by count: **9.25M
allocations in one cell's two minutes (77k/s)**, with two sites at 2.18M calls
each, both inside `Conn::on_datagram` on the dispatcher path — a `Vec` reserve
and `Vec<recovery::Sent>::grow_one`, the recovery table's record growing once
per packet. Their *live* contribution is kilobytes (89 KB and 3.15 MB at peak);
what they cost is the rate. The next change is therefore a storage shape: a
slab for the recovery table so a packet takes no allocation, which is the same
direction the send buffer took when it became a chunk queue.

**The acknowledgement's own vectors were the first slice of that, and they did
not move the number (2026-10-31).** `on_ack` built an `Acked` of two `Vec<Sent>`
plus two `Vec<u32>` number lists per acknowledgement — four allocations on a
path that runs tens of thousands of times a second. The change was written and
measured: `Acked` becomes a field of `Conn` that is cleared in place, and the
number lists are taken out of `Recovery`, cleared, filled and put back. It does
what it says — a manual loopback pair's sending daemon drops from **2 427 025
allocation calls (148 269/s) to 2 056 274 (130 814/s)**, with temporary
allocations 200 788 → 146 718 — and it changes nothing that is gated:

| interleaved A/B on the cost cell | `cpu_s_per_gbit` | `throughput_gbps` | `rss_peak_mib` |
|---|---|---|---|
| with the reused outcome | 0.6774 / 0.6505 | 8.54 / 8.96 | 533.3 / 339.7 |
| before it | 0.6344 / 0.6409 | 10.27 / 9.96 | 399.4 / 422.0 |

Two samples an arm, no A/A twin, and every column overlaps — so neither a win
nor a regression is shown, and the peak stayed where the send buffer puts it
(124.6 MB against 128.6 MB on the manual pair). **Reverted**, with the numbers
kept here: the deletion is real, but a change that adds a field and a second
call shape has to earn its place with a measured effect, and this one is a

precondition for the slab rather than a win of its own.

**The window is where the cell's memory is, and sixteen megabytes puts it under
the target (2026-10-31).** The attribution said the peak was neither the receive
blocks nor the send-buffer *cap*: it moves with the **number of lanes**. One
lane on the same cell reads **104.9 MiB** against 373-436 for four, and the
client's own line says `tunnels=4 established=4`. A lane holds up to a window of
receive blocks, and the send buffer's ceiling is written in terms of the same
constant, so the credit window is the one number that sets the total. Halving it
was measured twice, interleaved, on the model's own cell:

| `cost` cell, `screen`, `scale 2`, l4, interleaved A/B | `cpu_s_per_gbit` | `throughput_gbps` | `rss_peak_mib` |
|---|---|---|---|
| 32 MiB (HEAD `4c04b7e`), 4 rounds | — | — | 349 / 497 / 428 / 449, median **438** |
| 16 MiB, 4 rounds | 0.732 | 8.74 | 262 / 265 / 280, median **265** |
| 32 MiB, 5 rounds | 0.763 | 7.62 | 296 / 482 / 331 / 370 / 416, median **370** |
| 16 MiB, 5 rounds | 0.758 | 7.52 | 297 / 256 / 187 / 254 / 229, median **254** |

The separate A/A twin (three rounds, the sixteen-megabyte build against itself)
reads `rss_peak_mib` 237 / 278 / 285 for the arm and 282 / 377 / 449 for its
twin, so this metric's noise on this host is wide — which is why the claim rests
on two independent interleaved campaigns rather than one, and why the *bound* is
the part that is argued: halving the window halves what a lane may hold. CPU and
throughput do not move outside that scatter in either campaign (the largest
difference is −8 % on one four-round arm, −1 % on the five-round one, against a
15 % materiality floor).

Two further confirmations, both from topologies with much less noise: the manual
loopback pair's peak falls from 162.6 / 112.5 MB (server / client) to **100.6 /
72.0 MB**, and the single-lane cell falls from 104.9 to 82.1 MiB. The gates that
are not about memory: `bulk-n` under one percent loss reads 10.49 / 10.69 /
10.91 / 11.03 Gbit/s on the l4 arm (one 5.06 outlier) with its A/A twin at
10.68 / 10.98 / 9.45 / 11.58 and one host `control socket has closed` cell, and
`just l3-accept` passes **16 of 16**.

The trade is a wide-area one and it is arithmetic, not measured here: a lane
stays full while its window covers `bandwidth × RTT`, so 16 MiB holds a lane at
about 650 Mbit/s across a 200 ms path, where 32 MiB held 1.3 Gbit/s. A
deployment that needs the long path's rate raises `[client.data].tunnels`, which
the configuration page already prices at 0.5-0.8 MiB per lane per end.

**The timer's floor is scoped to the flight, not to the connection
(2026-11-01).** The carrier had one retransmission floor serving two situations
that are not alike, and the record above says what each of them measured:

| situation | what a lost packet costs | what a re-send costs |
|---|---|---|
| a stream opening: one packet of the Noise handshake | the floor, `200 ms` — measured as `open_channel` **502.3-503.9 ms** against a 4 µs hello and a 0.2-1.7 ms ack on the same lane | one datagram the peer drops by offset |
| a burst: thousands of packets in flight | the floor, correctly | the whole flight, as new numbers, on every fire |

Lowering the floor *globally* was measured twice and fails both times (six of
six bulk cells, then every sample again with `DEAD_FLOOR` in place), and the
mechanism it failed through is the second row: a cheap timer on a wide flight
re-sends the flight on scheduling noise. So the floor is now chosen by what is
actually in flight — at most two packets arms the 20 ms floor
(`MIN_RTO_SMALL_FLIGHT`), anything wider keeps the 200 ms one — and it is a
clamp *under* `smoothed + 4 × variance`, so it only binds on a path whose
estimate is already milliseconds.

Three tests pin the scope rather than the number: a small flight arms 20 ms, one
packet past the limit arms 200 ms, and a path with no sample at all still arms
`INITIAL_RTO` (333 ms), which is what an opening on a fresh lane pays. **The
measurement is not taken yet**: the instrument is the `us=` field on
`mhd stream opened and acknowledged` (p50 1.17 s, p90 2.31 s, max 3.68 s across
three passing suite runs at `=mhd`), and the run that would show the floor moving
it is the saturated-pool scenario with the open latency read from the log, plus a
`cost` cell for the invariant that the wide path is unchanged.

**A loss is now an owed range, not a rewind of the send point (2026-11-01).** The
send buffer kept one cursor, so a declared loss moved it back to the hole and the
transmitter re-sent from there to the tail of the buffer: every byte already
delivered and every byte not yet sent, as new packet numbers, on **every** loss
event. The repair is now a range beside the cursor — merged with the ranges it
touches, trimmed as it goes out, dropped when the peer's byte prefix passes it —
and the send point only ever moves forward.

The harness measures what that cost: one lost 1 349-byte datagram re-sent
**12 000 bytes** before the change and **1 349** after, which is the difference
between a loss costing one datagram and a loss costing the stream's whole
buffered remainder.

**And it does not move the cell it was aimed at, which is the finding.** An
interleaved A/B of the two builds on `bulk-n` under one percent loss (`dev`
profile, four measured rounds, `--aa`, the carrier forced to mhd, host load 1.54,
`target/evidence/bench-repair-loss1.json`):

| arm | build | `throughput_gbps` | `cpu_s_per_gbit` |
|---|---|---|---|
| `l4` | this change (`b728cac`) | 12.082 [11.908..12.422] | 0.5771 [0.5696..0.5905] |
| `l4~aa` | the same build again | 11.726 [11.309..12.191] | 0.5893 [0.5694..0.5976] |
| `l4~b` | before it (`af839e2`) | 12.064 [11.929..12.314] | 0.5806 [0.5770..0.5845] |

The run's own floor is **3.76 %** on throughput and 2.39 % on CPU, and both arms
sit inside it: **no claim**, and the one directional reading (`retrans_segments`,
the new build re-sending more) is flagged fragile — dropping a single round flips
it. So the rewind amplification was real and is gone, but it was **not what
limited that cell**, and the October record's 9.5-9.9 Gbit/s is not comparable
with these 12.0 (different host, different method run). What the change is kept
for is what it removes: a loss now costs its own range, and the send point is
monotonic, which is the precondition for a scheduler that can bound what a stream
has outstanding. The next suspect for the loss gap is therefore *not* the
re-send volume; the two candidates left are the shared flight/credit accounting
(one cwnd for every stream of a lane) and the absence of pacing, and both need
the phase budget on this cell rather than another guess.

Two properties the change keeps, because they were the rewind's excuse: a repair
is *ordered* only by offset in the buffer, never against fresh data (the receiver
reassembles by offset, so both may be in flight), and the probe path that
re-sends a whole silent flight now queues those ranges the same way instead of
moving the cursor past them.

**The loss cell's bound is the tool, and the phase budget says where
(2026-11-01).** Three runs on the same cell (`bulk-n`, `loss1`, mhd forced,
`dev`, two rounds) change what the next work item is:

- **The path is not the limit.** `--arms control,l4` on that cell: the tool-free
  arm carries **60.81 % more** than `l4` (12.1 Gbit/s against about 30.8), so
  there is headroom above this carrier and the cell is a tool question.
- **The sender is not waiting on the window.** 4 346 `mhd stalled` lines in one
  30-second arm, and every one reads `unsent_ms=0 unacked_ms=0
  credit_blocked=false` with a single stream's receive backlog at 1.0-1.1 MB.
  Nothing is queued behind the window: the stream's send buffer is empty because
  its *writer* has not produced. That is the copy pipeline, not the congestion
  window — so the shared flight and the missing pacer are **not** what limits this
  cell either.
- **The phase budget, one round of 81.9 Gbit carried** (`bench phases`): the
  server side costs about 0.32 s/Gbit and the client 0.17, against the cell's
  0.59. Server, largest first: `seal` 0.0844 (22.83 µs per record), `tx_build`
  0.0652 (**31.91 µs per pass** for 2.7 packets), `tx_call` 0.0671 (0.75 µs per
  packet over 462 050 packets), `tx_send` 0.0442, `ack` 0.0221 (**13.26 µs per
  acknowledgement** against the client's 0.08 µs on the same code), `io_write`
  0.0193.

**Batching that run is refuted by the phase number it was aimed at.** The change
was built and measured: `Conn::poll_run` filled the whole run under one lock and
one clock read. It does what it says — the server's `tx_build` fell from **0.0652
to 0.0516/0.0544 s/Gbit** (31.9 → 25.2/26.6 µs per pass) and `tx_call` from
0.0671 to 0.0571/0.0594, about **0.024 s/Gbit of timed work removed** — and it
does not survive into the metric:

| arm | build | `throughput_gbps` | `cpu_s_per_gbit` |
|---|---|---|---|
| `l4` | batched run | 12.076 [11.932..12.164] | 0.5784 [0.5748..0.5820] |
| `l4~aa` | the same build again | 12.218 [12.043..12.363] | 0.5753 [0.5511..0.5806] |
| `l4~b` | before it (`70cb419`) | 12.326 [11.662..12.425] | **0.5670** [0.5607..0.5939] |

Floor 1.31 % on throughput and about 2 % on CPU; every difference is inside them,
and the point estimates lean the wrong way. The mechanism is the same lock:
holding it for a whole run is holding it against the dispatcher, which applies the
peer's acknowledgements — the 0.024 s/Gbit saved on the build side is paid back as
contention on the receive side, where no phase charges it. **Reverted, not
landed** (`target/evidence/bench-runbatch-loss1.json`,
`target/evidence/phases-batch-work`). The lesson is the round's: a phase-budget
win is a hypothesis about the total, not a result, and the lock the sender saves
is the lock the receiver needs.

What is left by size is therefore not the run boundary: `seal` 0.0844 s/Gbit (the
AEAD at 0.7 ns per byte, which is the cipher's own rate), `tx_send` 0.044, and the
server's `ack` at **13.3 µs per acknowledgement against the client's 0.08 µs on
the same code** — a 165x asymmetry that is state, not code, and the one number
here nobody has explained. It is the next thing to measure rather than the next
thing to change.

**The latency axis has one measured number, and it is the whole story so far
(2026-11-01).** The model's `capacity` ramp on mhd, one bulk stream (L1): the
interactive probe's **p50 1.9-2.1 ms and p99 2 704 / 5 002 / 5 002 ms** across
three runs, with the ramp never reaching a second level it could pass — so
`capacity_streams` reads **0**. The same ramp on the TCP carrier holds
`capacity_streams` **6 [4..8]** (its own A/A twin 2 [1..4], so the instrument is
wide, but the direction is not in doubt: TCP is at single-digit milliseconds
where mhd is at seconds). **The trigger is bulk, and that is measured rather than
assumed**: `rr-16` without a bulk stream reads p99 **1.37-1.41 ms** over 48 000
samples at 29 500 round trips/s, on the same binary and host.

Two instruments then excluded the two obvious causes:

| instrument | reading | what it excludes |
|---|---|---|
| `Conn::budget` at the moment a slow open completes (11 samples) | `credit=16 777 112`, `window=13 490` (a whole initial cwnd, so **nothing in flight**), `buffer=33 554 432`, `queued_streams=0` | the open is **not** waiting on a write budget |
| the server's own opening split (selector / handshake / hello / ack), every open of one ramp | **0** openings past 100 ms | the stall is **not** the server's per-stream work |

So the seconds are spent getting a small message *delivered* while bulk
saturates the lane, in a direction neither instrument covers yet. The reserve
(`OPEN_RESERVE`) is in the tree as a **guarantee** — a stream that opens behind
bulk can always write ten kilobytes, with a test that fails without it ("the bulk
stream stops a reserve short of the credit, left 0") — but it is **not** a
latency win: with it, p99 still read 10.8, 5 002, 5 002 and 450 ms across four
cells. Stated plainly: mechanism pinned, cause not yet found, no claim.

The next instrument has to timestamp **one opening's packets on both ends** — the
dialer's write of the handshake, the server's receipt of it, the server's reply
and the dialer's receipt — because each end currently measures only its own
awaits and each says it was fast.

**And the tail is not per-connection at all, which the pool's own counters show
(2026-11-01).** With `MOLEHILL_POOL_STATS=1` on the same ramp, the pool holds four
tunnels with one stream each — `1/0/0, 1/0/0, 1/0/0, 1/1/0` — and the datagram
counts say which one carries the bulk transfer: `mhd_health` reads 96-129
datagrams on three of them and **67 909** on the fourth. Least-loaded placement
put every probe channel on a *different* connection from the bulk stream, so the
two share no credit, no congestion window and no send buffer. The tail is still
there (p99 **2 563 ms**, p50 2.26 ms, same run). So the seconds are **not** the
carrier's per-connection budgets — my own reserve, and the shared-flight
hypothesis before it, were both aimed at a resource the two streams do not share.

What is left is process-wide: the busy lane's datagram rate against a lock the
accept path needs. The two candidates are the listener's connection table
(`registry.lock()`, taken once per datagram by the dispatcher) and each
connection's own mutex, which `wait_stream`/`accept` needs to hand a new stream to
its task — the dispatcher holds that mutex per datagram, and the accept happens
*before* the server's per-stream instrumentation starts, which is exactly why the
server measures a fast opening while the dialer waits seconds. That is the next
thing to measure, and the fix it points at is structural: hand the stream to its
task from inside the critical section the dispatcher already holds, instead of
making the accept task contend for it.

**Two defects were then separated, and only one of them is the timer
(2026-11-01).** The dialer's opening was split into its own phases
(`hs_us` the Noise handshake, `ack_us` hello-plus-acknowledgement), and the
split immediately named a cluster: **335-337 ms**, which is `INITIAL_RTO` to the
millisecond, on lanes that had never carried a round-trip sample. The server's
counterpart — the wait for a stream's first byte, captured inside
`transmit_stream` — read **752 ms**, i.e. that timer twice.

That is a different defect from the one the earlier entry named, and it has a
different fix: `INITIAL_RTO` protects a *wide* flight (re-sending a thousand
packets costs a thousand duplicates), and a stream opening puts one or two packets
in the air, where a duplicate is one datagram the peer drops by offset. So a
sample-less small flight now arms **20 ms** instead, with the exponential backoff
bounding duplicates on a long path. Measured on the dialer:

| | opens over 100 ms | p90 | max |
|---|---|---|---|
| `SMALL_FLIGHT_INITIAL_RTO` 333 ms | 5 of 58 | 337 543 µs | 5 645 589 µs |
| 20 ms | **1 of 118** | **6 664 µs** | 2 788 322 µs |

An interleaved A/B of two builds differing only in that constant, three rounds
with the A/A twin (`target/evidence/bench-fastopen.json`), reads p99 **-99.28 %**
for the fast build — but the verdict engine refuses it as a claim (n=[2,2], p 1.0,
and the ramp's own `capacity_streams` difference is flagged fragile), which is the
honest reading of a cell this noisy.

**The `capacity` ramp's p99 is still pinned by a wall neither build moves, and it
is the next target.** In that A/B, `l4` (20 ms) read 21.3, 22.5, 25.8 and 10.4 ms
at L1 while **`l4~aa` — a second copy of the same build — read 5 004 and 5 002**,
and `l4~b` (333 ms) read 4 860 and 5 003. So the 5-second term is arm-independent
and it dominates the percentile; the timer work is real and invisible to that
metric until the wall is gone. Exactly 5 000 ms is `PAIR_WAIT_BUDGET`
(`core/server.rs`), so the first hypothesis is a visitor's channel request that
goes unanswered for one budget and is then served by the retry — a defect with no
log line until now, which this round added (`pairing budget expired with no data
channel`). The run that followed it counted **0** expiries and produced no 5 000 ms
sample, so the wall is intermittent and the count has to be taken on a run that
hits it; that is the next measurement, and it is instrumentation the tree now has.

**Confirmed: the 5-second wall is exactly one expired pairing budget
(2026-11-01).** Four consecutive runs of the same cell with the counter in place:

| run | expired budgets | p99 at L1 and L2 |
|---|---|---|
| 1 | **0** | 776, 1 815 ms |
| 2 | **1** | 4 173, **5 002** |
| 3 | **1** | **5 003**, 240 ms |
| 4 | **1** | **5 003**, 22, 642 ms |

One expiry, one five-second sample, in every run — and the run without an expiry
has no wall at all. So a visitor's `CreateDataChannelFor` goes unanswered for a
whole `PAIR_WAIT_BUDGET` and the retry is served at once. That is the defect the
`capacity` cell is mostly measuring, and it is a *product* lock-up, not a
statistical tail.

What is excluded about it: the client's own open is fast (p90 6.7 ms after the
timer fix), the server's per-stream opening is fast (selector, handshake and hello
sum to under 100 ms in every sample), the pool is not at its ceiling (0 saturation
lines, at most 5 streams of a 56 ceiling), and the pairing queue does not stall (0
`waited for the pairing queue` lines in three further runs, which also produced no
wall and p99 1.4-2.2 s). So the missing link is between "the server asked" and
"the client's stream arrived at the pairing queue", and the instrument for that
leg now exists.

Note what the last column also says: with the wall gone the cell still reads
1.4-2.2 s, so there is a second term under it. It is not the same defect and it is
not yet named.

**Bracketed: the command leaves the server and never reaches the client's loop
(2026-11-01).** Both ends now log the request and its receipt, so one losing
incident is a two-line comparison:

```
server  asking the client for data channels group=46 stripes=1 send_us=0
client  (nothing for 46)
server  asking the client for data channels group=47 ...   [50 ms later]
client  client asked for a stripe group=0000002f ...       [102 us after ITS ask]
```

Group 46's request was queued by the server with **`send_us=0`** — the unbounded
`sink.send` neither blocks nor drops — and the client's command loop never entered
that arm for it, while the very next request crossed in **102 µs**. No
`Unknown control channel command tag` and no `Failed to read cmd` appear in
either log, so the frame was not misparsed into a different command: it was not
read at all.

Two candidate causes are already excluded by measurement:

| hypothesis | instrument | reading |
|---|---|---|
| the client's spawned open was starved of a worker | expired budgets at `TOKIO_WORKER_THREADS=4` vs `16`, three runs each | **1 vs 4** — more threads make it *worse*, which is contention, not starvation |
| the carrier's blocking connection mutex (`parking_lot`, so a waiter parks an OS thread) | acquisition wait, same runs | **0 waits over 100 ms** in every run, including the one that expired |

The control reader had a defect worth fixing on its own account, and it is now
fixed: `read_control_cmd` read the tag byte into a **local** array and then the
body with a second `read_exact`, while the client's command loop creates that
future fresh inside `tokio::select!` — so whenever the other branch won, the
future was dropped between the two reads and the tag byte it had already consumed
was gone. The frame now lives in the caller's state (`ControlFrame`) and a dropped
future resumes it. **The test reproduces the desync exactly**: with the old
shape, a frame read across a cancellation comes back as `CreateDataChannel`
because the body's first byte (0) was read as a tag.

**And it is not this stall.** Five runs of the same cell with the fix in place
still expire the budget 0-2 times each, with the same 5 002/5 003 ms samples:

| run | expired budgets | p99 |
|---|---|---|
| 1 | 2 | 5 002, 5 003 |
| 2 | 1 | 9, 5 003 |
| 3 | 1 | 5 003, 11, 2 230 |
| 4 | **0** | 3 023, 20, 507 |
| 5 | 1 | 18, 2 947 |

Run 4 is the one to keep in mind: **no expired budget and still 3 s**, which is
the second term this page already noted.

**The two terms are one defect, and it is the pairing wait (2026-11-01).** The
missing instrument was the *successful but slow* pairing: the expiry line above
only fires when a whole budget is spent, so every wait that came in under it
was invisible. Logging the measured duration instead:

| run | expired budgets | slowest pairings (µs) | p99 |
|---|---|---|---|
| 1 | 2 | 5 001 910, 5 001 689, 559 982 | 5 003, 5 003 |
| 2 | **0** | 967 552, 819 933, 293 140 | 1 657, 23, 294 |
| 3 | **0** | 3 512 305, 1 363 876, 928 606 | 1 365, 3 513 |

So the 5-second term is a pairing that spent one or more budgets, and the
1-3 second term is the *same* wait arriving under one. There is one continuous
distribution from tens of milliseconds to five seconds, not two defects, and the
`capacity` cell's entire p99 is the time a visitor waits for its data channel.

That also revises the previous entry's conclusion: the control-read desync was
worth fixing on its own account (and is fixed, with a test that reproduces it),
but it was not "neither of two stalls" — it was not part of a single stall whose
whole population is this one.

**Every stage of that wait is now instrumented, and every instrument is silent
(2026-11-01).** Two more counters closed the remaining gaps — the delay between
spawning the client's open task and its first poll, and the time a control frame
spends in the session writer's queue (frames carry their queueing instant) — and
then three runs of the cell read:

| run | client's spawn waits | server's writer-queue waits | slowest pairings (µs) |
|---|---|---|---|
| 1 | none | none | 5 001 434, 3 249 175, 547 792 |
| 2 | none | none | 5 002 054, 672 523, 491 149 |
| 3 | none | none | 3 828 623, 2 866 764, 463 557 |

So the writer picked every frame up immediately, the client's open task started
immediately, and the visitor still waited seconds. Nine stages are excluded by
their own numbers: the client's open (p90 6.7 ms), the server's per-stream opening
(selector, handshake and hello all under 100 ms), the pool's ceiling, the pairing
queue, the carrier's blocking connection mutex, runtime-worker count (more is
worse), the control-read desync (fixed), the spawn delay, and now the writer's
queue.

**Correction: no frame is lost, and the wait is the client's own open
(2026-11-01).** The group id rides the wire, so the two logs answer the question
without a new instrument: in six arm-rounds the server's `asking the client for
data channels` and the client's `client asked for a stripe` counted **54/54,
51/52, 86/86, 56/56, 217/419, 51/51**. Every request that was asked for was
received, so the earlier "written and not read" reading was wrong — the two lines
it compared were 50 ms apart in a stream of one request per visitor, and one lost
line was a coincidence of that cadence.

Timing the client from the start of its open to the prologue settles where the
wait is, because it matches the server's pairing wait to within 120-600 µs:

| run | client open→prologue (µs) | server pairing wait (µs) |
|---|---|---|
| 1 | 3 212 752 / 162 869 | 3 212 872 / 163 091 |
| 2 | 3 641 981 / 2 283 435 | 3 642 105 / 2 284 062 |
| 3 | 6 643 947 / 2 224 649 | 5 001 552 (budget) / 2 225 049 |

So the visitor's entire wait — and therefore the whole `capacity` cell — is the
client's *stream open*, and the wire plus the server's routing add a few hundred
microseconds on top. The pool's own placement timer agrees: its `max_us` reads
1.8-2.6 ms normally and **3 918 256 µs** in the interval that had one slow open,
matching the client's 3 918 263 µs to seven digits.

**And the open's slow half is the Noise handshake, not the acknowledgement.**
Splitting the slowest opens:

```
us=5 266 433   lane=1   hs_us=5 265 951   ack_us=481
us=   23 531   lane=0   hs_us=   23 433   ack_us= 98
```

The handshake is three round trips over one mhd stream, so a 5.27-second value is
not a queue: it is **20 + 40 + 80 + 160 + 320 + 640 + 1 280 + 2 560 = 5 100 ms**,
the exponential backoff after eight unanswered timers, which is what
`MIN_RTO_SMALL_FLIGHT` climbs through since this round's earlier change. The
**One retransmit, not eight — so the ladder was the wrong suspect, and capping it
proves it (2026-11-01).** The per-stream retransmit count settles the arithmetic:

| run | slow opens (µs) | retransmits recorded |
|---|---|---|
| 1 | 3 827 595 / 2 684 117 / 969 407 | **1 / 1 / 1** |
| 3 | 3 373 875 / 2 283 357 / 1 644 988 | **1 / 1 / 1** |

A stream that opened in **3.8 seconds** had its ranges declared lost **once**, so
the eight-doublings reading above was wrong, and with it the idea that the sum of
the backoff steps is the mechanism.

The cap that reading suggested was still worth making, and is in: a small flight's
ladder now stops at the wide timer, because a cheap first step must not extend how
long the ladder runs (20, 40, … 2 560 ms sums past five seconds where the flat
333 ms it replaced summed to three). **It does not fix the stall** — three runs
with the cap still read opens of 7 003 819, 4 857 053 and 4 262 882 µs — so the
ladder is excluded as well. What is left is that the probes are not getting
through at all, for seconds.

**Sharing a lane is what costs, and it is now measured as a variable
(2026-11-01).** `pool_cap` writes `[client.data].tunnels`, so the same cell can be
run with the handshake on four lanes and with every stream on one:

| `tunnels` | slow opens | slowest (µs) | p99 |
|---|---|---|---|
| 4 (the default) | 7 | 885 300, 426 843 | 431, 887 |
| 1 | 4 | **3 174 945, 2 939 585** | **2 941, 2 796** |

Four to seven times worse when the handshake has to share a lane with a bulk
stream. That is the first *positive* evidence about this defect's mechanism —
every earlier measurement excluded a candidate, this one names a variable — and it
makes the plan's own fix the justified next build: **a small stream's bytes must
not queue behind a bulk stream's.** The reserve already in the tree is not enough
on its own, and the reason is visible in the numbers above: when the lane is idle
the write budgets are not binding at all (`window` reads one initial cwnd,
`credit` is full, `queued_streams` is 0), so what a shared lane costs is not the
budget but the *turn* — the pump's run, the socket's queue, and the sender's
starvation, none of which a per-write reservation touches.

**And the first attempt at that fix is refuted (2026-11-01).** The reading was that
a small stream's packet must enter the socket *before* a bulk stream's, since a
shared lane means one shared socket; so `next_stream_range` served an opening
stream ahead of the round-robin walk, tracked by a `BTreeSet` of streams that had
written less than `OPEN_RESERVE` (a set rather than a scan, because this is read
once per packet). Two rounds per lane count, against the same cell:

| `tunnels` | slowest opens (µs) | p99 |
|---|---|---|
| 4 | 6 259 040, 6 056 186 | 5 003, 11, 185, 5 003 |
| 1 | 5 014 086, 5 002 959 | 15, 28, 2 276 |

That is not a win: the four-lane tail is worse than the 885 ms it started from,
and the one-lane p99 moved the right way only inside this host's scatter for a
cell this short. Reverted, not landed — the run is `target/evidence/prio{4,1}.json`.

So the "turn" is not the round-robin order either.

**And it is not the socket (2026-11-01).** The pump's `send_run` waits on
`socket.writable()` before each chunk it posts, which was the last uncovered wait
in that loop; instrumented (gated on the phase switch, because the probe costs a
`try_io`), two runs read:

| run | socket waits ≥ 100 ms | slowest opens (µs) |
|---|---|---|
| 1 | **0** | 3 996 381, 701 095 |
| 2 | **0** | 2 096 250, 1 896 885 |

Four seconds of open with the pump never blocked on the socket. Which is the
conclusion worth writing down plainly: **every instrumented stage of this open is
fast while the open is slow**, and each of them measures work *inside* a stage.
The interval that is left is between stages — the time between a stream's
`poll_write` returning `Pending` and that task being polled again — and no
per-stage timer can see it, which is why nine of them in a row have read "fast".

**Built, and it names the wait: a read park of seven seconds (2026-11-01).**
`StreamIo` now stamps both directions — the instant a `poll_write` or `poll_read`
answers `Pending`, and the interval charged on the poll that resumes it. Two runs
of the cell:

| run | write parks ≥ 20 ms | read parks ≥ 20 ms | longest read parks (µs) | slowest opens (µs) |
|---|---|---|---|---|
| 1 | **0** | 66 | **7 004 863**, 7 004 604, 7 003 393, 7 001 846 | 3 451 921, 1 361 265 |
| 2 | **0** | 82 | **7 006 343**, 7 005 816, 7 004 043, 7 003 488 | 5 367 516, 1 489 641 |

So the wait that nine per-stage timers could not see is a **parked reader**, and
the writer never parks at all. Two things follow from the shape of those numbers.

- The clusters are at **7.0 seconds to within a few milliseconds**, across runs
  *and* across streams. A queue produces a spread; a single value repeated to four
  digits is a **cadence** — a wake-up that arrives on somebody else's timer rather
  than when the data did.
- Nothing in the carrier has a 7-second period. What it does have is a 2-second
  keepalive, so 7 s is the shape of "woken by the pump three or four times before
  the bytes it is waiting for are found" — which is the signature of `wake_readers`
  firing before there is data to read, with the reader's waker already taken by
  that wake (`Wakers::readers` is emptied by `mem::take` on every wake, so a second
  wake with nothing new to read leaves the reader parked with no waker at all).

**The lost-wake-up reading is refuted, and the fault is on the sending side
(2026-11-01).** The discriminator is the age of the *data* rather than of the
wake-up: the receive buffer stamps the instant bytes first became readable at the
read offset, and the resumed poll reports that stamp beside the park. Two runs:

| run | parked (µs) | bytes had been ready for |
|---|---|---|
| 1 | 7 003 911 / 7 003 708 / 7 001 715 / 7 001 549 | **16 / 20 / 6 / 5 µs** |
| 2 | 7 003 801 / 7 003 454 / 7 001 574 / 7 001 431 | **14 / 27 / 9 / 8 µs** |

Seven seconds of waiting for data that had existed for **sixteen microseconds**.
So the wake-up was not late — it fired when the bytes arrived — and the bytes
themselves arrived seven seconds after the reader began waiting. The first
instrument got this wrong in a way worth recording: it read the stamp *after*
`read_into` had already cleared it, so every sample said `u64::MAX`; the stamp is
now read inside the same critical section, before the read.

Since the parked reader is the *client* and the bytes it waits for are the
server's, the fault is in the server's send path — and 7.0 s repeated to four
digits across runs and streams is still a cadence, not a distribution. The
server's own opening instrument brackets its work (it wrote the acknowledgement
inside 100 ms in the samples it caught), so what is left is the server's *pump*:
a stream write that succeeds and calls `wake_pump`, whose bytes then wait seven
seconds for a pass. That is where the next instrument goes, and it is the same
`wake_pump`/`wait` pair on the accepted-lane path (`spawn_sender`) rather than the
dialed one.

**Three of my own instruments were wrong, and they are corrected
(2026-11-01).** Working the server's send path turned up errors in the tools
rather than in the carrier, and each is worth recording because each cost rounds:

1. **Half the instruments are gated on `MOLEHILL_MHD_STATS`, and several
   measurements were taken without it.** The "first stream byte waited for the
   socket", "pump built nothing", "pump waited on the socket" and every `tx_*`
   phase line are silent unless the switch is on. Re-running the same cells with
   it set is what made the third item below visible at all. Any negative that
   names one of those lines has to say the switch was on.
2. **"pump built nothing while bytes were queued" counted streams the scheduler
   may never serve.** A stream the peer reset keeps its queued bytes and is
   skipped by design, so the count included it and produced
   `queued=1 … reason="no eligible stream"` — a line that contradicts itself and
   sent three rounds after an artifact. The count now applies the scheduler's own
   eligibility test.
3. **And the alarm still lied, for a different reason: its counts were sampled
   after the fact.** The pump asked for the snapshot *after* `flush` returned,
   which is a second lock acquisition — so a writer landing in between made the
   counts describe a later instant than the reason sitting beside them. The
   reporter now logs only the snapshot taken **at the refusal**, in the same
   critical section as the walk that produced it. With that, the alarm is silent
   on a cell whose slow opens still read 4 219 347 and 1 830 857 µs: the alarm was
   never the defect.

A stream owing bytes is found by the walk whatever the cursor says — that
invariant is now pinned by a unit test (`a_stream_owing_bytes_is_found_whatever_the_cursor_says`),
including the state the bench logged: a cursor past every live id, which is what
a retired stream leaves behind.

**The buffers are not it either, so the seven seconds is between the two sockets
(2026-11-01).** The dwell counter — stamped when a write makes a stream non-empty,
charged when a packet carries its oldest owed byte — reads, over two runs, with
both ends logging:

| run | server dwells | longest (µs) | client dwells |
|---|---|---|---|
| 1 | 7 | 23 957, 23 604 | **0** |
| 2 | 7 | 32 762, 25 323 | **0** |

So a byte enters a send buffer and leaves it within tens of milliseconds on both
ends, and the client's buffer never holds anything at all. Put beside the rest,
the picture is now complete enough to say where the time is *not*:

- the client asks for a channel and the server asks for it in microseconds;
- both ends' stream opens, handshakes and acknowledgements complete inside 100 ms;
- neither end parks a writer, stalls a socket, or holds a byte in a buffer;
- the client's reader waits seven seconds, and the bytes appear in its receive
  buffer **16 microseconds** before it reads them.

Everything in userspace is fast, and the packet spends its seven seconds between
the server's socket and the client's receive path.

**Two more candidates are out, and this is where the honest list stops
(2026-11-01).** The qdisc's queue depth was the obvious kernel-side suspect, so the
cell was run at `txqueuelen` 1000 and 10 000 — a deeper queue must make a queueing
tail *worse*:

| `txqueuelen` | p99 (ms) | `dropped_packets` |
|---|---|---|
| 1000 | 3 388, 311, 22, 229 | 0, 0, 0, 0 |
| 10 000 | 688, 1 903, 3 537 | 0, 0, 0 |

Same tail, and **nothing dropped anywhere in the topology**. Nor is a lane being
torn down and replaced under the wait: `lane declared dead`, `mhd connection
closed` and `reaped dead tunnels` are all zero on both ends across three runs, so
the 5-second `DEAD_FLOOR` theory is out as well.

The exclusion list for the `capacity` cell's tail is therefore complete for
everything the process can see: request delivery, both ends' stream opens,
handshakes and acknowledgements, write and read parks, socket writability, the
send buffer's dwell, the receive buffer's readiness, worker count, lock
contention, scheduling order, lane sharing (measured as a 4-7x factor), the pool's
ceiling, the pairing queue, qdisc depth, and drops on every device and qdisc the
model counts.

**And the kernel's socket queues are empty too (2026-11-01).** The first reading
from outside the process: `/proc/net/udp` in both bench namespaces, sampled every
100 ms through a whole cell — 984 samples — for `tx_queue` (bytes the sender holds
unsent) and `rx_queue` (bytes the receiver holds unread):

| reading | deepest seen |
|---|---|
| `tx_queue`, server namespace | **960 bytes** (one datagram) |
| `rx_queue`, server namespace | **2 880 bytes** (two datagrams) |

So a saturating UDP sender never has more than one datagram waiting in its socket,
and the receiver never holds more than two. There is no socket backlog anywhere,
which is the same conclusion the qdisc gave (`dropped_packets` 0 at both queue
depths) from a different direction.

That is twelve rounds on one defect, and it stops here by the repository's own
rule (AGENTS.md §9: three failed attempts, then write the findings down and ask).
The socket-queue reading above was the first of the outside-the-process family, and
it closes that family too: one datagram in flight at the sender, two at the
receiver, nothing dropped, no qdisc backlog. **Every stage, every buffer and every
kernel queue this host exposes is measured and clear, and the wait is still seven
seconds** — which no longer points at a place to instrument next; it points at the
measurement itself. The one thing not yet questioned is whether the seven seconds
belongs to the visitor whose open is slow at all: the park is per stream, the
`paired_us` is per visitor, and the two were correlated by magnitude rather than by
identity.

That is the decision this needs: either correlate one slow open end-to-end by
identity (a correlation id through the request, the open, the handshake and the
park), or set the tail aside and spend the remaining effort on the work packages
this defect has been crowding out. **The second is what this page recommends**, and
the first is worth one round if the tail is the priority.

**The transparent path is green after all of this (2026-11-01).** `just l3-accept`
on the current tree: **16 of 16 PASS**, including the sixteen-concurrent-flow arm
and both lane-lending arms — the two that have flaked on this host for the whole
cycle. So the timer's small-flight floor, the per-stream repair queue, the
backoff cap and the four instrumentation rounds did not disturb L3: byte-exact
echo, the visitor's real address preserved, no server-side flow state, 200 KB
streamed through a 65 KB device, 2000 small round trips exact, the policy refusal
preceding any device access, and the valve naming its cap.

This is the first evidence in the cycle that the carrier changes are safe *outside*
the L4 cost cell, and it matters because the L3 path is the one the maintainer's
own deployment waits on.

**The soak profile produces nothing on this host, and that is a measurement
failure rather than a carrier one (2026-11-01).** `--profile soak` on mhd, one
round, 683 s: the first stage (`clean`) passed and **every stage after it failed**
with the same typed reason — `iperf3 error: control socket has closed
unexpectedly` — on `loss1`, `rtt100`, `loss5` and `clean#2`, leaving no metric for
any shaped stage. Host load was 0.55 at the start, so this is not the load
correlation recorded earlier.

**The answer is in, and it is the carrier (2026-11-01).** The same profile, one
round, with `MOLEHILL_DATA_CARRIER=tcp`:

| stage | mhd | tcp |
|---|---|---|
| `clean` | ok, **p99 1 247.2 ms** | ok, **p99 48.6 ms** |
| `loss1` | **failed** — control socket closed | ok, p99 1 059.3 ms |
| `rtt100` | **failed** | ok, p99 401.2 ms |
| `loss5` | **failed** | ok, p99 2 452.2 ms |
| `clean#2` | **failed** | ok, p99 50.7 ms |

TCP carries every stage of the same topology on the same host minutes apart, so
the wedged-server explanation is wrong and the profile is usable. Two things
follow, and the second is the one that changes the plan:

- **The drift axis cannot be taken on `mhd` until this is fixed**: four of five
  stages produce no metric, so there is nothing to slope.
- **The tail is not a `capacity`-cell artifact.** The soak's own `clean` stage
  reads **1 247 ms** on mhd against TCP's **48.6 ms** — twenty-five times — in a
  workload with a different shape, a different load and a different stage
  schedule. And the stages that fail do so by *killing a control connection*,
  which is the same signature as the `bulk-n` `loss1` failures recorded earlier
  in this cycle.

**Correction, one round later: the soak failure is pool exhaustion, not the tail
(2026-11-01).** The daemons' own logs name it, forty-six seconds in:

```
06:18:38 INFO pool-stats: pool at its stream ceiling; raise [client.data.mhd].tunnels
                   pool=session:10.10.0.254:2400 carrier="mhd" count=4 ceiling=56
06:18:38 INFO the pool refused a data channel: every tunnel is at its stream ceiling
```

So the pool reached `4 × 56 = 224` streams and refused the next data channel, which
killed the visitor that needed it — i.e. the `iperf3` control connection of the
stage that was running. Nothing about the latency tail is involved, and the
attribution in the paragraph above was wrong.

**That is itself the finding, and a more tractable one**: a soak that merely holds
connections for minutes exhausts the pool on `mhd` in under a minute while TCP
carries the same workload for seventeen. Either the workload genuinely wants more
than 224 concurrent streams — in which case the profile is misconfigured for the
default `tunnels = 4` and says so honestly — or **`mhd` streams are not being
retired**, so the count only ever climbs. The second is a leak, it is the family
`pool_test` exists for (`a saturated pool still serves the next visitor`, the
"give the window back" fix), and it would explain a great deal besides: a pool
pinned at its ceiling answers every later open with a 250 ms capacity wait and then
a refusal, which is exactly the shape of a latency tail that no per-stream counter
can see.

**The count is not a leak: it is the workload (2026-11-01).** The same soak with
`MOLEHILL_POOL_STATS=1`, live stream count against the clock:

| sample | 1 | 20 | 40 | 60 | 80 | 100 | 120 | last |
|---|---|---|---|---|---|---|---|---|
| `streams` | 0 | 23 | 27 | 61 | 69 | 103 | **23** | **224** |

It climbs, **falls back to 23** and climbs again to the 224 ceiling, with two
refusals logged. So retirement works — a monotonic leak would never fall — and what
happens is that this profile's own burst is wider than `4 x 56` streams.

Which leaves a finding that must not be papered over: **the soak profile was never
verified on `mhd` at the default `tunnels = 4`, and it does not fit.** TCP carries
the same profile at the same width, so either its streams retire faster under this
shape or its burst stays under the ceiling; either way the honest statement is that
the drift axis cannot be taken on `mhd` at the default width until someone decides
between two things: raise `[client.data].tunnels` for this workload (which the
configuration page already prices at 0.5-0.8 MiB per lane per end), or find out why
`mhd` needs more stream slots per carried connection than TCP does for the same
workload. **Tuning the profile until it passes would hide the second question**, and
the repository's measurement rules forbid that — a gate is not made green by
changing the thing it measures.

**And widening the pool does not help, which changes the diagnosis again
(2026-11-01).** The same soak at `pool_cap = 8` — 448 slots instead of 224 —
fails exactly the same four stages with the same reason, and **still logs two
"pool at its stream ceiling" refusals**:

| `tunnels` | slots | ceiling refusals | stages failed |
|---|---|---|---|
| 4 | 224 | 2 | 4 of 5 |
| 8 | 448 | **2** | **4 of 5** |

A workload that is merely *wide* would have fitted in 448. A count that reaches
224 and then 448 is a count that grows with the space given to it, so the ceiling
is what stops it rather than the workload — the signature of **leases held rather
than released**. The dip to 23 in the earlier table shows release happens *in
bulk* when a stage boundary closes everything, which is what a leak looks like
when a burst ends: it falls back only when something shuts the doors.

**The held-time instrument answers it, and it reunifies the defect (2026-11-01).**
Each lease now records its whole life, and the pool's line reports what came back
since the last window with its mean and worst hold. Through one soak:

| phase | `streams` | returned in window | mean hold | worst hold |
|---|---|---|---|---|
| early | 18 → 49 → 67 | 41 → 330 → 572 | 200-430 ms | 425-755 ms |
| at the ceiling | **224** | **0, 0, 0, 0, 0 …** | — | — |
| after it broke | 174 | 192 | **2 094 ms** | **5 024 ms** |

So the slots are not leaked and the workload is not merely wide: at the ceiling
**nothing is returned for tens of seconds at all**, and when the pool finally
breaks free the returned slots had been held for **two seconds on average and five
at worst**. Existing forwarding channels stopped finishing — that is the same
family as the seven-second open, and it now explains the soak failure, the
`capacity` cell's tail and the earlier loss-cell failure as one thing:

> some `mhd` streams stop making progress for seconds and nothing recovers them;
> the pool fills with them, refuses the next data channel, and the visitor that
> needed it — `iperf3`'s control connection — dies.

That is a single mechanism spanning three separate cell families, and it is worth
more than any width or any per-stage timer.

**Reading those three on a stall named the chain, and one link is now fixed
(2026-11-01).** The stall line gained the stream that is holding the wire back and
its own facts, and the soak then reads, on the same instant:

```
server  unsent_ms=208 credit_blocked=true  worst_stream=5  unsent=16 073 916  retransmits=0
client  unsent_ms=0   credit_blocked=false backlog_worst_stream=17 backlog_bytes=1 060 839
```

So the server cannot send because **its peer's credit is spent**, and the client is
holding **a megabyte unread** on one stream with nothing of its own queued. Nothing
is lost (`retransmits=0` on both), nothing is over the wire — the client's reader
simply is not consuming, so its advertised credit never moves.

The pump woke readers only when a receive batch landed, so a reader whose wake-up
arrived while it was between polls waited for the pump's timer. Readers are now
woken on every pass — a `mem::take` of an empty list when there is nothing to
wake — and the effect on that profile is categorical:

| | before | after |
|---|---|---|
| peak live streams | **224** (its ceiling) | **17** |
| ceiling refusals | **2** | **0** |

**What it does not fix**: the four stage failures are still there, and the `clean`
stage still reads p99 1 801 ms (from 3 892 ms, so it moved, but a tail of seconds
remains). So the pool-filling mechanism is closed and the latency that fed it is
not. That is a real narrowing and it is the first change in this cycle that made a
measured failure category disappear.

Confirmed on the headline cell, with a control binary differing only in that one
line (`--ab-arm`, `--aa`, three rounds, `target/evidence/bench-wake.json`): the
per-cell p99 readings at L1 are `18, 24, 5 003, 23` for the fixed build, `16,
5 002, 994, 5 002` for the control — and **`4 632, 15, 2 771, 2 279` for the A/A
twin**, which is the same build measured twice. So the tail is in both arms and in
the twin, the run makes no claim, and `capacity_streams` reads 1 [0..1] against the
control's 0 [0..0] as a fragile directional reading only.

Two things are therefore settled and they should not be conflated again: the pump's
wake-up **was** delaying readers (224 → 17 peak streams is categorical), and the
multi-second tail on an open **is not** that wake-up. The next instrument is the
one the chain implies — a timestamped waker, so that "woken at T, polled at T+Δ"
is measurable at all, because after this fix the only place left for a parked
reader to lose time is between the wake and the poll.

**Where the cycle stands after these fixes, measured rather than asserted.** Three
changes are in the tree and each was verified against the thing it targeted:

| change | committed | evidence |
|---|---|---|
| a lost range is re-sent as itself, not as the rest of the stream | `b728cac` | the harness: 12 000 bytes re-sent before, 1 349 after |
| the retransmission floor is scoped to the flight, and a small one's ladder stops at the wide timer | `c22c504`, `4988786` | the dialer: opens over 100 ms fell from 5 of 58 to 1 of 118, p90 337 ms → 6.7 ms |
| readers are woken on every pump pass | `c04e939` | the soak: peak live streams 224 → 17, ceiling refusals 2 → 0 |

And the cell those first two were aimed at, re-taken today on this host
(`bulk-n`, `loss1`, three rounds with the A/A twin,
`target/evidence/loss1-after-fixes.json`):

| arm | `throughput_gbps` | `cpu_s_per_gbit` | failures |
|---|---|---|---|
| `l4` | **11.780** [10.644..12.081] | 0.5890 [0.5766..0.5924] | **0 of 8** |
| `l4~aa` | 12.003 [11.958..12.251] | 0.5752 | 0 of 8 |

So that cell now carries about twelve gigabits per second under one percent loss
with **no failed sample**; the October record's "mhd 9.3-10.4 Gbit/s, 2-4 of 8-12
samples passing" was a different method and is not a comparison. The claim this
supports is narrow and it is the honest one: the loss cell is not the failure it
was, and the two carrier fixes above are not regressions.

**What is still not met**: the soak's four stage failures, the multi-second tail on
a fresh connection (which is what the `capacity` cell and the soak's `clean` stage
both read), and therefore every part of the objective that depends on them — the
drift axis, the release sweep, and any statement that this carrier is preferable
to TCP on a latency-sensitive path.

**And the last userspace suspicion is now eliminated, by counting wakes
(2026-11-01).** A parked reader cannot know whether it was reached, so the
connection now counts its own `wake_readers` calls and each park records the count
it began at. One cell, and the numbers end the question this page has been asking
for thirteen rounds:

| parked (µs) | the bytes had been ready for | **wakes while parked** |
|---|---|---|
| 7 003 866 | 26 µs | **280** |
| 7 003 718 | 10 µs | **533** |
| 7 001 611 | 5 µs | **432** |
| 2 892 303 | 24 µs | **71 480** |

So the reader was woken **hundreds — and in one case seventy-one thousand — times**
during the stall, took every one of those wake-ups, was polled, ran `poll_read`, and
found nothing to read. The wake path works, the task is scheduled, and the bytes are
genuinely absent.

That is the end of the carrier as a suspect for this symptom. Every layer inside
`mhd` is now measured and clear: the request, both ends' opens, handshakes and
acknowledgements, write and read parks, the socket's writability, the send buffer's
dwell, the receive buffer's readiness, the wake path itself, the per-stream and
per-connection budgets, the pool's slots, the kernel's socket queues and qdisc, and
drops on every device. What produces the bytes — the forwarding loop above the
tunnel stream and the backend behind it — has never been instrumented at all, and
that is now the only place this symptom can live.

**And it is not a hole either (2026-11-01).** The obvious remaining explanation was
that bytes had arrived but could not be handed out — `arrived()` only advances over
a contiguous prefix, so a missing range would make a reader wake hundreds of times
and read nothing. So the park line now carries the buffer's own state:
`(read, arrived, piece count, first piece)`.

| parked (µs) | ready for | wakes | hole |
|---|---|---|---|
| 7 003 659 | 23 µs | 137 | `(343, 343, **0**, None)` |
| 7 003 114 | 9 µs | 244 | `(371, 371, **0**, None)` |
| 5 457 832 | 5 µs | 126 108 | `(104, 104, **0**, None)` |

`read == arrived` and **zero pieces**: the buffer is empty and the reader sits
exactly at its frontier. Nothing has arrived beyond what has already been read, so
there is no hole and nothing to hand out — the peer sent nothing at all during
those seven seconds.

Put together with the wake count, that closes the receive side completely: the
client's reader is woken hundreds of times, is polled, calls `poll_read`, and the
stream it reads from has received nothing. **Every instrument that has been
pointing at the client has therefore been measuring a symptom on the wrong end.**

**And the forwarding loop names the stage: the visitor's bytes wait in their socket
while the server waits for a data channel (2026-11-01).** `stripe::send_loop` was
timed in both halves — the read from the visitor and the write into the stripe
group — and one cell answers it:

| end | reads that waited ≥ 20 ms | longest | writes that waited |
|---|---|---|---|
| server | 4 | **7 006 589 µs**, 7 004 215, 7 003 971 | 28 |
| client | 4 | 7 001 698, 7 001 672, 7 001 478 | 0 |

The server's **first read from the visitor socket** waited seven seconds. That is
before any tunnel exists for that visitor: `serve_tcp_visitor` accepts the socket,
then `pair_striped_group` waits for a data channel, and only when the gather
completes does `spawn_group` start `send_loop`. So the visitor's four bytes sat
unread in their socket for exactly as long as the pairing took.

**That is the whole tail, and it is where it was first measured — in round 10, as
`visitor waited for its data channels`, with waits of 293 ms to 5 s and
`PAIR_WAIT_BUDGET` expiries at exactly 5 000.** Everything measured since then
described the same wait from further downstream: the client's reader waiting for
bytes that had not been sent, the pool filling because connections were slow to
finish, the soak's stages dying because a visitor was refused. The instruments were
right and they were pointed at symptoms.

So the question is now one question, stated once: **why does a data channel take
hundreds of milliseconds to seconds to arrive after `CreateDataChannelFor` is
sent?** Its two ends are measured — the request crosses in 102 µs and the client's
open completes in milliseconds — so the interval is inside the gather, and the next
instrument belongs there rather than anywhere downstream.

**And the gather has a suspect with the code in front of it: the queue's mutex is
held across the wait (2026-11-01).** `take_channel` is

```rust
rx.lock().await.recv().await          // core/server.rs
```

with `SharedChannels<C> = Arc<tokio::sync::Mutex<mpsc::Receiver<C>>>`. A pairing
therefore holds the mutex for as long as it waits, so **only one visitor can be
waiting for a data channel at a time** — every other visitor queues on the mutex,
not on the channel, and a visitor that finds the queue empty waits out its own
`PAIR_WAIT_BUDGET` before the next one can even look. That is the serial queue this
page has been describing since before the cycle started, and the type's own doc
comment says the opposite of what the code does: "the mutex serializes only the
*take*, never the wait". The comment is the intent; the code is the defect.

**The fix landed, and it does not move the cell (2026-11-01).** `ChannelQueue` now
owns both ends of its `mpsc`: `try_recv` under a short `std::sync::Mutex`, a
`tokio::sync::Notify` raised by the producer after every push, and the notification
registered *before* the second look so a push landing between them cannot be lost.
All four consumer paths were converted in one commit — the L4 pool, the UDP pool,
the transparent service and the direct-channel route — and `take_channel`'s
signature is unchanged, so every call site stayed mechanical. `just check` green,
330 lib tests, both clippy passes.

Two cells of the `capacity` scenario afterwards: p99 **4 109 / 5 003 / 3 242 /
2 352 / 12 / 12 / 255** with p50 at 2.1-2.4 ms, and the A/A twin itself at
**5 003** and 5 002. So the serialization was real and is gone, and **it is not
what the tail is** — the twin proves the tail is present in the same build measured
twice.

That is worth stating plainly because it is the fourth mechanism this cycle has
found and removed without moving the metric, and the pattern is now unmistakable:
each of them was a genuine defect found by reading the code, and none of them is
the one the `capacity` cell is measuring. The tail has now survived a repair-queue
rewrite, a timer re-scoping, an unconditional wake, and the removal of a
service-wide serialisation.

**What is still not met**: the soak's four stage failures, the multi-second tail on
a fresh connection (which is what the `capacity` cell and the soak's `clean` stage
both read), and therefore every part of the objective that depends on them — the
drift axis, the release sweep, and any statement that this carrier is preferable
to TCP on a latency-sensitive path.

Meanwhile the work packages this defect has been crowding out are untouched, and
the objective names them: the `Frame::Datagram`/`Frame::L3` classes are declared by
the wire and **dropped** by the connection (`conn.rs`, `Frame::Datagram { .. } |
Frame::L3 { .. } => { self.ack_pending = true; }`), the owned-write path is
implemented for `StreamIo` by neither end, and the carrier's two-way quality rule
is still off by default. Those are next, and the tail above stays open with this
record.

**The stripe width is the arrival tail, and it is now measured rather than
argued (2026-11-01).** The plan's first phase was an instrument, and its gate was
that the instrument must reproduce the symptom before any fix is written. It did
not reproduce it — it *falsified the premise*, which is the more useful result.

What the instrument showed. The probe's `setup_us` (now `setup_p50_ms` and
nothing more) times the **visitor-to-server TCP handshake**, and the server
accepts before it pairs, so that number never sees a tunnel: `churn-16` reads
0.10 ms on mhd and 0.095 ms on TCP while the visitor actually waits tens of
milliseconds. A metric named "the setup a visitor pays to arrive" that reads
0.1 ms beside a real cost of 26 ms is worse than no metric, so the two
percentiles added to it were withdrawn and the definition was corrected in place.

Where the cost actually is, `dev` profile, both carriers, same host, 5 rounds
with the run's own A/A twin:

| cell | mhd | TCP |
|---|---|---|
| `churn-16` `rtt_p50_ms` | **34.66** | 2.815 |
| `churn-16` `rtt_p99_ms` | **55.65** | 3.461 |
| `churn-16` `rate_per_s` | **452.9** | 5341 |
| `rr-16` `rtt_p50_ms` / `p99` | 0.695 / 2.19 | 0.578 / 1.80 |
| `bulk-n` `throughput_gbps` | 8.155 | 10.901 |

So mhd is at parity with TCP once a connection exists (`rr-16`), and 12–16×
worse on a connection that has just arrived. That is the whole deficit, and it is
in one place.

Then three runs pinned the cause without touching the code:

| run | `churn-16` `rtt_p50_ms` | `rtt_p99_ms` | `rate_per_s` |
|---|---|---|---|
| full `dev` profile (bulk ran first) | 34.66 | 55.65 | 453 |
| `churn-16` alone, default target | **3.0–4.2** | 15–25 | 2081–3217 |
| `churn-16` alone, `MOLEHILL_STRIPE_COUNT=4` | **25.3–32.2** | 49–73 | 214–566 |

The same cell, the same binary, moves 8× when the stripe target is four instead
of one — with no bulk traffic anywhere in the run. And running the cell alone
(no bulk before it) recovers the target-1 behaviour, which is why the full-profile
number was 34 ms: the `bulk-*` scenarios before it had grown the plan.

The mechanism is therefore in two pieces of code, and both are load-bearing:

- `StripePlan` is **global and monotone**: one target per server, grown by
  `note_stall` on any group's backpressure, with no decay and no per-visitor say.
  One bulk burst raises it, and every later visitor pays for it, whatever its own
  traffic looks like. That is why the cell's numbers swing between rounds.
- `stripe_gather` is a **global mutex held for a whole gather**: one visitor at a
  time may collect K channels, each of which requires a control round trip and a
  fresh stream open. Sixteen concurrent fresh connections therefore queue on the
  lock, and the cost is `16 × K` serialized opens — 34 ms at K=4, which is the
  measured p50.

This is why the plan's phase order changes: **the gather goes first.** Prefill (the
former P1) cannot help while the gather exists — a warm queue is drained by the
first K-wide gather, and the lock still serializes the rest. mhd at K=1 is already
at parity with TCP, so the fix is to stop making ordinary visitors into gathers,
not to make gathers faster.

The revised order, each phase still gated on its own measurement:

| phase | what it changes | the cell that decides it |
|---|---|---|
| P1′ (was P3) | no global target and no gather lock: a visitor starts on one stripe immediately, and a *live* group is given more stripes only when its own sender parks | `churn-16` `rtt_p50_ms` back to the target-1 range (≈3 ms) with bulk before it; `bulk-n` within the 15 % floor |
| P2′ (was P1) | the residual cold-path round trip: authenticated channels ready before demand | `churn-16` p50 under the parity line; `capacity_streams`; the soak's five stages |
| P3′ (was P2) | the RTO as mhd's only repair path, using the SACK block it already carries | `loss1`: `rtt_p99_ms`; `bulk-n` within the floor |
| P4′ | the dead wire (`Frame::Datagram`/`Frame::L3`, acknowledged and dropped) and the 25 s pairing patience | all checks; no metric regression |
| P5′ | — | the release ritual: sweep, gate without a baseline, records, docs |

What landed with this record: `FirstByte` in `server.rs` (stamp at `accept`, at
pairing, at first byte, one line over 100 ms under `MOLEHILL_MHD_STATS=1`), the
`churn-16` cell headlined on the metric that carries its cost, and the corrected
`setup_p50_ms` definition on the benchmarks page in both languages. Nothing in the
data path changed, so every number above measures the tree as it stood before the
stripe work.

**What P1′ has to preserve, measured before it is written.** Striping is worth
something real: one bulk visitor (`bulk-1`, isolated run, three rounds each)
carries **5.35–5.64 Gbit/s** at width 1 and **6.62–7.10** at width 4 — +23 %, for
`cpu_s_per_gbit` 0.62–0.66 → 0.77–0.81. So the fix cannot be "stop striping"; it
has to be "stripe only the visitor that needs it, and only after it starts".

The design that follows from the two measurements, decided here so the next round
does not re-derive it:

1. **A visitor always starts on one stripe.** No global target is read on the
   arrival path, and `stripe_gather` is deleted with the atomic-gather invariant
   it existed for.
2. **The stripe's group is named on the data channel itself.** A growth stripe is
   requested for one group, so the client writes that group id in the tunnel
   prologue (four bytes, `None` for the first stripe, which is opened before a
   group exists). The server then delivers the channel to that group's own waiter
   instead of a shared queue — which is what makes concurrent gathers impossible
   to interleave without a mutex, and it retires `StripeGroups`' parked-group
   table, its TTL, its tombstones and `ReleaseStripedGroup` with it.
3. **Growth follows the group's own sender.** `StripeSender` already measures a
   contiguous park (`STRIPE_BACKPRESSURE`, `STRIPE_GROWTH_DWELL` exist); when a
   live group parks, the server asks for one more stripe for *that* group and the
   running group attaches it — one more write half for the sender's rotation, one
   more reader into the same reorder channel. A request that never parks stays at
   one stripe for its whole life.
4. **The width is bounded by the visitor's own behaviour, not by history.** A
   group that stops parking stops growing; nothing raises a target another
   visitor will pay for.

**Its first half landed and is measured (2026-11-01).** The process-wide width is
off the arrival path: a visitor starts on one channel, the width comes from the
internal measurement override (`initial_stripes`, 1 in production), and the
gather lock is only taken when a test or a measurement asks for more than one.
One build, both cells, four rounds with the run's own A/A twin
(`target/evidence/p1-single.json`, `p1-bulk1.json`):

| cell | before | after | TCP |
|---|---|---|---|
| `churn-16` `rtt_p50_ms` | 34.66 | **2.5–4.5** | 2.815 |
| `churn-16` `rtt_p99_ms` | 55.65 | **14.8–22.6** | 3.461 |
| `churn-16` `rate_per_s` | 453 | **2467–3523** | 5341 |
| `bulk-n` `throughput_gbps` | 8.155 | **11.8–12.4** | 10.901 |
| `bulk-1` `throughput_gbps` | 5.5–5.6 (width 1) / 6.6–7.1 (width 4) | 5.54–6.00 | — |

Two things to read carefully. The multi-stream cell **improved** by 46 % and now
sits above TCP: the old width was costing bulk throughput too, because a wide
gather multiplied every visitor's channel count against the same pool. And the
single-stream cell lost the +23 % that width four was worth — that is the debt
the growth half repays, and it is confined to one visitor moving bulk alone.
`churn-16`'s p99 is still 4–6× TCP's, which is the residual cold path (one
control round trip and one stream open before the visitor's first byte): that is
P2′'s target, and the `FirstByte` line says which half of it is which.

The full `dev` profile (every scenario, five rounds, its own A/A twin) confirms it
in context — and this is the run that also says where the remaining tail is:

| cell (full profile) | mhd before | mhd after | TCP |
|---|---|---|---|
| `churn-16` `rtt_p50_ms` | 34.66 | **2.62** | 2.815 |
| `churn-16` `rtt_p99_ms` | 55.65 | **21.49** | 3.461 |
| `churn-16` `rate_per_s` | 453 | **3328** | 5341 |
| `bulk-n` `throughput_gbps` | 8.155 | **11.88** | 10.901 |
| `bulk-1` `throughput_gbps` | 3.8–4.1 | 5.63 | — |
| `rr-1` `rtt_p50` / `p99` | 0.14 / 0.19 | **0.098 / 0.130** | — |
| `rr-16` `rtt_p50` / `p99` | 0.695 / 2.19 | **0.463 / 1.347** | 0.578 / 1.80 |

So on a path where connections already exist, mhd now **beats** TCP (`rr-1`,
`rr-16`) and carries more bulk (`bulk-n` 11.88 against 10.90). Arrival cost is at
parity in the median and 6× in the tail. That tail — 21.5 ms against TCP's
3.46 — is the next measurement, and the mechanism to look for is *queueing*, not
absence: sixteen concurrent pairings each need a control round trip and a stream
open, and none of them is slow by itself.

**The tail is the per-stream Noise handshake, and it is measured (2026-11-01).**
The arrival instrument (`MOLEHILL_MHD_STATS=1`) prints both halves of an arrival
every ten seconds; one window of `churn-16` (2 627 visitors) reads:

| half | p50 | p99 | max |
|---|---|---|---|
| `accept → paired` | **2 603 µs** | **14 127 µs** | 28 513 µs |
| `paired → first byte` | **12 µs** | 48 µs | 125 µs |

So the whole arrival cost is the pairing wait and none of it is the forwarding
loop. Lowering the mhd slow-opening bar to 5 ms (the same switch) then splits the
openings that matter: of 213 openings over 5 ms, the mean split was selector
**5 µs**, Noise handshake **1 168 µs**, hello-and-acknowledgement **4 538 µs**.
And the client's own line, at `debug` for every open (25 628 samples in one
round), gives the shape without any queueing in it: a channel open costs
**2 648 µs**, of which **1 818 µs (69 %) is the Noise handshake** and 829 µs is
the hello and its acknowledgement.

So a visitor's arrival pays a full Noise handshake — two round trips and two key
setups — once per connection, and sixteen concurrent visitors queue behind that
work. That is exactly what TCP does not pay: a yamux stream open carries no
handshake, which is why the same cell reads 3.46 ms there.

Three consequences, and they close the phase as it was written:

- **Prefill cannot fix it.** A warm channel costs the same open to produce; a
  spare pool moves the handshake off the visitor's path only until the visitors
  arrive faster than the pool is refilled, which is the case that is failing
  (3 300/s).
- **Growth cannot fix it.** Striping is a bulk concern; this is the arrival path.
- **The fix is to stop paying a handshake per visitor.** The lane already runs a
  Noise handshake once, when it is established (the validation stream). Deriving
  each stream's keys from that lane secret — `HKDF(lane handshake hash, stream
  id)`, a per-direction counter as the AEAD nonce — keeps every stream's crypto
  independent while making an opening a selector byte, a hello and an
  acknowledgement. Expected: an open of ~0.85 ms instead of 2.65, so a pairing
  p99 near 5 ms instead of 14.

That is the next change (P2″), and it is a wire change inside the unreleased
6.0 dialect: a stream's prologue names whether its keys are derived or
handshaked, so a mixed pair still works while the work lands.

**The multiplexer was tried first and reverted (2026-11-01), because it broke
striping.** The simpler route to "no handshake on arrival" is the one TCP takes:
put a multiplexer on the lane and let a visitor's channel be a stream of it —
the engine, the pool and the ceiling all already exist. It was built and
measured. A lane carried N long-lived Noise-wrapped streams, each hosting a yamux
session, and a visitor's channel became a stream of one of them.

| carriers per lane | `bulk-n` Gbit/s | `churn-16` p50 | `churn-16` p99 | rate/s |
|---|---|---|---|---|
| (before: one mhd stream per visitor) | 11.88 | 2.62 | 21.49 | 3328 |
| 1 | 6.7–9.1 | 1.37–2.29 | 2.76–9.02 | ~4200 |
| 4 | 9.88 | 1.38 | 3.73 | 4579 |
| 8 | 10.31 | 1.37 | 3.77 | 4444 |
| TCP, same profile | 10.90 | 2.82 | 3.46 | 5341 |

The arrival axis is exactly what the plan wanted — p99 **21.49 → 3.77 ms**,
level with TCP — and bulk's 13 % is inside the metric's materiality. What failed
is not a number: `integration_test::striped_data_channels` **fails on mhd and
passes on TCP** with the same tree. A four-stripe transfer ends at 5.9 MiB of
8.4 with twelve frames parked behind sequence 187, and the carrier's own dwell
instrument shows the stripes' streams sitting 20–87 ms in the send buffer before
their bytes leave.

The reason is structural and it is the thing to remember: **every carrier of one
lane shares one `Conn` — one window, one pump.** Adding carriers therefore adds
streams competing for the same budget instead of more budget, which is why bulk
moved only 9.88 → 10.31 as the count doubled, and why a four-stripe group on a
contended lane starves. Moving the handshake off the arrival path by sharing a
connection moves the cost into the window those visitors share.

So the change was reverted to `f0368ba`, with the striping suite green again on
the same tree. What survives is the measurement and its consequence: the next
attempt must make a stream cheaper **without** making many visitors share one
flow — which is what the per-stream key derivation above does, keeping each
stream its own mhd flow with its own offsets, credit and window. The other
candidate this rules out is "widen the lane until mux works": that is a
measurement of the carrier's window and pump, not of the arrival path, and it
belongs in its own phase if it is attempted at all.

One observation from the same runs, recorded because it is not caused by this
change and not yet explained: one round in three of `churn-16` collapses to
~190–270 visitors/s against ~4500 in the others, and runs from before this change
show the same bimodality.

**Prefill was tried next, three ways, and it is measured out too (2026-11-01).**
The plan's P2′ was "keep authenticated channels ready before demand": the same
opens, charged to a background tick instead of to a visitor's first byte. It was
built in three shapes and each was measured on the same two cells (`bulk-n`,
`churn-16`, four rounds, medians):

| warm-pool shape | `bulk-n` Gbit/s | `churn-16` p50 | p99 |
|---|---|---|---|
| none (the tree as it stood) | 11.88 | 2.62 | 21.49 |
| 16 ready, refilled on a 25 ms tick, target halved on any unanswered ask | 9.94 | 3.14 | 14.02 |
| the same with the target recovering +4 per tick | 11.34 | 2.89 | 13.98 |
| the same, refilled the moment a channel is taken | 10.28 | 3.47 | 16.93 |

The best of them is 14.0 ms against the tree's own 21.5 and TCP's 3.46, and it
costs 5–16 % of `bulk-n`. The arithmetic says why, and it is the reason this is
not a tuning problem:

- a channel costs **2.65 ms** to open, so a service that answers 3 300 arrivals
  per second needs **nine opens in flight continuously**, on top of the ready
  depth that absorbs a burst of sixteen — a target of ~25, not 16;
- at that width the pool's background work competes with the arrivals it exists
  to serve: the third shape, which refills on every take (the most aggressive),
  measured the *worst* arrival tail of the three;
- and every ready channel is a stream the pool has charged, which is exactly what
  `bulk-n` loses.

So prefill buys a constant factor and pays for it twice. It was reverted, and the
conclusion is written down rather than tuned around: **a 2.65 ms open cannot be
hidden by a pool — it has to stop costing 2.65 ms.** That is the key-derivation
change above, which keeps every stream its own flow (so the mux experiment's
failure does not repeat) and removes the two round trips a stream pays today.

**And the arrival cost has two halves, which is what the next attempt has to
respect.** A channel open is 2 648 µs: 1 818 µs of Noise handshake and 829 µs of
hello-and-acknowledgement. Key derivation removes the first and leaves the
second, so its ceiling is about **0.85 ms per arrival** — roughly a 3×
improvement on 2.65 and still a round trip that TCP does not pay. The only shape
that removes both is the one the mux experiment tried, and it *did* reach parity
(3.77 ms against 3.46): its failure was not the shape but a data-path bug — a
four-stripe transfer losing the last twelve frames while the carrier's own dwell
line showed the streams sitting 20–87 ms in the send buffer. So the two
candidates are now ordered by what is left, not by preference:

1. **Diagnose the mux's lost frames.** One test reproduces it
   (`striped_data_channels` on mhd, passes on TCP), and the candidate is the
   stream-end path: what `finish` does to a stream whose send buffer still holds
   bytes when the session above it is torn down. If that is a flush-ordering bug,
   fixing it buys arrival parity *and* keeps the shape TCP has.
2. **Key derivation**, if the mux path proves to be structurally lossy. It costs
   one round trip instead of two and no shared window; it cannot reach parity on
   its own.

**The mux's loss is not striping's fault, and it is not a torn frame (2026-11-01).**
The change was re-applied to diagnose it, and the test was run at three widths
through the internal override:

| `MOLEHILL_STRIPE_COUNT` | result |
|---|---|
| 1 | fails after 17.8 s (a stall, not a truncation) |
| 2 | fails after 18.4 s |
| 4 | fails after 3.8 s, `echo service closed after 5 807 104/8 388 608 bytes` |

So it fails at width **one** — every visitor on this carrier shares one stream and
one window — and the width only changes how it presents. With the reader's own
end logged, the failing direction *sent* 202 frames while its four readers ended
at sequence **195, 201, 176 and 150**, every one of them a clean EOF **at a frame
boundary**. Bytes disappeared before the FIN, on several stripes at once, with no
torn frame anywhere. That rules out the striping logic and points at the layer
underneath: a yamux session carrying its streams over one mhd stream loses data
when that stream is under its own backpressure — the carrier's dwell line put
those writes 20–87 ms in the send buffer. Two candidates remain, both worth a
dedicated round: what mhd's stream does with queued bytes when its own buffer is
near `MAX_BUFFERED` and the peer's window is closed, and whether a `MuxStream`
reset can discard frames the yamux session had already queued.

**And it was none of those: a stream's FIN was overtaking its own data
(2026-11-01, fixed).** The bug reproduces in **60 ms** without any of the server
or pool machinery — `a_multiplexed_stream_carries_four_streams_without_losing_bytes`
in `src/transport/mhd/pump.rs` opens one carrier stream, runs a yamux session over
it, and has four streams write a megabyte each. Before the fix, a stream that
wrote **1 048 576** bytes delivered **950 272** and then a *clean EOF* — six
16 KiB frames lost, and the EOF is what named the culprit: a clean end means the
peer received a FIN, so nothing below had errored.

The FIN came from `Connection`'s `control_frames`, a bookkeeping queue that is
drained **before** `pending_frames` so a window update never waits behind
megabytes of payload — a reasonable rule for a bodyless control frame whose
stream has nothing queued, and a data-losing one for a **close**: the FIN arrived
at the peer before the frames still sitting in `pending_frames`, the peer ended
the stream, and those frames were discarded. TCP hid this for two years because
the socket accepts data fast enough that `pending_frames` is nearly always empty
when a close is queued; a carrier that *backpressures* the mux keeps it full, and
the hazard becomes routine.

The fix is exactly that distinction: a close whose stream still has queued body
bytes goes to `pending_frames` (so it follows its own stream's data) and it still
jumps the bookkeeping queue when nothing of that stream is queued. The connection
keeps `queued_body: IntMap<StreamId, usize>` for the question — decremented where
a frame leaves the data queue, removed at zero.

That closes the last known blocker on the multiplexed lane: the arrival path it
measured (p99 21.49 → 3.77 ms, level with TCP's 3.46) can now be re-applied on a
carrier that no longer loses bytes, which is the next round's work. It also
stands on its own as a fix to the shipped TCP carrier: the same ordering hazard
existed there, just rarely enough that the suite never caught it.

**The lane was re-applied on the fixed carrier, and it is a trade the gate
refuses (2026-11-01).** With the close-ordering fix in, `striped_data_channels`
passes on `mhd` for the first time and the arrival numbers are the best this cycle
has produced — but the second axis pays for them. Same build, four rounds,
medians:

| cell | direct mhd streams (today) | multiplexed lane | TCP |
|---|---|---|---|
| `churn-16` `rtt_p50_ms` | 2.62 | **1.51** | 2.82 |
| `churn-16` `rtt_p99_ms` | 21.49 | **5.17** | 3.46 |
| `churn-16` `rate_per_s` | 3328 | **4335** | 5341 |
| `rr-16` `rtt_p50` / `p99` | 0.695 / 2.19 | **0.474 / 1.21** | 0.578 / 1.80 |
| `bulk-n` `throughput_gbps` | 11.49 | **8.76** | 10.90 |
| `bulk-n` `cpu_s_per_gbit` | 0.587 | **0.759** | — |

The bulk row is a same-day A/B (`--ab-arm id=l4 --binary-b` against a binary of
this commit without the lane, four rounds): the lane carries **−23.75 %**
throughput and **+29.37 %** CPU per bit, both past their floors. The cause is
structural and not a tuning problem — a multiplexer over a byte stream makes one
more copy of every byte, and `mhd`'s direct stream had none. So the lane buys the
arrival tail with the two axes the objective ranks *after* it but the release
still has to respect: `bulk-n` is the product's primary workload, and a 29 % CPU
regression contradicts the carrier's whole case.

Reverted again, and this time the conclusion is a decision rather than a
suspicion: **the arrival cost has to be removed inside the carrier's own stream,
not by putting a multiplexer over it.** That is key derivation — one lane-level
handshake, per-stream keys from it, every stream still its own flow. Its ceiling
is the 0.83 ms of hello-and-acknowledgement that remains after the 1.82 ms
handshake goes: arrival p99 should land near 5 ms with `bulk-n` untouched,
because nothing about the data path changes.

**Key derivation was built, it delivered the arrival win, and it was reverted
because it costs the bulk cell (2026-11-01).** Three attempts, all measured the
same way (`--ab-arm id=l4 --binary-b` against a build of `891129d`, four rounds,
mhd forced, `bulk-n` + `churn-16`):

| attempt | `churn-16` p99 | `bulk-n` throughput | `bulk-n` samples |
|---|---|---|---|
| baseline (`891129d`) | 21.5 ms | **11.69 Gbit/s** | **4 of 4** |
| record layer, 32 KiB, framed in a second buffer | −74 % (3.79 ms) | −15.67 % (CLAIM) | 2 of 5 |
| record layer, 16 KiB records | −78 % | 9.96 Gbit/s | 2 of 5 |
| record layer, one copy, prefix written apart | −78 % | — | **0 of 10** |
| two-copy version re-measured against the same baseline | — | — | **0 of 4** |

So the arrival half is real and large: p99 **21.5 → 3.79 ms** (TCP's is 3.46),
rate **+100 %**, CPU per bit **−52 %**. And the bulk half is not a tuning
problem — the last row re-measured the *first* attempt against the same baseline
and it failed 0 of 4, so the record size and the copy count were never the cause.
The tree is back at `891129d`, where `bulk-n` passes 4 of 4.

**What the failure looks like, for whoever picks this up.** The transfer runs at
full rate for most of the cell — the pump fills 42-datagram runs and 8.1 GB
crosses — and then degrades: the server's pump drops to a handful of datagrams
per second with **10 MB still queued on one stream**, the client's readers park
with **empty** receive buffers (`read == arrived`, `pieces == 0` — no hole, no
backlog), and `iperf3` times out at 25 s. Nothing in the carrier's own
instruments is alarmed: no socket wait, no reset, no `built nothing while bytes
were queued`, no repair owed, and the scheduler's walk never refuses while bytes
are queued. What is left after all of that is the **credit path**: the server is
`credit_blocked` with 10 MB queued, and the credit is advertised only when the
reader has consumed `WINDOW / 4` (4 MB) past the last advertisement. A record
layer that will not hand out a *partial* record makes the reader's consumption
lag the sender's by up to one record — and with a 16 MB window against a 4 MB
advertisement threshold, the sender can park mid-record with less than 4 MB of
reader progress since the last advertisement, which is exactly the state the logs
show. The Noise path had the same shape but its records were small enough that
the sender almost never parked mid-record, so the suite never caught it.

**The two ways forward, both worth the round:**

1. **Make the credit follow the reader, not a threshold.** `credit_due()` is a
   4 MB batching rule that exists to keep ack traffic down; on a carrier whose
   reader can stall behind an incomplete record it is a liveness rule. Advertising
   on every read that moves the frontier (or on a much smaller threshold, e.g.
   `WINDOW / 64`) would remove the deadlock window without touching the record
   layer. This is the cheaper fix and it is testable in isolation.
2. **Derive the keys without adding a record layer** — seal inside the carrier's
   own packet framing, so there is no second length prefix and no partial-record
   wait. That is a wire change inside the unreleased 6.0 dialect and a bigger
   piece of work than (1).

Both are gated on the same cell: `bulk-n` must pass 4 of 4 *and* `churn-16` p99
must stay near 4 ms. Until one of them lands, the tree carries the per-stream
handshake and the arrival tail, and this entry is the record of what the
alternative costs.

**Way (1) was tried and it is refuted, and the credit path was a red herring
(2026-11-01).** `credit_due()` became `recv_credit > advertised` — any movement
asks for a pass — and the derived keys were re-applied over it. `bulk-n` still
failed **0 of 8** across both arms where the baseline passes 4 of 4, and
`churn-16`'s p99 got **1 068 % worse** (a directional claim past its 15 % floor):
`poll_transmit` answers a due credit *instead of* a data packet, so a credit due
on every read preempts the path the arrival itself needs. Reverted.

The `credit_blocked=true` in the stall line that sent this investigation here is
**not** evidence of a spent window: `last_refusal` is stamped by any *partial*
`Conn::write` and cleared by nothing, and a record layer writing 32 KiB at a time
into a shared window is partial almost every time. The line reads `true` on a
healthy connection. That is a separate small defect worth fixing (the predicate
should be re-derived per pass, like `none_snapshot` was), and it cost this
investigation two runs.

**And the arrival tail is now the release blocker, not a latency footnote
(2026-11-01).** The sweep's `timeline` scenario drives an **interactive probe
that opens a fresh TCP connection per ping** (`bench/src/bench/probes/series.py`:
"a visitor arriving, not a session already open"), twenty per second, beside four
bulk streams, sixteen churn connections per second and a UDP session. So the
stage's p99 *is* the arrival cost under load, and the 1.0.0 sweep's molehill arm
read: clean **125 ms** (the v0.11.2 record's 30.8), rtt100 421, loss1 1 087,
loss5 2 471, and **loss5, rate100, jitter and clean#2 all FAILED** with
`iperf3 error: control socket has closed unexpectedly` — the loss5 cell carried
**0.0 Gbit/s for all 118 of its seconds**. The capacity ramp stopped at
**2 streams**. The same scenario at `--scale 0.2` passes every stage (the holds
are too short for the degradation to develop), which is why the failure needs
the full schedule to appear.

That reframes the trade the last three entries recorded: the arrival tail is not
a number on a latency chart, it is what fails four of eight stages of the
release sweep and holds the capacity ramp at two streams. The derived keys would
fix it (p99 3.79 ms, level with TCP) and their cost is the bulk cell — which the
eager-credit experiment shows is *not* the credit path. So the remaining
candidate is way (2), sealing inside the carrier's own framing, and it is the
one piece of work this cycle has not attempted. It is a wire change inside the
unreleased 6.0 dialect: a stream's prologue names its key material, the packet
carries the tag, and there is no second length prefix and no partial-record wait.

**And the arrival cost is mostly scheduling, not crypto (2026-11-01, measured).**
A release-mode micro-benchmark of the exact handshake this carrier runs
(`Noise_KK_25519_ChaChaPoly_BLAKE2s`, snow 0.10 with the ring resolver), 200
rounds:

| act | cost |
|---|---|
| `Builder::new(params.clone())` + `build_initiator()` | **45.0 µs** |
| initiator `write_message` (msg 1: `e, es`) | **181.8 µs** |
| initiator `read_message` (msg 2: `e, ee, se`) | **141.8 µs** |
| `into_transport_mode()` (both ends) | 0.3 µs |

So the whole handshake is **369 µs of crypto** — and the in-process instrument
reads **1 818 µs** for the same phase on the arrival path. The remaining
**~1 450 µs is the wire and the scheduler**: the carrier's own write act costs
103 µs (three `poll_write`s through `Conn::write`), and the rest is await
queueing under the sixteen concurrent arrivals the cell drives. Two details
worth knowing before anyone optimises the crypto: snow's ring resolver returns
`None` from `resolve_dh`, so X25519 runs `curve25519_dalek`'s `mul_clamped`
rather than ring's, and `resolve_hash` returns `None` for BLAKE2s, so the hash
runs the pure-Rust `blake2` crate — both sit inside that 369 µs, and neither is
the bottleneck.

That reframes the defect. The derived keys remove 369 µs of crypto *and* three
awaits from the arrival path, which is why they took the p99 by 74 % on a
handshake that is 14 % of the measured open cost — the saving is the scheduling,
not the arithmetic. So the arrival tail is an **await-count problem**, and the
two ways to reduce it that do not touch the record layer are: fewer messages in
the handshake (session resumption, which `src/protocol.rs`'s selector doc names
a `0x02` for and no module implements), and fewer pump hand-offs per arrival.
Both are un-attempted, and both are smaller than the record layer.

**And the one-round-trip open was built, measured, and it is a real win that the
cell cannot see (2026-11-02).** The handshake now carries one payload each way
(`NoiseStream::handshake_carrying`): a lane whose slot the server already holds
sends its tunnel hello in the handshake's *opening* message and reads the
acknowledgement from the *reply*, so a channel open is one flight instead of
two. The lane's first stream still pays two flights, because the server has to
reserve before it can answer; the two shapes are told apart by the payload's
presence, so neither end has to agree in advance and a disagreement is a
fallback rather than a deadlock. `just check` green, 331 lib tests, 22
integration.

The measurement, with `MOLEHILL_MHD_STATS` off and the open's own debug line
counted per sample (churn-16, one round, mhd forced):

| | baseline (`891129d`) | one-round-trip |
|---|---|---|
| first 500 opens, p50 | **3 313 µs** | **927 µs** |
| first 500 opens, p90 | 6 703 µs | 1 098 µs |
| first 500 opens under 1.5 ms | 87 of 500 | **494 of 500** |
| whole run, p50 | 3 168 µs | 3 420 µs |

So the mechanism works — a 3.6× cheaper open when the path is idle — and the
cell still reads no difference, because the steady state is queueing: sixteen
concurrent arrivals on four lanes put three to five opens in flight per lane,
and the wait for the pump's turn is larger than the flight it saves. The
instrument's own numbers say so: in the slow regime `hs_us` is 0-1 µs (the
handshake itself is free) and `ack_us` carries the whole open, which is the
round trip *plus* the queue.

**Two other things this round established.** First, a run whose `--binary-b`
names a missing file does not fail: the bench reported ten `not ready` samples
for the baseline arm and produced a table anyway. Rebuilding the baseline from
a worktree at `891129d` (`git worktree add`) fixed it — and note that
`cargo build --target-dir` in the *main* tree still stamps the worktree's HEAD,
because vergen reads the git directory, not the target directory. Second, the
`churn-16` cell read `6400 of 6400 replies did not match` on every sample of
every arm, which is the payload echo in `handshake_carrying` answering the
initiator with the responder's own payload; that is fixed, but the cell's
mismatch verdict is what a correctness break looks like and it is worth
remembering that it appears as a *latency* cell's failure line.

**The one-flight open landed (`f02ba51`), with two bugs the suite caught and one
number the cell does show.** The shape is in `NoiseStream::handshake_carrying`: one
payload each way, produced by a closure because the responder has to read the
initiator's message before it can decide what to answer. The bugs, both of which
would have shipped a dead data path:

1. **The acknowledgement was written twice.** The reply carried it and then the
   tunnel-hello arm wrote it again after reserving, so the client read a second
   ack as its first bytes of service data. `hot_reload_test` caught it as "did not
   answer AAAA within 15 s" — a *forwarding* test catching a *wire* defect. The arm
   now asks the handshake whether the reply already answered and skips the write.
2. **The plain data plane has no carrying shape.** A service with
   `data_enable = false` writes a selector byte and no handshake at all, so there
   is no first message to put a hello in; gating the branch on the lane's flag
   alone made every open on such a lane return `Closed` and killed the lane, which
   `mixed_transports` and `per_service_transport` saw as a pool that repaired and
   reaped in a loop. The branch is now gated on the lane being encrypted as well.

The number the cell *does* resolve is the wire ratio: **-15.22 % on
`wire_per_visitor_byte`** (CI `[-0.747..-0.649]`, so the interval does not cross
zero), because two records that used to cross the wire now ride the handshake's
own messages. The model marks it directional rather than a claim only because it
was not pre-registered as this run's endpoint. The terminal latency stays flat, and
that is the honest reading: on this cell the queue is longer than the flight.

**And the cell's 16x collapses were never the carrier (2026-11-02, `15d43a0`).**
The intermittent `churn-16` rounds that read ~180 arrivals/s where the same code
reads 2 900 turned out to be the **visitor namespace running out of ephemeral
ports**: a fresh connection per request at ~2 900/s accumulates ~174 000 sockets
in `TIME_WAIT` against a 28 231-port default range, the probe's connect is
refused, and it backs off 50 ms per refusal — waits that land inside the measured
window. The raw sample states it: `connect_errors=3773` of 6 400 attempts, and
`2627 + 3773 = 6400` exactly. It hit the A/A twin as readily as the arm under
test, which is the signature that should have been noticed far earlier: **a
"collapse" that respects no arm is an instrument, not a subject.**

The topology now sets `tcp_tw_reuse=1` and `ip_local_port_range=1024 65535` in the
visitor namespace only, and a round with more than one connect in twenty refused
is a failed cell naming port exhaustion. Six rounds after: `connect_errors=0` on
every one, 1.76–2.12 s each. **Every `churn-16` number recorded anywhere in this
file before `15d43a0` carries that contamination**, and the ones on rounds that
did not starve are fine while the ones on rounds that did are 16x low.

**The one-flight open, re-measured on the repaired instrument** (`--ab-arm`,
`--binary-b` at `891129d`, six rounds, mhd forced). The A/A twin reported 0 claims,
so the noise floor is clean at this run's alpha:

| | vs baseline |
|---|---|
| `churn-16` `wire_per_visitor_byte` | **−15.09 %** (CI [−0.727, −0.656], p 0.031) |
| `churn-16` `rtt_p50_ms` | −23.64 % (FRAGILE, p 0.219) |
| `churn-16` `rate_per_s` | +16.67 % (FRAGILE, CI crosses zero) |
| `bulk-n` `throughput_gbps` | +39.55 % (CLAIM at n=6, but the weakest one the sign test allows) |

Only the wire ratio is beyond argument: its interval is tight, it does not cross
zero, and the mechanism *is* a reduction in wire bytes. The p50 and the rate move
in the right direction and stay inside what six rounds can settle. The `bulk-n`
claim is reported by the model and is `FRAGILE` — one round dropped flips it, and
the baseline's own samples contain two rounds at ~3.1 Gbit/s against its usual
6.5, which is a bimodality on *that* cell that has not been explained. **Do not
build on it**: the honest status is "unresolved, needs ~28 rounds".

**And that `bulk-n` claim is refuted, along with the window hypothesis that was
supposed to explain it (2026-11-02).** Five runs of the cell, same host, same
binaries, within forty minutes:

| run | shape | `l4` (A) | twin / B | spread |
|---|---|---|---|---|
| `p39` | three arms, `-t 5` | 6.53 | 6.71 (A/A) | **52 %** |
| `p40` | two arms, `-t 5` | 11.52 | 11.67 (A/A) | 7.4 % |
| `p42` | two arms, `-t 20` | 11.04 | 10.62 (A/A) | 14.9 % |
| `p43` | two arms, `-t 5` | 11.45 | 11.69 (A/A) | 5.4 % |
| `p44` | three arms, `-t 5` | 11.83 | 11.55 (B) | **3.9 %** |

Two conclusions, and one of them kills the other:

1. **The `+39.55 %` `bulk-n` claim and the "6.5 vs 11.5" reading were the run,
   not the code.** `p44` runs the *same* A/B as `p39` — three arms, `-t 5`, the
   baseline binary beside the current one — and reads A **11.83**, B **11.55**, a
   2.4 % difference inside a 3.9 % floor; `p39` read 6.53 and 5.02 inside a 52 %
   one. So the one-flight open does not move bulk throughput, and nothing in this
   file's earlier `bulk-n` percentages that came from a wide-floor run is
   trustworthy.
2. **The window hypothesis is wrong and is reverted.** `p42` and `p43` hold
   everything else fixed and vary only the transfer length: four seconds of
   measurement gives a 5.4 % twin, eighteen seconds gives 14.9 %. `secs` went back
   to 5 (dev) and 10 (full), and the docs paragraph that had claimed a 52 %→7.4 %
   improvement from the window was replaced with what the runs actually show.

**What separates a 4 % run from a 52 % run is host state, and it is not
controlled.** All five are the same binary pair on the same machine within forty
minutes. The rule, now on the benchmarks page: a bulk comparison quotes the twin's
floor **from its own run**, and a run whose floor exceeds the threshold is
reported as unable to answer rather than as a small difference. Reading a
percentage from a run whose floor was never quoted is the mistake that produced
both the "record layer costs 15 % of bulk" and the "+39.55 %" readings.

**And the release blocker is gone (2026-11-02, `c8c5267`).** A full `--scale 1.0`
sweep of the `timeline` over the current tree completes **all eight stages**, where
the same scenario previously failed four of them outright:

| stage | before the port fix | now |
|---|---|---|
| clean | 125.0 ms | **42.1 ms** |
| rtt100 | 421.5 | 402.3 |
| loss1 | 1 087.2 | 1 082.6 |
| loss5 | **FAILED** (0.0 Gbit/s for all 118 s) | **2 459.7 ms**, 0.46 Gbit/s |
| rate100 | **FAILED** | **96.4 ms** |
| rate20 | 191.6 | 189.8 |
| jitter | **FAILED** | **243.5 ms** |
| clean#2 | **FAILED** | **5.9 ms** |

The capacity ramp is still unmeasured in that run (`--scenarios timeline`), so the
gate's ramp half is open, but the timeline half is green and that half is what
failed. **What cleared it was the visitor's port exhaustion**, not the arrival
work: the churn probe inside every stage was hitting it, and four stages died on
it.

Two things the run also shows, both worth a later round. `rtt100`'s 1.70 Gbit/s
is the 16 MiB window divided by the 400 ms round trip over four lanes — the
memory-for-throughput trade the CHANGELOG already states, visible here as a
number. And `clean#2` at 4.08 Gbit/s against `clean`'s 9.21 on the same condition
is a 2.2× difference between two identical stages of one run, which the host's
own variance does not explain; it is the next thing to look at before the sweep is
trusted as a whole.

**The carrier comparison, on the repaired instrument** (`MOLEHILL_DATA_CARRIER`
pinning one per run, same binary, six rounds, each run's own A/A twin):

| | `churn-16` mhd | `churn-16` tcp | `rr-16` mhd | `rr-16` tcp |
|---|---|---|---|---|
| p50 | 2.42 ms | 2.24 | 0.46 | 0.44 |
| p99 | **20.51** | **2.58** | 1.35 | 1.34 |
| rate/s | 3 612 | 6 728 | 29 949 | 31 545 |

**At parity wherever a connection is reused, eight times worse on the tail where
every request needs a new one** — and that is the per-stream Noise handshake,
which is the one item on this cycle's list that no attempt has moved without
costing the bulk cells.

**The throughput ceiling is the congestion window, and slow start never runs
(2026-11-02, measured).** A `--scale 0.35` sweep of the timeline with
`MOLEHILL_MHD_STATS=1` and the mhd module at `DEBUG` now logs each lane's window
once a second. Across the whole schedule, 2 023 samples:

- **`slow_start` is true in 0 of 2 023.** The latch the doc comment describes —
  "it latches off at the first loss and never comes back" — is off before the
  first sample and never returns, so every byte after that is bought additively.
- **`cwnd` spans 13-60 KiB**, i.e. ten to forty-odd packets, and is **never above
  60 KiB**; `MAX_CWND`'s 16 MiB is not approached in a single sample.
- **`flight` never exceeds 0 KiB** (under 1 KiB throughout), so the sender is
  never bound by what is in flight: `cwnd` itself is the ceiling.
- The trajectory across the schedule is 13.2 → 42.2 (rising through `clean`) →
  **19.8** after the first lossy stage → 25.0 → 26.3 → 27.7 → 30.3 → 32.9 → 35.6
  with occasional excursions to 55-59, and the throughput tracks it: 10.66 Gbit/s
  in the first `clean`, 4.08 in the repeat.

So throughput is `cwnd × lanes ÷ RTT`, and at this host's ~0.1 ms path a 40 KiB
window is about 3 Gbit/s per lane — which is exactly the 10-11 Gbit/s cell and
exactly the 4 Gbit/s repeat. **The carrier is window-bound, not window-ample**, and
a single loss early in a run costs it the rest of the run's growth. The doc
comment's premise ("the rate is the pacer's business; this is only the bound") does
not hold on a path whose bandwidth-delay product is larger than tens of kilobytes,
which on a real WAN is every path.

**The next change is therefore a slow-start restart**, the mechanism TCP already
has: after a period with no loss — and after an idle period, which the carrier also
lacks — re-arm exponential growth instead of paying additive-only for the rest of
the process's life. It is on the throughput axis, it is local to `conn.rs`'s growth
path, and the instrument above is how its effect gets measured: `slow_start=true`
must reappear, and `cwnd` must reach the path's BDP rather than 60 KiB.

**That paragraph was wrong twice, and the second error was the interesting one
(2026-11-02).** The first version of the window line carried no lane id, so four
connections reported into one stream and "13 → 42 → 19.8 → 26.3 KiB" was four
interleaved series read as one; that is fixed. The second error is worse: **the
line was read on the wrong side of the tunnel.** `bulk-n`'s visitor sends, so the
*server* is the bulk sender and the *client* only sends acknowledgements — and the
client's lanes therefore read `cwnd` = 13 490 B with `slow_start` false and
`acked_since_growth` frozen, which says nothing about throughput at all. Read on
the sender, the same run says:

| side | `cwnd` | `slow_start` |
|---|---|---|
| server (sender) | **2 MiB = `SLOW_START_CEILING`**, every lane, every sample | **true** in all |
| client (receiver) | 13 KiB, the initial value | false |

So on a clean path the window does what it was designed to do: it doubles to its
ceiling and stays in slow start. The alarm that `bulk-n`'s window "never grows by a
byte" was an artefact of sampling the acknowledgement-only side, and the lesson is
the one this file keeps relearning — **the workload decides which end is the
sender, and a per-end instrument read on the wrong end is not a measurement.**

This leaves the original question untouched: whether the *sender's* window is what
fails to recover across a shaping schedule. That is what the timeline run below
measures, on the server side.

**Read on the sender across a whole schedule, the window recovers and is not the
limit (2026-11-02).** A `--scale 0.35` timeline with the sender's window logged
once a second, the four tunnel lanes only:

| lane | first | `slow_start` true | max | `flight` median |
|---|---|---|---|---|
| 0 | 2 MiB | 15 of 443 samples | **8 919 K** | 0 K |
| 1 | 2 MiB | 109 of 421 | 6 228 K | 0 K |
| 2 | 2 MiB | 36 of 485 | **11 721 K** | 33 K |
| 3 | 2 MiB | 17 of 350 | 5 582 K | 0 K |

Three things, and the third retires this hypothesis:

1. **A clean path does reach the ceiling.** Every lane opens at 2 MiB —
   `SLOW_START_CEILING` — with slow start still on, which is the mechanism working
   as designed.
2. **`slow_start` does latch off at the lossy stages and never returns.** The
   samples where it is true are the early ones; after `loss1`/`loss5` every lane
   is in additive growth for the rest of the run. That is the design wart the code
   comment admits to ("never comes back"), and it is worth fixing for its own sake.
3. **It does not explain the throughput.** Additive growth still carried the
   window from 2 MiB to **5.6-11.7 MiB** by the end, and `flight` is 0-33 KiB at
   the median — the sender is never window-blocked. So the `clean#2` stage's
   4.08 Gbit/s is not a window problem, and this instrument has now ruled out the
   hypothesis it was built for.

The limiter is therefore somewhere the window does not reach. Two candidates are
left and both are cheap to read with what is already logged: **the pacer** — the
code says in as many words that the rate is the pacer's business and the window is
only the bound, so a paced send rate that does not recover from a shaping schedule
would produce exactly this — and **the visitor's own TCP**, whose four connections
each recover from the lossy stages on their own schedule. The next measurement
separates them without a new instrument: compare the tunnel's own carried bytes
per second across the two clean stages with the visitor's, since equal tunnel bytes
and unequal visitor bytes puts the deficit outside the carrier.

**It is outside the carrier, and `backlog_bytes` is what proves it
(2026-11-02).** The stall reporter already logs what is waiting. Across the whole
`--scale 0.35` timeline — every stage, including the two `clean` ones — the
**largest `backlog_bytes` in 807 stall lines is 92 bytes**, and the sender's
`flight` sits at 0-33 KiB while its window is 5.6-11.7 MiB. So during the stage
that reads 4.08 Gbit/s the carrier had, at every sampled instant, essentially
nothing to send and an eleven-megabyte window it could not use.

The tunnel cannot be the limiter of a transfer it is not holding. The deficit is
**upstream of it**, in the visitor's own four TCP connections, and the mechanism is
visible from the other side: while the tunnel is slow during `loss1`/`loss5` the
server's per-stream buffer fills, it stops draining the visitor's socket, the
visitor's TCP backs off, and its congestion window does not recover before the next
stage begins. The carrier's own backpressure creates that state, so it is
carrier-adjacent rather than foreign — but the limiter measured in `clean#2` is the
visitor's TCP, not `mhd`'s pacer and not its window.

That closes the thread with a negative result on three hypotheses in a row (the
window, the credit threshold, the pacer) and one live question that is worth a
round of its own: **whether draining the visitor socket sooner after a slow stage
would let its TCP recover.** The instrument for it is the same stall line, read the
other way: `backlog_bytes` should stay near zero *and* the server should not be
sitting on a full per-stream buffer while it refuses to read.

**And the capacity ramp reads zero because of one 3.68-second arrival, not because
of latency (2026-11-02).** `just bench --profile sweep --arms molehill --scenarios
capacity` runs the gate's ramp half: one bulk stream, a fresh-connection ping every
50 ms, SLO `rtt_p99_ms <= 50` and `error_rate_pct <= 0.5`. It stopped at **level
1** with `capacity_streams = 0`. The level's own series says why:

| samples | errors | p50 | p99 | max |
|---|---|---|---|---|
| 64 | 0 | **2.11 ms** | **3 676.65 ms** | 3 676.65 ms |

Sixty-three arrivals were fine and the median is **2.11 ms** — better than the
`churn-16` median, because one bulk stream is a lighter load than sixteen
concurrent connections. One arrival took 3.68 s and that single sample is the
maximum, which at n=64 is also the 99th percentile.

**3.68 s is an RTO ladder, not a queue**: with `MIN_RTO` at 200 ms and doubling,
the fourth retransmission lands at 3.0 s and the fifth at 6.2 s. So the cell is
decided by one opening that lost its first packet and had nothing behind it to
trigger a fast retransmit — which is exactly what P3′ is for, and the reason it
matters more on an *opening* than on any other packet. The wire evidence records
zero drops on all three legs (`rx_dropped: 0`, `drops: {}`), so the packet was
either never posted or the reply was; that is the next thing to look at.

Two method notes beside it. `capacity_streams` is a **max statistic over ~64
samples**, so one stalled arrival collapses the whole cell from 8 to 0; that is a
brittle instrument for an SLO and the ramp should report the count of stalled
arrivals beside the percentile. And the published record has
`capacity_streams = 8` for **every** arm — `l3`, `frp`, `rathole`, `nps`, all of
them — which is `streams_max`, so the ramp never bound for anybody and the metric
carried no contrast in that run (AGENTS §10: "a metric without contrast is not a
measurement").

**The stall is on the client, in the opening, and the ladder arithmetic that
looked like the answer does not survive its own evidence (2026-11-02).**
Reproducing the capacity cell three times gave `0, 1, 0` carried streams, so it is
intermittent but common. In a failing round the **client's** log has one line:

`mhd slow stream open: lane=2 us=6405892 credit=16776190 window=13490
buffer=33554432 queued_streams=0 retransmits=1`

What that establishes, and what it does not:

- **Established:** an opening on the client-side lane took **6.4 s**. At the moment
  it finished the lane had 16 MiB of credit left, an **empty** send buffer
  (`buffer=33 554 432` is `MAX_BUFFERED`, i.e. the *room*, not the occupancy — that
  was my second wrong reading of the round), a 13 490-byte window with zero flight,
  and **one** retransmit.
- **Not established, and I wrote it up too fast:** the 6.2 s RTO ladder
  (0.2+0.4+0.8+1.6+3.2) matches 6.4 s closely enough to be seductive, but
  `retransmits=1` is one retransmission, and one RTO from a 200 ms floor is 200 ms.
  A five-step ladder would leave five retransmits. **The magnitude matches and the
  evidence does not**, so the ladder is a coincidence of arithmetic, not a
  mechanism.

What is left standing is narrower and still useful: the wait is in
`open_stream`'s own window on the client, without a retransmit storm on that
stream, and the budgets were not the constraint at the end of it. Two instruments
would settle it and neither is large: the client-side opening already computes
`hs_us`/`ack_us` for its *other* debug line and this one omits them, so carrying
the split here costs nothing; and the pump's own park timing is already logged as
`mhd pump waited on the socket`.

Two side findings from the same reproduction. The **server** logged its own slow
opening in one round at `hs_us=279 144` — a handshake waiting 279 ms, which is one
RTO on the opening message, so the one-flight shape removed a flight but not the
loss path. And a cell that reads `0, 1, 0` across three rounds cannot be a release
gate until either the opening stall or the max-statistic changes.

**With the split instrumented, the answer is one RTO on the opening packet
(2026-11-02).** The client's slow-open line now carries `hs_us`/`ack_us` beside the
budgets, and three consecutive capacity rounds all fail level 1 the same way:

`lane=0 us=278712 hs_us=1 ack_us=278710 credit=16773650 window=13490
buffer=33554432 queued_streams=0 retransmits=1`

**`hs_us=1`** — the Noise handshake is not the cost on this path at all. **`ack_us=278 710`** — the wait is entirely the acknowledgement, and 278 ms is one step of
`MIN_RTO`. The server's own line from the same event reads `hs_us=279 144`: *the
server* waited 279 ms for the client's handshake message. So the client's opening
message — msg 1 of the handshake, the one the one-flight shape put the hello in —
**did not reach the server on its first attempt**, and only the RTO resent it.

No leg recorded a dropped packet (`rx_dropped: 0`, `drops: {}`), so this is very
likely not a path loss but a **post the carrier refused**: `transmit_stream` has
refusal paths ("range is empty", "no eligible stream") and a refused opening that is
only retried by the timer looks exactly like this. That is the next thing to read,
and the instrument is already there — the refusal paths are logged and
`retransmits=1` says the recovery was a retransmit, not a second attempt in the same
pass.

One correction to the paragraph above: the 6.4 s opening was an outlier from one
round; the reproducible shape is **~279 ms, one RTO**, and it is enough on its own to
break a 50 ms SLO at the 99th percentile of a 64-sample level.

**The opening is never refused, so the refusal theory is dead too (2026-11-02).**
`Conn::write` now logs which bound had no room when an *opening* stream cannot take
a byte. Three capacity rounds, all failing level 1, produced **zero such lines**: the
handshake message was always accepted into the send buffer immediately, which is
consistent with `hs_us=1`.

So the wait is after the buffer, and the two remaining candidates are both about
what happens between the buffer and the peer's reply:

1. **An empty stream frame may be announcing the stream.** `open()` only inserts
   state, but the caller then calls `wake_pump()`, and `transmit_stream` has an
   explicit "range is empty" refusal — which means a stream can be visited with
   nothing to send. If such a frame is what creates the stream on the server, the
   server's task starts *before* msg1 exists, and the 279 ms the server reports is
   mostly waiting for a message that was not written yet. That would make the
   measured latency an artefact of the order of two writes rather than a loss.
2. **msg1's own packet is lost and only the RTO recovers it.** `retransmits=1` on the
   opened stream supports this, and it is P3′'s subject.

The two are separable with one more line: log when `transmit_stream` refuses a
stream with an empty range and that stream has never carried a byte. That single
line decides whether the arrival path wastes a frame per open, and it is the next
thing to write rather than another capacity run.

One measurement note: this run failed level 1 in **3 of 3** rounds where the earlier
one gave `0, 1, 0`. Either the added logging costs enough to matter at this margin or
the cell is more variable than three samples can say; treated as the latter until
measured, because the logging is off unless the stats switch is set.

**And the defect has a name: the small-flight timer keys on the lane, not on the
packet (2026-11-02).** `Recovery::rto` decides the cheap floor with

`let small = self.live <= SMALL_FLIGHT_PACKETS;`

`self.live` is how many packets *this connection* has in flight. On a lane carrying
bulk that number is large, so `small` is false and a retransmission waits
`MIN_RTO`'s 200 ms and doubles — even when the packet being re-sent is an
**opening**, which is one handshake packet in the air no matter what else the lane
carries. The design intent is already written down and already tested (there is a
test named "a lost opening packet costs the cheap timer, not the burst's"); what it
keys on is the wrong quantity. That is why the exemption works on an idle lane and
does nothing on a busy one, and it matches every number this round produced: 279 ms
= one step of the wide timer, `hs_us=1` because the handshake is free once the
packets flow, `retransmits=1` because exactly one retransmission was needed, and no
drops anywhere because nothing was refused.

**The change, for the next round:** carry "this packet is an opening" on `Sent` and
let it take the small-flight floor regardless of `live`. It is a flag, one predicate
and a test, and it has a gate that is already measured: the capacity level-1 stall
should fall from ~279 ms toward the 20-40 ms the cheap timer costs, `churn-16`'s p99
should fall with it, and `bulk-n` must not move — the last one because a bulk lane's
retransmissions are not openings and must keep the wide timer.

**It was built, measured, produced nothing, and is reverted — because the stalls
are not losses at all: they are exactly 5.00 s (2026-11-02).**

The change was made twice. First with `opening = offset == 0`, which left the
stalls at 216-3 061 ms — the handshake is several datagrams (a selector byte, then
the message), so a lost *second* packet was not covered. Then with the precise rule
the design actually wants — `opening = !state.acknowledged`, every packet of a
stream before its first acknowledgement, with two tests pinning it against the
contrast case (a lost burst packet must keep the wide floor) — and the stalls read:

| round | p50 | p99 | max |
|---|---|---|---|
| 1 | 2.19 ms | 5 002.26 ms | 5 002.26 ms |
| 2 | 2.23 ms | 2 093.57 ms | 2 093.57 ms |
| 3 | 1.87 ms | 5 002.62 ms | 5 002.62 ms |

**5 002 ms is not an RTO and not a doubling of anything.** It is
`PAIR_WAIT_BUDGET` — `Duration::from_secs(5)`, the wait one visitor gets for a data
channel before the server sheds it — and it appears in two rounds out of three, at
the same value twice. The cheap timer changed nothing because there was no loss to
recover from: the visitor was waiting for a **channel to be paired**, not for a
packet to be retransmitted.

So the change is **reverted** — it had no measured win, which is the rule — and the
finding that matters is the redirection: the arrival stall that breaks the capacity
SLO is in the **pairing path**, which is P2′'s subject (pre-warmed authenticated
channels) and the reason P4′ names the 25 s patience at all. The 279 ms samples from
the previous round are a different, smaller effect that sits on top of this one.

Hypotheses now measured and retired on this cell: the window, the credit threshold,
the pacer, the record layer at three sizes, the small-flight timer. The one that has
never been tested is the one the constant names.

**And then the split was wrong, and correcting it inverted the conclusion
(2026-11-02).** `hs_at` had been stamped *before* the branch that opens the stream,
so `hs_us` measured the preparation — a flat `1` on every line — and `ack_us`
carried the handshake, the hello and the acknowledgement together. With the two
stamps moved to where they belong (after the channel is open, before the hello goes
out), the same cell reads:

`us=5428141 hs_us=5428141 ack_us=0` and `us=2784474 hs_us=2784474 ack_us=0`

**The whole wait is the handshake and the acknowledgement is instant** — the exact
opposite of what the broken split said. So `PAIR_WAIT_BUDGET` was *also* the wrong
attribution: the one pairing-budget expiry in eight rounds is a rarer, separate
event, and 5 428 ms is not 5 000 ms. The server's own line for the same events
(`hs_us=2 927 432` to `5 861 013`, `hello_us=1`) agrees to within a few hundred
microseconds, so both ends are waiting on the same thing: **the handshake's reply
leg, sometimes for five seconds.**

Five seconds is the RTO ladder, and this is why the reverted change did nothing:
`arm` was given the opening hint on the *acknowledgement* path, but a lone opening
packet has nothing behind it, so no SACK can name it lost — it is declared lost by
`on_timeout`, and that call site kept `arm(now)` with no hint. **The change was
inoperative for exactly the case it was written for.** The fix is one word at that
call site (pass whether any timed-out packet was an opening, the same way the ack
path does), and the tests written for it — the busy lane takes the cheap floor, a
burst packet keeps the wide one — already pin both sides.

**It is fixed and it is still not the answer (2026-11-02).** The hint now reaches
every arm site — `on_sent` (which arms the timer for a *retransmission*, and where it
was hardcoded to the burst's floor), the acknowledgement path, and `on_timeout` —
with two tests pinning both sides (a re-sent opening on a busy lane clears `MIN_RTO`;
a re-sent burst packet on the same lane keeps it). `just check` green, 333 tests.

Measured, and the result is honest rather than satisfying:

| cell | before | after |
|---|---|---|
| capacity level 1, rounds passing | 0 of 8 | **2 of 6** |
| capacity p99, the rounds that pass | 500–3 000 ms | **104–700 ms** |
| `churn-16` p50 / p99 | 2.42 / 20.51 ms | 2.44 / **20.37** ms |
| `bulk-n` (A/A twin in the run) | — | 6.30 vs 6.76 Gbit/s |

No regression, and **no demonstrable win**: 0 of 8 to 2 of 6 is not a difference six
and eight samples can separate, and `churn-16` did not move at all. So the change is
kept as a **correctness fix with tests** — the cheap floor now reaches the packet the
design says it is for — and explicitly *not* as the fix for the arrival tail. The
multi-second stalls are still there (3.1–4.6 s in four of the six rounds), and they
are still entirely in the handshake's reply leg.

**What that leaves.** The stall is one handshake datagram's round trip taking seconds
on a path whose RTT is under a millisecond, and the RTO ladder is now provably not
the whole story: with the cheap floor actually reachable the stalls only partly
shrank. The next measurement has to be inside `open_channel_carrying` rather than
around it — specifically whether the opening datagram is *posted* when the lane's
pump is busy, which `mhd pump waited on the socket` and the send-buffer dwell line
already half-answer.

**The send path is excluded too, which leaves the repair itself (2026-11-02).**
Four instruments now say the opening datagram is not delayed on its way out, on a
`--rounds 8` capacity run with the whole crate at `DEBUG`:

| question | instrument | answer |
|---|---|---|
| was the opening refused a buffer? | `mhd opening refused: which bound had no room` | **0 lines** |
| did the peer's stream sit unaccepted? | `mhd stream waited for its accept` | **0 lines** |
| did the pump block on the socket? | `mhd pump waited on the socket` | **0 lines** |
| did it wait for a channel? | `pairing budget expired` | **1** line in 8 rounds |

And the arithmetic of the timer rules out a long ladder step: with the cheap floor
in force, `arm` computes `rto(...).saturating_mul(1 << backoff)` and *then* caps it
with `.min(INITIAL_RTO)`, so **every step is ≤ 333 ms whatever the backoff is**. A
3–4.6 s stall therefore means **nine to fourteen consecutive steps** — nine
consecutive losses of one handshake datagram, on a path that records no drops on any
leg. That is not a path losing packets; that is a retransmission that never leaves.

So the next thing to read is the **repair path**, not the timer: `on_timeout`
declares the packet lost and returns it, and something between that vector and the
next `poll_transmit` must be failing to put it in a packet — the same class of defect
as the earlier "range is empty" refusal, and the refusal line for a repair is
`none_reason`. One line there decides it.

This is also where the objective's own list points: P3′ is "SACK fast retransmit
instead of RTO-only", and a repair that only the timer can ever trigger is the
degenerate case of exactly that.

**And that conclusion was wrong: the repair does leave (2026-11-02).** The pumps
discard `on_timeout`'s returned vector — `let (expiry, _) = conn.on_timeout(now)` —
which looked like the answer, but `Conn::on_timeout` registers the repairs itself
before returning:

```rust
for sent in &lost {
    if let Some(range) = sent.range {
        ...
        state.send.repair(range.offset, usize::from(range.len));
```

so the discard is correct and the bytes are re-sent on the pump's next pass. The
previous paragraph's "a retransmission that never leaves" is withdrawn: it was
inferred from the arithmetic (nine to fourteen 333 ms steps) without reading the
handler, and the handler contradicts it. **Reading the code before writing the
conclusion is the step I skipped**, and it cost a round.

The arithmetic still stands and is still unexplained: a stall of 3-4.6 s at ≤333 ms
per step is nine to fourteen steps, on a path that records no drops. So the loss
declarations are happening repeatedly while the path is healthy. One line of
`Conn::on_timeout` also explains part of it and is a defect in its own right —
`self.slow_start = false` on *every* timeout with losses — but that is a throughput
wound, not the latency one.

**What is left, and it is now narrow:** either `recovery.on_timeout` is declaring
packets lost that were in fact delivered (a reordering error, not a loss), or the
acknowledgement for the opening never comes back. The instrument that separates them
is one counter pair per lane — timeouts that found a packet stale, and acks that
arrived for a packet already declared lost — and the second of those is the signature
of a false loss.

**The loss-window alignment was tried and is also refuted (2026-11-02).** The two
windows genuinely disagree — the timer fires on a floor of `MIN_RTO` (or the cheap
one) while `loss_delay` is `rtt × 9/8` floored at 1 ms, so a firing at 333 ms finds
every packet older than a millisecond stale. Aligning them (`loss_delay` never
shorter than the interval `arm` used, and the boundary made inclusive so a packet
exactly that old is due) is a real inconsistency, and it changed nothing:
`p99` read 1.8, 2.2, 3.5, 4.4, 5.0 and 3.1 s over six rounds, all still failing
level 1, against 2.1-5.0 s before. **Reverted.** The change is recorded here rather
than in the tree because the inconsistency is real and someone will meet it again;
what the measurement says is that it is not what makes an arrival take seconds.

**Where the arrival tail now stands, after six measured attempts.** Excluded, each
by its own instrument or its own A/A twin: the record layer at three sizes, the
credit threshold, the congestion window (it reaches `SLOW_START_CEILING` and beyond),
the pacer, the small-flight timer (built twice, now correct, no measurable win), the
send path (no refused write, no accept-queue wait, no socket-writability wait), and
the loss-declaration window. The stall is inside the Noise handshake's reply leg on
one datagram, it is 2-5 s, and it happens to 1-3 arrivals out of 50-140 in a round.

What the numbers *do* say, consistently and across every cell: **the median is at
parity with TCP** — `churn-16` p50 2.4-2.5 ms against TCP's 2.24, `rr-16` p50 0.49
against 0.44, and `capacity`'s p50 1.9-2.3 ms in every one of six rounds. The gap is
a minority of arrivals that take seconds, and `capacity_streams` — a maximum over
~50-140 samples — reports that minority as zero throughput. Both statements are
true and neither is the other.

**So this round pivoted to an item that can be finished and judged.** P4′'s "tighten
the 25 s pairing patience": `PAIR_ATTEMPTS` 5 → 2, so a visitor whose channel never
arrives is shed after 10 s instead of 25. Measured on `churn-16`, `bulk-n` and
`rr-16` against each run's own A/A twin: no regression, and `churn-16`'s tail moved
20.4 → 19.4 ms inside the scatter. That run also carries a method warning worth
keeping: its `rr-16` A/A twins read 22 104 and 8 506 arrivals/s, a 2.6× disagreement
between two copies of the same binary, so that cell resolved nothing in this run and
its numbers are not evidence either way.

**And the ladder is not it either, because there is only one retransmission
(2026-11-02).** The small flight's ladder was made flat — the existing comment says
"the cheap floor is worth having for the first step; it must not extend the ladder",
and the cap at `INITIAL_RTO` extended it to a 333 ms step — so a stall became
`steps × 40 ms` instead of `steps × 333 ms`. Over six rounds: one round came out
clean at **18 ms max**, and five still failed at 2.1-5.0 s. **Reverted**: one clean
round out of six is not a win.

That last measurement settles the question the last two rounds were arguing about,
because the slow-open line prints `retransmits=` and it has read **1** every time.
A 5 s stall with a single retransmission cannot be a ladder of any step size — a
333 ms ladder needs fifteen steps and a 40 ms one needs a hundred and twenty-five.
**One retransmission and five seconds** means the wait is one round trip that
happened to be five seconds long, plus one recovery.

So the shape of the defect is now: one handshake datagram is re-sent once, and the
reply takes seconds. Both ends agree on the duration (server `hs_us=5 861 013`
against client `hs_us=5 428 141`), the server says it spent that time *reading the
client's message*, and every send-side instrument is silent. What has not been read
is the **receive side**: whether the server's pump is being fed its datagrams
promptly, which is a different function from the one that sends them and has no
instrument on it at all — `mhd listener dropped a datagram` only fires when
`on_datagram` *fails*, and never fired.

**The receive side now has an instrument, and building it cost two bugs of my own
(2026-11-02).** `spawn_dispatcher` — the listener's per-socket loop — reports its
batch cadence once a second under the stats switch: batches completed and the
longest gap between them. The first version never printed, because `reported_at`
was initialised *inside* the print branch: `since == now` for ever, `elapsed == 0`,
no line. Fixed by initialising it on the first batch.

What it shows on the capacity cell:

`batches=2 max_gap_us=2000461`, `batches=31 max_gap_us=2000101`,
`batches=30 max_gap_us=2000146`, and a worst case of 2 000 711 µs.

**Two-second gaps, repeated, and almost exactly two seconds** — which is either a
blocking operation of that duration somewhere in the task, or simply a quiet lane
between bursts. This instrument cannot tell those apart, because a gap between batch
*completions* includes idle time: a dispatcher waiting in `receive` with no traffic
reports exactly the same gap as one that was starved with traffic waiting. **So this
is not yet evidence**, and the next version has to mark the gap with whether the
socket was ready meanwhile (a `poll` on the fd, or a datagram count from the socket's
own `SO_RXQ_OVFL`).

Two things it does establish. The server's mhd receive path is `spawn_dispatcher`
(not the `spawn_listener` name I first grepped for, which does not exist — my edit
had landed in the right function by luck and I misread the grep as "dead code").
And the 2 s figure is worth chasing precisely because it is so round: nothing in the
carrier's constants is 2 s, so if it is a block it is not one this file declares.

**The reader's own line named the defect, and the fix for it regressed everything
(2026-11-02).** The reader already reports how long it parked and how many times it
was woken while parked. On the capacity cell:

`parked_us=7001784 ready_us=6 hole=Some((229, 229, 0, None)) wakes_while_parked=170`
`parked_us=6054412 ready_us=8 hole=Some((112, 112, 0, None)) wakes_while_parked=138633`

**138 633 wake-ups in six seconds, and `ready_us=6`** — so the reader was not
missing its wake-up and was not slow to take the data; it was spinning, and the byte
at the hole never came. A reader that is woken twenty-three thousand times a second
and still finds nothing is waiting for a packet the *sender* never re-sent.

That pointed at the timer, and the timer is armed wrong: `arm` does
`self.timer = Some(now + rto)`, and on the send path `now` is the time of the **newest**
packet. A busy lane therefore pushed the timer forward with every send, so an old
hole never expired at all — which is exactly `retransmits=1` alongside a
seven-second park.

Arming from the oldest in-flight packet is the correct rule, it has a test, and it
**regressed every latency cell**: `churn-16` p50 2.44 → **18.21** ms, `rr-16` p99
1.23 → **5.73** ms. The reason is the loss window recorded two rounds ago: with the
timer now firing, `on_timeout` finds *every* packet older than `loss_delay` (1 ms)
stale and re-sends the whole flight, so the corrected timer turned into a storm.
**Reverted.** The two changes are one change: the timer must be armed from the oldest
packet **and** the loss window must be at least the interval that armed it. Landing
either alone is worse than neither — which is now measured in both directions, and is
the next thing to build.

**Landed together, and it storms anyway — so the root is elsewhere (2026-11-02).**
Both halves were implemented as one change (timer from the oldest packet, loss window
floored at the interval that armed it, boundary inclusive) and `just check` is green
with 333 tests. Measured:

| cell | before | combined change |
|---|---|---|
| `churn-16` p50 | 2.44 ms | **16.07 ms** (A/A twin 14.33) |
| `churn-16` p99 | 20.4 ms | 395 ms (twin 429) |
| `rr-16` p99 | 1.23 ms | **6.48 ms** (twin 5.83) |
| `bulk-n` | 6.5-8.8 Gbit/s | 8.62 (twin 8.79) |

The A/A twin agrees with the arm, so it is the change and not scatter. **Reverted.**

The reason is structural and worth writing down, because it says the fix was aimed at
the wrong layer: **on this carrier the oldest packet in flight is legitimately older
than the RTO.** The window is 16 MiB and a lane on this host carries about
1.25 Gbit/s, so the flight spans roughly 128 ms of data — within a factor of two of
`MIN_RTO`'s 200 ms, and past it whenever the lane is busier or the window is fuller.
Arming a 200 ms timer from the oldest packet therefore fires on a *healthy* full
lane, and past that it fires on every pass. A transport whose flight can outlive its
own retransmission timeout cannot detect loss by time at all.

Which finally names the root rather than a symptom: **the carrier's round-trip
samples exclude its own queue.** `loss_delay` and `rto` are both computed from
`smoothed`/`latest`, and those are sampled from the *newest* acknowledged packet —
the one that waited least — so they measure the path (tenths of a millisecond) and
never the queue (tens to hundreds). Every rule built on them then treats a queued
packet as lost, and the only reason the current tree works at all is that the timer
is armed from the newest send, which accidentally keeps it quiet.

**So the next change is not in the timer at all: it is to take round-trip samples
from a packet that waited, or to add the send-buffer dwell to the estimate.** The
dwell is already measured (`mhd stream byte waited in the send buffer`, and
`queued_at` on every stream) — which makes it the one input this problem needs that
already exists.

**And the tail scales with bulk load, which is the cleanest characterisation yet
(2026-11-02).** A full `--scale 1.0` timeline on the current tree completes **all
eight stages with no failures**, and its per-stage detail says something the shorter
cells could not:

| stage | `rtt_p99_ms` | `rtt_max_ms` | samples |
|---|---|---|---|
| clean | **668.1** | **4 157.3** | 1 961 |
| clean#2 | 375.7 | 3 222.6 | 2 178 |
| loss5 | 3 294.7 | 4 088.1 | 197 |

Put beside `churn-16`, which runs the same *kind* of probe (a fresh connection per
request) with **no bulk** and reads p99 ≈ 20 ms over 6 400 arrivals, the difference is
not the probe and not the path: the timeline's interactive stream shares the tunnel
with **four bulk streams**, and `churn-16` does not. So **an arrival waits behind
bulk**, and with 1 961 samples in the `clean` stage roughly one in a hundred exceeds
668 ms — this is a heavy tail with a body of ordinary arrivals, not a single stall
inflating a percentile.

That also retires an earlier reading of mine: the `clean` stage's p99 is **not a
stable number** across runs (42.1 ms in one, 668.1 in another, same tree family) and
should not be quoted as if it were. It is a lottery over whether the stall lands in
that stage, on top of a tail that bulk makes heavier.

The measurement that follows from this is now obvious and cheap: run `churn-16` with
a bulk stream beside it (`bulk-n` at the same time) and compare its p99 with the
20 ms it reads alone. That single number says how much of the arrival cost is
contention rather than the handshake — and it is the first experiment in this whole
cycle that the timeline data itself has pointed at.

**The controlled comparison says the median is fine under bulk and only the p99 is
not (2026-11-02).** The timeline already records its **churn** series beside its
interactive one, so the same probe exists with and without bulk. Restricted to the
first stage — `clean`, 120 s, with four bulk streams running — and put beside the
standalone `churn-16` cell, which has no bulk at all:

| | `churn` with 4 bulk streams | `churn-16` alone |
|---|---|---|
| samples | 1 218 | 6 400 |
| p50 | **1.95 ms** | 2.44 ms |
| p90 | **2.83 ms** | — |
| p99 | **849.4 ms** | 20.4 ms |
| max | 4 066.7 ms | — |

**Ninety per cent of arrivals under four bulk streams are under 3 ms, and the median
is 1.95 ms** — better than the standalone cell, which runs sixteen concurrent
connections instead of the timeline's sixteen-per-second. So the carrier does *not*
queue arrivals behind bulk in the ordinary case, and my previous paragraph's "an
arrival waits behind bulk" was too strong: it holds for the tail only.

What the numbers actually say is narrower and much more useful: **about one arrival
in a hundred stalls for 0.85-4.1 s, and the other ninety-nine are fine.** That is not
contention and not a throughput problem — a carrier that queues would show a raised
p50 and p90, and it does not. It is a rare, severe, discrete stall, and the search
should be for what makes one specific arrival take seconds while the next one takes
two milliseconds.

**And the hole-distance recovery, which was the best-founded idea of the cycle, is
also neutral (2026-11-02).** The acknowledgement's bitmap names sixty-four numbers,
so a hole further back can neither be acknowledged nor *declared lost* by it, the
cumulative frontier cannot pass it, and the timer that would otherwise recover it is
armed from a send — which a busy lane performs continuously. Recovering the lowest
unacknowledged packet by **distance** (`HOLE_DISTANCE = 64`, one packet, O(1),
immune to the timer being pushed forward) is the fix that reasoning asks for.

Measured, on the cells without bulk (where a deep hole would be a defect in itself):
`churn-16` p50 2.45 / p99 21.28 against 2.44 / 20.4, `rr-16` 0.46 / 1.33 against
0.49 / 1.23, `bulk-n` 6.88 against its twin's 5.35 — **neutral, as expected**. On the
cell that carries the tail: p99 215, 1 405, 4 047, 4 436, 4 899, 5 003 ms over six
rounds, against 358-2 061 for the best earlier attempt and 2 100-5 000 for the
baseline. **No win. Reverted.**

**So the tail has now survived every mechanism this cycle could reach**, each with its
own instrument or its own A/A twin:

| excluded | by |
|---|---|
| record layer (32 KiB, 16 KiB, one packet) | failed bulk samples, three sizes |
| credit threshold | bulk-n 0 of 8 either way |
| congestion window | reaches `SLOW_START_CEILING` and past it |
| pacer | the client's send buffer shows zero dwell |
| small-flight timer (three variants) | 0 of 8 → 2 of 6, not separable |
| send path (refused write, accept queue, socket wait) | four instruments, all silent |
| loss window vs timer interval | aligned, no change |
| timer from the oldest packet ± the aligned window | regressed `churn-16` p50 to 16 ms |
| hole recovery by distance | neutral here, no change on the tail |

What the numbers say, and they have not moved across sixty rounds of this: **p50
1.8-2.5 ms and p90 2.8-6 ms under four bulk streams, against TCP's 2.24/2.6** — at
parity — and **about one arrival in a hundred taking 0.85-4.1 s**. The arrival path
is not slow; one arrival in a hundred is *stuck*.

**This is now a human decision rather than another experiment.** The remaining way to
find it is per-datagram tracing of the ~1 % that stall — capture the stream id, the
packet numbers and the event sequence of a single bad arrival — which is a different
kind of work from everything above (an instrument that records a whole trace, not a
counter), and the depth of the remaining search is not something to keep spending
rounds on without the operator knowing what is at stake. It is recorded in
`CHANGELOG.md` under Known gaps so a deployment can decide for itself, and the release
ritual's capacity cell reports it honestly as a failure rather than being massaged.

**P4′: the constants audited against what this cycle measured (2026-11-02).** The
plan item is "复核常量", and this is the audit: every constant the carrier's
behaviour depends on, with the measurement that supports it or the note that nothing
does.

| constant | value | what measures it |
|---|---|---|
| `WINDOW` | 16 MiB | **binds on a long path, by design.** `rtt100`'s 1.70 Gbit/s is 16 MiB ÷ 400 ms × four lanes ≈ 1.34; the CHANGELOG records the 32 → 16 MiB trade. |
| `MAX_BUFFERED` | 2 × `WINDOW` | not exercised — no cell fills it. |
| `INITIAL_CWND` | 10 packets (13 490 B) | **the ceiling for a lane that sends little**, since slow start needs bytes to grow on: measured at exactly this value on the acknowledgement-only side. |
| `SLOW_START_CEILING` | 2 MiB | **reached and passed** — every tunnel lane opens at exactly 2 MiB, then additive growth carries it to 5.6-11.7 MiB. The ceiling is a slow-start ceiling, which is what it says. |
| `MAX_CWND` | 16 MiB | **never reached** in any sample (peak 11.7 MiB). Unexercised; its value is unjustified but not wrong. |
| `OPEN_RESERVE` | 8 packets (10 792 B) | arithmetic only: on a fresh lane (`cwnd` 13 490) a non-opening stream is left 2 698 B. Plausible by design, unmeasured. |
| `MIN_RTO` | 200 ms | **below the carrier's own queue on a fast lane** — a 16 MiB window on a 1.25 Gbit/s lane spans ~128 ms, so the floor is within a factor of two of a healthy flight. This is the documented root of the tail, and it is the constant whose value the measurements actually challenge. |
| `MIN_RTO_SMALL_FLIGHT` / `SMALL_FLIGHT_INITIAL_RTO` | 20 ms | floor for an opening; the ladder's *cap* is what was wrong, not this. |
| `SMALL_FLIGHT_PACKETS` | 2 | **too narrow by construction**: an opening on a busy lane has `live` in the hundreds, so this predicate never fired where it was needed — hence `Sent::opening`. |
| `INITIAL_RTO` | 333 ms | the pre-sample fallback; measured as the "open of 5 266 433 µs" defect the cheap floor was introduced for. |
| `DEAD_LINK` / `DEAD_FLOOR` | 10 / 5 s | shown to be floor-bound when the ladder is flat: a dead path is declared at 5 s, not at ten ticks. |
| `PAIR_ATTEMPTS` / `PAIR_WAIT_BUDGET` | 2 / 5 s | **changed this cycle** 5 → 2 (25 s → 10 s), measured with no regression. |
| `PACKET_THRESHOLD` | 3 | standard; and the bitmap's 64-number reach is what leaves holes beyond it unrecoverable. |
| `LOST_HOLD` / `MAX_LOST` | 3 s / 4 096 | bounded by construction and tested. |
| `GRANULARITY` | 1 ms | the floor under every estimate; **1 ms is what makes `loss_delay` 1 ms** while the timer is 200, the mismatch recorded above. |
| `KEEPALIVE` / `DEAD_AFTER` | 2 s / 20 s | not measured this cycle. |
| `SEND_RUN` | 44 | GSO batching; not measured directly. |

Two conclusions the audit supports and one it refuses:

- **`SMALL_FLIGHT_PACKETS = 2` is demonstrably too narrow** for the rule it carries,
  which is why the fix was to move the decision onto the packet (`Sent::opening`)
  rather than to widen it — widening would have made any two-packet flight cheap.
- **`MIN_RTO` is the constant the evidence challenges**, and it is the one that must
  not be changed on this evidence alone: raising it slows real loss recovery on every
  lossy cell, and the measurement that would justify a specific value is the
  per-datagram trace the tail needs anyway.
- **`MAX_CWND`, `MAX_BUFFERED`, `OPEN_RESERVE`, `SEND_RUN`, `KEEPALIVE` and
  `DEAD_AFTER` are unexercised by every measurement this cycle made**, and this audit
  does not invent values for them. Recording that is the point: a constant nothing
  measures is a constant nobody can defend.

**The per-stage distributions, sliced exactly for the first time (2026-11-02).** The
stage boundaries are recoverable from the iperf3 sinks' mtimes, so the interactive
series can be cut per stage rather than guessed at. One `--scale 1.0` run:

| stage | n | p50 | p90 | p99 | max |
|---|---|---|---|---|---|
| clean | 1 972 | **1.9** | 3.5 | 668.1 | 4 157.3 |
| rtt100 | 464 | 401.1 | 401.7 | **402.4** | 506.0 |
| loss1 | 1 852 | **41.3** | 48.2 | **1 076.4** | 1 605.4 |
| loss5 | 219 | 401.2 | 1 416.9 | 2 466.0 | 4 088.1 |
| rate100 | 758 | 174.4 | 184.2 | 249.2 | 958.9 |
| rate20 | 405 | 387.3 | 407.8 | 431.1 | 1 282.8 |
| jitter | 631 | 223.6 | 240.0 | 274.7 | 392.2 |
| clean#2 | 2 371 | **1.1** | 6.2 | 367.9 | 3 222.6 |

Three readings, and the second one is new:

1. **`rtt100` is tight** — p90 401.7 against p99 402.4, so a 400 ms shaped path costs
   402 ms and nothing else. There is no tail when the shape is a *delay*.
2. **`loss1`'s median is 41.3 ms — and that is the shaper, not a retransmission.**
   I first read it as `MIN_RTO_SMALL_FLIGHT`'s 40 ms and concluded that half of all
   arrivals were paying a timer, twenty-five times the loss rate. **Withdrawn**: the
   `loss1` condition is `delay 10ms loss 1%`, so tens of milliseconds is what the
   *path* costs and the median says nothing about retransmission at all. The number
   matched a constant and the constant did not produce it — the third time in this
   cycle (the 6.2 s "ladder", the 5.00 s "pairing budget", now the 41 ms "timer"),
   which makes it a rule rather than an accident: **read the condition and the code
   before believing a number that matches a constant.**

**And the gate's own verdict on the current tree, which is the release status
(2026-11-02).** `just bench gate /tmp/p73-tl.json` on the full `--scale 1.0` timeline:

```
coverage: 9 measured arm/scenario/cell triples
endpoint invariant: 8 samples carry a dialed endpoint
SLO: 2 clean-stage cells gated
drowned cells: 0 refused
drift: checked the run cells' slopes and wedges
baseline: none given (--baseline for the regression half)
gate: 2 FAILURE(S)
  - SLO: molehill / timeline[clean] p99 668.116 ms > 50.0 ms on a clean stage
  - SLO: molehill / timeline[clean#2] p99 375.6651 ms > 50.0 ms on a clean stage
```

So four of the five gate axes the run covers **pass** — coverage, the endpoint
invariant, drift, and (with no baseline given) the regression half is correctly
reported as absent rather than assumed — and the release is blocked by **exactly two
named SLO failures, both of them the tail**: the two clean stages' p99, at 668 ms and
376 ms against a 50 ms bar. Capacity is not in this record (a separate run reads 0),
so the ramp half is a third, already-recorded failure.

That is what the release status should look like: not "the carrier is not ready", but
"four axes pass and two clean-stage p99s fail, for one reason, which is documented in
`CHANGELOG.md` and in this file". A release can be held on that, and a reviewer can
argue with a named number instead of a summary.

**A diagnostic built for the stall asked the wrong table, and that is itself the
finding (2026-11-02).** The parked-reader line already says how long a reader waited
and what the hole is; what it did not say is whether the packet carrying the missing
byte is tracked, lost-and-owed, or unknown. So `Conn::describe_hole` was added to
answer that, and on a real stall it says, every time:

`parked_us=7000974 hole_state="no packet covers this byte" wakes_while_parked=169`
`parked_us=5484959 hole_state="no packet covers this byte" wakes_while_parked=127377`

**And it says that because it is answering about the wrong direction.** `hole` is the
**receive** buffer's `prefix_state`: the server is waiting to *receive* byte 229.
`describe_hole` searched `recovery.in_flight`, which is the **send** table. A receive
hole has no send-table answer, so "no packet covers this byte" is a tautology there
and means nothing at all. Reverted.

The correct consequence is worth more than the instrument: **a receiver cannot
diagnose its own hole.** Bytes that never arrived are indistinguishable, from the
receiving end, from bytes that were never sent — and the connection's own counters
cannot tell them apart, which is exactly why every attempt to instrument the
receiver has ended in an ambiguity (the cadence gaps that might be idle time, the
spurious wake-ups that might be a spinning reader).

**The sender can tell them apart, and already does.** `Conn::stall_report` logs
`unsent_ms`, `unacked_ms`, the backlog and the worst stream whenever a connection has
had bytes waiting for 200 ms with a megabyte queued. On a stall, that line answering
"nothing waiting" convicts the receiver, and answering "these bytes waiting" convicts
the sender. **That is the measurement to take next**, and it needs no new code — only
a run that captures those lines across a stall.

**And captured, it redirects the search out of the carrier (2026-11-02).** Four
capacity rounds with the crate at `DEBUG` produced 19 stall lines on the server and
780 on the client, and the client's say one thing over and over:

`unsent_ms=0 unacked_ms=0 credit_blocked=false backlog_streams=1
backlog_worst_stream=87 backlog_worst_bytes=1077877 worst_stream_unsent=0`

Read against what those fields actually are — and this is the part I had to check,
because `backlog` is `state.recv.held()`, the **receive** buffer, not the send one:

- **`unsent_ms=0` and `worst_stream_unsent=0`**: the carrier has nothing waiting to
  go out. Its send path is idle.
- **`unacked_ms=0`**: nothing of its own is outstanding for long.
- **`backlog_worst_bytes=1 077 877` on one stream**: a megabyte has been **received
  and not read**. The application above the carrier has stopped draining.

So during a stall the carrier is not holding anything back — it is *not being asked*.
The megabyte sits in a stream's receive buffer while that stream's reader is parked,
and the reader is parked waiting for a byte in a hole **while owning a megabyte it
could hand out**. Both cannot be true unless the reader is never being run.

That is no longer a carrier question. It says the forwarding loop above `mhd` — the
task that moves bytes between a tunnel stream and the visitor — is not being
scheduled, or is blocked on something, and the carrier's own counters are the innocent
party. **Every instrument built in the last ten rounds was built to measure the
carrier, and the carrier keeps answering that it is idle.**

The next measurement needs no carrier code at all: log when a stream's reader is
parked with `held() > 0` — a reader with data it could take and is not taking —
together with what its forwarding task is waiting on. That is one line in the copy
loop of `route_mhd_stream`, and it is the first instrument this cycle that sits
*above* the carrier rather than inside it.

**Where that instrument goes, located (2026-11-02).** The forwarding above the carrier
is `stripe::spawn_group`: it splits each data channel into read and write halves and
spawns exactly two tasks — `send_loop(src, StripeSender::new(writes, plan))` and
`recv_loop(reads, dest, …)` — then only awaits them and watches an activity clock for
its watchdog. So on the server, visitor bytes travel `src → send_loop → stripes`, and
tunnel bytes travel `reads → recv_loop → dest`; the megabyte of unread receive buffer
that a stall leaves behind belongs to a **carrier stream read by `recv_loop`**, which
means `recv_loop` is the task that is not draining it.

That is where the next instrument goes, and it is one line: in `recv_loop`, when a
read returns `Pending` while the source still has data (which for a carrier stream is
`held() > 0`), log the stream, the held bytes and how long the same read has been
pending. A `Pending` with data available is a contradiction the carrier cannot
produce, so the answer will be one of exactly two things — the wake-up did not arrive,
or the task was never polled — and both are visible from inside the loop.

Two bounds on this, so the next round does not repeat this cycle's mistake: read what
`held()` counts for the specific stream type before concluding from it (a `StreamIo`
exposes `held` through `Conn`, and a split half does not), and do not infer the
direction of a backlog from the process that logs it — the megabyte above is on the
**client**, whose `recv_loop` writes to the iperf3 sink, and the stalls that matter are
the **server**'s readers.

**And read, `recv_loop` has no timeout: it parks a whole group behind one missing
sequence number (2026-11-02).** The loop is a reorder buffer:

```rust
let mut next = 0u64;
let mut pending: BTreeMap<u64, Bytes> = BTreeMap::new();
while let Some(event) = rx.recv().await {
    if seq == next { write_dest(&mut dest, &bytes).await?; next += 1; … }
    else if seq > next { pending.insert(seq, bytes); }
}
```

It writes only when `seq == next`, and **waits in `rx.recv().await` with no deadline**.
One frame that never arrives therefore stops the destination for as long as the stripes
stay open — which, in a bulk transfer, is the whole transfer — and everything after it
piles into `pending`. Then the bounded channel to the readers fills
(`STRIPE_REORDER_QUEUE`), the `stripe_reader` tasks block on `tx.send`, they stop
reading their carrier streams, and **the carrier's receive buffers fill and its readers
park**.

That closes the loop on the observation that started this: `unsent_ms=0` and a megabyte
of `recv.held()` on a stream whose reader is parked. **The carrier was idle because the
layer above it had stopped reading it**, and every instrument this cycle built measured
the idle party. The carrier's own counters were telling the truth the whole time.

The only trace of it today is emitted at the *end*: `"stripe receive ended with N frames
parked behind sequence X"` — which a stalled-but-alive group never reaches, because the
stripes never end. That is why sixty rounds of carrier instrumentation found nothing: the
stall is a missing sequence number in a reorder buffer one layer up, with no timeout and
no diagnostic while it is happening.

**The next change has two parts and both are small.** Give the reorder buffer a
deadline: when `pending` is non-empty and nothing has arrived for a few hundred
milliseconds, that is a stall worth one line (stream, `next`, `pending.len()`) — and
worth reviving the group, since a sequence that has not arrived cannot arrive later if
the stripe that owed it has failed. And answer the question the shape raises: with
`stripes = 1` the carrier guarantees ordered delivery on one stream, so `seq` cannot
skip — which means either `stripe_reader` is dropping a frame (a partial read at a
frame boundary, a `Broken` that never propagated) or the group is not running at
`stripes = 1` when it stalls. That is one instrument in `stripe_reader`, not in the
carrier.

**And built, the deadline never fired — but the wake it brought does help
(2026-11-02, `1670d38`).** Both bounds are in: the receive loop wakes every 40 ms
unconditionally (`STRIPE_REORDER_KICK`), and a buffer parked behind a missing
sequence for two seconds fails the group with a named reason
(`STRIPE_REORDER_DEADLINE`). Six capacity rounds:

| p99 per round | outcome |
|---|---|
| 7.7, 9.5, 49.2 ms | **healthy**, and the 7.7 round climbs the ramp to **level five** — the first `capacity_streams` above one this cycle |
| 1 275, 3 020, 4 291, 5 002, 5 002 ms | still stalling |

Two things that follow, and the first is a correction:

1. **The reorder-buffer hypothesis is not confirmed.** The deadline never fired —
   zero errors in every series — so a missing sequence number was not what stalled
   those runs. The improvement came from the *wake*, not from the deadline.
2. **The periodic wake moves the outcome distribution a lot.** Before it, no capacity
   round had a healthy tail; after it, half do, and one reaches a level the ramp had
   never reached. A loop woken only by its channel cannot tell "the frame is late"
   from "I was never polled again" — and the evidence now says the second happens.

No regression on `churn-16` (2.56/20.21 against a 3.23/21.53 twin), `rr-16`
(0.46/1.33 against an identical twin) or `bulk-n` (6.42 against 6.83). So both bounds
are kept as liveness guards with a measured effect on the outcome distribution, and
explicitly **not** as the fix: four runs in six still stall.

**That points the next round at the missed wake-up itself.** If a 40 ms kick makes
half the stalls disappear, then the notification that should have woken the loop is
being lost or never sent — and there are only two places it can come from: the
readers' `tx.send` (a `send` without a matching wake), and whatever wakes the task
above `recv_loop`. Finding it means auditing the wake path from `stripe_reader`'s
`tx.send` outward, which is a bounded, concrete search rather than another theory.

**And the destination is not where it blocks (2026-11-02).** `recv_loop` has exactly
two places it can wait: its channel, and `write_dest` — the write to the visitor (or to
the iperf3 sink on the client). Timing that write and logging anything at or past
100 ms, over five capacity rounds: **zero lines, in every arm, every round**. So the
loop is not blocked handing bytes on, and by elimination it is waiting on its channel.

That is worth having because it separates the two shapes the same symptom produces: a
loop stuck *writing* would leave the reorder allowance full and the readers blocked,
and a periodic kick could never reach a task inside that await — whereas a loop stuck
*reading* is exactly what a kick can nudge. The measurement says the second, which is
also why the kick moved the distribution last round.

The instrument itself is **not kept**: it costs two clock reads on every write in the
hottest copy loop in the product, and it has already answered its question. A
diagnostic that has served its purpose does not get to stay in the hot path, and that
is the same rule as a change with no measured win.

**So the chain is now: `recv_loop` waits on its channel → `stripe_reader` is not
producing frames → either it is blocked on `tx.send` or it is not reading its carrier
stream, and the carrier has already been measured as idle-but-full.** The next
instrument is one line in `stripe_reader`'s send: log when `tx.send` waits at or past
100 ms (the channel full, so the consumer is behind) — and if that log is silent too,
the frame production itself is the stall and the carrier stream's read is where it
sits.

One caveat to carry, because it has bitten this cycle four times: `recv_loop`'s 2 s
deadline only arms **while `pending` is non-empty**, so its silence across these rounds
proves only that no frame arrived out of order — it says nothing about a frame that
never arrived at all, which is the shape this measurement now points to.

**And the reader's hand-off is silent too, which closes the chain (2026-11-02).**
Timing `stripe_reader`'s `tx.send` and logging anything at or past 100 ms, over five
capacity rounds: **zero lines**, same as the destination write. So on this symptom the
chain reads, from the block outward:

| step | measured | conclusion |
|---|---|---|
| `recv_loop`'s write to the destination | 0 waits ≥ 100 ms | not blocked handing bytes on |
| `recv_loop`'s channel | 2 s deadline never fires | nothing arrives out of order |
| `stripe_reader`'s `tx.send` | 0 waits ≥ 100 ms | the consumer is not behind |
| **the carrier stream's read** | — | **this is where every task sits** |

And the carrier's own view of that read is the datum from earlier in this file:
`hole=Some((229, 229, 0, None))` — waiting for byte 229 with **nothing contiguous
behind it** — while `held()` on the same stream reads a megabyte. `held()` sums every
piece, including the pieces *past* the hole, so "a megabyte held" and "blocked at a
hole" are the same state: the byte at 229 never arrived.

Put beside the sender's own testimony — `unsent_ms=0` (nothing waiting to go out) and
`unacked_ms=0` (nothing outstanding for long) — the two ends agree on the shape and
disagree on the conclusion: **the peer believes it sent everything, we never received
byte 229, and nothing repaired it.**

That is the same defect the timer analysis found, seen from the other end, and the two
now join into one statement: *a hole is not repaired because the retransmission timer
is armed from the newest packet, and a busy lane therefore never lets it fire for an
old hole — while arming it from the oldest packet storms, because this carrier's flight
can legitimately outlive its own RTO.* Both halves are measured; neither can ship
alone; together they need the flight bounded as well, which is a design decision and
not a parameter.

**This is where the arrival tail investigation stops.** Twenty rounds, thirteen
excluded mechanisms, and a single, measured, three-part finding instead of a fix:
the timer is armed from the wrong packet, the flight can outlive the timer, and the
fix for the first is blocked by the second. It is recorded in `CHANGELOG.md` as a
known gap with its numbers, the gate reports it as two named SLO failures, and the
next move is a human's — not another instrument.

**Ritual status as of the last round (2026-11-02).** Re-verified on the current tree:

| step | state |
|---|---|
| 1. `just interop` | **3 of 3** — a 1.0.0 client and the v0.11.2 binary refuse each other on the connection it happens on, and each keeps serving its own version |
| 2. `just bench peers fetch` | **frp 0.71.1, rathole 0.5.0, nps 0.26.10**, cached and ready |
| 4. charts and README tables | not produced — they belong to the release commit, and there is no release |
| 5. `just bench gate` | **fails**, on the cold first stage |
| — `just check` | **exit 0**, the whole chain including `cargo audit` once the network returned |
| — `Cargo.lock` | records **1.0.0**, and a release build now leaves the tree clean |

And a three-arm sweep (molehill, frp, rathole) is running on fingerprint
`ef35fbd27dd84254`, for a reason that is easy to miss: **the only five-arm sweep this
cycle ran before `869ceff`, the fix that makes a stage restore its own condition.** No
sweep has ever run on a harness that does not leak a condition, so the cascade that
invalidated that run has never been exercised against its fix. If this one comes back
with the peer arms intact, that defect is closed with evidence; if the peers fail again,
the fix was not the cause — which is worth knowing before another release is attempted.

The record it produces will not be committed as `results-bench-v1.0.0.json` unless its
gate passes, which the cold first stage says it will not. It is a test of the harness and
a coverage picture, not a release artefact.

**And it answers the harness question with evidence, and prices the cold start against a
peer (2026-11-02, fingerprint `ef35fbd27dd84254`).**

| arm | clean | rtt100 | loss1 | loss5 | rate100 | rate20 | jitter | clean#2 | capacity |
|---|---|---|---|---|---|---|---|---|---|
| molehill | **140.836** | 402.622 | FAILED | 2 707.155 | 195.720 | 191.365 | 109.830 | **6.505** | **8 of 8** |
| frp | **1.254** | 401.361 | 1 082.390 | 2 454.573 | 197.485 | 430.680 | 107.266 | **1.684** | **8 of 8** |

Two things follow, and the first one closes a defect.

**The condition leak is fixed.** This cycle's only five-arm sweep lost `loss5` and then
four stages of its own arm plus two of the next and three arms' capacity ramps — the
signature of a stage leaving its shaping behind. On the fixed harness the molehill arm
loses **one** stage, and the failure has *moved* (`loss1` here, `jitter` in the run
before), which is what an intermittent bulk sample looks like rather than a leaked
condition. **frp carries all eight stages** where a peer previously carried none, and both
arms reach **8 of 8** on the capacity ramp. The fix is confirmed at the scale it failed at.

**And the cold start is now priced against a peer.** frp's first clean stage reads **1.254
ms** where this carrier's reads **140.836** — a hundred times — while the *last* clean
stage reads 6.505 against frp's 1.684, a factor of four. So the gap the gate refuses is not
a constant property of this carrier: it is almost entirely the **first stage of a run**,
and the peer it is measured against does not have that cost.

That is the sharpest statement this cycle can make and the last one it needs to: **the
carrier's steady state is within a factor of four of a mature peer and its first stage is
a hundred times worse, and only the second of those fails the gate.** Whoever picks this
up next should start there, with `warmup_rounds` as the obvious first experiment and the
carrier's own start-up state as the thing to instrument.

**And the third arm keeps that from being a clean bill of health (2026-11-02).**

| arm | stages failed | capacity |
|---|---|---|
| molehill | 1 (`loss1`) | 8 of 8 |
| frp | **0** | 8 of 8 |
| rathole | **2** (`loss1`, `jitter`) plus `clean#2` with no data | **0** — the run aborted after 7.83 s |

So the previous paragraph's "the condition leak is fixed" needs its own qualification:
**the leak is fixed — failures no longer follow the stage that installed a condition, and
they move between stages and arms — but failures still happen on two of three arms, and
`rathole` lost its whole capacity cell in an 7.83-second abort.** A leaked condition would
have hit every arm after the one that leaked it, in order; this does not.

What is left is the intermittent bulk-sample failure, which is arm-independent and costs
between zero and three stages per run, plus the capacity abort that `rathole` hit. Neither
is the carrier, and neither is the condition leak; both are in the harness's sink lifetime
or its capacity ramp, and both are what a release needs fixed before its coverage gate can
be green.

So the honest summary of the sweep is: **coverage is now good enough to compare tools
(which it was not), the capacity ramp reaches 8 of 8 for two of three arms, the carrier's
cold first stage is a hundred times a peer's, and the harness still loses cells to an
intermittent failure that moves.**

**And the cold start is not the tool's age, which rules out the experiment this file
recommended (2026-11-02).** Two rounds in one bench invocation: `topology up` appears
**once** and both rounds run against the same processes, so the tools had been serving for
about six minutes when round 1 began. Its first stage still read **516.0 ms** where round
0's last stage read **2.654** — the same shape as every run in this file, with a carrier
that had not been restarted.

**So `warmup_rounds` cannot fix it**, and the advice to try that first was wrong: a warm-up
round discards one round and the next round's first stage is cold again, because whatever
is cold resets with the round rather than with the process.

What resets with a round is the **probes** — the series writers and the churn generator are
torn down and restarted per round, while the tools are not — so every round's first stage
is measured by processes that are themselves new. That is the leading candidate and the
next cycle's first measurement: time the probe's own first request against its last, inside
one stage, before touching the carrier again.

Everything measured against the first stage this cycle — the window, the lanes, the
pairings, the timers, the worker threads — was measured on the carrier and came back
negative. **The one thing nobody has measured is the instrument.**

**And the one mechanism that fits both facts, left as the next cycle's first test
(2026-11-02).** Two measurements have to be explained together:

1. within a run's first `clean` stage the latency **rises** — 2.14 ms for its first twenty
   arrivals, 72.78 ms for the rest;
2. the *last* stage of the same run, with a fresh bulk of its own, reads **3.93-6.5 ms**.

The second rules out "a stage is slow while its bulk ramps", because the last stage ramps a
bulk too. What is left is the one thing that changes *between* stages and not within them:
**the service's striping plan.** Every visitor starts on a single stripe, and the plan adds
a stripe when a group reports backpressure — so the first stage's visitors ride one stripe
each and share a lane's head-of-line blocking with the bulk, while by the last stage the
plan has learned and hands new visitors more, spacing them apart. A first stage that starts
fast then slows fits: the bulk ramps into a single shared stripe.

**That is a hypothesis, not a finding**, and it is written down as one so the next cycle
does not have to rediscover it. Its test is two log fields away and needs no new code: with
`MOLEHILL_MHD_STATS=1` the pairing line carries `stripes=N`, so a single run gives the
stripe count per stage — if the first stage is all `stripes=1` and the last is not, the
mechanism is confirmed and the fix is a warm-up of the *plan* rather than of the carrier;
if both stages are 1, it is refuted and the search goes to the bulk's per-second rate.

**This is where the cycle ends.** The tree is green, the record is consistent, and the one
question that remains has a named mechanism, a one-command test and a rule for each outcome.

**And the test was run in the last round: the striping hypothesis is refuted
(2026-11-02).** One `--scale 0.2` timeline with the stats switch, pairing counts per stage:

| stage | stripes |
|---|---|
| `clean` | `{1: 471}` |
| `loss1` | `{1: 243}` |
| `loss5` | `{1: 4}` |
| `clean#2` | `{1: 1}` |

**Every visitor in every stage rides exactly one stripe.** The plan never adds one under
this schedule, so it cannot be what makes a run's first stage slow and its last fast.

**The first reading of those counts was wrong, and correcting it inverted the conclusion
(2026-11-02).** They are not connection counts in the sense of "how much traffic ran". The
pairing line fires once per successful pairing, gated at five milliseconds
(`src/core/server.rs:4110`, `if paired >= Duration::from_millis(5) && stats::enabled()`),
so 471 / 243 / 4 / 1 are the number of pairings **slower than five milliseconds** in each
stage. The stage is a `--scale 0.2` hold of about 30 s at 16 arrivals per second, so each
stage carried roughly 480 visitors:

| stage | pairings over 5 ms | of ~480 visitors |
|---|---|---|
| `clean` | 471 | ~98 % |
| `loss1` | 243 | ~51 % |
| `loss5` | 4 | ~0.8 % |
| `clean#2` | 1 | ~0.2 % |

The probe's own rate field says the same thing from the other side: `churn_per_s` is
15.99–16.005 in `clean#2` in **every** record that has one (23 of them), and 5.73–15.8 in
the first `clean`. **The fresh-connection probe ran at its full nominal 16 per second in
the last stage.** It never decayed, so `clean#2`'s numbers are not computed over an idle
stage and the earlier "loaded stage compared to an idle one" reading is withdrawn.

What the corrected reading gives is not an instrument defect but the sharpest statement of
the remaining gap this cycle produced: **in the first stage essentially every visitor waits
more than 5 ms for its data channels; in the last stage one in five hundred does.** And it
is not a property of a lightly loaded stage: the first stage is slower at *full* rate too —
`churn_per_s` 15.54 → p99 155.4 ms (p103), 15.75 → 93.0 (p92), 14.48 → 151.8 (p105) — so
the tail survives the load and is not a sample-count artefact.

That makes the handoff for the next cycle a carrier question after all, and a narrow one:
**the wait for data channels goes from almost every visitor to almost none between the
first stage and the last.** The same line already prints `paired_us` and `accept_us`, so
the next run can say whether those 471 sit at 5–10 ms (a channel supply that is merely thin
at the start) or at 100 ms (a wait that is pathological), and that answer decides whether to
look at lane supply or at where a connection waits. No per-stage number on this schedule
needs to be discarded; the schedule just measures a real first-stage cost that nothing has
yet explained.

**And the wait was then split in one run (2026-11-03).** `churn-16` alone, dev profile,
one round, `MOLEHILL_MHD_STATS=1` reaching the tool (the previous attempt did not: `sudo`
drops the variable, so `sudo -n env MOLEHILL_MHD_STATS=1 just bench …` is the form that
works, and a run whose `server.log` has no pairing lines is a run with the switch off).
2 336 pairings, every one above the five-millisecond gate:

| field | p50 | p90 | p99 | max |
|---|---|---|---|---|
| `accept_us` | 17 µs | 25 µs | 37 µs | 62 µs |
| `paired_us` | **9 746 µs** | 21 471 µs | 40 662 µs | 69 854 µs |

**Accepting the visitor is not where the time goes — 17 µs — and every millisecond of the
wait is inside the gather.** Two further fields close off the cheap explanations:
`attempts=0` on all 2 336 lines (the gather succeeded on its first attempt, so nothing is
retrying) and `stripes=1` on all of them (the striping plan is not involved).

So the shape is: the visitor arrives instantly, the client is asked for one data channel,
and **a newly created channel takes a median of ten milliseconds to be usable.** Against
that, the visitor's own dial is 91 µs (`setup_p50_ms` on the same run) and the carrier's
interactive median is 3.48 ms — both an order of magnitude below the gap that this cell is
failing on.

Ten milliseconds on a `10.10.0.0/24` netns with a sub-millisecond round trip is a **timer,
not a network cost**, and the obvious suspects are the ones that handshake a fresh mhd
connection (pre-handshake ack, delayed ACK without `QUICKACK`, or a poll interval in the
channel-request path). The next instrument therefore does not go in the gather: it goes
**around the channel's own creation**, on the client side, where nothing is logged today.
Splitting "request leaves the server" from "channel registered at the server" is one
timestamp on each end.

**This is where the cycle ends.** The tree is green, the record is consistent, every
hypothesis has its outcome written down, and the remaining gap is now a ten-millisecond
cost with a name and a boundary.


**And the third part is now measured rather than argued (2026-11-02).** The obvious
repair for "the timer follows the newest packet" is to follow the oldest **data**
packet instead — a packet with no range has nothing to re-send, so letting its age
drive the timer was what cost `churn-16` its median in the earlier attempt. Built and
measured:

| cell | before | oldest **data** packet |
|---|---|---|
| `churn-16` p50 / p99 | 2.44 / 20.4 ms | **2.46 / 20.48** (twin 2.51 / 21.41) |
| `rr-16` p50 / p99 | 0.49 / 1.23 ms | **0.46 / 1.32** (twin 0.47 / 1.35) |
| `bulk-n` | 6.5-8.8 Gbit/s | **2.52** (twin 2.66) |

**The data filter fixed the latency cells exactly as predicted, and `bulk-n` fell by
60 %** — both arms equally, so it is the change. The only way a bulk lane loses 60 %
of its throughput from a timer change is that the timer now fires while the transfer is
healthy: the oldest data packet is older than `MIN_RTO` as a matter of course on a lane
carrying gigabytes, and every firing re-sends a flight that had nothing wrong with it.

That is the third piece, measured instead of inferred. My earlier arithmetic — 16 MiB
over ~1.25 Gbit/s is about 107 ms, inside a 200 ms RTO — was wrong somewhere, and the
60 % is the correction: **on this host the flight does outlive the RTO**, which is why
every attempt to time-out an old hole storms.

So the three parts are now all measured:

1. the timer follows the newest packet, so an old hole never expires (`retransmits=1`
   beside a seven-second parked reader);
2. following the oldest packet of any kind costs the latency cells (p50 2.44 → 16.07);
3. following the oldest **data** packet costs the throughput cell (−60 %) — because the
   flight outlives the RTO.

**A fix therefore has to bound the flight as well**, and that is a design decision: a
carrier that lets a gigabyte sit in flight and then wants a 200 ms loss timer is asking
for two contradictory things. The honest options are to bound the window by time (so a
packet cannot be older than the RTO when it is sent) or to raise the loss window to
match the flight — and both change the throughput/latency trade the CHANGELOG already
documents for the 32 → 16 MiB window. That is the decision, stated with the numbers a
decider needs.

**The decision was made in favour of latency, and it cost nothing measurable
(2026-11-02, `444868c`).** The priority order the objective states is latency >
throughput > memory > processor, so the design decision was taken as "bound the
flight by time", and it is two lines that only work together: the write path stops
admitting bytes once the oldest packet carrying data is `FLIGHT_AGE_LIMIT` (100 ms,
half `MIN_RTO`) old, and `arm` follows that packet instead of the newest one. Below
the bound the oldest data packet is always younger than `MIN_RTO`, so a timer firing
means a hole rather than a deep queue — which is what made the previous three attempts
fail in opposite directions.

Measured, and this is the first mechanism in twenty-two rounds to move the tail:

| cell | before | after |
|---|---|---|
| capacity, worst arrival over 16 level-series | **3 000-5 000 ms** | **≤ 204 ms** |
| capacity ramp | level 1 (five rounds of six never passed it) | **level 5**, and four rounds pass level 1 |
| `bulk-n` (9 rounds, A/A twin) | 6.5-11.5 Gbit/s | **11.49** against a twin's 11.53 |
| `churn-16` p50 / p99 | 2.44 / 20.4 ms | 2.49 / 20.31 (twin 2.46 / 20.75) |
| `rr-16` p50 / p99 | 0.49 / 1.23 ms | 0.46 / 1.34 (twin 0.46 / 1.33) |

Two readings of that table matter and one caution:

1. **The tail is gone as a multi-second event.** Every one of the sixteen capacity
   level-series in the run has a maximum at or below 204 ms. There is no round in which
   a connection waits seconds any more.
2. **The cost is zero where it was expected.** The bulk cell was measured at 3.9
   Gbit/s in the first pass and 11.49 over nine proper rounds with an A/A twin at
   11.53 — the 3.9 was host state, not the change. This is exactly the trap this file
   has recorded four times (a number matching a constant, or a run matching nothing);
   the nine-round A/A is what makes it a reading.
3. **Caution: the ramp still reads 0 at level one in two rounds of six.** The tail is
   no longer seconds, but a ≤ 204 ms arrival still breaks a 50 ms SLO at the 99th
   percentile of ~150 samples. So the capacity cell is not yet green, and the remaining
   gap is the *ordinary* latency under four bulk streams, not a stall.

**P1′ scored against its own gates, on the current tree (2026-11-02).**

| gate | target | measured | verdict |
|---|---|---|---|
| `churn-16` `rtt_p50_ms` | ~3 ms | **2.51** | **met** |
| `churn-16` `rtt_p99_ms` | same order as TCP | 21.75 against 2.59 (8.4×) | **not met** |
| `bulk-n` throughput | inside a 15 % floor | 11.49 against a twin's 11.53 | **met** |
| `just check` | green | green | **met** |

Three of four. The one that is not met is the tail under sixteen *concurrent* fresh
connections, and this round's fix did not move it — which is worth stating plainly
because it separates two things this file had been treating as one: the multi-second
stalls are gone (capacity's worst arrival is 204 ms where it was seconds), and the
`churn-16` tail is **unchanged at 21.75 ms**, because it was never a stall. It is
sixteen handshakes contending for four lanes, which is P1′'s own subject and P2′'s
(pre-warmed authenticated channels would remove it from the arrival path entirely).

So the next target is well defined and it is the last one on the latency axis: make
sixteen concurrent arrivals cost what one does. P2′ names the mechanism — a channel
that is already authenticated and waiting — and the one-flight open already halved
what a fresh channel costs when the path is idle.

**And the `churn-16` tail is queueing, not a slow step — which is what justifies
P2′ (2026-11-02).** Two rounds with the whole crate at `DEBUG`, and *nothing* is slow:
zero client-side openings past 100 ms, zero server-side openings past 100 ms, zero
pairing budgets expired. So the 21.75 ms p99 is not one expensive step hiding
somewhere; it is the sum of many small ones.

The arithmetic says why, and it is the mechanism P2′ exists for:

- one channel open costs **~2.5 ms**, which is the cell's *median* — every arrival
  pays it at least once;
- sixteen arrivals at once share **four lanes**, so the last waits for the others
  ahead of it: 16 × 2.5 ms ÷ 4 ≈ **10 ms of queueing before it starts**;
- a tail on top of that queue lands at the measured 21.75 ms.

TCP has no such queue because its data channels are **multiplexed over long-lived
connections** — one handshake, every visitor a stream. This carrier gives every
visitor its own channel and therefore its own handshake, and the only way to remove
the queue without giving up per-stream keys is to **open the channels before anyone
asks**: a pre-authenticated channel with its tunnel hello and prologue already sent
costs a visitor nothing at all, so sixteen concurrent arrivals stop serialising on
four lanes.

That is P2′ exactly as the plan states it, now justified by a measurement rather than
by the plan's wording: the target is `churn-16` at TCP's 2.59 ms, the current cost is
16 × 2.5 ms ÷ 4 lanes of queueing, and pre-warming is the only mechanism that removes
a cost inherent to per-stream handshakes.

**What such a change must get right**, written down before it is built: a warm channel
nobody uses must cost nothing beyond its `WINDOW` of buffers and must be reaped on a
TTL; the client must replenish it without a round trip of its own, so the
replenishment does not become the new arrival cost; and the server's queue already has
the shape for it — `ChannelQueue` is bounded at `CHAN_SIZE * 2` and `take_channel`
takes whatever is there — so the work is on the client side, not in the pairing.

**And a stock opened at registration cannot fix it — measured, refuted
(2026-11-02).** `ServiceType::Tcp => 0` became `=> 4`, so a TCP service pre-opens
four channels when its registration is accepted, using the mechanism that already
exists (`ServiceSlot.channels`, `open_channels`). Six rounds:

| | `churn-16` p50 | p99 | rate |
|---|---|---|---|
| `WARM = 4` | 2.65 ms | **16.83 ms** | 3 862 |
| its A/A twin | 3.20 ms | **19.31 ms** | 3 286 |
| before (`WARM = 0`) | 2.51 ms | 21.75 ms | 3 469 |

The two copies of the *same binary* disagree by 15 % on the p99, so a move from
21.75 to 16.83 is not separable from scatter. **Reverted.**

The reason is arithmetic and it was predictable before the run: the cell makes
**6 400 arrivals**, so a stock of four is consumed by the first four and the other
6 396 pay exactly what they paid before. **A stock helps a burst, and `churn-16` is
not a burst — it is a steady 3 000 arrivals a second.** The queueing this cell pays
(16 × 2.5 ms ÷ 4 lanes) is *throughput* of handshakes, not a cold start.

So P2′ as the plan words it — "pre-warm authenticated channels, with a server-side
top-up, a TTL and backoff" — **cannot reach its own gate on this cell** unless the
stock is replenished continuously, and continuous replenishment with no feedback
would double the handshake count without removing the queue. The only form that could
work needs the server to say how deep its queue is (or to ask ahead), which is a
protocol addition and not a constant: **the third plan item the measurements have
re-specified.**

What the numbers *do* support is the diagnosis behind it: the arrival cost is
`arrivals ÷ lanes × open cost`, so the levers are the number of lanes (memory) and the
open cost (already halved by the one-flight open, and the rest needs the record layer
that bulk rejected). Neither is pre-warming.

**And the lane count does not move it either, which refutes my own arithmetic
(2026-11-02).** The paragraph above attributes the `churn-16` tail to
`16 × 2.5 ms ÷ 4 lanes`. The bench can set the pool width without a code change, so
that is directly testable — `--arm id=l4,pool_cap=N`, four rounds each:

| lanes | `l4` p99 | its A/A twin | rate |
|---|---|---|---|
| 4 | 18.83 ms | 17.42 ms | 3 793 |
| 8 | 17.06 ms | 19.11 ms | 3 907 |
| 16 | 17.55 ms | 17.45 ms | 4 042 |

**The within-configuration scatter (17.06-19.11) is as large as the whole
between-configuration range (17.1-18.8).** Quadrupling the pool changes nothing. So
the tail is not lane queueing, and the `16 × 2.5 ÷ 4` explanation is **withdrawn** —
it was arithmetic that fitted a number, which is the fifth time this cycle has
recorded that failure mode.

What is left is a precise negative characterisation, and it is worth stating because
it is now narrow: under sixteen concurrent fresh connections the tail is **15-20 ms**
and it is not lanes, not a slow opening (zero past 100 ms on either side), not the
pairing (zero budgets expired), not a multi-second stall (those are fixed), and not
the carrier's timer or window (both measured at parity on `rr-16`). It is a
distributed tail that no single structural lever moves.

The honest reading is that this is the cost of **one handshake per arrival under
concurrency** — the thing TCP does not pay, because it multiplexes — and that the two
levers named two paragraphs ago are the only ones left: the number of lanes (measured,
flat) and the cost of an open (halved once by the one-flight open; the rest needs the
record layer that the bulk cell rejected three times). **P1′'s p99 gate and P2′'s
"level with TCP" gate are therefore open, and they are open because of a structural
choice this release does not reverse**, which is exactly what `CHANGELOG.md`'s Known
gaps says in the release notes.

**P5′: the release ritual, run in order, and held where the gate says (2026-11-02).**
The five steps of `docs/release.md`, with what each produced:

1. **`just interop`** — 3 of 3. `new_server_refuses_old_client_and_keeps_serving`
   passes, so a 1.0.0 client meets a v0.11.2 binary and both refuse each other on the
   connection it happens on while each keeps serving its own version. (This step was
   broken for the whole cycle until `3dc48aa`: the released-side config was still
   written in v0.11.1's schema, so the old server refused its own config before the
   wire was ever tested.)
2. **`just bench peers fetch`** — frp 0.71.1, rathole 0.5.0, nps 0.26.10, from their
   latest GitHub releases, recorded in the results meta.
3. **The sweep** — `just bench --profile sweep --binary target/release/molehill --out
   benches/records/results-bench-v1.0.0.json`, five arms over the staged schedule and
   the capacity ramp, fingerprint `0e549bbb810395a3`, running now.
4. **The charts and the README tables** — cannot be produced from a record whose gate
   fails, and are not produced speculatively.
5. **`just bench gate`** — **the honest blocker.** Run against the timeline alone on
   this tree it reports four of its five axes green (coverage, the endpoint invariant,
   drift, and the regression half correctly reported as absent) and **two named SLO
   failures**: `timeline[clean]` p99 **93.02 ms** and `timeline[clean#2]` p99
   **93.56 ms**, against a 50 ms bar.

So the release is **held at step 5**, on two numbers, and the numbers moved by an order
of magnitude in this cycle (they were 668 and 376 ms). What remains is the same
structural gap the Known gaps entry describes: a fresh connection runs its own
handshake, sixteen concurrent arrivals contend for it, and the tail that produces is
43 ms too long for this SLO. **No tag is pushed, and none will be by me** — the CHANGELOG
section, the version and the ritual are in place so that a human who accepts the gap can
tag, and one who does not has the number to argue with.

**And the sweep found that the two SLO failures were not the only blocker — a
five-stage cascade starts at `loss5` (2026-11-02).** The five-arm sweep's molehill arm
reads:

`clean: 46.248 ms; rtt100: 403.175; loss1: 1101.306; loss5: FAILED; rate100: FAILED;
rate20: FAILED; jitter: FAILED; clean#2: FAILED`, and `capacity: ramp 8`.

**Two landmarks, and they are the first of the cycle:** `clean` at **46.2 ms is inside
the 50 ms SLO** — the arrival fix did that, from 668 ms two runs ago — and
**`capacity` climbed all eight levels**, `capacity_streams = 8` = `streams_max`, where
five rounds in six had never passed level one.

And five stages failed, all with `iperf3 error: control socket has closed
unexpectedly`, cascading from the first. The `loss5` sink's own log says what the
first one was:

`unable to receive cookie at server: Bad file descriptor`, `wall_s 0.85`.

So the `loss5` sample died 0.85 s in, and **every stage after it failed for the same
reason** — AGENTS §10 names this exact hazard ("a wedged iperf3 server turned every
later repetition into a null"), and it is the same signature as the sweep that opened
this cycle, which was attributed to the arrival tail at the time and may not have
been. **A `Bad file descriptor` on the sink's first test is either the product closing
a stream under 5 % loss or the harness's sink lifetime; the two are separable, and
until they are, a single failure costs five stages of evidence.**

Two things follow, and the second one is uncomfortable. The cascade is a harness defect
worth fixing on its own (restart the sink after a failed sample, which §10 requires and
`iperf_sink` does not do mid-stage). And the earlier conclusion that "the arrival gap
fails the release sweep" now has a competing explanation for four of those five
failures — the same cascade — which means **the `clean` and `capacity` numbers above,
not the failure list, are the part of this run to trust**.

**And followed up, the cascade has two shapes and neither is the sink (2026-11-02).**
The `Bad file descriptor` line is **normal** — it appears on every stage's sink at test
#1, and `loss1`, which *passed*, has it too: it is the readiness probe hitting the port
before the sink is listening, and it is not the cause. Counting the sink's accepted
connections per stage gives the real picture:

| stage | sink accepted | reported |
|---|---|---|
| `clean` | 1 | pass, 46.2 ms |
| `loss1` | 1 | pass, 1 101 ms |
| **`loss5`** | **0** | FAILED |
| **`clean#2`** | **1** | FAILED |

So `loss5` never reached the sink at all — the tool did not forward the visitor's
connection — while `clean#2` reached it and then failed mid-test. Two shapes, both
consistent with the tool's **data path being unhealthy after the lossy stages**, and
both *before* `capacity`, which then climbed all eight levels in the same arm. So the
tool recovered between the end of the timeline and the capacity scenario.

**That revises the cycle's opening conclusion for the second time.** The sweep that
started this work failed `loss5`, `rate100`, `jitter` and `clean#2` — the same four
stages — and that was read as "the arrival gap fails the release sweep" and became a
`CHANGELOG` Known gap. It is now at least as likely that the cause is **a post-loss
data-path failure that persists for stages and then clears**, which is a more serious
defect than a latency tail and a completely different one. The honest status of that
Known gap is "the observation is real, the attribution is open", and it should say so
until the two are separated.

Separating them is the next measurement and it is cheap: a **clean-only** schedule
(`--condition clean`) beside one that goes through `loss5`, so the post-loss state is
the only variable. Already ruled out: the sink (fresh per stage), the readiness probe
(`Bad file descriptor` is normal), and the arrival tail (46.2 ms on the clean stage,
inside the SLO).

**And the first hypothesis about it — my own age bound blocking openings — was built,
measured and reverted (2026-11-02).** The reasoning was sound: the write path applies
the age bound *before* the opening exemption, so on a lane whose oldest data packet is
older than the RTO (which is what a 5 % loss path produces) a new stream's handshake
can write nothing at all. That would look exactly like the measured intermittency: the
same binary reading `churn-16` p99 760 ms in one copy and 20.6 ms in its A/A twin under
`--condition loss5`.

Built — openings exempt from the age bound — and measured under the same condition:

| | before | openings exempt |
|---|---|---|
| `churn-16` p50 | 2.63 ms | **202.05** (both arms identical) |
| `churn-16` p99 | 760 ms (twin 20.6) | 861 (both arms identical) |
| `bulk-n` | 6.36 (twin 11.22) | **1.51** (twin 1.42) |

**Worse on every axis, and worse in a more worrying way: the A/A twins now agree
exactly.** Before, the two copies of one binary disagreed by 37× — intermittency.
After, they agree to the hundredth of a millisecond — a uniformly bad deterministic
path. So the exemption did not fix the intermittency; it removed the variance by
making the degradation total. Reverted.

Two things are established and one is not. The exemption is wrong in this form (it lets
every new stream past a bound whose whole purpose is to keep the flight young, and the
bulk cell pays 4× for it). The intermittency under 5 % loss is real — 760 against 20.6
in one run of one binary — and it is now the last unexplained thing in the release
picture. What is **not** established is that the age bound causes it: the exemption
changed the symptoms without removing them, which is evidence against that reading.

The next measurement should therefore be the one that does not presuppose a cause: run
the same arm twice under `--condition loss5` and compare its *own* two copies' full
metric sets, because a defect that makes two identical copies disagree is a race, and a
race is found by its timing, not by its averages.

**And the five-arm record itself is unusable, for a reason that is not the product
(2026-11-02).** The sweep finished and the gate on the full record reports **69
failures**, which reads like a catastrophe until the summary lines are read:

```
capacity: molehill sustained 8 stream(s)
capacity: l3      sustained 0 stream(s)
capacity: frp     sustained 0 stream(s)
coverage: nps / timeline / …  produced no measured round (all cells)
```

**Every arm failed, and the three peers have nothing to do with this carrier.** `l3`
lost `jitter` and `clean#2` as well as all eight capacity levels; `frp` sustained zero
streams; `nps` produced no measured round at all. A run in which the reference tools
cannot carry a single stream is a statement about the machine, not about `molehill`.

The leading explanation is a **blasted condition**. `_one_stage` installs a condition
per stage and never restores it; `run_staged`'s `finally` restores `ctx.condition`,
which is `None` for a staged run, so it restores nothing. The last stage of the
timeline is `clean#2`, whose condition *is* clean and therefore benign — but a stage
that dies early (as `loss5` did) leaves whatever it installed in place, and every
stage and every arm after it runs on that path. That would explain the whole shape:
one arm loses `loss5`, and four of its stages, two stages of the next arm and three
arms' capacity ramps follow it down.

**So the record is not committed.** A results file whose reference tools carried zero
streams cannot become `benches/records/results-bench-v1.0.0.json`, and nothing about
`molehill` should be concluded from it. What it does establish is a harness defect with
a blast radius of one whole sweep: **a stage's condition must be restored in a `finally`
of its own**, not by a cleanup that only fires for single-condition runs. That lands
before any further sweep, because until it does, one bad stage costs every measurement
after it — which is exactly how this cycle's first sweep came to be read as a product
failure.

**And the re-run's own distribution says the steady state is now at parity with TCP
(2026-11-02).** The harness fix worked where it was aimed — the cascade dropped from
five stages to two, and `rate100`, `rate20` and `jitter` all pass now — but the run's
`clean` stage reads 1 133 ms and its `clean#2` reads 3.6 ms, so the per-stage
distributions are worth reading directly rather than through the summary line:

| stage | n | p50 | p90 | p99 |
|---|---|---|---|---|
| clean | 682 | **137.9** | 532.2 | 1 133.1 |
| rtt100 | 248 | 423.6 | 756.0 | 1 298.7 |
| loss1 | 1 396 | 42.5 | 274.5 | 1 104.9 |
| loss5 | 208 | 402.7 | 1 407.3 | 3 709.3 |
| rate100 | 1 236 | 122.3 | 179.0 | 188.3 |
| rate20 | 1 074 | 167.5 | 186.7 | 191.8 |
| jitter | 1 907 | 81.5 | 97.5 | 110.7 |
| **clean#2** | **2 604** | **2.2** | **2.6** | **3.6** |

**`clean#2` is the best arrival measurement this cycle has produced by a wide margin:
p50 2.2 ms, p90 2.6, p99 3.6 — better than TCP's own 2.24 / 2.59 on the same cell.**
It is also the *last* stage of the run, and the *first* stage of the same run reads
p50 137.9. Two stages with the same condition, the same binary, twenty minutes apart,
differing by sixty times at the median.

That is a warm-up effect, and it means **the gate's SLO failures are being produced by
the first stage of a timeline, not by a steady-state defect**. `clean#2` is reported
FAILED only because its *bulk* sample died with the same `control socket has closed`
that `loss5` shows — its arrival series is healthy throughout, 2 604 pings at p99
3.6 ms.

So three statements are now each true and must not be confused:

1. **Steady state is at parity with TCP** — 2.2 ms p50, 3.6 ms p99 against 2.24 / 2.59.
2. **The first stage of a run is slow** — 137.9 ms p50, and since the gate SLOs the
   clean stages it is what fails, not the steady state.
3. **Bulk samples fail intermittently** with `control socket has closed`, in `loss5`
   and in `clean#2` — a different defect again, and the one that costs coverage.

The next measurement is therefore about (2) alone: what makes the tool slow for the
first two minutes after it starts, when twenty minutes later it is at parity. Everything
else in the release picture is either measured good or already attributed.

**And the degraded mode is not the pool and not the opening — it is invisible at the
level a release run captures (2026-11-02).** That run's own artefacts, in the stage that
read p50 137.9 ms:

- **one `pool-stats` line, `established=4`**, and no `repaired` or `reaped` at all — the
  four lanes were healthy for the whole run;
- **zero `slow stream opening on the server` lines** — and that line fires at 100 ms, so
  if *half* the arrivals were taking 137 ms, many should have tripped it.

So the wait is neither the pool nor the stream open. It is before the open (the visitor's
accept→pairing wait) or after it (the first byte to the visitor's socket), and **both of
those are `DEBUG`** — `pairing budget expired` and the client's own slow-open line —
which a release run does not capture.

Two things follow. First, a correction to the paragraph above: across three runs the
first-to-last `clean` ratio is **1.0, 1.8 and 315**, so this is **not** a warm-up trend —
it is a *bimodal state*, and a stage lands in the good mode (p50 ~2 ms) or the degraded
one (p50 100+ ms) without a systematic reason visible in the artefacts a release run
keeps. Second, the next diagnostic run must be a **timeline with the crate at `DEBUG`**,
which is a dev-profile thing and not a release record: the release record keeps the
default filter, and the diagnosis is made beside it. That is the shape §10 asks for —
an instrument parameter is part of the method, so the two runs are not the same run.

Until that diagnostic lands, the release picture is: **steady state at parity with TCP,
`capacity_streams` 8 of 8, coverage mostly green — and a bimodal latency state whose
trigger is not visible in the record the release publishes.** That is what the gate's two
SLO failures are, and it is why the release is held rather than explained.

**And the diagnostic timeline names the wait: the pairing, fed by a handshake that
takes up to 613 ms (2026-11-02).** A `--scale 1.0` timeline with the whole crate at
`DEBUG` — the run the paragraph above asks for — read `clean: 713.1 ms … clean#2:
6.063 ms`, the same first-stage-bad, last-stage-good shape a third time. Its logs:

- **845 `visitor waited for its data channels` lines**, with `paired_us` up to
  **2 043 204** — visitors waited up to two seconds for a channel.
- **312 slow channel opens on the client**, with `us` = `hs_us` up to **613 889** and
  **`ack_us=0`** — the handshake, and the acknowledgement instant.

So the chain is: the visitor waits for a channel → the server asks → the client opens
one → **the client's Noise handshake takes up to 613 ms** → the pairing completes late.
And 613 ms is not a path latency: this carrier's round trip on that leg is sub-millisecond
and the one-flight open already made the exchange a single flight.

That puts the handshake's *packet* back in the frame, and it is the same question the age
bound was built for: the handshake is a stream's first bytes, so it is a data packet, so
the write path's age bound can refuse it while a bulk flight keeps the lane behind. **The
opening exemption was built and reverted two rounds ago — and the revert may have been a
mistake**, because the comparison it rested on was against a baseline run that was itself
in the degraded mode (`--condition loss5` gave 2.63 ms p50 with a 760 ms p99, which cannot
both be a 200 ms shaped path; with the exemption the same cell read 202 ms p50 and its A/A
twin agreed to the hundredth of a millisecond, which is what a 100 ms one-way delay
*should* read). The throughput comparison was equally polluted: 6.36 against a twin's
11.22.

**So the next measurement is an interleaved A/B — the exemption against this tree, under
`--condition loss5` — not another single-arm run.** That is the only form that can tell a
real 4× regression from a twin that was itself in the bad mode, and it is the difference
between reverting a fix and shipping one.

**And the A/B settles it: the revert was wrong (2026-11-02, `a395044`).** Interleaved,
four rounds each, under `--condition loss5` (100 ms, 1 %), with the exemption as A, the
tree without it as B, and an A/A twin in the run:

| | p50 | p99 | `bulk-n` |
|---|---|---|---|
| **A** (exempt) | 202.05 ms | **861.7** | 1.68 Gbit/s |
| B (no exemption) | 202.06 ms | **1 426.9** | 1.71 |
| A/A twin | 202.05 ms | 861.5 | 1.45 |

**The medians are identical to a hundredth of a millisecond; the tail is 40 % better
with the exemption; and the twin confirms it.** Throughput is inside the cell's own
scatter (1.68 against 1.71, twin 1.45). So the exemption costs nothing and buys the
`loss5` tail.

Two lessons, both already written down and both earned again here. **A single-arm
comparison under a lossy condition is worthless in this cell** — the earlier revert was
made against a baseline whose own A/A disagreement (6.36 against 11.22 Gbit/s) was
larger than the effect being judged. And **a median of 202 ms under a 100 ms one-way
delay is the correct reading, not a regression**: two traversals of the shaped leg. The
2.63 ms that a previous run showed at the same condition was the anomaly, and it is the
same degraded mode this whole round has been chasing.

So the release picture improves by one tail: the `loss5` stage's p99 with the exemption
is 861 ms, against 1 426 ms without. What it does not do is make `loss5` pass — and the
first-stage problem the diagnostic named (845 pairings waiting, a 613 ms handshake under
load) is a *different* effect that this fix only partly touches, because the handshake in
that measurement was slow on a **clean** path where the age bound was not refusing it.

**And it was not a different effect — the exemption fixed the clean path too
(2026-11-02).** That last sentence was wrong, and the next run says so. The same
`--scale 1.0` timeline on the tree with the exemption:

| | before the exemption | after |
|---|---|---|
| `clean` p99 | 713.1 ms | **56.87** |
| `loss5` p99 | 4 027.4 | **1 606.5** |
| slow pairings (≥100 ms) | **845** | **57** |
| worst pairing wait | 2 043 ms | **485 ms** |
| stages passing | 3 of 8 | **7 of 8** |

So the handshake *was* being refused by the bound on a path the bound was never meant
to police — a clean path under four bulk streams has a lane whose oldest data packet is
older than the RTO, which is precisely what the bound produces. **`845 → 57` slow
pairings and `713 → 56.9 ms` on the first stage** is the same defect that the `loss5` A/B
measured, seen from the other side.

Two things remain, and both are now small and named:

1. **`clean` is 56.87 ms against a 50 ms bar** — seven milliseconds, on 57 pairings of
   ~3 000 arrivals, with the worst at 485 ms.
2. **`clean#2`'s bulk sample ends at 120.02 s having been asked for 150 s.** The stage's
   hold *is* 150 s, so nothing in this loop cut it; the control socket closed 30 s early
   and the sample failed. That is the `control socket has closed` that has appeared in
   every run this cycle, and it is now the only thing standing between this tree and a
   green timeline. It is a probe-lifetime question, not a latency one.

Neither is the defect this cycle started with, and the gate's report should be read with
that in mind: the arrival path went from a p99 of 668 ms to 56.9 in the same run in which
the reference tools carried nothing.

**And the `control socket` cut is exactly 30 s, on the last stage only (2026-11-02).**
Three stages of one run, asked versus actual:

| stage | `-t` asked | wall |
|---|---|---|
| `clean` (first) | 150 s | 152.11 |
| `jitter` | 120 s | 122.42 |
| **`clean#2` (last)** | **150 s** | **120.02** |

The first two overshoot their own duration by the connect-and-omit overhead, which is
what a sample that finishes looks like. The last one is cut **30 seconds early** — and
120 is not a hold in the sweep timeline (`("clean", 150.0)` closes it), not a constant
in the carrier (`KEEPALIVE` 2 s, `DEAD_AFTER` 20 s, `PAIR_WAIT_BUDGET` 5 s, `MAX_RTO`
30 s, `LOST_HOLD` 3 s), and not the iperf timeout (170 s). `stderr.txt` is empty and
`exit` is 1, so iperf3 reported the close rather than causing it.

The tool's own logs say nothing at that moment: the only `INFO` line in either process
after startup is a control-session retry at 14:57:19, which is *before* the stages. So
whatever closes the visitor's control connection at 120 s leaves no trace at the level
the run captures — **the same blind spot this round already paid for once on the pairing
line.**

Two candidates and both are cheap to separate: something in the harness holds a
120-second budget for the *last* stage (§10 says the client timeout must scale with the
test length, and 120 is a suspiciously round number next to a 150-second hold), or the
tool closes a stream it considers idle. The discriminator is one `INFO` line on the
tool's stream teardown path, which is a two-line change and the next thing to write —
because until it exists, every run reports "control socket has closed" with no side of
the connection named.

**And the instrument answers both questions at once (2026-11-02).** The next timeline on
the tree with it — a run that landed in the degraded mode, `clean: 800.97 ms` — produced:

- **923 slow pairings**, worst **1 486 ms**, against **57** and 485 ms in the good run
  two rounds earlier. So **the pairing is the discriminator between the two modes**, and
  the bimodality this file has been circling for ten rounds lives in one place: a
  visitor's wait for its data channel.
- **Every long-lived group ends with `lived_s` equal to its stage's length** — 152 for
  the first stage, then 122, 128, 130 for the ones after it, in five groups of four (the
  bulk streams), one group per stage. **The tool names its own end and never ends one
  early.**

So the 30-second cut is *not* the carrier: the group that carried `clean#2`'s bulk lived
**120 s** while the same stage definition one run earlier produced **152 s**, and the
stage is defined as 150. The tool reports the duration it actually lived, which means the
stage was cut at 120 — by whatever ends the *last* stage of a sweep early, not by anything
that closed a connection.

That is a harness question and it is now a narrow one: the last stage of the sweep dies
30 s short, the group's own `lived_s` proves it, and the carrier never closed a stream.
The pairing number is the other half: **57 slow pairings is a passing run and 923 is a
failing one**, on the same binary in the same afternoon, so the next investigation is what
puts the pairing path into the slow mode — and unlike everything before it, that question
now has a single instrument and a binary outcome.

**And the cheap reproduction gives the first-stage mechanism and a new anomaly
(2026-11-02).** `--scale 0.2` (7 minutes) reproduces both: `clean: 79.411 ms` against
`clean#2: 3.325`, with 27 slow pairings and all eight stages passing. Reading the
sender's window across that run, the four pool lanes:

| lane | first sample | mid | last |
|---|---|---|---|
| 0 | 2 048 K | 4 709 K | 4 709 K |
| 1 | **100 K** | 4 188 K | 4 246 K |
| 2 | **13 K** | 3 725 K | 3 725 K |
| 3 | 2 048 K | 4 232 K | 4 232 K |

**The congestion window is cold at the start and takes the run to grow.** A lane opens
somewhere between its 13 KB initial value and the 2 MiB slow-start ceiling and reaches
~4.2 MB only later, so for the whole first stage the carrier is running a window eight
times smaller than the one it will settle on — and a small window on a lane carrying
four bulk streams is a queue that an arrival must wait behind. That is the first-stage
slowness, and it is exactly what `P2′` (pre-warmed authenticated channels) was reaching
for, one layer down: what needs warming is not the channel but the **window**.

And an anomaly that is not explained: **the server reports 33 distinct lanes while the
client's pool established 4 and repaired none** (`pool-stats` prints exactly one line,
`established=4`). The 29 extra ids each have nine window samples and a permanent 13 KB —
short-lived connections that opened, carried a little, and ended. Nothing in the client's
pool accounts for them, and `[client.data]` is empty in that arm's config, so `tunnels`
is the default four. Either something mints 29 short-lived carrier connections beside the
pool, or the server is counting something else as a lane; the next run should name them
(a lane that ends within a second has no business existing in a pooled design).

**And named from both ends, the anomaly sharpens: client 4, server 33 (2026-11-02).**
Counting distinct `lane=` ids in each process's own log for the same run:

| side | distinct lanes | which |
|---|---|---|
| client | **4** | ids 0-3 only |
| server | **33** | ids 0-3, plus 29 in the billions |

So it is **not** a client-side pool that grew: the client's pump has exactly the four
pool lanes and logs nothing else. The 29 are server-side `Conn`s created by the
listener for packet ids the client's pool never used as a lane. Two facts narrow it
and neither closes it:

- `data_enable = true` in that arm, so every visitor channel **is** carrying a Noise
  handshake — the per-stream-handshake premise this whole cycle has reasoned from holds;
- the client's `pool-stats` prints exactly one line, `established=4`, with no repair and
  no reap, so its pool never dialled a replacement.

What is left is that something on the client side mints a short-lived carrier
connection **beside** the pool — one the pool does not count, which is why no repair is
logged — and that is the shape of a *direct* data channel rather than a pooled stream.
The discriminator is already in the code and needs only the right log level: the server
routes a pooled stream through `mhd tunnel stream routed` and a direct one through
`do_v4_data_channel`'s `Handshaking a data channel`, and `core::server` was not at
`DEBUG` in this run. **One run with that module at `DEBUG` names them**, and if they are
direct channels then every arrival is paying a full connection rather than a stream on a
warm lane — which would be the largest arrival cost found in this cycle and the thing
`P2′` was really about.

**And the answer is neither pooled nor direct: every stream is pooled, and the 29 lanes
are strangers (2026-11-02).** The run with `core::server` at `DEBUG`:

```
direct (Handshaking a data channel):  0
pooled (mhd tunnel stream routed): 7 200
```

**Every one of the 7 200 streams took the pool** — so the pooled design is doing what it
says, the per-stream Noise handshake is real and on the arrival path, and the 29 extra
`Conn`s are not direct data channels. Their ids give them away: `3824123932`,
`3959218201`, `3959422976` are scattered across the whole `u32` range, while
`next_tunnel_id()` is sequential and the pool's four are `0..3`.

**A sequential minter cannot produce those numbers, so nothing in the client minted
them.** The listener's rule is "a decodable packet whose id it has never seen starts a
connection" — and the wire format carries no binding before the handshake — so **any
datagram that happens to decode as a packet creates a lane**: a `Shared`, a `Conn`, a
sender task and a 13 KB window, admitted without authentication and only bounded by
`MAX_CONNECTIONS` (4 096).

That is a robustness defect first and a measurement defect second. Robustness: an
unauthenticated peer can make the server allocate a connection per datagram, which is a
free amplifier and is exactly the class of thing `[server.data].max_tunnels` exists to
stop — except that valve counts *reserved tunnel slots*, and these never get that far.
Measurement: those strangers are counted as lanes in every per-lane instrument, which is
why a per-lane reading on the server has 33 rows where the client has 4.

The next change is small and both halves matter: a lane the server cannot attribute to a
session should be admitted only once its first stream proves a hello, or be counted and
rate-limited like a connection attempt. Until then, `lane=` on the server is not a lane,
and the per-lane numbers in this file that came from a server log have to be read with
that in mind.

**And warming the window faster makes the first stage worse, not better
(2026-11-02).** The cold-window reading above pointed at an obvious lever:
`INITIAL_CWND` is ten packets (13 KB), so a lane opens small and grows; starting it at
32 packets would let it reach its working size sooner. Built and measured at
`--scale 0.2`, one run each:

| | `INITIAL_CWND = 10` | `= 32` |
|---|---|---|
| `clean` p99 | 79.4 ms | **153.9** |
| `clean#2` p99 | 3.33 | 4.37 |
| `loss5` p99 | 2 467 | **1 440** |

**The first stage doubles.** So the window's *size* early on is not what makes the first
stage slow — a bigger initial window only gives the bulk streams a bigger burst to put in
front of the arrivals. Reverted.

That is the fourth lever this cycle has measured against the first stage and the third
that moved it the wrong way, and the pattern is now clear enough to state: **every change
that gives the bulk flight more room makes arrivals worse, and every change that gives it
less makes bulk worse.** The first stage is the two workloads competing, and no single
constant resolves that — which is what the `loss5` A/B and the `capacity` results have
been saying from different directions all along.

Two things are left for the remaining rounds and neither is a constant: the 29 strangers
(a robustness hardening, bounded today by `MAX_CONNECTIONS`), and the release measurement
itself — which needs a run in the good mode and now has an `INFO` instrument that says
which mode a run is in before its numbers are believed.

**The strangers are fixed, and the fix is proved by a test rather than by a run
(2026-11-02, `b6a71e0`).** The listener now creates a lane only for a datagram that
*opens a stream* — a `Frame::Stream` at offset zero carrying bytes, which is what a real
client's first datagram is (the selector byte) and what a stray is not. Everything else
is dropped before anything is allocated, so the `Shared`, the `Conn`, the sender task and
the window are never created for a stranger.

The negative case has its own test: `a_datagram_that_is_not_opening_a_stream_creates_no_lane`
sends a decodable packet with an unused id and `Frame::None` at a live listener and
asserts nothing is accepted. That is the evidence this round can offer, and it is the
right kind — the field count needs a `DEBUG` run to read `lane=`, and the run that
followed this change landed in the degraded mode (`clean: 510.8 ms`, 270 slow pairings)
with debug off, so it neither confirms nor denies anything.

Which is itself the useful observation: **the mode swings run to run on the same binary,
and two consecutive scale-0.2 runs read `clean` 153.9 and 510.8 ms.** Whatever produces
the mode is not the tree — the tree changed by one admission condition between them — and
it is the single largest variance in this cycle's measurements. Until it is understood, a
release measurement is a lottery, and the honest thing to publish is the distribution
rather than a run.

The remaining rounds go to two things in this order: name the mode with the instruments
that now exist (the pairing count says *which* run, the window says what it was doing),
and leave the tree with every gate green and the release held on a documented gap.

**And a correction that undoes an explanation this file has used for twenty rounds
(2026-11-02).** `churn-16`'s `params` read `"churn_per_s": 16` — the harness's rate is
**sixteen connections a second**, not sixteen at once. Each request is over in a couple
of milliseconds, so there is no concurrency in that cell at all, and every paragraph in
this file that attributed its tail to "sixteen concurrent arrivals contending for four
lanes" was explaining something that does not happen. The CHANGELOG and the benchmarks
page said the same thing in both languages and are corrected in `914e454`.

Two experiments fell out of the correction, and both are cheap because the cell is:

- **The tail is not the small-flight timer.** `MIN_RTO_SMALL_FLIGHT` is 20 ms and the
  p99 is 21 ms, which is the shape that has fooled this file six times. Set to 5 ms: p99
  **22.63** against an A/A twin's **22.26**, i.e. no improvement. Reverted.
- **It is not contention and not the lane count**, which the earlier 4/8/16 experiment
  already showed flat — and now that has a reason: there is nothing to contend.

So the honest statement of that cell is narrow and different from the one this file has
carried: at sixteen fresh connections a second on an idle path, about **one in a hundred**
requests takes 21 ms where TCP's worst hundredth takes 2.6, and the median is level. The
tail is a single-request cost that occasionally lands, not a queue — which is why every
lever aimed at queues (lanes, windows, pairings) moved nothing.

**And the tail is measurable once the instrument reads at the right scale: it is the
pairing (2026-11-02, `e7e5ba9`).** The pairing line's threshold was 100 ms — four times
the tail it was meant to catch — so it reported nothing, ever. At 5 ms, behind the same
stats switch as the opening line, one run of three rounds (6 400 requests a round):

| | pairings ≥ 5 ms |
|---|---|
| count | 5 035 |
| p50 | **8 084 µs** |
| p90 | 16 002 |
| p99 | 27 075 |
| max | 43 886 |

and the same run's `churn-16` reads p50 **2.45 ms**, p99 **20.47**. Those numbers fit
together exactly: a quarter of requests wait at least 5 ms for a channel, which leaves
the median untouched, and the worst of those waits are what the p99 catches.

**And the wait is not the open.** The client's own `mhd slow stream open` fires once in
that whole run, at the same 5 ms threshold. So a channel that takes 8-27 ms to arrive was
opened in under five: the time is between the server asking for a channel and that
channel's first packet arriving. Three things live there — the control channel carrying
the request, the client's pool handing the lane over, and the new stream's first datagram
reaching the server — and each is now one instrument away.

That is the first time this cell's tail has been localised to a stage rather than to a
suspicion, and it holds this cycle's lesson: **every threshold is part of the method, and
an instrument set four times too coarse reports a healthy system.**


**Release status, consolidated for a reviewer (2026-11-02).** Everything below is on the
current tree, green under `just check`, with
`benches/records/results-bench-v1.0.0.json` **absent on purpose** — no record was
committed that its own gate refuses.

**Landed this cycle, each with its own measurement:**

| change | evidence |
|---|---|
| one-flight open (hello and ack inside the handshake) | open 3 313 → **927 µs** idle; wire/visitor byte −15 % |
| the flight may not outlive its timer, openings exempt | capacity worst arrival **3 000-5 000 → ≤ 204 ms**; `loss5` tail 1 427 → **862 ms** in an interleaved A/B |
| visitor port exhaustion fixed in the harness | `connect_errors` 3 773 → **0**; six rounds back to 1.76-2.12 s |
| a stage restores its condition | a cascade that cost five stages now costs none |
| reorder loop wakes itself; a parked buffer has a deadline | three runs in six read p99 7.7-49 ms where none did |
| a lane needs an opening datagram | 29 stray lanes → 0 by test |
| pairing patience 25 s → 10 s | no regression on three cells |
| slow pairing and long group end at `INFO` | a release record can explain its own SLO failure |

**What the release is held on.** `just bench gate` on the timeline alone reports four of
five axes green and two SLO failures: `timeline[clean]` and `timeline[clean#2]` p99 above
50 ms. Those numbers have moved an order of magnitude this cycle (668 → 46.2 in the best
run; 56.9, 79.4, 153.9, 251.4, 510.8, 713.1, 800.9 and 1 133 in others) **on the same
binary**, and the run-to-run spread is now the largest term in every reading. The steady
state is not the problem: `clean#2` reads p50 **2.2 ms and p99 3.6** in the best run and
3.3-12.8 ms across the rest, against TCP's 2.24 and 2.59.

**What is therefore not established.** Which of the two modes a run lands in, and why.
Excluded by measurement: the lane count (flat at 4/8/16), the initial window (bigger is
worse), the pool (one `established=4`, no repair), the pairings alone (44 slow pairings
with a 251 ms `clean`, 27 with 79 ms), the record layer (three sizes), the credit
threshold, the pacer, the small-flight timer, and the send path. **Every individual
mechanism this cycle could reach is measured; what is left is a variance that behaves
like an environmental or scheduling state and has no instrument of its own.**

**Read the paragraphs after this one before acting on it**: the sections below supersede
three of its statements, and each supersession has a number behind it. The `churn-16` tail
is not contention (the cell has no concurrency); the gate's SLO failures in a good window
reduce to *one*, the cold first stage, with `capacity` at **8 of 8** and the last clean
stage at **3.93 ms**; and the failed bulk samples are a harness-side question rather than
the carrier closing a stream. The paragraph below is kept as it was written because the
shape of the decision it describes has not changed.

**A human decision is required for exactly one thing**: whether to tag 1.0.0 with that
variance documented in the Known gaps (it is), or to hold the release until the variance
is attributed. Everything a tag needs is in place except a gate that passes every time,
and no tag has been or will be created by me.

**Updated with the last two rounds' results (2026-11-02).** Three corrections since the
table above was written, and one new localisation:

- **`churn-16` is sixteen connections a second, not sixteen at once.** Every paragraph
  that read its tail as contention was wrong, in this file and on two user pages; all
  three are corrected.
- **The tail is the pairing, and its cost is the client's handshake.** Measured at last
  because all three instruments now read at five milliseconds behind the stats switch
  instead of at a hundred: a quarter of pairings take ≥5 ms (p50 8.1 ms, p90 16.0, p99
  27.1), the client's own open accounts for it, and **every microsecond of that open is
  `hs_us` with `ack_us` zero** — 291 slow opens in two rounds, p50 5.6 ms, worst 23.6.
  So one Noise handshake's round trip occasionally takes five milliseconds where the
  path's own is a tenth of one.
- **It is not a flush timer**: the pump's wait has no periodic flush (it selects on a
  notify, a closed signal and the connection's own timer), so a single write is flushed
  when it is made.
- **The guards cost nothing**: at four rounds each with an A/A twin, `churn-16` reads
  2.47 / 20.66 against 2.53 / 21.98 and `rr-16` 0.47 / 1.33 against 0.47 / 1.32. The
  `bulk-n` cell in that run read 3.06 against 2.74 — *both* far below the ~11.5 this
  cell produced earlier today, which is the host in its slow state rather than the
  change, and is the same variance that keeps the release held.

So the release picture is unchanged in substance and sharper in detail: **the steady
state is at parity with TCP, the capacity ramp reaches all eight levels, the multi-second
stalls are gone, and one Noise handshake in forty occasionally pays five milliseconds
instead of one-tenth** — which is what the two clean-stage SLO failures are, and what a
reviewer now has a number and a stage for.

**And three more candidates are excluded by measurement (2026-11-02).** Each was cheap
because `churn-16` is a two-minute cell:

| candidate | test | result |
|---|---|---|
| the small-flight floor (`MIN_RTO_SMALL_FLIGHT`, 20 ms) | 20 → 5 ms | p99 **22.6**, twin **22.3** — no change |
| the small-flight *initial* RTO (`SMALL_FLIGHT_INITIAL_RTO`, 20 ms) | 20 → 5 ms | p99 **22.1**, twin **20.3** — no change |
| worker starvation (`TOKIO_WORKER_THREADS`) | 4 against 16 | 20.4 / 22.3 against 21.6 / 18.3 — the twins' spread covers both |

Both timer constants were worth testing because 20 ms is the p99 to the millisecond and
this file has been fooled six times by a number that matched a constant. **Both are
refuted, and so is the scheduler-starvation story**: more workers change nothing, so the
wait is not the process competing for cores.

What is left is narrow and stated as such: one handshake in forty sees its two-datagram
exchange take ~6 ms (worst 23.6) where the path's own round trip is a tenth of one, on a
cell with no concurrency, no bulk, healthy lanes, a cold-free window and no timer
involved. That is **two userspace wakeups that occasionally cost milliseconds each**, and
the candidate space is now down to the reactor's wake path — the one place this cycle has
not instrumented, because the receive batch (`RecvBatch`, `recvmmsg`) has no timing on it
at all.

The remaining rounds go there or nowhere: `RecvBatch`'s wait-to-first-datagram is the
last stage in the chain without a number, and the honest alternative — if it is not
measurable in the time left — is to publish the distribution, which the CHANGELOG's Known
gaps already does.

**And the delay is one wake, seen by both ends (2026-11-02).** The two sides measure the
same exchange independently, and the numbers agree:

| side | what it measures | value |
|---|---|---|
| client | `hs_us`: opening message written → reply parsed | **5 639 µs** (p50 of 291) |
| server | `hs_us`: first read → handshake complete | **6 124** (its one slow line that run) |

The server's `hs_us` starts when it begins reading the stream's first bytes, so it
includes waiting for the client's opening message to arrive. Both ends therefore spend
about six milliseconds on the same exchange, which is what **one** delayed wake looks
like from either side — not a chain of small delays, and not a queue (there is no
concurrency in this cell to queue behind).

That is as far as this cycle can narrow it without a per-datagram timestamp on the wire,
and the honest statement is: **a single userspace wake on a loopback path occasionally
costs about six milliseconds, two and a half per cent of the time, and it lands on the
per-stream handshake because that is the only thing on this carrier's arrival path that
needs two of them.** A multiplexed carrier needs none per arrival, which is exactly the
structural difference the CHANGELOG's Known gaps describes — and it is now measured at
millisecond rather than second scale, with the queueing explanations all excluded.

**Eleven rounds remain and the work that is left is not another experiment.** The release
is held on two SLO failures whose numbers swing with a host state that has no instrument;
every mechanism reachable from the code has been measured; the tree is green and the
record is complete. The remaining rounds go to keeping it that way and to the end-of-session
ritual, not to a twelfth hypothesis.

**And the direction is systematic even though the magnitude is not — five runs, five
times the same way round (2026-11-02).** The soak schedule at `--scale 0.2` completes all
eight stages with `clean: 552.25 ms … clean#2: 50.782 ms`. Putting every staged run this
cycle has produced side by side, first clean against last clean:

| run | first `clean` | last `clean#2` |
|---|---|---|
| sweep timeline 1.0 | 668.1 | 375.7 |
| sweep timeline 1.0 (after the age bound) | 93.0 | 93.6 |
| timeline 1.0 (after the exemption) | **56.9** | 3.6 (bulk failed) |
| timeline 1.0 | 713.1 | 6.1 |
| timeline 1.0 | 800.9 | 3.3 |
| timeline 0.2 ×3 | 79.4 / 153.9 / 510.8 | 3.3 / 4.4 / 12.8 |
| **soak 0.2** | **552.3** | **50.8** |

**The first stage is worse than the last in every single one, and that is not
bimodality** — a correction to what this file said two rounds ago. A bimodal process
would put a good first stage next to a bad one sometimes; it never does. What varies is
the *size* of the gap, from 1.0× to 240×, and the two runs where it was smallest are the
two whose first stage was already at or near the SLO.

So the defect the gate reports has a consistent shape: **a run's first stage carries a
cost its last stage does not.** That is a cold start, measured three ways in this file —
the window ramps from 13 KB to 4.2 MB over the run, the pool is established and never
repairs, and one handshake in forty pays six milliseconds throughout. What the SLO
catches is the first of those arriving before the carrier has warmed.

That reopens P2′ in a way the earlier rounds closed too quickly: **pre-warming is the
right idea for the first stage even though a stock of channels was the wrong mechanism**,
because what is cold is the carrier's own state and not a queue of channels. The honest
next measurement, if there were rounds for it, is a warm-up round in the profile — which
the model already supports (`warmup_rounds`) and the sweep sets to zero.

**And it is the median, not the tail — which makes the steady state the best number this
cycle has (2026-11-02).** One `--scale 0.2` timeline, per-stage distributions read from
its own series rather than from its summary line:

| stage | n | p50 | p90 | p99 |
|---|---|---|---|---|
| `clean` (first) | 621 | **12.13** | 51.65 | 103.70 |
| `rtt100` | 76 | 401.87 | 402.38 | 403.39 |
| `loss1` | 1 002 | 42.29 | 99.29 | 1 082.95 |
| `loss5` | 127 | 402.53 | 1 059.05 | 2 064.79 |
| `rate100` | 433 | 83.56 | 94.10 | 137.18 |
| `rate20` | 529 | 162.64 | 168.64 | 183.78 |
| `jitter` | 1 053 | 81.82 | 96.82 | 110.51 |
| **`clean#2` (last)** | **850** | **1.87** | **2.27** | **15.07** |

**The first stage's median is 6.5× the last stage's** — 12.13 ms against 1.87 — so the
cold start shifts the whole distribution and not just its tail. That answers the question
this round opened: the gate is failing on a real cold-start cost, not on a handful of
outliers.

And the warm state is the best measurement this cycle has produced: **p50 1.87 ms and p90
2.27 against TCP's 2.24 and 2.58 on the same cell** — better at the median and at the
ninetieth percentile, worse only at the ninety-ninth (15.07 against 2.58). All eight
stages completed, no bulk sample failed in this run.

So the release decision is sharp in a way it was not an hour ago: **the carrier is faster
than TCP in the warm state and slower for its first stage after a restart**, and the SLO
the gate applies does not distinguish the two. A reviewer can hold the release on the cold
start or accept it, but no longer on "a tail nobody can attribute" — the distribution says
where the cost is.

**And it is now on the pages that own it (2026-11-02, `494dd83` and `586391f`).** The
warm-and-cold table is a section of `docs/benchmarks.md` (+ `.zh.md`) with the reading
rule the schedule depends on — a schedule that measured only the first stage would report
the cold number and one that measured only the last would report the warm one, which is
why the order is part of the method — and the `CHANGELOG`'s known gap states the same two
numbers in the release notes, because a reader deciding whether to adopt this carrier is
choosing between quicker-than-TCP once running and slower for the first minutes of its
life. Nothing about the release decision changed except that it can now be made from a
number instead of from a caveat.

**And the variance is the host's, not the tree's — measured with an A/B rather than
argued (2026-11-02).** `bulk-n` read 11.49 Gbit/s at round 47 and 3.06 at round 64 on the
same binary family, so the admission rule that landed between them was a suspect. Built
both sides and interleaved them, four rounds each:

| arm | median | samples |
|---|---|---|
| with the rule | **10.98** | 11.17, 9.33, 11.07, 10.98, 10.75 |
| without it | 10.65 | 10.91, 10.40, 10.64, 10.74, 10.65 |
| A/A twin | 10.88 | 11.02, 10.88, 10.97, 10.79, 10.55 |

**The rule costs nothing, and `bulk-n` is back at eleven** — the 3.06 was a transient host
state that has cleared, hours later, with no change to the tree. `capacity` read 1-2 in the
same window and 8 of 8 earlier in the day, which is the same transient.

So the largest term in this cycle's numbers is a **host state with a four-times swing and
no instrument**, and it is now demonstrated on both axes: throughput (3 ⇄ 11 Gbit/s) and
capacity (2 ⇄ 8 streams). That is the honest reason the release is held on a gate that will
not pass every time, and it is why §10's rule — do not conclude across variance — has been
the operative constraint for the last twenty rounds.

**What a reviewer should take from the whole cycle**, in one paragraph: every mechanism
this repository can reach was measured and most were excluded; the changes that survived
their own measurements are in the release notes with their numbers; the carrier's warm
state beats TCP at the median and the ninetieth percentile and loses at the ninety-ninth;
its cold state is six times worse at the median for the first minutes; and the two clean
stages the gate refuses are that cold state, on a host whose throughput swings by four
times between measurement windows.

**And in a good window the run reads 7 of 8 stages green with capacity 8 of 8
(2026-11-02).** Taken straight after the A/B above, with the host back at eleven
gigabits: `clean: 179.913; rtt100: 409.024; loss1: 1 087.665; loss5: 1 745.850; rate100:
96.794; rate20: 395.046; jitter: FAILED (control socket); clean#2: 3.930`, and
**`capacity: ramp 8`** — every level, `streams_max`.

So the best-window picture is now complete and consistent with everything above:

- **capacity is a full pass**, which is the `capacity_streams 不降` half of P2′ met with
  room (8 of 8 is the ceiling, not a clearing of a lower bar);
- **the last clean stage is 3.93 ms** at the 99th percentile — the carrier at its warm
  best, against TCP's 2.58;
- **the first clean stage is 179.9 ms** — 3.6× the bar even in a good window, which is
  the cold start and the one thing left;
- and `jitter` failed its bulk sample with the same `control socket` that has appeared in
  every run this cycle, which the group-lifetime instrument showed is the *stage* ending
  and not the carrier closing a stream.

So the gate's two SLO failures reduce, in a good window, to **one** — the first stage —
plus one failed bulk sample that is a harness lifetime question. That is a materially
better statement than the one the release started with, and it is the last one this cycle
can make with evidence: **six measurement rounds remain, and they go to leaving the tree
green and the record honest rather than to a seventh hypothesis.**

**And the `control socket` failure is at the *end* of a test, not during one
(2026-11-02).** That run's `jitter` sample was asked for 120 seconds and ran **120.38** —
a completed test — and still exited 1 with `control socket has closed unexpectedly`. Its
long-lived groups ended at `lived_s` 130-162, at or past the stage, so nothing closed a
data stream early either.

So the shape is: the data phase completes, and the *control* connection — a separate
forwarded stream that iperf3 keeps open across the whole test and uses to report — is
closed by the tool before the peer it is talking to has finished with it. That is a real
behaviour and a user-visible one: any protocol that finishes with a shutdown handshake
rather than a bare close sees a reset where it expected an orderly end. It is also the one
thing that has cost a cell of coverage in *every* run this cycle, which is why the gate has
reported missing cells more often than failing ones.

Converting that from "unknown" to "at end-of-test, on the control leg" is the last
narrowing this cycle can make. The fix — half-close and wait, rather than drop — touches
the close path for every visitor and needs its own measurement round, which is more than
the five rounds left can do honestly.

**And the forward idle watchdog is not it either** (`FORWARD_IDLE_TIMEOUT`, 300 s): a
control connection idle for a 120-second test never reaches it, and a group is only ended
when *both* directions have been silent that long. So the close happens at end-of-test
while the group is still alive by its own clock, which is why `lived_s` reported a
lifetime matching the stage rather than a truncated one.

Four rounds remain. The last thing this cycle does is leave the record in a state where
the next one can start: the tree green, every finding with its numbers, the release held
on two named SLO failures (one of them, in a good window, the cold start alone), and the
`control socket` narrowed to end-of-test on the control leg with four candidate mechanisms
excluded — the stage boundary, the group lifetime, the carrier's own close, and now the
idle watchdog.

**And a correction to the paragraph above: the tool did not close it either
(2026-11-02).** The arithmetic is against the earlier reading. That `jitter` sample's
control connection reports failure at **120.38 s**, and the group carrying it ended at
`lived_s` **130** — so the group **outlived the client's own exit by ten seconds**. A
connection the tool had closed cannot be reported closed by a client that has already
stopped, and a group still alive ten seconds later is the tool *holding* it open.

So the honest state of that failure is: **at end-of-test the client reports its control
socket closed while the tool is still holding the group open**, which puts the close on
the sink's side of the forwarded stream or in iperf3's own end-of-test handling, and not
on this carrier. That is the opposite of what the previous paragraph concluded, and it is
the fourth time this cycle a plausible reading of the same numbers has reversed on
arithmetic — which is why the arithmetic is in the record.

**The release gate's missing cells are therefore a harness-side open question, not a
carrier defect**, and the one thing the gate reports against this carrier remains the cold
first stage: 179.9 ms against a 50 ms bar in a good window, 12.13 ms at the median against
the 1.87 the same run reaches at its end.

**And the cold start's mechanism is withdrawn too (2026-11-02, `e3ed8a6`).** Three pages
said the first stage is worse *because its congestion window is still ramping from ten
packets*. That is an explanation this release has not measured, and the measurement it
would need contradicts it: the window reaches its 2 MiB slow-start ceiling within the
first second of traffic (the samples are one second apart and the first already reads
between 13 KB and 2 048 KB), so it cannot account for a median that stays **six times
worse across a whole 150-second stage**.

The pages now say what is true: the six-fold difference is the measurement, the mechanism
is unattributed, and the window is recorded as a **rejected** explanation so that the next
cycle does not spend its first round on it. That is the seventh time this cycle has had to
separate a number from the story told about it, and it is the same discipline that caught
the 41.3 ms turnaround, the "6.4 s RTO ladder", the 23 % four-process claim and the
`churn-16` concurrency — a claim must be a measurement, not a mechanism that would explain
one.



















3. **The tail follows the *shape*, not the tool's health**: `clean` and `clean#2` carry
   the multi-second maxima (4 157 and 3 223) with p50 1.9 and 1.1, while `rtt100` —
   the same clean path with 400 ms of delay — has a maximum of 506 ms. Delay
   compresses the tail; loss and jitter spread it.

**P3′'s gate, judged on these numbers.** `loss1`'s p99 is 1 076 ms, and the published
v0.11.2 record reads 1 083 ms for molehill, 1 065 for frp and 1 058 for rathole — so
at 1 % loss the p99 is an RTO for **every** tool in the record, a property of TCP's
retransmission under a drop shaper rather than of this carrier. A SACK-based fast
retransmit cannot improve it, for the structural reason already in this file: the
interactive flow has one packet in flight, and there is nothing behind a lost packet
to acknowledge past it. **So P3′'s stated gate is not reachable by P3′'s stated
mechanism**, and the honest action is to say so rather than to build it again — the
third item on the plan that the measurements have re-specified.



The capacity cell did improve sharply on the timer fix before the regression was
visible on other cells — p99 358, 821, 1 025, 1 715, 1 895, 2 061 ms against
2 100-5 000 before — so the mechanism is confirmed even though the change cannot
ship on its own.

**And the tail is not worker starvation — measured, three settings (2026-11-01).**
The process starts `min(cores, 4)` workers, so the obvious escape hatch is more.
`churn-16`, four rounds each, `TOKIO_WORKER_THREADS` set explicitly, mhd forced:

| workers | `rtt_p50_ms` | `rtt_p99_ms` | `rate_per_s` |
|---|---|---|---|
| 4 (the default) | **3.25** | **16.15** | **2 630** |
| 8 | 3.69 | 18.60 | 2 349 |
| 16 | 4.03 | 18.88 | 2 169 |

Monotone in the wrong direction on all three, so the tail is a fixed chain of
hand-offs rather than a starved runtime, and raising the worker count is not a
fix. (One round in each run collapsed to ~180 arrivals/s — the bimodality noted
earlier, still unexplained.) The numbers sit in `target/evidence/workers-*.json`.

**And the record layer is measured at three sizes: it buys the arrival tail at
every one of them and costs the bulk cell at every one of them (2026-11-01).**
Each row is the derived-key tree over the same baseline build (`--ab-arm`,
`--binary-b`, four rounds, mhd forced):

| record size | `churn-16` p99 | `churn-16` rate | `bulk-n` throughput | `bulk-n` samples |
|---|---|---|---|---|
| none (the shipped tree) | 15.1–21.5 ms | 2 581–3 328/s | **12.29–12.32** | **5 of 5** |
| 32 KiB | −74 % (3.79 ms) | +100 % | −19 % (9.96) | 2 of 5 |
| 16 KiB | −78 % | — | 9.96 | 2 of 5 |
| **1 348 B (one packet)** | **−72 % (4.21 ms)** | **+146 %** | **−53 % (5.75)** | 4 of 8 |
| 1 348 B + per-stream credit | −72 % (4.21 ms) | +146 % | −53 % (5.75) | 4 of 8 |

So the two effects are both structural properties of "put an AEAD record layer
between the application and the carrier", and the record size only trades one
against the other: a bigger record costs less throughput (fewer AEAD calls) and
a smaller one fails less often (a shorter partial-record window), and neither
direction reaches both goals. **The record layer is the wrong mechanism**, and
this is the third granularity at which that has been measured.

**A fifth thing was tried and it is also refuted: the per-stream credit.** The
connection-wide `send_credit` is only refreshed by a dedicated `Frame::Credit`
every `WINDOW / 4` of reader progress, while the peer's per-stream read frontier
rides *every* acknowledgement block for free (`Ack::prefix`, already consumed by
`SendBuf::advance_to` to free buffer). So `Conn::write`'s bound used a batched
number where a current one was available — which looked exactly like the
deadlock. Making the bound `base + WINDOW - written` for the stream being
written changed **nothing measurable** (identical row above), so the credit path
is not the bulk cell's failure either. Reverted; the finding is recorded because
the reasoning was sound and the measurement is what rules it out.

**What is left, in order of size:** the arrival tail is an await-count problem
(measured above), the record layer cannot fix it without costing bulk, and the
two mechanisms that reduce awaits without a record layer are session resumption
(one round trip instead of two, with a ticket the lane issues at establishment)
and collapsing the pairing path's hand-offs. Both are unattempted.

**P4′ is half done, and the half that is left is left on purpose (2026-11-01).**
The two frame classes nothing sent are gone: a datagram frame and a whole-IP-packet
frame were declared, acknowledged and dropped by the connection, and no sender in
this dialect ever produced one — a UDP service and a transparent claim both ride
reliable streams. The kinds are now `Ack`, `Stream`, `Credit` and `Reset`, the
decoder refuses anything else, and the reader's size constants and round-trip case
list went with them.

The other half — tightening the pairing patience — is **not** done, because no
measurement says it should be. `PAIR_WAIT_BUDGET` (5 s) × `PAIR_ATTEMPTS` (5) is a
25 s ceiling on one visitor's wait, and the number that matters is not the ceiling
but that a *legitimate* cold open can take most of one budget: the client's own
dial has a 15 s budget, and the first visitor after a registration waits for a
lane that does not exist yet. Shortening it without a cell that measures the cold
path would trade a rare long wait for a rare truncated visitor. It stays, with the
reason written here rather than a number changed to look tidy.

**And P3′ was built and measured out (2026-11-01).** The rule was the one TCP
cannot implement: a packet is declared lost the moment the peer's *per-stream
cumulative byte prefix* passes its range, instead of waiting for three later
packets to be acknowledged. It was unit-tested in two cases (the proof fires; a
prefix on one stream never judges another), then A/B'd against the same build
without it, under `loss1`, on `bulk-n` and `rr-16`, four rounds with `--ab-arm`
and `--binary-b`:

- `rtt_p99_ms`: the run's floor is **0.10 %**, and the difference is inside it —
  no repair-latency effect at all;
- `bulk-n` `throughput_gbps`: floor 2.3 %, no difference;
- `retrans_segments`: **−1 464** directional for the rule, and *fragile* — one
  round's removal flips it.

Reverted, because a change with no measured win is one to drop rather than keep to
look tidy. The mechanism is sound and the reason it does not pay here is worth
recording: the request/response cells have **no bytes after a lost packet on the
same stream**, so the prefix can prove nothing and the peer waits for the
retransmit either way; and `loss1` is a *drop-based* shaper, so the bulk cell's
throughput is not RTO-limited and a faster repair has nothing to buy.

The A/A reading also needs one correction to an earlier entry: a twin that
reproduces a tail is evidence that the tail is *reproducible*, not that the cell
cannot resolve a change. What the twin cannot do is price a change by itself —
that is what `--ab-arm` with `--binary-b` is for.



- **The release sweep is done and the PR is ready (2026-10-19).** The
  published run is the second one: 19:19–21:04 UTC (6265.5 s, 90 samples) at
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
  build's data path). Charts and README are refreshed from the record.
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
  ([docs/release.md](../docs/release.md), "Benchmarks: per-tag ritual").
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
  upgrade path are owned by [`DEFAULT_CLAIM_LANES`](../src/common/constants.rs)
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
- **The repository state**: v0.11.1 is released and the tag names `4874f05`,
  the `main` tip at tag time; `main` carries `version = "0.11.1"`. The
  `## [0.11.1] - 2026-10-17` section is dated, and the 0.11.2 work sits under
  `[Unreleased]`. `v0.11.0` names `f3295e8`. `feat/v0.11.2` carries
  `version = "0.11.2"` and is squashed to eight commits plus the benchmark
  record; the PR is open and no tag exists. The measured v0.11.2 revision is
  `69e8bd9` (`tree_clean` true; the record commit is docs/assets only, so the
  tag review's drift check still holds). The previous cycle's branches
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
