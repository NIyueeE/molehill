# Benchmarks

One model produces every performance number in this repository, and this page
owns its method: what is measured, how a metric is defined, how to read a
chart, what the numbers may be compared with, and how to reproduce a run. The
published release tables are in the [README](../README.md#benchmarks) and the
[peer comparison](#where-the-product-stands-against-the-peers-2026-12-29-this-model).

Chinese mirror: [benchmarks.zh.md](benchmarks.zh.md).

<!-- TOC -->

- [What is measured](#what-is-measured)
- [The bench model (the measurement standard)](#the-bench-model-the-measurement-standard)
- [The conditions and the stage schedule](#the-conditions-and-the-stage-schedule)
- [How to read the charts](#how-to-read-the-charts)
- [Running it](#running-it)
- [Reading a result](#reading-a-result)
- [The gate](#the-gate)
- [What the model cannot answer](#what-the-model-cannot-answer)
- [What each configuration choice costs (per-decision measurements)](#what-each-configuration-choice-costs-per-decision-measurements)
- [The transparent-L3 wire question (the acceptance harness)](#the-transparent-l3-wire-question-the-acceptance-harness)
- [The UDP queue question (a molehill-only diagnostic)](#the-udp-queue-question-a-molehill-only-diagnostic)
- [Comparability](#comparability)
- [Reproduce it yourself](#reproduce-it-yourself)

<!-- /TOC -->

## What is measured

A **workload under a path**, observed from outside the tool. Every arm — the
product in its configurations, a reference tool, or a control with no tool in
the path at all — is driven through the same workloads, on the same
three-namespace topology, by the same probes, in the same phase of one
campaign:

- one **interactive stream**: a fresh TCP connection per ping, the instrument
  the SLO is stated on;
- **bulk TCP**: one to N streams (iperf3), the throughput axis;
- **short-lived connections**: a churn of fresh connections, the cost of
  arriving;
- **UDP**: a paced datagram session, and a rate ladder up to the drop point;
- and, for the release sweep, a **scripted schedule** of network conditions
  that changes in place while the tool keeps running, so how a tool *adapts* to
  a degrading and recovering path is part of the measurement rather than a
  warm-up cost hidden before it.

Everything is observed from outside (`/proc`, `ss`, the interfaces' counters,
the namespaces' TCP MIB, iperf3's own receiver summary), which is what lets a
peer binary, a shipped configuration and a control arm be described by one set
of instruments — and why no internal counter of any tool ever appears in a
comparison.

Measurements are single-machine: visitor, server, client and backend all share
one host, with the path conditions applied to a veth leg of the topology.
Absolute throughput therefore describes *this* host; the shapes, the ordering
and the SLO behaviour are what travel. The topology exists so that an L4 arm
(terminated TCP), an L3 arm (whole packets over a TUN) and the control arm are
measured on **the same path**: they differ in the address the visitor dials and
in the mode written into their configuration.

**What each arm's transport is.** A transport is part of a throughput column, so
each arm's is stated rather than assumed: the peers run **as they ship** —
`rathole` states a plain TCP transport on both sides, `nps` runs its default
(plain), and `frp` writes no `transport` block, so it runs its own default, which
is **TLS on the `frpc`–`frps` connection since frp 0.50.0** ([frp client
configuration](https://gofrp.org/zh-cn/docs/reference/client-configures/)). A
reader comparing frp's throughput with rathole's is comparing an encrypted tunnel
with a plaintext one. molehill's own L4 arms are not exempt: they run the client
default `data_enable = true`, so every data channel pays a Noise handshake, which
is what the `l4` / `l4-plain` pair prices (see "What the model cannot answer").
No arm is reconfigured to make the columns tighter, because "each tool in its own
default configuration" is the question this bench asks and a per-arm transport
cut would be a different one (`HANDOFF-archive.md` §4.561).

An interactive stream's p99 at or under **50 ms**, with an error rate at or
under **0.5 %**, is the SLO: the break condition of the capacity ramp, the
dashed line in every chart, and what the gate checks on the clean stages.
Degraded stages are *expected* to sit far above it — that is the measurement,
not a failure.

## The standard: what this bench is for, and what it may claim

This page describes the repository's benchmark instrument. From v1.0.0 on, the
bench answers questions about how the product behaves on a network; other
answers are guesses. It is the product's only feedback channel, so it must
**cover** the networks the product is expected to meet and report them accurately.
The rules in this section govern the rest of the page.

Release records and comparison records are different instruments with
different claim limits:

| artifact | profile | what it may claim | what it may not |
|---|---|---|---|
| the **release record** (`benches/records/results-bench-vX.Y.Z.json`) | `sweep` (one round) | a per-cell fact: the SLO held or did not, a wedge or none, the capacity ramp, a **categorical** cell (a half-closed visitor was answered or was not), which side of a declared threshold a reading falls on | that one arm is faster than another, or by how much |
| a **comparison record** (`~/tmp/…`, never a release artifact) | `compare`, `dev`, `screen` (rounds + an A/A twin) | a difference that clears the metric's floor **and** the run's own measured noise, with its interval | anything about a network class the run did not walk |

A one-round release record can say *"on this cell the tool met the SLO and that
one did not"*. It cannot say *"this tool is 10 % faster"*: one round has no
noise estimate of its own, and a twin arm has been measured to differ from itself
by 1.5 % on a bulk cell. A rate comparison therefore happens in `compare`, and
the release record is the **coverage and stability** artifact.

**Every comparison here is controlled, and the control is stated.** Three forms,
marked in the schedule table below: a **control arm** with no tool in the path
(so an arm-to-arm difference is the tool, not the host); a **pair** that varies
one parameter at one condition (a queue depth), so "the shaper did it" and "the
tool did it" can be told apart; and a condition measured on **both legs** — the
visitor's connection and the hop the tool owns — so the difference between the
two rows isolates the tool's own transport. A reading from one leg is never
compared with a reading from the other.

**Coverage is declared, and the gate enforces it.** The release schedule walks
eighteen stages over every deployment class the product is meant to survive
(below). `expected_cells` derives that list from the same schedule the workload
runs, and `just bench gate` refuses a record that is missing a declared cell, so
a release artifact cannot silently lose coverage.

**A change to the bench is a revision.** Every module the engine runs — the
model, the analysis, the runner, the topology, the workloads, the instruments,
the adapters and the probes — is covered by the method fingerprint, so a change
to one invalidates every record measured before it. The command line, the
plotter, the path helpers, the model's own checks and the operator harnesses are
declared outside it, the default is *hashed* so a new method module cannot slip
out, and `just bench-selfcheck` fails a module that is neither. Therefore: a change lands with (1) the reason in
`CHANGELOG.md`, (2) a re-baseline — the next record measured under the new method
becomes the baseline and `just bench gate` is run without `--baseline`, (3) the
affected tables in this page and the landing page's benchmark section updated in
the same commit, and (4) `HANDOFF.md` told what moved and what it cost. Adding a
scenario "to see" is not a revision: measure it as a diagnostic first, and only a
scenario that separates arms or asks a categorical question earns a place in the
schedule. **Nothing under `bench/src/bench/` may change while a release run is in
flight.** The record names the revision it measured, and the release review
diffs that revision against the tag commit, so a plotter fix committed mid-run
makes the artifact unusable for a release. On 2026-11-22, two commits landed three
minutes into a four-hour run, and the run was restarted.

Each item below is enforced by a check:
the record names its revision, tree state, host and fingerprint before its first
sample; the endpoint invariant is re-checked on the recorded samples; a missing
number is a typed absence with its reason, never a zero; the analysis version is
part of a record, so an old file cannot be re-read as a new one; the tool-free
control arm runs every cell a tool arm runs **and the release profile includes
it**, so each published reading has a reference point; and the drift, wedge and
capacity axes are gated rather than reported.

## The bench model (the measurement standard)

`bench/src/bench/` is the standard and the only runner. The release sweep uses
its `sweep` profile: the eighteen-stage `timeline` over two legs, the `capacity`
ramp and the `half-close` cell, over the tool-free control, the product and the
reference tools. The schedule, the ramp and the categorical cell therefore
travel in one results file, under one schema, behind one gate.

```bash
sudo -n just bench                     # the smoke profile, about a minute
sudo -n just bench --profile dev --aa  # the default loop for an optimization
sudo -n just bench doctor              # what this host can and cannot measure
just bench list                        # every metric, condition and profile
just bench report ~/tmp/bench-*.json   # a stored run: tables, floors, verdicts
just bench plot ~/tmp/bench-*.json     # its charts and markdown tables
just bench gate RESULTS.json           # may this run be published?
just bench-selfcheck                   # the model's own checks (a fast gate)
```

> **The two syscall metrics are device-I/O readings, and only an L3 arm can
> produce them.** `/proc/<pid>/io` accounts file and pipe traffic, not socket
> payload: measured in this container, 200 MB through a socketpair moves
> `rchar` by 105 KB while the same bytes through a pipe move it by 209 MB. A
> forwarding arm's bytes never cross that boundary, so the reading would
> describe the runtime's plumbing instead of the path — the model records a
> **typed absence** for those arms and `just bench-selfcheck` fails if the rule
> and the metric list ever disagree. For an L3 arm the reading is exactly what
> it claims to be: the packets read from and written to the TUN device.

### The rules the model enforces

- **An arm states the width it measured, and the data plane's shape is not an
  arm parameter at all.** `pool_cap` is the pool's
  `tunnels` (the server profile's pool width) for a forwarding arm and a transparent claim's
  **lane budget** for an L3 one — one connection per lane, because a claim never
  multiplexes. The data plane's **carrier is not an arm axis either**: the
  product chooses it at runtime (mhd, falling back to TCP), so there is no key
  to write and no arm field to set. The contrast lives in the *path* —
  `--condition udp_blocked --condition-leg tunnel` drops UDP on the leg the
  carrier crosses, so the mhd attempt cannot be established and the run measures
  the fallback, with the fallback line and `carrier="tcp"` in the pool's own
  output as its evidence — while a clean run carries mhd. To isolate one carrier
  instead (an mhd-only run under loss, say), set `MOLEHILL_DATA_CARRIER=mhd` in
  the environment the bench is launched from: a run records the `MOLEHILL_*`
  switches it inherited as instrumentation, so the forcing is auditable. The shape itself is
  derived from the service type (a forwarding service multiplexes, a claim never
  does), so an arm spec that still names a `mode` is refused by
  `just bench-selfcheck`. Records below name the arms the catalog had when each
  run was made: where one says `l3-mux` (one stream of a pool), `l3-mux4` (four
  streams) or `l3-raw4` (four connections), today's catalog has `l3` (the
  product's default lane count) and `l3-budget10` (a carrier budget the
  claims share — the L3 topology carries five claims, so ten lanes start at two
  each and the allocator concentrates the spare ones on whichever claim is
  carrying flows), and there is no `l4-mux1` — one stream on a
  two-tunnel pool is `l4-mux2` in a single-flow scenario
  ([HANDOFF-archive.md](../HANDOFF-archive.md), "The mux×1 gap, measured before touching it").

- **A metric is defined once, in code.** Unit, direction, the denominator it is
  a ratio over, the workload kinds that can produce it and the smallest
  difference worth calling a claim all live in `model.METRICS`; the table below
  is generated from that registry and `just bench list` prints it. A metric
  described one way and computed another fails `just bench-selfcheck`.
- **A control arm is mandatory.** Every scenario also runs on the same
  topology, ports and backend with no tool in the path. Without it a slow probe
  and a slow tunnel are the same reading, which is why the model always reports
  a tool arm *against its own control* rather than on its own.
- **A sample that carried nothing is a failure, not a zero.** A bulk cell whose
  client reports zero bytes sent measured an idle path: the number says nothing
  about throughput, and averaged in as `0 Gbit/s` it reads as the worst sample
  of the run instead of as no sample at all. The model fails it with that
  reason — a staged cell loses only its bulk metric, a standalone one loses the
  cell — because "the tool carried nothing" and "the tool carried nothing well"
  must not print the same number.
- **A run states its whole method before its first sample.** The results file
  carries a fingerprint over the topology, the conditions and timelines, the
  scenarios and their *resolved* parameters, the instrument cadences and the
  model's own code. Two files may only be compared when it matches, and
  `just bench compare` names every key that differs instead of printing a
  difference between two methods.
- **The run measures its own resolution.** One arm is measured twice under two
  names (`--aa`; on by default in `dev`, `full` and `stage`), and the paired
  difference between those two halves is the smallest difference the run can
  believe. Every verdict raises the metric's own materiality floor to it, and
  the run prints the floors beside its tables — and, under the verdicts, a
  planning line for every cell the run *cannot* resolve: how many rounds
  would reach the metric's floor, or that the cell is too noisy for rounds to
  fix. A resolution of 16 % is reported with the number of rounds that would
  reach the metric's floor.
- **A claim is pre-registered, tested, and interval-checked.** Three legs,
  each reported in the verdict line instead of hidden:
  - *materiality* — the median difference clears the metric's floor and the
    run's own, as before;
  - *consistency* — the paired rounds go through an **exact sign test** at
    the level the run's length can honestly support: at three rounds that is
    `p = 0.25`, and the verdict prints `p` beside `alpha_eff`, so a
    short-run claim is *labelled* as the 25 %-error statement it is instead
    of passing silently as a 5 % one (six rounds reach p ≤ 0.05; the
    smallest p a run of n rounds can produce is `2/2^n`);
  - *the interval* — a **bootstrap CI** over the paired difference
    (reproducible: seeded from the run's fingerprint) says whether the
    effect lies *entirely beyond* the threshold (a claim's shape), *entirely
    inside* it (bounded evidence there is nothing worth calling), or
    *straddling* it (a direction, and nothing more).
- **Only a pre-registered endpoint can claim.** By default that is each
  scenario's headline metric; `--primary metric=…,scenario=…[,arm=…][,cell=…]`
  declares more (or narrower) ones *before the run*, and the declaration is
  part of the fingerprint — picking the winner after seeing the numbers
  changes the file's identity as well as its interpretation. Every other
  comparison is **exploratory**: reported with its numbers, never a claim. The
  primary family's p-values go through a Benjamini-Hochberg correction and a claim
  must also survive it.
- **A verdict has five states, and "no claim" is now three of them.**
  `claim`; `directional` (a direction the interval straddles or the design
  cannot confirm); `indistinguishable` — which now means one of two *stated*
  things: the interval sits **inside** the threshold (bounded evidence of no
  difference worth calling) or it **straddles** it (under-resolved, and the
  line says which); `single-round` refuses to read a direction into one
  measurement; `unavailable` names what was not measured. A verdict that
  flips when any single paired round is dropped is marked **FRAGILE** in the
  line — reported, never silently repaired. A cell that lost more than half
  its rounds is refused outright (`drowned`), by the verdicts and by the
  gate.
- **Two more method keys travel in the fingerprint.** `primary` (the
  pre-registered endpoints above) and `normalize` — `--normalize control`
  divides each tool arm's per-round reading by the control's reading of the
  *same round*, which cancels the host's round-to-round drift where the cell
  is host-bound, and would manufacture invariance where the tool is what
  limits the path, so it is a stated design choice, not a default. The
  iperf3 version is recorded beside the instrument cadences: a version can
  change the summary fields the model reads, and a number from the other
  side of that boundary is not comparable with one from this side.
- **Evidence stays with the number.** Each cell records the commands it ran,
  the counters it read, the endpoint the probe dialed, the peers the backend
  saw, the raw per-round sample arrays and the log its probe left behind. A
  staged cell also carries its **shape within the window** — the interactive
  stream's per-second median, p99 and failure count, the intervals between its
  own attempts (a probe slower than its cadence reports the probe's load as the
  path's), the window's own edges in unix time, and the churn rate the stage
  asked for beside the one it achieved. A ninety-second median cannot
  distinguish a flat stage from one that began fast and slowed; the per-second
  shape can.
  The results file is written as the run goes, so an interrupted campaign is
  still analysable.
- **Results live outside the tree** unless the run *is* the release sweep: a
  run writes `~/tmp/bench-<stamp>.json` and its artifacts beside it (the
  invoking user's home, even under `sudo`); `--out`/`--work` move them, and an
  existing `--out` is refused unless `--force`.

### The metrics

Generated from `model.METRICS`; `just bench list` prints the same registry, and
the definitions are what the report and the verdict render.
| metric | unit | direction | what it is | divided by |
|---|---|---|---|---|
| `throughput_gbps` | Gbit/s | higher is better | receiver-window payload bytes x 8 / measured window | the workload's measured window |
| `offered_gbps` | Gbit/s | context, not a verdict | visitor link egress bytes x 8 / measured window | the workload's measured window |
| `rtt_worst_1s_ms` | ms | lower is better | the worst one-second mean of the interactive stream's round trips: a burst that a percentile over the whole stage would average away | one second of the interactive stream |
| `step_recovery_ms` | ms | lower is better | how long after the path stepped back to its baseline condition the interactive stream's round trip returned to within twice that baseline's median and stayed there for a second | the step back to the baseline condition |
| `rtt_error_rate_pct` | % | lower is better | failed interactive pings / (successful + failed) | one interactive ping |
| `churn_per_s` | 1/s | higher is better | short-lived connections established per second | the stage's measured window |
| `drift_rss_mib_per_min` | MiB/min | lower is better | least-squares slope of the arm's summed RSS over the run: a leak is a slope over time, not a level | one minute of run time |
| `drift_fds_per_min` | count/min | lower is better | least-squares slope of the arm's open descriptors | one minute of run time |
| `drift_threads_per_min` | count/min | lower is better | least-squares slope of the arm's thread count | one minute of run time |
| `wedge_count` | count | lower is better | stretches longer than 10 s in which the interactive probe asked and heard nothing: a tool that stops answering under degradation, which an average cannot show | one silent stretch |
| `rtt_timeout_count` | count | lower is better | interactive requests the probe gave up on: each one spans its own timeout, so it is reported here rather than as a silence | one interactive request |
| `wedge_max_s` | s | lower is better | the longest such stretch in the run, reported with its location (which stage window, or which boundary) | one silent stretch |
| `capacity_streams` | count | higher is better | the highest bulk-stream level whose interactive stream still met the SLO, from the capacity ramp | one bulk stream |
| `capacity_headroom_pct` | % | higher is better | 1 - max sustainable streams / the ramp's ceiling | the ramp's ceiling |
| `startup_s` | s | lower is better | median time from process start to the service answering a fresh connection: what a visitor pays after a restart | one cold start |
| `startup_max_s` | s | lower is better | the worst cold start the run saw | one cold start |
| `slo_broken` | bool | context, not a verdict | 1 when the cell broke the SLO (p99 above 50 ms or error rate above 0.5 %), so a level's verdict travels with its numbers | one measured level or stage |
| `rate_per_s` | 1/s | higher is better | completed request/response pairs / measured window | the workload's measured window |
| `rtt_p50_ms` | ms | lower is better | nearest-rank median of the probe's per-request round trips | one request/response pair |
| `rtt_p99_ms` | ms | lower is better | nearest-rank 99th percentile of the probe's round trips | one request/response pair |
| `rtt_max_ms` | ms | lower is better | worst single round trip the probe observed | one request/response pair |
| `rtt_samples` | count | context, not a verdict | round trips the percentile is taken over | none (sample count) |
| `half_close_bytes` | byte | higher is better | bytes a visitor still receives after it shut its own send direction: a tool that forwards the half-close as a close returns zero, and the response is truncated with no error anywhere | one half-closed connection |
| `udp_recv_mbit` | Mbit/s | higher is better | datagrams the probe received x payload / the probe's own measured window (which for a blast includes the drain) | the probe's receive window |
| `udp_loss_pct` | % | lower is better | (datagrams sent - datagrams received) / datagrams sent | datagrams the probe sent |
| `udp_gap_p99_ms` | ms | lower is better | 99th percentile of the gaps between replies the probe received | one received datagram |
| `transport_open_p99_us` | us | lower is better | 99th percentile of a fresh stream's open: an mhd stream on a tool arm, a TCP connect on the control arm. A reuse cell reports it absent, not zero | one stream open |
| `transport_first_byte_p99_us` | us | lower is better | 99th percentile of the wait from the request being written to the first response byte: the carrier's own round trip with no proxy above it | one request |
| `transport_recovery_p99_us` | us | lower is better | 99th percentile of `max(0, complete_us - first_us)`: the wait **after** the first response byte, where a repaired or stalled stream shows. Not the whole round trip | one request |
| `transport_stream_error_rate_pct` | % | lower is better | failed attempts / (successful + failed), as the harness counts them | one request |
| `udp_rtt_p99_ms` | ms | lower is better | 99th percentile of the probe's datagram echo round trips | one echoed datagram |
| `setup_p50_ms` | ms | lower is better | median time to establish one connection, when the workload opens a fresh one per request. It measures the visitor-to-server handshake only: the server accepts before it pairs the visitor with a channel, so the tunnel's arrival cost is in `rtt_*`, not here | one connection |
| `cpu_s_per_gbit` | s/Gbit | lower is better | tool CPU-seconds (user+sys, both daemons) / Gbit the visitor offered | Gbit on the visitor's link egress |
| `cpu_cores` | cores | lower is better | tool CPU-seconds / measured window | the workload's measured window |
| `bytes_per_syscall` | B | higher is better | device I/O per call: the tool process's rchar+wchar / syscr+syscw. **L3 arms only** — see the note under the table | one read/write-family syscall |
| `syscalls_per_s` | 1/s | lower is better | device I/O calls per second: the tool process's syscr+syscw over the measured window. **L3 arms only** | the workload's measured window |
| `wire_per_visitor_byte` | ratio | lower is better | tunnel-link bytes (both directions) / visitor-link egress bytes | bytes the visitor offered |
| `mean_carried_packet_b` | B | context, not a verdict | tunnel-link bytes / tunnel-link packets, both directions | one packet on the tunnel link |
| `rss_peak_mib` | MiB | lower is better | peak RSS summed over the tool's daemons, sampled during the workload | one process set |
| `fds_peak` | count | lower is better | peak open file descriptors summed over the tool's daemons | one process set |
| `threads_peak` | count | lower is better | peak thread count summed over the tool's daemons | one process set |
| `service_sockets_peak` | count | lower is better | peak sockets on the exposed service port in the server's own namespace: the per-visitor state the architecture keeps | one visitor |
| `transport_loss_detect_us` | us | lower is better | the wait from a later packet proving a range missing to that range being re-sent, in a stream whose flight is three packets: what a delivery-time loss detector would shrink | one dropped range |
| `retrans_segments` | count | lower is better | TCP segments retransmitted by the visitor and server namespaces | one TCP segment |
| `dropped_packets` | count | lower is better | packets the topology's devices and qdiscs dropped over the window | one packet |
| `mhd_lane_dup_pct` | % | lower is better | the **busiest** carrier lane's share of the stream bytes it posted that were a range already sent once, read from the daemons' per-lane window lines. The worst lane rather than the mean: the carrier does it to one or two lanes while the rest look healthy. Produced only by a run that sets `MOLEHILL_MHD_STATS=1` with `RUST_LOG=molehill=debug`; any other run reports it **absent with a reason**, never as zero | one lane's posted stream bytes |


Two conventions the table cannot state, because they belong to the workload:

- **A rate's window is the instrument's own, and it is named.** A bulk rate is
  the receiver's post-warm-up window (iperf3's); a round-trip rate is the
  probe's measured window, not the interpreter's start (the start cost is
  recorded in `meta.probe_startup_s`); a datagram rate is the probe's receive
  window, which for a blast includes the drain. Counter-derived ratios
  (`cpu_s_per_gbit`, `wire_per_visitor_byte`, `syscalls_per_s`) use the
  counters' window, which brackets exactly the workload's process — so a
  ratio's numerator and denominator cover the same seconds.
- **A ratio is not reported when the cell carried under 1 Mbit/s.** A stalled
  cell's denominator is the stall, so `cpu_s_per_gbit` and
  `wire_per_visitor_byte` are absent there — the table shows a dash, and
  `offered_gbps` still reports what the visitor actually offered, which is how a
  reader sees that the cell stalled rather than that the tool was cheap. Without
  the floor one run reported 3 762 s/Gbit and 436 wire bytes per visitor byte
  from cells that had carried under half a megabit.
- **`wire_per_visitor_byte` has a floor of 1 for one-way traffic and 2 for a
  strict request/response workload**, because it counts both directions of the
  tunnel link and a round trip is carried there twice. Read it against the
  control's own reading, never against 1.

### The scenarios

| scenario | workload | the claim it supports | headline |
|---|---|---|---|
| `bulk-1` | `bulk` | what one bulk TCP stream carries, and what it costs per byte | `throughput_gbps` |
| `bulk-n` | `bulk` | whether N streams aggregate, or share one ceiling | `throughput_gbps` |
| `bulk-pair` | `bulk-pair` | whether two services (or two L3 claims) each carry a full stream, which separates a per-flow ceiling from a per-host one | `throughput_gbps` |
| `two-wave` | `two-wave` | whether a carrier decision the pool learned during a warm stream reaches the streams that open after it — a settle between the waves is what lets the pool dial and trim before the measured one | `throughput_gbps` |
| `half-close` | `half-close` | whether a tool keeps the server-to-visitor direction alive after the visitor has shut its own — a truncated response that no latency or throughput cell can show | `half_close_bytes` |
| `rr-1` | `rr` | the round-trip rate and latency of one strict request/response flow | `rtt_p99_ms` |
| `rr-16` | `rr` | the same, 16 flows at once: aggregate rate and tail latency | `rate_per_s` |
| `churn-16` | `rr` | a fresh connection per request: what a visitor pays to arrive, as the first request's round trip on each new connection | `rtt_p99_ms` |
| `udp-pace` | `udp` | a paced UDP session: what fraction arrives, and how it is spaced | `udp_loss_pct` |

| `udp-ladder` | `udp-ladder` | where a UDP path starts shedding, per offered rate | `udp_loss_pct` |
| `timeline` | `staged` | how the tool behaves as the path degrades and recovers: one interactive stream, N bulk streams, a churn stream and a UDP session, over a scripted schedule of conditions, in place | `rtt_p99_ms` |
| `step` | `staged` | how the tool behaves when the path changes inside one transfer: a fivefold rate step down and back | `step_recovery_ms` |
| `soak` | `staged` | over a long run on a rotating path: does anything leak, drift or degrade | `rtt_p99_ms` |
| `cost` | `staged` | at one fixed operating point, how many CPU-seconds one carried Gbit/s costs | `cpu_s_per_gbit` |
| `capacity` | `capacity` | how much bulk load the tool carries while a fresh interactive connection still meets the SLO | `capacity_streams` |
| `reconnect` | `reconnect` | what a visitor pays after a restart: time from process start to answering | `startup_s` |
| `udp-blast` | `udp` | the datagram ceiling when the probe offers as fast as it can | `udp_recv_mbit` |
| `transport` | `transport` | what the carrier itself costs with nothing above it: one request/response over a raw TCP socket (the control arm) against one over an mhd stream, on the same shaped path | `transport_first_byte_p99_us` |
| `transport-loss` | `transport_loss` | how late the carrier re-sends a range a later packet has already proved missing: three packets in flight, the middle one dropped by a box the harness runs on the shaped leg. **Diagnostic** — there is no control arm, because a path with no carrier has no loss detector — so a change is judged by comparing two runs of this cell | `transport_loss_detect_us` |

A cell's **floor is a property of the run, not of the cell.** Four runs of
`bulk-n` on the same host, same binary pair, same arm count, gave A/A twin
spreads of 5.4 %, 3.9 %, 14.9 % and 52 % — and the 52 % run is the one whose
numbers look like a product difference (its baseline read 3.1-3.2 Gbit/s against
its usual 11.5). Nothing about the cell changed between them: the same
twenty-four samples sit either side of the swing. So a bulk comparison quotes the
twin's own floor from *its own run*, which the tables do, and a run whose floor
exceeds the threshold is reported as unable to answer rather than as a small
difference — the model prints exactly that ("the run resolves 27 % against a 10 %
floor — about 28 rounds would reach it"). A hypothesis that lengthening the
transfer would lower the floor was measured and **refuted**: at four seconds of
measurement the twin spans 5.4 % and at eighteen seconds 14.9 %, so the window is
not what moves it, and the cell kept its window.

### The profiles

A profile is a time budget with a method attached: which scenarios run, how
many rounds each arm is measured for, and the sizes the scenarios take.
`dev` is the loop an optimization should use and `sweep` is what a release
publishes; `--scale` shortens or lengthens every staged timeline's holds
without changing the schedule's *shape*, and because the scale lands in the
fingerprint, a shortened run can never be mistaken for a published one.

| profile | rounds | budget (whole run) | what it is for |
|---|---|---|---|
| `smoke` | 2 (+1 warm-up) | ~45 s | the fast loop: every headline metric, seconds not minutes |
| `dev` | 4 (+1 warm-up) | ~150 s | the default for an optimization: every scenario, minutes |
| `full` | 6 (+1 warm-up) | ~420 s | every scenario the model has, for as long as it takes: a diagnostic, not the release artifact |
| `stage` | 2 (+1 warm-up) | ~150 s | one condition, the whole workload: a shape question, minutes |
| `step` | 1 (+0 warm-up) | ~90 s | the robustness axis: the path changes between stages while one interactive stream runs across both boundaries |
| `soak` | 1 (+0 warm-up) | ~1200 s | the drift axis: a rotating path held for a long time |
| `wedge` | 1 (+0 warm-up) | ~2400 s | the soak's interactive silence, **provoked**: the product twice on one host, which is the load at which it appears. A diagnostic, not a gate |
| `screen` | 3 (+1 warm-up) | ~240 s | a development A/B: one condition, the two builds interleaved |
| `sweep` | 1 (+0 warm-up) | ~18 500 s | the release sweep: the tool-free control, the product and the peers over the eighteen-stage two-leg schedule, the load ramp and the `half-close` cell |
| `compare` | 3 (+1 warm-up), A/A twin | ~400 s | arms side by side on the single cells (`bulk-1`, `rr-16`, `half-close`): a comparison, never a release artifact |
| `nobulk` | 2 (+1 warm-up) | ~300 s | the same staged timeline with the bulk spine removed: a diagnostic, not a gate |
| `carrier` | 3 (+0 warm-up) | ~240 s | one condition held long, bulk spine off: is the L3 wedge the carrier alone? |

## How to read the charts
Seven figures answer one question apiece. The run draws a figure only when it
carried the data, and each footer states its method:

- **the timeline master** — per arm, the interactive stream's per-stage p50
  (solid step line) and p99 (dashed) on a log axis, the SLO as a dashed line,
  the stage bands shaded (clean versus degraded), wedges marked, and the bulk
  throughput per stage beneath it. It answers "what happens as the path
  changes";
- **the small multiples** — one panel per stage, one lollipop per arm (dot =
  p50, bar = p99, tick = worst single round trip): the comparison the scatter
  hides;
- **the capacity curve** — throughput and p99 against offered load, with the
  SLO line and each arm's max sustainable level marked: sustainable load is
  where a curve crosses the line;
- **the UDP ladder** — received rate and loss against offered rate, with the
  lossless reference;
- **the drift panels** — RSS, open descriptors and threads over the run, with
  the fitted slope per minute printed: a leak is a slope, not a level;
- **the cost bars** — CPU-seconds per carried Gbit per arm, the number the
  CPU-cost metric is for;
- **the exposure cells** — one bar per arm for each single-cell comparison the
  run carried (`bulk-1`, `rr-16`, `half-close`), each on **its own scale**
  because their units are unrelated. A **zero bar is a reading** — a tool that
  returns nothing after a visitor's half-close drew that — and an `x` is a
  missing one.

A cell that carried no reading is drawn as `x` and printed as `- (reason)`,
never as `0`: "the path carried nothing" and "nobody could measure what it
carried" are different findings.

**Every figure and every printed table keeps the two legs apart.** A stage that
imposed its condition on the visitor's connection and one that imposed it on the
hop the tool owns are different experiments, so the master draws the boundary and
labels each run of stages, and the tables are emitted per leg rather than with a
visitor column beside a tunnel one. A comparison across that line is not a
comparison the schedule supports.

### How to read a cell

- **A stage's bulk cell is the load over its whole window, and the side that
  measured it is named.** The reading is the sender's bytes over the stage's
  measured window, span-weighted — not its best second, because netem releases a
  shaped burst into whichever interval it likes, so the peak is a property of the
  shaper's schedule. The **measurement** decides which side supplies the reading:
  when the sender's accounting is defeated — the client's `end` event
  says so, or at least half the stage's intervals read zero bytes, which is what
  a socket buffer absorbing a stage looks like — the reading is the
  **receiver's own window**, which the plot and README mark (`*`); when there is
  no receiver summary either, the cell carries **no** reading and says why,
  rather than reporting the defeated side. Which side a cell used travels with
  it (`bulk_gbps_source`), and the fallback remains for the cells that still
  need it (`jitter`).
- **A shaped stage's interactive cell is context, not a verdict.** The netem
  queue the harness installed dominates it, and a single run does not repeat it:
  three runs of one unchanged method on this host moved the shaped p99 cells by
  5-24 % (and the two-leg scope's by up to 48 %) against the 25 % limit the gate
  applies to a per-stage p99. So the gate *reports* a shaped stage's number and
  fails only a blow-up (3× or more), and the README marks those columns as
  context instead of picking a winner in them. **The queue's depth is stated
  per class and its drops are recorded**, so the evidence shows when the shaper
  dominates a cell: a stage whose qdisc dropped what it was offered, or sat at
  its limit, is measuring the shaper, and its interactive number says nothing
  about the tool.
- **A stage that carried no reading says so, with the reason.** `— (reason)` in
  the plot's table, and `bulk_gbps_source` in the results file, distinguish "the
  path carried nothing" from "nobody could measure what it carried". A bare
  `0` cannot: it is the number a defeated sender reports for a path that was
  full.
- **A stage that asked for bulk and carried nothing is a failure, not a fast
  stage.** Its latency is a measurement of an idle path, so a cell with
  `streams > 0` and exactly zero carried bytes is `ok=False` with that reason, and
  the gate refuses it as an unmeasured round instead of accepting its low latency
  as a pass. Measured: five of six last-stage cells in one campaign carried nothing
  while reporting a pass, because a tool that stops forwarding scores its best
  number on its emptiest stage. The test is exactly zero and never a threshold — a
  **rate-shaped** stage legitimately reads small (`rate20` carrying 19 Mbit/s
  against its 20 Mbit/s shaper), so the smallest honest value in a staged run is a
  shaper's own rate, orders of magnitude above zero.
- **The per-stage numbers carry their sample count.** A stage's `rtt_p99` is a
  nearest-rank percentile of that stage's interactive samples, so with fewer
  than a hundred samples the "p99" *is* the worst observation — a stage that
  wedged for most of its window (the shaped stages of a saturated run often
  carry tens of samples) reports its worst single measurement, not a tail
  estimate. The charts mark it with the worst-second tick; the results file
  carries `rtt_n` per stage so a reader can tell which kind of number a cell is.

## The conditions and the stage schedule

### The load generator's own limits

The visitor is a client under load, so its limits can affect a reading. The
churn cells open a **fresh connection per request**, about 2 900 a second, so the
visitor namespace accumulates roughly 174 000 sockets in `TIME_WAIT` against a
28 231-port default range. When it runs dry the probe's connect is refused, it
backs off 50 ms, and those waits land inside the measured window — a round that
posts 2 900 arrivals a second becomes one that posts 183, and the raw sample says
so: `connect_errors=3773` of 6 400 attempts. It happened to the A/A twin as
readily as to the arm under test, which is exactly what made it look like an
intermittent collapse of the tool.

The topology therefore sets two switches **in the visitor namespace only**:
`net.ipv4.tcp_tw_reuse=1` (a `TIME_WAIT` 4-tuple may be reused for a new
*outbound* connection; the kernel default of 2 is loopback-only and the visitor
dials over the veth) and `net.ipv4.ip_local_port_range=1024 65535`. Both are the
load generator's hygiene and neither changes what is measured. As a second line,
a round in which more than one connect in twenty was refused is reported as a
failed cell naming port exhaustion rather than as a throughput number, so a
starved round can never be read as a slow tool — the failure and the count live in
the raw per-sample artifacts.

### The timeline

The **staged scenarios** (`timeline`, `soak`, `cost`) walk a *timeline*: an
ordered list of stages, each a condition held for a number of seconds. Which
timeline a run used is recorded in its results file, together with the scale
applied to its holds.

- **`sweep`** is the release schedule: eighteen stages, each a deployment class
  imposed **on the leg where that class actually happens** — the visitor's own
  connection, or the hop the tool owns (its carrier). It brackets the walk with
  the same condition at both ends to measure recovery;
- **`soak`** rotates a shorter one for a longer time: `clean` → `loss1` →
  `rtt100` → `loss5` → `clean`;
- **`single`** is one stage — the fixed operating point a `cost` or a `screen`
  run measures.

`--scale` multiplies every hold without changing the order or the set, so the
same shape answers a question in two minutes or in forty; the scale travels in
the fingerprint, because a run that used it measured a different method.

**The staged p99 is one series, not a sum.** A stage runs three probes at once —
an interactive one (a fresh TCP connection carrying one 64-byte echo every
50 ms), a churn one (sixteen fresh connections a second) and a datagram one — and
each feeds a different metric: `rtt_p99_ms` comes from the interactive series
alone, `churn_per_s` from the churn series, `udp_rtt_p99_ms` and `udp_loss_pct`
from the datagram one. They are three measurements of one network at one instant
and are never pooled into one percentile; a stage's results record carries both
how many samples each series produced and which series ran.

The probe set is a method parameter. `--series interactive` starts that probe
alone, `--series interactive,churn` starts two. A subset is a **diagnostic** —
"does a second probe on this host move the first one's tail?" — and never a
release configuration, because a run without the interactive series has no staged
`rtt_p99_ms` at all and the gate refuses a clean stage it cannot judge.

A **single-condition** run (`--condition NAME`, on every other scenario) is the
same vocabulary without the schedule: one cell, one condition, one number.

| # | stage | leg | what it emulates | applied to the path | hold |
|---|---|---|---|---|---|
| 1 | `clean` | visitor | a healthy network — **the control for every row below** | nothing | 150 s |
| 2 | `rtt100` | visitor | a long-haul or satellite link | 100 ms delay, 10 000-packet queue | 120 s |
| 3 | `loss1` | visitor | a lossy wifi or mobile link | 10 ms delay, 1 % loss, 1 000-packet queue (this class means to tail-drop) | 120 s |
| 4 | `loss1_deep` | visitor | † the same loss with a queue deep enough not to tail-drop: the pair's one varying parameter is the queue | 10 ms delay, 1 % loss, 100 000-packet queue | 120 s |
| 5 | `loss5` | visitor | a badly congested path | 100 ms delay, 5 % loss, 10 000-packet queue | 120 s |
| 6 | `rate20` | visitor | a 20 Mbit/s uplink | 20 Mbit/s, 40 ms delay, 2000-packet queue | 120 s |
| 7 | `rate100` | visitor | a 100 Mbit/s uplink | 100 Mbit/s, 20 ms delay, 2000-packet queue | 120 s |
| 8 | `rate100_shallow` | visitor | † the same rate with an ~11 ms queue — bufferbloat, and the second pair's only varying parameter | 100 Mbit/s, 20 ms delay, 100-packet queue | 120 s |
| 9 | `loss1_rate100` | visitor | a mobile or hotspot path: loss and a rate cap at once | 100 Mbit/s, 20 ms delay, 1 % loss | 120 s |
| 10 | `jitter` | visitor | delay that moves under the flow | 20 ms delay ± 10 ms, 10 000-packet queue | 120 s |
| 11 | `rtt100@tunnel` | tunnel | ‡ the same distance, now under the tool's own carrier | 100 ms delay, 10 000-packet queue | 120 s |
| 12 | `loss1@tunnel` | tunnel | ‡ the same light loss under the carrier: repair inside a round trip, or a retransmission timer | 10 ms delay, 1 % loss, 1 000-packet queue | 120 s |
| 13 | `loss5@tunnel` | tunnel | ‡ the same heavy loss under the carrier | 100 ms delay, 5 % loss, 10 000-packet queue | 120 s |
| 14 | `rate100_shallow@tunnel` | tunnel | ‡ the same bufferbloat inside the carrier's own queue | 100 Mbit/s, 20 ms delay, 100-packet queue | 120 s |
| 15 | `mtu1280@tunnel` | tunnel | a tunnel or IPv6-minimum path: do the carrier's own packets fit? | interface MTU 1280 on the tunnel leg | 120 s |
| 16 | `udp_throttled@tunnel` | tunnel | a network that **polices** UDP: the carrier still establishes, but carries only what the policer admits (10 000 packets/s ≈ 117 Mbit/s of 1472-byte datagrams) while a carrier that does not ride UDP is untouched | `iptables -m limit` accept-then-drop for UDP | 120 s |
| 17 | `udp_blocked@tunnel` | tunnel | a network that refuses UDP: the data plane's first carrier cannot be established, so the stage measures the **TCP fallback** | `iptables -j DROP` for UDP | 120 s |
| 18 | `clean` | visitor | recovery — is the tool still the tool it was? | nothing | 150 s |

**Every row is one of three controlled comparisons; state which one applies.**
† marks a pair that varies **one** parameter at one rate — a queue depth — so it
can answer "is this the shaper, or the tool". ‡ marks a condition measured on
**both legs**: `loss1` and `loss1@tunnel` differ in exactly one thing, the leg the
condition sits on, so the difference between the two rows is what the tool's own
hop costs under that loss. Every row is measured on every arm at once, including
the tool-free **control** arm, so arm-to-arm differences are controlled
comparisons. A cell from one leg is never compared with a cell from the other;
the names carry the leg so they cannot be.

Three declared conditions are **not** in the schedule, because each is a variant
of a class the schedule already walks and earns its place only in a focused
question: `rate1000` (a gigabit metro link, short enough that a window ceiling
cannot hide behind a long round trip), `loss1_buf` (1 % loss with a large finite
buffer, ≈ 27 ms of standing queue — the boundary between tail drop and
bufferbloat), and `loss1_mtu1280` (the two impairments that hurt most when they
arrive together). `just bench run --condition <name>` prices one of them directly.

The schedule, the durations, the sample rates and the SLO are recorded in every
results file (`meta`), so a chart can always be traced back to the method that
produced it. So is the shaping applied to each class — including each class's
queue depth, which bounds how much traffic the shaper may hold and therefore
what a burst through it can do.

**A shaped class's queue is stated, and it is not netem's default.** That
default is 1 000 packets, and it is not neutral: a qdisc holds
`offered rate x delay` packets in flight, so at `rtt100`'s 100 ms a stream of
37 600 packets/s needs a 3 760-packet queue, and a 1 000-packet one **drops
73 % of it**. That is what happened to the transparent-L3 row — the leg shed
28 180 packets/s against 9 400 sent while every device counter in the evidence
read zero, because `/proc/net/dev` cannot see a qdisc's drops — and the loss was
read as a property of the tool for a whole cycle. The classes that shape a delay
now carry 10 000 packets (100 000 packets/s at 100 ms), the same value
`loss1_buf` established for "tail drops out of the way without a standing
queue"; a class that *means* to tail-drop states its own smaller limit, and
`loss1` does. Each stage's evidence records qdisc drops and standing backlog
beside the devices' counters, so the reading can be checked.

### The MTU classes

Two further classes carry the **fragmentation** axis and are deliberately not in
any default timeline:

| Class | What it emulates | Applied to the path |
|---|---|---|
| `mtu1280` | a tunnel or an IPv6-minimum path | interface MTU 1280 |
| `loss1_mtu1280` | a lossy link that also fragments | 10 ms delay, 1 % loss, interface MTU 1280 |

MTU is an *interface* property, not a qdisc: a stage that uses one of these
classes changes the path for **every packet on `lo`** during that stage — the
peers', the harness's and the tool's control plane included — which is why they
stay out of the default timelines and are run as focused cells
(`--condition loss1_mtu1280`, or `--profile screen` on it to A/B two builds). `meta.mtu_restore_to` records the interface's MTU at the start of
the run and the harness restores it on teardown, failing loudly if it cannot —
a leftover 1280 would poison every later run on the host. The reason the axis
exists at all: `lo` is MTU 65536, so without it every datagram fits in one
fragment and the cost of a lost fragment is unmeasurable. Read the two classes
together with the `carrier` rows below.

### A policer that bites at conversational volume

`udp_throttled` polices UDP to 10 000 packets/s, which is above what a
conversational load emits — the staged timeline's own series are 64-byte pings,
about 7 KiB/s — so a policed stage never makes the datagram carrier *lose*.
`udp_starved` polices it to 1 250 packets/s, and the `chatty` profile pairs it
with a churn series that has volume: 200 connections a second of 8 KiB each
(`churn_size`, a timeline parameter whose default is the ping's 64 B), no bulk
spine, bracketed by clean stages. That load offers about 1 600 datagrams a
second per direction, so the policer takes a fifth of them: the shape the
pool's own carrier rule is written for — it suspects a tunnel on the bytes
handed to it and on the share it re-sends, and judges a probe on what new
streams carry — and the shape no other profile produces. `chatty-lossy` is the
same load on a 5 %-loss tunnel leg: the suspicion fires there too, so it is
where a rule that moved on the policed path is caught moving when it should not.

```sh
sudo -n just bench run --profile chatty --arms control,molehill
MOLEHILL_TUNNEL_CARRIER_RULE=1 sudo -n just bench run --profile chatty --arms control,molehill
sudo -n just bench run --profile chatty-lossy --arms control,molehill
```

Each cell's evidence carries `carrier`, so a run says which carrier the endpoint
was on at both edges of the stage and which fallback, probe and move events the
client logged inside it. Its `stream_ms` is the one signal that is comparable
across the two carriers — how many streams each carrier finished per second, and
how long it held them (see below).

### An instrument that measures the carrier, and one that does not

"Is the carrier good enough" cannot be read from mhd's own counters: its re-sent
share and delivery ratio describe the datagram carrier only, a TCP tunnel keeps
its retransmits in the kernel, and the pool's least-loaded placement equalises
carried bytes by construction. The pool's own line has the one measurement both
carriers can produce — how many streams finished, and how long they were held —
and it is now part of every cell's `carrier` evidence as `stream_ms`.

Forcing one carrier per run on `chatty-shaped` says which half of it works:

| forced carrier | stage | streams/s | mean hold | worst hold |
|---|---|---|---|---|
| `mhd` | clean | 234.7 | 0.872 ms | 24.5 ms |
| `mhd` | `udp_shaped` | **176.0** | 0.819 ms | 24.7 ms |
| `mhd` | clean again | 216.4 | 0.810 ms | 2.0 ms |
| `tcp` | clean | 234.8 | 0.712 ms | 1.6 ms |
| `tcp` | `udp_shaped` | 235.0 | 0.737 ms | 9.4 ms |
| `tcp` | clean again | 235.0 | 0.722 ms | 1.7 ms |

**The rate separates the carriers; the hold time does not.** Under the policer
mhd finishes 25 % fewer streams a second while its mean hold time does not rise
at all — a dropped datagram is re-sent, so one connection does not get slower,
fewer of them finish — and TCP, which the policer does not touch, does not move
on either. The harsher `udp_starved` policer moves the hold time as well
(0.914 → 2.039 ms, worst case 5.35 s, measured on the diagnostic run), so the two
answer different questions and both are kept.

```sh
MOLEHILL_DATA_CARRIER=mhd MOLEHILL_POOL_STATS=1 sudo -n just bench run --profile chatty-shaped --arms molehill
MOLEHILL_DATA_CARRIER=tcp MOLEHILL_POOL_STATS=1 sudo -n just bench run --profile chatty-shaped --arms molehill
```

The pool's once-a-second line is behind `MOLEHILL_POOL_STATS`, which is why the
two runs above set it.

### The policer light enough to leave the tunnels alive

`udp_shaped` polices UDP to 1 400 packets/s (1 428 on the wire), and
`chatty-shaped` runs the same conversational load against it at 215 connections
a second. That is the band between `udp_starved` — where the datagram carrier's
sessions die — and the 1 666/s rate it never notices, and it is the band where
the two carrier decisions can be told apart, because the stage loses about a
fifth of its datagrams without the carrier failing outright. Three arms, on the
product's own pool width:

| arm | `churn_per_s`, policed stage | tunnels lost | mhd handshakes | carrier |
|---|---|---|---|---|
| both rules off | 163.65, 187.67 | 4, 4 | 5, 8 | stayed on `mhd` |
| the death rule (default) | **215.00, 214.98** | 1, 1 | 0, 0 | moved to `tcp` |
| the quality rule, death rule off | 196.97 | 5 | 5 | moved to `tcp` |


215 is what the profile offers, so the death rule recovers the whole stage — its
two runs sit 0.02 apart while the arm without it sits 24 apart, at 76-87 % of the
ceiling — and without it the pool spends the stage re-dialing the carrier that is
losing the datagrams. The quality rule does act here — one probe, one move, one
switch — and recovers a third of the gap, because its verdict needs a re-sent
share over a window and a probe to compare, while the deaths are already
evidence. That is why it stays off by default: measured against the mechanism
beside it, it is the slower half of the same decision.

The runs are separate rather than arms of one run (the switches are environment
variables, not arm settings), which is why the within-arm spread is quoted
beside each arm.

```sh
sudo -n just bench run --profile chatty-shaped --arms molehill
MOLEHILL_TUNNEL_DEATH_RULE=0 MOLEHILL_TUNNEL_CARRIER_RULE=1 sudo -n just bench run --profile chatty-shaped --arms molehill
MOLEHILL_TUNNEL_DEATH_RULE=0 sudo -n just bench run --profile chatty-shaped --arms molehill
```

### A pool narrow enough for a death to cost

`l4-mux2` pins the pool at two tunnels, and that is the width where the carrier
policy's failure modes separate. The same `chatty` timeline, two runs an arm:

| arm | `churn_per_s`, policed stage | tunnels lost in it | mhd handshakes |
|---|---|---|---|
| the death rule on (default) | 199.92, 199.92 | 1, 2 | 0, 1 |
| `MOLEHILL_TUNNEL_DEATH_RULE=0` | 138.68, 157.78 | 7, 10 | 12, 12 |

**Read these rows as the definition they were measured under.**
`churn_per_s` was corrected on 2026-12-13: a setup attempt that never
established a connection used to be counted as one that did, which raised
the rate on exactly the arms whose connections were failing. Every
`churn_per_s` number in this section predates the correction, so a re-run
does not compare with them — and the correction only widens what they
say, because the arm that loses tunnels loses the failures it was being
credited for.

The two arms do not overlap at all, and the one with the rule on is at the load
generator's own ceiling: 200 connections a second is what the profile offers, and
the arm without the rule never reaches it — 21 % lower at its best run and 31 %
at its worst. Without the rule the pool re-dials the carrier that is killing it
for the whole stage, because a **fallback needs a dial to fail** and every repair
here succeeds; the arm with it moves the endpoint on the tunnels it has already
lost. The comparison is across runs rather than inside one (the switch is an
environment variable, not an arm), which is why the within-arm spread is quoted:
0.00 for the arm with the rule, 19.10 for the arm without. On the four-tunnel
pool (`--arms molehill`, the product default) the same rule is invisible —
199.92 against 199.92 — because the surviving tunnels absorb the loss.

```sh
sudo -n just bench run --profile chatty --arms l4-mux2
MOLEHILL_TUNNEL_DEATH_RULE=0 sudo -n just bench run --profile chatty --arms l4-mux2
```

### A stage owns its condition

Each stage of a timeline **imposes its own condition and puts the leg back to clean
when the stage ends, whether it succeeded or failed.** Without the restore, a
stage that dies mid-way (a tool that stops answering, a sink that never starts)
leaves its condition installed, and every later stage and *arm* runs on a path
nobody had asked for. Measured, and it cost a whole five-arm sweep — one arm lost
`loss5`, four of its stages followed, the next arm lost two of its own plus all eight
capacity levels, and the two arms after it carried nothing at all, so the gate reported
69 failures in which the *reference tools* were the ones with zero streams.

So if a cell is missing or unreadable, read it against the stage before it before
concluding anything about the tool: a run in which the peers also fail is a statement
about the run. This is [AGENTS](../AGENTS.md) §10's rule about one failure not
poisoning the next sample, applied to a condition instead of a process.

### The shaping scope

**A condition is applied to one leg of the topology, and the leg is a property of
the stage.** The released schedule sets it per stage: a name without a suffix
shapes the link between the visitor and the server (the visitor's own connection,
which is what a user's client experiences), and a `@tunnel` name shapes the link
the tool's carrier crosses. Everything outside the staged schedule — the
campaign's own condition, `soak`, `cost`, the capacity ramp — uses the run-wide
`--condition-leg` (default `visitor`). Both ends of the chosen leg are shaped,
because netem is egress-only — shaping one end would shape one direction. An
injected delay is therefore paid once, on the side the stage names, where a real
deployment's WAN is; the backend leg (the client process to the backend it
forwards to) stays unshaped, because the backend is next to the tool. The leg a
cell used travels in the cell's **name**, which is why the two are never pooled in
a table or a figure.

Only the data plane is shaped. The tool's control channel stays on the unshaped
path: shaping it kills the heartbeat and turns a capacity measurement into a
wedge study.

**A rate class is read from the receiver.** An unbounded sender defeats its own
accounting against a rate shaper — its writes complete into a socket buffer far
larger than the shaped path can drain, so the sender's own intervals read zero
bytes while the path keeps carrying them. The model does not bound the client's
socket window; it quotes the **receiver's** window for every rate (the table's
first convention), and the interface counters carry what the path actually
moved beside it. That is why a `rate20` cell is a reading rather than a
property of the client's buffer.

### Stage transitions

A stage does not start until the previous one has gone quiet. The boundary
kills the stage's bulk client, and a killed TCP socket keeps delivering what its
kernel still holds — and keeps retransmitting its FIN through whatever qdisc is
installed. Reshaping at that instant would put the old stage's drain into the
same queue as the new stage's handshake, and because a tool's data-plane ports
share one netem class, a SYN dropped behind that drain costs the next stage its
first seconds. So the model waits, at the *old* condition, until the path is
quiet by two measurements — no more than a frame's worth queued
(`topology.DRAIN_TOLERANCE_B`, 64 KiB) **and** no socket in a state that can
still send (`ESTAB`, `FIN-WAIT-1`, `CLOSE-WAIT`, `SYN-SENT`, `SYN-RECV`) — both
holding for two consecutive polls (`topology.DRAIN_QUIET_POLLS`), and only then
imposes the next stage's condition.

Both halves are tolerances. The queue never reaches zero — the interactive,
churn and UDP probes share the tool's class and leave ~1.2 KB in it permanently
— so an exact-empty-queue rule could only ever end by burning its budget, which
would make the transition timer-driven, its start state depending on the clock
rather than on the path. And "no socket" cannot mean "no non-LISTEN socket"
either: `FIN-WAIT-2`/`CLOSING` linger for *minutes* carrying nothing, while the
states above are exactly the ones that retransmit the tens of MB a killed bulk
client's kernel still holds. The queue half is a *reading*, not an assumption:
`tc` renders the backlog with a unit suffix (`b`, `Kb`, `Mb`, `Gb`), so the
drain parses the suffix into bytes before it decides anything.

The wait's budget (60 s) is a **safety net, not the mechanism**: the wait ends
on the predicate, and a budget that fires is recorded rather than absorbed. What
the wait cost and what it left behind travel with the stage it precedes
(`drain_s`, `drain_expired`, `drain_final_backlog`, `drain_busy_sockets`), so a
stage that began in a busy state says so.

Each stage then dials its own bulk spine, with the stage's hold as its window
and its warm-up scaled to it (`-O` of a quarter of the hold, at most two
seconds). A stage whose `iperf3` client fails is a typed failure for that cell
and the run continues: one bad stage cannot poison the next, and the cell
carries the instrument's own reason.

**A failure of the instrument is retried once, and only that kind.** `iperf3`'s
client exits with `control socket has closed unexpectedly` when its own control
connection drops, and its sink then reports the streams established with zero
bytes for the whole stage — indistinguishable, in the summary, from a carrier
that forwards a connection and drops its payload. Measured on the release sweep,
the sender's window grew to 13.5 MB with the flight at zero through the stages
that lost their cells, so the carrier was idle rather than broken.

A **stage** that failed that way is measured a second time in place, after the leg
is drained again; a **scenario** whose every cell failed that way is measured a
second time after a restart, which is what covers the single-cell scenarios where
a scenario is one cell. Either way the sample carries `retried_after` with the
first attempt's reason, so the gate still sees that the cell was lost once, and a
second failure stands as a failure.

**Which failures count as the instrument's** is a list, and it grew by two after
the v1.0.0 record: `iperf3` exiting with `unable to receive results` — its own
result channel gone, whatever the data path did — and the harness clock reaching
its bound with the client still transferring. Both were `l3` cells that declared
a bulk spine and carried no sample, and neither was retried by the older list,
which is why the record has them as absences rather than as one lost attempt.
Every other reason is still reported as it happens, with no second attempt.

**The capacity ramp also retries once when its first level ran out of the harness's
clock.** `capacity` asks what a tool can carry, not how fast it recovers, so a first
level that times out on the twenty-six-second harness bound is the instrument saying the
tool was still recovering from whatever the run did before it — the ramp waits for the
workload's own port before it starts, and that port answers before a bulk stream can be
carried. The retry is a fresh ramp after a settle, it happens at most once, and the
retried cells carry `retried_after`. Measured 2026-11-26: the same build and schedule
read the first level green in one run and a 26 s timeout in the next. The
instrument must not report that variation as a capacity result.

## Running it

```bash
# the fast loop, and the loop an optimization should use
sudo -n just bench
sudo -n just bench --profile dev --aa

# the release sweep: six arms (the tool-free control first), two-leg schedule, ramp, half-close
just bench peers check   # is every installed peer its repository's latest release?
just bench peers fetch   # install/refresh the latest release binaries
sudo -n just bench --profile sweep --out benches/records/results-bench-vX.Y.Z.json

# one condition, the whole workload (a shape question in minutes)
sudo -n just bench --profile stage --scenarios cost --arms molehill,frp

# an A/B: the same arm twice, two builds, interleaved, verdicts against the
# run's own noise floor
sudo -n just bench --profile screen --ab-arm molehill --binary-b /path/to/build

# an experiment with a knob the catalog does not carry: declare it
sudo -n just bench --arm id=l3-deep,txqueuelen=20000
```

`just bench doctor` states what this host can and cannot measure before a run
has to find out (root, `/dev/net/tun`, iperf3, the peer binaries). The peer
binaries come from `just bench peers fetch`: the latest stable GitHub release
assets, never built from source, with the resolved versions recorded in the
results meta (`method.peer_versions`). `just bench peers check` compares the
installed peers with their repositories' latest releases without downloading
and exits non-zero when one is stale or missing — the step before a sweep.

## Reading a result

- **A profile is a resolution, and the smoke profile's is wide.** Repeated runs
  of one unchanged binary at `smoke` (`--aa`) have claimed differences of
  13-20 % on the round-trip cells and 23-29 % on the shortest ones: at
  seconds-long arms the model's own scatter is that large, and it says so
  rather than hiding it. Treat a smoke claim as a hypothesis, and re-measure it
  with `dev` — which is what `dev` exists for.
- **The cell table is a median with its range** over the measured rounds, per
  arm. Warm-up rounds are excluded; failed rounds are counted and listed with
  the instrument's typed reason, never averaged in.
- **The floors table is the run's resolution** per metric: the A/A difference,
  the A/A scatter and the control's drift over the run, and the largest of the
  three, which is what a claim must clear. The cell that produced the worst
  reading is named, because that is where to spend more time.
- **The verdicts are per scenario and cell**, each tool arm against the
  control, plus every twin's own verdicts — a metric on which the A/A pair
  claims a difference is a metric that run cannot resolve, and it says so.
- **A results file is `meta`, `samples` and `summary`.** `meta` carries the
  method (the fingerprint, the resolved scenario parameters, the topology, the
  conditions, the instrument cadences, the SLO), the provenance (revision, the
  binary's sha256 and its own `--version` line, host identity, both calibration
  probes, and the load average the run started under) and the arm list; `samples` is one record per arm, round, scenario
  and cell, each with its metrics, its typed absences and its evidence — which
  includes `carrier`: the endpoint's carrier at both edges of the cell's
  window, the L4 pool's size per carrier, and the fallback, switch,
  reachability and rebuild events the client logged inside it, read from the
  daemons' own logs. `meta.molehill_switches` records every `MOLEHILL_*`
  variable the run carried, because the daemons inherit the runner's
  environment and a switch the record does not name is a switch a reader
  cannot account for;
  `summary` is what the analysis derived from those samples — and
  `just bench report` recomputes it, because the samples are the evidence and
  the summary is a rendering of it. The load average is the host's, not the
  container's: on a shared bench host it is the one field that says whether the
  machine was in a state to be measured at all, and a run taken under a crowd is
  refused rather than compared.
- **`just bench plot` renders exactly the figures this page describes** from
  any results file: the timeline master, the small multiples, the capacity
  curve, the exposure cells, the drift panels and the cost bars. Its PNGs go to
  `./bench-charts/<run>/` unless `--out-dir` says otherwise, so a render never
  writes beside the record it read — that directory holds the committed release
  artefacts.
- **A CPU number can be split into the carrier's own phases.** When the campaign
  ran with `MOLEHILL_MHD_STATS=1`, `just bench phases <work directory or results
  file>` reads the daemons' cumulative logs and prints seconds per carried Gbit
  and nanoseconds per event for every phase the engine times: the record layer's
  seal and open, the sender's run build and its syscall, the receiver's
  per-datagram path, and the copies the two stream handles pay. It reads the
  **cumulative** line and ignores the diagnostics that share its marker, so a
  round whose last `mhd-stats:` line reports "a group ended" still prices its
  phases. Sampled phases
  are scaled back to the round's real event count, because the meters time one
  datagram in sixteen. It is an attribution, not a measurement — the claim is
  still `cpu_s_per_gbit`, and this only says where that number went.

## The gate

`just bench gate` is what a run must satisfy before its numbers may be
published. It reports what it saw for every question and fails the ones a human
must act on:

- **the record itself** — a file that names another model or schema, records an
  error, carries no `finished` stamp, holds no samples, or declares a profile
  whose arm set it did not measure. Every other question here reports what it
  *saw*, and what it sees in such a file is nothing, so their counters all read
  zero and the verdict came out `gate: PASS`: an empty `{}` and the 0.10.0 soak
  record both gated PASS before this check existed;
- **coverage** — every cell the scenarios declared, for every arm;
- **the bulk spine** — a stage that declared bulk streams carries a throughput
  sample. A stage whose `iperf3` produced nothing still measured its arrivals,
  so coverage counts it; the gate now refuses a subject or control stage that
  declared bulk and carries none, and reports a reference peer's as a finding.
  Two `l3` cells of the v1.0.0 record (`loss5@tunnel`, `udp_throttled@tunnel`)
  are why: the arm's bulk never started and nothing failed;
- **the endpoint invariant** — no L4 or peer arm dialed the backend it forwards
  to (a transparent arm is the documented exception: the visitor dials the
  address the client owns, and the client's kernel delivers it). A throughput
  sample that records no endpoint **fails** the invariant instead of being
  skipped: a record with `dial_host` removed from every sample gated PASS with
  "0 samples carry a dialed endpoint";
- **the SLO on the clean stages** — for the product's own arms; a reference
  peer that misses it is reported with its number and never blocks a tag. A
  clean stage that was measured but carries no round trip **fails** here: it is
  counted, so it cannot be one of the cells a green gate silently skipped;
- **the half-close cell** — a subject arm must carry the bytes a half-closed
  visitor is owed, because the cell's claim is categorical. Nothing read the
  number: an arm reporting 0 gated PASS. A reference peer's 0 is a finding
  about that peer and is published as one (the v1.0.0 record has frp and nps
  at 0);
- **the drift and wedge axes** — a leak is a slope over time and a wedge is an
  interactive silence; a slope is only judged when the run is long enough to
  carry one (fifteen minutes), and a shorter run's slopes are reported as
  context. **A silence is a run of unanswered attempts, measured from the first
  attempt's start to the last one's end — not a gap between samples.** The
  interactive probe is serial, so a gap is the *next attempt's own duration*,
  and reading gaps made a single slow-but-successful answer look like a wedge:
  two 5.1–5.5 s answers in a 5 %-loss stage were reported as L4 "going silent",
  and every tool pays those, because a fresh TCP connection's SYN ladder on a
  lossy path is 1 s and then 3 s. The threshold is **two attempt budgets**
  (2 × 5 s) for the same reason: at one budget, a single unanswered attempt would
  always count as a silence. **Every silence
  carries its location**: the stretch it covered, and either the stage window it
  began in (`inside <stage>`) or the boundary between two (`between <one> and
  <other>`). Those point at different code — inside a stage is the tool failing
  on a path it was measured on, between two is the tool adapting to a path the
  harness had just imposed — and reading them as one number sends an
  investigation to the wrong stage. **The verdict follows the location**: a
  silence inside a stage fails the run, and one between two stages is reported
  with its length and does not, because nothing in that stretch is a sample of
  the product — the harness is changing the path and waiting for the leg to go
  quiet. A record measured before the axis carried locations keeps its old
  verdict, which is the stricter one;
- **the capacity ramp** — the level *where* a tool breaks the SLO is the
  measurement, so a ramp level is not judged by the stage SLO above. The
  ceiling is judged instead: a subject arm that stopped **short of the declared
  `streams_max`** fails, because a ramp that broke at three streams is a
  capacity regression and not a host reading. A reference peer's ceiling is
  reported and never blocks. A level that failed for the **instrument**
  publishes no capacity figure at all: the ramp cell is refused with the
  instrument's reason, because "the tool sustained N-1 streams" and "the sink
  never started" are not the same statement;
- and, with `--baseline`, the **regression half**: the same comparison
  `just bench compare` makes, refused unless the two files' method records
  match.

## What the model cannot answer

- **A capacity reading from an incomplete ramp.** A missing level is not a zero
  and not a capacity result. The current release record reports a ramp result for
  all six arms; `just bench gate` still refuses a record whose declared ramp cells
  are missing.

- **A churn comparison, until its instrument is fixed.** `churn-16` opens a
  fresh connection per request and the reading is not yet trustworthy: in three
  runs on 2026-10-10 the L4 arms produced every degenerate cell (four rounds
  reporting no samples at all, three rounds where the readiness probe could not
  reach the exposed port for its full 30 s), and never the L3 arms. Whether that
  is the architecture (per-connection state, or the ephemeral ports one visitor
  connection costs L4 and not L3) or the harness (a probe that reports zero
  without saying why) is exactly what has to be established before the scenario
  can order two architectures — the probe must record *why* a connection failed
  before its rate is quoted. The pattern is recorded in HANDOFF-archive.md as an open
  thread, not as a result.

  *(Update 2026-10-12: the cause is named — see the history note below. The
  probe now counts failed connects (`connect_errors` in every churn cell's
  evidence), so new runs distinguish "slow" from "port-starved"; every churn
  number measured before that fix stays unquoted, and the degenerate cells
  above are instrument artefacts, not architecture findings.)*

- **How much the encryption costs, before 2026-11-08.** Every L4 arm writes
  `data_enable = true`, which **is** the client default for a forwarding service:
  unset resolves to `true` (`src/core/client.rs`), and each data channel then pays
  a Noise handshake. The other data plane — one Noise handshake per control
  session and none per data stream — is what a **transparent claim** runs by
  default (`[transparent.noise].data_enable` defaults to `false`), so the L4
  tables here describe the plane an L4 deployment actually runs and say nothing
  about a claim's. `l4-plain` is one knob apart from `l4`, so the pair prices the
  encryption and the opening shape that comes with it; no comparison against it
  has been published yet.

- **A receiver that is slow at *many small datagrams*.** Every bulk cell sends
  coalesced runs, so one `recvmsg` returns a whole run and the cost of taking one
  datagram per call never appears. A path that writes 1 349-byte datagrams one at
  a time has no coalescing, and on 2026-11-08 that shape lost 97 % of one
  direction while `bulk-n` read 15.0 Gbit/s before *and* after the fix
  (throughput −0.4 % against a 4.9 % A/A scatter) — see
  [HANDOFF-archive.md](../HANDOFF-archive.md) §4.117. So a bulk cell cannot price this class of
  defect, and no cell that writes like that relay exists yet.

- **A reorder-window (RACK) change.** RACK needs a *later* packet's
  acknowledgement to anchor its window on, and no cell keeps two or three packets
  in flight per stream: the many-stream cells go deeper than the three-packet
  threshold, which declares the loss first, and the one-stream cell loses the last
  packet of its flight, which has nothing after it to anchor on. Both were measured
  null on 2026-11-08 (see [HANDOFF-archive.md](../HANDOFF-archive.md) §4.125) and the change was
  reverted, so a reorder-window claim needs a cell the model does not have yet.

- **A carrier microbenchmark as a cross-tool claim.** On a clean loopback cell
  the mhd carrier's round trip is about **45 µs against 20 µs for a plain TCP
  socket**, and a proxied request about **113 µs against rathole's 61** — because
  TCP's loopback path is kernel to kernel while a userspace datagram carrier needs
  a task hop the kernel does not, measured at 9.4 µs per direction. Removing it
  would take one socket per connection and was declined as too large a change to
  the configuration surface. The per-carrier rows below compare mhd with TCP
  inside molehill. What the carrier buys — per-stream recovery over an unreliable
  datagram, no head-of-line blocking across the pool's streams, optional datagram
  semantics — is measured on those rows (see ["Where mhd wins"](#where-mhd-wins-and-where-it-loses-2026-11-19)),
  where every arm is molehill. The release sweep's tunnel-leg table compares
  complete tool paths; it does not isolate one carrier inside each tool. The
  reorder-window cell does not exist. See [HANDOFF-archive.md](../HANDOFF-archive.md) §4.134 and
  §4.145.

- **A tool's own transport under an impairment outside the release schedule.**
  The published tunnel-leg table covers the declared `@tunnel` stages on the hop
  between the server and the client. Another condition or leg needs a focused
  run; the visitor-leg table does not measure the carrier's own path. What this
  repository's two carriers do on the tunnel leg in the per-carrier measurements
  is ["Where mhd wins"](#where-mhd-wins-and-where-it-loses-2026-11-19).

- **One broken visitor's cost to the next, as a metric.** A `stall` cell was
  built for it — eight visitors holding connections they never read (4 KiB
  receive buffers, 48 MiB each offered) while a ninth is timed — and it was
  **removed rather than published**: on a clean path every arm served the ninth
  visitor in **0.66–1.28 ms against the control arm's 0.85**, and on a
  1 %-loss path every arm read that path's own round trip (**40.90–41.51 ms**,
  control 40.92). A cell whose readings *are* the control arm's own number
  cannot order anything, and such a cell is removed with the reason rather than
  shipped as a table. What it established: no tool in this set serialises a
  service's visitors.

- **Whether a loss is random or caused by the carrier's own rate.** The counters can
  now answer what they could not when this was written: the per-lane window line
  reports the share of a lane's wire that was a range already sent (`rep`), and on a
  path that drops 1 % of datagrams it reads **3–7 %** — larger than the loss, which is
  the duplicate-send cost of declaring a range lost on a timer. What no cell does is
  make the loss depend on the offered rate: `loss1_rate100` shapes a rate and adds
  loss, but its queue is deep enough that the drops are the shaper's, not the
  sender's. The mechanism, and the window's own limit on a lossy path, are stated in
  [internals](internals.md#multiplexing).

- **A number from another host.** The host identity and the two calibration
  probes travel in every file; two runs on different machines are refused, and
  two runs on one machine whose probes drifted beyond tolerance are refused
  too.
- **Two arms at the loopback ceiling.** On one host the top of the range is the
  path itself, not the tool, so the arms that reach it cannot be ordered by a
  run: across three sweeps of identical code the two fastest read 15.9-22.2 and
  12.8-20.4 Gbit/s — swings wide enough to *reverse* their order — while a
  reference tool an order of magnitude below moved by under 3 %. Read those
  rows as one reading of the host's state, and never carry their order as a
  standing claim.
- **One sample per condition.** A staged cell is one walk of that schedule, so
  a single run cannot state its own repeatability for a condition it visits
  once. The schedule visits `clean` twice (the run's own replicate). Repeatability
  for the other conditions requires a comparison profile with an A/A pair; the
  release sweep does not run one. A difference smaller than the floors is not
  resolvable by that run.
- **The control plane under degradation.** Only the data leg is shaped: the
  tool's own control channel stays on the unshaped path, because shaping it
  turns a capacity measurement into a wedge study. Anything the control channel
  does *under* loss is outside this model's reach.
- **A tool's internals.** Everything measured is externally observable, so a
  peer binary and molehill are measured identically — and no internal counter
  of either appears in a comparison. The opt-in `MOLEHILL_*` switches add
  molehill-only diagnostics to a run; a run that inherits one records it in its
  results meta.
- **Anything no tool-free path can run.** A scenario that cannot run on the
  control arm is `diagnostic` by declaration: it produces numbers and never a
  verdict.



## What each configuration choice costs (per-decision measurements)

The pool's own thresholds — refuse placement at 56 streams of the engine's 64,
repair a dead tunnel, reap a forward that moves nothing for 5 minutes — are
internal constants, not settings, and they change only with a measurement
behind them. The pool's width is not one of them: it is `tunnels`, and the
measurements behind its guidance are the `count` rows below (re-measured with
the pinned pool: one tunnel 12.85 Gbit/s against eight tunnels' 22.81 on a
clean jumbo path, 8 flows; 3.34 against 5.92 Gbit/s on `loss1` from one tunnel
to two).

| Decision | Option | Measured basis (retired per-cell model) |
|---|---|---|
| `mode` | `"multiplex"` (default) | 1-stream 10.0 Gbit/s on loopback vs 19.2 for `direct`; at 8 streams 19.5 vs 23.3; multiplex absorbs per-connection setup (churn ~4.8k connects/s) and saves FDs / ports / NAT mappings |
| `mode` | `"direct"` | raw single-stream throughput; one physical tunnel per stream (FD / port / NAT cost scales with stream count) |
| `tunnels` | `1` | one tunnel for everything: no aggregation and one retransmit domain shared by every stream (loopback 8-stream aggregate 9.2 vs 19.5 Gbit/s at four tunnels; loss5 head-of-line max 2.5 s vs 1.6 s; and on the pinned pool's own cells 8 flows read 3.34 Gbit/s on `loss1` against 5.92 at two) |
| `tunnels` | `4` (default) | aggregates beyond one flow (loss1 8-str 12.3 vs 4.5 Gbit/s) and isolates head-of-line blocking (rtt10 max gap 80.6 vs 100.1 ms at one tunnel); yamux ceiling `count × 64` concurrent connections, `count × 56` after placement's own ceiling |
| `tunnels` | `8+` | ~448 concurrent connections (8 tunnels × 56 placed streams; the engine cap is 64 per tunnel); 8 physical tunnels per profile (NAT mappings ×8), and on a clean jumbo path 22.81 Gbit/s against 12.85 at one |
| `carrier` (forced) | `mhd` (default) | the carrier the product chooses for itself on a path that carries UDP, and the one the `cost` metric is quoted for: `cpu_s_per_gbit` 0.65 against TCP's 0.48 on the same cell. `MOLEHILL_DATA_CARRIER=mhd` pins it, which also makes the pool's carrier rule inert |
| `carrier` (forced) | `tcp` | the fallback when UDP is blocked or throttled: `MOLEHILL_DATA_CARRIER=tcp` pins it for an arm that needs the fallback's own numbers rather than the path that produces it |
| transport | `"plain"` | 10.0 / 19.5 Gbit/s (1 / 8 streams) on loopback |
| transport | `"noise"` | 5.8 / 14.9 Gbit/s; sub-millisecond RTT cost; CPU parity under full load |
| `pool_size` | 8 TCP / 2 UDP (defaults) | setup-to-first-byte p99 ~3.5 ms at 16-way churn; UDP shards distinct visitors across channels and never splits one session (session affinity) |
| striping | a group of four channels (the measured arm set `stripe_count = 4`; the key is gone — a group starts at one, and its width is not decided by another visitor's history, see [internals.md](internals.md#data-channel-striping)) | a single long-lived connection stops being bounded by one tunnel flow: 1-stream throughput +48.7 % on loopback, at the cost of a reorder buffer, +8.7 % RSS and +40.8 % CPU (per-frame CPU is halved, because the frames spread over four driver tasks) |

### The L3 data path: what limits it (2026-10-10, this model)

**Dated:** the 2026-10-16 offload fix changed what this section's packet-size
reading means; read the postscript below before quoting it.

The transparent path carries **packets**, where the forwarding path carries
bytes: a claim hands every IP packet to the device, so the cost is per packet
rather than per byte, and the model measures what that costs. All four rows are
one host, `--profile smoke --condition clean`, two measured rounds, the A/A twin
in the run. `bulk-1` is one TCP flow through the tunnel, `bulk-n` is eight.

| Arm | `bulk-1`, 1400-byte TUN MTU | `bulk-n` (8 flows), 1400 | `bulk-1`, 8000-byte TUN MTU | `bulk-n` (8 flows), 8000 |
|---|---|---|---|---|
| control (no tool) | 40.640 Gbit/s | 49.159 | 39.951 | 50.853 |
| `l3` | 4.335 Gbit/s | 3.934 | **8.000** | 5.772 |
| `l3~aa` (same arm twice) | 4.214 | 3.847 | 7.214 | 5.961 |
| `l4` (forwarding, same topology) | 8.991 | 22.333 | 7.996 | 22.629 |

The table shows two results:

* **The L3 path does not scale with flows.** Eight flows move *less* than one
  (3.9 against 4.3 Gbit/s), while the forwarding path nearly triples
  (9.0 → 22.3). The ceiling is a serialized per-packet path — one claim is one
  device reader and one injector — not a per-flow window, so opening more
  connections through a claim cannot raise it.
* **Packet size is the lever that does move it.** Raising the TUN MTU from 1400
  to 8000 (with the link MTU to match) took the same bulk flow from 4.335 to
  **8.000 Gbit/s** — 1.84× — and CPU per Gbit from 0.852 to 0.313 s, a third of
  what it was. At that packet size a single L3 flow matches the forwarding path
  on the same host (8.00 against 8.00) and its CPU per byte is within 35 % of
  it (0.313 against 0.231).

The same effect shows up in the wire accounting: at 1400 bytes, 7.5 % of the
bytes on the visitor's leg were tunnel overhead (`wire_per_visitor_byte` 1.0755);
at 8000 it is 1.5 % (1.0152), because the carrier's own header and
acknowledgements are paid once per 8000-byte packet instead of once per 1400.

**Postscript (2026-10-16, the offload fix; re-swept 2026-10-17 and
2026-10-18): the two readings above are dated.** This section's binary segmented every packet at the
TUN boundary; the shipped one declares its segmentation offloads and receives
GSO super-frames — see the retraction-turned-correction below. The paired
evidence for the fix is a single-flow smoke A/B: 2.0 → 3.4 Gbit/s. The staged
L3 clean cell cannot carry an absolute comparison against this section's 4.335:
the published 2026-12-29 sweep reads 5.012 Gbit/s at `clean` and 21.136 at
`clean#2`, so the staged cell's absolute throughput is not stable enough to price
the old packet-size result. "Does not scale with flows" and "packet size is the
lever" remain the conclusions of the paired measurement above, but the packet
size inside the device is no longer the operator's alone to set, and the
serialized per-packet reader is no longer the whole of the ceiling.

With the same topology, the TUN MTU at 8000 and the link MTU at 9000, the
forwarding path's pool is capped for comparison — the `l4-mux1` arm is one
tunnel, so it prices a single carrier connection:

| Arm | `bulk-1` (1 flow) | `bulk-n` (8 flows) |
|---|---|---|
| control | 38.672 Gbit/s | 44.805 |
| `l3` | 7.136 | 5.847 |
| `l4` (pool capped at 4 tunnels) | 8.286 | 21.604 |
| `l4-mux1` (one tunnel) | 9.819 | 12.646 |
| `l4-mux8` | 9.058 | 21.955 |

One carrier connection tops out near 8–10 Gbit/s on this host — the one-tunnel
arm says so directly, at one flow and at eight streams over the same tunnel —
and the forwarding path scales past it only by spreading streams over *several*
tunnels. A claim carried by **one** channel therefore sits at that per-connection
ceiling by construction, which is why its `bulk-n` is *below* its `bulk-1`:
eight flows through one channel is the same connection.

The run that introduced a claim's member set moved the ceiling. The model called
the knobs `members` / `[transparent.data].default_members` at the time (default 1,
so every arm above keeps its meaning); the current model
calls the connection budget `[transparent.data].tunnels` and the members lanes.
With four members, inner flows hashed across them by a canonical 5-tuple, jumbo
path, four measured rounds an arm and the A/A twin in the run:

| `bulk-n` (8 flows) | `l3` (direct, 1) | `l3-mux` (mux, 1) | `l3-mux4` (4 members) | twin (same config) | `l4` (forwarding pool) |
|---|---|---|---|---|---|
| throughput | 5.446 Gbit/s | 6.989 | **13.924** [11.528..15.091] | 13.598 | 29.166 |
| CPU s/Gbit | 0.270 | 0.560 | 0.653 | 0.655 | 0.412 |
| FDs | 39 | 69 | 69 | 69 | 99 |
| RSS | 18.35 MiB | 21.45 | 25.45 | 24.35 | 25.45 |

The claim **nearly doubles** — 13.924 against 6.989, with the twin at 13.598, on
a run whose own A/A floors were 3.34 % (throughput) and 0.17 % on the twin pair,
so this clears the noise by an order of magnitude. The rest of the cells hold:
`bulk-1` indistinguishable (6.201 / 6.244 / 6.299), `churn-16` **+22 %**
(6837/s against 5586/s), `rr-16` −1.8 % (inside the twin's 0.1 % pair spread),
`fds_peak` identical at 69 (members in `multiplex` mode are streams on tunnels
that already exist), `wire_per_visitor_byte` unchanged, and the one-member
claim's carrier retransmits fall from 518 to **0**.

Two further findings come from the same run. The fan-out is visible per member —
every measured round spread its flows over 3 or 4 of 4 slots, and **both ends agreed on the
split to within a point** (23/52/24/0 server-side against 23/53/24/0 client-side),
which is the canonical key verified in production rather than in a unit test.
And the first run of this slice read 11.282/13.142 instead of the table above:
FNV-1a's low bits are weak, the byte that varies between eight `iperf3` streams
is its ephemeral port, and every one of those ports was even — so modulo read a
collapsed distribution and put eight flows on two members. That is why the hash
ends with a splitmix64 finalizer, and why the regression test pins the measured
port set and every stride.

The operator's copy of the packet-size finding, with its recipe, is
[deployment.md](deployment.md#transparent-services).

**On an ordinary path, the lever is the lane budget; no jumbo frames or wire
change are needed.** The ceiling is a serialized per-packet path (one device
reader and one injector per claim), so a claim's throughput follows its *lanes*
and the budget decides how many it may hold. One host, one binary, five claims,
eight inner flows: a claim at one lane carries 2.351 Gbit/s, at two 3.283, at
four 5.191. (Pre-v0.11.0 binary — the offload it takes raises the absolute
values; the paired smoke A/B in the postscript above measures it, and the lane
trade itself is unchanged.) It is not free — the lanes that spread a busy claim's flows are also
pressure on the one reader every claim shares, so four lanes spends the
interactive stream's SLO headroom (three streams sustained on the capacity ramp,
against two lanes' eight) — which is why the shipping default is two and four is
a configuration to ask for. What a lane *costs*, and the upgrade path for a
deployment that wants the old default, are
[configuration.md](configuration.md#transparent-l3-services)'s to state; this
page owns the measurement.

One earlier reading at the end of this section is **retracted as wrong** (the
2026-10-16 offload fix is its correction): the "device path that can carry more
than one packet per syscall" — GSO/TSO on the TUN — was ruled out on the
reasoning that a 1500-byte path cannot have it (the TUN may not hand userspace
packets larger than the path) and that enabling TSO would carry checksum and
GSO state per packet, which was called a wire change. Both halves fail: the
kernel hands the reader **GSO super-frames** — one up-to-64 KiB unit naming a
`gso_size`, whose packets the far end re-segments — so the path's MTU never
bounds the read, and the state already had a wire shape (the 10-byte
virtio-net header, relayed whole, `NEEDS_CSUM` intact). What the path lacked
was the declaration: `IFF_VNET_HDR` plus `TUNSETOFFLOAD`. Measured: 3.85 GB of
bulk TCP arrived as 576 071 reads of 1 500 bytes without it and 59 160 reads
averaging 65 212 bytes with it. That fix is in the shipping binary; the probe
is [`bench/src/bench/harnesses/l3/tcp_tso_census.py`](../bench/src/bench/harnesses/l3/tcp_tso_census.py),
and "What is left is per-packet syscall cost" below now reads differently.

### The carrier axis is a path condition now

The product chooses its carrier at runtime — mhd, falling back to TCP — so there
is no build to compare and no key to set. The contrast lives in the *condition*:
a clean path carries mhd, `--condition udp_blocked` carries the TCP fallback, and
the same binary measured once per path is the comparison. Two switches isolate a
single carrier; both are diagnostics, both are recorded as instrumentation, and
neither is a deployment setting:

- `MOLEHILL_DATA_CARRIER=mhd` / `=tcp` pins one carrier for the whole run. It
  also makes the pool's own carrier rule inert — a forced carrier is the run's
  answer, not a preference to be argued with, and the pool refuses to move a
  tunnel under it.
- `MOLEHILL_CARRIER_SWITCH_AT=<seconds>` moves every claim to the other carrier
  after that many seconds, so the cost of a live move can be measured before any
  policy that decides one exists.

The figures that shaped a TCP-versus-KCP axis are published history in
`benches/records/`: they measure a carrier this release deletes, their arms can no
longer be built, and they are not a baseline. What compares today is the table
each scenario prints, tool against the control arm of the same run.

### What a fresh connection costs, per carrier (2026-11-12)

The largest gap between the two carriers is in fresh connections. The
measurement pins one carrier per run with `MOLEHILL_DATA_CARRIER`, uses the same
binary both times, and covers the `dev` profile's `churn-16` (a fresh connection
per request, sixteen at once, six rounds, each run's own A/A twin) and its `rr-16`
(sixteen connections held open across many requests):

| | `churn-16` `mhd` | `churn-16` TCP | `rr-16` `mhd` | `rr-16` TCP |
|---|---|---|---|---|
| round trip, p50 | 6.32 ms | 5.99 ms | 0.60 ms | 0.52 ms |
| round trip, p99 | **7.03 ms** | **6.64 ms** | **1.59 ms** | **1.33 ms** |
| completed per second | 2 481 | 2 617 | 23 807 | 27 726 |

So the carriers are **within six percent** on the tail when every request needs a new
connection, and **within twenty-one percent** on the cell that reuses one — at five and
fourteen percent of the rate. The arrival cell pays a stream open, and that open is a
key derivation rather than a handshake: a lane's first stream runs the Noise KK, and
every later stream on it seals with a key derived from the lane root. Measured on the
product's own open line, the handshake phase is **11 µs** and a channel open under a
bulk transfer costs **37 µs at the median and 2.7 ms at the ninety-ninth percentile**
(9 857 opens on the `cost` cell, clean, one lane under bulk).

Those are cross-run readings, each with its own A/A pair inside it, so they are
directional at the percent level the two files' floors resolve.

### Where mhd wins, and where it loses (2026-11-19)

**Superseded in part** by the 2026-12-07 run below: the clean tail, the
lossy-tail win and the `loss5` parity do not reproduce there.

The carrier comparison gives a different answer for each path condition. Each
run uses the same binary and one arm for three rounds, with one
`MOLEHILL_DATA_CARRIER` pin, **the condition imposed on the leg the carrier
crosses** (`--condition-leg tunnel`), ten-second bulk samples and no
instrumentation switches.

| cell | condition | mhd p99 | TCP p99 | mhd Gbit/s | TCP Gbit/s | verdict |
|---|---|---|---|---|---|---|
| `clean` | nothing shaped | 0.163 ms | **0.119 ms** | 3.71 | **4.80** | **TCP**, on every axis |
| `loss1` | 10 ms + 1 % loss | **22.7 ms** | 247 ms | 0.74 | **2.10** | **mhd** on the tail, TCP on throughput |
| `loss5` | 100 ms + 5 % loss | **288 ms** | 1 096 ms | 0.11 | **0.13** | **mhd** on the tail, parity on throughput |

**The `loss1` and `loss5` throughput rows (0.74 against 2.10; 0.11 against 0.13 Gbit/s) predate the mhd
window-recovery rule described in [internals](internals.md#multiplexing) and have not been re-measured since;
read them as the pre-change baseline, not the current carrier.**

On a path that loses packets, mhd removes the kernel's retransmission penalty from
small flows — **the interactive tail is 11× tighter at 1 % loss and 3.8× at 5 %** — and it carries **less bulk than
TCP at both**; on a path that loses nothing, TCP wins every axis.

**Why the tail moves.** TCP's p99 of 247 ms on a 20 ms path is its **200 ms minimum retransmission timeout**: one
lost segment costs a request ten round trips. mhd declares the loss on the path's own round trip, re-sends that one
range, and the request finishes inside the next round trip. With sixteen flows at once the same cells read 1.62
against 1.34 ms (`clean`), **24.8 against 49.3** (1 % loss) and **206 against 866** (5 % loss).

**What it costs.** On the clean bulk cell mhd spends **1.46× the CPU per carried Gbit** (0.70 against 0.48
CPU-seconds) and **3.2× the resident memory** (54 against 17 MiB). On the 1 %-loss cell it carries a third of the
bytes and spends **3.7× the CPU per Gbit** (1.62 against 0.44); those readings predate the mhd window-recovery
rule described in [internals](internals.md#multiplexing), and the loss cells have not been re-measured since.

**Two method details affect these rows.** An earlier version of this table imposed every condition
but `clean` on the **visitor** leg — the path the carrier does not cross — so it priced a visitor-side impairment
with a clean carrier path, and it read p99 1 061 ms on mhd against 1 052 on TCP, a dead heat, where the same cell
on the carrier's own leg reads **22.7 against 247**. `--condition-leg` defaults to `visitor`; a carrier measurement
has to name `tunnel`. And the bulk window matters at high latency: on five-second samples the `loss5` row reads mhd
*ahead* (0.087 against 0.068) because the TCP arm is still leaving slow start, which is why a high-latency cell uses
ten.

**The mixed cell shows the same result.** The table above prices bulk against bulk. On the `cost` cell — bulk
spine, interactive, churn and UDP together, one carrier pinned per run — the kernel carrier reads **p99 1.89 ms at
14.51 Gbit/s** where mhd reads **12.65 ms at 8.42**, with `dropped_packets` zero on both: the lane's tail there is
queueing inside the lane, not repair. So on a clean path the kernel carrier wins **both** axes, which is what the
`clean` row above says at bulk sizes and what the product's per-service policy pays for on every path that is not
losing packets.

**What the policy costs while it has no evidence.** Every row above pins one carrier per run; the product does not.
It reads each service's class from what its channels moved and places **new** streams accordingly, and a stream
already running is never moved — moving one reorders it. So a session's first streams land where the pool already
rides and only the ones after the evidence can benefit. Same build, four rounds, the only difference a pin: on
`bulk-1` the automatic session carries **3.584 Gbit/s against 5.743** (62 % of the kernel carrier), on `bulk-n`
**15.299 against 18.912** (81 %), and on `two-wave` — a warm stream, a settle, then the measured wave — **81.6 %**.
The cell that opens cold pays the difference; a deployment that knows its traffic is bulk removes it by pinning
`MOLEHILL_DATA_CARRIER=tcp`, and the automatic path is for the deployments that carry both kinds.

**What this table does not say.** It is not a comparison against other tools — that is the sweep's job, below. It is
loopback in a container, so `clean` is a lower bound on what a real path does to both carriers. And it does not tell
you which carrier to run: the product decides at runtime, falling back to TCP when a session cannot be established,
and `MOLEHILL_DATA_CARRIER` exists to separate the two for exactly this measurement.

### The same comparison on this tree (2026-12-07)

**Superseded for the shipping default** by the 2026-12-08 and 2026-12-10 runs
below: this table's default column predates the drain-point move.

The table above was measured before the carrier's own repair deadlock was fixed,
and two of its conclusions no longer hold. Re-measured as **three arms of one
run** — same binary, two of them differing only in `MOLEHILL_DATA_CARRIER`, so
both carriers ran inside the same alternating rounds — on the `cost` cell with
the condition on the carrier's own leg:

| cell | kernel, pinned | mhd, pinned | the product's default |
|---|---|---|---|
| `clean` throughput | **13.85 Gbit/s** | 8.85 | 8.58-8.91 (level with mhd) |
| `clean` CPU per carried Gbit | **0.604 s** | 0.870 | 0.724 |
| `clean` interactive p99 | 2.90 ms | 3.06 | 2.24 |
| `loss1@tunnel` throughput | **7.74 Gbit/s** | 0.084 | 0.99 |
| `loss1@tunnel` interactive p99 | 1 123 ms | 1 119 ms | 1 118 ms |

What changed, and what it means for a reader of the older table:

- **The clean tail is level.** The older text says the kernel carrier's clean
  tail is 6.7× worse (1.89 ms against 12.65 ms); measured as a pair on this tree
  the two are level (2.90 against 3.06 ms). The 12.65 ms reading was a different
  run's mhd lane queueing, not a property of the carrier.
- **mhd no longer wins the lossy tail by an order of magnitude.** At
  `loss1@tunnel` both carriers read the path's own ~1.1 s tail. What separates
  them there is throughput and CPU: the kernel carrier carries 7.74 Gbit/s for
  0.407 s of CPU per Gbit, mhd 0.084 Gbit/s for 13.4 s.
- **The pool's carrier is chosen once and does not move a stream.** The product
  picks the carrier for a session (mhd, with a fallback to TCP) and places *new*
  streams by what a service has carried; a stream already running stays on the
  tunnel it opened on. On a session whose bulk is a few long-lived streams — which
  is what the mixed cells here model — the carrier decision is therefore made
  before any evidence exists, and no placement rule can change it afterwards.
  The pinned-carrier rows above are what a deployment that knows its traffic can
  get; the automatic path is for the deployments that carry both kinds.
- **A pool that *starts* on the kernel carrier is not the default, and the
  reason is measured**: it carries 1.73× what the default does, and its
  interactive p99 on the same mixed cell reads 25 ms median with rounds at 2.3
  and 112.7 ms — a small flow sharing a TCP connection with bulk. This project
  orders latency first, so a mixed workload stays on mhd; the kernel carrier's
  advantage is real where there is no interactive tail to protect.

| `loss5@tunnel` throughput | **0.401 Gbit/s** | 0.00015 | 0.075 |
| `loss5@tunnel` interactive p99 | 3 628 ms | 2 412 ms | 2 640 ms |

At 5 % loss on the carrier's own leg mhd carries almost nothing (**0.00015
Gbit/s**, two rounds 0.0001-0.0002) where the kernel carrier carries 0.40, and
the product's default — an mhd pool with one kernel spare — carries 0.075. The
older `loss5` row's "mhd on the tail, parity on throughput" does not reproduce:
the tails are seconds on both, and the throughputs are three orders of
magnitude apart.

### Moving a live stream to the other carrier (2026-12-08, this model)

The carrier a stream opens on used to be final, and the paragraph above is what
that costs: a session's carrier is chosen before any evidence exists, so on a
mixed workload every bulk stream stays on the carrier it opened on. A drain-point
move fixes the *stream* case: the connection is stopped at a frame boundary,
drained exactly, and paired again on the other carrier's channels, with the same
visitor socket and the same backend connection.

Measured as two builds of **one tree** in **one run**: `A` is the binary with the
move on (the shipping default since this entry), `B` the same binary with
`MOLEHILL_STREAM_MIGRATION=0` (a wrapper script — the bench takes a binary, not an
environment), and `A/A` is a second copy of `A` under its own name, which is the
run's noise floor. Profile `stage`, scenario `cost`, condition `clean` unless
stated; 4 rounds per pairing (8 where noted); **medians over the measured rounds
only** — the warm-up round is not a sample, and `just bench report` prints these
same readings, so every row here can be checked against its record. The first
table is the default-on confirmation; the second is the same contrast measured
before the default was flipped, when `A` was the shipped binary.

| cell, **default-on pairing** | A (move on) | B (`=0`) | A/A twin |
|---|---|---|---|
| `clean` throughput | **12.210 Gbit/s** | 8.470 | 12.077 |
| `clean` CPU per carried Gbit | **0.535 s** | 0.885 | 0.541 |
| `clean` interactive p99 | 1.835 ms | 1.718 ms | 1.715 ms |
| `loss1@tunnel` throughput | 2.001 | 0.724 | 1.870 |
| `capacity` | **8 of 8**, `slo_broken` 0 on L1–L8 | 8 of 8 | 8 of 8 |
| `rr-16` interactive p99 | 7.31 ms | 6.95 ms | 6.88 ms |

| cell, opt-in pairing (before the flip) | A (shipped) | **B (move on)** | A/A twin |
|---|---|---|---|
| `clean` throughput | 8.599 Gbit/s | **11.989** | 8.688 |
| `clean` CPU per carried Gbit | 0.866 s | **0.541** | 0.887 |
| `clean` interactive p99 | 1.821 ms | 1.733 ms | 1.754 ms |
| `clean` throughput, second run | 8.856 | **12.054** | 8.811 |
| `clean` CPU, second run | 0.886 | **0.541** | 0.869 |
| `loss1@tunnel` throughput | 0.635 | **1.902** | 0.404 |
| `loss1@tunnel` CPU per carried Gbit | 4.164 | **0.607** | 2.738 |
| `loss5@tunnel` throughput | 0.0004 | 0.063 | 0.029 |
| `capacity` | 8 of 8 | **8 of 8** | 8 of 8 |

The move recovers most of what pinning the kernel carrier buys without pinning
anything: on the clean cell it lands at 11.99 Gbit/s against the pinned kernel's
13.85 in that run, and its CPU per carried Gbit is the pinned kernel's (0.54
against 0.60). The same contrast measured the other way — three arms in one
rotation, the default against the same build **pinned** to the kernel carrier —
is the next section. The capacity ramp is unchanged with `slo_broken` 0 at every
level, in two independent ramps.

Two rows need their reading stated, because the label is not the evidence:

- **The `clean` tail is unresolved, not level.** The default reads 1.835 ms, its
  A/A twin 1.715 and the kill-switch arm 1.718: the default sits 7 % above its own
  twin, and that run resolves p99 to 5.4 %. A difference larger than the pair's
  own spread is this cell's noise at four rounds, not a regression the run can
  attribute — the acceptance claims are throughput and CPU, and the tail is
  reported as unresolved.
- **`rr-16` is indistinguishable.** 7.31 ms against 6.95 (kill switch) and 6.88
  (twin) is a 5-6 % difference inside that run's 11.2 % p99 floor, so neither a
  regression nor parity is claimed.

What this table does **not** say, and the next reader must not overlook:

- **The `loss5@tunnel` row is not attributable to the move, and a later probe
  says why.** The default arm's own range in that run was **0.0001–0.0657
  Gbit/s**, so the "gain" sits inside its own spread — and a DEBUG probe on this
  cell shows the mechanism never engages: **0 class proofs, 0 offers, 0 moves**,
  because a move needs the connection to have carried four megabytes and this
  path carries a thousandth of that in a whole stage. What the cell needs is a
  move that can fire on a connection that is *slow* rather than large, which is a
  different trigger from the one this feature has.
- **The visitor-leg loss cell does not separate the arms.** It used to be stated as a
  −26 % cost; that reading came from a tree where a slow drain closed the visitor's
  connection (the bug fixed in the drain awaiting its halves), and on the fixed tree
  the same cell reads **11.008 Gbit/s for the default, 11.749 for the carrier pinned to
  the kernel and 11.448 for the default's A/A twin** — the kernel carrier is the
  fastest arm there, so "this cell needs mhd" was an artefact. The cell is bimodal
  across runs (one round in a later pairing read 0.013 Gbit/s while the twin read 11.3),
  so it needs far more rounds than four before anything is claimed about it.
- **The earlier reading of this cell ("unresolved") was superseded** by the six-round
  run; the numbers above are the current ones. On `loss1` with
  the condition on the *visitor* leg the moved arm sits at **5.96–6.05 Gbit/s**
  in two independent runs while the default's own readings are **6.54–10.93** —
  including its A/A twin at **10.77** in the second run. The moved connection is
  on the kernel carrier's ceiling there and the default is bimodal around it, so
  with the default's own spread wider than the difference no claim either way is
  supported. Two discriminators were tried to keep the move off such a path and
  **both failed**: the carrier's ARQ re-send share reads 0.0 % on a clean path and
  1.2 % on the lossy one (backwards — this end's tunnels carry ACKs, not bulk),
  and a destination-parking share of the group's life stayed under 2 % on the
  lossy visitor cell. That is why the answer here is a kill switch on the
  operator's side rather than an automatic rule on ours.
- **The move is offered only to long-lived connections.** Four megabytes *and* a
  full second: the drain and re-pair cost tens of milliseconds, so a shorter
  transfer would spend more than it buys. Every cell here is a 64-second stage,
  which is the only shape the win was measured on.
- **None of these is a claim in the model's sense.** The contrast is an A/B of
  two builds, which the analysis path treats as one arm measured twice, so it
  reports `directional` even when the CI excludes zero and the A/A twin shows no
  shift (CPU per Gbit clears its 3.83 % noise floor by an order of magnitude).
  The numbers and their intervals are the evidence; the label is not.

### Against a pinned carrier, in one run (2026-12-10, this model)

**The paired acceptance run; the published release record is the 2026-12-29
sweep below.**

The tables above compare the move against the kill switch. The question a
reader actually asks is whether the scheduler beats simply pinning the faster
carrier, so this run puts three arms on one rotation: the shipping default, the
**same build with `MOLEHILL_DATA_CARRIER=tcp`** — no policy at all, every stream
on the kernel carrier — and the default again as the run's A/A twin. Profile
`stage`, scenario `cost`, condition `clean`, four rounds, medians.

| cell, `clean` | default (moves) | kernel carrier, pinned | A/A twin |
|---|---|---|---|
| throughput | 12.197 Gbit/s | **14.167** | 12.282 |
| CPU per carried Gbit | **0.536 s** | 0.582 | 0.533 |
| interactive p99 | **1.590 ms** | 2.324 ms | 1.701 ms |
| cores used (mean over the window) | **6.46** | 8.20 | 6.47 |

Pinning is 14 % faster and pays for it on the other two axes: the tail is 46 %
worse and it burns 27 % more cores. The default is not buying speed with CPU
either — 0.536 s/Gbit against the pin's 0.582 — and against the datagram carrier
alone (the kill-switch arm: 8.470 Gbit/s at p99 1.718 ms) it is ahead on both
axes at once. Under this project's ordering — latency first, then throughput,
then CPU — the default is the only arm no single carrier dominates.

**Where the bytes went.** `MOLEHILL_POOL_STATS` with `MOLEHILL_TUNNEL_STATS` on
the same cell shows the default's pool ending as **three kernel tunnels and two
datagram tunnels**: the transfer is split over two of the kernel ones (46.2 GB
and 46.1 GB of the 93 GB the window moved), 0.7 GB rides the datagram lanes, and
the third kernel tunnel carries 167 KB. On `loss1@tunnel` the split is sharper —
24.5 GB through two kernel tunnels, 8.8 MB on the two datagram lanes, which
re-sent **57 % and 61 %** of their datagrams to carry it. Whatever costs the
14 %, it is not bulk left behind on mhd.

**What the pool does while it decides**, in the same window: `4 → 5 → 6 → 5 → 6
→ 5` — it grows a kernel tunnel on the class proof, hands the spare back when the
mix converges, and grows again, twice in 63 seconds. Every retirement takes a
tunnel with nothing on it — no stream, no reserved open, no pinned peer — so the
cycle's cost is the dials that rebuild the lanes, and one of the three kernel
tunnels ends up idle. That cycle is the first candidate for the next release: a
policy question, not a carrier one.

None of these rows is a claim in the model's sense. Three arms in one rotation
analyse as one arm measured twice, so the contrast reads `directional`: the
throughput difference clears its 10 % materiality floor and its interval
excludes zero (2.3-1.86 Gbit/s), and four rounds cannot reach the significance
the run's own scatter needs (p 0.125 against alpha_eff 0.125). The numbers and
their intervals are the evidence; the label is not.

### Where the product stands against the peers (2026-12-29, this model)

One `sweep` run of this model on **2026-12-29**: the staged timeline, the
capacity ramp and the half-close cell; the product's two architectures beside
frp 0.72.1, rathole 0.5.0 and nps 0.26.10; **one round, no A/A twin**, so every
row is a per-cell reading rather than a speed difference. `molehill` is the
product as it ships (`l4`, auto carrier); `l3` is its transparent arm, which has
no like-for-like peer among the reference tools, so the peer comparison below is
`molehill`'s alone. The file is `benches/records/results-bench-v1.1.0.json`:
revision `v1.0.0-16-g7bbc4cc`, clean tree, fingerprint `988260eca3999060`, 171
measured triples. `just bench gate` reports **PASS** without a baseline, and
this record is the next one. `just bench plot <record> --markdown` prints these
tables in full, per leg.

The timeline's bulk spine is **four** streams (`streams: 4` in the record), so
the published bulk figure is a four-connection aggregate; `bulk-1` is the
scenario that prices one flow.

**Interactive p99 (ms), visitor leg** — the path the visitor's own connection
crosses. Every degraded stage is shaped, so no winner is marked in those columns;
`clean` and `clean#2` are unshaped:

| arm | clean | rtt100 | loss1 | loss1_deep | loss5 | rate20 | rate100 | rate100_shallow | loss1_rate100 | jitter | clean#2 |
|---|---|---|---|---|---|---|---|---|---|---|---|
| control | 3.490 | 400.910 | 1074.558 | 1076.189 | 1454.555 | 431.630 | 198.583 | 4948.708 | 1207.877 | 105.884 | 3.162 |
| molehill | 2.297 | 401.359 | 1057.220 | 1071.803 | 1460.602 | 431.888 | 197.841 | 4636.293 | 1211.587 | 105.523 | 2.038 |
| l3 | 1.929 | 402.261 | 1074.191 | 1075.058 | 2074.619 | 432.227 | 209.547 | 3642.143 | 1183.628 | 105.872 | 4.319 |
| frp | 3.084 | 401.443 | 1065.481 | 1069.942 | 2093.848 | 430.126 | 198.727 | 3647.409 | 1198.222 | 108.653 | 20.859 |
| rathole | 2.860 | 401.496 | 1069.795 | 1063.459 | 2086.566 | 427.916 | 203.365 | 3422.231 | 1213.106 | 106.778 | 2.611 |
| nps | 101.067 | 412.299 | 1067.068 | 1087.741 | 1456.399 | 428.928 | 196.294 | 3881.926 | 1218.447 | 116.762 | 21.944 |

**Interactive p99 (ms), tunnel leg** — the hop the tool owns, where its own
carrier lives. The stage names' `@tunnel` suffix is omitted from the column
labels:

| arm | rtt100 | loss1 | loss5 | rate100_shallow | mtu1280 | udp_throttled | udp_blocked |
|---|---|---|---|---|---|---|
| control | 401.051 | 1062.538 | 1435.684 | 3196.183 | 3.222 | 3.197 | 3.203 |
| molehill | 442.186 | 90.692 | 1402.303 | 239.551 | 2.755 | 3.510 | 1.821 |
| l3 | 437.879 | 50.690 | 604.739 | 169.091 | 4.076 | 4.202 | - (all 25 interactive attempts failed in this stage) |
| frp | 813.173 | 88.884 | 3187.303 | 2279.087 | 2.664 | 11.239 | 3.109 |
| rathole | 201.634 | 262.862 | 1266.898 | 2833.161 | 2.808 | 2.299 | 2.630 |
| nps | 1850.560 | 260.887 | 4611.463 | 3197.231 | 32.234 | 13.999 | 15.486 |

Capacity ramp: the control arm, `molehill`, `l3`, rathole and nps sustain **8 of
8** streams, frp **4 of 8**. Half-close: the control arm, `molehill`, `l3` and
rathole deliver **65 536 bytes**; frp and nps deliver **0 bytes**. `l3` recorded
no interactive reading at `udp_blocked@tunnel` (all 25 attempts failed); the
record keeps that cell as `-` with the instrument's reason, and the gate reports
the `l3` silence across that stage as a between-stage wedge rather than a
violation.

**Against v1.0.0.** The previous tag published the same unshaped and shaped
visitor-leg cells under the same profile. Its record was measured with the
previous configuration schema, and the config generator is part of the bench
method, so the method fingerprint differs and the gate refuses the two as a
baseline pair. Both are tag positions, so the cells can be read side by side as
context, not as a gated comparison. On the cells they share, `molehill` (L4)
reads **12.377 Gbit/s** at `clean` against 12.645, **10.876** at `clean#2`
against 14.929, **12.055** at `loss1` against 12.547 and **13.248** at `jitter`
against 13.714; p99 at `clean` reads **2.297 ms** against 1.934 and at `clean#2`
**2.038** against 2.344. Both runs hold 8 of 8 streams on the capacity ramp.
`rtt100`, `rate20` and `rate100` read the same in both runs, because the
harness's own shaper bounds those cells and the proxy has nothing left to show
in them.

**Against the peers.** On the unshaped visitor leg, `molehill` reads 2.297 ms
p99 against 3.084 for frp, 2.860 for rathole and 101.067 for nps, and carries
12.377 Gbit/s of bulk against 6.126, 26.828 and 0.134. On the tunnel leg,
`loss1@tunnel` reads 90.692 ms for `molehill`, 88.884 for frp, 262.862 for
rathole and 260.887 for nps; at `udp_blocked@tunnel` it reads 1.821 ms against
3.109, 2.630 and 15.486. Per carried Gbit, `molehill` spends 0.533 CPU-seconds
against 0.562 for frp, 0.294 for rathole and 4.144 for nps.

### Warm and cold

A 2026-11-02 scaled diagnostic (`--scale 0.2`) measured the cold/warm split: the
staged schedule's first stage and its last carry the **same condition**, and in
that run they disagreed by a factor of six at the median. Both numbers are real
and they answer different questions:

| | p50 | p90 | p99 |
|---|---|---|---|
| first `clean` stage, minutes after start | 12.13 ms | 51.65 ms | 103.70 ms |
| last `clean#2` stage, the same run | **1.87** | **2.27** | **15.07** |

The 2026-12-29 release sweep does not reproduce the old median gap in its p99
readings: L4 reads 2.297 ms at `clean` and 2.038 at `clean#2`. The distributions
below remain the diagnostic that named the mechanism, not the release record.

Read against TCP on the same cell — p50 2.24 ms, p99 2.58 — **the warm carrier was faster
at the median and at the ninetieth percentile and slower at the ninety-ninth**, while the
first stage after a restart was six times worse at the median than the carrier would be.
In that diagnostic, a deployment was choosing between a carrier that beat TCP once it had
been running and one that was slower for the first stage of a run.

**That stage's cost is not a start-up cost.** Within it the latency *rises*: the stage's
first twenty arrivals sit at 2.14 ms — the speed the carrier keeps — and its remaining few
hundred at 72.78 ms. A start-up cost would do the opposite. So the table's twelve
milliseconds is an average over a stage that begins fast and slows.

**Two distributions over one second of a round show where the time goes.** Every stage
of an arrival is timed behind `MOLEHILL_MHD_STATS`, at one scale:

| segment | p50 | p99 |
|---|---|---|
| accepting the visitor | 15 µs | — |
| opening a channel (placement, Noise handshake, prologue) | **1.73 ms** | 4.66 ms |
| waiting for a channel to be provided | 0.95 ms | **20.1 ms** (now 7.6) |
| writing the pairing command on it | 2 µs | — |
| the visitor's first byte after pairing | 13 µs | — |

**The tail came from a queue that woke every waiting pairing.** The wait for a channel was longer than
everything else in the path put together — the client's whole side of an arrival is 2.1 ms
at the median and 7.3 at its worst — and the reason was that the queue woke *every* waiting
pairing on *every* arrival while exactly one of them could win. Ten wakes per arrival made a
visitor's wait depend on how many pairings won before it: about five for the median and about
a hundred for the unlucky hundredth, which is the nineteen milliseconds measured. A channel now names the
request that asked for it, in four bytes of both prologues, and is delivered to that pairing
alone. An interleaved A/B with its own twin put `churn-16`'s p99 at **10.27 ms against
21.95, −53 %**, and the pairing's own p99 at **7.6 ms**. The median rose 2.93 → 3.71 ms,
because the old one was borrowed from other visitors; it is now the true cost of one channel.

Two explanations are recorded as **rejected** rather than merely unproven. The congestion
window reaches its 2 MiB slow-start ceiling within the first second of traffic, so it cannot
account for a median that stays six times worse across a whole stage. And the handshake
alone cannot: it is what one open costs, and the queue multiplied it — which is why the
derivation attempts that halve the open moved the tail without closing it, while removing the
lottery halved it while leaving the open alone.

A schedule that measured only the first stage would report the cold number and a schedule
that measured only the last would report the warm one. This one reports both, in order,
which is why the order is part of the method.

Removing the handshake by deriving each stream's keys from the lane's own was
built and measured three times. It takes the tail to 3.79 ms and doubles the
arrival rate at half the CPU per bit, and **every version cost the bulk cell** —
samples that failed outright, not percentages that needed a floor. A deployment
whose traffic is mostly short-lived connections should therefore measure its own
path before choosing a carrier; one whose connections are reused has nothing to
trade.

## The transparent-L3 wire question (the acceptance harness)

An L3 client carries whole IP packets, so the question "how much of the wire is
header, and how much of *that* could a compressor take?" has its own instrument:
`bench/src/bench/harnesses/l3/run.sh` samples `/proc/net/dev` inside its namespaces around
each arm, and `bench/src/bench/harnesses/l3/wire_report.py` turns the difference into
carried packet sizes and a ceiling. Two interfaces matter — the veth the client
dials the server on (the tunnel's wire, both directions, including the carrier's
own TCP/IP headers) and the two TUN devices (the packets the L3 path actually
carries). The denominator is always stated: **wire** is the veth's bytes, which
is the link's real cost; **carried** is those packets plus this protocol's
2-byte length prefix. The harness drives IPv4; IPv6 shares the framing and GSO
path but has a 40-byte base header, so these ceilings are IPv4 numbers.
`just l3-accept-ipv6` is the IPv6 functionality gate, not a measurement.

| Arm (one connection each) | Carried | Mean carried packet | Wire | Wire per carried packet | Header-compression ceiling |
|---|---|---|---|---|---|
| bulk: 200 000 B echoed | 434 packets / 422 584 B | 974 B | 493 633 B | 1137 B | 3.1 % of the wire (3.6 % of carried) |
| small: 2000 round trips of 64 B | 4010 packets / 464 536 B | 116 B | 785 983 B | 196 B | 17.9 % of the wire (29.7 % of carried) |

The ceiling is `35 B × carried packets`, an **upper bound** rather than a
measurement: an IPv4+TCP header is 40 B (52 B with the timestamps every Linux
host sends) and a VJ-style per-flow delta carries about 5, every packet is
assumed compressible, and the first packet of each flow, ICMP and fragments
would each cost some of it back.

What the numbers decided: **header compression was not built.** On the
small-packet arm — the workload it exists for — the ceiling is under the 20 %
wire-bytes bar the decision was written against. The reason is visible in the
same table: at 196 B of wire per 116 B carried packet, the tunnel's own
transport costs about 80 B per packet (this protocol's 2-byte length, the
multiplexer's frame, the carrier's TCP/IP header and its acknowledgements),
which is more than twice what compressing a 40–52 B header could recover. On
the bulk arm the ceiling is 3.1 %: the packets are full-sized, so there is
almost no header share to win.

### What the same instrument then changed

Every change below was made because the table above named the cost, and each was
measured on the arm it was meant to move. The relative deltas are from the debug
build the harness used at the time; the absolute rates are from the **release**
build, because that is what an operator runs and the two are not close (debug
measured 783 Mbit/s on the bulk arm where release measures 1986).

| Arm (release build, one host) | Throughput | CPU per carried packet | Same workload, no tunnel |
|---|---|---|---|
| bulk: 200 MB streamed in 65 KB chunks, 1400-byte TUN MTU | 1986 Mbit/s | 6.0 µs | 12 024 Mbit/s |
| the same with an 8000-byte TUN MTU (9000-byte link) | **3579 Mbit/s** | 18.4 µs (2.3 ns/byte) | 11 722 Mbit/s |
| paced: 2000 strict round trips of 64 B | 10 362 round trips/s | 29.9 µs | — |
| 16 flows: 16 × 200 of the same round trips | 22 543 round trips/s | 32.0 µs | 23 388 round trips/s |

What each change bought, on the arm that showed the cost:

- **Writing batches** (`[u16 length][packet]` runs in one write): 12 % off the
  bulk arm's wire bytes. Nothing on a paced round trip, which has no second
  packet to wait for — a batch is handed over the moment the device runs dry, so
  coalescing costs no latency and buys nothing when there is nothing to
  coalesce.
- **`mode = "direct"`** as the L3 default: 6 % of the wire, a third of the CPU
  and 65 % more round trips per second on the paced arm. A claim has exactly one
  channel, so the multiplex frame was pure per-packet cost
  ([configuration.md](configuration.md#transparent-l3-services)).
- **Reading batches too** (one socket read, then a run of frames parsed out of
  the buffer): +27 % throughput and −56 % CPU per packet on the bulk arm,
  because a burst stopped costing two awaits per frame.

**Concurrency batches by itself**: at 16 flows the arm runs at 96 % of its
control (23 388 round trips/s straight at the service), with no change at all,
because packets queue on their own. That is also what retired the queue-per-CPU
idea: parallel TUN queues (`IFF_MULTI_QUEUE`) would parallelise a device read
that is not what limits a busy host, and the control is what makes that
statement checkable instead of plausible.

**What is left is per-packet syscall cost — and the packet size inside the
device is now ours to change.** A `perf` profile of the release build during
the bulk arm puts **84 % of the CPU in the kernel**, 10 % in molehill and 5 %
in libc, with no symbol above 11 %: the cost is one TUN read, one socket
write, one socket read and one TUN write per packet, spread thin. No
userspace hotspot exists to fix — a synchronous data path would chase the
10 %, not the 84 % — and the levers that move it are **the packet size**:
- **The device's own offload (a code change, in v0.11.0):** the TUN device is
  attached with `IFF_VNET_HDR` and declares `TUNSETOFFLOAD`, so the kernel
  hands the reader TCP super-frames instead of segmenting first. Since protocol
  v5.1 that is the `Vnet` wire, negotiated only when both ends are Linux with
  offload; a pair with a plain-IP device negotiates `Ip` and the Linux side
  splits/checksums at its boundary, which is not measured by these Linux-pair
  numbers. Measured on a routed forward path (two netns, one TUN hop, frames
  relayed whole):
  3.85 GB of bulk TCP arrived as 576 071 reads of 1 500 bytes without the
  declaration and as 59 160 reads averaging 65 212 bytes with it — the same
  ratio of reads to bytes the 8000-byte-MTU operator lever buys below, taken
  by the binary instead of the deployment. UDP GSO segments before the reader
  on this kernel even with the declaration (UDP offload is TX-only here), so
  the win is TCP-shaped; the probe is
  [`bench/src/bench/harnesses/l3/tcp_tso_census.py`](../bench/src/bench/harnesses/l3/tcp_tso_census.py),
  and the
  wire's length prefix moved to `u32` the same release so a whole super-frame
  fits one frame.
- **The TUN MTU (an operator setting):** the same bytes in 8000-byte packets
  instead of 1400 measured 1.8× the throughput at half the CPU per byte. That
  is a deployment choice, not a code change: the TUN MTU, with a link MTU to
  match ([deployment.md](deployment.md#transparent-services)).

**What lending lanes buys, and when.** The L3 rows below are measured on claims
that hold the lanes their share of the carrier budget gives them; the client also
*lends* an idle lane of one claim to a claim carrying more flows than lanes
(`docs/internals.md`, "Lanes are lent"). Whether that is worth anything is a
question about what limits the path, and the model answers it: with the
condition on the **carrier** leg (a 100 ms tunnel, so a claim's throughput is
limited per connection), lending eight flows over the lanes an idle claim lends
is worth **+27 %** for that claim (2.395 against 1.754 Gbit/s, ten rounds, a
claim by the model's own rules: materiality 10 %, sign agreement 1.0, and the
run's A/A floor cleared). Under 1 % loss the same comparison is +12 % and
*directional* — the effect survives loss, ten rounds cannot separate it from the
scatter — and on a clean loopback it is indistinguishable. It buys that with
CPU and memory rather than efficiency (+8 % CPU per byte, +32 % CPU cores, +11 %
peak RSS, all directional): more connections carrying more traffic. With the condition on the visitor leg, or on a clean
loopback where the L3 path is limited per packet, the difference is inside the
noise. Reproduce it as an arm rather than a build: the catalog carries
`l3-budget10` (lending on) and `l3-budget10-nolend` (the same topology and the
same binary with `[transparent.data].lend = false`), so
`just bench run --arms l3-budget10,l3-budget10-nolend --condition rtt100
--condition-leg tunnel` is the whole experiment; the record is in `HANDOFF-archive.md`.

**Attributing the multiplexing overhead.** The L4 rows above say what
multiplexing costs (a single flow on a pinned pool carries about half what a
connection of its own does, at roughly twice the CPU per byte); where that CPU
goes is `bench/src/bench/harnesses/mux/gap_profile.sh`, which samples both daemons with
`perf` while one iperf3 flow crosses one tunnel and prints the top symbols per
daemon. The shape it reports on this host: **~35 % kernel, ~15 % libc's memory
routines, and the mux's own Rust code a few percent per symbol** — every leaf is
small and the sum is in the copies and syscalls per byte, not in a hotspot. That
is the same conclusion the TUN path reached below, and it is why the candidates
are structural (how many times a packet is copied, how large a framed write is)
rather than a function to optimise.

**Method note: the bulk arm used to measure a deadlock.** It sent one large blob
and only then read the echo, which cannot work past the buffers — the visitor
waits for the echo, the echo waits for the visitor to read — and two runs of
20 MB and 100 MB were reported as throughput when they were five-second stalls.
The arm now streams in `BULK_CHUNK` chunks, which exercises the same full-size
packets without the deadlock, and `PROFILE_BUILD=release` selects the build (the
default is `debug`, because it builds fastest). A reading from this instrument
must name its build.

**Comparability.** One host, no shaping, one connection per arm, measured
between `9507a7a` and this revision; the arms are comparable with each other and
with nothing else — in particular not with the soak numbers above, which use
another instrument, a shaped path and many connections. The instrument is
root-only and lives outside the check chain (see [checks.md](checks.md));
reproduce it with `just l3-accept` and read `bulk.report` / `small.report` in
the artifact directory. Its instrument parameters are environment overrides,
because they change what the numbers mean: `BULK_BYTES` (200 000 by default;
raise it past a second of traffic when the CPU counters' 100 Hz resolution
matters), `SMALL_REQUESTS` and `SMALL_BYTES` (2000 × 64 B), `CLAIM_LANES` (unset,
which measures the product's own default of one carrier connection per claim; a
higher number spreads the claim's flows over that many connections) and
`CLAIM_LANE_CAP` (unset; a value below `CLAIM_LANES` measures the server's
`[server.data].max_tunnels` valve refusing a claim's surplus lanes
while the claim keeps serving on the rest).

## The UDP queue question (a molehill-only diagnostic)

A UDP service's datagram ceiling is a property of the *service*, not of the
stage schedule, so it has its own instrument: `bench/src/bench/harnesses/udp_stress.py`
starts a real pair with a configurable `max_udp_workers`, blasts paced or flat-out
visitors at it, reads the server's `MOLEHILL_UDP_STATS` line around each step,
and ends with a control step that blasts the same visitors **straight at the
sink** — without that control a slow sink and a slow tunnel look identical from
the counters. Measured on one host, 1400-byte datagrams: a single visitor never
drops (its own socket buffer throttles it at ~29.8k datagrams/s), many visitors
saturate the pool at ~1 Gbit/s regardless of `max_udp_workers` (1.14 / 1.00 / 0.98 at
1 / 2 / 4) or visitor count, the spread stays even, and the drops equal the
excess over that ceiling to within 0.07 %. The number a user needs is on the
configuration page beside `max_udp_workers`. The probe behind it is
`bench/src/bench/harnesses/udp_stress.py`; run it the same way to reproduce the ceiling on
your own host.

## Comparability
- **Same model, same method, same host.** Every results file records the
  fingerprint, the host identity and both calibration probes; a number from
  another host or another method is context, not a baseline.
- **The comparison is refused, not approximated.** `just bench compare` names
  every blocker — a differing method key, a missing probe, a host that
  disagrees beyond its tolerance (25 % for the CPU probe, 15 % for the loopback
  one; the same two probes the gate uses) — and a run with no A/A pair reports
  every between-file difference as `directional`, never as a claim.
- **Within one campaign the arms are comparable by construction**: one
  topology, one backend, one binary per arm, one rotation, and a control in
  every round.
- **The soak records are history, not a baseline.**
  `benches/records/results-soak-vX.Y.Z.json` were measured with the model this
  one replaced: a different schema, different instruments and a different
  definition of a cell. The gate refuses one as a baseline, and the numbers in
  the released tables stand as what was measured then, with
  [the per-decision table](#what-each-configuration-choice-costs-per-decision-measurements)
  as the only surviving basis for choosing between configurations.
- **Variance is stated, not smoothed.** If a difference sits inside the run's
  own floors, it is reported as indistinguishable and no claim is made from it.
- **Stages are compared by occurrence, not by name.** The schedule opens and
  closes with the same `clean` condition, so `clean#2` of one run is compared
  with `clean#2` of another: the return stage — the recovery axis — is judged
  against the baseline's *return*, not against its fresh start.
- **The tunnel pool is pinned, so its size *is* a setting.** A build
  establishes the server profile's `tunnels` connections at session start and
  keeps them (a dead one is repaired). The `MOLEHILL_POOL_STATS` line reports
  the configured `count` beside the live `size`: a `size` below `count` is a
  pool whose repair is being refused, and an arm's width is a method parameter
  exactly like its carrier.

## Reproduce it yourself

On a Linux host with `iperf3`, `tc` and root (see `just bench-deps`):

```bash
just bench doctor                      # is this host ready?
just bench peers check                 # are the installed peers their latest release?
just bench peers fetch                 # install/refresh the reference tools' release binaries
sudo -n just bench --profile dev --aa  # a change, measured
just bench plot ~/tmp/bench-*.json     # its charts and tables
```

The release sweep is one command, and the gate is the other:

```bash
sudo -n just bench --profile sweep --out benches/records/results-bench-vX.Y.Z.json
just bench gate benches/records/results-bench-vX.Y.Z.json \
     --baseline benches/records/results-bench-v<previous>.json
```

`just bench run --help` lists the profiles, the arms, the conditions and the knobs;
`just bench list` prints the registry; and every parameter that changes what a
number means is recorded in the results file (the resolved scenario parameters,
the condition, the timeline, the instrument cadences, the SLO), so a chart can
always be traced back to the method that produced it.

The release gate — what a published number must satisfy before a tag can carry
it — is documented in [release.md](release.md).
