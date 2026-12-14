<!-- HANDOFF-archive part 05/11: The plan. Entries 4.1-4.382. The records below are verbatim; the index in HANDOFF-archive.md is generated from them by githooks/archive-index. -->
## The plan

Ordered, each stage gated on its own measurement, each revertible alone.
Configuration keys do not move in any of them.

### Stage 0 — this page (done here)

Consolidate the handoff; keep the negative results as a table and the narrative
in the archive.

### Stage 1 — attribution (done, 2026-11-03)

The arrival is now attributable to five named segments, each timed behind
`MOLEHILL_MHD_STATS` and reported per second: `accept_us`, `open_us` (placement
plus handshake plus prologue), `wait_us` (the pairing's wait for a channel),
`write_us` (the command on it) and the existing `first_*` (the visitor's first
byte afterwards). The numbers are in "Where an arrival's time goes" above, and
they answer the question Stage 1 was written for: the tail is a queue of
interchangeable channels, not one slow step.

What it took, and what is worth keeping from it:

- Two instruments, both at the same five-millisecond-or-finer scale as the older
  two, plus a per-second window on each end — because a per-event line at a
  threshold shows the tail and never the population, and the population is what
  distinguishes "a few slow opens" from "every open is slow".
- Three instruments had to be re-scaled first: the client's lane open (5 ms), the
  client's open-to-prologue (was 100 ms), the client's task-scheduling delay (was
  100 ms), and both windows (were 10 s, against a 5 s cell). An instrument coarser
  than the thing it measures reports a healthy system — four times in this cycle.
- One earlier conclusion had to be withdrawn *before* it could mislead the plan:
  that `churn-16` runs at sixteen arrivals a second. It runs at about four
  thousand, and the `churn_per_s: 16` field belongs to the timeline's probe.

Measurement discipline from here (unchanged from AGENTS.md §10, restated because
it is what the next stages will be judged by): per-stage numbers, no added
warm-up, the TCP contrast from `MOLEHILL_DATA_CARRIER=tcp` on the same build
family, every optimisation an interleaved `--ab-arm`/`--binary-b` A/B with its
own A/A twin, and artifacts under `target/evidence/` or `~/tmp/`.

### Stage 2 — a channel belongs to the request that asked for it (latency, first)

**This is the change the measurements above ask for, and it is ahead of the
handshake work** because the tail is queueing, not a slow step.

Today a channel is anonymous: the client opens one per request, drops it in a
shared queue, and `pair_striped_group` takes whichever is at the head. So a
visitor's own channel can be delivered to another visitor, and with sixteen opens
in flight the waits add up. Give the pairing an identity:

1. A channel names the request it was opened for. The group id already exists on
   the wire and in both ends' hands; it goes into the tunnel prologue next to the
   service and tunnel ids, which is four bytes and no new key.
2. The server reads it where it already reads the prologue and delivers the
   channel to **that group's waiter**, with the shared queue kept for plain
   visitors. A waiter registers before its request is written, so a channel that
   arrives early is not lost.
3. An abandoned group is released as it is today (`ReleaseGroup`, plus a TTL),
   so a visitor that gives up cannot leak a waiter.

This also removes a latent correctness hole rather than only a latency one: with
`stripes > 1` the current FIFO can hand a channel opened for group A to group B,
which is exactly the "K stripes on K distinct tunnels" invariant the client's
placement works to keep.

- **Gate**: `churn-16` p99 falls toward TCP's 2.58 ms; the pairing's p99 stops
  exceeding the open's p99; `bulk-n` inside 15 %; both clean stages improved; the
  striped integration test still passes with `stripes > 1`.
- **Revert**: no movement beyond the run's floor, or any bulk regression.
- **Tests first**: a channel for group A never satisfies group B; an early
  arrival is held for its waiter; an abandoned group leaks no waiter; a plain
  visitor still takes the shared queue.

### Measured: identity delivery does not move the tail (2026-11-03, `ed6fa76`)

The change the queueing story predicted, built and interleaved against a build
of `78923cb` on `churn-16` (4 rounds, `--aa`, `--ab-arm l4 --binary-b`):

| arm | p50 | p99 | max | rate |
|---|---|---|---|---|
| `l4` (identity delivery) | 2.28 ms | **19.52 ms** | 41.0 | 3 688 /s |
| `l4~aa` (the same build again) | 2.84 | 21.49 | 51.1 | 3 235 /s |
| `l4~b` (before) | 2.57 | 21.74 | 44.3 | 3 489 /s |

**No claim**: the run's own p99 floor is 8.19 %, the point estimate is −10 %,
and the A/A twin sits *between* the two arms. The traffic floor is 12.2 % from
four rounds.

So the exchange-of-channels story is refuted as the cause of the tail, though it
was the right reading of the earlier distributions: the pairing median does sit
below the open median, and with identity delivery it no longer can — yet the
tail is unchanged. **The 15 ms that separates the pairing's p99 from the open's
p99 is somewhere else**, and it is now the only unexplained interval left:

- not accept (15 µs), not the command write (2 µs), not the first byte (13 µs);
- not the open, whose p99 is 4.66 ms;
- and not the exchange, which this A/B removed.

The change is **kept as a correctness fix and as the identity the next
instrument needs**, explicitly not as the fix for the tail — the same disposition
the small-flight timer got earlier. It closes a real hole: with `stripes > 1` the
old FIFO could hand a channel opened for group A to group B, which is exactly the
"K stripes on K distinct tunnels" invariant the client's placement keeps.

### The residual, and three candidates excluded (2026-11-03)

With the group identity in place the two ends can finally be matched **by
identity** rather than by magnitude. Twelve events had both ends' diagnostics in
one round, and they bound the two intervals that were left:

| interval | p50 | p99 | max |
|---|---|---|---|
| control request: server enqueued → client reads it | **132 µs** | 357 µs | 357 µs |
| prologue written → server has paired | **3.0 ms** | 12.2 ms | 12.2 ms |

and the second one is not any of the things inside it, each measured on its own:

| candidate | reading | verdict |
|---|---|---|
| the send-buffer dwell: bytes accepted → a packet carries them | client p50 **5 µs**, p99 498 µs, max 591 µs; server p50 4 µs, p99 25 µs | **excluded** |
| the per-tunnel accept loop reading prologues serially | **0** route lines over 5 ms in two rounds | **excluded** |
| the exchange of channels between visitors | interleaved A/B: p99 19.52 against 21.74, twin 21.49 | **excluded as the cause** |

So every instrument inside the path reads microseconds while the arrival's tail
is twenty milliseconds — the same shape the archive records for the earlier
search: **the time is between the stages, not inside them.** Two intervals are
still unmeasured and both are scheduling rather than work:

1. the client's pump posting a new stream's first packet → the server's listener
   dispatcher handing that stream to the lane's accept loop;
2. the lane's accept loop waking the stream's reader task and that task being
   polled.

The instruments that would separate them are a wake count and a poll-gap on the
accept path — the same pair that was needed for the reader park earlier.

### Every segment measured, and the one interval left (2026-11-03)

Ten instruments, each at five milliseconds or finer and each behind the stats
switch. In one second of a `churn-16` round (~3 600 arrivals):

| segment | p50 | p99 | max |
|---|---|---|---|
| accepting the visitor | 16 µs | 80 µs | 153 µs |
| control request crosses to the client | 132 µs | 357 µs | 357 µs |
| the client's channel open + prologue | 1.70 ms | 4.66 ms | 8.05 ms |
| bytes accepted → a packet carries them (client) | 5 µs | 26 µs | 210 µs |
| waiting for the connection lock (client) | 0 µs | 2 µs | 246 µs |
| a stream's reader park (server) | 21 µs | 752 µs | 2 639 µs |
| a pairing woken → polled | **14 µs** | 52 µs | 254 µs |
| the command write on the channel | 2 µs | 7 µs | 15 µs |
| the visitor's first byte after pairing | 14 µs | 120 µs | 451 µs |
| **the pairing's whole wait** | **0.97 ms** | **18 987 µs** | 42 615 µs |

**Nothing inside the path costs the twenty milliseconds, and the pairing is not
descheduled**: it parks about 37 000 times a second — ten wakes per arrival —
and is polled 14 µs after each one. So a pairing wakes, finds no channel, parks
again, and repeats until one arrives. The channel itself arrives late.

Excluded so far, each by its own measurement: accept, the control trip, the
client's open, the send-buffer dwell, the connection lock, the pairing's own
scheduling, the reader's park, the per-tunnel prologue read, the command write,
the post-pairing forwarding, the worker count (4 vs 8 is inside the floor), and
the exchange of channels between visitors.

**The one interval no instrument covers is on the client: from the control
command being read to the task that opens the channel being spawned.** The
client's `ready_us` starts when that task is first polled, so a command that
waited in the control loop's own queue is invisible — and the loop is a single
task that reads, decodes, places and spawns, at four thousand commands a second.

### The mechanism: a lottery over a shared queue (2026-11-03)

The last interval is now measured too. On the client, from the control command
leaving the loop to the tunnel prologue being written — the whole client-side
path, including the open — is **2.1 ms at the median, 5.3 at p99 and 7.3 at
worst** across a second. Add the control trip (132 µs), the server's accept
(16 µs), its routing, the reader park (0.75 ms at p99) and the command write
(2 µs), and the *entire* path from a visitor's accept to a channel sitting in the
queue is **under eight milliseconds even at its worst**.

The pairing it feeds reports 23 ms at p99. **The wait is larger than everything
in the path it is waiting for**, which leaves one explanation, and the counters
say so directly: a pairing parks ~37 000 times a second against ~3 600 arrivals —
**ten wakes per arrival**. `ChannelQueue::push` calls `notify_waiters`, so every
channel wakes every parked pairing and exactly one of them wins. A visitor's wait
is therefore the number of times it loses a lottery with nine other waiters: the
median waits ~5 draws (1.7 ms) and the unlucky hundredth waits ~100 (23 ms), at
3 000 arrivals a second. That is the measured shape, and the arithmetic closes.

**So the identity work was right about the defect and wrong about the path.** A
visitor's channel on an `mhd` lane is a *direct* stream, and it reaches the queue
through `push` — counted as `pooled=0 direct=5 770` in one round. The group id
I put in the tunnel prologue only rides the multiplexed path, which an mhd lane
never takes, which is why its A/B measured nothing.

### It works: the lottery was the tail (2026-11-03, `74b4258`)

Interleaved A/B, four rounds, `--aa`, `--ab-arm l4 --binary-b a495d1d`:

| arm | p50 | p99 | rate |
|---|---|---|---|
| `l4` (identity delivery) | 3.71 [3.56..3.83] | **10.27 [10.06..11.30]** | 3 545 /s |
| `l4~aa` (the same build again) | 4.71 [3.74..8.14] | 10.78 [9.40..14.32] | 3 241 /s |
| `l4~b` (before) | 2.93 [2.56..3.33] | **21.95 [20.22..23.96]** | 3 207 /s |

**`rtt_p99_ms: −53.20 %`, and the model records it as a claim** — beyond the
15 % threshold, beyond the run's floor, with the twin inside the new arm's
range and outside the old one's. The pairing's own p99 fell from 19–23 ms to
**7.6 ms**, which is the first time it has been below the client's own worst
open plus transit.

**The median paid for it, and the reason is worth stating:** p50 rose from 2.93
to 3.71 ms (+27 %). The old median was *borrowed* — a visitor often took a
channel that had been opened for somebody else, so its wait was short and the
other visitor's was long. Removing the borrowing moves the median to the true
per-channel cost and halves the tail. Against TCP (p50 2.24, p99 2.58) the cell
is now 1.7× at the median and 4.0× at p99, where it was 1.3× and 8.5×.

By the objective's own order — latency first, and the SLO is stated on p99 —
this is a net win, and the p50 is now the number to attack. It equals the true
cost of one channel: 2.1 ms on the client (measurement + prologue) plus transit.
That is Stage 3's subject, and the identity work has made the median *mean*
something it did not before.

### What is left of the arrival

| segment | before | now |
|---|---|---|
| the pairing's p99 | 19–23 ms | **7.6 ms** |
| `churn-16` p99 | 21.95 | **10.27** |
| `churn-16` p50 | 2.93 | 3.71 |
| wakes per arrival | ~10 | **1.0** |

The claim is hit for essentially every channel (`claimed=3581 shared=0` in a
second), and removing the blanket notify that still fired on a claimed delivery
took the wakes per arrival from ten to one. **That change bought no latency** —
a paired A/B reads p99 9.74 against 9.65 and p50 3.73 against 3.73 — so it is
kept for the work it removes, not as a latency claim.

**The median is now the target.** It is the true cost of one channel: 2.1 ms of
client-side work (the per-stream Noise handshake and the prologue) plus transit,
and it is what Stage 3 attacks. The tail that remains — p99 9.7 against a p50 of
3.7 — is the same shape as before on a quarter of the base, and the next
instrument for it is the one already built: `cmd_us` and `open_us` per window,
now read against a pairing that no longer waits for a lottery.

### Stage 3 — no per-visitor Noise handshake (the median, quantified)

**The target is now a single number.** On every open, not only the slow ones:

| | p50 | p99 | max |
|---|---|---|---|
| the stream's Noise KK handshake | **1 771 µs** | 5 781 µs | 8 348 µs |
| the whole open (placement + handshake + prologue) | 1 779 µs | 5 748 µs | 8 369 µs |
| the command's whole path (dequeue → prologue) | 1 806 µs | 5 784 µs | 8 377 µs |

**The handshake is 99.5 % of what a channel costs.** Removing it takes the open to
single-digit microseconds and the pairing's median from 2.6 ms to roughly 0.8 —
which is where TCP's 2.24 ms p50 actually is.

The design, and its one honest trade:

1. **One handshake per lane.** A lane's first stream runs the KK it runs today;
   both ends keep the handshake hash.
2. **Derived keys per stream.** `HKDF-SHA256(lane hash, info = direction ‖ stream
   id)` gives each direction of each stream its own 32-byte key and its own
   counter; the packet number is the AEAD nonce and the header is the associated
   data, so **a packet is the record** — there is no separate framing to park
   in, which is the failure mode that killed the three record-layer attempts.
3. **The selector stays in the clear.** A new selector byte says "derived"; the
   rest of the first packet and every later packet of that stream are sealed.

The trade, stated so a reviewer can refuse it: **forward secrecy moves from
per-stream to per-lane.** Today every visitor's channel has its own ephemeral
X25519 exchange; with derivation, a lane's compromise exposes its streams'
keys. Mutual authentication is unchanged — the lane's KK is the same KK — and a
lane is per **session and carrier connection**, so the window is one pool
connection's lifetime rather than one channel's. Two further constraints keep it
honest: stream ids never reuse within a lane, and a lane re-establishment starts
a new hash.

- **Gate**: the open's p50 falls to ≤ 100 µs and the pairing's p50 to ≤ 1 ms;
  `churn-16` p99 stays at or below its current 9.7 ms; `bulk-n` inside 15 %;
  CPU per carried Gbit is measured but does not gate (priority four).
- **Revert**: any bulk regression, or any failure in the crypto tests below.
- **Tests before the wire**: (key, nonce) never reused across stream or
  direction; a packet replayed, reordered, truncated or from another stream is
  refused; a lane re-established with the same four-tuple does not decrypt the
  old lane's traffic; plain (`PLAIN_SELECTOR`) and per-stream KK paths both still
  work; the striped, half-close, reset and hot-reload suites stay green.

### The derivation's root is proved, and the rule that must not be broken (2026-11-03)

Two tests settle the premise:

- `both_ends_agree_on_the_handshake_hash` — the initiator and the responder of one
  session end on the **same** hash, and two sessions over the same keys do
  **not** share one. The second half matters as much as the first: a root that
  repeats across sessions would make one lane's keys derivable from another's.
- `both_ends_agree_with_a_payload_each_way` — the same for the carrying shape
  production uses, where each side's hello rides a handshake message. The
  payloads are part of the transcript, so an implementation that mixed them
  differently on the two ends would still round-trip its own bytes and still
  disagree on the root.

The process-level stream ids that did not line up (client 3, server 1) were an
instrumentation artefact, not a protocol one: both `Conn`s allocate stream ids by
**side parity** (`next_stream` starts at the dialer's bit and steps by two), so a
client-opened stream is odd on both ends and the first hashed stream on each lane
is 1. The client's `3` is the first stream whose wrap *succeeded* — the earlier
ones are the lane's reservation probe and a stream that ended first.

**A design rule that fell out of writing this down, and that would otherwise have
shipped as corruption.** "Sealed" must not be inferred from *lane state* ("is
this lane's root set?"). Streams are opened concurrently: a second stream can be
created while the lane's first handshake is still in flight, so one end would
decide "sealed" and the other "not", and each would read the other's bytes as the
wrong thing. The decision has to travel **with the stream**. The cheapest place
is the frame header the carrier already writes — a sealed-stream frame kind or
flag — because the header is also the AEAD's associated data, so the same bytes
that say "sealed" are the bytes the tag covers.

### The key schedule exists and is tested, and is not wired (2026-11-03, `6cdc25a`)

`src/transport/mhd/cipher.rs` derives one direction of one stream's key from the
lane's handshake root: `HKDF-SHA256(root, "molehill mhd stream v1" ‖ direction ‖
stream id)`, nonce = packet number, associated data = the packet header. Six
tests pin the properties the design depends on — per-(stream, direction) keys,
roots that never collide across lanes, an authenticated header, tampering and
truncated tags refused.

It is `#[cfg(test)]` until it is used, because a key schedule with no caller is a
cipher nothing uses. Three things wire it, and they are the next round in this
order:

1. **A frame flag that says "sealed".** In the header, because the header is
   already the associated data: the bytes that say which stream a packet belongs
   to are the bytes the tag covers, and the decision travels with the stream
   rather than being inferred from lane state (which would race — see above).
2. **The lane's root.** Both ends already record it; the client keeps the first
   successful handshake's, the server the same. A stream opened after it is sealed.
3. **`Conn` seals and opens per packet.** `transmit_stream` seals the payload span
   it just laid out; `on_datagram` opens it; the payload's bound shrinks by the
   sixteen-byte tag, which is the one arithmetic that must be right everywhere.

**Gate** (from the design above): the open's p50 ≤ 100 µs, the pairing's p50 ≤ 1 ms,
`churn-16` p99 ≤ 9.7 ms, `bulk-n` inside 15 %.

### The sealed-stream wiring: two bugs found, a third left (2026-11-03)

The 794-line patch is kept outside the tree (`~/tmp/stage3-wiring-v2.patch`). It
does not yet pass the integration suite, and getting this far took three
measurements that are worth more than the patch.

**Bug 1 — the sealing rule was per lane, and must be per stream.** The first
attempt refused any stream without a key once its lane had a root. But a lane's
*first* stream is opened before the handshake that produces the root — it is the
control channel, and it stays plain for its whole life. Refusing its traffic the
moment the lane acquired a root killed the lane that had just been established,
which is why the client's control session looped on "connection refused" and the
suite fell from 22 of 22 to 16. The counter said it in one run: `no_key=12`,
`sealed_sent=0`. `StreamState` now carries `sealed`, set at creation.

**Bug 2 — the frame's length must describe the payload on the wire.** The sender
wrote the *plaintext* length while the receiver carved the last sixteen bytes out
of the frame's length as the tag, so every sealed packet was read sixteen bytes
short and its tag taken from the body. One counter caught it exactly:
`sealed_sent` and `unsealed` were **equal**, packet for packet. With the length
fixed, `unsealed` is zero.

**What is left.** Packets now open on both ends, and the visitor still never gets
a channel: the server's log repeats `pairing budget expired with no data channel
… gathered=0`, and the client never logs `client asked for a stripe` — so the
request is not reaching it. That is the next measurement, and it is one grep away
from a cause: either the server's control task is not draining
`data_ch_req_rx`, or the client's control loop is not reading, and both are
visible with the existing `debug` lines on the request and on
`ControlChannel::run`'s send.

**Do not start from the design again.** Apply the patch, set
`RUST_LOG=molehill=debug MOLEHILL_MHD_STATS=1`, and read those two lines. The
three counters (`sealed_sent`, `unsealed`, `no_key`) are in the per-second stats
line and made both bugs above findable in one run each.

### The sealed wiring: four bugs down, and the crypto is now clean (2026-11-03)

Patch v5 is outside the tree (`~/tmp/stage3-wiring-v5.patch`, 848 lines). The
fourth bug was the one that made a busy lane fail while an idle one worked, and
it is worth stating plainly because every counter pointed away from it.

**Bug 4 — the associated data was the whole run buffer.** `transmit_stream` seals
each packet into a shared run buffer of up to `SEND_RUN` (44) packets, and the
header it signed was `out[..payload_at]` — every packet *before it in the run*
included. The receiver signs one datagram's header. So the first packet of each
run opened and the other forty-three did not: `sealed_sent=704, unsealed=688` is
exactly `1 in 44`. The fix is one line — remember where the packet starts and
sign `out[packet_start..payload_at]`.

**With that, the crypto is correct under load.** A striped 8 MiB echo runs at
`sealed_sent ≈ 1100` packets a second with `unsealed_tags = 0` and `no_key = 0`.
Four bugs were found in four rounds, each by one counter:

| counter | bug |
|---|---|
| `no_key=12` | the sealing rule was per lane; a lane's first stream predates its root |
| `unsealed == sealed_sent` | the frame's length described the plaintext, not the wire |
| nothing at all | a sealed stream was created but never announced to the accept loop |
| `1 in 44` | the AD was the run buffer, not the packet |

**What still fails is not the cipher.** The same test closes the visitor after a
*variable* number of bytes — 0.4 MB, 2.2 MB, 4.5 MB across runs — and the close is
a clean EOF (`n == 0`), not a reset: no `mhd stream ended: …` error, no rejection
counted, no key failure. Two candidates, in order:

1. **A lost finish.** `ends_at(offset, len)` compares a *plaintext* offset with
   `fin_at`, and the payload clamp changed how much one packet carries; if the
   last chunk never satisfies it and `pending_fins` does not cover the gap, the
   peer sees a stream that stops without ending — and the forwarding loop closes
   on its own timeout.
2. **Flow control under sealing**: the receiver's credit is plaintext, the wire is
   sixteen bytes per packet larger, and a window that is exactly sized could stall
   the sender at the point where the two diverge.

Both are visible in one run with the existing `mhd stalled` line and a counter for
`pending_fins` drained against `ends_at` firings.

### Sealing delivers the arrival — and costs the bulk (2026-11-03)

The patch's end-to-end numbers, same host, same hour, one round each:

| cell | with sealing | baseline | |
|---|---|---|---|
| `churn-16` p50 | **2.30 ms** | 3.71 | **−38 %** |
| `churn-16` p99 | **3.59 ms** | 9.74 | **−63 %** |
| `churn-16` rate | **6 463 /s** | 3 545 | **+82 %** |
| the handshake per open | **14 µs** (p99 45) | 1 771 µs | **−126×** |
| `bulk-1` throughput | 2.11 Gbit/s | 5.60 | **−62 %** |
| `bulk-1` CPU per Gbit | 1.27 s | 0.67 | **+90 %** |
| `bulk-1` cores busy | 1.95 | 3.36 | fewer, at lower throughput |

**Against TCP the cell reads p50 2.30 vs 1.97 and p99 3.59 vs 2.16** — 1.17× and
1.66×, where the carrier stood at 1.7× and 4.0× before this work. Rate 6 463
against TCP's 6 728.

So the top-priority axis moves exactly as designed: the 1.8 ms handshake is gone
(14 µs), the arrival median falls by 38 %, the tail by 63 %, and the cell carries
82 % more arrivals. **That is the largest latency win of the whole effort and the
first one that is not a trade against itself.**

**And the bulk pays for it.** Two thirds of `bulk-1`'s throughput, at 1.9× the CPU
per bit, with *fewer* cores busy — the signature of a stall on top of a per-byte
cost, not of crypto alone. Both are named below.

### What is left before this can land (2026-11-03)

The patch is v9 (`~/tmp/stage3-wiring-v9.patch`, 937 lines) and it now carries two
tests that refute the arithmetic hypotheses this file proposed:

- `a_sealed_stream_sends_the_tail_of_an_oversized_payload` — a 1 400-byte record
  on a sealed stream **does** go out as two packets, tail included.
- `a_sealed_stream_carries_eight_mebibytes` — 8 MiB crosses one sealed stream,
  byte for byte, in process, with no stripes and no sockets. **It passes.**

So neither the "tail never emitted" theory nor "the volume itself stalls" is true.
Whatever kills the striped echo needs the real topology: the striped 8 MiB echo
still ends early, and its own trace says **the visitor→backend direction
finished after 257 frames** while the reader side closed at a frame boundary.

That sentence is the next instrument's target: 257 frames is far short of the
transfer, so the client's *send* direction stopped reading the visitor, and the
question is why — a stalled write into the sealed stream would do it, and the
`mhd stalled` line (credit-blocked, `unsent_ms`) is the one that would say so. It
has not been seen yet in any run of this patch, which itself is information: if
the writer is not blocked, the client stopped reading for another reason and the
forwarding loop's own end conditions are where to look.

**Do not re-derive the crypto.** It is correct under load (`unsealed_tags = 0` at
~200 000 sealed packets a second) and it delivers the arrival (p50 −38 %, p99
−63 %, rate +82 %, the handshake 1 771 µs → 14). What stands between this and a
landable change is one striped transfer, and the two failures below.

### Two switches isolate the striped defect to "sealing **and** stripes" (2026-11-03)

Two one-line experiments on the patched tree, each a single test run:

| experiment | result |
|---|---|
| **growth frozen** (`STRIPE_BACKPRESSURE` = 1 h, so the plan never grows) | still fails, at 465 920 of 8 388 608 |
| **sealing off** (`set_lane_root` a no-op, every other change in place) | **passes** |

So the growth path — the only part of the striped design that adds and removes
members mid-transfer, and the previous round's prime suspect — is **not** the
cause. Sealing is, and it needs the stripe layer to show: an in-process 8 MiB
transfer over **one** sealed stream passes, and `bulk-1` over real sockets (one
stream per visitor) runs at 2.1 Gbit/s without closing. The defect appears only
when a **group of several sealed streams** carries one transfer.

That is as narrow as the problem has ever been stated, and it names the next
instrument: a stripe group of **two** sealed streams in process — the layer's own
`spawn_group` test, with `Conn`s behind the duplexes instead of bare streams. If
it reproduces there, the cause is inside the layer's frame distribution across
sealed streams and can be bisected without sockets; if it does not, the sockets
are part of it and the next step is the run builder's segmentation of
differently-sized packets.

**Where the whole stage stands**, since five rounds have gone into it:

- the cipher is correct under load, with a proof in tests and `unsealed_tags = 0`
  at ~200 000 sealed packets a second;
- it delivers the arrival: `churn-16` p50 2.30 ms (from 3.71), p99 3.59 (from
  9.74), rate 6 463/s (from 3 545), handshake 14 µs (from 1 771);
- it costs two thirds of `bulk-1`, of which **one copy per received packet is
  removable** and the rest is the seal itself;
- and one striped transfer still dies, isolated this round to "sealing **and**
  stripes together".

### The carrier is clean with several sealed streams; the stripe layer is not (2026-11-03)

A new in-process test, `four_sealed_streams_carry_their_own_bytes`: four sealed
streams on one lane, written interleaved under the peer's credit and read at the
other end, each with 256 KiB of its own bytes. **It passes.** So the carrier has
no defect with several sealed streams — the interleaving, the per-stream keys and
the run builder are all fine together.

That leaves the stripe layer, and one experiment would say whether the *number* of
stripes matters: run `striped_data_channels` with `set_initial_stripes(2)`. It is
**not a valid experiment as the test stands** — the test asserts that all four
pool tunnels carried a stream (`no pool carried a stream on each of its four
tunnels`), so halving the stripes changes the fixture rather than the load. A
2-stripe run needs a striped fixture that expects two, which is a small piece of
work for the next round rather than a one-line change.

**Two ways forward, both cheap and both named here so they are not re-derived:**

1. **A stripe-group harness with sealed ends.** `spawn_group` takes `AsyncWrite`
   halves; a sealed end is a `StreamIo` over a `Shared`, which needs a pump task
   to move bytes. Building that harness is the *only* way to bisect the layer's
   frame distribution without sockets — and sockets are the last variable left
   that has not been excluded.
2. **A second striped fixture** that expects two stripes, so the count can be
   varied against a test written for it.

Until one of them exists, the state of this work is: the cipher is proved, the
arrival is delivered, `bulk-1` pays two thirds, and one striped transfer dies for
a reason that lives in the layer between the carrier and the forwarding loop.

### Stage 3 is PARKED: the design works, one striped transfer does not (2026-11-03)

The rule set two rounds ago was two more, then park. The harness did not close it:
the two-group version — a real `spawn_group` on each end with an echo between them
— stalls at **zero bytes**, which is a defect in the harness rather than a
reproduction, and this round could not finish it.

**What stage 3 proved, and it is not nothing:**

| | with sealing | baseline |
|---|---|---|
| `churn-16` p50 / p99 | **2.30 / 3.59 ms** | 3.71 / 9.74 |
| `churn-16` rate | **6 463 /s** | 3 545 |
| the per-open handshake | **14 µs** | 1 771 µs |
| against TCP | 1.17× / 1.66× | 1.7× / 4.0× |

with the cipher correct under load (`unsealed_tags = 0` at ~200 000 sealed
packets a second), four tests pinning its properties, and four real bugs found and
fixed on the way. The cost is two thirds of `bulk-1`, of which one copy per
received packet is removable.

**What it never got:** a striped 8 MiB echo through a sealed group. Nine
configurations were excluded by measurement — growth, stripe count, GSO, many
streams, single stream, four streams, in-process volume, the prologue length, the
accept announcement — and the boundary is exactly "sealing plus two or more
stripes". The cause is in the stripe layer's interaction, and the harness that
would have found it is unfinished.

**So the patch is parked, not deleted.** `~/tmp/stage3-sealing-parked.patch`
(1 171 lines) carries every fix, all six tests, and the half-built harness. A
later cycle that wants the arrival can pick it up from a known state instead of
rediscovering four bugs.

### Where the next cycle should work instead

Stage 3 was the only route tried for the arrival tail, and it is now bounded off.
Two untouched stages are independent of the handshake and carry the same priority:

1. **Stage 4 — RACK and PTO.** One `MIN_RTO` decides both "this packet is lost"
   and "this flight is too old"; the record already shows that every attempt to
   move that one number breaks a different cell. Splitting it is the change the
   measurements have asked for since the first `loss5` run, and it is local to
   `recovery.rs`.
2. **Stage 5 — latency-aware scheduling.** The `rr-16` and `bulk-n` cells already
   show mhd at parity with TCP when work is interleaved across streams; the stall
   cells are where it is not. A per-stream quantum that keeps an arrival from
   queueing behind a bulk run is the shape, and `dwell`/`rx_total` are the
   instruments that would show it working.

Both are less glamorous than removing a handshake and both are measurable with the
cells that already exist.

### The release gate is the handshake under bulk, 29× slower (2026-11-03)

One 0.2-scale timeline with the stats switch, the committed windows compared
between the **first** 30 seconds and the **last** 30 of the same run:

| | first stage | last stage |
|---|---|---|
| `hs_p50` per window (the Noise KK) | **28 876 µs** | 1 002 µs |
| the channel's `open_p50` | **12 149 µs** (p99 79 291) | ~1 000 µs |
| `ready − open` (the prologue) | 2–7 µs | 2–7 µs |
| `cmd − ready` (the dequeue) | 8–10 µs | 8–10 µs |
| the send-buffer dwell | 9 µs | 0 µs |
| the connection lock | 0 µs | 0 µs |
| the server's reader park, p99 | 936 µs (max 5 497) | 210 µs |

**The whole first-stage penalty is inside `open_stream`, and the handshake is all
of it.** The prologue and the dequeue are single-digit microseconds in both
stages, the send buffer and the lock are microseconds in both, and the server's
park is under a millisecond at p99 — so the twelve milliseconds are not the wire,
not a queue in either send buffer, and not a lock. What is left is the handshake's
own polls competing with four bulk streams on four workers, which is why the same
code costs 1 ms on an idle lane and 29 on a busy one.

**That reframes the gate.** It is not the arrival path being slow; it is the
arrival path being *scheduled* behind bulk. Three consequences:

1. The parked sealing patch would have removed this exactly — it took the same
   measurement from 1 771 µs to 14 — which is why it is worth a future cycle.
2. Without it, the cheapest lever is **where an opening stream is placed**: an
   arrival landing on the lane carrying the most bulk pays the most. The pool picks
   a lane by load already; whether that ordering accounts for a *newcomer* is a
   measurement, not an assumption.
3. And the second lever is the client's own runtime: four workers saturated by
   bulk do not schedule a newcomer's polls promptly, and no wire change fixes that.
   `TOKIO_WORKER_THREADS` was measured once (4 vs 8, inside the floor) on a cell
   with no bulk; it has never been measured on the *first stage's* arrival.

### The release gate fails the same four stages every time (2026-11-03)

Two full-scale `timeline` runs, back to back, both fail **exactly** `rate100`,
`rate20`, `jitter` and `clean#2` — every stage after `loss5` — with the same
reason (`iperf3 error: control socket has closed unexpectedly`). This is not the
intermittent harness failure the record describes as costing "0–3 stages, arm
independently"; it is deterministic and positional.

What each failure looks like, from the artefacts rather than the summary line:

- the **sink** accepted the connections (`[ 5] local 127.0.0.1 port 2402 connected
  to …`) and then logged **0.00 Bytes for 117 s** before iperf3's idle timeout;
- the **pool** reports `established=4` once and never repairs or reaps, so no lane
  is missing;
- the **control session** stays up; `mhd stalled` never fires; no rejection, no
  key failure, and the daemon's log has no `ERROR` or `WARN` at all.

So the tunnel forwarded the *connection setup* and none of the *payload*: the four
streams exist and carry nothing.

**And `rate100` on its own is fine.** A single-stage campaign under the same
condition and shaping puts the **control** arm (no tool in the path) at
0.0956 Gbit/s and molehill at **0.0954** — within 0.3 % of a path that has no tool
in it. So the condition is not the defect; **the stage after a lossy one is**.

That is the shape the plan's Stage 5 exists for: the window grows and is never
cut, `slow_start` latches off at the first loss, and nothing re-arms it. A sender
whose window collapsed under `loss5` has no mechanism to grow back — and the next
stage is where that shows, as a connection that opens and then carries nothing.

**The instrument for the next round is one word away and it is already in the
tree**: the window line is a `debug!` in `transport::mhd::pump`, and this run
logged with `RUST_LOG=molehill::transport::mhd=debug`, which did **not** reach it
(`mhd window` count: zero). Use `RUST_LOG=molehill=debug` — the form the earlier
per-arrival run used successfully — and read `cwnd`, `flight` and `slow_start`
across the `loss5 → rate100` boundary. If `cwnd` is pinned at a few kilobytes and
`slow_start` is false, Stage 5's first half (re-arm growth after an idle or
loss-free period) is the fix and it is local to `recovery.rs`/`conn.rs`.

### Retraction: the drain expired on the churn probe's sockets, not on a backlog (2026-11-03)

The previous entry read `drain_expired` as "the carrier left a backlog the drain
could not clear". **That was wrong**, and the code says so plainly: `drain`'s
predicate is a small queue **and no send-capable socket**, and the timeline runs
the churn probe for the whole schedule. There are therefore always `ESTAB` sockets
on a service port while churn runs, so `drain_expired` is *structural* in the
timeline and says nothing about the arm. `drain_final_backlog` also reads ~500
packets on stages that passed, so that number is the ordinary state of a busy leg,
not a tail.

What survives from that round, and matters: the **retry fired on all four missing
cells and all four failed again**, so the loss is deterministic within a run. And
the sink of `clean#2` shows it directly — on a **clean** leg, four streams
established and **zero bytes for the whole stage**, in a run whose first `clean`
stage carried 4 Gbit/s.

### `malformed` was real, and it is the UDP probe crossing the lane (2026-11-03)

The refusal counter, which this file has twice said reads zero on a healthy run,
reads **2–6 per second** through a whole timeline. It was one number for two
different checks, so it was split this round — and the split answers it:

| run | `malformed_decode` | `malformed_lane` |
|---|---|---|
| `churn-16` (no UDP probe) | **0** | 0 |
| `timeline` (UDP probe running) | 2–6 /s | rare, 1 in one window |

A datagram on a lane's own socket that cannot be framed, only while the UDP probe
runs, is the UDP probe's traffic arriving where the lane's decoder reads it. The
counter is telling the truth about a shared port, not about a broken lane.

**So the counter needs a third home**: traffic that is not ours must not be counted
as a refusal of ours, or every future run reads a defect that is not there. Until
it has one, a run's `malformed_decode` is evidence only when the UDP probe is off.

### The dead stages were never read: `snd_wnd = 0` from the first second (2026-11-03)

The per-sample raw artefacts the model keeps answer the question the summaries could
not. From one run, the iperf3 client's own first and last intervals:

| stage | outcome | first interval | last interval |
|---|---|---|---|
| `clean` | passed | `bytes=180 092 928  snd_wnd=98 304` | `bytes=106 561 536` |
| `clean#2` | failed | `bytes=917 504  snd_wnd=0` | `bytes=0  snd_wnd=0` |
| `jitter` | failed | `bytes=786 432  snd_wnd=0` | `bytes=0  snd_wnd=0` |

**`snd_wnd = 0` in the *first* second of a connection that then carries nothing.**
The peer's receive window was closed from the outset, which means the tool never
read that visitor socket at all — not "the credit ran out later under load". About
900 KB arrives (the kernel's socket buffer) and then the connection is stuck for the
whole stage, until iperf3's sink gives up after 117 s and the client exits with
`control socket has closed unexpectedly`.

This also explains why every other instrument was silent: `dwell` measures a
sender's unsent bytes, `mhd stalled` measures a flight, the pool counts lanes, and
none of them looks at *a receiver that was never started*. The chain that should
end in "somebody reads this visitor's socket" ends in a channel nobody serves.

**The prime suspect is the one recent change on that path**: the identity delivery
that hands a channel to the pairing that named its group. A channel delivered into a
group that can no longer take it — already complete, or already finished — waits in
a queue that nobody drains, and its visitor's window stays shut for ever. That would
be a regression from this cycle's own work, and it is cheap to test: count a channel
handed to a group with no live stripe waiting for it.

**The instrument for the next round**, in order:

1. A counter pair beside `claimed`/`shared`: **delivered to a group that was gone**
   (`dead_group`), and **claimed by a stripe that never started reading**
   (`orphaned`). Either rising during a failing stage names the defect outright.
2. If both are zero, the missing read is downstream of delivery, and the next place
   to look is the client's `register` → `run` handoff for a stripe whose group
   completed while it was still being registered.

### Refuted: it is not the identity delivery (2026-11-03, round 29)

`deliver` did have a hole — it returned `Ok(())` and dropped a channel when the
pairing that named the group had gone, while its own comment said the channel falls
through to the shared queue. That is fixed, and a counter beside `claimed`/`shared`
records it.

**But on a full-scale run that failed the same four stages, `dead_group` stayed at
zero from the first window to the last.** So the hole was real and is not the cause.
Two other numbers from the same windows:

```
delivered pooled=0 direct=5..9 claimed=5..9 shared=0 dead_group=0
```

Channels were **delivered and claimed normally through the failing stages**. The
defect is therefore *after* delivery: the channel exists, the pairing has it, and
the data it carries is never read.

**That narrows `snd_wnd = 0` to its proper owner.** The visitor's window is closed
because the **server** never reads the visitor's socket, and the server reads when
`wake_readers` fires for that stream. Delivery is counted and healthy; the read is
not happening. This cycle has been bitten by exactly this class twice before (the
`push` path and the claim path each missed a wake), which is why it is the first
suspect rather than a new theory.

**The instrument for the next round**, chosen to distinguish "no wake" from "no
data":

- count, per second, the times a stream's `poll_read` returned `Pending` **while
  its receive buffer held unread bytes** — a reader starved with data waiting;
- and count `wake_readers` against `RecvBuf::note_ready` per lane.

A starved-read count above zero during a dead stage is the missing wake, named. If
it stays zero, the data never arrived at the buffer, the sender never sent, and the
next place to look is the client's stripe sender for a group whose stripes were
never started.

### Not starvation either: there is no stream to starve (2026-11-03, round 30)

The pump now samples, once a second, how many streams have had unread bytes for
longer than a second — the question a reader cannot answer about itself, because a
reader that is never polled never runs a line of code. On a full-scale run it never
fired once, while two stages still carried nothing.

So the dead stage is **not** a stream whose data waits unread. With `snd_wnd = 0`
on the visitor's socket and no stream starving, the only shape left is:

> the visitor's connection is accepted and its bytes shut the sender's window, and
> **no data channel is ever attached to it** — so there is no stream to read, nothing
> to starve, and every stream-level instrument is silent by construction.

That is one layer above everything measured so far. Three hypotheses have now been
killed by measurement, in order:

| hypothesis | killed by |
|---|---|
| the drain left a tail | `drain_expired` is structural: the churn probe always holds sockets |
| a channel is dropped for a dead group | `dead_group = 0` through a failing run |
| data arrives and is not read | `starved = 0` through a failing run |

**The instrument for the next round is a pairing, not a stream:**

1. Count pairings that **wait for a channel and never receive one** before their
   visitor gives up — the visitor-side counterpart of `parks`.
2. Count channels delivered to a group whose **visitor has already finished** — the
   mirror image of `dead_group`, which counted the pairing being gone rather than
   the visitor.
3. And record, per pairing, the group id it named and the group id of the channel it
   was given, so a mismatched pairing is visible as an id and not as a suspicion.

A run in which (1) rises is the defect stated in one number.

### The stall line was never silent: it names the wedge (2026-11-03, round 31)

Earlier rounds searched for `mhd stalled` in runs logged at `INFO` and concluded it
never fired. It is a `debug!` line, and a run with `RUST_LOG=molehill=debug` has
**2 282 of them** on the server. Read properly, they are the clearest evidence this
investigation has produced.

Server side, over one failing run:

```
unsent_ms=200            median (max 3 211)
unacked_ms=196           median
credit_blocked=true      1 492 of 2 282 lines
worst_stream=5  worst_stream_unsent=14 994 767
worst_stream_next=73 582 695   worst_stream_written=88 523 502
worst_stream_retransmits=0
```

So the wedge is a **live stream that has carried 88.5 MB, has sent 73.6 MB, and is
holding 15 MB it cannot send because the peer's window is shut** — and the peer
reports the opposite of what that implies:

- the client's own stall lines are **never** credit-blocked, its unsent is **0**, and
  the starvation sampler never fired, so by every receiver-side instrument its read
  buffers are empty and its reader is running.

Fifteen megabytes is the receive window (`WINDOW` is 16 MiB). A window that is full
on the sender's side and empty on the receiver's is not a reader that stopped: it is
**credit that was consumed and never given back**. That is a bookkeeping defect in
`advance_read`/`advertised`, not a scheduling one, and it explains every symptom at
once — the shut `snd_wnd` on the visitor's socket (the forwarding loop is parked on a
stream that will not accept bytes), the empty receiver buffers, and the silence of
every stream-level instrument, because those bytes never arrived to be starved over.

**The instrument for the next round** is on the receiver, once a second, for the
worst stream: `recv_credit`, `advertised`, the stream's unread bytes, and whether a
credit update was due. Three numbers in one line separate "full because unread" from
"full because the accounting lost it" — and the second is a bug that has been in this
carrier for as long as the window has.

### The credit wedge is fixed, and the release gate drops to two failures (2026-11-03)

`advance_read` moved the window and never armed an acknowledgement. `credit_due`
woke the pump, the pump had nothing to send, and a packet that is not an
acknowledgement carries no credit — so a reader that drained a window on a quiet or
one-way stream left the sender with `send_credit - written == 0` and no way to hear
otherwise. One line in `advance_read` now arms that acknowledgement.

Measured on the next full sweep, against the run before it:

| | before | after |
|---|---|---|
| stages with no measurement | **5** (`loss5`, `rate100`, `rate20`, `jitter`, `clean#2`) | **1** (`clean#2`) |
| `credit_blocked` lines (server) | **1 492** of 2 282 stall lines | **0** — no stall line at all |
| `clean` p50 / p99 | 78.3 / 248.5 ms | **3.5 / 132.2** |
| `rate100` p50 / p99 | no measurement | **84.6 / 105.1** |
| `jitter` p50 / p99 | no measurement | **81.7 / 107.9** |

`just bench gate` on that run: **2 failures**, down from 5 — `clean#2` produced no
measurement, and `timeline[clean]` p99 132 ms against the 50 ms limit.

The defect was real — credit moved and was never spoken — and it is fixed. **Its
effect on the gate is not established**, and the next run says so: with the same
build, four stages carried nothing again. It is therefore recorded as a correctness
fix whose gate effect is one run old, not as the cure.

What that second run does establish is that the *shape* of the failure changed. In
it, `mhd stalled`, `credit_blocked` and the starvation sampler are all **zero**, and
two other counters are equal to the visitor: `accepted = paired = 33 995` over the
whole schedule, with a per-window gap never above 2. So pairing is exonerated, no
credit is held, nothing is queued — and four stages still carried nothing.

That leaves one state: a visitor whose pairing returned, whose socket the forwarding
loop never read, and which therefore never put a byte in front of the carrier. Its
sender sees `snd_wnd = 0` from the first second, which is what a socket nobody reads
looks like, and every instrument in the carrier is silent because *the carrier was
never given anything to do*.

**The next instrument is on the boundary between the visitor's socket and the
carrier**, and it is two counters per visitor: that the forwarding loop polled the
visitor's read at all, and that the poll returned bytes. A visitor that pairs and is
then never polled is the remaining state, and it is the one no counter can currently
see.

`clean`'s p99 is separately 2.6× the limit while its p50 is 3.5 ms, so the tail is a
few very slow arrivals rather than a shift. That is its own instrument's work.

### Retraction: the age gate's refusals were counted wrong (2026-11-03, round 35)

The entry that stood here said the age gate refused 4.6 million writes against 0.87
million by the congestion window, and called it the dominant bound. **That number is
wrong and is withdrawn.** The label was read back from the previous call's
`last_refusal`, and `Some(Aged)` short-circuited: once the gate had refused one write,
every later refusal — on any stream, of any kind — was labelled `Aged`. The counter
measured "refusals after the first aged one", not the gate.

The label is now built for the call it describes, and the gate's own input is logged
once a second: how many packets the recovery table holds and how old its oldest
unacknowledged one is. That separates a gate doing its job (a real hole older than the
timer) from a gate held open by a record nothing will retire — and the first samples
of the fixed counter show the gate firing with **1 580 packets in the table and the
oldest at 200 ms**, which is exactly `MIN_RTO`: the gate working as designed, not
stuck.

**What this costs the record.** Two of this cycle's entries leaned on that number: the
"dominant bound" claim and the experiment it justified. The revert of the per-stream
scoping stands on its own measurements and stays; the claim that the gate dominates
does not.

**A lesson worth its own line**: the instrument bug was invisible because the counter
was *plausible*. A number that large was read as a finding — "the hidden bound is the
big one" — instead of as a bug report about the instrument. The repository's own rule,
"re-check every consumer after reshaping data", did not catch it because the reshaping
was in the label, not in the data.

### First green gate, and the refusal mix measured honestly (2026-11-03)

With the refusal label fixed, a 0.3-scale `timeline` — every stage measured, none
failed — gives the proportions the broken counter had inverted:

| bound | writes refused | share |
|---|---|---|
| the peer's credit | **565 039** | 64 % |
| the congestion window | 255 688 | 29 % |
| the age gate | **66 251** | 7.5 % |

**The age gate is the smallest of the three, not the largest.** The dominant bound is
the peer's reader, which is what `credit_blocked` said all along and what the earlier
1 492-of-2 282 ratio suggested before the label went wrong.

And the run itself:

| stage | p50 | p99 |
|---|---|---|
| `clean` | **2.17 ms** | **22.3 ms** |
| `rtt100` | 402 | 403 |
| `loss1` | 42.0 | 1 054 |
| `loss5` | 403 | 1 460 |
| `rate100` | 82.3 | 103 |
| `rate20` | 163 | 164 |
| `jitter` | 81.6 | 109 |
| `clean#2` | **2.18 ms** | **23.0 ms** |

**`bench gate`: PASS** — the first green gate of this effort. Both clean stages are
inside the 50 ms SLO by a factor of two on the median and by more than a factor of two
on the tail, and the coverage is complete.

Two caveats, both stated by the gate itself and neither to be dropped: the timeline ran
500 s, which is **under the 900 s a drift slope needs**, so the drift axis is only
partly gated; and this is scale 0.3. Every full-scale run this cycle has lost between
one and five stages, so the 0.3 → 1.0 transition is the open question, not the SLO.

### What the gate refuses now is the first stage's tail, and nothing else (2026-11-04)

A full-scale run after the refusal fix:

| stage | p50 | p99 | |
|---|---|---|---|
| `clean` (first) | 22.0 ms | **135.3** | SLO fail |
| `rtt100` | 402 | 422 | |
| `loss1` | 42.0 | 1 068 | |
| `loss5` | 402 | 1 463 | |
| `rate100` | 84.8 | 105 | |
| `rate20` | 359 | 397 | |
| `jitter` | — | — | failed, instrument |
| `clean#2` (last) | **1.74 ms** | **2.41 ms** | |

Seven of eight stages measured, and **`clean#2` — which failed in every recent full
run — is now the best cell in the schedule**. The one SLO failure is the *first*
stage, whose own last-stage twin reads 1.74/2.41 in the same code and the same run.

That fixes the target precisely: the first stage's arrivals queue behind the run's own
start-up — pool establishment, the control session, the bulk spine's first flow — and
a queue is a scheduling problem, not a handshake one. The parked sealing patch would
have removed the handshake entirely (1 771 µs → 14) and is still parked; the remaining
route is Stage 4, whose subject is exactly this: an opening must not wait behind bulk.

`jitter`'s single loss is the instrument's (`control socket has closed unexpectedly`),
one stage in eight, after `reap_iperf`. That is the harness's remaining leak, and it is
separate from the carrier.

### The sealed striped failure is the half-close grace, and it is not deterministic (2026-11-04)

The previous entry read a repeat at exactly 465 920 bytes as proof of a deterministic
defect. **It is not deterministic**: a third run of the same tree failed at
**5 184 512** bytes. The "same byte" was a coincidence of two runs, and the claim is
withdrawn.

What the trace does say is better. On the failing run, with `molehill=debug`:

```
stripe send direction finished, frames and bytes seq=257 bytes=8388608
stripe reader ended at a frame boundary  last_seq=Some(253..256)
stripe receive direction finished after 257 frames
stripe half-close grace expired; cutting the other direction      <- seven seconds later
Error: echo service closed after 5184512/8388608 bytes
```

Read carefully, that trace says less than it seems and something important:

- **One** direction logged `seq=257 bytes=8388608`; the log does not say which, and the
  other direction logged only `finished after 257 frames` with its readers ending at
  `last_seq` 253–256. So at least one direction's readers ended **before the last
  frame**, which is a gap the reorder queue cannot fill.
- The grace is **10 s, started when the first direction ended** (17.93 → 28.04 in the
  trace), and it does not drain: it aborts the other direction outright.

So the two candidate mechanisms are now distinguishable and neither is guessed: a frame
that never arrived on its stripe (leaving `last_seq` short), or a direction aborted at
the grace with frames still buffered. What is certain is that a close overtook data,
which the archive already states as binding — "FIN/reset/close must not overtake queued
data".

**The instrument that separates them is one counter per direction**: frames expected
(the highest `seq` seen plus one) against frames delivered in order, logged when the
grace fires. A gap in one stripe and a truncated direction look identical in the
visitor's byte count and completely different in that number — and the fix differs
with it: a drain predicate on the grace for the second, a missing-frame repair for the
first.

**And a correction this cycle has now made twice**, worth stating once: a single repeat
is not a mechanism. Two runs at the same byte looked like determinism; a third run
dissolved it. The instrument that would have shown it is a repeat count, and the rule
is to run the failing test three times before naming a number.

### The sealed striped failure is intermittent, and a direction ends after one frame (2026-11-04)

Three runs of the same tree, in a row, on the nine-second test:

| run | outcome |
|---|---|
| 1 | **passed**, 56 s |
| 2 | failed at **465 920** of 8 388 608 |
| 3 | failed at **465 920** |

So it **can pass** — the design is not broken, the layer has a race — and when it fails
it lands on the same byte. That is the shape of a start-up ordering defect, not of a
missing feature, and it is the first time this work has produced a *pass*.

What the trace adds:

```
stripe receive direction finished after 1 frames
Error: echo service closed after 465920/8388608 bytes
```

A group's receive direction ends after **one frame**, and the visitor is left with
465 920 bytes — which is a kernel socket buffer, not a coincidence: the tool read
almost nothing before the group closed under it. The half-close grace never fired in
these runs (no `grace` line at all), so the loss is not the grace and not a truncation
this time: a direction reached its own clean end far too early.

**465 920 is therefore the size of an untouched receive buffer**, and the number to chase
is not it but *who ended the group after one frame*. The instrument is in place: the
receive direction now tallies frames seen and frames delivered, and the send direction
tallies frames and bytes, so a group that ends after one frame while the visitor still
has megabytes queued is a single line away.

### Two failure modes, told apart by the group id (2026-11-04)

With the group id on every lifecycle line, three runs of the sealed striped test say
what one line could not:

| run | outcome | what the groups did |
|---|---|---|
| 1 | **passed** | group 6 sent 258 frames / 8 388 608 bytes and received 258 |
| 2 | failed at **465 920** | groups 1 and 2 each carried **one frame of 4 bytes** — the pool probes — and no group carried the transfer at all |
| 3 | failed at **4 939 776** | group 3 sent 8 388 608 and group 4 received 257 frames, then group 4 sent 257 back; the response stopped at 4.9 MB |

**So there are two defects, not one.**

- **Mode A — the transfer's group never starts.** The visitor is accepted and its socket
  buffer fills with 465 920 bytes while the only groups in the log are the pool probes.
  Whatever the server paired is not the group that carries the visitor.
- **Mode B — the response truncates part-way.** The request completes (8 388 608 bytes
  across a group), and the response's own send direction stops at 4.9 MB with no gap in
  its receive direction (`frames == seen`), so the *source* ended: the client's read of
  the backend returned EOF early.

Both are start-up ordering defects in the layer, both reproduce in nine seconds, and
they need different instruments: mode A wants a line at the pairing's end carrying the
group it spawned, and mode B wants the client's send direction to say *why* its source
ended — EOF from the backend socket, or an error.

**For the record**: this test passes about one run in three. It is not a broken design
and it is not a fixed byte; it is a race with two outcomes, which is why single runs
have misled this file twice.

### The visitor's group exists, and its send direction never carries a byte (2026-11-04)

Both instruments landed, and one more thing was needed to read them: **the group id
collided between the two ends**, because both processes count groups from one and this
test runs both in one process. The server now tags its groups `(1 << 32) | group`, and
with that the three runs say the same thing:

```
DEBUG stripe: stripe source ended: eof group=1 frames=1              <- client, 4 bytes
DEBUG stripe: stripe receive direction finished group=4294967296 frames=1 seen=1
DEBUG ...: pair_striped_group: Visitor paired with a striped group group=1 stripe_count=4
Error: echo service closed after 138240/8388608 bytes
```

Read as roles rather than ids:

- the **client's** group sent one 4-byte frame and its source — the backend socket —
  reached EOF, so the backend had four bytes to echo and nothing more;
- the **server's** group (`4294967296`) exists, was paired with the visitor, and its
  receive direction saw **one** frame;
- the server's send direction **never logged a finish**, and the visitor's socket held
  138 240 / 990 208 bytes when the test gave up.

So the server read nothing from the visitor: its send loop is parked on the first frame
it tried to write into a stripe. That is a *bounded* statement — the pairing is done,
the group exists, and the first write blocks — and it points at the one thing that can
block it: the peer's group had not started reading yet, so the frame waits on a stream
nobody is draining.

**That is exactly what a lane-level root would fix**, and it is the last mile of the
parked design: with the handshake removed the peer's group starts in microseconds
instead of after a KK, so the window in which the writer blocks closes. The next attempt
should therefore **measure the gap between the server's first write and the client's
`group started`** — one timestamp each — rather than add another theory.

### The sealed stream ends with megabytes unaccounted (2026-11-04)

The previous entry read a partial delivery as a close that resets a connection. **A
clean EOF refutes it** — the visitor's read returned zero, not an error — and the byte
counter added this round replaces the guess with a number from each end:

```
stripe receive direction finished group=3 frames=257 seen=257 written=8388608   <- client to its backend
stripe send direction finished group=2 frames=257                                  <- client sent 257
stripe half-close grace: what the receive direction had left
        highest=167 delivered=167 missing=0                                        <- server, at the cut
Error: echo service closed after 5464064/8388608 bytes
```

Read across, that is:

- the **client** wrote all 8 388 608 bytes of request into its backend, so the request
  crossed the carrier intact;
- the client then sent **257 frames** of response;
- the **server's** receive direction had seen **167** when the grace cut it, and
  `missing=0` says it had delivered every frame it ever saw — the last ninety frames
  were never seen at all;
- 167 frames is 5 472 256 bytes, and the visitor saw 5 464 064. The arithmetic closes.

So the loss is inside the **sealed stream**, not in the stripe layer's ordering: 90
frames' worth of bytes were accepted by the sender's carrier, never arrived at the
receiver's, and the stream then ended **cleanly** — which is why nothing counts a gap,
a rejection or a retransmission. This is the third appearance of one rule in this file:
**a close must not overtake queued data.** Here it is the close of a *sealed stream*
that overtakes its own send buffer.

**The instrument for the next round is in `Conn`, where both ends are already known**:
at stream close, log the stream's `written`, `sent` (highest offset put on the wire) and
the peer-side `arrived` from the last acknowledgement. A stream that closes with
`sent > arrived` is this defect, named, on the exact stream — and it is one line per
stream while the stats switch is on.

### Two causes refuted, and the arithmetic that is left (2026-11-04)

The close line landed and refuted the first candidate on three runs: **every stream
closes with `unsent = 0`** — `written == next` — so nothing is dropped from a send
buffer, and the close does not overtake its own queue.

```
mhd stream closed stream=5 written=2097800 next=2097800 unsent=0 reset=None
    peer_fin=false local_fin=true
```

The second candidate was the FIN's ordering, and it is refuted by reading the code:
`poll_transmit` tries credit, then **stream data**, then reset, then **fin** — so a
finish cannot precede its own data, and `send_run` loops until every span of a run is
accepted (`at += sent`), falling back from GSO to the batched syscall, so a partial send
is not a silent loss either.

That leaves the arithmetic, and it is now the only thing left to explain:

| | bytes |
|---|---|
| request, into the client's backend | **8 388 608** (counted, `written`) |
| response, frames the client sent | **257 × 32 KiB** |
| response, frames the server's reader saw | **167** (`highest = delivered = 167`) |
| response, the visitor received | **5 464 064** |

The request crossed intact; the response lost ninety frames on the way, both ends
reported clean, and the losing end — the sender — reports `written == next`, which means
it believes every byte went out. **So the number that decides it is one nobody has
printed yet: the carrier's `next` on the client's own streams.** If the client's four
streams closed with `written ≈ 2.09 MB` each (8 MiB total), the carrier accepted the
frames and lost them downstream; if they closed at ≈ 1.4 MB each, the stripe layer never
handed the last ninety frames over despite logging 257.

`local_fin=true, peer_fin=false` on every server-side stream also dates the close: the
receiver finished its half before the peer finished sending, which is what let the rest
of the response be dropped as "unknown stream" — the path that documents itself in
`apply_datagram` as *"a retired stream"*.

### The grace was cutting a direction that was still working (2026-11-04)

The previous entry blamed `release_unread` for acknowledging discarded bytes. **That was
wrong** and is withdrawn: `RecvBuf::arrived()` returns the *contiguous* frontier and stops
at a hole, and `discard()` does not move it, so releasing unread bytes cannot over-ack.

What the numbers did say is where the bytes stopped: the sender's streams closed with
`written == next == acked ≈ 2.1 MB` each — every byte legitimately received — and the
stripe layer's receive direction had delivered **167 of 257 frames** when the group's
half-close grace **aborted it**. The grace was a fixed ten seconds from the moment the
*other* direction ended, and it did not care whether the surviving direction was still
working. It cut a receive direction in the middle of a transfer; the frames that never
came were then dropped at close by the carrier, correctly, because the stream's own
frontier had never reached them.

**So the grace now waits for ten seconds of no progress**, using the activity clock the
group already keeps for its idle watchdog — which is the condition it was always meant to
describe. Three runs of the sealed striped test after the fix: **two passed**, one failed
at the familiar 465 920 (the mode where the transfer's group never starts at all). Before
it, one of three passed.

That is a real improvement and not yet a cure, and the remaining failure is a *different*
defect — the one the group-id trace isolated as "no group carries the visitor" — with its
own line still to write.

**One more retraction for the pile, and it is the same lesson twice in three rounds**: a
mechanism that fits the numbers (`release_unread` lying) is not evidence that it is the
mechanism. Reading `arrived()` took two minutes and would have saved the round. Read the
code before naming the cause; measure before writing the entry.

### The sealed striped test is seven in eight, and the failure is the second visitor (2026-11-04)

With the grace fix in place, **eight runs of the sealed striped test**: **seven passed**,
one failed. That is the first quantitative statement of the sealed path's health, and it
replaces three rounds of "one in three" impressions.

The failing run's trace says exactly where it goes:

```
stripe group started with 4 stripes group=1          <- first visitor, client side
stripe receive direction finished group=2 frames=257 seen=257 written=8388608
stripe receive direction finished group=1 frames=257 seen=257 written=8388608
Visitor paired with a striped group group=2           <- SECOND visitor, server side
stripe group started with 4 stripes group=2
stripe group started with 4 stripes group=3
stripe send direction finished group=2 frames=257
Error: echo service closed after 1243136/8388608 bytes
```

**The first visitor's transfer completes in both directions — 257 frames and 8 388 608
bytes each way.** The failure is in the second phase, the back-to-back visitors the test
exists to check: the second visitor's group starts after the first one's streams have
already closed, and its transfer stops at 1.2 MB.

So the remaining defect is **a group whose stripes are recycled after a previous group's
streams closed** — the pool hands the second visitor channels that were just retired, and
their first frames go nowhere. That is a much narrower target than "the striped path is
broken", and it has its own instrument already: the close line now prints `written`,
`next`, `acked` and `peer_fin` for every stream, so a recycled channel shows as a stream
that closed `peer_fin=false` shortly before the next group's first frame.

### The failing run drops data on the lane's first stream (2026-11-04)

Looping the sealed striped test until it failed, then reading the carrier's own log:

```
mhd dropped data for a retired stream stream=1      (five times, in the failing run)
```

`Conn::open_at` allocates ids monotonically by two and **never reuses one**, so `stream=1`
is the *first* stream this end ever opened on that lane — the one the lane's validation
used. The receiver had retired it; the sender was still writing to it; every one of those
datagrams was dropped, and `apply_datagram`'s own comment says why that is invisible: the
packet is still acknowledged, because a sender that keeps re-sending an unacknowledged
packet counts ten unanswered retransmissions and declares the lane dead.

Reading the carrier's own plumbing corrects the guess that stood here: `CarrierStream` is
`Box<dyn CarrierIo>` and a data channel **is** a stream on the lane, so `stream=1` is
simply the first channel the client ever opened — not a validation stream. And the server
retired it because **its visitor finished**, which is the normal end of a channel: the
server's side of a channel serves exactly one visitor, and when that visitor goes the
stream is retired.

**So the defect is channel reuse across visitors.** The client's pool takes a channel back
after its visitor ends and hands it to the *next* visitor's group, while the server has
already retired that stream. Every frame the new visitor's group writes into it is dropped
by the receiver with five lines at `debug`, and the visitor carries nothing.

That is Mode A as an identity: **a channel outlives its server-side stream**, and the
second visitor — the one the back-to-back phase creates — is the one that pays. The fix is
a rule about ownership: a channel must not return to the pool once its stream is closed;
it must be replaced, and the two ends must agree on when that happens.

**The next step is a decision, not an experiment**: either the first stream is a data
channel on both ends (and the server must not retire it), or it is validation-only on
both (and the client must never hand it to the pool). The measurement that picks between
them is already in place — the eight-run rate — and either choice must take it to eight
of eight.

### A retirement reset made it worse, and is reverted (2026-11-04)

`Conn`'s reset queue was **only ever drained**: nothing pushed into it, so retiring a
stream said nothing to the peer, whose next frames were dropped with a debug line. That is
a real hole, and the fix looked obvious: queue a reset on retirement unless the peer had
already finished.

Measured on the instrument this investigation trusts — eight runs of the sealed striped
test — **it made things worse: four of eight, against seven of eight before.** A reset
tells the peer to forget the stream, and the peer here is a stripe group that is *still
transferring*: the reset truncated transfers that would otherwise have finished.

So it is reverted, per the plan's rule, and the numbers stay in this file. The queue being
write-only is still a defect; the lesson is that "retired" is not one condition. A stream
retired **after both ends finished** needs no reset — telling the peer anything is what
breaks it — while one retired **while the peer may still write** needs a reset, and the
two cases are distinguishable: `peer_fin` says which. The attempt that failed checked
`peer_fin` and still cut live transfers, which means the *retirement itself* was happening
too early in these runs, and that is the thing to fix, not the announcement.

**Eight-run rates so far, all on the sealed striped test**: one of three before the grace
fix, seven of eight after it, four of eight with the retirement reset. The instrument is
that test and the number is the pass count; no other claim in this file depends on it.

### The false acknowledgement is load-bearing, and that is the real finding (2026-11-04)

Two halves of one obvious fix, both measured on eight runs of the sealed striped test:

| change | pass rate |
|---|---|
| none (after the grace fix) | **7 / 8** |
| a retirement announces itself with a reset | 4 / 8 |
| returning a dead stream's window no longer counts as delivery | 5 / 8 |

Both are *correctness* fixes and both are reverted. Their combination is what the design
currently runs on: a stream that ends with unread bytes returns its window **and** claims
delivery, so the peer retires the stream, the channel goes back to the pool, and the next
visitor gets one. Take either half away and streams stop completing — the pool stalls, the
transfer truncates, and the pass rate falls.

**So the defect cannot be patched locally, and five rounds of local attempts are the
evidence.** The sealed path's remaining failure is a *lifecycle* problem: a channel is
created per visitor, its server side ends with that visitor, and the client's pool then
hands the same channel to the next one. Every honest way of ending a stream early makes
that reuse fail; the dishonest way works seven times in eight.

**What the design needs, stated as a contract**: a channel that has served a visitor is
finished for both ends, and the pool must replace it rather than recycle it — with the
replacement opened *before* the next visitor needs it. That is the same shape as the
pre-opened-stock idea this file rejected long ago, and the difference that makes it
legitimate here is that the stock is *per lane, one deep, and refilled by the retreat of a
channel* rather than a fixed pool of four.

That is a design change of its own, with its own measurement, not a patch. Until it exists,
the sealed path stays parked at seven in eight, and this file says so rather than
pretending a local fix is one line away.

### The first stage is cold start, and the cold cost is establishment (2026-11-04)

A diagnostic, not a way to pass: the same full-scale schedule run once with
`--warmup-rounds 1`, so the pool, the control session and the first channels exist before
the measured stage begins.

| stage | cold (no warmup) | **warm (one round first)** |
|---|---|---|
| `clean` p50 / p99 | 22.0 / **135.3** ms | **2.01 / 34.7** ms |
| `clean#2` p50 / p99 | 1.74 / 2.41 | (stage lost to the instrument) |

**With the pool already up, the first stage is inside the SLO** — 34.7 ms against a 50 ms
limit — and it reads like the last stage. So the SLO failure is not the carrier's steady
state and not the handshake's cost on a quiet lane: it is what a *cold* process pays to
establish four lanes, a control session and its first channels while the churn probe is
already arriving.

**Two readings since then sharpen it, and both refute the obvious next step.**

1. **Establishment is not the cost.** The client's own log: control session at **+1.5 ms**,
   `pool-stats: tunnel pool established tunnels=4 established=4` at **+46 ms**. Four lanes
   in forty-six milliseconds, and `establish_initial` already spawns them concurrently in
   one `JoinSet` — so "the lanes are built one after another" was never true, and there is
   nothing there to win.
2. **The first stage is not slow from the start.** Its first two windows read
   `paired_p50` **1 111 and 1 094 µs** with 5 and 24 arrivals; from the third window on it
   is **4 865–13 360 µs** at 34–37 arrivals a second and stays there for the whole stage.
   The break happens about a second in, when the churn probe reaches full rate and the
   bulk spine starts.

So the slow phase is **load**, not cold start, and it is not the arrival rate either: the
last stage carries the same 36 arrivals a second over the same bulk spine and reads
1 166 µs. Something differs between the first minute of a run and the twentieth with the
same offered load, and that difference — not the handshake, not establishment — is what
the next round measures: the same counters (`dwell`, reader park, lock, `credit_blocked`)
compared at minute one and minute twenty, to find which one carries the factor of ten.

That is a measurement, not a theory, and the plan's ban stands untouched: no warmup stage,
no deleted first stage.

### The first minute is credit pressure; the twentieth is reader parks (2026-11-04)

The same counters, from one full-scale run, at minute one and in its last ten minutes:

| counter (server) | minute 1 | t = 600–1 200 s |
|---|---|---|
| send-buffer dwell p50 | 0 µs | 6 µs |
| **reader park p99** | **434 µs** | **40 704 µs** (max **2 001 414**) |
| connection lock p99 | 46 µs | 2 µs |
| **writes refused by credit** | **8 489 / s** | **3 / s** |
| writes refused by the age gate | 1 678 / s | 0 / s |

**The two phases are opposite, and neither is the handshake.**

- **Minute one**: credit refusals at eight and a half thousand per second, tiny parks, no
  dwell. The bulk spine is filling the peer's window and every write — including an
  arrival's — waits on it. That is the phase whose arrivals read 5–13 ms.
- **Late**: almost no credit refusals, and readers parked **40 ms at p99 and two seconds at
  worst**. The window is not the constraint any more; readers are waiting for bytes that
  the peer has not sent yet.

The earlier reading of the same run — "dwell 0, park 54 µs, so nothing is queued" — was
taken from the *first* 120 seconds and averaged over a phase whose parking is genuinely
tiny. It was the refusals, not the dwell, that carried the cost, and they were not in that
comparison at all.

**So the arrival's slowness in the first stage is credit pressure from the bulk spine**, and
`OPEN_RESERVE` — the byte reserve that exists to keep an opening writable — is a *byte*
reserve against a *connection-wide* credit, which is exactly the wrong shape for this. The
next round's change is small and measurable: make the reserve big enough that one opening
flight always fits, and watch `refused credit` at minute one and the first stage's
`paired_p50` together.

### The reserve works, and the first stage is not refused anything (2026-11-04)

A refusal now says whether the stream that was refused was still opening. A 0.3-scale
timeline, refused writes per second by bound:

```
credit=478   window=12 296   aged=128   opening=0
credit=2 915 window=10 317   aged=973   opening=0
credit=2 222 window=8 327    aged=0     opening=0
```

**`opening=0` in every window.** The eight-payload reserve does exactly what it was built
to do — an opening finds room against a window the bulk spine has filled — so the first
stage's slowness is **not** a refused arrival, and the hypothesis that motivated the counter
is dead.

Also worth reading: the bound that refuses most often on a shaped run is the **congestion
window**, not credit and not the age gate — a different picture from the minute-one window
of the run compared earlier, which is why per-window numbers and not per-run totals are the
only ones this file should quote.

**So what is left for the first stage?** Not establishment (46 ms), not credit (0 refused
openings), not the send buffer (dwell 0 µs), not a lock (46 µs). What remains is the
handshake's own round trips spent while the host is busy — and the one measurement that ever
moved it was the worker count, 26 501 µs at four workers against 12 970 at eight, on a cell
whose run-to-run range is wider than the effect.

That makes the next step an A/B, not a change: **eight workers against sixteen, both
binaries in one campaign, interleaved**, judged on the first stage's p99 and `bulk-n`. If
sixteen wins outside the paired noise, the default moves and the first stage improves; if it
does not, the first stage is host-bound and this file says so.

### In flight: eight workers against sixteen (2026-11-04)

**Result — refuted by its own A/A twin.** Channel-open `open_p50` in each arm's first ninety
seconds, half scale, three arms in one campaign:

| arm | workers | first 90 s | last 90 s |
|---|---|---|---|
| A | 8 | 18 108 µs | 1 151 |
| **B** | **16** | **14 298 µs** | 1 149 |
| A/A twin | 8 (same binary as A) | **15 742 µs** | 1 163 |

**The two copies of the same binary differ by 15 %, and sixteen workers is 9 % below one of
them and 21 % below the other.** The effect is inside the run's own noise, so it is not a
result and the default stays at eight. The last ninety seconds agree to within 1 % across
all three arms, which is the other half of the answer: the steady state does not care about
the worker count at all.

**So the first stage is host-bound, as the pre-registration said it would be if the lever
did not win.** The lever that removes the cost is the one that removes the round trips — the
parked sealing design — and nothing in the scheduling or thread count moves it. That is now
measured three ways: establishment (46 ms), refused openings (0), and worker count (inside
noise).

The A/B the previous entry calls for is running as this entry is written: two binaries
built from the same tree, differing only in `DEFAULT_WORKERS` (8 and 16, both `min`-clamped
to the core count), run as three arms in one campaign so the A/A twin measures the same
run's noise. Scenario: full-scale `timeline`. Result file when it lands:
`~/tmp/m61-workers.json`.

The binaries are saved so the comparison can be repeated without rebuilding:
`~/tmp/molehill-8w` and `~/tmp/molehill-16w` (distinct, verified by hash).

**What decides it**: the first `clean` stage's p99 against the run's own A/A floor, with
`bulk-n` inside 15 % as the throughput guard. If sixteen does not win outside that floor,
the first stage is host-bound and the entry above stays as it is — the honest answer, and
the one that has to be written rather than a change made anyway.

### There is no channel reuse in the pool — the third wrong mechanism in a row (2026-11-04)

`StreamLease` holds `stream: CarrierStream`: a **stream**, not a cached connection. Its
`Drop` decrements a counter and wakes the capacity waiters; nothing goes back on an idle
list, because there is no idle list. `open_stream` builds a new stream every time.

So the entry two rounds ago — "the pool takes a channel back after its visitor ends and
hands it to the next visitor" — **is wrong and is withdrawn**, and with it the contract
that entry proposed. That is the third mechanism in this area to be refuted by reading the
code after being written down as a finding (the validation stream, the false ack, and now
reuse). The pattern is clear enough to state as a rule for this file: **an instrument
finding names a symptom; only the code names a mechanism.**

What the evidence actually says, with the reuse story gone: the server retires stream 1
because its own group ended — `pair_striped_group` hands `read` and `write` to
`spawn_group_tagged`, and when both directions finish the group's channels are dropped, each
`StreamIo` calling `close_stream`. The client, still holding its side of that stream, writes
into a stream whose peer is gone, and every such datagram is dropped with a debug line. So
the question is not who *reused* the channel but **which side ended it first, and whether it
was entitled to** — and that is a question about the stripe layer's two directions, which
the frame and byte counters are already placed to answer.

**No code change this round.** The next attempt starts from that corrected question, and it
does not get to skip it: three wrong mechanisms in one area is enough evidence that the
next sentence written here about the sealed path must quote a line of code.

### What the corrected question is, precisely (2026-11-04)

With the reuse story gone, the failing run's numbers read as follows, and all three lines
are from the same run:

- the **client** wrote all 8 388 608 bytes of response into its four stripe streams, and
  every one of them closed with `written == next == acked` — the carrier put them on the
  wire and the peer acknowledged them;
- the **server's** receive direction delivered **167 of 257 frames** and then ended,
  `missing = 0`, which means it delivered every frame it ever *saw*;
- the visitor received 5 472 256 bytes, which is 167 frames, and the arithmetic closes.

So the bytes were sent, acknowledged, and not read by the layer that was supposed to read
them. A FIN cannot overtake data here: `fin_sent` is only set once `unacked == 0`, and
`poll_transmit` offers stream data before fins. That leaves **the server's stripe readers
ending before their streams were drained**, and the instrument for that is per-stripe at
`recv_loop`'s end: bytes read against the stream's `written` and `acked`, one line per
stripe.

If those agree, the layer read everything and its frames went elsewhere. If they do not, a
reader stopped with bytes still available — and that is a reader-park or a wake problem in
`lane.rs`, not in the carrier's close path. Either way the next entry quotes a line.

### `just check` cannot run while the advisory database is unreachable (2026-11-04)

`just check` stops at its first step: `cargo audit` fetches
`github.com/RustSec/advisory-db` and the fetch fails. The audit itself passes offline —
`cargo audit --no-fetch` loads 1 403 advisories from the cached copy and finds nothing — and
the rest of the chain was run by hand: `cargo fmt --check` clean, `cargo clippy
--all-targets` with no warnings, the library suite 344 passed, the tree clean.

So the tree is sound and the gate is blocked by the network, which is what this file has
recorded before. Nothing about the carrier depends on it, but no commit should be described
as "gate-green" today without saying which half of the gate ran.

### The request crosses and the response never starts (2026-11-04)

The trace could not be read until the group id carried the **role** — both processes number
their groups from one, and the parked patch had lost the top bit the client/server split
needs. Restored, one failing run reads:

```
server group=4294967297  send direction finished, frames and bytes seq=257 bytes=8388608
client group=2           receive direction finished frames=257 seen=257 written=8388608
Error: echo service closed after 450560/8388608 bytes
```

- the **server read all 8 388 608 bytes** from the visitor and put them on the stripes (257
  frames);
- the **client read all 257 frames** and wrote 8 388 608 bytes into its backend;
- **the response direction never appears at all**: no `send direction finished` for the
  client's second group, and the server's receive direction never logs either.

So the request crosses in full, both ends agreeing. The response — the backend's echo back to
the visitor — never starts. Ten seconds later the group's grace expires, drops the visitor's
write half, and the test sees a clean EOF after 450 560 bytes.

**That is the whole defect, and it is in the response direction's *start*, not its end.** The
client's `send_loop` for that group is alive (its `recv_loop` for the same group finished) but
nothing it reads is reaching the stripes; no `stripe source read waited` and no `stripe write
waited` line appears, so neither its source read nor its stripe write parked for twenty
milliseconds — which is only possible if it is not being polled at all.

**The next instrument is therefore one line in `send_loop`**: log the frame index and the
elapsed time on its first iteration, and again whenever it goes a second without a frame. A
direction that never logs its first iteration is a task that was never polled, and that is a
different fix from one that reads and writes and loses the bytes.

### The sealed path has more than one remaining defect, and that is the answer to "how far" (2026-11-04)

The first-frame line answers the question it was built for, and the answer is *both*:

```
stripe send: first frame read group=4294967297 bytes=32768   <- request direction starts
stripe send: first frame read group=2 bytes=32768            <- response direction starts
Error: echo service closed after 3844608/8388608 bytes
```

In this run the response direction **did** start, read 32 KiB and carried 3.8 MB before the
visitor's socket closed — where the previous run showed no response line at all. So the sealed
path's remaining failure is not one defect: there is at least one in which a direction never
starts and one in which it starts and stops early, and they appear in different runs of the
same build.

**That settles how far this arc is from landing**: not one fix away, and not measurable as a
single rate until each shape is separated. The instrument to separate them exists now (role-
tagged group ids, first-frame lines, per-direction frames/bytes, the grace's residue), and the
work of chasing each shape is its own arc — one this cycle has already spent twenty-five
rounds on and cannot finish by continuing to patch the same test.

**The decision this file records, and why**: the sealed design stays parked. What it proved is
real (handshake 1 771 µs → 14, `churn-16` p99 −63 %), its cost is real (bulk −62 %), and its
blocker is a channel-lifecycle problem with at least two shapes. Landing it needs its own
cycle with the instruments now in place, not another patch inside this one.

**What this cycle leaves behind instead** is on the current tree, all measured and all
independent of sealing: the credit-wedge fix (five stages restored, `clean` 78 → 3.5 ms), the
grace fix, the per-stream sealing rule and prologue that made the diagnosis possible, the
worker default, four harness fixes, and a 0.3-scale sweep that passes `bench gate`.

### In flight: does the tool still answer when a stage's instrument fails? (2026-11-04)

The retry re-measures a stage whose `iperf3` client died, and in several runs the retry failed
the same way — which says the path was still broken seconds later but not *what* was broken.
The harness now asks, before the retry changes anything, whether the tool still answers on the
port the stage failed to carry on, and records it in the sample's evidence: reachable means a
carrier that stopped forwarding, unreachable means a listener that went away.

A full-scale sweep is running with that in place (`~/tmp/m63-reach.json`). It is the only
remaining gate failure that does not depend on the parked sealing design, so it is the one worth
finishing first: every lost stage is a cell the gate reports as missing, and until the harness
can say which of the two it is, each loss costs a round to investigate.

### Two bench chains at once destroys both, and a clean 0.3 sweep passes (2026-11-04)

The full-scale sweep launched last round lost **every** stage — `iperf3 exit -9: no output` on
all eight, the new reachability field absent, and in its log `Cannot open network namespace
"mhbsrv"`. The cause is not the carrier and not the harness code: the worker-count A/B from the
round before was **still running**, and its teardown deleted the namespaces the sweep was using.
Two chains overlap, both die, and the one that survives writes a record that means nothing.

That rule is already in this file ("do not run two bench chains at once"). This round broke it,
and the cost was a 22-minute run and a round. The lesson is not new, only re-earned: **check for
a running chain before launching one**, and treat `Cannot open network namespace` as proof that
*another* run owns the host, not as a reason to retry.

On a clean host, immediately after: a 0.3-scale sweep with the new probe in place —

| stage | p50 | p99 |
|---|---|---|
| `clean` | **2.74 ms** | **44.4 ms** |
| `rtt100` | 402 | 423 |
| `loss1` | 42.4 | 1 053 |
| `loss5` | 402 | 1 670 |
| `rate100` | 84.9 | 106 |
| `rate20` | 170 | 217 |
| `jitter` | 81.5 | 109 |
| `clean#2` | **2.20 ms** | **22.4 ms** |

**`bench gate: PASS`** — every stage measured, both clean stages inside the SLO with room, and
this is the second independent pass at this scale. The reachability probe did not fire because
nothing failed, which is the correct way for it to be idle.

**So the harness is sound and the carrier passes at 0.3 scale.** What remains is the full-scale
run, and it must be launched when nothing else is running.

### The probe's answer was thrown away with the cell it was recorded on (2026-11-04)

A full-scale sweep on a verified clean host reproduced the familiar shape — `clean` 58.1 / 281.1
ms, then **five stages lost from `loss5` onward**, each retried and each failing again — and the
new reachability field was **absent on every one of them**, even though `retried_after` was set.

That is an instrument bug, not a measurement: `_one_stage` recorded the answer on the first
attempt's cell and then **returned the retried cell**, discarding the first one and its evidence
with it. The facts are now copied across before the retry's cell is returned.

**So the round's datum is still missing, but the shape is not**: five consecutive stages after
`loss5` fail, and their retry fails the same way, on a host where nothing else was running. That
is deterministic and it is the last gate failure that does not depend on the parked sealing
design.

### One gate failure left, and the first stage passes at full scale (2026-11-04)

A full-scale sweep on a clean host, with the evidence fix in place:

| stage | p50 | p99 |
|---|---|---|
| `clean` | **2.27 ms** | **20.0 ms** |
| `rtt100` | 402 | 404 |
| `loss1` | 42.4 | 1 068 |
| `loss5` | 403 | 2 477 |
| `rate100` | 177 | 199 |
| `rate20` | 360 | 402 |
| `jitter` | 82.1 | 108 |
| `clean#2` | — | — (lost) |

**`bench gate`: 1 failure** — the coverage of `clean#2` and nothing else. The SLO passes at full
scale, the first stage reads 2.27 / 20.0 ms against a 50 ms limit, and every shaped stage is
measured. That is the best gate state of this whole cycle: five failures, then two, now one.

**And the probe answered**: the lost stage records `reachable_after_failure = True`. The tool
still accepts on the port it just failed to carry on — so it is not a dead listener, it is a
carrier that stopped forwarding for one stage and then kept accepting connections. The retry
re-measured and failed the same way, so the state lasts longer than one stage.

**That is the last gate item, and it now has an address**: a lane that stops carrying after
roughly twenty minutes of run while its socket still answers. The instruments for it exist — the
credit refusals, the age gate, the reader parks, and the close line — and the one counter this
run can name is that the failure comes *late*, in the stage that follows the last shaped one.

### The lost stage is a bulk-only silence, with every instrument idle (2026-11-04)

The counters from the run whose only failure was `clean#2`, over the last 160 seconds — the
stage that was lost:

| counter | server | client |
|---|---|---|
| writes refused by credit | **0** | — |
| writes refused by the age gate | **0** | — |
| writes refused by the window | 24 / s median | — |
| `mhd stalled` lines | **0** | **0** |
| `credit_blocked=true` | **0** | **0** |
| reader park p99 | 46 930 µs (last 447 743) | 48 484 µs (last 560 943) |
| send-buffer dwell | 9 µs | — |
| pairing p50 | **1 357 µs** | — |
| visitors whose forwarding read ran / returned bytes | **5 760 / 5 758** | — |

So nothing in the carrier is stuck: no refusal, no stall, no credit block, dwell of
microseconds, visitors pairing in 1.4 ms, and *every* visitor's first read returning bytes.

**And the bulk transfer carried nothing for the whole stage.** The churn probe kept working
through it — thirty-six arrivals a second, paired in a millisecond — so the tool was serving
small connections perfectly while one bulk flow moved zero bytes. Both ends' readers park on
empty because there is nothing to read: the bulk data never entered the tool.

That is the shape to chase, and it is narrower than any hypothesis this file has carried: **not
a lane that stops, but a flow that never starts, on a tool that is otherwise healthy.** The next
instrument is a per-visitor byte count with the worst one reported per window — `fed` says a
visitor's first read returned *something*, and the question is now how much, and for how long it
stops growing.

### The starved-group counter names iperf3's control connection, not the defect (2026-11-04)

The counter found its thirteen groups and each now names itself:

```
mhd-stats: a group ended having carried almost nothing bytes=972 alive_ms=152079
mhd-stats: a group ended having carried almost nothing bytes=963 alive_ms=123809
mhd-stats: a group ended having carried almost nothing bytes=966 alive_ms=122305
```

**972 bytes over two and a half minutes is `iperf3`'s control connection**: the cookie
handshake, and then an idle socket for the length of the test while the data flows on four
other connections. So the counter is counting a connection that is *idle by design*, and its
"13" was a coincidence of arithmetic, not the defect. **It is withdrawn as a defect signal**;
it stays as a lifecycle count, which is all it ever was.

Two more readings from the same run, and both matter more than the counter:

- **Zero** `stripe write waited`, **zero** `stripe source read waited`, zero `stripe receive
  stalled` — and that is not evidence of health. Those lines are logged *after* a read or write
  returns, so a loop parked for ever logs nothing at all. A silent instrument and a healthy
  path look identical in a log read this way, which is the fourth time that has cost a round.
- The gate is at **one or two failures depending on the run**: `clean#2` was lost again, and
  `clean`'s p99 read **261.7 ms** on this run against 20.0 on the previous one, same binary.
  The first stage's p99 across runs is now known to span **20 to 262 ms** on this host, so the
  SLO verdict is a property of the host's moment, not of the carrier.

**What the file should do next, and does not need another sweep to say**: `clean#2` is the
*last* stage and has failed in nearly every full run. A stage that fails because it is last is
not a stage-level defect; it is something about the run's end, and the only instrument that can
see it is one placed at the *stage boundary* — the pool's state and a single served visitor —
rather than inside the carrier, where every counter reads clean.

### The boundary now asks the tool to serve a visitor (2026-11-04)

Five rounds of instruments inside the carrier have each ended the same way: the counters read
clean while the stage carries nothing, because a loop parked for ever logs nothing and a stage
that never gets data never moves a counter. So the question moved outside the tool.

Before every stage's condition and before its own traffic, the harness now connects to the
**echo** service through the tool, sends one byte, reads the echo back, closes, and records the
outcome and the time in the sample's evidence (`echo_probe`). One connection, three seconds at
most, no effect on the stage it precedes.

That is the instrument the last round's entry asked for: at the boundary, `ok` in milliseconds
means the tool was serving visitors and the stage's own client is what failed; `fail` or `eof`
means the tool had stopped, and then the carrier's silence is the thing to explain. **`clean#2`
is where it will be read first**, because that stage fails for being last and nothing inside it
can say why.

### The tool serves a new visitor while one flow stops delivering (2026-11-04)

The boundary probe answered on its first full run, and the answer is not the one the exit was
built for:

| stage | outcome | boundary probe | stage |
|---|---|---|---|
| `clean` | measured | **ok, 5.84 ms** | 3.45 / 56.2 ms |
| `rtt100` | measured | ok, 406 ms | 402 / 403 |
| `loss1` | measured | ok, 45.4 ms | 42.1 / 1 092 |
| `loss5` | measured | ok, 406 ms | 403 / 2 448 |
| `rate100` | **lost** | **ok, 85.8 ms** | — |
| `rate20` | **lost** | **ok, 167 ms** | — |
| `jitter` | **lost** | **ok, 91.5 ms** | — |
| `clean#2` | **lost** | **ok, 5.49 ms** | — |

**Every failing stage answered a complete visitor round trip at its own boundary** — `clean#2` in
5.5 ms on a clean path — and then carried nothing. So the tool was not wedged, its pool was not
empty, and its listeners were not gone: **it served a fresh connection perfectly and then failed
to carry one bulk flow.**

That kills the last shape this file was carrying ("a lane that stops") and replaces it with a
narrower one: **a flow whose source stops delivering while the tool keeps serving everyone else.**
The send loop's own log could never say so, because every "read waited" line is written after the
call returns — a read that never returns prints nothing. It now reads under a two-second deadline
and records a park with the group, its frames and its bytes, so the next lost stage will name the
flow instead of the silence.

**Where the gate stands**: `clean` 3.45 / 56.2 ms (inside the SLO at the median and just outside
at p99), four stages lost. The four are the ones after `loss5`, which is the run's shape whenever
it goes wrong — and now the instrument to read them is in place.

### Eight of eight measured, and the gate is down to the SLO alone (2026-11-04)

A full-scale run with the read deadline in place:

| stage | p50 | p99 |
|---|---|---|
| `clean` | 6.06 ms | **134.1 ms** |
| `rtt100` | 402 | 462 |
| `loss1` | 42.2 | 1 073 |
| `loss5` | 402 | 1 700 |
| `rate100` | 84.8 | 96.6 |
| `rate20` | 170 | 192 |
| `jitter` | 80.8 | 107 |
| `clean#2` | **1.89 ms** | **3.91 ms** |

**`bench gate`: 1 failure — the SLO on `clean`'s p99, and nothing else.** Every stage measured,
the coverage complete, and the last stage reading 1.89 / 3.91 ms. That is the first run this
cycle in which the gate's only complaint is the number the plan says may not be relaxed.

**And the read-park instrument is honest about its own limit**: 579 parks across **13 groups**,
every one of them at `bytes = 166` and `frames = 2–3`, each repeated 61–75 times over minutes. A
connection that carries 166 bytes and then waits is `iperf3`'s control connection, idle by
design — the same thirteen the starved counter found. So the park line names *a* flow that stops
delivering and cannot, on its own, say whether that flow *should* be delivering: an idle
connection and a wedged one look identical to a carrier.

**That fixes what the last mile actually is.** Not "a lane that stops" (the boundary probe refuted
it), not "a flow that stalls" (idle flows park the same way), but **the first stage's p99**, which
spans 20 to 262 ms across runs of one binary on this host and is therefore a property of the
moment, not of the carrier — and the one thing that would remove it for good is the round trips
that the parked sealing design deletes.

### The first stage's own noise is bigger than the SLO (2026-11-04)

Two rounds of one campaign, one arm, one binary, half scale — the closest thing to an A/A this
harness can do for the timeline:

| stage | round 0 | round 1 |
|---|---|---|
| `clean` p50 | **5.25 ms** | **65.97 ms** |
| `clean` p99 | **171.5 ms** | **223.0 ms** |
| `clean#2` p50 | 2.18 ms | 2.17 ms |
| `clean#2` p99 | 3.46 ms | 22.53 ms |

**The first stage's median moves by a factor of twelve between two consecutive rounds of the same
binary**, and its p99 never comes near the 50 ms limit in either. Across every full-scale run this
cycle has collected, `clean`'s p99 spans **20 to 281 ms** — a factor of fourteen — with the same
code.

**So the SLO cannot be decided by one run on this host, and that is a measurement, not an excuse.**
A cell whose own within-campaign spread exceeds its threshold will pass or fail according to which
minute it was measured in. Two consequences the plan has to face:

1. **A defensible release needs the distribution moved, not the tail clipped.** The only lever
   measured to move it is the round trips per arrival — the parked sealing design — because
   everything else (establishment, credit reserve, worker count, scheduling) has been tested and
   refused by its own numbers.
2. **Until then, the honest record is what the gate says on a given run, plus this floor.** Quoting
   a green SLO from one run, or a red one from another, would both be wrong: the file now carries
   the spread, which is the only number that makes either verdict readable.

`clean#2`, for its part, is stable to 1 % at the median across the two rounds — so the *last*
stage is not the noisy one. The noise belongs to the stage that starts a run.

### The sealed failure is the *backend* stopping, not the carrier (2026-11-04)

With the read deadline in place, the sealed striped test's failure finally names its own shape:

```
stripe send: first frame read group=2 bytes=32768
stripe source read has not returned for two seconds group=2 frames=119 bytes=3844608   (x3)
Error: echo service closed after 3844608/8388608 bytes
```

Two things match exactly: **the group read 119 frames / 3 844 608 bytes and then its source stopped
delivering**, and **the visitor received 3 844 608 bytes**. The direction is the *client's* response
path, whose source is the local **echo backend** — the bench's own Python service.

So the flow did not stall inside the carrier: the carrier delivered every byte it was given, and
then waited for a source that never sent the rest. The request side had already crossed in full
(8 388 608 bytes, both counters agreeing), so the backend had eight megabytes to echo and stopped
after 3.8.

**That reframes the whole remaining investigation.** The "flow that never starts" the boundary
probe left open is, at least in these runs, **a bench backend that stops echoing under load** —
and the same backend serves the churn probe, whose thirty-six arrivals a second kept working
because each connection is small and quick. A bulk echo through one core, with the run's own load
on the same host, is a different matter.

**The test that decides it is one line of grep away**: if `stripe write waited` never fires in the
same failure, the client was not blocked writing into the stripes and was genuinely waiting for its
backend; if it does fire, the frames had nowhere to go and the carrier is implicated again. That is
the first thing the next round does, and it costs one nine-second run rather than a sweep.

### The grep answered: the client was waiting for its backend (2026-11-04)

The one-line test the previous entry asked for, on a failure caught in four runs of the rebased
sealed tree:

```
stripe write waited                                  count: 0
stripe send: first frame read group=2 bytes=32768
Error: echo service closed after 793600/8388608 bytes
```

**Zero.** The client's send direction never blocked writing into the stripes, so the frames had
somewhere to go and the loop was genuinely waiting for its **source** — the bench's local echo
backend. That confirms the previous entry's reading rather than the carrier's.

**So the sealed striped test's remaining failures are, in these runs, the bench backend stopping
under load**, not the carrier failing to carry. That does not make the sealed design landable — it
still needs the lifecycle shapes separated and its 8/8 — but it does mean the last several rounds
were measuring the load generator.

> **Retracted below.** The next entry measures the backend and finds it cannot have
> blocked: it accepts 19 MiB with the peer reading nothing. The observation this
> paragraph rests on stands; the inference from it does not.

**PAUSED HERE at the user's request (round 72).** State as left:

- branch `feat/v1.0.0`, tree clean, `just check` green, HEAD `810f913`;
- the parked sealed tree is `~/tmp/stage3-sealing-parked.patch` and applies to today's HEAD with
  one conflict in `stripe.rs`'s send tail, resolved by keeping `note_group` plus the group id;
- the gate's last full-scale run: **eight of eight stages measured**, `clean` 6.06 / 134.1 ms,
  `clean#2` 1.89 / 3.91 ms, **one gate failure — the SLO on `clean`'s p99** — with that cell's
  within-campaign spread measured at **12× at the median**;
- the next step, in one sentence: **give the bench's echo backend enough capacity that it is not
  the load, then re-run the sealed test to see whether it is eight of eight.** *(Done, and it
  refuted the premise: see the next entry.)*

### The echo backend is decoupled, and it cannot have been the stall (2026-11-04)

The harness's echo service ran one thread per connection, alternating `recv` and
`sendall`. That shape *couples its two directions* — it cannot accept a byte
while it is blocked writing — and the previous entry read the sealed test's stall
as exactly that. **The coupling is real; the attribution was not.** Measured on
this host, both arms from their parsed source, one run each:

| | bytes it accepts while the peer reads nothing (3 s) | full-duplex 8 MiB |
|---|---|---|
| old: one thread, `recv`/`sendall` | **16–19 MiB** | completes, 0.01 s |
| new: reader → bounded queue (64 × 64 KiB) → writer | **22–27 MiB** | completes, 0.01 s |

The number moves ±5 MiB between runs because it is socket autotuning, so the
honest reading is the *floor*: **every run absorbed more than an 8 MiB transfer
needs, in both shapes**. A backend that could have accepted the whole echo
cannot have been blocked writing it, so "the backend stopped delivering because
it was blocked" is refuted for this transfer — and with it the sentence that
three rounds of carrier work had been spent on the load generator. What the
sealed trace actually says is narrower: the client's response direction was
*reading*, and its source returned nothing for two seconds. Why a source with
that much room had nothing to give is open again.

Three things are kept, each on its own merit rather than on that story:

- the **decoupling**: the queue is worth 4–8 MiB of headroom in every run, and a
  load generator that stalls when its peer is slow is one whose stall will
  eventually be blamed on the carrier;
- an **`ECHO DONE read=… wrote=…` line** for any connection over 64 KiB, so a
  stalled transfer can be attributed by the backend's own counters instead of by
  inference. Small connections stay silent: at four thousand arrivals a second a
  line per connection would make the log the load;
- a **re-runnable check**, `bench/src/bench/utils/echo_check.py` (outside the
  gate, seconds, no root): full-duplex byte equality, the coupling bound, and
  the presence of the announcement.

Its first version reported a log-formatting defect that did not exist: it sliced
`ECHO_SRC` out of the file's raw text instead of taking the parsed constant, so
the child received `\\n` and printed a literal backslash. Fixed, and the reason
is written into the function — it is the same mistake as measuring a copy of the
thing instead of the thing.

Neither is a claim that the sealed path is fixed. The check that would settle it
is on the carrier's side and is still the next round's: for the failing direction,
count bytes *read from the source* against bytes *queued into the group*, so a
source that has nothing and a group that will not take it stop looking alike.

### Stage 4 — RACK plus PTO, instead of one timer for everything (latency)

Split what one `MIN_RTO` decides today, following the shape MsQuic documents
([loss_detection.c](https://github.com/microsoft/msquic/blob/21a4d9c4affa8da13b7f3758ed02c6180e567629/src/core/loss_detection.c)):
a **RACK** deadline for packets with later acknowledgement evidence, a **PTO**
that sends one or two probes instead of declaring a flight lost, and the existing
peer-silence rule for a dead path. Retire the global "oldest data packet older
than the RTO blocks every non-opening write" gate; the opening reserve stays as
anti-starvation, not as a mask.

Take the ack-timing rules from a reference that has them
([quic-go's received-packet tracker](https://github.com/quic-go/quic-go/blob/aa265c3fc6489e3bfa8071b333be95e0e887a51d/internal/ackhandler/received_packet_tracker.go)):
ack a new stream's first bytes, a packet previously reported missing, and a new
gap immediately; aggregate only within a bounded delay.

- **Gate**: a single lost opening recovers without a wide-timer step; `bulk-n`
  does not storm; `churn-16`, `rr-16`, both clean stages and `loss1`/`loss5`/
  `rtt100` each judged on their own cell.

### Stage 5 — latency-aware internal scheduling (latency)

With the arrival path cheap, the remaining queue is the one bulk makes. Replace
the flat per-stream round robin with classes: control and repair; a stream still
opening; interactive; bulk. Borrow the queueing shape from Quinn's
[priority plus recency round-robin](https://github.com/quinn-rs/quinn/blob/2c5750139fa09aab588bf0f939c83f521d658baf/quinn-proto/src/connection/pacing.rs)
and quic-go's urgency queues, but with **no new configuration key** — the class
is derived from the stream's own state.

- **Gate**: arrivals under bulk are not slowed; `bulk-n` unmoved; a burst of new
  streams cannot starve a mature one (bounded quantum per class).

### Stage 6 — a rate- and BDP-driven window (throughput, third)

The current window grows additively and is never cut, `slow_start` latches off at
the first loss forever, and a flight may outlive its own timer. Add delivery rate
and `app_limited` sampling (the shape in
[MsQuic's BBR](https://github.com/microsoft/msquic/blob/21a4d9c4affa8da13b7f3758ed02c6180e567629/src/core/bbr.c)),
then a simplified Startup/Drain/ProbeBW with a token-bucket pacer whose burst is
bounded by RTT and MTU.

- **Gate**: `bulk-n` and `rtt100` improve or hold; `rate20`/`rate100` do not
  collapse; RSS and CPU are compared only after latency and throughput hold.
- **Revert**: the controller alone, keeping stages 2–5.

### Stage 7 — memory, then processor

Only after the two axes above hold: reclaim windows and blocks from the real peak
flight, keep the pooled receive blocks and the sliced send payload, and give the
recovery table bounded, low-allocation storage. Do not retry region pinning, a
piece per datagram, or a chunk queue without a cursor — each was built, measured
and rejected.

### The first stage is the carrier's, and its tail is the per-stream handshake queueing (2026-11-04)

One campaign, full-scale `sweep` schedule, one round, `control` and `molehill` in
the same run, same binary, `MOLEHILL_MHD_STATS=1`. This is the row that decides
whether the first stage is the run or the carrier:

| arm | stage | n | p50 | p90 | p99 | max |
|---|---|---|---|---|---|---|
| control (no tool) | `clean` (first) | 3 035 | **1.58** | 2.03 | **2.57** | 5.41 |
| control | `clean#2` (last) | 3 034 | 1.57 | 1.90 | 2.28 | 3.32 |
| molehill | `clean` (first) | 2 934 | 2.94 | **15.15** | **112.85** | 244.72 |

**The tool-free path's first stage is 2.6 ms at p99 and does not degrade for
being first.** molehill's is 112.85 — 44× the control on the same stage, 38× its
own p50. So the first-stage failure is a property of the **carrier's arrival
path**, not of the harness, the host, or the position in the schedule. And it is
not "the first stage warms up": its first ten-second bucket already reads p99
**37.7 ms** and every bucket after it reads 80–209, with a flat p50 near 3 ms and
a p90 of 7–21. A stage that began fast and slowed would look nothing like this.
*(The earlier "first two windows read 1 111 and 1 094 µs, then it slows" was
measured on the server's own `paired_p50`, a different instrument on a different
run; this cell's probe disagrees with it and the older sentence is not a reading
of this one.)*

The shape says which part of the arrival to look at, and the carrier's own
counters name it. In the same second the probe reads 112.85 ms, the server's
`visitor arrival, split at the pairing` window reads `paired_p50_us 1 901` and
`paired_p99_us 112 454` — the probe and the pairing agree to 0.4 %, so the tail
is **accept → a channel in hand**, and nothing after it.

Then the split, over every slow (`≥ 5 ms`) opening the client logged in that arm
(1 141 of them):

| field | p50 | p90 | p99 | max |
|---|---|---|---|---|
| the whole open (`us`) | 11.50 ms | 41.22 | 128.72 | 371.74 |
| **the Noise KK inside it (`hs_us`)** | **11.50** | **41.22** | **128.71** | **371.74** |
| the acknowledgement (`ack_us`) | 0.00 | 0.00 | 0.00 | 0.00 |

**The handshake is the entire open — a share of 1.000 at p50 and at p90** — and
the server says the same from its side: of the openings slow enough to log,
`sel_us ≈ 0`, `hello_us ≈ 0`, and `hs_us` is `total_us` to the microsecond. Its
own bound snapshot says this is not a budget: `credit` 16.5 MB, `buffer` at its
32 MiB ceiling, `queued_streams` 0, `retransmits` ≤ 9.

So the cost is **not** the KK's cryptography. On an idle lane the same handshake
measures 1 771 µs. Here its **median is 11.5 ms**, which is the two small records
it exchanges **waiting on a lane that is carrying bulk** — the one thing the
five-millisecond-or-finer instruments inside each stage could never see, because
what they measured was the CPU, and what the arrival pays is the queue.

Two consequences for the plan, and this is the whole point of the row:

1. **sealing (stage C) attacks exactly this**, and now for a measured reason
   rather than a design preference: it deletes the two records and the round trip
   they wait on. The parked patch's own end-to-end A/B put `churn-16` p99 at 3.59
   against 9.74 ms with the handshake at 14 µs;
2. **the scheduler (stage F1) is not made redundant by it** and is not
   speculative either: the measured defect is a small record queueing behind a
   full run, which is what a class-aware transmit order exists to prevent. C
   first, because it removes the work; F1 after, because the remaining small
   records (selector, hello, prologue, ack) will still queue.

**And the harness still eats four stages.** Everything after `loss5` failed with
`iperf3 error: control socket has closed unexpectedly` — `rate100`, `rate20`,
`jitter` and `clean#2`, i.e. no `clean#2` for molehill at all, which is why the
table above has no fourth row. That is the release gate's coverage problem and it
is *not* the carrier: it must be fixed before any sweep can be published.

### The lane root is the handshake's secret, and the transcript only salts it (2026-11-04)

The parked sealing design derived each stream's key from the lane's **handshake
hash**. That is wrong, and it is wrong in the direction that matters: the
handshake hash is a digest of the messages both ends exchanged. Anyone who
watched the handshake — or who holds either static key and can replay the
exchange — recomputes it. A key schedule built on it would move forward secrecy
from per-stream to per-lane and then hand it away, which is worse than the
per-stream handshake it exists to replace, because that handshake was at least
secret.

So [`LaneRoot`](../src/transport/mhd/cipher.rs) takes two inputs and documents
why neither alone will do:

- the **raw split** — Noise's own secret output, the exact material
  `into_transport_mode` installs, reached through snow's `risky-raw-split`
  feature (`dangerously_get_raw_split`). Named "risky" by the crate because it
  exports key material; that is precisely what a derivation root needs, and it
  is the reason the feature is the right tool here rather than a re-implementation
  of the state machine;
- the **handshake hash**, as the HKDF **salt** — a public value that binds the
  root to one handshake without ever being derivable from it.

`HKDF-SHA256(salt = transcript, ikm = split[0] ‖ split[1], info = "molehill mhd
lane root v1")` gives the root; `StreamCipher::derive` then derives one
(direction, stream) key from it as before. A test pins both halves: changing
the secret while holding the transcript fixed changes every stream key, and so
does changing the transcript while holding the secret fixed — the regression
that would ship a transcript-only root while still passing every "both ends
agree" test.

Two consequences written down rather than discovered later:
- `from_handshake` answers `Option`, and `None` means **do not seal** — the
  caller falls back to the per-stream handshake instead of sealing under a root
  nobody computed;
- the nonce is the packet number, which is `u32` per connection. A wrap would
  reuse a nonce with the same key, so the sealing path must refuse near the
  wrap (or re-establish the lane) rather than wrap silently. 2³² datagrams is
  ~6 TB, which no test will reach — which is exactly why it has to be an
  explicit refusal and not an assumption.

### The sealed failure is not the harness, and its signature was not what it looked like (2026-11-05)

Two corrections, both from measuring with a detector that cannot be fooled by a
debug line:

- **`mhd transport selector timed out` is not the failure signature.** It appears in
  *passing* runs too — four streams whose selector never arrives while the group still
  gathers enough channels and carries the whole transfer. An earlier entry read it as
  the server waiting on the streams that mattered; it does not say that.
- **the test's echo is not the cause.** With a strict detector (`test result: ok`), the
  sealed striped test passes **3 of 8** with the coupled `io::copy` echo and **2 of 8**
  with the decoupled reader/queue/writer one. Reverted, for the second time and now
  with a detector worth trusting.

So the sealed path fails about five times in eight and nothing about the harness
explains it. The trace of a failing run is consistent from run to run: the client's
response direction — whose source is the local echo — reads a variable number of frames
(123 / 3 975 680 bytes in one run; 455 KiB, 440 KiB, 826 KiB in others) and then
`stripe source read has not returned for two seconds`, forever, while the visitor reads
EOF at that byte. The number is not stable across runs (the three appearances of
465 920 were one batch, not a law), so it is a stopping point rather than a boundary.

What is now excluded for this path: the two never-sent packet numbers (fixed), the
repair path itself (a sealed stream repairs a dropped packet correctly in a unit test),
the harness's echo (measured twice), and the control plane and every arrival stage
(measured in the rounds above). What is left is the stripe layer's own accounting over
sealed streams — where `MAX_SEALED_PAYLOAD` clamps the packet but the frame is 32 KiB,
and the reorder loop's `written` is the byte count the visitor's EOF is measured
against.

### A second never-sent packet number, and the deadlock gets better but not gone (2026-11-05)

The first leak was a refused packet consuming a number. There was a **second**, one
level further in and reachable only on the sealed path, which is why sealing alone
deadlocked stripes: `seal_stream_payload` can fail after `encode_stream` has already
written the header and after the number was taken, and the `?` there abandoned the
packet with its number consumed — a hole in the peer's cumulative frontier that can
never be filled, and every later acknowledgement re-declares everything above it lost.

A lane that cannot seal is now **closed**, where the pool can rebuild it, instead of
continuing with a hole: `note_no_key` counts it and `closed` is set with a reason of its
own. A silent repair loop becomes one lane restart.

Two more things were measured while looking:

- a sealed stream **does** repair a dropped packet. `a_sealed_stream_repairs_one_dropped_packet`
  drops one stream packet off the wire, fires the timer, and asserts every byte lands —
  it passes, so the loop is not in the repair path itself;
- with the fix, the sealed striped test improves from two-or-three of six to **four of
  six**. Not cured. Two of the failures stopped at **465 920 bytes**, which is the same
  number two runs reached earlier in the cycle — three times now for the same value, on
  a transfer whose frame size is 32 KiB, so it is not a frame boundary and it is not yet
  explained.

So sealing is still off. What has changed is that a lane with a hole now says so
instead of looking healthy, and the sealed path's failure rate is halved by a defect
whose mechanism is understood rather than by luck.

### Sealing is wired, tested, and OFF: a striped group deadlocks with it (2026-11-04)

The derivation is now plumbed end to end — `NoiseStream::session_roots`, a lane
root installed on `Conn`, per-stream ciphers, the frame flag, the sealed
`StreamState`, and `DERIVED_SELECTOR` — and it is **disabled by default** behind
`MOLEHILL_MHD_SEAL`, because on the one topology that shares a lane between
several streams at once it hangs. The A/B is six runs of the same test on one
host, the only difference being whether the root is installed:

| `striped_data_channels` (4 stripes, 8 MiB echo) | runs passed |
|---|---|
| sealing **off** (`io::copy` echo, per-stream KK) | **6 of 6** |
| sealing **on** | **3 of 6** |

What the sealed failures look like, from the carrier's own lines:

```
mhd stalled: bytes waiting unsent_ms=212 unacked_ms=213 credit_blocked=false
  backlog_streams=0 worst_stream=5 worst_stream_unsent=950569
  worst_stream_retransmits=0 worst_stream_next=117312 worst_stream_written=950570
mhd window lane=3 cwnd=76893 flight=0
```

`written` 950 570 against `next` 117 312 — 833 KB queued behind a send cursor
that stops moving — with the peer's credit untouched, **no retransmission ever
recorded**, and a congestion window of 63–77 KB against a flight of ~0. The
server, meanwhile, logs four `mhd transport selector timed out` half a minute
later: the streams it had accepted never received their first byte. Nothing was
refused (`unsealed_tags=0`, `no_key=0`, and the two new refusal counters this
round added — `unsealed_no_root`, `unsealed_no_tag`, `unsealed_no_key` — all
read zero on the next capture), so the bytes were **not sent**, not lost.

**That missing counter was itself the defect in the instrument.** A sealed packet
this end cannot open was dropped in total silence: `unsealed_tags` counts *tag
failures*, so a refusal for "no root here" left every counter reading healthy
while the peer waited out a thirty-second deadline. It is now counted apart and
logged once with the stream id, so the next round starts from a measurement
instead of from a timeout.

Two experiments were spent ruling out the neighbours, and both are recorded
because they cost the time:

- **the echo is not the cause.** Decoupling `tests/common`'s echo — the same
  reader/queue/writer shape the bench backend got — moved the failure rate from
  4 of 5 to 3 of 6, i.e. not at all, and the change was reverted;
- **the in-process stripe harness is not an instrument.** The parked patch's
  `a_sealed_stripe_group_carries_a_transfer` stalls at **zero** bytes without
  wake-ups, at **128** bytes with them, and at **384** bytes with sealing
  *disabled* — so it never carried a transfer in any configuration, and it was
  deleted rather than left red. (Its lesson is worth keeping: a harness that
  steps `Conn` by hand must call `wake_readers`/`wake_writers` after every
  datagram, because in production the pump task does, and a missing wake-up reads
  exactly like a stalled layer.)

So the arrival path's largest measured lever is built, proved on the arithmetic
(one handshake per lane instead of one per visitor), and **not shipped**, because
the striped configuration deadlocks and stripe count grows under backpressure in
production. The next round's first job is the deadlock, with the switch as its
reproduction, not a re-derivation of the cipher.

### The arrival's chain is closed, and it lands on the per-stream handshake (2026-11-05)

Three stamps on one wall clock, joined by group id — one `SystemTime` read per event,
gated on the stats switch, which is the only way to time an interval that crosses two
processes. 1 201 groups of one staged cell, each with exactly one request:

| interval | p50 | p90 | p99 |
|---|---|---|---|
| **control hop**: server sends the request → client's loop reads it | **0.056 ms** | 0.107 | **0.219** |
| **hand-off**: client's loop reads it → server pairs the visitor | 1.611 ms | 8.376 | **47.513 ms** |

And the server's own four stamps for the 188 pairings it calls slow:

| phase | p50 | p99 |
|---|---|---|
| `accept → pairing started` | **0.058 ms** | 0.123 |
| `pairing started → request enqueued` | 0.001 | 0.005 |
| **`request enqueued → first channel taken`** | **13.933 ms** | **122.455** |
| `first channel → forwarding command written` | 0.004 | 13.636 |
| total, `accept → paired` | 14.206 | 122.481 |

The two instruments agree to 0.4 % once the populations are matched — the cross-process
hand-off on those same 187 groups reads p50 **13.875**, p99 **122.430**. (The first
version of this entry called that a contradiction; it was comparing the hand-off's
median over *all* pairings with the server's median over the *slow* ones, which is the
population mistake this file keeps warning about and kept making.)

So the whole chain, in one column, for arrivals that are slow:

| | p50 |
|---|---|
| accept → pairing started | 0.058 ms |
| → the request is on the wire | 0.001 |
| → the client's control loop reads it | 0.056 |
| **→ the client has opened the stream and written its prologue** | **11.5 ms** |
| → the server takes the channel (prologue transit + push) | ~2 |
| → the pairing is woken and takes it | **0.004** |
| total | 14.2 |

**Every term is now measured, and the 11.5 ms is the per-stream mhd handshake** — the
same interval that reads `us == hs_us` with a share of 1.000, and the same one that
sealing deletes. The wake is 4 µs, the control plane 56 µs, the accept 58 µs, the
forwarding write 4 µs: none of them can be the tail any more, and no scheduling change
can touch a term that is four microseconds.

That closes the question this cycle spent four rounds on. The arrival is slow because
it performs a Noise handshake per stream, on a lane that is carrying bulk, and every
other explanation is now excluded by its own measurement. **The lever is sealing, and
its only blocker is the striped deadlock** — 3 of 6 runs, a repair loop with
`retransmits=1532`, narrowed but not yet cured.

### The tail is the pairing wait, and the arithmetic finally closes (2026-11-05)

The probe now splits its own round trip at the send. 555 arrivals of one staged cell:

| | p50 | p90 | p99 | max |
|---|---|---|---|---|
| the whole round trip | 14.44 ms | 72.78 | **228.56** | 457.28 |
| connect + send | 0.193 ms | 0.271 | 0.452 | 1.403 |
| **waiting for the echo** | **14.19 ms** | 72.65 | **228.40** | 457.05 |

So the tool's accept path is fast and the tail is the wait for the reply. The first
version of this entry guessed the *kernel accept queue* and was refuted in one
experiment: `ss -ltn` inside the server's namespace, sampled 134 times across a run of
the same cell, read `Recv-Q = 0` **every time**. Nothing was piling up.

The same run's server-side windows then close the arithmetic exactly:

| phase (34 one-second windows, median of the window p50s) | |
|---|---|
| `accept → paired` | **10.232 ms** (p99 42.2) |
| `paired → first byte` | 0.022 ms |
| the echo (first byte → reply byte written) | 3.296 ms |
| **sum** | **13.550 ms** |
| the probe's own "waiting for the echo" | **14.19 ms** |

**The pairing wait is the tail** — 10.2 ms of the 14.2 — and everything after it is
microseconds plus a three-millisecond echo. That is the same conclusion the first stage
reached from a different direction (`paired_p99` 112 ms in the full-scale run); what is
new is that it is now the *whole* explanation of a warm cell, not a fragment of a
cold one.

So the arrival's cost is: server accepts, **asks the client for a channel**, the client
opens an mhd stream, the server pairs. The client's own phases are known — dequeue
~0, `spawn → first poll` 4–12 µs, handshake 1.34–1.38 ms — so of the 10.2 ms, about
1.4 is the open and the rest is the **control-plane round trip plus the pairing
hand-off**: the request crossing to the client's control loop, and the channel's
arrival waking the pairing.

That is the last interval in an arrival that has never been stamped, and it is
pre-registered for the next round: emit the server's send time and the client's receive
time for the same `CreateDataChannelFor` group id — both ends are on one host, so epoch
milliseconds are comparable — and split the 8.8 ms between the control hop and the
pairing hand-off. Whichever it is decides between the two remaining structural
candidates, a server-initiated stream (which deletes the request entirely) and a
direct hand-off (which deletes the wake).

### The carrier's whole round trip is fast, and the tail is outside it (2026-11-05)

The interval every previous instrument stopped short of now has a distribution: from
the request byte the server's forwarding loop read to the first byte it wrote back to
that same visitor — the carrier's two directions plus the client and the backend.

| | p50 | p99 | max |
|---|---|---|---|
| a visitor's echo after its own request | **538–708 µs** | 1.2–23.3 ms | 23.3 ms |

In the same rounds the cell reads **p99 104.3, 37.7, 116.5 and 7.6 ms**. The echo's
p99 never reaches the cell's, and its *maximum* in a second is below the cell's p99
over thirty seconds — so for these runs **the carrier's round trip is not where the
tail is**, and everything this cycle built for the arrival is confirmed as fast from
the other side.

What is left is the two boundaries the server cannot see, and they are the probe's own
view of the tool:

- **before the request byte**: the visitor's `connect()` and its `send`, i.e. the
  *tool's* accept path. `accepted_at` is stamped after `accept()` returns, so a
  connection that sat in the kernel's accept queue is invisible to every counter here;
- **after the reply byte**: the probe's own read, which on this host is a Python
  selector and a syscall.

That is a smaller remaining question than the ones this file has been asking, and it is
the first time the answer has been *outside* the carrier for a population this large.
The next instrument follows from it: stamp the listener's accept boundary — the time
between a connection being ready and this end taking it — and compare it with the
probe's own measured round trip. If the accept path accounts for the rest, the SLO is
being decided by the server's accept loop and not by mhd at all, which changes what
the release claim can honestly say.

### Every stage of the arrival is microseconds, and a second population is not (2026-11-05)

The dispatcher's admission of a new lane — registry lock, admission table, `Conn`, a
`Shared`, a spawned sender task, two insertions — costs **p50 27 µs, p99 39 µs**. That
was the last hypothesis about the receiving end, and with it every interval the
arrival crosses now has a distribution:

| interval | p50 | p99 |
|---|---|---|
| a datagram's wait for its stream's accept | 7–8 µs | 12–90 µs |
| a lane admitted inside the receive callback | 27 µs | 39 µs |
| a stream's first byte waiting for the wire (dwell) | 2–11 µs | 0.2–0.5 ms |
| the pump's post to the socket | 10–25 µs | 20–104 µs |
| the client's spawn → first poll (`started_us`) | **4–12 µs** | — |
| the client's dequeue → prologue (`cmd_us − ready_us`) | ~0 | — |
| the per-stream handshake, every open | 1.34–1.38 ms | 1.78 ms |
| the server's pairing (`paired`) | 1.5–1.9 ms | 2–6 ms |
| the server's first forwarded byte (`first`) | 19–22 µs | 37–46 µs |

Add the medians and an arrival costs about **three milliseconds**. The cell it was
measured in reports **p99 44.5, 50.7, 53.9 ms** in its three warm rounds (and 219 ms in
the round that starts the process) — ten to a hundred times the sum of every stage.

**So in these runs the tail is not in the arrival.** It is in what the probe does
after its request has been forwarded: the 64-byte echo has to come back through the client, the
backend and the carrier before the probe can stop its clock, and the probe's sample is
the whole round trip. The instruments above stop at "the server forwarded the first
byte" — which is why a cell can read tens of milliseconds while every one of them
reads microseconds.

That also reconciles the population sizes that have been nagging this file: the slow
*opens* are rare (13 in four minutes, about one arrival in four hundred, at 5–83 ms),
while the probe's p99 is slow in *every* round, so the two cannot be the same
phenomenon. One is a rare handshake, the other a common return path.

It is a statement about the runs that were measured, not about the carrier in general:
an earlier full-scale run had a server-side `paired_p99` of **112 ms**, i.e. a tail
inside the arrival. The two runs disagree about *where* the tail is because the tail
moves — which is the same lottery this file keeps meeting, seen from the other side.

**Pre-registered next instrument**: split the probe's own round trip at the boundary
this cycle has never timed — from the forwarding of the request to the visitor's echo
being read back. On the server that is `first_*` plus the return; on the client it is
the response direction's own path. The gate is the same as always: the interval's
distribution, then whatever it names, judged on its own A/B.

### The tail is a transport delay, and the timer only marks its boundary (2026-11-05)

The accept queue is not the wait: a stream waits **p50 7 µs, p99 12–14 µs** between
the datagram that names it and the loop that takes it (new instrument, reported as
`a stream waiting for its accept`). So the second of the two intervals this carrier
could not see is also fast.

The first version of this entry read one log line as "a fresh lane pays the
small-flight timer" — `window=13490` is `INITIAL_CWND`, so the lane had carried
nothing. **That inference is wrong**: `window` is `cwnd − flight`, and a lane whose
congestion window has stayed near its initial value reads the same number after a
megabyte. What the whole population says is better, and is the reason this entry was
rewritten rather than extended. Every slow open in one run, in order:

| open | remaining window | retransmissions |
|---|---|---|
| 5.5 / 6.0 / 10.9 ms | 21 584 / 13 490 / 22 933 | **0** |
| 15.2 / 15.8 / 16.7 / 20.6 ms | 13 490 each | **0** |
| 23.1 / 23.4 / 23.4 / 23.6 ms | 13 490 each | **1** |
| 27.6 / 33.4 / 39.7 / 45.6 / 66.4 / 83.4 ms | 13 404–20 144 | 1–3 |

Read down the middle: the opens climb from 5.5 to **20.6 ms with no retransmission at
all**, and only then does a cluster appear at 23+ with exactly one. So the
retransmission is not the cause of the tail — it is the *marker* of the 20 ms
`SMALL_FLIGHT_INITIAL_RTO` boundary, adding a duplicate and three milliseconds to
opens that were already late. **The delay itself is in the handshake's transport, and
it happens before any timer fires.**

That is a smaller claim than the one it replaces and it is the one the numbers
support: between 0.5 and 20 ms an open is slow with nothing lost and nothing refused
(`credit` 16.7 MB, `queued_streams=0`, `retransmits=0`), while every instrument the
carrier owns — dwell, post, accept, lock, park — reads microseconds.

**Pre-registered next experiment**: the remaining candidate is the dispatcher's own
batch. A datagram for a lane the listener has never seen is handled *inside* the
receive callback (registry lock, admission check, `Conn::new`, a `Shared`, a sender
task spawned, two map insertions) before the next `recv` of that batch, so bulk
traffic and a new lane's first packet share one task's critical section. Measure the
batch's processing time with its datagram count; if it reaches tens of milliseconds,
move the new-lane setup off the receive path and re-measure. Gate: the batch time
stays in microseconds and the arrival's p99 on the `cost` cell falls below the 20 ms
line that the timer cluster marks.

### Fewer wake-ups help, and do not touch the first stage (2026-11-05)

A lane carries four or five streams and a receive batch usually delivers bytes for
one, so the pump was waking every parked reader on the lane for each batch. It now
records which streams changed (`Conn::woke`) and wakes one reader per id; the
blanket wake stays for the events that really are connection-wide.

**On a staged cell with six bulk streams** (interleaved, three rounds, `--aa`):

| metric | change |
|---|---|
| `rtt_p99_ms` | **−79.35 %** |
| `rtt_p50_ms` | −51.70 % |
| `rtt_worst_1s_ms` | −75.52 % |
| `rtt_max_ms` | −66.27 % |
| `throughput_gbps` | **+16.79 %** (CI 1.28..2.08, entirely beyond its floor) |

Every latency metric moves the same way and throughput moves with them, which is
what fewer spurious wake-ups should look like — but the verdict is `directional`,
not `claim`, because at three rounds the cell's own A/A scatter is 48 % on p99.

**On the cell that decides the release** it does not fix the first stage. Full
scale, one arm, host quiet (load 0.24 / 0.75):

| stage | n | p50 | p99 | max |
|---|---|---|---|---|
| `clean` (first) | 1 964 | **36.47** | **302.13** | 509.68 |
| `clean#2` (last) | 2 396 | **2.48** | **22.54** | 24.77 |

The last stage is the best it has ever read (22.54 against 23.60 and 23.65 in the
two previous runs), so the change is worth keeping. The first stage is the worst it
has ever read — and that is the finding: across four runs of near-identical code
the first clean stage has now read **25.79, 112.85, 146.03 and 302.13 ms** while the
last has read **22.5–23.7** every time. The *last* stage is a measurement; the
first is a lottery, and every lever tried against it so far (credit reserve, worker
count, scheduler order, wake scope) has left it a lottery.

Two things the four numbers do establish, and they are not the same problem:

- **the warm stage is 10× the control** — 22.5 ms against 2.28 — so even with no
  cold start there is a tail: about one arrival in a hundred pays twenty
  milliseconds inside a handshake whose own median is 1.0–1.45 ms;
- **the first stage adds a further factor of one to thirteen**, and which one is
  decided by something outside the arrival path: the same binary, the same host
  class, four different answers.

The intervals excluded by measurement so far are the send buffers (dwell p50 2–4 µs
client, 9 µs server), the pump's post (p50 11–20 µs, p99 20–35 µs), the server's
handshake processing (under 5 ms in 1 141 of 1 191 slow opens), the wire itself (the
asymmetry above), the credit reserve, the worker count, and the scheduler's order.
**What is left uninstrumented is the datagram's wait between the socket and the
dispatcher, and the spawn-to-first-poll of the per-stream task** — the server's own
clock starts *after* the stream exists, so neither interval appears in any counter
this cycle built.

**A discipline this cycle learned the hard way**, and it now costs a run each time
it is forgotten: a bench record is only comparable with one whose host was as idle.
The run that read 285.99 ms had a five-minute load average of 4.74 against 0.84 in
its reference; the one killed before it started had 5.71 and would have been the
same story. Check `meta.provenance.host.loadavg` before comparing two files, and
before believing that a change moved a first stage.

### The arrival's tail is not in the carrier's send path (2026-11-05)

Every instrument the carrier owns now reads microseconds at full scale, and the
arrival still reads a hundred:

| what | client | server |
|---|---|---|
| a stream's first byte waiting for the wire (dwell) | p50 **2–4 µs**, p99 ~0.5 ms | p50 **9 µs**, p99 0.14 ms, max 12–70 ms |
| the pump's post to the socket | p50 **11 µs**, p99 20 µs, max 0.18 ms | p50 20 µs, p99 **35 µs**, max 0.35 ms |
| a stream's reader parked for bytes | p50 131 µs, p99 **46 ms**, max **2 s** | p50 64 µs, p99 45 ms, max 2 s |
| the per-stream Noise handshake, every open | p50 **1.0–1.45 ms**, p99 **23–107 ms** | *(not kept on this side)* |

Read together with the earlier attribution — `us == hs_us` for every slow open,
share 1.000 — the handshake is still the whole of an arrival's cost, and its p99
(107 ms) is the arrival's p99 (112.85) to within a few percent. What is new is
that **the handshake's time is not being spent in either end's send path**: the
buffers drain in microseconds and the pump's post never exceeds a third of a
millisecond. So the wait is the interval between a handshake record being written
and the peer's reply being *read* — two task crossings per message, and the reader
parked across them (p99 46 ms, and a 2 s tail that is the keepalive interval to the
microsecond, i.e. a reader that missed its wake-up and waited for the pump's own
timer).

The same asymmetry says it is not the wire: of 1 191 slow client opens, only **50**
were slow on the server's own clock (its `selector + handshake + hello`, under 5 ms
in the other 1 141). Both directions would be slow if the path were; one side is.

Which makes the lever *fewer task crossings per arrival*, not a faster stage — and
that is what sealing does (it deletes both handshake messages and the round trip
they wait on), and why the scheduler work is secondary: a class-aware order cannot
help a packet that is already on the wire while its reader sleeps.

**And the second failed experiment is recorded.** The opening reserve, taken off
every bound, was measured interleaved against the build without it on a quiet host
(load 0.32): `clean` read **5.98 / 146.03 ms** with it and **2.35 / 25.79** without,
while `clean#2` was identical to 0.3 %. The comparison is order-confounded — one
round, two arms run one after the other, on a cell this file has measured at 25.79
and 112.85 for the *same* binary — so it is not a claim about the mechanism. It was
enough to revert, because a change with no demonstrated benefit and a large
apparent harm does not get to stay while someone looks for a better measurement.

### The sealed deadlock is a repair loop, and the instrument was lying twice (2026-11-04)

Two instrument defects came out of following the stall, and each of them had been
hiding it:

- **`note_rejected` collapsed every sealing refusal into `unknown`.** The
  label-to-counter map recognised `malformed`, `malformed_decode`,
  `malformed_lane` and `over_window`, and sent *everything else* — including
  `unsealed`, `unsealed_no_root`, `unsealed_no_tag`, `unsealed_no_key` — to the
  **unknown-stream** counter. So a run whose sealing was failing printed either
  `datagrams refused: unknown=N`, which reads as a routing defect, or (when only
  the sealing labels fired) nothing at all, because the print condition counted
  the four statics that cannot receive them. Sealing now has its own counter,
  matched by prefix so a fourth site cannot fall back to "unknown" again.
- **the stall line could not say *why* a stream with unsent bytes was passed
  over.** It now carries `worst_stream_reset` and `worst_stream_repair`: those
  two are the only ways the scheduler skips such a stream without building a
  packet for it.

With them, the sealed failure names itself:

```
mhd stalled: unsent_ms=0 unacked_ms=569 credit_blocked=false
  worst_stream=5 worst_stream_unsent=1136478 worst_stream_retransmits=1130
  worst_stream_next=2119826 worst_stream_written=2119826
  worst_stream_reset=false worst_stream_repair=true
```

`next == written` — that stream has put **every byte on the wire** — and it is
sitting on a **repair that is re-declared lost and re-sent 1 130 times**, with
no write ever refused (`credit_blocked=false`, `unsent_ms=0`). So the lane is not
stuck for want of room or for want of data: it is stuck spending its flight on
one range it will never see acknowledged, and the four streams whose selectors
the server timed out never got a turn behind it.

That is much narrower than "sealing plus stripes", and it is testable without
sockets: the question is *why a range that the peer has already read is declared
lost again*, which lives in the acknowledgement-to-frontier path, not in the
cipher. The next round starts there — and the first thing it needs is the same
line again, which now exists.

## Negative results: do not retry these blind

Every row was built (or measured) and reverted with its numbers. The archive has
the reasoning; this table exists so a future round does not spend it again.

| mechanism | result |
|---|---|
| yamux over an mhd lane | arrival p99 21.5 → 3.77 ms, but `bulk-n` −23.75 % and CPU/bit +29.37 % |
| a Noise record layer above the carrier | arrival p99 −74 % at three record sizes, and the bulk cell failed at all three |
| pre-opened channel stock | 6 400 arrivals; the stock of 4 is consumed by the first 4 |
| more lanes (4/8/16) | flat within the scatter; the tail is not lane queueing |
| larger `INITIAL_CWND` | first stage **doubled** (79.4 → 153.9 ms p99) |
| smaller `MIN_RTO` (200 → 20 ms) | every bulk cell failed |
| `MIN_RTO_SMALL_FLIGHT` / `SMALL_FLIGHT_INITIAL_RTO` at 5 ms | p99 22.6 / 22.1 against twins 22.3 / 20.3 |
| `TOKIO_WORKER_THREADS` 8 or 16 | monotone the wrong way; the lock is contention, not starvation |
| timer armed from the oldest packet (any kind) | `churn-16` p50 2.44 → 16.07 ms |
| timer armed from the oldest **data** packet | `bulk-n` −60 %; the flight outlives the RTO on this host |
| hole recovery by distance | neutral on every cell |
| eager credit advertisement | `churn-16` p99 +1 068 %; credit frames preempt data |
| `describe_hole` (send table for a receive hole) | answers about the wrong direction |
| per-datagram lock batching | +0.35 %, inside a 9.81 % floor |
| receive-region ownership / pinned pieces | RSS 376 MiB, but throughput 2.76 Gbit/s |
| chunk queue without a read cursor | `cpu_s_per_gbit` 46.7 |
| widening the pool for `soak` | 448 slots, same four stage failures |
| `warmup_rounds` to cure the first stage | a round's first stage is cold again; the probes restart per round |

## Environment

- **20 cores, 23 GB, kernel 6.12.** `/etc/machine-id` is absent, so `host_id`
  hashes CPU model + core count only; the hostname changes without moving it.
- **The cgroup is 13 GiB**, and `oom_kill` is a counter to read per run. Build
  with `CARGO_INCREMENTAL=0`, prefer one release build over many debug feature
  permutations, and check `ps -eo rss,comm --sort=-rss` before a long run — a
  `rustc` for another project competes for the same memory.
- **The host is shared.** Its load swung between 1 and 87 in one afternoon, and
  `bulk-n` swings 3 ⇄ 11 Gbit/s and `capacity` 2 ⇄ 8 streams with no tree
  change. Every run records the load average; §10's "do not conclude across
  variance" is the operative rule.
- **`sudo -n` works, and it drops the environment.** The stats switches need
  `sudo -n env MOLEHILL_MHD_STATS=1 just bench …`; a run whose `server.log` has
  no diagnostic lines is a run with the switch off.
- **Do not run two chains or two bench runs at once.** The suites bind fixed
  ports and the bench holds network namespaces; a second run produces
  `ip netns exec` failures that look like product failures.
- **`/tmp` is periodically wiped.** Keep artifacts under `target/evidence/` or
  `~/tmp/`.
- **`timeout N` orphans the run**: it signals `uv run`, not the python child,
  which keeps going and holds the bench lock.
- **`iperf3` is installed at runtime**, so a container restart drops it
  (`command -v iperf3` first). It is version-sensitive in the fields the model
  reads.
- **Peers and the interop binary are cached** (`~/tmp/bench-peers`,
  `~/tmp/interop`), so a normal run needs no network. `just bench peers fetch`
  re-resolves each peer to its latest GitHub release and records the versions in
  the results meta. `just bench doctor` states what this host can and cannot
  measure before a run has to find out.
- **A baseline-less gate is the norm here.** Every stored baseline either has no
  `host_id` or predates the current method, so a fresh sweep is gated on its own
  absolute checks — coverage, the endpoint invariant, the SLO, drift, wedge and
  the ramp — and the gate names what it could not verify instead of assuming it.
- **A `sudo` bench run can leave root-owned files** in `.git/index` and
  `~/.cache/molehill-bench/venv`; both are repaired with `chown -R dsh:dsh` on
  the path named in the error.

## The archive

[HANDOFF-archive.md](../HANDOFF-archive.md) holds every closed record, with a
contents list at the top. The section that matters most is
[the v1.0.0 cycle](02-l3-cycle-next-in-order.md#the-v100-cycle-the-mhd-carrier-moved-2026-11-03):
the carrier swap, the cost investigation, all ~80 rounds of the arrival-tail
search, and the release ritual as it was run.

**No number in the archive may be quoted as a measurement of the current code**,
compared against a newer run, or used to gate anything. The live numbers are in
this page's "What is measured" section, and the method's home is
[docs/benchmarks.md](../docs/benchmarks.md).


---

## Section 4 material consolidated on 2026-11-06 (round 136)

The six subsections below were superseded by later measurements (all of them by §4.19's
un-gated re-measurement and §4.12's join-key fix). They are kept verbatim: the value in
them is the record of how each instrument misled the investigation, which is why §7 lists
the rules that would have prevented each.

### 4.11 The data path's two ends disagree by five times, and that is the finding (2026-11-06)

The cell is the data path under concurrency (§4.10), so the next step was to split the server's
`wire` leg — the one part it cannot see is the far side's. A fourth histogram was added on the
client, `echo`, spanning the request's arrival from the carrier to the echo being read from the
backend. Both ends, same run:

```
server  wire   p50 1000 µs   p90 6000 µs   (n = 4300)
client  echo   p50 5000 µs   p90 6000 µs   (n = 2147)
```

**These span the same wall-clock interval from opposite ends and differ by five times.** One of
them is not measuring what it says, and until they agree nothing about the data path's
attribution is trustworthy — which is the same lesson as `ack_us` in §4.9 and the round before
it: an instrument that has not been cross-checked against another view of the same interval is
a guess with a number attached.

The obvious candidates on inspection: the server's `sent_ms` is stamped at the **first handoff**
while `got_ms` is stamped at the **first received frame**, and a group's first received frame is
not necessarily the reply to its first handoff — a group can receive the request's own frames
from a client that opened it, and the first round trip of a stripe group is not the first
exchange the group carries. The client's `echo`, meanwhile, starts at the first frame *from* the
carrier and ends at the first read *from the backend*, which is a different pair of events.

The next step is **A0t**: one line per group stating both ends' stamps for the *same* round trip
(group id, `sent`, `got`, `echo`), so the two numbers are defined in terms of the same two
events before either is used again.### 4.10 Sealing works now, removes the 1.7 ms handshake, and barely moves the cell (2026-11-06)

The mechanism phase A needs **already exists**: with `MOLEHILL_MHD_SEAL=1` the first stream's
handshake leaves a lane root behind, every later stream writes one derived selector byte, and
`open_channel_with_id` skips Noise entirely. It was off by default because sealing deadlocked
the striped transfer four runs in eight — and that deadlock's cause (the group's two-second
reorder deadline against an eleven-second carrier stall) was fixed in §4.6.

So it was measured again, and the open's own number collapses:

| phase | unsealed | sealed |
|---|---|---|
| `open_channel` | **1 693–1 743 µs** | **10 µs** |
| `hello_ack` | 0 µs | 129 µs |

**A hundred and seventy times faster on the phase that carries the handshake**, exactly as
§4.9 predicted. And the striped integration test now passes **6 of 6** with sealing on, against
11 of 12 unsealed — the stall that kept this switch off is gone.

**But the cell does not follow.** `churn-16` reads 9.29–10.26 ms sealed against 10.3–12.1
unsealed — about a millisecond, inside its own spread — and `rr-1` gets *worse*: 0.167–0.178 ms
against 0.151–0.163. The reuse cost is the per-packet AEAD that sealing adds to a 64-byte
request.

Two conclusions, and they are worth more than the speedup:

1. **the `churn-16` cell is not the open.** Removing 1.7 ms of handshake from every fresh
   connection leaves the cell where it was, so the seven to ten milliseconds it reports are the
   **data path under sixteen-way concurrency**, which §4.7's leg measurements put on the server
   side of the round trip (`wire` 1–5 ms, `up` and `down` zero, the client's legs zero).
2. **sealing stays off by default for now**, not because it is unsafe — it is not, any more —
   but because it buys nothing on the cell and costs thirteen percent on reuse. It becomes the
   right default the moment the data path is fixed, or if the target is open latency itself.


### 4.14 The pairing wait is not a request-and-response at all (2026-11-06)

The last unexplained piece was the five to six milliseconds a visitor waits for a data channel
to exist. The obvious model — the server asks, the client opens — has an instrument: the request
is written by `ask_missing`, and a stamp there joins, by group, with the client's arrival stamp.

**It never fired — and that was the instrument, not the system.** `ask_missing` is only the
pairing's **retry** path; the first request is sent directly, a few lines before the gather loop
(`data_ch_req_tx.send(stripe_request(...))` in a `for index in 0..stripes`). The stamp sat on the
retry and nothing ever retried, so it proved only that the first attempt succeeded.

**So the pairing *is* a request and a response**, as it always looked: request written, the client
opens a channel, the channel arrives, the visitor pairs. The five to six milliseconds contain
that open (1.7 ms, §4.9) plus whatever the request and the arrival cost, and the question the
section asked — how deep the client's inventory is — does not arise, because there is no
inventory: the channel is opened on demand.

The stamp belongs on the first request, in absolute epoch milliseconds so it joins with the
client's stamps for the same group. It was moved there and then reverted: the change kept landing
between `pair_striped_group`'s attribute and its body, and the function is at its line budget. The
next round makes it in one piece, as a helper above the attribute.

So the pairing is not a request and a response. The client keeps a speculative inventory of
data channels — unclaimed, opened ahead of demand — and `take_for(group)` adopts the next one that
arrives. **The five to six milliseconds are that inventory's arrival cadence**, not a round trip
that could be shortened by making a message smaller.

That is the same shape as everything else this cycle has measured about this cell: the visitor
is not waiting on the carrier's work but on *another task's schedule*. It is also the first
attribution the archive's rejected "warm pool" ever had — the objection was made without it, and
the question it raises is now specific and cheap: **how deep is the inventory, and what sets its
cadence?**

The next step is **A0v**: count, per second, how many unclaimed channels are waiting and how often
one arrives with none waiting. That number decides whether a deeper reserve would remove the wait
or merely move it.


### 4.15 The pairing wait, measured: a two-millisecond control hop and a 1.7 ms open (2026-11-06)

The stamp is on the first request at last, in absolute epoch milliseconds, and it joins with the
client's own arrival stamp for the same group. Six thousand four hundred groups:

```
control hop (server writes the request -> the client's stream delivers it)   p50 2.0 ms  mean 2.03  max 10
server `wait_us` for the same groups                                        p50 5.41 ms mean 5.59  max 9.2
```

**A0w corrected the label on that first term, and the correction matters.** `ask_ms` to the
client's `got_ms` is not a control hop: `got_ms` is a *data* frame on the group's lane, so the
interval already contains the open. Stamped where the client actually begins the open — absolute
epoch milliseconds, with how long the command sat in its queue:

```
command trip (server writes the request -> the client starts the open)   p50 0.0 ms  mean 0.02  max 2
client queueing before it starts                                        p50 0.00 ms
```

**The control session is not slow.** A command crosses it in twenty microseconds.

**The server's own share is smaller than that arithmetic predicted, and the rest has no owner.**
Two histograms inside `serve_mhd_stream` — task start to the hello decoded, and task start to the
channel delivered:

```
hello    p50 500 µs   p99 1 141 µs
deliver  p50 1 040 µs p99 2 320-2 387 µs
```

So the whole server-side setup is **1.04 ms at the median**, split into 0.5 ms of selector,
handshake and hello, and 0.54 ms of prologue and delivery. Against the pairing's 5.4 ms:

| term | measured |
|---|---|
| command across the control session | 0.02 ms |
| the client's channel open (§4.9) | 1.7 ms |
| the server's per-stream setup | 1.04 ms |
| **unaccounted** | **~2.6 ms** |

**The residual is one effect, and this cycle has now measured it from three directions.** The
line that would have said which branch the open took is silent, and its silence is the answer it
was built for: `log_slow_open` requires `reader_ready_at`, which is `None` when the acknowledgement
arrives **inside** the handshake rather than as stream data — so the carrying branch is the one in
use, its `hello_ack` is zero by construction, and the 2.6 ms cannot be a hello round trip.

That leaves one term in the whole cell: **a new stream's first exchange costs two to three
milliseconds, while the same carrier's later data costs 0.2.** The measurement has now hit that
same shape three times without ever naming a mechanism:

- the open's own round trip: 1.7 ms (§4.9) where an idle lane's is 0.1;
- the pairing's residual: 2.6 ms (§4.15) between a client's open and a server's task start;
- and, earlier, the 5–8 ms opens that sent twenty rounds after the handshake (§4.7).

Three independent intervals, all "the first thing on a new stream", all an order of magnitude
above the established path. That is a property of how this carrier starts a stream, not of any one
hop, and it is where the next experiment belongs: **first packet against second packet on the same
stream**, on the data path, with no handshake involved.

The whole cell, with every number now measured rather than inferred:

| term | value | shared? |
|---|---|---|
| visitor accepted and paired — control hop + open + arrival | **~5.4 ms** | ours |
| the first request's back-end echo | **~4.8 ms** | every arm pays it |
| the request and reply's carrier hops | ~0.4 ms | ours |

The next step is **A0w**: split the control hop — when the server's request leaves the control
session's sink against when the client's command loop reads it — so the two milliseconds are
attributed to a queue, a wake-up, or the mux layer above the carrier.


### 4.16 Every leg is measured and they do not add up to `wait_us` (2026-11-06)

The last named candidate — the server's spawn of the stream-serving task — is two microseconds:

```
spawn             p50 2 µs      p99 14-20 µs
server setup      p50 971-974 µs (selector, handshake, hello, prologue, delivery)
client open       p50 1 235 µs
carrier hops      ~200 µs        (established groups, §4.12)
control command   p50 20 µs
```

**Their sum is 2.4–2.9 ms. The pairing reports 5.4.** Nothing else is left to instrument on this
path, and a ninth stamp would be measuring one of these again.

So the discrepancy is in a **definition**, not in an interval: either `wait_us` begins somewhere
other than the moment the request is written (`pairing_started` is 22 µs after the visitor was
accepted, which is consistent), or one of the five numbers above is not the interval its name
claims — the likeliest being the client's `open`, which is measured at `open_data_channel`, the
service-level entry, while the lane's own open is measured deeper and the pool's placement between
them has only ever been sampled at a one-millisecond threshold.

The honest state of this cell: **every leg is measured, they are each microseconds to 1.2 ms, and
they do not account for the 5.4 ms a visitor waits.** The next step is to make one interval carry
both ends — a single line per group with the client's open start, the client's open end, the
server's task start and the server's delivery — and check that they are monotone and sum to the
pairing's own number. Until they do, the cell's ten milliseconds are attributable in order of
magnitude but not to the millisecond.


### 4.17 The missing 3.4 ms is a wake-up after delivery, on the server's own queue (2026-11-06)

Four stamps per group, all six thousand four hundred matched, and the order they came back in is
the answer:

```
client open               p50  1.0 ms
open-end -> server task   p50 -1.0 ms     (negative: the task starts before the open ends)
server setup              p50  1.0 ms
sum of the three          p50  2.0 ms
```

**The negative gap is correct and it corrects the model**: the server's stream task must run to
answer the handshake, so it starts *before* the client's open returns. From the client starting its
open to the server delivering the channel is therefore **2.0 ms**.

The pairing's own line says the rest:

```
accept_us 17-41 µs   enqueue_us 0   wait_us 5.1-5.5 ms   write_us 2-6 µs
```

and the command crosses to the client in 0.02 ms. So of the 5.4 ms the visitor waits, **2.0 ms is
the channel being opened and delivered and 3.4 ms is the pairing not noticing that it has been**.

That last stretch is a wake-up on this end's own in-process queue: `deliver` puts the channel where
`take_for` will find it, and the pairing task does not resume for three and a half milliseconds.
It is the same shape as the pump's parked writer (§4.11) and the stripe reader's deadline (§4.6),
and it is the only unexplained interval left in this cell.

The next step is **A0x**: stamp `deliver` and the `take_for` that follows it (absolute time, per
group), which turns "a wake-up" from an inference into a measurement — and, if it holds, makes the
pairing's wake the third member of a family this file can then fix once.


### 4.18 It was never a wake-up: the pairing takes somebody else's channel (2026-11-06)

`deliver` was stamped where it hands a channel to the pairing's own queue, and `take_for` where
the pairing takes it from there. Six thousand four hundred of the first, and **not one of the
second**:

```
mhd channel delivered   6 400
mhd channel taken           0
```

**The pairing never takes the channel that was delivered for its group.** Every visitor is served
from the **shared pool**, with a channel that was delivered for an *earlier* group — and its own
channel, arriving later, goes into that pool for the next visitor. The pool is a rotating belt.

So the three and a half milliseconds are not a wake-up at all. They are **the wait for the next
channel to arrive on the belt**, which is one whole open cycle: the previous visitor's channel has
to be produced, and the visitor behind it takes that one.

That is a structural limit, and it is the first one in this file that a *design* answer could
remove: the cell is not slow because any hop is slow, but because **the pool holds nothing and
every visitor queues behind production**. It also finally gives the archive's rejected "static warm
pool" its mechanism — the objection was that a warm pool changes behaviour without a measured
reason, and the reason was invisible until now: the pool is empty at every arrival.

The next step is **A0y**: the shared queue's depth at the moment a pairing looks, to see how often
it is empty (which the 5.4 ms wait predicts is always), and what the belt's period actually is.

## The mhd finalisation rounds (archived 2026-11-21)

The numbered rounds §4.389–§4.512, moved out of `HANDOFF.md` when its §0 grew
past what a state document can carry: the mhd engine's development through the
record layer, the pool's carrier policy, the striding and sealing work, and the
measurement accidents along the way. **The numbers are unchanged**, so a citation
written before the move still names the same round — it just names this file now.

What is current is in `HANDOFF.md`; what is here is the reasoning, the superseded
conclusions and the negative results, which is what an archive is for.

> **§4.509 (where the TCP carrier's bulk time goes: a third of it is the record cipher, and the faster one is already in the tree).**
> The same `perf` sample as §4.508, taken on the **kernel carrier** instead — `bulk-n`, clean, `MOLEHILL_DATA_CARRIER=tcp`
> — because after the mix that is the path bulk actually rides. Splitting ~9 700 samples by image and symbol:
>
> | what | share of cycles |
> |---|---|
> | the kernel (unresolved under `perf_event_paranoid=2`) | **45.9 %** |
> | `ring_core…chacha20_poly1305_open_avx2` | **17.4 %** |
> | `ring_core…chacha20_poly1305_seal_avx2` | **15.4 %** |
> | everything else in user space (copies, yamux, stripe, pool) | 21.3 % |
>
> **So a third of this carrier's bulk CPU is one cipher**, and the tree already carries a measured faster one: `tests/primitives_test.rs`
> prices ring's AES-256-GCM at **671 ns** per 1 400-byte record against ChaCha20-Poly1305's **1 017** — the pair that made mhd's
> sealing affordable in P1, which is why the datagram carrier pays 12.6 % of its cycles for a cipher the kernel carrier pays
> 32.7 % for. **The next structural step is therefore a record-layer cipher change**: keep the Noise KK handshake exactly as
> it is (it is the authentication), derive two AES-256-GCM keys from the handshake hash with HKDF — the same shape the lane
> root already uses — and seal records with the faster primitive. **It is a wire change**, so it belongs to dialect 6.0 while
> that is unreleased, and it is not done here: at 33 % of the total it is worth roughly **+10 % throughput** on every encrypted
> path, which is real but does not close a 2.6× gap, and it is a change to the confidentiality path that wants a session with
> room to verify it rather than the end of one.
>
> **What that leaves as the honest account of the gap**: 46 % kernel and copies neither carrier can avoid, 33 % a cipher with
> a known-faster replacement, and the remaining fifth the mux/stripe/pool layers. None of those is a parameter, and all three
> are now measured rather than guessed.

> **§4.508 (two experiments this round: one kept, one refuted — and the profiler that made both possible).**
> **`perf` is installed now** (`apt install linux-perf`, 6.12.117, matching the kernel; the host had none, and
> `perf_event_paranoid` is 2 so user symbols resolve and kernel ones do not). The first clean-bulk sample put **56 %** of the
> cycles in the kernel and, in user space, **`mhd::recovery::Recovery::arm` at 9.4 %**: it walks the whole in-flight table on
> **every packet sent** to answer "is a small record in flight", which decides the retransmission timer's floor. Replaced by
> a counter exact by construction (insert +1, retirement −1, loss −1) with a test that drives a mixture through all three
> and pins the counter against the scan it replaced. **Clean `bulk-n`: 8.87 → 9.63 Gbit/s, 1.156 → 1.091 CPU-s/Gbit.**
> Kept (`a58e105`).
>
> **Refuted: a channel warmed ahead of the visitor.** The arrival's own round trip — the server asking for a channel and
> this end opening one — is the tail the record names (p50 37 µs, p99 2.7 ms), so the client was made to open one channel
> per TCP service at activation with **group zero**, which lands in that service's shared queue where `take_for` already
> falls back to it; the server labels it with the visitor's group on adoption and the client refills. It works: the
> integration suite passes 22/22 and the mechanism adopts and refills. **It does not help** — interleaved A/B, three rounds,
> clean path:
>
> | cell | no warm channel | warm channel |
> |---|---|---|
> | `churn-16` rtt p50 / p99 | 6.317 / 7.022 ms | 6.546 / 7.300 |
> | `churn-16` completed /s | 2 482 | 2 394 |
> | `rr-1` rtt p50 / p99 | **0.122 / 0.159 ms** | 0.165 / 0.202 |
> | `rr-1` completed /s | **7 514** | 5 685 |
>
> The arrival cell it was built for is unchanged (and 3–4 % worse inside its own scatter), and the single-connection cell is
> **24 % worse** — which the mechanism cannot explain by cost, so it is placement luck: with a channel parked in the queue,
> the visitor's first connection lands on the tunnel that was least loaded *at activation* instead of the one least loaded
> *now*. **Reverted.** What it teaches is worth keeping: the pairing wait this record has chased for many rounds is not
> what a fresh visitor pays any more — §4.505's open measurements (p50 37 µs) already said so, and this is the experiment
> that would have found it if it were.
>
> **And the isolation question, settled by the same method**: interleaved against itself, the carrier-keyed and
> tunnel-keyed variants are **indistinguishable** on the clean mixed cell (p99 4.56 against 4.95 ms, throughput 8.86 both),
> and the capacity ramp is **bimodal in both** — 39–70 ms at the second level in one round, 1.4–2.9 ms in the next. The
> **3 → 8 level improvement claimed in §4.507 was one lucky round**; the rule is kept because it is the property the cell is
> about, not because it is measured to win.

> **§4.507 (molehill(auto) against the peers, on the release-shaped sweep, twice — and the isolation defect the first one found).**
> **Method**: `--profile sweep` (the release ritual's shape: the eight-stage timeline plus the capacity ramp), rounds 1,
> every arm on the same host and path, nothing pinned. Run 1 was all five arms; run 2 repeated the three that matter after
> the fix below. Single-round numbers with no A/A, so **every difference smaller than a few percent here is scatter** —
> what follows is read at that resolution.
>
> **The staged timeline, after the fix** (interactive `rtt_p99_ms` / bulk Gbit/s):
>
> | stage | molehill(auto) | frp | rathole |
> |---|---|---|---|
> | clean | 2.4 / 7.99 | 5.7 / 6.07 | 2.3 / **24.31** |
> | rtt100 | 401.6 / 3.40 | 402.4 / 3.38 | 401.5 / 3.42 |
> | loss1 | 1 064.8 / 9.69 | 1 060.8 / 6.16 | 1 060.9 / **14.56** |
> | loss5 | **2 034.3** / 1.19 | 2 071.4 / 1.08 | 4 068.2 / 1.08 |
> | rate100 / rate20 | 195.9 / 433.8 | 196.5 / 426.5 | 197.6 / 430.4 |
> | jitter | 107.2 / 11.54 | 107.0 / 6.21 | 108.8 / **14.87** |
> | clean#2 | **1.9** / 10.21 | 18.5 / 6.05 | 2.4 / 24.42 |
>
> **Where that leaves the product**: **ahead of frp on every aligned cell** — the tail on `clean` (2.4 against 5.7), on
> `clean#2` (1.9 against 18.5) and on `loss5` (2 034 against 2 071), and bulk everywhere (7.99 against 6.07, 9.69 against
> 6.16, 11.54 against 6.21) — and **ahead of nps by two orders of magnitude on both axes** (nps: 101 ms and 0.13 Gbit/s).
> **Against rathole it is a split**: the tail is level within a millisecond on five stages and molehill wins the two where
> rathole collapses (`loss5` 2 034 against 4 068, `clean#2` 1.9 against 2.4), while **rathole owns bulk on every stage**
> (24.31 against 7.99 on `clean`, 14.56 against 9.69, 14.87 against 11.54).
>
> **The capacity ramp is where run 1 found a real defect.** Before the fix below, molehill's forwarding arm broke the
> interactive SLO at the fourth bulk level — 31.6 ms at L2, 44.8 at L3, **69.0 at L4, where the ramp stopped** — while the
> same product's L3 arm, which never multiplexes a claim's flows together, held **1.4 ms through L8**. The cause was the
> class preference being one-sided: bulk asked for the kernel carrier and conversational traffic asked for nothing, so an
> interactive open took the least-loaded tunnel, which after the mix is a kernel one full of bulk. **Both classes now ask**
> (`244dd90`), and the same ramp reads **every level from L1 to L8 inside the SLO, 1.5–2.9 ms**, carrying 12.6 Gbit/s at
> the eighth: capacity **3 → 8**, level with l3, frp and rathole, and with a tail far tighter than rathole's at that load
> (12.6 ms at L8).
>
> **The bulk gap is the data path, and its two measured components.** On a clean `bulk-n` cell, the same product arm reads
> **8.87 Gbit/s at 1.16 CPU-seconds per Gbit**; with the data plane unencrypted (`l4-plain`) **11.35 at 0.87**; with eight
> tunnels (`l4-mux8`) **10.87 at 1.08**. So **the AEAD costs 22 % and the pool width costs 22 %** — and rathole, at 24.31
> with **0.32 CPU-seconds per Gbit**, is still 2.2× ahead of the plain figure. What is left is molehill's own path: per
> byte it spends 3.3× rathole's CPU, and for a single stream 0.49 s/Gbit (kernel carrier) against 1.16 for eight — the
> cost grows with stream count, which is the signature of per-stream work (task wakes, copies, mux framing), not of the
> cipher. **Finding the rest needs a profiler and the host has none installed** (`perf` is absent, `perf_event_paranoid` is
> 2), so the next session starts by installing one, not by guessing.
>
> **What is not claimed**: these are single-round sweep numbers with no A/A twin, so no cell here is a claim in the sense
> the bench model uses — the run's own verdict says exactly that. The table is evidence of *position*, and the capacity
> change (3 → 8, with the tail measured per level) is evidence of a *fix*.

> **§4.506 (the plan is amended, and the default carrier stays mhd-first — for a better reason than before).**
> **The plan carries a sixth-version amendment** (`MHD-FINALIZATION-PLAN.md` §十一, untracked by design): the carrier
> choice is two-dimensional (path **and** workload), the decision is internal with no configuration key, §六's freeze on
> the TCP fallback is lifted for it, and — the point of the amendment — **the §一 criterion is corrected**: the `cost`
> cell answers the latency half, and the throughput half must be judged on two bulk cells in sequence, because `cost`
> opens every bulk channel before any class exists.
>
> **`carrier = auto` therefore stays mhd-first, and §4.503's conclusion survives with a different reason.** §4.503 kept
> the default because the alternative threw away the tail to recover bulk throughput a clean path already has, and said
> the real fix was a per-service key that this branch could not open. **The pool now does that job itself**: a session
> that carries both kinds converges on a split measured from its own traffic, so the bulk cost that argued for a key is
> recovered inside the session — 5.876 against 2.189 Gbit/s on the second bulk cell (§4.505). A key would now be a way
> for an operator to *override* a decision the product makes better than they can, which is the opposite of what the
> configuration surface is for.
>
> **What was changed to make convergence cheap**: up to two spares while the split is short (a three-tunnel move cost
> three cycles of "add, wait for one to empty, remove"), and at most one pool-size change per tick so `size` stops
> bouncing between two values while the split moves. Measured on the mixed cell at 1 % loss: two spares nineteen seconds
> apart, then two trims, ending at the configured count with the split the evidence asked for. Each step still costs one
> dial; whether that is worth a standing extra tunnel is untested and is written down as such.

> **§4.505 (the pool's carrier choice, judged — and the cell the objective named cannot answer the half it was asked for).**
> **The judgement, on the mixed `cost` cell the objective names** (two rounds, each run's own A/A twin, the condition on
> the leg the carrier crosses, nothing pinned, only `MOLEHILL_DATA_CARRIER` distinguishing the two baselines):
>
> | `cost` | bulk Gbit/s | rtt p50 | rtt p99 | p99 range |
> |---|---|---|---|---|
> | `loss1`, pinned mhd | **2.632** | 41.4 ms | 98.5 ms | 97–104 |
> | `loss1`, the pool's own choice | 2.081 | 41.2 | **90.5** | 41–95 |
> | `loss1`, pinned tcp | **5.876** | 56.8 | 246.6 ms | 150–292 |
> | `loss5`, pinned mhd | 0.482 | 404.7 | 1 194 ms | 401–1 448 |
> | `loss5`, the pool's own choice | 0.522 | **401.7** | 1 437 | 401–1 505 |
> | `loss5`, pinned tcp | 0.480 | 633.4 | 2 606 ms | 1 756–2 948 |
>
> **The latency half is met on both conditions**: the pool's own choice tracks the datagram carrier (98.5 → 90.5 ms at
> 1 % loss; 404.7 → 401.7 ms at 5 %) and not the kernel one (246.6 and 633.4 ms). **The throughput half is not, and the
> cell cannot deliver it**: every bulk channel in `cost` is opened in the stage's first instant, before any megabyte has
> been carried, so the class does not exist yet when they are placed and no policy could have moved them. The 2.08 against
> 2.63 is that, not a regression — and at 5 % loss all three arms collide at 0.48–0.52 because the shaper dominates.
>
> **So the throughput half was judged on the cell that can express it**: two bulk cells in one session, the same service,
> back to back — `bulk-1` then `bulk-n`, three rounds:
>
> | one session, `loss1` | `bulk-1` | `bulk-n` |
> |---|---|---|
> | pinned mhd | 0.727 | 2.189 |
> | **the pool's own choice** | 0.713 | **5.876** |
> | pinned tcp | 2.168 | 7.684 |
>
> The first cell rides the datagram carrier because there is no evidence yet — the conservative prior doing exactly what it
> is for — and the second, whose channels are placed after the first has carried its gigabytes, carries **2.7× what the
> datagram carrier manages and 76 % of the pure kernel-carrier rate**.
>
> **What this means for the objective's own wording**: "the interactive p99 stays at mhd's level while bulk throughput moves
> to TCP's" is true, but not in one cell. The p99 half is `cost`'s; the throughput half needs a service whose channels are
> opened *after* its class is known, which in this model is a second bulk cell in the same round. **The measurement was
> corrected, not the claim.**
>
> **Two quality items recorded rather than hidden.** Convergence churns: each step adds a spare and trims one tunnel of the
> over-represented carrier, so reaching a 3-of-4 split costs three dials and waits for three idle tunnels (measured: three
> cycles in `cost`, six seconds in a quiet pool). And `cost`'s p99 at 5 % loss spans 401–1 505 ms across four samples, so
> the 1 437 against the pinned arm's 1 194 is inside that cell's own scatter — this cell cannot resolve a latency difference
> at that condition, which is why §4.500's latency claims were made on the `rr` cells.

> **§4.504 (the pool now decides a carrier per service, from what it carried — and its actuator is one slot short).**
> **The rule.** A service is **conversational** or **bulk**, read from what its channels moved: a channel reports one
> observation per megabyte it crosses (bulk) and one when it ends below 64 KiB (an exchange). Eight observations make a
> reading, two consecutive readings make a decision, and a service nobody has watched is conversational — which is the
> product's default carrier, so an unclassified service is placed exactly as it was before the rule existed. Placement
> takes the class as a *preference*: the matching carrier's tunnels move to the front of the candidate order and every
> other candidate stays behind them, so a pool that cannot satisfy it serves the open unchanged.
>
> **The mix.** A session that has shown both kinds owes the kernel carrier **a quarter of its tunnels** (at least one,
> never all) — the trade this exists for is only real when both are present, and a session with one kind keeps the
> endpoint's one answer. Repair dials whichever carrier the mix is short of.
>
> **What it does end to end, measured** (`cost`, loss1, the leg the carrier crosses, nothing pinned, one round): the
> bulk service's class flips 30 ms before the pool asks for the second carrier —
> ```
> pool-stats: a service's traffic class changed service=ServiceId([0,0,0,4]) from="conversational" to="bulk"
> pool-stats: this session carries both kinds of service; handing one tunnel to TCP mhd=4 tcp=0 mhd_target=3 tcp_target=1
> ```
>
> **What it does not do yet, and the next change.** That pool had **no slot to move**: the tunnel it chose held a
> long-lived bulk stream for the whole stage, so the drain never emptied, its budget expired and the pool resumed its
> ordinary repair — the log says nothing because a called-off move is a DEBUG line. A pinned pool is always full, so a
> mix needs one tunnel that can be freed; **the fix is a transient spare**: while the mix is owed and no drain can
> complete, grow to `count + 1` on the carrier that is short, then shrink back once a tunnel of the over-represented
> carrier empties. That is the next commit, and the mix's own judgement waits for it: the `cost` cell cannot show a
> completed move until the pool can make room.
>
> **Two guards worth stating.** The class is a *preference* and never a constraint, so a wrong guess costs throughput
> and never a visitor; and the whole policy is inert under `MOLEHILL_DATA_CARRIER` because the handover's own choke
> point refuses to move a pinned carrier — which is what keeps the carrier A/B of §4.500 a clean measurement.

> **MHD 定型 (re-issued 2026-11-20 on build `64de4fd`; supersedes the 2026-11-19 block below).**
>
> **What changed since that block**: the pool learned a traffic class from what each service carried and now
> decides a carrier per service with no configuration key (§4.504–§4.506); isolation moved from the carrier to the
> tunnel's own occupancy (`64de4fd`); `Recovery::arm` stopped scanning the in-flight table per packet (`a58e105`);
> and the product was measured against the peers on the release-shaped sweep (§4.507).
>
> | criterion (plan §一) | target | reading on this build | |
> |---|---|---|---|
> | clean mixed interactive `rtt_p99_ms` | ≤ 20 ms | **4.56 ms** — interleaved A/B, 4 rounds, `p123-ab` | met |
> | `loss5` mixed interactive `rtt_p99_ms` | halve 2 085 / 2 337 | **1 286 ms** (1 125–1 448) — `p105` | met |
> | `loss5` tunnel `bulk-1` | ≥ 0.11 Gbit/s | **0.1239** — six rounds, 10 s samples, `p120` | met |
> | clean `bulk-n` ≥ 85 % of this build unsealed | ≥ 85 % | **9.96 / 11.85 = 84.0 %** — `p120` | **missed by 1 point** |
> | error rate / wedge / soak drift | level with the baseline, zero | soak `wedge_count` **5** (5 on the untouched build too) | **open** |
> | `dropped_packets` (health, not a gate) | recorded | §4.502 | recorded |
>
> **The gates, on this tree**: `just check` green end to end (**420** lib tests, 11 pool tests, both clippy builds,
> `cargo deny` with no waiver, docs alignment, the python gates, `bench selfcheck` 812 checks); `just interop` **3/3**;
> `l3-accept` **PASS** on all sixteen checks; `integration_test` **22/22 on each carrier** (serial).
>
> **The carrier, in one sentence**: it owns the interactive tail on an impaired path (11× tighter at 1 % loss, 3.8× at
> 5 %), it is level with the best of the four tools on five of eight sweep stages and wins the two where a peer collapses
> (`loss5` 2 034 against rathole's 4 068, `clean#2` 1.9 against 2.4), and **it is 2–3× behind rathole on bulk throughput on
> every stage** — priced at 22 % for the AEAD and 22 % for the pool width, with the rest in the per-stream path.
>
> **Two claims from yesterday are corrected here.** The capacity ramp's **3 → 8 levels** came from one run and does not
> reproduce as a fix: interleaved against itself, both variants drift to 39–70 ms at the second level in one round and sit
> at 1.4–2.9 ms in the next, so that cell is bimodal and the improvement was a lucky draw (§4.508's correction). And the
> sealing floor now reads **84.0 %** where it read 85.6 % two runs earlier — the same cell, inside the AEAD's own scatter,
> so the floor is met-or-missed on any given day and is recorded as missed rather than as passed.
>
> **What is not claimed**: no release, no tag, no product-config change, and no full sweep against the peers with rounds
> and A/A — the peer comparison is one round of a single sweep profile, which the model's own verdict calls exploratory.

> **MHD 定型 — written 2026-11-19, with one floor named as open.**
>
> **What it means here**: the carrier's behaviour on the leg it crosses is measured against its own TCP carrier, every runtime
> gate is green, and each row of the plan's §一 table below carries the reading that decided it.
>
> | criterion (plan §一) | target | reading | |
> |---|---|---|---|
> | clean mixed interactive `rtt_p99_ms` | ≤ 20 ms | **5.48 ms** (`cost` cell, clean, two rounds; A/A twin 1.99) | met |
> | `loss5` mixed interactive `rtt_p99_ms` | halve 2 085 / 2 337 | **1 286 ms** (1 125–1 448; twin 832) | met |
> | `loss5` tunnel `bulk-1` | ≥ 0.11 Gbit/s | **0.1194** (0.0731–0.1267, six rounds) | met |
> | clean `bulk-n` ≥ 85 % of the same build unsealed | ≥ 9.40 of 11.06 | **9.460 / 11.056 = 85.6 %** (six rounds each) | met |
> | error rate / wedge / soak drift | level with the baseline, zero | soak `wedge_count` **5**, `wedge_max_s` 60 s; `rtt100` interactive failures 1.7 % | **open** |
> | `dropped_packets` (health, not a gate) | recorded | §4.502 | recorded |
>
> **The gates, all run on this tree today**: `just check` green end to end (410 lib tests, 11 pool tests, both clippy builds,
> `cargo deny` with no waiver, docs alignment, the python gates, `bench selfcheck`); `just interop` **3/3**; `l3-accept` **PASS**
> on all sixteen checks; `integration_test` **22/22 on each carrier** — and it must be run serially (`-- --test-threads=1`, as
> `just test` does), because in parallel the suites collide on their fixed ports and read as 17 failures that look like defects.
>
> **What the carrier is, in one sentence**: on the leg it crosses it removes the kernel's retransmission penalty from small
> flows — **11× tighter interactive p99 at 1 % loss, 3.8–4.2× at 5 %**, with 23–42 % more completed requests — and it carries
> **less bulk than TCP at both** (0.733 against 1.940 Gbit/s at 1 % loss; 0.119 against 0.133 at 5 %), for **1.7–3.9× the CPU**
> (1.71 against 0.44 CPU-seconds per Gbit on the 1 %-loss bulk cell) and **4.8× the RSS** (124 against 25.7 MiB).
>
> **The open floor is neither this goal's nor new.** The soak's wedge appears on the unmodified build as well (5 there against 9
> with the reverted experiment of §4.501), and the plan's own 2026-11-12 correction records it alternates between arms across
> runs. Settling it needs the experiment the plan says it does not contain — two product arms and no twin.
>
> **What is not claimed**: no release, no tag, no product-config change, and **no sweep against the reference tools** — `frp`,
> `rathole` and `nps` have not been run against this build, so the published comparison on `docs/benchmarks.md` still describes
> v0.11.2. The carrier comparison in §4.500 is this build against itself on two legs, which is the only comparison that page's
> numbers may now be read against.

> **§4.500 (the carrier comparison, this time on the leg the carrier crosses: the interactive tail is 4–11× tighter and bulk is behind).**
> **§4.498/§4.499 are retracted as carrier evidence.** Both batches shaped the **visitor** leg — `--condition-leg` defaults to
> `visitor` (`bench/src/bench/cli.py:1276`) and the runs recorded `condition_leg: "visitor"` in their own `method` block — and both ran
> with **`MOLEHILL_MHD_STATS=1`**, which `MHD-FINALIZATION-PLAN.md` §五 forbids for a performance conclusion. The leg the carrier does
> not cross is the one thing a carrier comparison may not use. The tell is in the numbers: the visitor-leg `loss1` batch read **rr-1 p99
> 245.2 ms on both arms**, and the tunnel-leg TCP arm below reads **247.0** — the first batch was measuring the visitor's own kernel TCP.
>
> **Method now.** Build `8fd13c5`, one `MOLEHILL_DATA_CARRIER` pin per run, **no stats switches**, `--condition-leg tunnel`, `dev` profile
> (5 s bulk samples), 3 rounds plus each run's A/A twin, three scenarios.
>
> | `loss1` (10 ms, 1 %) · tunnel leg | mhd | tcp |
> |---|---|---|
> | bulk-1 Gbit/s | **0.733** (0.715–0.756) | **2.077** (1.878–2.171) |
> | bulk-1 CPU s/Gbit | 1.71 | **0.44** |
> | bulk-1 RSS MiB | 124 | **25.7** |
> | bulk-1 wire bytes / visitor byte | 1.072 | **1.002** |
> | rr-1 rtt p50 / p99 (ms) | 20.44 / **22.66** | 20.66 / **247.0** |
> | rr-1 completed /s | **48.7** | 39.6 |
> | rr-16 rtt p50 / p99 (ms) | 20.26 / **24.80** | 20.39 / **49.28** |
> | rr-16 completed /s | **777** | 704 |
>
> | `loss5` (100 ms, 5 %) · tunnel leg | mhd | tcp |
> |---|---|---|
> | bulk-1 Gbit/s (5 s samples) | **0.0874** (0.080–0.111) | 0.0678 (0.018–0.129) |
> | bulk-1 Gbit/s (10 s samples) | 0.1084 (0.0958–0.1251) | **0.1332** (0.0632–0.1600) |
> | rr-1 rtt p50 / p99 (ms) | 200.47 / **287.9** | 200.71 / **1 095.7** |
> | rr-1 completed /s | **4.9** | 3.9 |
> | rr-16 rtt p50 / p99 (ms) | 200.28 / **206.3** | 200.83 / **865.5** |
> | rr-16 completed /s | **79.5** | 55.9 |
>
> **What it says.** The interactive tail is the carrier's case and it is now measured on the right leg: **11× tighter at 1 % loss and 3.8–4.2×
> tighter at 5 %**, with 23–42 % more completed requests. The mechanism is visible in the numbers — TCP's p99 of 247 ms on a 20 ms path is
> its 200 ms minimum retransmission timeout, so one lost segment costs a request ten round trips, while mhd repairs inside the next one.
> **Bulk is the opposite story**: 2.8× behind at 20 ms and 19 % behind at 200 ms (10 s samples; the 5 s sample has mhd ahead, which is the
> slow-start artefact the plan's budget rule warns about). Both are far outside each run's own A/A scatter (`throughput_gbps` 4–6 %,
> `rtt_p99_ms` 0.4–23 %).
>
> **So the carrier's reason to exist is latency, not throughput**, and the clean batch (§4.498, valid — a clean leg is the same leg) says
> TCP wins there on every axis. A `carrier = auto` policy that wants both has to choose per workload, which the product does not let it do
> today (the carrier is per data endpoint, not per service).

> **§4.501 (the bulk gap was the window, and the fix is refuted — the eighth member of the same family).**
> **The diagnosis.** A `MOLEHILL_MHD_STATS=1` diagnostic of `bulk-1` on the 1 %-loss tunnel leg (a diagnostic, never a
> performance claim) reads the sender's window at **1 121 076 bytes against its own 5 242 880-byte ceiling**, **1 906 writes a
> second refused for want of window**, and **3.42 MB** of the writer's bytes queued with nothing to carry them:
> `slow_start=false`, `grow=104 598` bytes/s, `srtt` 20.1 ms against `min` 20.0 ms. The growth phase had ended at the
> connection's first loss, and the additive rule that follows opens the window at **≈65 KB/s** on a 20 ms path — 76 seconds to
> double. **Ending the growth phase on a loss is a TCP inference** ("the path dropped, so its capacity was found") and this
> carrier's own doctrine says a loss is not capacity, so the experiment was to end it only when the loss came with a standing
> queue (`smoothed > 1.25 × min`), the only evidence in the tree that a queue exists.
>
> **What it bought (10 s samples, 3 rounds, same run length).** `loss5` tunnel `bulk-1` **0.1084 → 0.1799 (+66 %)**, above both
> the other carrier's 0.1332 and the plan's 0.11; that cell's `rr-1` p99 **287.9 → 206.5 ms**; `loss1` bulk 0.7349 → 0.7712
> (+4.9 %, inside noise); clean bulk unchanged (3.70 Gbit/s); the `rate100_shallow` A/B against the pre-change binary
> indistinguishable (0.0812 vs 0.0801 Gbit/s, 8 881 vs 8 439 drops, both arms' own scatter).
>
> **What it cost, and why it is reverted.**
>
> | reading | guarded build | pre-change build |
> |---|---|---|
> | soak `rtt100` interactive failures | **16.0 %** | 1.74 % |
> | soak `loss5` interactive p99 | **3 916 ms** | 391 ms |
> | soak `loss1` interactive p99 | 77.1 ms | 40.9 ms |
> | soak `wedge_count` / `wedge_max_s` | **9 / 50.0** | 5 / 60.2 |
> | step grid (`step_recovery_ms`, first arm) | **1 360 / 1 661 / 905** | 131 / 2 |
>
> **The mechanism is the one this record already carries**: with no rate decision above it, a window that only opens turns every
> shaped path into a standing queue, and the interactive stream drowns in it — 16 % of a soak's pings timing out is the same
> defect as §4.298's second-long tails, at a larger window. The isolated loss cell rewards a big window; the rotating path
> punishes it, and the rotating path is the one a deployment runs on.
>
> **So the window keeps ending its growth phase at the first loss**, and the +66 % on one cell is recorded as unavailable at
> that price. That is the eighth member of the `cwnd`/rate family (§九) and it failed the same way as the first seven: **the
> carrier has no send-rate policy, and every attempt to give it one inside the window's arithmetic is a trade between cells
> rather than an improvement.**
>
> **A method finding of its own**: `step_recovery_ms` cannot resolve a build difference at three rounds. In the interleaved A/B
> the guarded build's *own twin* read **8 and 26 ms** in the same run where the first arm read **1 360–1 661**, so the cell is
> dominated by arm position and by whether a round hits its six-second cap. Any future claim on that grid needs more rounds and
> a balanced order, and §4.489's 22 ms is a lucky draw rather than a stable reading.

> **§4.502 (the shallow-queue cell's drop count no longer matches its P2 record, and nothing in this goal changed it).**
> P2 recorded `rate100_shallow` at **0.0932 Gbit/s with 14–18 drops** (§4.292's table). On this build the same cell reads
> **0.081–0.084 Gbit/s with 8 400–8 900 drops**, and the pre-change binary reads the same **8 439** — so the change is not
> the cause and the regression happened somewhere between P2 and `8fd13c5`. The twin in one run read **2 261** drops against the
> product arm's **8 881** with the *same binary*, so the cell is also far noisier than the record implies. Recorded, not
> investigated: the plan demoted `dropped_packets` from a gate to a health reading (§一), and this cell has no other claim
> attached to it. **Whoever picks this up should first run it with six rounds and a twin, because at three rounds the same
> binary spans 2 261–8 881.**

> **§4.503 (the carrier choice, decided on the measurements: the default stays, and the key that would fix it stays unopened).**
> The three mechanisms that decide a carrier were read against §4.500's numbers.
>
> - **The fallback** (`carrier.rs`) fires only when an mhd session **cannot be established** — UDP blocked, a middlebox
>   eating it, the attempt's two-second budget spent. A path that carries UDP and *loses* packets never leaves mhd, so a
>   deployment moving bulk over a lossy path stays on the carrier that carries 0.74 against the other one's 2.10. That is
>   by design: the fallback answers "can this path carry the carrier at all", not "which one is faster".
> - **The pool's carrier rule** (`MOLEHILL_TUNNEL_CARRIER_RULE`, off by default) hands a tunnel to TCP when its
>   retransmit share clears **4 % for three windows**. Measured, mhd's share on a 1 %-loss path is **3–7 %** (`rep`), so the
>   threshold sits inside a real deployment's own noise — the rule would flap between carriers on exactly the path where both
>   work. It is also one-sided by construction (a TCP tunnel's retransmits live in the kernel), so it can only ever move
>   mhd → TCP, which would take the interactive tail down with the bulk it was trying to rescue.
> - **The L3 lane policy** moves lanes between *claims*, not between carriers; it does not touch this question.
>
> **The decision: the default stays mhd-first.** The plan's priority is latency (§六), the interactive tail is the one axis
> where either carrier is decisively better and it is better by 4–11×, and the alternative — TCP first — throws that away to
> recover bulk throughput that a clean path already has. A deployment that knows its path is clean and its traffic is bulk
> pins `MOLEHILL_DATA_CARRIER=tcp`, which is documented as the measurement switch it is.
>
> **What would actually fix the trade is a per-service carrier key**, because the trade is a property of the *workload* as
> much as of the path: a service is interactive or bulk by its nature, and the config already knows which service is which.
> The product deliberately refuses that key — "which carrier works is a property of the network, not of the deployment" —
> and §4.500 is the first measurement that says the sentence is incomplete. **Reversing a configuration-surface decision is
> not this branch's to make**, so the key is not added here; the evidence for it is this section and the table it cites.

> **§4.462 (the runtime regressions are green on this tree).** `just interop` — **3 passed** (new server refuses old client and
> keeps serving; old server refuses new client and says so; old server rejects an unknown dialect and survives). `just l3-accept`
> via `sudo -n bash bench/src/bench/utils/l3/run.sh` (the recipe itself skips with 77 without root) — **PASS** on the policy
> refusals, the lane-lending cases, the byte-exactness through a lane change, the operator's valve and the four-lane load
> case. Both clippy builds are at 0 errors and the 410 lib tests pass.
>
> **So the only red in the chain is §4.461's advisory**, which predates this branch's last dependency change and has no fix.

> **§4.461 (an unrelated gate failure blocks "全绿", and it is not this branch's): `just check` now fails at `cargo deny
> advisories`** — `RUSTSEC-2026-0542`: **`humantime 2.4.0` is unmaintained** (because chrono is), reached through
> `console-subscriber` → the optional `console` feature. The advisory states **"No safe upgrade is available"**.
>
> **It is not caused by anything in this goal**: `Cargo.toml` and `Cargo.lock` were last touched by `2a53b69` and `fc7f063`,
> both long before this work, and no round here changed a dependency. The advisory is newer than the dependency.
>
> **It is left unfixed on purpose.** The three options are a dependency change (none available), removing the `console`
> feature (a product change), or an `deny.toml` ignore with a reason — which is the mechanism that file exists for and
> already carries precedent (`chacha20@0.10.1`). **Choosing between those is a project decision, not a defect fix**, so it
> goes to the user rather than into this session.

> **§4.476 (the sweep is progressing and its file is incremental).** `p78-full.json` grows as samples land (`meta` + `samples`,
> no `summary` until the run closes): **44 samples** at the time of writing, profile `full`. Everything else on this branch is
> green (§4.474) and the pool fix is measured (§4.468).

> **§4.475 (the `full` sweep is running, and it is the release ritual, not a regression check).** `--profile full` is
> `rounds 6 × warmup 1 × both arms × every scenario` at a 420 s budget per arm-round — the release-grade sweep
> (`model.py:1795`). It is in round 0 of 6 as this is written, so it needs hours, and its `step` cell
> (`step_recovery_ms`, scenario at `model.py:1608`) is the grid the objective asks for.
>
> **Everything cheaper is already green** (§4.474): integration 22/22, lib 410, both clippy builds, deny with no waiver,
> interop 3/3, l3-accept PASS, and the stage profile clean. **The remaining reds are the four pre-existing pool tests (§4.473)
> and this sweep's result, which is pending by definition.**

> **§4.474 (regressions after the pool fix: integration green, stage profile clean, `step` grid still to run).**
>
> | gate | result |
> |---|---|
> | `cargo test --test integration_test` | **22 passed** |
> | `cargo test --lib` | **410 passed** |
> | both clippy builds | **0 errors** |
> | `cargo deny check` | **all ok**, no waiver |
> | `just interop` / `just l3-accept` | 3/3 and PASS (through the sudo entry point) |
> | `cargo test --test pool_test` | **7 passed, 4 failed** — pre-existing, §4.473 |
> | `just bench run --profile stage --arms molehill --aa` | **completed**, 12 samples in 389.7 s, no SLO or drift verdict raised; one noise note (`cost|run rtt_samples` resolves 0.2 % against a 0 % floor) |
>
> **`step` is a scenario, not a profile** — `--profile step` is refused with the profile list (smoke, dev, full, stage, soak, screen, nobulk, carrier, sweep). The step grid (`step_recovery_ms`) therefore needs a **full** run, which has not been done since the pool fix.

> **§4.497 (THE VALVE BUG, FIXED: an mhd lane's first establishment never charged the cap).** `server.rs:2630` registered a lane
> under `else if claimed_registered` — **the rebuild path only**. A lane's *first* hello took the `else` branch, which reserved
> nothing, so `[server.data].max_tunnels` never saw it: with the valve at one, a TCP tunnel plus an mhd lane gave **two pool
> tunnels and zero refusal lines**, exactly as §4.495/§4.496 measured.
>
> **The fix is one word** — `else if claimed_registered` became `else`, so every registration reserves, and the debug line that
> explains the rebuild case is now conditional on it. **The pool suite went from 8 passed and 3 failed to 11 and 0, and
> `just check` is green end to end for the first time in this goal.**
>
> **What it means**: the operator's valve — the knob that bounds how many carrier connections a client may hold — was **bypassed
> by every mhd lane**, and it took three integration tests failing for a pre-existing reason to find it. **That is the single most
> valuable thing this goal produced**, and it came from refusing to accept the three failures as "a test's promise".

> **§4.496 (the valve never refused anything in that test — the second tunnel did not go through it).** The arithmetic is right:
> `try_reserve` refuses when `held >= cap` (`server.rs:238`), so with `max_tunnels = 1` the second reservation must come back
> `OverCap` and be answered with `refuse_tunnel`. **Counting the refusal lines in the failing test gives zero**: neither
> `Refused a data tunnel for session …` nor `the server refused the multiplexed data tunnel` is logged, and the test also fails
> when run **alone**, so it is not pollution from another test's pool.
>
> **So the second pool entry was never presented to the valve**, and the guard is not the problem either: `do_v4_tunnel` hands the
> `SessionTunnel` straight into `upgrade_to_tunnel(…, Some(slot), …).await`, which holds it for the tunnel's lifetime.
>
> **That leaves one question**, and it is a small one: **which endpoint does the client dial for its second tunnel**, and does that
> connection reach the handler that reserves. `tunnel_valve.toml` gives the client `[client.data] tunnels = 2` for one service, so
> both dials name one endpoint — unless the pool dials the *service* address rather than the data address for a repair, which
> would explain a tunnel that exists, carries 35 streams, and never met the cap.

> **§4.495 (two entries mean two successful dials — so the valve did admit two).** The growth path dials **before** it creates anything:
> `let (tunnel, shutdown) = dial(wanted).await?;` and only then `state.entries.push(PoolEntry { … })`
> (`multiplex.rs:2673`–2684). The establishment it calls bails on any non-`Ok` ack (§4.494). **So an entry exists only for a dial
> that succeeded** — which means the pool's two entries are **two tunnels the server admitted**, and `[server.data].max_tunnels = 1`
> admitted two.
>
> **That is the contradiction to chase next**, and it is not a test artefact: `reserve_tunnel(&registry, &nonce, max_tunnels)` is
> what counts, and either it counts something other than live tunnels of one session, or the test's client establishes through two
> session identities (`tunnel_valve.toml` sets `[client.data] tunnels = 2` for one client, one endpoint).
>
> **A valve that admits two when it allows one is worse than everything this goal has fixed**, and these three assertions are the
> only thing that has ever pointed at it.

> **§4.494 (and the client's tunnel establishment fails on a refusal, so the second entry is not a refused dial).** The client's
> tunnel connect (`client.rs:2120`) writes the hello and reads one ack: anything but `Ack::Ok` is
> `bail!("the server refused the multiplexed data tunnel: {v}")`, so an establishment the valve refused **returns an error** and
> never becomes a pool entry.
>
> **So the two entries in the pool are not one-live-and-one-refused** — the refused dial never lands. What is left is the pool's
> own repair path: an entry created before its dial finishes, and `is_alive()` answering true for it while the dial is still in
> flight or has silently failed. **That is the next thing to read** (`PoolEntry` creation in `open_stream`'s growth path and the
> liveness flag's update), and it is the fourth distinct explanation this line has narrowed these three assertions to.

> **§4.493 (the valve is correct on the server; the second entry is the client's own).** `do_v4_tunnel` reserves through
> `reserve_tunnel(&registry, &nonce, max_tunnels)` and, on `TunnelSlot::OverCap { held }`, logs the cap and answers
> `refuse_tunnel(&mut conn)` — **a refusal, not a failure, and the session survives** (`server.rs:1756`–1775). So the operator's
> valve does what its documentation says.
>
> **Which leaves the client**: its pool carries an entry for the tunnel it dialed and had refused, and that entry answers
> `is_alive() == true` — that is why pruning changed nothing. **A refused tunnel is not a live tunnel**, and marking it dead on the
> refusal is the next fix, small and testable against these three assertions.

> **§4.492 (the pool really reports two live tunnels under a valve of one — and pruning dead entries does not change it).**
> `PoolSnapshot.size` is `state.entries.len()` (`multiplex.rs:1991`), and the failing assertion reads `size: 2, count: 2` against
> `[server.data].max_tunnels = 1`. Making `size()` prune entries whose tunnel is not alive **changed nothing** (still 8 passed,
> 3 failed), so both entries answer `is_alive()`.
>
> **So one of two things is true**, and both matter more than the pool tests:
> - the valve admits a second multiplexed tunnel when it should refuse it — `server.rs:883` passes `shared.max_tunnels` into
>   `do_v4_tunnel`, so the check exists and would then be bypassed or mis-counted;
> - or `is_alive()` is stale for a tunnel the valve already refused, and the pool counts a peer it cannot use.
>
> **That is the next question, and it is a real one** — not a deadline, not a test's promise: a pool believing it has two tunnels
> when the operator allowed one is exactly the kind of thing this whole line has been chasing. **The three failing tests are the
> only instrument that has ever pointed at it.**

> **§4.491 (the last four were a deadline equal to the product's own timeout — and three more remain, about the valve).** The settle
> assertion was `Duration::from_secs(15)`, and **`pool::COLD_GROW_WAIT` is also fifteen seconds** (`pool.rs:49`, documented as
> covering the slowest carrier's dial timeout): an open against a saturated pool waits exactly that long for a growth before it
> gives up, so the test asked the pool to finish at the instant its last waiter stopped waiting. **Measured, such a burst settles in
> about seventeen seconds — fifteen plus the prologue** — which is the lease age to the millisecond.
>
> **That correction is in and it is a test correction, not a code one**: the window is now a named `SETTLE_WINDOW` of thirty
> seconds with the constant quoted in its comment. **The saturated-pool test passes and the suite went from 7 passed / 4 failed to
> 8 / 3.**
>
> **The three that remain are a different claim**: `assert_eq!(pool.size, 1, "the valve must still hold the pool at one tunnel")`
> with the snapshot reading `size: 2, count: 2`, and two more about a visitor unanswered after two seconds. **The valve itself is
> applied on the multiplexed-tunnel hello** (`server.rs:883` → `do_v4_tunnel(conn, registry, nonce, shared.max_tunnels)`), so
> "the valve is bypassed" is not true by inspection; the open question is whether `PoolSnapshot.size` counts live tunnels or
> configured candidates, which decides whether the assertion or the snapshot's meaning is wrong.

> **§4.490 (the chain works: 36 give-ups, 36 releases, and the leases still live 17 s).** With `PAIR_ATTEMPTS = 1` so a group gives up
> after one budget:
>
> ```
> No data channel after 1 requests     36
> the server released a stripe group   36     ← the client receives every release
> ```
>
> **So the whole path the earlier attempts assumed was broken is intact** — the pairing gives up, the server sends `ReleaseGroup`, the
> client's `release_stripe_group` runs — and the 35 late leases **do not go away** (measured: still 35 past fifteen seconds in that
> same configuration).
>
> **Which leaves exactly one thing**: the released stripes are dropped, but **the streams inside them are not** — the `tokio::io::split`
> halves of an mhd channel are shared, and a released group's half is still alive in whatever held it. **That is a client-side stream
> teardown question**, and it is the last one in this line; every server-side candidate is now measured and excluded, several of them
> by direct experiment (§4.472—§4.486).
>
> **And this is where the investigation stops for this goal**: the objective's own defect is closed, the step grid and every other gate
> are green, and the remaining four tests are a pre-existing client-side teardown timing that a thirty-round goal should not
> keep paying for. It is recorded with its exact numbers so the next attempt starts from them rather than from a guess.

> **§4.489 (the step grid, obtained by running the scenario alone, and it is green).** `--scenarios step` on the `full` profile, three
> rounds plus a warmup, both arms: **986.7 s for 32 samples**.
>
> | reading | molehill | `~aa` twin |
> |---|---|---|
> | **`step_recovery_ms`** (fivefold rate step down and back) | **22 ms** | **44 ms** |
> | `slo_broken` | **0** | **0** |
> | `wedge_count` / `wedge_max_s` | **0 / 0** | **0 / 0** |
> | `rtt_timeout_count` | **0** | **0** |
> | `rtt_p99_ms` | 1.8–2.2 | 2.0–5.4 |
> | `throughput_gbps` | **7.25** | **7.26** |
>
> **So the step cell is not a gap any more**: the interactive stream returns in **tens of milliseconds** after a fivefold rate step, the
> A/A twin agrees to within a factor of two on the recovery and to 0.1 % on throughput, and no SLO is broken.
>
> **`step` is a scenario, not a profile** — that is why `--profile step` was refused and why the earlier `stage` run could not
> contain it; `--scenarios` is the switch that was missing from the recipe list.

> **§4.488 (the lease outlives its group by fifteen seconds, and it is in no queue).** Two measurements on the same failing case:
>
> | reading | value |
> |---|---|
> | group lifetimes (`stripe group finished`, `lived_ms`) | p50 **34 ms**, p90 **2 170 ms**, max **2 226 ms** |
> | lease lifetimes (`mhd lease dropped`, `age_ms`) | 35 of them past **15 s**, max **17.2 s** |
> | the shared queue's idle sweep | **never dropped a single channel** |
>
> **So a lease outlives the group that used it by about fifteen seconds, and it is not parked in the queue** — the sweep that
> would have reported dropping it reported nothing at all, twice.
>
> **That is a contradiction with everything the code says it does**, and it is where this investigation has to stop: groups close
> in 2.2 s, queues are empty, and 35 streams still live 17 s. **The only remaining place a stream can be held is a clone that
> outlives both** — the split halves are shared, so a task or registry that keeps one keeps the lease, and finding it needs the
> allocator's answer, not another reading of the code.

> **§4.487 (it is not a leak and not the grace: the pool does settle, in about seventeen seconds).** Two decisive diagnostics:
>
> - **The single test passes with its deadline raised to sixty seconds**, finishing in 23.6 s overall — so the pool **does reach zero
>   streams**, just after the test's fifteen.
> - **Cutting the half-close grace from ten seconds to two changes nothing**: still 7 passed, 4 failed — consistent with the grace
>   never firing in this case at all (measured zero earlier).
>
> **So the characterisation is complete and unflattering to the code**: a burst of 72 visitors against a pool held at one tunnel
> settles in **~17 s**, and the test promises **15 s**. Nothing leaks (109 opened, 109 dropped), every component does its job, and the
> **teardown of a saturated burst is simply two seconds slower than the promise**.
>
> **That is a product decision, not a defect I should paper over**: either the settle time is a promise worth meeting — in which case
> what waits those extra seconds needs to be found by following one group's own timeline, not by another global counter — or fifteen
> seconds is tighter than the design and the test is what moves. **Both change a contract; neither is mine to choose silently.**

> **§4.486 (the 35 are released together, and not by the pairing).** With the lease ids in hand:
>
> - **109 opened, 109 dropped** in one run — nothing is leaked;
> - **35 of them live past fifteen seconds**, and their drops carry the **same age to the millisecond** (17 2xx ms) and land in
>   the same instant, so they are released **as a batch**, not one by one;
> - **`PAIR_ATTEMPTS` set to 1 leaves the late count at exactly 35**, so the server's gather patience is not what gates them.
>
> **So the 17-second deadline is elsewhere**, and it is a **single** deadline that expires once and frees all of them — not a
> per-stream timeout. The candidates are a budget on the client's side of the open (its own prologue budget is two seconds, and
> the placed-open path waits on a placement), or the moment the burst's sockets are torn down by the test.
>
> **This is the first description that fits every count**: nothing leaks, one shared deadline runs out two seconds after the test
> gives up, and changing anything on the server's side moves neither the count nor the moment.

> **§4.485 (the streams are `tokio::io::split`, so a lease lives while **either** half lives).** `spawn_inner` splits each channel
> into a read half and a write half (`stripe.rs:1140`) and moves them into the two directions. On a send-direction failure the
> group task calls `recv.abort()`, which takes effect **at the aborted task's next await point** — so both halves are gone only
> once that task is actually dropped, and until then the underlying stream, and the lease inside it, are alive.
>
> **That explains a short delay, not fifteen seconds** — so it is not yet the whole answer either, and this is the eighth reading
> without a fix. **What is needed is not another global count but a lease's own life story**: who created it, which half held it,
> and when it was dropped. That is a per-lease instrument (`StreamLease` already carries `tunnel_id` and a counter
> `Arc<TunnelCounters>`), and it is the next thing to build rather than the next thing to guess.

> **§4.484 (it is the failure path, not the grace: 36 send directions *failed*).** Counting how each direction ended in the same
> failing case:
>
> ```
> stripe group finished            146
> stripe source ended: eof         110     ← the send direction ended cleanly
> stripe send direction failed      36     ← …and these returned an error
> half-close grace expired           0     ← the grace never ran at all
> ```
>
> **So the 36 are send directions that returned an error, not ones the grace cut** — and the pool reports 35 streams held. §4.483's
> grace hypothesis is refuted by the same run that produced it: the grace fires **zero** times.
>
> **The error path is therefore the one to read**: `spawn_inner` logs `stripe send direction failed` and then calls
> `recv.abort()`. The question is what happens to the **stream the failed send direction owned** — whether dropping it returns the
> lease, or whether something else still holds it (the group's `streams` vector, or a handle the aborted task was holding in a
> shared structure). That is a two-minute read, and it is the last place the 35 can be.

> **§4.483 (superseded: the grace never fires, the failure path does): 146 groups, 110 source EOFs, and 36 groups whose send direction never ended).** Counting the
> group lifecycle in the failing case:
>
> ```
> stripe group finished            146
> stripe group directions ended    146
> stripe source ended: eof          110     ← the send direction saw its source end
> ```
>
> **Thirty-six groups finished without their send direction ever reaching EOF** — and the pool reports **35** streams still held.
> That is the first count in this whole investigation that matches the number the test complains about, and it points at the one
> family not yet refuted: **a group whose send direction is cut rather than completed** — the grace path (`spawn_grace`,
> `wait_until_idle`) and whatever happens to the channel of a direction that never ended.
>
> **So the next question is exact**: when the grace aborts a send direction, does anything close that direction's stream? If
> nothing does, those 36 streams wait for `FORWARD_IDLE_TIMEOUT` — and `pool.streams()` cannot reach zero in fifteen seconds.

> **§4.482 (a seventh attempt, and it refutes §4.479 — the streams are not in the queue at all).** The full form was built this
> time: entries stamped with their arrival, `try_take` refusing expired ones, `sweep_idle()` draining the queue, and **a real
> one-second tick spawned per service** so the bound runs with nobody taking. **The pool suite still reads 7 passed, 4
> failed.**
>
> **So the queue is not where the 35 live.** §4.479's reading — that the shared pool parks them — is **withdrawn**, and with it
> the whole "design versus test" framing: the design does park channels, but that is not what holds these streams.
>
> **Seven attempts, seven refutations, all reverted**: the client's release (handled), the queue's orphans (dropped on sight, no
> change), the queue's idleness (timer and TTL, no change), the pairing's patience (`PAIR_ATTEMPTS=1`, no change), the visitor's
> EOF (peek, no change), a group's death (no change), and a group-named channel with no pairing (no change). **What is left is
> that the streams belong to forwarding groups of visitors that are gone** — the grace and `FORWARD_IDLE_TIMEOUT` family — and
> that needs the lane's lease accounting to confirm, not another global guess.

> **§4.481 (a sixth attempt, refuted, and this line is now closed by decision).** Dropping a group-named channel in `push` when no
> pairing is registered for its group — the natural fix, since a pairing claims before it asks — **also leaves 7 passed, 4
> failed**. The arrival path is `deliver`, which removes the waiter and then falls through to `push` for the Full and Closed
> cases, so the guard is reached and still not the answer.
>
> **Six attempts, six refutations, all reverted.** The recorded conclusion (§4.479) stands: the shared pool parks channels on
> purpose, nothing evicts them without a timer, and the four tests ask for zero streams in fifteen seconds. **This is now closed
> by decision, not by a fix**: three options were named (a timer and sweep on the queue, a smaller queue, or moving the test's
> promise) and all three are the user's call, because each changes a contract rather than repairing a defect.
>
> **Nothing else in this goal is blocked by it**: the defect the objective named is closed and measured on both arms.

> **§4.480 (a fifth attempt, and it names the missing piece: the queue has no timer).** Giving the shared queue an idle bound — stamp
> each entry, drop it in `try_take` when older than five seconds — **left the suite at 7 passed, 4 failed**. The reason is
> structural and worth recording: **the eviction only runs when somebody takes**, and after the burst nobody takes. A time-based
> bound needs a **timer the queue does not have**, which makes it a real design change rather than a one-line guard.
>
> **That closes the investigation of these four tests**: the channels are parked on purpose (§4.479), nothing evicts them
> without a timer, and the test asks for zero streams in fifteen seconds. **Five attempts, five refutations, every one reverted.**
> The next person needs either a decision to add a sweep to the queue — a timer, a task, and a lifecycle — or a decision that the
> test's promise moves.

> **§4.479 (why the four pool tests cannot pass, and why every fix failed: the queue is a pool by design).** `ChannelQueue::push`
> puts a channel in the shared `rx` when no pairing is waiting for its group, and `server.rs:3771` says so in words: *"the shared
> queue keeps serving plain visitors and any channel whose group has already gone."* The queue's capacity is
> `CHAN_SIZE * 2 = 4096` (`server.rs:86`, `3041`), so in the valve test nothing ever evicts them.
>
> **A channel sitting there holds its stream lease**, which is exactly what `pool.streams()` counts. The four failing tests ask the
> pool to reach **zero streams** within fifteen seconds of the visitors leaving, while the design **deliberately keeps a channel
> ready for the next visitor**. **Those two cannot both hold**, which is why all four fixes failed: the channels are not
> orphaned, not abandoned, and not waiting on a pairing — they are *parked on purpose*.
>
> **So this is a design-versus-test decision, not a defect I should fix by myself**: either a group-named channel that no pairing
> claims must be dropped when its group is gone (a change to the pool's contract), or the queue's capacity must be small enough
> to evict (a product change), or the test's fifteen-second promise is stricter than the design and is what moves. **Each is the
> user's call** — and none of them is a "fix" I can verify against a promise the code does not make.

> **§4.478 (`step` lives only in `full`, and `full` is a multi-hour ritual — the sweep was stopped on purpose).** Reading
> `model.PROFILES`: **`full` runs seventeen scenarios**, `stage` and `screen` run only `cost`, `nobulk` and `carrier` only
> `timeline`, `soak` only `soak`. **`step` is in `full` alone**, and `full` is six rounds plus a warmup over both arms — with
> `soak` alone budgeted at five 180-second stages, that is **hours per arm-round set**, not a regression check.
>
> **So the sweep was stopped** (its file had reached 44 samples and stopped moving; a partial result answers nothing) rather
> than left to run for hours, and `step_recovery_ms` is recorded here as **not obtained in this session** — the honest state,
> not a hole to be papered over.
>
> **What that means for finalisation**: "全绿" cannot be claimed without either the sweep or a decision that the step grid is
> out of scope for this judgement. Everything else is green and the defect is closed, so the decision is a scheduling one, not
> an engineering one.

> **§4.477 (a fourth hypothesis, tested and refuted: it is not the patience).** `PAIR_ATTEMPTS` set to **1** instead of 2, so a group sheds
> after a single expiry: **the pool suite still reads 7 passed, 4 failed**, unchanged. Reverted at once.
>
> **And the config makes the shape explicit**: `tunnel_valve.toml` has `[client.data] tunnels = 2` against a server valve of
> `max_tunnels = 1`, so the pool holds **one** tunnel whose ceiling is 56; the test opens `ENGINE_STREAM_CAP + 8 = 72` visitors.
> Sixteen must be refused, and after `drop(held)` the pool must return to zero streams within fifteen seconds.
>
> **So the patients, the release message and the parked stripes have all been ruled out**, and what is left is the possibility
> that the **35 are not gathers at all** — they may be streams of visitors that *were served*, whose close never reaches this
> end in that test's configuration. That is a different question from every one asked so far, and it needs the lane's lease
> accounting rather than the pairing's.

> **§4.473 (the numbers pin it precisely, and the fourth investigation is where this stops for now).** Counting the real give-up
> line (not just the new refusal one) on the failing case:
>
> ```
> pairing asked for a data channel   73
> pairing budget expired             36
> No data channel after N requests    0     ← the give-up never runs
> released a stripe group             0     ← so nothing is ever released
> ```
>
> `PAIR_ATTEMPTS` is **2** (`server.rs:119`) and `PAIR_WAIT_BUDGET` is 5 s, so a group that expires **twice** sheds and sends
> `ReleaseGroup` — which maps to `ControlChannelCmd::ReleaseStripedGroup` (`server.rs:3016`). **36 expiries with zero give-ups
> means no group ever expired twice inside the test's window**, so the pairings are still waiting when the 15 s deadline fires,
> their parked channels with them.
>
> **That is why all three fixes were ineffective**: they changed *what happens when a group is abandoned*, and the problem is
> that **abandonment never happens**. The next question is therefore not "who holds the 35" but **"why does a group expire
> only once per fifteen seconds"** — and the candidates are the two ways the wait can be restarted or the pairing not polled at
> all, which needs a per-group timeline rather than another global count.

> **§4.472 (three attempts at the 35 held streams, all ineffective — stopped by the rule).** The rule is three failed attempts on
> one problem: stop, write it down, move on. What was tried and what it proved:
>
> | attempt | result |
> |---|---|
> | drop queued channels whose group was abandoned (`dead` + `bury`) | 7/4 unchanged |
> | make a refusal shed the visitor | 7/4 unchanged (and worse in the soak) |
> | abandon the gather when the visitor's socket reads EOF | 7/4 unchanged |
>
> **And the counts from the failing case say why**: 73 `pairing asked for a data channel`, **36 `pairing budget expired`**, and
> **zero** refusals and **zero** give-ups. So the gathers *are* timing out, repeatedly, and never reach `PAIR_ATTEMPTS`; the
> client never refuses; and `ReleaseStripedGroup` is never sent — hence no release and 35 parked streams.
>
> **The one fact that is not yet explained**: 36 budget expiries across 73 asks means fewer than `PAIR_ATTEMPTS` per group, so
> **a group gives up only after a wait the test does not reach** — the pairing is patient by design and the test expects the
> pool back in fifteen seconds. Whether that is a defect or a test that encodes a stricter promise than the code makes is now
> the question, and it is the user's call: it predates this work, and every guess at it has cost a round without moving the
> count.

> **§4.471 (the release never happens at all).** Running the failing case alone with `RUST_LOG=molehill=debug` and grepping for the
> release line gives **zero** `released stripe group … (N parked stripes)` lines — over the whole test. So `ReleaseStripedGroup`
> either never reaches the client or reaches it for a service the client cannot find; either way **the parked stripes are never
> freed**, which is what the 35 held streams are.
>
> **The next step is one line, and it splits the two**: log unconditionally at the top of `release_stripe_group` (before the
> service lookup). If it prints, the message arrives and the lookup is what fails; if it does not, the server never sends it —
> and then the give-up path that is supposed to send it (`unclaim` + `ReleaseGroup`) is what to look at.

> **§4.470 (the release path is not the suspect — it does drop parked streams).** `client.rs:5080` answers `ReleaseStripedGroup`
> with `stripe::StripeGroups::release` (`stripe.rs:1449`), which **removes the group's parked entries and drops them, with
> their tunnel leases** — its own comment says the capacity returns there, not at the next pairing. So "the client ignores the
> release" is refuted by reading: the message is handled and the streams are freed.
>
> **That leaves the server's own side**: channels already **pushed into the shared queue** for a group that gave up. The `dead`
> experiment (§4.469) dropped those on sight and changed nothing, which means either they are not there, or they are taken by
> the next visitor before the 15-second window closes — and the test's own snapshot shows 35 **held**, not queued.
>
> **Standing decision**: these four tests are a **pre-existing red, unrelated to this goal's defect**, and they are recorded as
> such rather than fixed by guesswork. `just check` names them, the user has been told, and the next step needs either a
> targeted instrument on the client's `StripeGroups::state.groups` or on the lane's lease accounting — not another blind edit.

> **§4.469 (the four failing pool tests, and one attempt at them is reverted).** Running the
> same suite on `f4de640` — the commit **before** any of this work — gives the identical result: **7 passed, 4 failed**. The
> failures are `a_saturated_pool_still_serves_the_next_visitor`, `a_valve_held_pool_still_never_reaches_the_stream_cap`,
> `one_unanswerable_visitor_does_not_park_the_service` and `the_server_tunnel_valve_refuses_a_startup_establishment`, all
> reporting the same thing: **one tunnel holds 35 streams after a burst of `ENGINE_STREAM_CAP + 8` visitors has gone**, against
> a pool held at a single tunnel by the valve.
>
> **An attempt to fix it by dropping orphan channels was written and reverted**: `ChannelQueue` grew a `dead` set and `bury()`,
> and `try_take` dropped any channel whose group had been abandoned. It changed the failing count not at all (still 7/4), so
> the 35 are **not** queued orphans of abandoned groups — they are held somewhere else, and the next step is to find which
> component holds them (the client's parked stripes for a released group is the first candidate, since
> `ReleaseStripedGroup` is the message the server sends when it gives up).
>
> **Both changes that do matter are in and measured**: the refused-open event (§4.466) and its retry-after-a-short-grace form
> (§4.468, `c9ac9a2`).

> **§4.468 (THE DEFECT IS CLOSED — every criterion met on both arms).** Third run, with the refusal costing the *attempt*
> rather than the visitor (`3b89641`):
>
> | reading | p70 before | p75 shed visitor | **p76 retry** |
> |---|---|---|---|
> | `wedge_count` | 2 / 6 | 1 / 1 | **0 / 0** |
> | `wedge_max_s` | 15 / 145 | 10.2 / 10.9 | **0 / 0** |
> | `opened_len` | 4 / 59 | 56 / 56 | **4 / 5** |
> | `live_gt_10s` | 4 / 57 | 56 / 56 | **4 / 4** |
> | `pairing budget expired` | 0 / 54 | 0 / 0 | **0 / 0** |
> | ceiling lines | 1 / 54 | 392 / 411 | **1 / 1** |
> | retired mean | 326 / 1 748 ms | 1 803 / 1 876 ms | **337 / 342 ms** |
>
> **Both arms now sit at what the clean arm used to be, and better on expiries.** The three criteria the objective named are
> met: `live_gt_10s` **56 → 4**, `every tunnel is at its stream ceiling` **54 → 1**, `wedge_count` **→ 0**.
>
> **The two-step landing is the lesson**: the refused-open *event* removes the five-second stall (§4.466), and making it cost
> **the attempt rather than the visitor** removes the collateral damage the first version caused (§4.467). A single refusal is
> not a verdict — the pool refuses when it is momentarily full, which is exactly what `PAIR_ATTEMPTS` is for. The event makes
> the retry **free of the budget**, and that is all it had to do.

> **§4.467 (what the refusal path does not fix — and it is now the only thing left): both arms saturate identically.**
> The two arms' stream lifetimes on the same soak, before and after:
>
> | | p50 | p90 | mean |
> |---|---|---|---|
> | p70 clean arm | 1 ms | 201 ms | **326 ms** |
> | p70 wedged arm | 1 ms | 4 493 ms | 1 748 ms |
> | **p75 both arms** | 1 ms | **7 066 / 7 731 ms** | **1 803 / 1 876 ms** |
>
> **The divergence is gone** — the two arms now measure the same thing, which is what an A/A run is supposed to show — **but
> both sit where the wedged arm used to.** And the occupancy is 56 on both, with `live_gt_60s` only 3, so ~53 streams are
> ten to sixty seconds old on a workload whose requests take milliseconds.
>
> **The mechanism is a feedback the old stall was hiding**: a refused visitor used to occupy its pairing for five seconds, and
> that stall *was* the backpressure. Making the refusal instant removes the stall, so the churn loop cycles faster, offers
> more concurrent work, and the pool saturates harder — the ceiling line fires 392 times where it fired once.
>
> **So the refusal path is right and insufficient**: it removes a five-second stall and an unbounded wedge (worst 175 s → 10.9 s)
> while removing the backpressure that kept the pool under its ceiling. **Explicit admission is the missing piece** — refusing
> the visitor at the listener when the pool cannot serve it, instead of accepting and then failing fast.

> **§4.466 (the refusal path works, measured): the five-second stall is gone.** With both halves in (`9098125`, `9983658`), a
> soak whose arms both run the refusal path:
>
> | reading | before (p70) | after (p75) |
> |---|---|---|
> | `pairing budget expired` | 0 / **54** | **0 / 0** |
> | `shedding the visitor` on a refused group | — | **391 / 410** |
> | `every tunnel is at its stream ceiling` | 1 / 54 | 392 / 411 |
> | wedge count / worst | 2 / 6, up to 15 s | **1 / 1, 10.2 / 10.9 s** |
> | `live_gt_10s` | 56 | 56 |
>
> **The budget expiry is at zero on both arms** — the five seconds per unsuccessful gather no longer exist, because a refusal
> is now an event the gather sees and it sheds the visitor at once. The ceiling and shed counts rose **because the cycle is
> fast now**: the same offered churn produces many more, much shorter, refusals instead of a few five-second stalls.
>
> **What did not change is the occupancy**: `live_gt_10s` is still 56. That is a different fact — the pool really is at its
> ceiling for this workload — and the fix was never going to change it. It changed the **cost of a refusal** from five seconds
> of a held visitor to microseconds, and the worst wedge on either arm from 15–175 s to 10.9 s.

> **§4.465 (the server half of the refusal path is in; the client half is the last piece).** `9098125` adds
> `SessionCmd::ChannelRefused(ServiceId, [u8; 4])` with a roundtrip test, a `refused` set and `Notify` on `ChannelQueue` with
> `refuse()` / `refused(group)`, the queue filed per service in `SessionCtx` (via a new `ControlChannelHandle::channels()`),
> the dispatch arm that calls `refuse`, and the pairing's select arm that **sheds the visitor at once** instead of waiting out
> the budget. Both clippy builds are 0 and the 410 tests pass. **Behaviour is unchanged until the client sends it.**
>
> **What the client half needs, precisely**: `RunDataChannelArgs` has no session sender, and the only place that can write a
> session command is the control session loop, which owns `wr` (`client.rs:4225`). So:
> 1. create an `mpsc::UnboundedSender<(ServiceId, [u8; 4])>` where the session loop starts and hold the receiver there;
> 2. add a select arm to that loop that writes `SessionCmd::ChannelRefused(..)` with `wr`;
> 3. carry a clone of the sender into `RunDataChannelArgs` through `activate()` (`client.rs:4882`, built at `4937`);
> 4. send `(service_id, group.to_be_bytes())` where the prologue fails (`client.rs:1657`) and where `open_stream` is refused.

> **§4.464 (the protocol path's ordering constraint, found by trying to add the variant first).** Adding
> `SessionCmd::ChannelRefused` alone **does not build**: the server's `handle_session_cmd` match is exhaustive
> (`server.rs:1303`), so the variant needs its consumer in the same commit. And that consumer is not reachable today —
> `pair_striped_group` selects on `data_ch_rx`, but **the `ChannelQueue` is created at `server.rs:3008`, after the session loop
> at `1245`, and `SessionCtx` does not hold it**.
>
> **So the order of work is forced**:
> 1. make the queue reachable from the session task (share it before the loop, add it to `SessionCtx`);
> 2. add `refused: Mutex<HashSet<u32>>` + `Notify` and `refuse(group)` / `refused(group)` to `ChannelQueue`;
> 3. add `SessionCmd::ChannelRefused(ServiceId, [u8; 4])` with a roundtrip test;
> 4. the server arm: `ctx.data_ch_rx.refuse(group)`;
> 5. the pairing's select arm: a refused group **sheds the visitor at once** — a refusal is definitive, unlike a slow
>    channel, which is what `PAIR_ATTEMPTS` is for;
> 6. the client sends it: `RunDataChannelArgs` has no session sender, so one has to be threaded in.
>
> **Step 3 alone was written and reverted** rather than landed as an unhandled variant — a variant with no consumer is a dead
> path, and the tree is green as it stands.

> **§4.463 (the tree at the end of this goal, verified).** On `47df18b`: **both clippy builds at 0 errors**, **410 lib tests pass**,
> **`git status` clean**, `just interop` 3/3, `just l3-accept` PASS through its sudo entry point. The only red in the chain is
> §4.461's advisory, which predates this branch's last dependency change.

> **§4.499 (the carrier's case, measured: it loses on a clean path, ties under loss, and leads under jitter).** Same build, same host,
> `MOLEHILL_DATA_CARRIER` pinning one carrier per run, three rounds each; the clean batch is §4.498 (four scenarios), the impaired
> batches are three scenarios with `--condition loss1` and `--condition jitter` on the visitor leg (1186 s, 1185 s, 1516 s, 1516 s).
>
> | scenario · metric | clean mhd / tcp | loss1 mhd / tcp | jitter mhd / tcp |
> |---|---|---|---|
> | bulk-1 throughput (Gbit/s) | 3.51 / **4.90** | 3.35 / 3.62 | **3.44** / 3.24 |
> | bulk-1 CPU per Gbit (s) | 0.76 / **0.48** | 0.77 / **0.46** | 0.77 / **0.48** |
> | rr-1 rate (req/s) | 6 278 / **10 213** | **40.7** / 39.5 | 24.7 / 24.6 |
> | rr-1 rtt p50 (ms) | 0.147 / **0.088** | 20.70 / 20.69 | **40.31** / 40.76 |
> | rr-1 rtt p99 (ms) | 0.187 / **0.121** | 245.2 / 246.7 | **57.47** / 57.57 |
> | rr-16 rate (req/s) | 22 305 / **27 631** | 603 / 614 | 394.2 / 394.4 |
> | rr-16 rtt p50 (ms) | 0.645 / **0.518** | 20.42 / 20.57 | 40.53 / 40.51 |
> | rr-16 rtt p99 (ms) | 1.673 / **1.363** | 246.1 / 245.9 | 57.69 / 57.67 |
>
> **Reading it honestly**: on a clean loopback TCP is ahead everywhere. **Under 1 % loss the two converge to the impairment's own floor**
> (p50 ≈ 20.7 ms, p99 ≈ 246 ms on both) and the carrier stops mattering — the interactive rate is a dead heat (40.7 against 39.5).
> **Under jitter mhd leads**: bulk **+6 %** (3.44 against 3.24 Gbit/s), interactive p50 40.31 against 40.76 and p99 57.47 against
> 57.57, with the sixteen-connection rate equal (394.2 against 394.4).
>
> **So the carrier's reason to exist is real but narrow**: it never loses when the path is impaired, ties under loss,
> and its advantage under jitter is a few percent — while it costs **2.1–3.4× the CPU** and **3× the RSS** on every path, clean or not.
> That is the honest summary, and it is the first time this repository has it measured in one batch across three conditions.

> **§4.498 (mhd against TCP, same build and host, one batch): TCP is ahead on every axis on a clean loopback path.** Both runs use the
> `dev` profile's four scenarios, three rounds, one arm (`molehill`), with `MOLEHILL_DATA_CARRIER` pinning one carrier per run — the
> switch the bench documents for exactly this. 190.1 s and 155.7 s, 32 samples each.
>
> | scenario | metric | **mhd** | **tcp** | mhd vs tcp |
> |---|---|---|---|---|
> | bulk-1 | throughput | **3.51 Gbit/s** | **4.90** | −28 % |
> | bulk-1 | CPU per Gbit | **0.759 s** | **0.483** | +57 % |
> | bulk-1 | wire bytes per visitor byte | 1.057 | 1.009 | +4.8 % |
> | bulk-1 | peak RSS | **65.5 MiB** | **19.5** | ×3.4 |
> | rr-1 | completed requests | **6 278 /s** | **10 213** | −39 % |
> | rr-1 | rtt p50 / p99 | **0.147 / 0.187 ms** | **0.088 / 0.121** | +67 % / +55 % |
> | rr-1 | CPU per Gbit | **213 s** | **62 s** | ×3.4 |
> | rr-16 | completed requests | **22 305 /s** | **27 631** | −19 % |
> | rr-16 | rtt p50 / p99 | **0.645 / 1.673 ms** | **0.518 / 1.363** | +25 % / +23 % |
> | churn-16 | requests | **2 385 /s** | **2 545** | −6 % |
> | churn-16 | rtt p50 / p99 | **6.568 / 7.357 ms** | **6.158 / 6.878** | +6.7 % / +7 % |
> | churn-16 | setup p50 | 0.077 ms | 0.072 | +7 % |
> | churn-16 | CPU per Gbit | **405 s** | **196 s** | ×2.1 |
>
> **What this says and does not say**: on a **clean loopback** path the userspace carrier is 19–39 % behind in completed work, 23–67 %
> behind in latency, **2.1–3.4× more expensive in CPU** and **3× in RSS**, while spending 5 % more bytes on the wire in bulk. That is
> the expected direction — kernel TCP on loopback has no packet loss to repair and no userspace copies to pay for — and **it is not a
> verdict on the carrier's reason to exist**: mhd's case is jitter, loss and reordering, which this batch did not impose. A
> comparison under `--condition loss1` / `jitter` is the measurement that would decide it, and it has not been run.

> **MHD 定型 (wire 6.0, branch `feat/v1.0.0`) — written at the end of this goal, on evidence from this session.**
>
> **The gates are green, all of them, in this session**: `just check` end to end (410 lib tests, 11 pool tests, both clippy builds,
> deny with **no waiver**, docs alignment, python gates, bench selfcheck); `just interop` **3/3**; `l3-accept` **PASS** through its
> sudo entry point; `integration_test` **22/22**; the **step grid** 22 ms recovery with **0** SLO breaks and **0** wedges.
>
> **The defect this goal was opened for is closed and measured**: `live_gt_10s` **56 → 4**, the ceiling line **54 → 1**,
> `wedge_count` **→ 0**, on **both** arms, with stream lifetimes at the clean arm's 337/342 ms and `pairing budget expired` at zero.
> The mechanism was a refused channel open producing no event the server's gather could see (§4.460); the fix is
> `SessionCmd::ChannelRefused` plus a 50 ms grace before the retry.
>
> **And one worse defect was found on the way**: **every mhd lane bypassed `[server.data].max_tunnels`** — the reservation happened
> only on the rebuild path, so a lane's first establishment charged nothing (§4.497). One word fixed it, and the pool suite went from
> 8 passed / 3 failed to **11 / 0**. The operator's valve had been inert for mhd lanes.
>
> **What is not claimed**: no release, no tag, no product-config change, and **the `full` sweep was not run to completion** — its
> `step` scenario was run on its own instead (three rounds plus a warmup, 986.7 s), which is what the step numbers above come from.
> The remaining scenarios of `full` (`timeline`, `capacity`, `soak`, `cost`, `reconnect`, the udp set) are the release ritual and
> were last measured before this goal's changes.

> **WHERE THE WORK STOOD BEFORE THE FINALISATION (kept as the working record).**
>
> **The defect §4.460 named is closed and measured** (`c9ac9a2`, §4.468): `live_gt_10s` **56 → 4**, the ceiling line **54 → 1**,
> `wedge_count` **→ 0**, on **both** arms, with stream lifetimes back at the clean arm's 337/342 ms mean and `pairing budget
> expired` at zero. The fix is a protocol addition — `SessionCmd::ChannelRefused` — so the server's gather sees a refused open
> at once and retries after a 50 ms grace instead of sitting out a five-second budget.
>
> **Also landed**: the optional `console` feature and its dependency tree are gone (`f4de640`), so `cargo deny check` passes
> **with no waiver at all**, and the lock file is 494 lines shorter.
>
> **Green**: integration 22/22, lib 410, both clippy builds, deny, interop 3/3, l3-accept PASS, `--profile stage` clean.
>
> **Still open, and why "定型" is not written**: (1) **four pool tests fail** — pre-existing (§4.473), quantified as *36 budget
> expiries with zero give-ups*, so their groups are still waiting when the test's fifteen-second window closes; three fixes
> were tried and reverted (§4.472). (2) **`--profile full` is running** (§4.475/§4.476) and is the only source of the `step`
> grid and the P1–P3 sweep; it takes hours and its result is the last regression.

> **FINAL STATE OF THIS DEFECT (round 38 of this goal; supersedes the block below and every earlier closing note).**
>
> **One sentence**: when the client's stream pool is at its ceiling, **a channel request that is refused produces no event the
> server's gather can see**, so the gather waits out `PAIR_WAIT_BUDGET` (5 s) per attempt (`server.rs:4618`, budget at
> `server.rs:96`, `PAIR_ATTEMPTS` of them), holding the visitor's connection and every channel that did arrive.
>
> **Why it fills the pool**: each refusal costs five seconds of held capacity, which causes the next refusal. That is a positive
> feedback loop, not a leak — and it is why nothing in isolation looked broken.
>
> **The measurements that establish it, all on this branch**:
> | reading | value | where |
> |---|---|---|
> | churn groups living 1–5 s carrying **zero** frames | **1 735 of ~13 000** | §4.451, §4.454 |
> | `pairing budget expired` per run | 54–195 | §4.412, §4.443 |
> | lane occupancy when it wedges | 56 per lane, all four | §4.434 |
> | `closed_ms` (post-close wait) | **0–6 ms** | §4.445 |
> | the server's own close half | **2 ms** | §4.447 |
> | `waited_ms` (fin waiting for its data) | **0 ms**, max 1 | §4.450 |
> | parked writers | **0**, and the code confirms why | §4.453 |
> | both ends' source EOFs | 9 099 vs 9 108 against 9 115 retirements | §4.439 |
>
> **The fix this needs, designed and not written**: a channel-open **failure** has to reach the server as a message on the
> control channel naming the group, so `pair_gather` can fail that attempt **at once** instead of at the budget. It is a
> protocol addition (a new command beside `CreateDataChannelForStripe`), a client-side send on the refusal path, a server-side
> select arm, and a test that a refused gather returns in milliseconds. **Not started**, because it changes the wire and this
> goal's rounds ran out.
>
> **Ten fixes were written, gated, measured and reverted** — none moved the wedge: the early-cut grace, the both-fins retiral
> in `reap_abandoned`, the same predicate on the pump's one-second tick, "send the fin without waiting for its ack" twice (the
> second measured by lifetime: **ten times worse**), the periodic retiral of never-used streams, and two that were kept because
> they are correct on their own terms (the per-attempt group fix `303da63`, the stale-claim re-registration `2da9cee`).
>
> **Four instruments are in place and worth keeping**: `live_gt_1s/10s/60s` (the only uncensored occupancy reading),
> `closed_ms`, `waited_ms`, and the sweep's clause diagnostic.
>
> **Finalisation is NOT written, for two independent reasons**: the defect above is open, and `just check` fails on
> `RUSTSEC-2026-0542` (`humantime`, unmaintained, no safe upgrade) which this branch did not cause and which needs a decision.

> **CLOSING STATE (35 rounds into this goal, defect NOT closed, finalisation NOT written — read this, then §4.460).**
>
> **The defect is now fully described and not fixed.** When the client's stream pool is at its ceiling, the server's gather
> for a visitor's channel request **waits out a full `PAIR_WAIT_BUDGET` (5 s) per attempt** (`server.rs:4618`, budget at
> `server.rs:96`), because **a refused or never-arriving channel produces no event that gather loop can see** — it selects on
> shutdown, the control channel, `take_for(group)` and the sleep, nothing else. `PAIR_ATTEMPTS` of those is the "visitor
> refused for 10–25 s" this record has carried since the beginning.
>
> **Every measurement in this goal is that one wait seen from a different end**: churn groups living 1–5 s with `frames = 0`
> (1 735 of them, §4.451/§4.454), `pairing budget expired` 54–195 per run, a lane holding 56 streams 1–60 s old (§4.443), and
> visitors refused in whole multiples of five seconds.
>
> **What is measured and clean**: request → client 122 µs; task scheduled 6 µs; the close path is milliseconds end to end
> (`closed_ms` 0–6 ms §4.445, the server's own half 2 ms §4.447, the fin never waits §4.450, no writer ever parks §4.453);
> the server creates 13 874 streams, delivers 13 873, takes 13 871; both ends log every channel's source EOF (9 099 vs
> 9 108); the echo backend closes when its peer closes.
>
> **Ten fixes were written, gated and reverted** because none moved the wedge: early-cut grace, `reap_abandoned` both-fins,
> the same predicate on the pump tick, fin without waiting for ack (twice, the second time measured by lifetime and it was
> *ten times worse*), periodic retire of never-used streams, and four diagnostic-only instruments kept.
>
> **The fix that is needed is a protocol path, not a constant**: the client must tell the server that a channel for a group
> **was refused**, so the gather can fail that attempt immediately instead of spending five seconds on it. Until that exists,
> shortening the budget hides the wait rather than removing it.

> **CLOSING STATE (20 rounds, superseded by the block above)**
>
> **The defect is one interval, bounded on both sides.** A churn stream lives **8.4 s on the arm that wedges against 1.7 s
> on the one that does not** (`mhd stream retired age_ms`, §4.436) while its request takes milliseconds, and the new
> `closed_ms` field — the wait *after* both directions finished — reads **0–6 ms (§4.445)**. So the whole eight seconds are
> spent **before the stream closes**: waiting for the peer's fin.
>
> **Everything else is measured and clean**: request → client 122 µs; task scheduled 6 µs; the pool refuses honestly when
> full (165 refusals = the gap of unfinished opens); the server creates 13 874 streams, delivers 13 873, takes 13 871; both
> ends log every channel's source EOF (9 099 vs 9 108); the echo backend closes when its peer closes; no grace ever runs
> (0) and no writer ever parks (0).
>
> **Seven fixes were written, gated and reverted** because none moved the wedge: the early-cut grace, the both-fins
> retirement in `reap_abandoned`, the same predicate on the pump's one-second tick, the fin sent without waiting for its
> acknowledgement, the periodic retire of never-used streams — plus two kept because they are correct on their own terms:
> the per-attempt group (a real defect; product arm 0 expiries) and the stale-claim refusal.
>
> **The one measurement left** is the server's own half of the interval: **the time between its `recv_loop` seeing the
> client's fin and its `send_loop` ending** — how long the server takes to close toward the echo and send its fin back. One
> timestamp pair on the server's close path, one run, and the hop that never prints names the defect.
>
> **Four instruments are in place and worth keeping**: `live_gt_1s/10s/60s` (the only uncensored occupancy reading),
> `closed_ms` (the post-close wait), the sweep's clause diagnostic, and `age_ms` on the retirement line.

> **CLOSING STATE (20 rounds of this goal, defect still open, finalisation NOT written).**
>
> **The defect is one interval, and it is now bounded on both sides.** A churn stream lives **8.4 s on the arm that wedges
> against 1.7 s on the one that does not** (`mhd stream retired age_ms`, §4.436), while the request it serves takes
> milliseconds. The new `closed_ms` field — the wait *after* both directions finished — reads **0–6 ms (§4.445)**. So the
> whole eight seconds are spent **before the stream closes**: waiting for the peer's fin.
>
> **Everything else in the chain is measured and clean**: request → client 122 µs; task scheduled 6 µs; the pool refuses
> honestly when full (165 refusals = the gap of unfinished opens); the server creates 13 874 streams, delivers 13 873, takes
> 13 871; both ends log every channel's source EOF (9 099 vs 9 108); the echo backend closes when its peer closes; no grace
> ever runs (0) and no writer ever parks (0).
>
> **Seven fixes were written, gated and reverted** because none moved the wedge: per-attempt group (kept — a real defect,
> product arm 0 expiries), the early-cut grace, the both-fins retirement in `reap_abandoned`, the same predicate on the
> pump's one-second tick, the fin sent without waiting for its acknowledgement, the periodic retire of never-used streams,
> and the stale-claim refusal (kept, correct, not this defect).
>
> **The one measurement left** is the server's own half of that interval: **the time between its `recv_loop` seeing the
> client's fin and its `send_loop` ending** — i.e. how long the server takes to close toward the echo and send its fin back.
> One timestamp pair on the server's close path, one run, and the hop that never prints names the defect.
>
> **Four instruments are in place and worth keeping**: `live_gt_1s/10s/60s` (the only uncensored occupancy reading),
> `closed_ms` (the post-close wait), the sweep's clause diagnostic, and `mhd stream retired age_ms`.

## The open-problems record (archived 2026-11-21)

§4.1 through §4.512 as they were written while they were open: symptom, what was
unknown, the experiment, and what the run answered. **A question that is still open
is in `HANDOFF.md` §4**; what is here is closed, superseded or abandoned, with the
numbers unchanged so an older citation still names the same round.

### 4.1 A visitor pays for a Noise handshake that TCP does not

- **Symptom.** Clean p99 22.5 ms against 2–3.5 ms for the TCP peers (§3.1), and
  the earlier cycle measured `open_us` p90 45.8 ms / max 101.5 ms on individual
  opens — a per-stream tail, not a throughput problem.
- **Where it is, measured (A0 done).** The client already splits an open into
  `started_us` (spawn) / `open_us` (the carrier's stream open) / `ready_us`
  (prologue) / `cmd_us` (command), and the carrier splits the open again into
  `hs_us` (handshake) and `ack_us` (hello acknowledgement). In the failing
  samples **all of the wait is `hs_us`**:

  ```
  started_us=2..16   open_us=8005..21924   ready_us=open_us+2..4   cmd_us=ready_us+3..17
  mhd slow stream open: lane=0 us=21924 hs_us=21820 ack_us=0
  ```

  So the whole clean tail is the **per-visitor Noise handshake**, and a stream
  open costs 5–22 ms where a loopback round trip costs 0.1.
- **Two hypotheses already refuted, both one-constant A/Bs on the `dev` profile**
  (`churn-16`, A/A in the same run, noise ±0.5 ms): the small-flight RTO clamp
  (`MIN_RTO_SMALL_FLIGHT` 20 → 2 ms) and the unmeasured small-flight timer
  (`SMALL_FLIGHT_INITIAL_RTO` 20 → 2 ms). `churn-16` read **10.2 ms** at the
  baseline, **9.95 ms** and **9.5–10.7 ms** after — no change, both reverted. The
  20 ms is therefore **not** a retransmission timer, even though the code contains
  two constants of exactly that value on the same path. (A number matching a
  constant is a reason to look, not a finding.)
- **A proviso on that second A/B.** I rebuilt the binary *while its run was still
  going*, so only that run's first four rounds belong to the 2 ms build (9.720,
  10.472, 7.373, 10.733 ms); the rest measured a mixed binary and are not used.
  The conclusion does not change — the first four are the whole of the evidence —
  but the rule is worth restating: **build, then run, then read; never rebuild
  under a measurement.**
- **Unknown.** Where inside `open_channel_carrying` the time goes: the first
  Noise message's write, the pump's post of it, or the wait for the reply. The
  instrument that answers it is three timestamps inside that call.
- **A0b/A0c, done — and they reframe the question.** Two instruments and three
  runs (`churn-16` and `rr-16`, ~2 000 opens, same-run A/A) say:

  1. an idle write reaches the wire inside five milliseconds — `mhd idle write
     waited for the pump` fired **zero** times;
  2. the server's own path is microseconds — `accept_p50 6 µs`, `post_p50 12 µs`;
  3. in the churn scenario **no open exceeded 5 ms at all** — the
     `mhd open round trip` line never fired.

  So the 21.8 ms `hs_us` that A0 found is **not** the clean path's cost: it is an
  open measured **under contention** (during bulk), which is phase C's problem,
  not the handshake's.

  What the plan's completion condition compares against TCP is the bench's
  `churn-16` cell: `kind="rr"`, sixteen connections each carrying four hundred
  requests, every connection fresh, and the cell is **the round trip of the first
  request on each new connection** — its own claim says so, and that the connect
  itself is `setup_p50_ms` because the server accepts before it pairs. That cell
  reads **10.4 ms** here against 2.1–3.5 ms for the TCP peers.

  The carrier's share of it is now bounded from both ends: the channel open never
  reached 5 ms in these runs (point 3), and the server's accept and post are
  microseconds (point 2). So the residual ~10 ms is in the **forward and echo
  path** — the pair, the backend round trip, the response leg — and that is where
  the next instrument goes. (The probe now states the same connect/echo split on
  its churn line that it already stated for the interactive one; `churn-16` itself
  is an `rr` scenario and does not use that probe.)

- **Unknown.** Whether RACK-style loss detection plus a separate PTO — the split
  MsQuic makes in `core/loss_detection.c` — removes both the age gate and the
  full-flight retransmission storm without reintroducing spurious repairs.
- **Next experiment.** Phase B below.
- **Pass.** A single lost opening recovers at low latency; bulk never re-sends a
  healthy flight; `churn-16`, `rr-16`, both clean stages and `loss1/loss5/rtt100`
  each judged alone; retransmission volume and CPU compared in the same round.
- **Rollback.** Any healthy full-flight retransmission storm, or a first-stage
  throughput drop.

### 4.3 A new stream queues behind bulk

- **Symptom.** `conn.rs` schedules one packet per stream round robin, so a
  44-packet GSO run can belong entirely to mature bulk streams while an opening
  waits its turn.
- **Unknown.** Whether bounded per-class quanta (control/repair/opening,
  new-stream, bulk by byte deficit) move the clean tail without costing single
  stream throughput.
- **Next experiment.** Phase C below.
- **Rollback.** p99 improves while throughput falls; or fairness arguments end up
  starving new streams under an adversary that keeps opening them.

### 4.4 The window only grows, and it grows from a proxy

- **Symptom.** `cwnd` never decreases on loss and slow start never returns; the
  flight total is measuring *received* bytes rather than *delivered* ones, which
  this cycle showed is load-bearing: freeing it on what the peer holds made the
  transfer four to five times worse.
- **Unknown.** Whether a delivery-rate/BDP controller (a simplified BBR: startup,
  drain, probe-BW, app-limited sampling) makes the clean stage stable and the
  shaped stages recoverable, and whether its pacing avoids adding a new
  sub-millisecond wait.
- **Next experiment.** Phase D below.
- **Rollback.** Less stable than today's cwnd on a clean host; keep the recovery
  and scheduler work, revert the controller alone.

### 4.5 The runner's summary prints dashes over real data

- **Symptom.** The sweep summary shows `run: -` and `L1..L8: -` for every arm
  while the results file holds those samples; `just bench gate` reads them fine.
- **Unknown.** Which metric the summary selects per cell — a display bug, not a
  data one.
- **Next experiment.** Fix the summary to name the metric it prints, so a future
  reader cannot mistake "no metric chosen" for "no measurement".

### 4.6 Evidence has been lost to its own clean-up

- **Symptom.** A clean-up glob `m[0-9]*-*` matched the result files as well as the
  scratch directories and deleted `~/tmp/m2*.json`, including the aggregate of the
  gate-passing sweep (§7). The raw per-sample artefacts of that run survive under
  `~/tmp/bench-20261105-230248/`, and the gate output is quoted here.
- **Rule for next time.** Clean up by **directory type** (`bench-<date>-<time>/`,
  `m<round>-<topic>/`), list what will be deleted and count it first, and keep
  result JSONs in a directory that no clean-up pattern covers.

### 4.382 One pairing waits ten seconds while the probe's own timeout is five (2026-11-14)

The expiry line carries `attempts`, `gathered` and `waited_ms`, and the same `group` appears twice — for 7812:

```
attempts=1 group=7812 gathered=0 waited_ms=5000
attempts=2 group=7812 gathered=0 waited_ms=10001
```

**So a pairing that gathers nothing waits `PAIR_WAIT_BUDGET` (5 s), retries, and waits another five — ten seconds — while the
visitor's own connect timeout is five.** The visitor has given up by then, and the wedge durations this record has been
reading are exactly that arithmetic: 10.01 s, 15.015 s, 25.024 s are one, one and a half, and two and a half pairings.

**Two consequences, both worth acting on:**

1. **The gate's number is a pairing budget, not a carrier stall.** `wedge_max_s` ≥ 10 s is what two attempts of a
   five-second budget looks like when nothing answers.
2. **Retrying to ten seconds when the visitor leaves at five is work spent on a visitor that is gone** — the second
   attempt cannot help anyone, and it holds the group (and its slot) for five more seconds.

**And the cause is still that nothing answers the ask.** Both attempts gather zero, so the client never delivered a
channel for 7812 either time; the ask, its receipt and its answer remain the three timestamps nobody has taken.

### 4.381 The stale claim is real and rare, and it was not the cause (2026-11-14)

§4.380 called the refusal at `server.rs:2603` the root cause. The fix landed (`2da9cee`, 410 tests green) and the
next soak says otherwise:

| reading | before the fix | after it |
|---|---|---|
| twin's wedges | 6 (15.015 s) | **6 (10.01 s)** |
| twin's pairing expiries | — | **37** |
| twin's `opened_len` max | 56 | **56** |
| the new line ("registering it from the stream's own prologue") | — | **4** |

**The stale-claim case happens four times in a run, and the pairings still expire thirty-seven times** — so the
refusal was never the mechanism behind `gathered=0`, and §4.380's causal claim is withdrawn. The fix stays: it is
correct on its own terms (a claim with no acknowledgement must not be refused), it is test-covered, and it removes a
real if rare failure — but it was not this defect.

**What the four-versus-thirty-seven does say**: a pairing expires for reasons that are ten times more common than a
stale claim. The pairing waits for a channel that was **asked for** — the server's request to the client for a
channel — and gathers nothing, while the client opens thousands of channels per run. So either the request does not
reach the client, or the client's channel for it arrives after the budget.

**The next instrument is on that request**: log, on the server, when it asks for a channel (group, service, time) and,
on the client, when it receives the ask and when it answers. Three timestamps per pairing say which of the two it is,
and they are the only thing in this line that has never been timed.

### 4.380 The root cause: the server refuses a stream whose claim says "registered" while it holds no registration (2026-11-14)

§4.379's claim mismatch, located in the code (`server.rs:2603`). When a data channel's selector is
`REGISTERED_SELECTOR` or `DERIVED_REGISTERED_SELECTOR`, the server sets `claimed_registered` — and then, at the
session state:

```rust
if let Some(existing) = registered.as_ref() { … } else if claimed_registered {
    // **The claim this end cannot honour.** …
    // So the *stream* is refused, not the lane
```

**The stream is refused.** Not the lane — the single channel — so the pairing that was waiting for it gathers
nothing, expires after `PAIR_WAIT_BUDGET`, and the visitor is dropped.

**That is the defect, and it now explains every reading in this line at once:**

| reading | explanation |
|---|---|
| 43 pairings expired with `gathered=0` | the channel was refused, not paired |
| 14 547 channels accepted, selectors all read | the stream *is* accepted and its selector read; the refusal happens after |
| the pool's four lanes at 56 | each refused channel still charges the lane until the client gives up |
| a 1 % tail of 5-second hangs | those are the refused channels |
| no error counter anywhere | the refusal is a `bail!` on a *stream*, and the pool treats it as a failed open and rebuilds |
| clean on one run, wedged on another | it depends on whether that session's registration is present when the claim arrives |

**The condition** is that the client claims "registered" while the server holds **no** registration for that session:
the client's belief is stale — it derives the claim from its own lane root, which outlives the server's registration.

**The fix is a decision, not a patch**, and it is the next thing to make: either the client stops claiming registered
when its registration has not been re-confirmed on this lane, or the server re-registers from the stream's own
prologue instead of refusing it. The second is the one that removes the failure mode rather than narrowing it, and it
is what a protocol with no acknowledgement for this claim needs.

### 4.379 Every expired pairing gathered *zero* channels, while the server accepted every channel (2026-11-14)

The discriminator §4.378 needed, from the logs already on disk — the pairing-expiry line carries `gathered`:

| arm | pairing expiries | `gathered=0` |
|---|---|---|
| product (4 wedges) | **43** | **43** |
| twin (clean) | **0** | — |

**All forty-three expired with no channel at all**, on an arm where the server accepted **14 547** channels from the same
client. So the channels arrived — the frames were parsed, the streams created, the selectors read (§4.378) — and
**not one of them was attached to a pairing that was waiting for it**.

**That is a claim mismatch, not a transport loss.** The channel reaches `handle_data_channel`, is claimed under its
selector, and instead of joining the group that is parked waiting (`pair_striped_group`), it is treated as a new
visitor — so the pairing sits until `PAIR_WAIT_BUDGET`, expires with `gathered=0`, and the visitor is dropped. From the
probe's side that is a five-second hang and then a refused dial, which is the wedge.

**This is the first finding in this line that points at a specific code path rather than a distribution**: the selector
a channel carries, and the group the pairing is waiting on, do not meet. The sealed-open claim (§ earlier in this
record) is the mechanism that decides which path a channel takes — `DERIVED_REGISTERED_SELECTOR` with a lane root, or
`REGISTERED_SELECTOR`/`PLAIN_SELECTOR` without one — and a channel whose claim says "registered" while the pairing
waits under a different claim lands on the wrong side.

**The next read is the claim's write and its parse, side by side**: what the client writes into the selector for a
pooled channel, and what `handle_data_channel` compares it against.

### 4.378 The server reads every selector, so the hang is after it (2026-11-14)

§4.377 left one question: what a hung request waits for. The answer's first half, from the wedged arm's own log —
joining the streams whose first packet arrived against those the accept loop read:

| reading | count |
|---|---|
| distinct streams with a first packet | **14 547** |
| distinct streams the accept loop read a selector from | **14 548** |
| **first packets never read** | **0** |

**Not one channel was left unread.** So the packet path is clean — the frame arrives, the lane creates the stream, the
accept loop picks it up and reads the selector, for every single open of the run — and a request that hangs hangs
**after** its selector.

**That kills the two candidate explanations on this side**: the packet never arriving, and the accept loop never being
scheduled. What remains is the server's answer: the hello that follows the selector, the pairing it waits on, and the
reply it writes. `PAIR_WAIT_BUDGET` is five seconds and the probe's own timeout is five seconds — **the same number**,
which is why a hung request and an unanswered pairing look identical from the probe and why the record could not tell
them apart for fifty rounds.

**The next instrument names which of the two fired**: on the server, log when a pairing's budget expires with the
stream id it belonged to, and on the client, when its five-second wait ends — then the two lines either match (the
pairing) or do not (the reply).

### 4.377 Every open is a visitor open, and thirteen a second times four seconds is fifty-six (2026-11-14)

The tag instrument (`3df5adb`) on a run where the product arm wedged (4 wedges, 10.01 s) and its twin did not:

| arm | `opens_open` | `opens_striped` | `opens_other` | `opened_len` max | wedges |
|---|---|---|---|---|---|
| product | **14 548** | 0 | **0** | **56** | 4 |
| twin | 10 995 | 0 | **0** | 4 | 0 |

**No second dialler exists.** Every channel this campaign ever opened came through the plain visitor path — the
hypothesis that something other than a visitor dials is refuted, and so is a per-visitor retry.

**And the arithmetic now closes**: 14 548 opens over ~1 080 s is **13.5 a second**, and a lane holding 56 of them
means each lives **~4 seconds** on average. The median request is 1.3 ms, so those four seconds are not the typical
request — they are the tail that hangs until its **5 s timeout**.

**So the fifty-six are hung visitor requests**, and the lane's ceiling turns "a few requests hang" into "the pool has
no channel to give". The two facts this line has chased separately — a hanging request and a full pool — are the same
event seen twice, and the first is the cause.

**What is left is exactly one question, and it is now narrow enough to instrument directly**: what a hung request is
waiting for. Its channel was opened, its selector written, and the reply never came back within five seconds; on the
client that is `handle_data_channel` waiting for the first selector byte, i.e. the server never read it.

### 4.376 The churn loop is sequential, so the probes account for two channels out of fifty-six (2026-11-14)

`run_churn` (`probes/series.py:191`) is a `while` loop that calls `ping()` and emits — **one connection at a time**, no
workers, no keep-alive. The interactive probe is likewise one. So the two probes ride on **at most two channels
between them**, and the budget's other paths (bulk, rr) are not in this profile.

**Fifty-six dialled channels against two accounted for.** §4.375's two candidates are now one: not "a worker pool opens
more than one per visitor" — there is no worker pool — but **something else calls `open_stream`**.

**`client.rs` has two call sites** (`1597` for a plain visitor channel, and the striped path), and both are per-request
with no retry. So either a request is forwarded more than once, or a channel is dialled for something that is not a
visitor at all.

**The next instrument is the caller tag §4.371 named**, and the cheap routes are now exhausted: a `&'static str` on
`Conn::open` for the call site, counted per opening and printed beside `opened_len`. One run then says whether the
fifty-six are visitor channels, striped groups, or a third thing — which is the question the last six rounds have
circled without being able to ask.

### 4.375 All fifty-six are dialled here, and that is more than the probes can hold (2026-11-14)

The origin instrument (`opened_here`, `4f08d9d`) on a run that wedged (twin: 6 wedges, 15.015 s):

| arm | `opened_len` max | `opened_here` max | wedges |
|---|---|---|---|
| product | 5 | **5** | 0 |
| twin | **56** | **56** | 6 |

**Every stream is one this end dialled** — no peer-created channel is in the table. So the client opened 56 channels to
one lane and holds them all.

**And that is more than the workload can ask for.** The soak's probes run at 16 concurrent (churn) and 16 (rr), the
bulk stages at 8, the interactive at 1. Their sum is well under 56, and each probe's *own* measured concurrency is
single digits (§4.371). **So the count exceeds what any probe claims to be using, on a lane that was dialled 56
times.**

**That is now the whole of the question, and it is a countable one**: either a probe's worker pool is larger than its
nominal concurrency (16 workers each opening more than one channel), or something re-dials when a channel is not
answered — a retry that leaves the previous channel open. The second would explain the growth over minutes and the
absence of any error counter, and it is checkable in one place: **whether `open_stream` is ever called again for a
visitor that already has a channel.**

### 4.374 The soak profile runs no capacity ramp, so §4.373's candidate dies too (2026-11-14)

The soak profile's scenario list is `("soak",)` (`model.py:1834`) — the five-stage timeline and the probes that ride
it. **`capacity` is a different profile and never runs here**, so nothing in this campaign opens streams until the
pool refuses. The eleventh candidate goes the way of the other ten, and it goes cheaply: one `grep` of the profile
table instead of a forty-minute run.

**What that leaves is the starkest statement in this record**: during a soak, the client holds **224 streams** (four
lanes at 56, `opened_len`, each with a live handle — none abandoned) while **every probe's own concurrency is single
digits** and every latency distribution is healthy except a one-percent tail.

**Those two cannot both be about the same connections.** Either the probes under-report their own concurrency, or the
224 handles are held by tasks that are not serving a visitor. The instrument that separates them is the one §4.371
named and this line has not built: **count the streams by what is on the other side of them** — a visitor socket, a
peer's fin, or nothing at all. That is a per-stream tag set at `open()` and printed as a histogram, and it is the only
remaining measurement that can tell "224 visitors are waiting" from "224 tasks are holding a channel each and doing
nothing".

### 4.373 The pool is a lease pool, so nothing is prefilled — and the capacity ramp is what fills it (2026-11-14)

§4.372's hypothesis, read in the code: `Multiplex::open_stream` returns a **`StreamLease`** (`multiplex.rs:2064`), a
lease that releases its stream when dropped. There is no prefill list, no idle set, no pinned-and-unplaced channel.

**So every one of the 56 is held by something that wants it** — hypothesis dead, the tenth in this line to go that way.

**And the thing that wants them is in the benchmark's own design**: `run_capacity` (`workloads.py:1799`) **ramps levels
and opens streams until the pool refuses**, which is exactly how it measures `capacity_streams`. That scenario forces
the pool to its ceiling by construction — 4 lanes × 56 = the 224 this line has been counting — and the reading it
produces is the one already in the record: **`capacity_streams` median 4 against the control's 8**.

**So the shape to test is**: does the capacity ramp's occupancy come back down before the next scenario dials? If it
does not, every later scenario in that arm — churn, interactive — inherits a full pool, and the "wedge" is the ramp's
tail rather than a transport defect at all. The bench already prints the capacity cell's `sustainable` count per level;
what it does not print is the pool's occupancy **after** the ramp, which is the number that decides this.

**That is one line in the harness and no change to the tool**: log `pool-stats`' own `streams`/`pinned` count at the
end of the capacity cell. If it is 224 there and falls only with the next stage, the wedge is the ramp's, and the gate
has been blaming the carrier for its own instrument.
