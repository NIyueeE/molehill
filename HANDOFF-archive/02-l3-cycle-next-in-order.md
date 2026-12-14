<!-- HANDOFF-archive part 02/11: The L3 cycle's "next, in order" list, as it closed (archived 2026-10-16). Entries none. The records below are verbatim; the index in HANDOFF-archive.md is generated from them by githooks/archive-index. -->
## The L3 cycle's "next, in order" list, as it closed (archived 2026-10-16)

Moved from [HANDOFF.md](../HANDOFF.md) when v0.11.0 was prepared. Every item on
that list is closed — five struck-through ones and the reasoning that closed
them — and the live list is "Open threads for the next cycle" on the front
page. The rules at the top of this page apply.


1. ~~**C — the `[transparent]` run mode and its config model.**~~ **Done**: the
   `[transparent]` block, `[transparent.claims.<name>]`, `RunMode::Transparent`
   with `--transparent`, the `[client.transparent]` and
   `protocol = "transparent"` redirects, and the nine per-key refusals deleted
   (those keys have no home in the schema). The lowering is a front end: the L3
   block becomes the same `ClientConfig` the forwarding path already runs on, so
   `core/client.rs`, the data path and the wire were not touched. Validation
   takes the model as an argument (`ClientModel`) rather than being forked, and
   its messages follow it — a claim is a *claim*, and the block named is
   `[transparent.control]`, not `[client.control]`.
2. ~~**M — measure the L3 path before writing a compressor.**~~ **Done**
   (2026-10-09, `9507a7a`): the harness samples `/proc/net/dev` per arm and
   `benches/scripts/l3/wire_report.py` reports carried packet sizes and a
   header-compression ceiling. Campaign in `docs/benchmarks.md`, "The
   transparent-L3 wire question".
3. ~~**Z — only if M passes.**~~ **Not built: the measurement says no.** The
   ceiling on the workload compression exists for (2000 round trips of 64 B) is
   **17.9 % of the wire** — under the 20 % bar written before the run, and an
   upper bound before exemptions. The same table says why: 196 B of wire per
   116 B carried packet, i.e. ~80 B of tunnel transport per packet (our 2-byte
   length, the multiplexer's frame, the carrier's TCP/IP header and its ACKs)
   against ~35 B of compressible header. **Framing is the lever, not headers**;
   batching several packets per frame is the next candidate and needs its own
   measurement.
4. ~~**V — the verdict, before any `v0.11` tag.**~~ **Recorded above, and it is
   a no**: nothing was added to the wire, so there is nothing to remove and no
   v6 risk.
5. **Done after M: the L3 data path was optimised where the measurement pointed.**
   Batching (drain the device, frame each packet where it is read, hand a run of
   frames over as one write) took 12 % off the bulk arm's wire bytes; the L3
   model's `[transparent.data].default_mode` is now `direct` (a claim has one
   channel, so the multiplexer was pure per-packet cost), worth another 6 % of
   the wire, a third of the CPU per packet and 65 % more small round trips per
   second. Numbers and method in `docs/benchmarks.md`, "The transparent-L3 wire
   question". What the same instrument now says is that **CPU, not the wire, is
   the next lever** (~135 µs of daemon time per carried packet on the small
   arm), and that it **cannot yet answer the many-flow case**: every arm is one
   connection, so parallel TUN queues (`IFF_MULTI_QUEUE`, one reader per queue)
   are a candidate that needs a concurrent-flow arm before it can be claimed
   either way. That is the next measurement, not the next feature.

   **Both of those are now answered, and neither is the next thing to build.**
   The harness gained a multi-flow arm *and a control beside it* (the same flows
   with the tunnel out of the path): at 16 connections the tunnel carries
   19 900 round trips/s against the control's 23 750 (84 % of a ceiling that is
   the probe's own), at 64 connections 27 700 against 30 900 (90 %). So parallel
   TUN queues have no measured need — the device reader is not what limits a
   busy host, and a control is what makes that statement checkable instead of
   plausible. Bulk is the arm where the path *is* the limit (338 Mbit/s against
   the control's 602), and it moved a long way by batching the read side as well
   as the write side (+27 % throughput, −56 % CPU per packet).

   **The remaining levers were then attributed, and none of them is a code
   change.** Two instrument errors had to be fixed first, and both are worth
   remembering: the bulk arm sent one blob and read afterwards, so any run past
   the buffers measured a *deadlock* (two runs of 20 MB and 100 MB were reported
   as throughput when they were five-second stalls), and the harness built
   **debug** while the product ships release — the same arm measures 783 Mbit/s
   in debug and 1986 Mbit/s in release. Both are fixed (`BULK_CHUNK`,
   `PROFILE_BUILD=release`), and the numbers below are release.

   Release, one host, with the no-tunnel control beside each arm: bulk 200 MB in
   65 KB chunks **1986 Mbit/s** against the control's 12 024; a paced single flow
   **10 362 round trips/s**; 16 flows **22 543** against the control's 23 388 —
   **96 % of a ceiling that is python's, not the path's**.

   A `perf` profile of the release build during the bulk arm puts **84 % of the
   CPU in the kernel**, 10 % in molehill, 5 % in libc, with no symbol above 11 %:
   the cost is four syscalls per packet (TUN read, socket write, socket read, TUN
   write), spread thin. That retires the synchronous data path as a plan — it
   would chase the userspace tenth, not the kernel's five sixths — and it names
   the lever that does work: **packet size**. The same bulk bytes in 8000-byte
   packets instead of 1400 measured **3579 Mbit/s** at half the CPU per byte, so
   the TUN MTU (an operator setting, with a link MTU to match) is worth more than
   any remaining code change, and the deployment recipes now say so.
6. **One model, and it owns the sweep too (2026-10-10, unreleased).**
   `benches/scripts/bench/` is now the only runner: the soak sweep, the
   L3-versus-L4 comparison, the memory sampler, the HTTP latency script and the
   peer adapters are all *this* model — its profiles, its scenarios, its arms.
   What it grew in the migration:

   - **peer arms** (`peers.py`): frp, rathole and nps are arms like any other,
     configured per topology, with their release binaries fetched by
     `just bench-peers` and their versions recorded in the results meta. The
     first end-to-end peer run (one condition, `cost`, 60 s) read frp at
     6.08 Gbit/s and molehill at 13.58 Gbit/s, with the p99 and CPU-cost
     metrics beside them — the four-tool comparison, on the model's terms.
   - **conditions and timelines** (`model.CONDITIONS`, `model.TIMELINES`):
     `clean`, `rtt100`, `loss1`, `loss5`, `rate100`, `rate20`, `jitter` and the
     two MTU classes, imposed *in place* on a veth leg (`tc qdisc replace`), so
     the tool keeps running while the path changes. `--scale` shortens a
     timeline's holds without changing its shape, and the scale is part of the
     fingerprint.
   - **the staged scenario** (`timeline`, `soak`, `cost`): a bulk spine
     re-dialed per stage after a drain predicate (queue below a tolerance and
     no send-capable socket, held for two polls, with a budget that is recorded
     when it fires), three continuous series probes (interactive, datagram,
     churn) sliced per stage, a drift sampler (RSS/fds/threads) across the
     whole run, and wedge detection (>5 s of silence).
   - **the capacity ramp** and **reconnect**: one cell per stream level with a
     fresh-connection ping beside it and the SLO verdict per level, and five
     timed cold starts.
   - **`plot.py`**: the six figures (timeline, stages, capacity, UDP, drift,
     cost) and five markdown tables, rendered from the new schema, each figure
     carrying its method in the footer.
   - **`bench.py gate`**: coverage of every declared cell, the endpoint
     invariant, the SLO on the clean stages (the product's arms only — a peer
     that misses it is reported, never blocked), the drift and wedge axes (a
     slope is only judged past five minutes), the capacity ramp, and the
     regression half against a baseline.

   The retired tree (`benches/scripts/soak/`) is deleted; its published records
   moved to `benches/records/` as history, and the release ritual now names
   `results-bench-vX.Y.Z.json` + `assets/bench-vX.Y.Z*.png` and gates with
   `just bench-gate`. The model is self-contained: the iperf3 conventions
   (`iperf.py`), the provenance probes (`hostinfo.py`) and the peer adapters
   all live in it, with no import from the retired sweep.

   Not migrated, deliberately, with the reason: the **slow visitor** probe
   (opt-in head-of-line instrument; the model's UDP and TCP shapes cover the
   load shapes, and a HOL question would come back as a scenario), and
   `udp_stress.py` (it reads molehill's *internal* UDP queue counters to answer
   a molehill-only design question, which the model's externally-observable
   rule forbids in a comparison — it stays as a diagnostic, outside the model).

   What is still open: the sweep has not been run end to end on the migrated
   engine (the pieces are validated: a staged timeline over three arms, the
   capacity ramp with the SLO per level, a peer arm, the drift and wedge
   metrics, the figures from a real staged file), so the first release sweep is
   also its acceptance test. The 5 Gbit/s UDP ladder cell and the loopback
   ceiling remain the two places where a single run cannot order the arms.

7. **The carrier axis and the L3 data path, measured (2026-10-10, unreleased).**
   The hypothesis on the table was "L3 + KCP is better overall, and the
   multiplexer should not cost much". The model answered both, and the answers
   are *no* and *it costs 28 %* — with one exception each way, and with the
   real L3 lever showing up in the same campaign.

   **The carrier is now independent of the mode** (`08e72aa`): a `direct`
   service or claim can ride KCP — one session per channel, no yamux above it —
   where the config used to refuse the pair. The server's KCP listener reads the
   data-channel hello beside the tunnel hello, the client dials the carrier its
   service declared, and the model gained the axis to measure it (`fd4c9aa`):
   arms `l3` / `l3-mux` / `l3-kcp` / `l3-mux-kcp` / `l4-kcp`, the carrier in the
   generated config and in the evidence, and the condition `loss1_rate100` (a
   100 Mbit/s, 20 ms, 1 %-loss leg — the lossy WAN the choice is about).

   What the model measured (`--profile smoke`, two rounds, A/A twin in every
   run, conditions on the **tunnel** leg, tables in
   [docs/benchmarks.md](../docs/benchmarks.md#the-carrier-axis-is-a-path-condition-now)):

   | Condition | control | tcp carrier | kcp carrier |
   |---|---|---|---|
   | clean, `l3` (direct) | 41.8 | 4.17 Gbit/s, 0.855 s/Gbit | 2.19 Gbit/s, 2.554 s/Gbit |
   | clean, `l3-mux` | — | 2.99 Gbit/s, 1.435 | 2.51 Gbit/s, 2.310 |
   | `loss1`, `l4` / `l4-kcp` | 4.43 | 2.51 | 0.40 |
   | `loss1`, `l3` / `l3-kcp` | 4.43 | 2.03 | 0.41 |
   | `loss1_rate100`, bulk | 0.096 | 0.093 (`l4`), 0.089 (`l3`) | 0.059 (`l3-kcp`), **failed 3/3** (`l4-kcp`) |
   | `loss1_rate100`, `rr-16` | 323.2/s | 328.0 (`l4`), 335.3 (`l3`) | **337.8 (`l4-kcp`)**, **338.6 (`l3-kcp`)** |

   Read: the multiplexer costs **28 %** of the bulk throughput and 68 % more CPU
   per byte; KCP costs **48 %** and 3× the CPU per byte *on a clean path*; under
   loss KCP is **five to six times behind TCP** in both architectures; and on a
   rate-limited lossy leg the multiplexed KCP arm does not finish its test at
   all — `KCP session dead link`, which kills the visitor's connection with it.
   The mechanism came out of the carrier's own counters
   (`MOLEHILL_KCP_STATS=1`): **22 % of the datagrams it sent were
   retransmissions**, because with `nc=1` there is no congestion control and the
   pacer's only signal is a PONG that does not arrive within 2.5 s — a
   window-sized burst goes into whatever queue the path has, the standing queue
   delays the acks past the escalating RTO, and the retransmissions enlarge the
   queue until the ARQ declares a live-but-rate-limited peer dead.

   **Both obvious fixes were tried and both are wrong.** `nc=0` (KCP's own
   congestion control) as an A/B against the shipped build on `loss1_rate100`
   measured **0.002 Gbit/s against 0.043** on bulk and 256/s against 344/s on
   `rr-16` — KCP's built-in control collapses the window on a lossy path and
   never recovers. And capping the send window to the path's BDP (2048 → 256
   segments, `set_wndsize`) left bulk where it was (**0.039 against 0.044**) and
   the multiplexed arm still died. The counters say why a knob cannot do it: on
   that leg the sender retransmits **24 % of its output** against a 1 % loss
   rate, so the recovery loop itself is the defect — it needs a controller
   driven by what the path delivers (delivery rate and/or RTT inflation), in the
   adapter, with the `loss1_rate100` A/B as its gate. The engine exposes
   `set_wndsize`/`wait_snd` but not `snd_una`/`rx_srtt`, so such a controller
   starts with two accessors. The one place KCP won is worth keeping in view: on the same leg,
   many short interactions (`rr-16`) were fastest on both KCP arms with the best
   p99 — fast retransmit pays, and it is the bulk path where the missing control
   costs more.

   **The larger finding is about L3 itself.** The same campaigns measured the
   data path against the forwarding path on one host
   ([table](../docs/benchmarks.md#the-l3-data-path-what-limits-it-2026-10-10-this-model)):

   | Arm | `bulk-1`, TUN MTU 1400 | `bulk-n` (8 flows) | `bulk-1`, TUN MTU 8000 |
   |---|---|---|---|
   | `l3` | 4.34 Gbit/s | 3.93 | **8.00** |
   | `l4` | 8.99 | 22.33 | 8.00 |

   Two conclusions, both actionable. **L3 does not scale with flows** (eight
   flows move less than one) — the ceiling is a serialized per-packet path, not
   a window, so more connections through a claim cannot raise it. And **packet
   size is the lever**: an 8000-byte TUN MTU (link MTU to match) took the same
   flow to 8.00 Gbit/s (+84 %) at a **third** of the CPU per byte, matching the
   forwarding path at one flow. That is an operator setting, and
   [deployment.md](../docs/deployment.md#transparent-services) now carries the
   number.

   At that packet size a second measurement says *what* the remaining ceiling
   is — the forwarding path with its pool capped, so that one arm prices one
   carrier connection:

   | Arm (TUN MTU 8000) | `bulk-1` | `bulk-n` (8 flows) |
   |---|---|---|
   | control | 38.672 | 44.805 |
   | `l3` | 7.136 | 5.847 |
   | `l4` (pool ≤ 4) | 8.286 | 21.604 |
   | `l4-mux1` (one tunnel) | 9.819 | 12.646 |
   | `l4-mux8` | 9.058 | 21.955 |

   One carrier connection tops out near 8–10 Gbit/s here (the one-tunnel arm
   says so at one flow *and* at eight streams over that tunnel), and the
   forwarding path passes it only by spreading streams over several tunnels. A
   claim has exactly one channel, so it sits at the per-connection ceiling by
   construction — that is why its `bulk-n` is below its `bulk-1`. Going past it
   is a **design** decision (per-flow sharding: several channels per claim, one
   per inner flow), not a tuning one, and the model cannot price it before it
   exists.

   Open, in the order the measurements argue for them:

   - **A device path that carries more than one packet per syscall** — chosen
     as the next lever (2026-10-10), and **the kernel half is now verified**
     (spike outside the repo, same host):
     - attaching to an operator-created device with `IFF_VNET_HDR` works, and
       so do `TUNSETVNETHDRSZ` (its argument goes **by pointer**) and
       `TUNSETOFFLOAD` (its argument goes **by value** — mixing the two
       conventions returns `EINVAL` for every mask, which cost an hour of the
       spike);
     - `TUN_F_CSUM|TUN_F_TSO4|TUN_F_TSO6` is accepted, so the device advertises
       TSO/GSO;
     - one 54 918-byte **USO** write (`gso_type = UDP_L4`) was delivered as
       **40 datagrams of 1372 B** to a local socket: one syscall, forty packets,
       segmented by the kernel;
     - one 54 440-byte **TSO** super-packet was accepted and crossed a veth as
       *one* 54 KB skb (the virtual link preserves GSO), so segmentation is
       deferred to wherever it is really needed.

     Two more things the same day's experiments settled, both of them reasons
     the header does **not** land on its own:

     - **The offload flag is two-way, and enabling it alone breaks every
       claim.** With `TUN_F_CSUM` on and the virtio header dropped on the floor,
       no visitor could reach a claim at all (measured: both the framing run and
       the readiness probe failed for every round). The reason is the topology's
       own veth: it hands over packets whose transport checksum is still
       partial, the device advertises that it may do so, and a daemon that
       forwards the packet without its flags forwards something the far end can
       only drop. The header's `flags`/`csum_*` fields have to travel with the
       packet — which is the wire change, not a local one.
     - **The header without the offloads is a pure cost.** Attach with
       `IFF_VNET_HDR` only (offloads off, packets complete, everything still
       working) measured **4–5 % below** the released build on `bulk-1`: three
       rounds, the A/A twin beside it, every round below both old arms
       (4.041 against 4.188/4.255 Gbit/s). The header costs a 10-byte copy on
       read and a two-segment `writev` on write, and buys nothing until the
       writes coalesce. So it lands *with* the GSO write, as one change whose
       A/B has a win to show.

     **What is still unverified** is the half the win depends on: whether the
     kernel *coalesces* on the read side. The spike could not answer it — a UDP
     stream arriving on a veth is fragmented, not GRO-able, and the reads came
     back one packet each with the header all zeroes (10 169 reads of 1406 B,
     no `gso_type`) — so the TCP case has to be measured where TCP flows exist:
     in the bench, with the L3 arm at 1400 and at 8000, watching
     `mean_carried_packet_b` (a frame above the MTU is a coalesced read) and
     `syscalls_per_s`. If the read side never coalesces, the win is only the
     inject side's, and the design has to coalesce a run in userspace — which is
     why the two slices below are ordered that way.

     The design that follows, in two slices:

     * **Slice 1, no wire change.** Both TUNs attach with `IFF_VNET_HDR` and
       enable the offloads; the *inject* side groups consecutive packets of one
       flow (same 5-tuple and direction, consecutive TCP sequence numbers or
       equal-size UDP payloads, no SYN/FIN/RST inside the run, DF set) and
       writes the run as one GSO packet, falling back to one write per packet
       whenever the run does not qualify or the device has no offloads. The
       frames on the wire stay one packet each, so nothing needs a version bump
       and an old peer keeps working.
     * **Slice 2, with a wire change.** The virtio metadata travels in the L3
       frame, so a super-packet read from one TUN is carried as one unit and
       injected as one write at the far end (and the reverse direction too).
       This is a protocol change (v6) and is only worth it after slice 1 has
       been measured.

     Measurement plan, all of it on the model as it stands: the L3 arms
     (`l3`, `l3-deep`) at the default 1400-byte TUN MTU and at 8000, on
     `bulk-1`/`bulk-n`/`rr-16` and on `udp-pace` (`bytes_per_syscall` and
     `syscalls_per_s` are the readings that must move — they are device-I/O
     metrics, so an L3 arm is exactly where they are valid), with `l3-deep`'s
     deeper queue as the control for "is it syscalls or queueing". Success is a
     throughput gain the run's own A/A floor can see, at no cost to `rr-16`'s
     latency or the wire ratio.
   - **The datagram size follows the path — landed, measured, kept.** The
     carrier had been pinned at 1400 bytes with a shrink-only adaptation, so
     every jumbo path paid the per-datagram cost 5.7× more often than it had
     to. `Kcp::set_mtu` (was `shrink_mtu`) now follows the caller in both
     directions, the adapter computes the size from the kernel's path-MTU
     answer up to an 8 KiB ceiling (`datagram_for_path`), re-reads it once a
     second, and every inbound buffer is sized from the *ceiling* rather than
     from the engine's default — the spike's first jumbo attempt arrived as a
     retransmit storm because `DGRAM_BUF` was 2048 against 8000-byte segments.
     A/B against the previous build, two rounds an arm, `l3-kcp`, one bulk
     flow: clean jumbo **2.170 → 3.026 Gbit/s (+39 %)** at −28 % CPU per Gbit
     and a better wire ratio; `loss1` jumbo **0.407 → 1.713 (+4.2×)** at −40 %
     CPU; `loss1` on a 1500-byte link **neutral** (0.406 → 0.434), which is the
     safety property — the probe keeps a normal path at the size it carries;
     `rr-16` on `loss1_rate100` +3.8 %.
   - **The dead link was the rule, and it is fixed.** The engine inherited the
     reference's dead-link rule — twenty retransmissions of one segment ends the
     session — which conflates a peer that is gone with one that is slow. On a
     rate-limited path the acknowledgements queue behind the shaper, so a
     segment collects twenty retransmissions while the peer answers everything
     else, and a live session is closed. The rule now needs the count *and* a
     send window that has not moved for five seconds (`KCP_DEAD_GRACE_MS`, with
     `last_progress` set wherever `snd_una` advances). Measured on
     `loss1_rate100` + a jumbo link: the multiplexed arm failed `bulk-1` in
     **every** round before and completes **both** after (0.058–0.059 Gbit/s,
     17 % fewer wire bytes than the direct arm), and the direct arm's CPU per
     byte fell by a fifth. The one cost: a genuinely vanished peer is now
     detected up to five seconds later, which the session-level watchdogs
     (`FORWARD_IDLE_TIMEOUT`) bound anyway.
   - **The collapse was the pacer, and it is fixed.** The trigger turned out to
     be blunt: in a session's lifetime, the *first* cell of a turn runs at full
     speed and *every later* cell runs at a fraction, whatever the scenario
     (`bulk-n,bulk-n` 6.18 → 1.00; `bulk-n,bulk-1` 5.86 → 1.08; `bulk-1,bulk-n`
     7.1 → 2.0). The state was the adaptive pacer's allowance, visible once a
     gauge for it was added: 12 → 9 → 6.75 → 5.06 → 3.8 Gbit/s across the first
     cell's PONG timeouts, held for the rest of the session because the recovery
     is 5 % per four clean PONGs. A PONG that is late because the peer is busy
     sending is not congestion, so `PaceState::on_ping_timeout` now cuts only
     when the send window has not moved since the PING (`Kcp::snd_una`, sampled
     at PING time). Measured after the fix: `bulk-n,bulk-n` **7.79 then 7.67**,
     `bulk-1,bulk-n` **7.19 then 7.44** — no collapse — while `loss1` jumbo
     stays at 1.67–1.71, `rtt100` is 0.169 → 0.182 and `loss5` is unchanged.
     Two detours are recorded rather than hidden: a **window byte budget** (to
     stop the buffers growing 5.7× at a jumbo MTU) fixed nothing and cost the
     lossy leg two thirds of its throughput (0.45 against 1.67 Gbit/s on
     `loss1`), so it was reverted — a lossy path wants the window *wider* than
     the BDP, not closer to it; and a **1 ms ack-batching window** was −6 % to
     −12 % on the clean path and was reverted. What remains open from the
     original finding: nothing — the collapse is gone, and the numbers that
     replaced it are on the benchmarks page.
   - **L3+KCP matches the TCP carrier on a jumbo single flow and now leads it on
     eight (historical note; see the entry above for the fix).** With the segment size following
     the path and the dead link fixed, one bulk flow through an L3 claim at a
     jumbo TUN MTU (8000) and a jumbo link (9000) measures **7.265 Gbit/s
     against the TCP carrier's 7.086** in the same run (A/A twin 6.948, so both
     are inside the noise of each other) at 2.3× the CPU per byte — the
     user-facing claim "L3+KCP can be as fast as L3+TCP" now has a measurement.
     What does *not* hold is the eight-flow cell, and the trigger is
     reproducible and narrow:
     - `--arms l3-kcp --scenarios bulk-n` (alone): **5.9–6.2 Gbit/s** across
       four runs;
     - `--arms l3-kcp --scenarios bulk-1,bulk-n` (a bulk cell first): **1.99 and
       3.54 Gbit/s** in two runs — and in a 4-arm, 3-round campaign, 2.06 in
       every measured round while the TCP carrier beside it read 5.6–5.9;
     - the engine's own counters are *identical* in both cases (server
       retransmits ~15–18 % of its datagrams either way, client `ms_input`
       1.5–1.9 s, `ms_output` per datagram 7.5 µs), and the difference is the
       **bytes per datagram**: 6.2 KB when it is fast, 3.4 KB when it collapses
       — the sender is producing smaller datagrams, not more work per datagram.
     So the next step is to find why a preceding bulk cell makes the carrier
     emit half-full datagrams: the candidates are the hub's batching (it flushes
     "the moment the device runs dry", and eight flows drain the device
     differently from one) and the KCP writer's chunking downstream of it.
     Reproduce with `sudo -n uv run benches/scripts/bench/bench.py run --profile
     smoke --arms l3-kcp --scenarios bulk-1,bulk-n --condition clean
     --link-mtu 9000 --tun-mtu 8000 --rounds 1 --warmup-rounds 0`.
   - **The whole-workload sweep (`dev`, jumbo path, A/A twin) says where this
     stands**: level with the TCP carrier on one bulk flow (7.136 against 7.554
     and a twin at 7.496) and on churn (6 779 against 7 139, twin 7 209),
     **19 % ahead on eight flows** (7.418 against 6.023, twin 6.243), **behind on
     short round trips** (rr-1 10 177/s against 14 167/s, rr-16 30 264/s against
     32 984/s, p99 equal) and **about twice the inner-UDP loss** at every rung of
     the ladder (1.05 % against 0.60 % at 2 Gbit/s). The UDP loss is the one to
     chase next if quality matters more than throughput: it is the hub's
     endpoint channel dropping when the carrier's writer is slower than the
     ingress, and the loss is unrecoverable for a UDP flow.
   - **The long-haul gap is the next real target, and its mechanism is now
     measured.** `rtt100` (100 ms each way, no configured loss): TCP carrier
     0.461 Gbit/s, `l3-kcp` 0.178 — the widest gap left in the model. The
     carrier's counters put 21 % of the sender's datagrams somewhere on the
     floor and 28 % of its output into recovery, split 4 239 RTO against 2 163
     fast-retransmit (so mostly spurious timeouts). **Kept:** RTO headroom of
     `srtt/8` (`KCP_RTO_HEADROOM_DIVISOR`), worth −42 % RTO resends and a wire
     ratio of 1.20 → 1.09 with throughput flat. **Falsified:** pacing the burst
     to the BDP (`window / srtt`) is 35 % *slower* (0.114 against 0.175 Gbit/s,
     three rounds each, ranges disjoint) and does not change the wire ratio —
     the pacer's bucket-and-rate gate does not remove the losses, it only slows
     the sender. So the next attempt has to find where those datagrams actually
     die (the receiving socket's buffer, the veth queue between the namespaces,
     or the ARQ's own flush cadence) rather than throttle the sender: the
     obvious throttles have all been measured now. The diagnostics this needed
     are on the `MOLEHILL_KCP_STATS` line for good: `resends_rto` vs
     `resends_fast`, `rto_ms`/`srtt_ms`, the window state, the reader/spill
     residency and the pacer's allowance.
     Two more results from chasing it, both landed: **the drain parks what the
     pacer or the kernel refuses** instead of dropping it (worth +12 % on
     `loss1`, 1.824 against 1.627 Gbit/s with disjoint ranges, at an identical
     wire ratio) and the park is bounded by half the RTO so the ARQ does not
     duplicate what the pacer is holding. And one **trade left on the table**:
     with parking in place, capping the send rate at `window / srtt` is +21 % on
     `rtt100` (0.204 against 0.169 Gbit/s) but **+14 % wire bytes** there; it is
     measured, documented on the benchmarks page, and deliberately not carried
     until someone decides that trade. A quick follow-up worth one run: whether
     a *larger* pacer bucket (more burst allowed, less queueing delay) keeps the
     throughput and loses the wire cost.
   - **A rate-aware pacer for the KCP carrier** (above) — **attempted
     2026-10-10, measured, reverted.** The design: sample the peer's
     acknowledged progress every 20 ms, convert it to segments per second, and
     set the send window to `rate × srtt × 1.5`, never below 64 segments. Its
     A/B against the shipped build, same arm, two rounds each:
     clean **neutral** (2.174 against 2.188 Gbit/s), `loss1_rate100` **slightly
     ahead** (0.059 against 0.053 Gbit/s, 9 % fewer wire bytes), and `loss1`
     **twelve times worse** (0.033 against 0.411). The reason is the signal, not
     the intent: `snd_una` measures *contiguous* acknowledgement, so it stalls
     on every gap and the window shrinks exactly when loss needs the opposite —
     and a window too small starves fast retransmit, which is driven by the acks
     of *later* segments; with nothing in flight the sender waits out a 30 ms+
     RTO instead. Two things follow for the next attempt: the rate signal must
     come from acks (or from `KCP_SACKS_SENT`/retransmit counters) rather than
     from contiguous progress, and the window needs a loss-aware reserve with a
     hard floor under fast retransmit's needs. The shipped constant window stays
     until that exists.
   - **The churn scenario reports zeros, and only for L4 arms.** Three runs on
     2026-10-10 (`churn-16`, 2/5/10 rounds) produced four rounds with no samples
     at all and three rounds where the readiness probe could not reach the
     exposed port for its full 30 s — every one of them on an L4 arm or its
     twin, never on L3, and the probe's own log for a zero round *does* contain
     latency samples. Two candidate explanations, neither established: the
     architecture (a fresh visitor connection costs L4 a data channel and a
     pair of ephemeral ports that L3 does not spend) or the probe (which reports
     a rate without saying why connections failed). Until the probe records the
     failure reason, no churn number may be quoted — including the tempting
     reading that L3 beat L4 in both runs' means (6366/7131 against 5638/4932).
     The instrument is the thing to fix first; if the architecture is the cause,
     it is a finding worth having.

     **Closed 2026-10-12: it was the instrument, and the mechanism is now
     named.** The surviving probe logs from the zero rounds read
     `Exception in thread Thread-N: … OSError: [Errno 99] Cannot assign
     requested address` from `Worker._connect` — **ephemeral-port
     exhaustion**, not an architecture effect. `churn-16` opens a fresh
     connection per request; the faster arms (which the L4 ones were, at
     thousands of fresh connections a minute per worker against a ~28 k port
     range with 60 s of TIME_WAIT) exhausted the visitor namespace's source
     ports mid-run, and the resulting `OSError` was raised *outside* the
     worker's try/except, so every thread died uncounted: `ok=0 failed=0
     errors=[]`, a rate of zero, and a cell that looks like "the path carried
     nothing" when it means "the visitor could not open any more sockets".
     L3 read lower rates and never crossed the threshold — which is why the
     zeros were L4-only and the L3-vs-L4 comparison was never evidence.
     Fixed in the probe: a failed connect is now a **counted reading**
     (`connect_errors` in the JSON, in the summary line and the cell's
     `probe` evidence), the worker backs off 50 ms and keeps issuing —
     proven by forcing `_connect` to raise (80 attempts, all counted, no
     thread death) and by a clean 49 183-round-trip local run. **Every churn
     number before this fix is still unquotable** (the count did not exist),
     but new runs can distinguish "slow" from "port-starved", and the
     L3-beats-L4 reading is retracted as an instrument artefact.
   - **What the multiplexer's 28 % actually is.** The earlier per-cell model
     measured 6 % of wire and 33 % of CPU per packet for `direct` over
     `multiplex`; this model measures 28 % of throughput and 68 % of CPU per
     Gbit. The two are not the same reading and the difference is worth
     attributing (yamux frame copies vs the pool's stream machinery) before
     anything is changed for it.

**Pre-registered criteria (kept as written, for the record).** Small packets
(≤128 B payload): wire bytes down ≥ 20 %. Mid (512 B–1 KB): ≥ 5 %. Bulk
(1400 B): throughput down ≤ 2 %. The small-packet and the bulk conditions must
both hold; a difference inside the variance counts as *no difference*, and
either failure removes the feature. The small-packet arm failed on the ceiling
alone, so the other arms were not run for the verdict.

## The v0.11.0 release preparation, as it was recorded (archived 2026-10-17)

Moved from [HANDOFF.md](../HANDOFF.md) when v0.11.0 was released; the rules at
the top of this page apply. These records say what the branch's authors
believed at the time; no number here is a measurement of the current code.

### The branch squashes

- **The branch was squashed four times: 187 commits to 13 (2026-10-14), 36 to
  29 (2026-10-15, after the wedge cycle), then 39 to 35 (2026-10-16, before the
  release sweep), then 44 to 42 (2026-10-16, before the re-run sweep — the
  offload cycle grew nine commits; two pairs folded: the musl fix with the
  deployment doc that stated its consequence, and the offload fix with its own
  refactor).** Each commit is one topic, and each was a state that passed
  the gate chain when first committed; every time the tree came out
  byte-identical to the tip it replaced (`git diff` against the backup, empty).
  The pre-squash backup refs and the merged `feat/transparent-l3` branch were
  retired after the v0.11.0 tag (2026-10-17): `main` and the tag are the
  history now.
  - **The third squash is the smallest, and that is the honest shape of the
    history rather than a failure to compress.** It folded three commits that
    were one investigation's instruments into one, the shaper's instrument and
    its queue statement into one, and one docs half-commit into the code commit
    it belonged to. What it did *not* fold is the eight `docs(handoff)` record
    entries: they are interleaved with code commits and each edits the same
    file, so folding them means either reordering (which breaks the later
    patches and resolves as conflicts) or dropping the chain's diffs — and the
    records themselves are append-only history by this repository's own rule
    (HANDOFF-archive.md). Their *content* is in the archive now regardless. A squash changes every SHA, which is why the
  sweep is re-measured rather than carried over: `githooks/pre-tag` checks the
  results file's recorded revision against the commit being tagged, and an
  artifact citing a revision nobody can check out is not provenance.
  - The second squash folded only what was genuinely one topic or genuinely
    superseded: the three fixups that followed on the shaper's instrument, the
    tail-dropping limits, the re-measured release artifacts, and the four
    wrong-turn HANDOFF records — which became one commit whose subject does not
    assert the conclusion they had reached. `433a60e`'s subject claimed the
    wedge *was* bufferbloat; it is reworded to claim only what survived, which
    is that the loss is a queue and the product's own is clear. The bufferbloat
    reading turned out to be right; the attribution is what it could not make.
  - The first squash's re-run was not merely a re-stamp, and the reason is
    worth recording: the first sweep's method record carried
    `engine_hash a08ba5c5cfd439dc`, and the `analysis.py` coverage fix landed
    *after* it, so the new run's was `1771ce182f09d566`. Same numbers' worth of
    code, different engine — which is exactly what the engine hash exists to
    make visible, and exactly why a file measured under the old one could not
    have gated that commit.
  - That re-run's agreement with the one before it is the reading the README
    published: molehill's clean bulk 9.209 → 8.495, frp 6.106 → 6.040, rathole
    28.986 → 25.026, nps 0.135 → 0.134.

### The wedge gate result

- **RESOLVED: the release gate failed on one axis, and the failure was the
  harness, not the tool.** `l3` used to go silent 6 times on the stage schedule
  where L4 never did. The cycle that chased it proposed seven mechanisms and
  refuted every one of them by measurement before the eighth reading held — the
  whole sequence, wrong turns included, is in
  [HANDOFF-archive.md](../HANDOFF-archive.md), "The L3 cycle's investigation
  records". Two harness defects were behind it, both fixed:
  - **The shaped leg's netem queue was left on its implicit 1 000-packet
    default**, which caps a 100 ms leg at 10 000 packets/s against this arm's
    37 600, so the shaper shed 73 % of the return stream while every device
    counter read zero (`/proc/net/dev` cannot see a qdisc's drops). Every shaped
    class states its queue now, and each stage's qdisc drops and standing
    backlog travel in its evidence beside the devices'.
  - **The wedge axis measured gaps between samples**, and on a serial probe a
    gap is the next attempt's own duration; with the threshold at exactly the
    probe's attempt budget, one unanswered attempt was a "silence" by
    construction — two 5.1–5.5 s *successful* answers read as L4 going silent.
    It measures runs of unanswered attempts now, and the attempt budget bounds
    the whole attempt (per-socket-operation it could be spent three times).
  **The gate passes on the sweep that ran at `bfb1ef4`**: 90 measured cells, the
  endpoint invariant, the SLO on the clean stages, drift, the wedge axis with
  **every arm at zero**, and the ramp. The one L3-specific penalty that survives
  is `rtt100`'s p99 (1 426 against 402 ms), and its cost is in the record rather
  than argued: the same stage shows the shaped leg shedding **259 149 packets for
  L3 and none for L4**, because L3 offers ~5× the return packets per second for
  less than half the data (12 KB per acknowledgement against L4's 65, since the
  client's kernel receives the bulk through its TUN in 1 400-byte units where
  L4's server GRO-coalesces it). The lever for that is GSO/TSO on the TUN — a
  feature, and a wire question rather than a flag.

### The pre-release checks outside the chain

- **The v0.11.0 pre-release checks that are not in the chain, all green**: the
  interop matrix (`just interop`, 3 cases — both directions refuse the other's
  dialect and keep serving a peer of their own version, against the released
  v0.10.0 binary) and the L3 acceptance harness (`just l3-accept`, 15
  assertions including the negative policy half). Both were broken by the
  mandatory-Noise change and both were repaired with it; neither would have
  been caught by `just check`.

### The release audit blocker

- **The release audit found a blocker that would have failed the tag, and it is
  fixed** (`2d4cc0f`). The transparent code did not compile for musl: the TUN
  attach passed `TUNSETIFF` typed for glibc's `ioctl` signature, and
  `release.yml` builds `x86_64-unknown-linux-musl` and `aarch64-unknown-linux-musl`
  with `transparent` — the two artifacts the GHCR image is built from — so the
  tag would have failed at the build step. The CI job whose comment claims it
  builds "exactly this target and feature set" had drifted to five sixths of it
  when `transparent` joined `release.yml` alone, so **no musl build had ever
  compiled the L3 code the release ships**; `just container` had the same gap.
  The cast is an identity cast on glibc — the release binary's `.text` is
  byte-identical with and without it — and `githooks/check-docs` now fails any of
  the three copies of that list that is not `Cargo.toml`'s default set.

### The L3-vs-L4 gap and the offload fix

- **The L3-versus-L4 throughput gap is the architecture, not a defect — and
  then it was fixed.** Four TUN syscalls per data packet — the visitor's data
  read and written, plus its acknowledgement read and written, because the
  *client's* kernel terminates the connection — put ~4.6 of the daemons' 7.7
  cores in system time. It is neither a lock nor one saturated stage: over 22
  threads, run ≈ 600 % against wait ≈ 1 %. Three candidate fixes were built or
  measured and refused (a serialized reader, the routing-table mutex, and
  multi-queue TUN readers, which the A/B showed buy nothing and which would
  have stranded every pre-v0.11.0 binary, since a `multi_queue` device refuses
  a non-multi-queue attach).
  **The fourth fix is the one that worked** (this session): the kernel was
  segmenting every packet at the TUN boundary because the device never
  declared the offloads its reader can take. `IFF_VNET_HDR` +
  `TUNSETOFFLOAD(CSUM|TSO4|TSO6|ECN|USO4|USO6)` changes the unit of the whole
  data path from one 1 400-byte packet to one ~64 KiB super-frame — measured
  on a routed forward path, 3.85 GB of bulk TCP: 576 071 reads of 1 500 bytes
  became 59 160 reads averaging 65 212 bytes. The frame travels the lane
  whole (vnet header included, `NEEDS_CSUM` intact), the routing decision is
  one lookup per super-frame, and the wire framing's length prefix moved from
  `u16` to `u32` to carry a whole super-frame. Attach-time compatibility was
  verified on this host: a VNET_HDR attach to a pre-created plain device
  succeeds (unlike the `multi_queue` trap), so no operator recipe changes.
  What did **not** work: `IFF_VNET_HDR` alone (the kernel still segments —
  the declaration is the lever), and the UDP-GSO read side segments even with
  the declaration on this kernel (UDP offload is TX-only here); TCP TSO is
  the win. The probe is in-repo:
  `benches/scripts/l3/tcp_tso_census.py` *(removed since; the path is kept as
  history, not as a link)*
  (method:
  two netns, one routed TUN hop, a userspace shuttle that relays frames
  whole; the UDP control (`gso_probe5.py`, kept out of the repo — it needs a
  UDP_SEGMENT sender and only rules out a UDP-shaped win)).

### The release sweep, as it was recorded

- **RESOLVED: the release sweep is measured.** The published run landed on
  2026-10-17 at `d0f22b9` (the release commit, tree clean, binary
  `871521c51fc4da88`): 90 samples over the five arms (molehill, l3, frp,
  rathole, nps), timeline + capacity, 102 minutes, zero failed samples.
  `just bench-gate` PASSES — the endpoint invariant, the clean-stage SLOs,
  zero wedges on every arm, every arm sustaining the ramp to its own ceiling
  (nps reached 8 this run; its path-limited ceiling has read 1/2/5/8 across
  runs, its own recorded behavior). Four earlier attempts each paid for a
  lesson now recorded here: the first (at `26ebb13`) was green but its tag's
  release build failed on aarch64-musl — `c_char`'s signedness is a target
  property the x86_64-only CI musl job never sees, fixed in `e4afa24`; the
  second lost one cell to a probe timeout while this host was busy with the
  cross builds for that very fix — a self-inflicted measurement contamination
  the gate's coverage rule correctly refused; the third was clean but its
  tag's release run tripped the windows flake in the multiplex pool test,
  fixed in `6222e3c` (the repair loop owns the CI deadline); the fourth tag
  (`9ad3362`) tripped a second aarch64-musl timing flake — the handover lease
  test raced the pool's own 50 ms maintenance tick and had only been winning
  that race on a fast runner, fixed in `7059440` (both tunnels carry a lease,
  and the wait covers the pool size and the handover state). The pre-offload
  record (`1c2dcd9`) reads L3 clean bulk 2.811 → **3.881 Gbit/s** and clean
  interactive p99 2.3 → **0.9 ms**; L4 9.10 → 8.90. **The L3 clean cell is the
  release's least stable number**: the two same-path sweeps before this one
  read 5.950 and 6.014 Gbit/s, the run's own replicate agrees to 0.7 %, and
  the arm's `offered_gbps` tracks the carried number — the staged cell is
  sender/path-state sensitive, not a tool ceiling. Both READMEs and the
  benchmarks postscript state the spread and lean on the paired smoke A/B
  (2.0 → 3.4) for the offload's size. The charts and both READMEs carry these
  numbers, and the L3-vs-L4 reading on them is "the two architectures split
  the workloads" rather than "one trades throughput for latency".

## The L3 cycle's decisions (L1-L18), as shipped (archived 2026-10-17)

Moved from [HANDOFF.md](../HANDOFF.md) when v0.11.0 was released; the cycle is
closed, and the configuration and internals pages own the design as shipped.

**State as of 2026-10-09.** The feature is committed and green
(`45adb6e` the feature, `edffa53` never-encrypted, `b1ce03b` the striping
note): the transparent (L3) client makes itself the owner of a public
`ip:port`, carried as whole IP packets over a TUN device on both ends, with the
wire at **v5** and `just l3-accept` (root-only, outside the check chain)
proving the transparency end to end. Because none of it was released yet, the
configuration surface was free to change — and this cycle changed it.

### Decisions

| # | Decision |
|---|---|
| L1 | L3 is a **run mode**, not a service type: touching a NIC is a process-level capability, so an entry-level key must not be what opens it |
| L2 | The mode is chosen by its own top-level table (`[transparent]`), exactly as `[server]`/`[client]` are; a CLI flag only overrides |
| L3 | `[client]` and `[transparent]` in one file is `Undetermine`: two roles are two processes (capability and restart isolation) |
| L4 | The server gets **no** mode. It is a policy host: one config serves encrypted L4 clients and plaintext L3 ones |
| L5 | `[server.transparent]` **is** the server's switch: absent, a registration is refused by policy *before* any device is looked at, so a client can never be what makes the server reach for `/dev/net/tun` (shipped first in this cycle) |
| L6 | **No** `allow_addresses`: one shared `default_token` is one trust domain, so a global address list cannot discriminate between clients; the address universe is already expressed by the operator's own routing |
| L7 | Noise and L3 are **not** mutually exclusive — the Noise keys simply have no effect on an L3 client. The documented consequence: enabling L3 means that server accepts plaintext connections from it |
| L8 | `allow_ports` keeps gating L3 too: it is documented as the master switch for dynamic registration, and an L3 claim is a registration |
| L9 | A claim's address key stays `remote_bind_addr`, and `proxy` stays in `[transparent.transport]` (the only key there — no encryption key has a home in that table) |
| L10 | Header compression is an **intermediate state**: keep it when the measurement shows benefit, remove it when it does not, against criteria written down *before* the run |
| L11 | No startup INFO for the switch; the plaintext consequence lives in the docs instead |
| L12 | `tunnels` is one quantity in both models — **how many carrier connections this client holds for that carrier**: L4 spends them on a pool that carries unbounded per-visitor streams, L3 hands them to claims as lanes |
| L13 | The data plane's shape is **derived from the service type**, not configured: a forwarding service always multiplexes, a transparent claim never does. `mode` is deleted, and a config that still carries it is refused by name |
| L14 | A claim's lane count is `max(1, floor(tunnels / claims on that carrier))`, and `tunnels` unset means **`DEFAULT_CLAIM_LANES` per claim** (two — the largest value that keeps both the bulk ceiling and the interactive SLO, measured); a budget below the claim count is refused with the number to write |
| L15 | A lane **is** a connection, so reclamation moves **idle lanes only** — at most one per tick, never below one per claim: taking a busy lane would drop that claim's packets while its replacement was dialled anyway |
| L16 | Flow placement is a **per-flow table**, not a hash modulus: assignment happens once, into a *live* slot; established flows never move; entries expire after silence in either direction, so a lane change cannot reorder a flow |
| L17 | `[server.data].max_tunnels_per_client` counts a client's **carrier connections**: a transparent claim's direct lane registers against it, a per-visitor channel (the no-`multiplex` build's shape) does not |
| L18 | The mux×1-versus-direct gap is attributed with the model before it is optimised, and each optimisation lands only if it clears that run's own noise floor. No reorder buffer, no mid-stream framing switch, no compact single-stream mode |

## Closed: the non-x86 CI gap (archived 2026-10-17)

`5e585b7` closed the compile half of the old thread: the two full-set musl
targets are built in CI (x86_64 on `ubuntu-latest`, aarch64 natively on
`ubuntu-24.04-arm`), the three 32-bit `embedded` targets are cross-checked,
and a native aarch64-musl test job runs the release's test command on every
PR. The 32-bit targets are compile-checked only; a qemu test run remains the
optional next step. The old thread text, as it was written:

- **CI still does not test the non-x86 targets the release ships.** The CI
  musl job builds `x86_64-unknown-linux-musl` only; the aarch64/arm/armv7 musl
  legs exist only in `release.yml`, so both aarch64-only failures this release
  hit — `c_char`'s signedness and a timing flake — were first seen by the
  release build. A compile-only `cross build` for aarch64-musl in CI closes
  that class cheaply; a qemu test run would also cover the flakes but is slow
  and itself timing-sensitive, so the compile half is the first step.

---

# The v1.0.0 cycle: the mhd carrier (moved 2026-11-03)

This section is the whole body of `HANDOFF.md` as it stood before the
2026-11-03 consolidation: the v0.11.x release state it opened with, the
carrier-swap and cost-investigation records, every measurement and revert of
the `mhd` cycle, the 1.0.0 release-ritual records, and the v0.11.1-era open
threads. It was moved here verbatim so the live page can be an execution
document again — roughly 6 800 lines of running narrative is not something a
reader can act on, and most of it is either closed or superseded.

The rules at the top of this page apply unchanged: **a record here says what
the branch's authors believed at the time, and no number in it may be quoted as
a measurement of the current code, compared against a newer run, or used to gate
anything.** The live state, the current numbers and the plan are in
[HANDOFF.md](../HANDOFF.md).

What this section is still worth reading for, in order:

- **The negative results.** Each one is a mechanism that was built, measured and
  reverted with its numbers; the table in the live page indexes them, and the
  narrative here is why each was believed and what refuted it.
- **The instrument failures.** Seven separate times in this cycle a *number*
  was read as a *mechanism* because it matched a constant (41 ms, 5.00 s,
  6.4 s, 23 %, 16 concurrent arrivals, 471 pairings, a 52 % bulk delta). Each
  correction is here with the arithmetic that caught it.
- **The measurement-environment records**: the 13 GiB cgroup and its OOM kills,
  the shared host's 1–87 load swings, the visitor namespace's ephemeral-port
  exhaustion, the `sudo` environment drop, the condition leak, the stray-lane
  admission defect.

# HANDOFF: Working State & Future Work

> **State as of 2026-10-19.** **v0.11.1 is released: the tag names `4874f05`,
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
> **v0.11.2 is ready for review on `feat/v0.11.2` (2026-10-19):** the
> branch's manifest carries `version = "0.11.2"`; `main` stays at the released
> 0.11.1 until the PR merges. The cycle consolidates the configuration model
> (one pool per forwarding session, one L3 lane budget, fixed KK Noise in four
> flat layers), adds a global `max_tunnels`, adaptive retry/heartbeat
> defaults, the path-derived UDP policy, protocol v5.2 with dynamic striping,
> the configured/actual status API and the symmetric L3 device/address step.
> `just check` is green. **The release sweep was re-run after the CI fix**
> (19:19–21:04 UTC, 90 samples, five arms, fingerprint `257343fa3fd158d3`;
> `just bench gate` PASS **without** a baseline); the record is
> `benches/records/results-bench-v0.11.2.json` and it is the next baseline.
> The branch is squashed to eight commits, with the benchmark record as a
> docs-only commit on top. No tag exists: the release is a human decision.
>
> **Operator decision (2026-10-19):** the maintainer's deployment stays on
> forwarding (L4) until L3 is stable; the open threads record the gaps that
> hold it back and the `tunnels` naming question.
>
> **This file owns the working state**: what is open, what was decided and why,
> and the release checklist. Per AGENTS.md §3 it is an agent page — user-facing
> facts belong in the docs pages, and anything released belongs in
> CHANGELOG.md. The closed records — incidents, superseded sweeps, measurement
> records, retracted diagnoses, the release-preparation history and this
> cycle's whole investigation — live in
> [HANDOFF-archive.md](../HANDOFF-archive.md), which this page indexes.
>
> Shipped work: [CHANGELOG.md](../CHANGELOG.md). Design:
> [docs/internals.md](../docs/internals.md). Method and how to read the numbers:
> [docs/benchmarks.md](../docs/benchmarks.md).

## Where this stands

**The carrier swap has landed (2026-10-27).** The product now runs `mhd` — the
new engine under `src/transport/mhd/` — for its UDP data plane, and both KCP
files are deleted: `src/mhd.rs` (the engine) and the 4,146-line adapter body
that used to be `src/transport/mhd.rs` (that path is now the new module root).
The pool holds `Arc<dyn PoolLane>`; a YamuxLane (TCP) and an `MhdLane`
(`mhd`) implement it, and the server's `mhd` listener serves each stream a lane
accepts through the same transport-selector + Noise + hello opening a TCP data
channel uses. Noise is per stream; a validation stream at lane establishment
makes the server reserve the lane's `max_tunnels` slot before the pool counts
it.

The swap was not a rename of the adapter: the engine grew the pieces the product
needs and the integration suite found the defects. Fixed here, each with a test
where one was possible:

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

**The cost investigation (2026-10-28) fixed the engine's data path.** The P2
measurement above is the result; what it cost to get there is the record below,
because each of these was a real defect, not a tuning knob:

- the receive buffer was sized from the caller's nominal batch (32 KiB) while
  the kernel coalesces up to 64 KiB of segments per `GRO` run: every run was
  truncated by `recvmsg` and the tail was dropped *silently* — an 8 MiB transfer
  stalled 4 KiB in while the sender re-sent 220 MB. `MSG_TRUNC` now detects it
  and the region is `GRO_BUF`;
- the reader staged the whole contiguous prefix and memmoved the remainder per
  caller-sized slice (a memmove per byte); it now fills the caller's buffer
  directly, and a received range that continues the piece before it is appended
  to it instead of becoming a tree entry per 1365 bytes;
- a packet that fell below the acknowledgement bitmap's 64-number window could
  never be retired by any later ack, so it was re-sent for the connection's
  life. The block now carries a cumulative frontier (`Ack::below`) and retires a
  flight of any width;
- control packets consumed packet numbers but were never retransmitted, so a
  lost one left a permanent hole in that frontier (the lane then stalled with its
  window open). They repeat the last data packet's number and carry
  `FLAG_UNNUMBERED`, so the receiver does not count them;
- a finish sent as an unacknowledged reset could be lost and the peer's reader
  then waited for ever. A finish is now a tracked, empty stream frame at the
  stream's end offset, retransmitted like data;
- data for a stream this end had already retired was rejected as
  `UnknownStream` and therefore never acknowledged; the sender counted ten
  unanswered retransmissions and declared the *lane* dead. Every short-lived
  visitor connection eventually killed the lane the others shared — the bench's
  `iperf3: control socket has closed unexpectedly`. Such data is now dropped and
  its packet acknowledged;
- the record layer's resumed `poll_write` answered with the *old* buffer's
  length: a 32778-byte count for an 8202-byte buffer, which the stripe sender
  recorded and then sliced past the end of (a panic and a dead group);
- the stripe sender rotated a frame to another stream after a `Pending`, on the
  assumption that `Pending` means nothing was taken. A record layer that has
  already encrypted the bytes into a record breaks that assumption, so one frame
  could land on two streams and tear the receiver's framing. A frame now stays
  on the stripe it was offered to.

**Verification so far.** `just check` — both hook layers, i.e. the whole chain the
objective names — is **green on `90fc20b`** and again on the phase-timer commit
(2026-10-29): `cargo fmt --check`, the
secret scan, `cargo machete`, the docs-alignment gate, ruff lint *and* format,
pyright, the bench self-check, both clippy passes (default features and the
minimal `server,client` build), then `cargo audit`, `cargo deny`,
`cargo outdated` and the full serial suite: **twelve test binaries, all green**,
304 lib tests among them. `integration_test` is 22/22 under
`MOLEHILL_DATA_CARRIER=mhd` and 22/22 under `=tcp` with the same tree.
(`/home/dsh/tmp/v1-cost/check2.log`, `exit=0`.)
**`just check` is intermittently red on one timing test.**
`pool_test`'s `a_saturated_pool_still_serves_the_next_visitor` has now failed
twice inside `just check` — once with the host busy from a bench run, once on an
idle one — and passed **six times out of six** standalone on the same two trees,
at 9.2–10.2 s against 133–150 s for the failures. Its failure signature is a pool
that reports `size: 1, count: 2, grows: 0`, i.e. a pool that never attempted to
repair, which is a liveness gap worth its own investigation rather than a load
artefact; the earlier note here blamed load, and the second occurrence falsifies
that. Until it is understood: a red run of *this test alone* is not evidence
about a change, and a green `just check` is what the gate means.
`pool_test` under a *forced* `tcp` still fails the three tests that use the
diagnostic cross-carrier handover hatch (the server never binds UDP when the
client declares TCP); that is a harness/diagnostic interaction, not a data-path
failure, and the forced modes the release gate names are the integration
suite's.

**Still open, in order:**

1. **The cost gate fails on the bench model, and it is the stop condition.**
   Two `screen` runs with `--aa` on this host, 2026-10-28, the same method
   fingerprint (`2bdcdece60a72f0c`), binaries built from `47a0016`:

   - **TCP carrier** (`/home/dsh/tmp/bench-20261028-163041.json`): `l4` clean
     **0.6459 s/Gbit** (11.92 Gbit/s, 7.58 cores); `l4~aa` 0.6529 — the run's
     own floor is **1.1 %**. `l3` 0.2051 s/Gbit (21.10 Gbit/s).
   - **mhd carrier** (`/home/dsh/tmp/bench-20261028-163945.json`): `l4` clean
     **0.9819 s/Gbit** (7.10 Gbit/s, 6.50 cores); `l4~aa` 0.8764 (7.15
     Gbit/s). That is **1.52×** TCP's per-byte cost against a 1.1 % noise
     floor, so `cpu_s_per_gbit(mhd) ≤ TCP` is **not established** — it is
     refuted, by a wide margin.
   - **Two defects remain in the same arm, both reproduced twice:** the `l3`
     arm **times out** (the harness's 106 s client bound, two rounds), and
     `l4` failed one measured round with `iperf3 error: control socket has
     closed unexpectedly`. The warm-up cell completes now (it did not before
     `47a0016`), so the arm is no longer dead — but it is not reliable either.
   - **Re-measured 2026-10-29 in one profile, both carriers, three samples
     each, after slow start:** mhd `l4` clean **0.9645 / 0.8958 / 0.8994**
     (median 0.899) against TCP **0.6424 / 0.6369 / 0.6297** (median 0.637) —
     **1.41×**, still refuted. The liveness fixes did not move the per-byte
     cost, which is what the analysis predicted: the cost is the path's
     per-datagram delivery, not the carrier's bookkeeping.
     (`/home/dsh/tmp/bench-20261029-054214.json` mhd,
     `/home/dsh/tmp/bench-20261029-054422.json` TCP.)
   - **The `cost` scenario hangs on `mhd` at full scale, and only at full
     scale.** I first wrote this down as "the `smoke` profile's `l4` arm fails",
     which was wrong: what actually happens is `--scenarios cost` with the *cost
     scenario's own* params (`scale: 1.0`, six bulk streams) — the profile only
     supplied the round count. At that scale the arm hangs at the visitor's
     connect (successive runs took 246 s, 651 s, 1 375 s and 1 410 s before
     their timeout), with the **last known-good binary** (`47a0016`, built in a
     worktree) exactly as with the current one, while **TCP completes the same
     cells** in the same topology. `screen` — the same scenario at
     `scale: 0.5` — completes `mhd` in 33 s.
     So this is a **load-dependent stall in `mhd`**, the same theme as the L3
     lending failure below, and not a regression from the liveness work: it
     reproduces on the pre-slow-start binary. The `screen` numbers are the
     comparable ones; the full-scale stall is the next measurement to take, and
     it should be taken with the serve path instrumented rather than from the
     bench's connect timeout.
   - **The `l3` timeout is the transparent path under concurrency, and it is
     half fixed.** `just l3-accept` (root, three namespaces) is the focused
     harness, and on mhd it fails where TCP passes. Sixteen concurrent L3
     flows over one lane lost traffic badly: 14 of 16 timed out. The cause of
     the first half was a window leak in the probe path — `on_timeout`'s early
     probe re-sent the flight while keeping it, so the same bytes were counted
     twice and the congestion window closed on any loss (`8f0f728`). Two flows
     now time out instead of fourteen.
     **The rest of it was the congestion window, and that is now fixed.**
     Sixteen concurrent L3 flows of 64-byte round trips ran at **576 round
     trips/s aggregate against 17 398 on TCP**, with the carrier's pump idle
     ninety percent of the time. An 8 MiB *initial* window made the same arm
     pass, which identified the cause rather than guessing at it: the window
     grew additively from the first acknowledgement — congestion avoidance
     from the start — so it opened as a function of *bytes acked*, and a
     workload of small packets needs tens of thousands of acknowledgements to
     reach a window the path could carry in a few round trips.
     The window now opens in slow start (every acknowledged byte buys a byte of
     window) up to a two-megabyte ceiling, latches onto the additive rule at the
     first loss, and is never cut (`6a20a9e`, `0536741`). **Same arm, after:
     2 990 round trips/s — 5.2× — and it passes.** A single flow went from
     1 760/s to 1 794/s, i.e. unchanged, which is the point: the fix was for the
     concurrency collapse, not for latency.

     What the window fix needed to be safe, and why:

     - the ceiling, because the doubling outgrew the peer's socket buffer and
       the path dropped everything long enough for the pool to **reap a live
       lane** (`reaped dead tunnels ... reason="dead"`, seen in a bench arm);
     - a dead lane is now declared on twenty seconds of *silence from the
       peer*, not on ten expired timers: a peer whose buffer is full drops
       every datagram but its keepalives still arrive, which is what tells
       "saturated" from "gone".

     **Still open in this arm: the two lane-lending checks, and they are
     load-dependent.** With sixteen concurrent flows an idle claim's lane moves
     to the busy claim while its flows run, and half of them time out (8/16 ok
     in 6.4 s, against a 1.07 s pass for the same workload without a move).
     At **eight** flows the *whole* acceptance run passes, lending included —
     so the move is correct and the drain is fine; what it does not survive is
     sixteen flows. TCP runs the same two claims and the same sixteen flows and
     passes, which is why this is filed as a carrier-side stall under the move
     rather than a defect in the lending mechanism.
     The next step is to instrument the move window itself — the drain, the
     lane's close, and the re-registration on the busy claim — with the same
     per-phase tracer, at sixteen flows. The hypothesis worth testing first is
     that the move's drain waits on the carrier's write path while the lane is
     already saturated, and that the wait is charged to the flows on the
     *other* lanes.
   - **One theme covers both of the above, and it is the thing to fix next:**
     `mhd` stalls under high concurrency — sixteen L3 flows with a lane move,
     and the cost scenario's six streams at full scale — while TCP carries the
     same loads. Both stalls are load-dependent, both reproduce with a
     pre-slow-start binary, and both sit above the per-packet path (the
     L3 verdict was that the carrier's own pump is idle ninety percent of the
     time while the workload waits). What is *not* yet known is where the wait
     is: the hub's per-lane queues, the serve path's Noise record layer, or the
     block of code the two paths share. That question has one instrumented
     answer and it is the next measurement to take.
   - **Reproduced on loopback, and narrowed to the round trip.** A probe service
     on one lane, with a bulk transfer running on another, over a two-service
     config (`/home/dsh/tmp/cost2/probe.sh`): connect a fresh TCP visitor to the
     probe's exposed port, send four bytes, wait for the echo. Times are
     milliseconds, median and worst:

     | carrier | bulk streams | connect | round trip (median / worst) |
     |---|---|---|---|
     | tcp | 4 | 0.2 / 1.6 | **1.9 / 9.4** |
     | mhd | 1 | 0.2 / 1.4 | 2.2 / 11.3 |
     | mhd | 4 | 0.4 / 3.7 | **42.8 / 1 596** |
     | mhd | 6 | 0.3 / 3.2 | 9.9 / 657 |

     So the TCP *accept* is fine on both carriers (0.2–0.4 ms), and the stall is
     the first data round trip of a new stream: from 2.2 ms with one bulk stream
     to a 1.6-second worst case with four. A second and a half is the shape of a
     timer, not of queueing — the same class of defect as the lost wake-up fixed
     in the first round, but on the stream-open path. The next measurement is
     that path with the phase tracer: `open_stream` → hello → ack, and where the
     handshake's wake-up goes missing while the window is held by bulk streams.
   - **It is the per-stream Noise handshake, and what holds it up is a stream
     nobody retires.** Instrumenting `open_stream` split the 502 ms exactly:
     `open_channel` (which is the Noise KK handshake) **502.3–503.9 ms**, hello
     **4 µs**, ack 0.2–1.7 ms. 502 ms is `INITIAL_RTO` — the sending side of that
     lane never sent data, so it has no round-trip sample, and one lost handshake
     packet costs the whole initial timer.
     Why the packet is lost is the finding that matters: the client's log has
     **39 576 `dropped data for a retired stream`** in one probe run — a peer
     sending megabytes into streams whose reader is gone. A visitor's connection
     ends, the client drops its handle, and `close_stream` half-closes the stream
     (a *finish*), which tells the peer "my write direction is over" and leaves it
     sending. The lane then carries data nobody will read, and a new stream's
     handshake queues behind it.
     **Three fixes were written, measured and reverted** — the honest record is
     that they did not show a win: abort instead of finishing on a dropped handle;
     send control frames before stream data in `poll_transmit` (the reset branch
     was unreachable while any stream had bytes, exactly like the credit frame in
     the first round); repeat a reset three times because it is unacknowledged.
     After them the probe read 6/9/24 probes per run with 4–5 timeouts, against
     8/25/37 with 0–3 before: not a win, and possibly a regression, so they are
     not in the tree. The diagnosis stands, the fix does not exist yet.
     **The tighter experiment was then run, and the fourth attempt failed too.**
     `probe2.sh` — a fixed 25 ms probe cadence, three repeated runs, the drop
     counter as the primary signal — measured the abort-on-drop change against
     the baseline: drops **27 139 / 31 909 / 38 678** against **39 687 / 40 539
     / 56 188** with no timeouts 0/2/2 against 3/3/4. The counter moved by a
     third, which is inside the baseline's own spread (39 687–56 188), and p50
     went 13.2/636.6/43.2 → 70.7/94.1/72.5 ms, i.e. the probe's variance is
     still larger than any effect. Reverted, not landed. **Stopping here on this
     defect** (three-strikes, AGENTS.md §9): the diagnosis is sound, four fix
     attempts produced no measurable win, and the next attempt needs a different
     instrument — a per-phase trace of the stream-open path *with the bulk load
     held constant*, not another protocol change measured through this probe.
   - **Therefore the sequence stops here** — the gate is red and the plan says a
     failed P2 gate stops the phases. What no longer holds is the *reason* it was
     called unreachable: see the correction below. P3b/P3c, P4, P5 and P6 stay
     unstarted, and no cost or tail claim may be made about `mhd`.
   - **Where the gap comes from: the earlier answer was wrong. This is the
     correction (2026-10-29).** The record said the bench's `veth` paths refuse
     `UDP_SEGMENT` with `EINVAL`, that the sender therefore always falls back to
     `sendmmsg`, and that the receiver pays one `recvmsg` per 1400 bytes. **That
     is false, and the probe that produced it was the defect:** `UDP_SEGMENT`'s
     control message carries a **`u16`**, and a four-byte payload is rejected by
     the kernel's own length check with `EINVAL` — which is exactly the error
     the probe reported. With a `u16` payload the same `sendmsg` is accepted:
     - **the product already emits GSO on that path.** Temporary counters in
       `send_run` (reverted; the tree carries none) logged, in one two-second
       transfer over a 1500-MTU `veth` pair at 6.0 Gbit/s, **24 000+ successful
       GSO batches of 44 spans** and no bulk fallback, and both sockets accepted
       `UDP_GRO` (no `refused GRO` line).
     - **GRO pairs with GSO and with nothing else.** Through a *forwarding* hop —
       three namespaces, `net.ipv4.ip_forward=1`, the shape the bench has — one
       GSO super-packet of 32 × 1400 bytes arrives as **one 44 800-byte run**
       with `UDP_GRO` and as 32 datagrams without it; a plain burst of 256
       datagrams is **256 `recvmsg` calls either way**, because separate skbs are
       not coalesced.
     So the per-byte syscall cost on the gate's path is a forty-fourth of the
     datagram count, not one per datagram, and the claim that the gap is "not
     the engine's own code" is withdrawn. What the numbers say now: the same
     binary reads 0.549 s/Gbit on loopback and 0.982 on `veth`, with the same
     1400-byte datagrams — so the path contributes roughly 0.35 s/Gbit and this
     engine's own per-datagram work (parse, stream lookup, copy, ack
     bookkeeping, once per 1400 bytes) roughly 0.55. Kernel TCP pays that work
     once per 64 KiB TSO segment. **The gap is therefore mostly inside this
     engine's per-datagram path** — measurable, attributable and reachable —
     rather than a property of the path that forbids a fix.
   - **Re-measured from scratch before any of the above (2026-10-29, `90fc20b`).**
     The `screen` profile, `--aa`, one carrier per run, the same method
     fingerprint (`2bdcdece60a72f0c`): TCP `l4` **0.6342** s/Gbit (12.25 Gbit/s,
     7.72 cores) with its twin at 0.6341 — a 0.02 % floor; mhd `l4` **0.9013**
     (5.56 / 6.65 / 9.12 Gbit/s across three rounds, 6.0 cores) with its twin at
     0.8827 but rounds of 0.79 / 1.01 / 0.88. The ratio reproduces at **1.42×**,
     and two things beside it are new: the mhd arm's own A/A spread is **±13 %**,
     twenty times TCP's, and its `rtt_p99` in the same cell was 330 / 692 /
     2 358 ms against TCP's 1.8 ms. **The carrier is not yet stable enough for a
     15 % claim on one run**, which bounds what any optimisation can be *shown*
     to do; the phase timers below are what that instability gets explained with.
     (`/home/dsh/tmp/v1-cost/base-tcp.json`, `base-mhd-l4.json`.)
   - **The instrument exists now, and it answers the question (2026-10-29).**
     `MOLEHILL_MHD_STATS=1` was documented and absent (the KCP adapter's text
     survived the swap with no code behind it); it is now implemented in
     `src/transport/mhd/stats.rs` and the two configuration pages describe it.
     `tx_build`/`tx_send` are timed on every pass; `rx_total`, `decode`, `ack`
     and `append` are sampled one datagram in sixteen, so a timestamp pair costs
     the path about one percent of the work it measures.
     One `cost` cell at `screen`'s scale, `MOLEHILL_DATA_CARRIER=mhd`, the
     release binary, the payload carried 30.40 GB (243 Gbit), the cell reading
     `cpu_s_per_gbit` 0.9096 at 6.655 cores (`bench-20261029-075613`):

     | phase | cumulative | per Gbit | share of the carrier |
     |---|---|---|---|
     | sender `tx_build` (566 403 runs, 41.8 µs each) | 23.66 s | 0.097 | 38 % |
     | sender `tx_send` (509 712 GSO syscalls, 27.0 µs each) | 13.76 s | 0.057 | 22 % |
     | receiver `rx_total` (0.838 µs per datagram) | 18.2 s | 0.075 | 29 % |
     | receiver `tx_send` (acks, 10.7 µs each) | 5.47 s | 0.023 | 9 % |
     | everything else (`rx` acks, receiver `tx_build`) | 1.3 s | 0.005 | 2 % |
     | **the carrier's own path** | **62.4 s** | **0.257** | 100 % |

     Total CPU for that cell is `cpu_s_per_gbit × 243 Gbit` ≈ 221 s, so **the four
     timed phases are 28 % of everything this carrier spends**, and they name the
     carrier's framing and receive path at **0.257 s/Gbit**.
     The other 72 % — 0.653 s/Gbit — is not a remainder to wave at: it holds the
     record layer, the `StreamIo` copies between the record layer and the stream
     buffers, the pool's copy loop, and the kernel, and only the last two of those
     are shared with the TCP lane. **The tempting reading — "0.653 is TCP's whole
     0.634, so the gap is exactly the timed phases" — is a coincidence until the
     untimed carrier work is measured**, because it assumes mhd's above-carrier
     cost equals TCP's total, which cannot be true while TCP has a carrier cost of
     its own. Until then the honest claim is: framing and receive cost 0.257 s/Gbit
     in four named phases, and **at least part of the remaining 0.276 gap is
     untimed carrier work** — `StreamIo::poll_read`/`poll_write` and the record
     layer are the two places it can be, and measuring them is the next step.
     Inside `rx_total`, `append` (the copy into the stream's receive buffer) is
     52 %, `ack` 12 %, `decode` 5 %, and 30 % is the rest of the datagram's
     bookkeeping.
   - **The budget closes, and it does not favour this carrier (2026-10-29, same
     day, the record layer and the stream copies now timed).** Two `cost` cells in
     one profile, one carrier each, the same release binary, the switch on:
     mhd `0.8736 s/Gbit` (26.24 GB, 32.36 s, 5.51 cores) against TCP `0.6432`
     (47.6 GB, 32.25 s, 7.53 cores) — **1.36×**. The per-Gbit decomposition, every
     figure measured rather than inferred:

     | component | mhd | TCP | how it was read |
     |---|---|---|---|
     | record layer (`seal` + `open`) | **0.207** | **0.266** | 26.5 µs per 31.8 KB record against 9.7–13.6 µs per 10.8 KB — the same 0.83–0.90 ns per byte, and mhd's bigger records make it *cheaper* |
     | the carrier's own framing, send and receive | **0.257** | — | the four phases of the previous table |
     | the stream handle's two copies (`io_read`, `io_write`) | 0.033 | — | 2.86 s + 3.94 s |
     | everything else (pool, kernel, wakeups, the guest loop) | 0.405 | 0.377 | the residue of each total |
     | **total** | **0.874** | **0.643** | `cpu_s_per_gbit` |

     The residue is a residue, so the honest statement is the difference of two
     measured totals, not a measured 0.405. What makes the table worth trusting is
     that it *closes*: mhd's four measured groups are 98.4 s of its 183 s, and the
     0.231 s/Gbit gap is 0.257 (carrier) + 0.033 (copies) + 0.028 (residue) − 0.059
     (the record layer it wins) = 0.259. Two independent cells, one fingerprint.
   - **Re-measured after a data loss, and the range is the honest number.** Every
     artifact this page cites lived under `~/tmp`, and on 2026-10-29 at 10:09 the
     whole directory was emptied by something outside this repository (the runs'
     work directories with it; nothing here deletes it — `grep` finds no `rmtree`
     in the bench). Evidence therefore lives in `target/evidence/` from now on,
     inside the tree and git-ignored, and the pair was re-taken:
     **TCP `0.6275 s/Gbit` (12.31 Gbit/s, 7.66 cores) against mhd `0.9646`
     (7.27 Gbit/s, 6.98 cores) — 1.54×** (`target/evidence/cost-tcp.json`,
     `cost-mhd.json`). Three same-day mhd cells now read 0.8736, 0.9093 and
     0.9646; the *ratio* moves with them, from 1.36× to 1.54×, which is the
     instability again and the reason every claim below is stated as a range with
     its method rather than as a point. What does not move: the record layer's
     share (mhd 0.21–0.22, TCP 0.26–0.27 s/Gbit) and the carrier's own
     0.25–0.26 s/Gbit, which is the part this project owns.
   - **What that means for P2's gate, in one line.** This carrier's own
     incremental cost is **0.29 s/Gbit**; closing the gap means cutting it by
     about eighty percent, and no amount of per-datagram tuning removes the fact
     that TCP's equivalent work happens inside the kernel's socket layer while
     ours happens in `poll_transmit`. The plan's gate is therefore **refuted with
     a complete account**, not merely unmet — which is the answer the sequence was
     waiting for, and the decision it hands back is the human's.
   - **The carrier's own 0.257, split per packet (2026-10-29, sampled 1 in 16).**
     On the sender, per packet inside `tx_build` (35.6 µs for a 42-packet run):
     stream selection 0.092 µs, framing and the payload copy 0.262 µs, flight
     table and cursor 0.194 µs — 66 % of the build, with the rest the per-packet
     lock, the clock read and the loop. **No phase is big enough to be the
     answer**, which is the same conclusion as the coarse table at finer grain:
     the cost is spread over six small steps, and the only lever that is not a
     micro-optimisation is doing them on the thread that produced the payload.
     That is what the reference implementations do: a QUIC connection is driven
     by the task that writes to it (`quinn-proto`'s `Connection::poll_transmit`
     runs from the application's own poll), while here the writer appends to the
     send buffer and wakes a *different* task, which then reads the payload back
     across a core boundary. The experiment that follows from this is written
     below, not guessed at.
   - **Where a real attempt would still go.** `tx_build` is the largest single
     phase inside the carrier (0.083–0.097): 41.8 µs to frame forty-four
     datagrams is a microsecond each, roughly three times a 1400-byte copy — the
     ack block is re-encoded per packet, the stream range is a map lookup per
     packet, and the run is `Vec::extend`ed packet by packet. Then `rx_total`
     (0.064), where `append` is the piece to look at, then `tx_send` (0.054), which
     is the kernel segmenting a sixty-kilobyte `UDP_SEGMENT` write and is not
     reachable from here without bigger datagrams, which the plan forbids on
     loss-amplification grounds.
   - **A batched receive was tried and is refuted; it is not the gap.** The
     receive side only ever had the GRO path (one run per `recvmsg`), so the
     obvious next move was the `recvmmsg` half the module header describes. Two
     implementations were built and measured: a run-or-batch mode with
     hysteresis, and a batch-only receive with coalescing switched off. Both
     moved data; the first broke the striped integration test (a run read out of
     the wrong buffer — a mode that flips *after* staging a run hands the caller
     zeros), and the second passed every test but measured **worse on both
     paths**: loopback 0.653 s/Gbit against 0.549 with GRO, and the bench's
     `l4` arm **1.10–1.32 s/Gbit against 0.982** (`bench-20261028-191140.json`),
     with the cell taking 63 s instead of 33. A `recvmmsg` whose queue holds one
     datagram pays the whole descriptor setup for one packet, so batching a
     shallow queue costs more than the syscall it saves.
     **Conclusion: the receive syscall is not where the bench's 0.34 s/Gbit
     lives.** That still holds, and the reason it is not there is the correction
     above: GSO and GRO are working, so a pass already carries 44 datagrams in
     one syscall and comes back as one run. Batching a path that is already
     batched can only add work — which is what both implementations measured.
   - **The other question, measured the same day, and it does not go better
     (2026-10-29).** Success criterion 3 asks whether the carrier wins *one* cell
     beyond the run's own noise — a `loss1`/`loss5` throughput cell or a
     multi-flow `rr-*` p99. The `dev` profile's three cells were run at
     `--condition loss1`, one carrier per run, `control` and `l4` and an A/A twin,
     three rounds (`loss1-tcp.json`, `loss1-mhd.json`, fingerprint
     `5735319b28a1bd44`):

     | cell | control | TCP `l4` | mhd `l4` |
     |---|---|---|---|
     | `bulk-1` P1 | 4.41 Gbit/s | 3.80 (3/3) | 3.96 but **1 of 3 failed** |
     | `bulk-n` P8 | 31.2 | **14.93 (3/3)** | **0 of 3 — every attempt failed** |
     | `rr-16` c16 | 614.9/s | **608.7/s** | **541.3/s (−11 %)** |
     | `rr-16` p99 | 246.2 ms | 246.4 | 246.4 (the condition's own floor) |

     The twins bound the noise: TCP's `l4~aa` is within 1.4 % on every cell, and
     mhd's within 1.5 % on `rr-16`, so the 11 % is real. The failures are typed by
     the harness — `client timed out after 25s` and `iperf3 error: unable to
     receive results` — on the eight-stream bulk, three times out of three, while
     TCP carries the same cell next to it. **The carrier does not win a loss cell;
     it fails one TCP completes.**
   - **The 502 ms stall survives the obvious fix, and the floor is why.** The
     opening stream's end is a numbered packet, so its acknowledgement is the
     connection's first round-trip sample: the dialer was made to wait for it,
     bounded at 50 ms, before the lane was returned. Measured with the carrier's
     own new `us=` field on `mhd stream opened and acknowledged`, under the same
     probe: **502 053 and 502 498 µs — unchanged.** Two reasons, and the second is
     the one that matters: no sample arrived inside the wait (a bulk load keeps the
     pump busy), and *even with one* `Recovery::rto` clamps to `MIN_RTO`, which is
     **200 ms** — forty times the round trip a healthy path here reports. Reverted
     and recorded: a fix for this stall has to move the recovery floor, which is a
     change to loss recovery on every path rather than a local repair. The `us=`
     field stays, because it is one clock read per stream open and it is how the
     stall is visible in any run.
   - **Compared against a mature implementation, and we already match it.** The
     obvious question at this point is what a production userspace transport does
     that this one does not, so `quinn-proto` 0.11.9 was read next to this tree
     (`/home/dsh/tmp/ref/quinn-proto-0.11.9`, fetched from crates.io). Three of
     its four cost mechanisms are already here, at the same shape:
     `Connection::poll_transmit(&mut self, now, max_datagrams, buf: &mut Vec<u8>)`
     is called with a **caller-owned, reused buffer** exactly like `Staging`;
     it fills up to `MAX_TRANSMIT_SEGMENTS` datagrams per call for one
     `sendmsg` with `UDP_SEGMENT`, as `send_run` does; and its send side copies
     the payload out of the stream's `Bytes` chunks into that buffer, as
     `encode_stream` does. The second copy is not something a better
     implementation avoids.
     The one place it is genuinely different is the **receive** side: quinn's
     `assembler::Assembler` stores `Bytes` chunks (`insert(&mut self, offset, bytes:
     Bytes, …)`, `bytes.split_to(...)`), so a datagram's payload is reference
     counted, never copied, and handed to the reader as a slice — while
     `RecvBuf::insert` here copies every payload into a fresh `Vec` piece. That is
     `append`, measured at 0.19–0.44 µs per 1400-byte datagram, or **0.02–0.04
     s/Gbit** — real, worth having, and one tenth of the 0.25 s/Gbit the carrier
     owns. Adopting it means the datagram buffer becomes `Bytes` (one allocation
     per received run instead of one `Vec` per datagram) and `wire::decode`
     reports a payload *range* rather than a slice, which is a contained change to
     `udp_batch.rs`, `conn.rs` and `stream.rs`.
   - **And it is under this host's measurement floor.** The zero-copy receive is
     worth 0.02–0.04 s/Gbit against cells whose own A/A twin spreads by **13 %**
     of 0.87–0.96, i.e. ±0.11–0.13 s/Gbit. The improvement is a fifth of the noise:
     it could be landed, but it could not be *shown*, and this page has refused
     four changes for exactly that reason. So it is written down rather than
     built, and it stops being buildable the moment the number it targets is
     smaller than the number that measures it.
   - **The measurement floor is now the problem, and it has a target.** Every
     remaining carrier item is 0.02–0.10 s/Gbit while the same 30 GB cell reads
     0.8736, 0.9093 and 0.9646 across three same-day runs, with per-round
     throughput of 5.56 / 6.65 / 9.12 Gbit/s — a **1.6× swing inside one run**.
     A carrier that is stable would make every item above measurable, and the
     swing itself is a defect a visitor would feel. The next instrument is the
     per-round `mhd_health` pair (`datagrams_out`/`retransmits`) beside the
     per-round throughput, three rounds each of a stable and an unstable cell: if
     the slow rounds retransmit more, the instability is recovery; if they do not,
     it is scheduling.
   - **The swing is not recovery (measured the same day).** The same cell, four
     rounds, `MOLEHILL_POOL_STATS=1` beside `MOLEHILL_MHD_STATS=1`, the per-tunnel
     `mhd_health` pair read at the end of each round
     (`target/evidence/instability.json`):

     | round | s/Gbit | Gbit/s | datagrams out | retransmits | retransmit share |
     |---|---|---|---|---|---|
     | 0 | 0.8901 | 8.99 | 425 876 | 107 | 0.03 % |
     | 1 | 0.9328 | 8.58 | 592 926 | 153 | 0.03 % |
     | 2 | 0.9779 | 8.18 | 577 702 | 100 | 0.02 % |
     | 3 | 0.8038 | 9.95 | 395 542 | 90 | 0.02 % |

     Throughput swings 1.2× and the retransmit share does not move: on a clean cell
     the carrier loses almost nothing in every round, so the swing is **not**
     recovery. What moves with it is cost per byte, in the wrong direction — the
     slow rounds spend *more* CPU per byte than the fast one — which is the
     signature of work that grows when the bytes arrive differently, not of work
     repeated. The next suspect is the receive side's scheduling (the per-pass
     wake-ups and the channel between the dispatcher and the lanes) rather than
     loss recovery, and the same four-round shape measures it.
   - **The runtime width was costing a quarter of the CPU — for both carriers
     (2026-10-29).** The `cost` cell, mhd, four rounds at each width
     (`target/evidence/mhd-workers*.json`, `tcp-w2.json`, `default4-*.json`):

     | worker threads | mhd s/Gbit | TCP s/Gbit | ratio |
     |---|---|---|---|
     | 2 | 0.51 | 0.39 | 1.32× |
     | 3 | 0.60 | — | — |
     | 4 | 0.66 | 0.49 | 1.34× |
     | 6 | 0.81 | — | — |
     | 8 | 0.92 | — | — |
     | 20 (one per core) | 0.93 | 0.64 | 1.45× |

     A worker thread with nothing to run still looks for work, and both daemons
     started one per core. The width is a *multiplicative* win — both carriers get
     roughly a quarter cheaper — so **the ratio does not move** (1.32–1.45×), which
     is the cleanest confirmation yet that the gap is the carrier's own
     per-datagram work rather than a tuning artefact. Throughput moves much less
     than cost: mhd carried 6.8 Gbit/s at two threads and 8.0 at four, against
     12.1 for TCP at either.
     The product now starts `min(4, cores)` workers with `TOKIO_WORKER_THREADS`
     overriding it (`src/main.rs`, `docs/deployment*`, CHANGELOG), because four is
     the widest setting that still ties the TCP carrier's cost.
   - **The pair after the width change, with its own floors (2026-10-29).**
     `screen`, `--aa`, `--arms l4`, three rounds, one carrier per run
     (`target/evidence/final-tcp.json`, `final-mhd.json`):

     | | l4 median | rounds | A/A twin | run's floor |
     |---|---|---|---|---|
     | TCP | **0.4830** | 0.4689–0.4910 | 0.4848 | 0.97 % |
     | mhd | **0.6494** | 0.6393–0.6579 | 0.6791 | 4.35 % |

     **1.34×**, gap **0.166 s/Gbit**, far outside both floors. Against the start of
     the same session (mhd 0.90–0.96, TCP 0.62–0.64, gap ~0.29) both carriers are
     ~25 % cheaper per byte and the carrier's excess has **halved in absolute
     terms** — half of the 0.257 s/Gbit recorded earlier was runtime contention
     rather than carrier work, which is what the width sweep says it had to be.
     The *ratio* is unchanged, so the gate is still red; what changed is that the
     remainder is now small enough to be measured: mhd's floor fell from 13 % to
     4.35 %, which is a better instrument than any of the optimisations it can
     now resolve.
   - **Item (2), the cell that fails under one percent loss: measured, and not
     fixed (2026-10-29).** `bulk-n` under `loss1`, `--arms l4`, six or more rounds
     a run: the TCP carrier passes **12 of 12** samples at 16.7–17.5 Gbit/s, mhd
     passes 2–4 of 8–12 at 9.3–10.4 Gbit/s. It fails in two shapes — a visitor
     that cannot connect at 0.3–0.4 s, and a result exchange that dies at
     17.6–18.9 s after a transfer that ran.
     Four mechanisms were tried, and only one is kept:
     - **Kept: `INITIAL_RTO` 333 ms** (RFC 9002 §6.2.1's `kInitialRto`) instead of
       500. A lane whose first handshake packet is lost waits this timer before it
       can open anything; four lanes dialled under one percent loss measured
       **504 ms** of establishment and read **335.4–336.4 ms** with 333.
     - **Tried and reverted: abort instead of half-close on a dropped handle, and
       a reset ahead of stream data.** The number that recommended it was real —
       `dropped data for a retired stream` went from **68 492** lines in one failed
       round to **0** — but the failure rate did not move (9 of 12 against 4 of 8
       without it), and the drop count flattered the change: a reset that goes
       ahead of queued data discards bytes the visitor still wanted. It was the
       wrong number, and the lesson is that a *count* of discarded work is not a
       measure of a fix.
     - **Tried and reverted: `MIN_RTO` 200 ms → 20 ms.** No change (2 of 12 against
       3 of 12), so the retransmission timer's floor is not what makes the cell
       fail.
     - **Tried and reverted: nothing else yet.** The remaining suspects are
       ordering and queueing at teardown — the control stream's results share a
       lane with eight bulk streams — and the instrument for that is a trace of the
       control stream's own delivery, which does not exist.
     So item (2) stays open, with its rates and its two shapes on the record and
     three candidate mechanisms excluded by measurement. The next attempt should
     instrument the *visitor's* connection — time from "the carrier handed the
     last byte to the forwarder" to "the visitor read it" — because every failure
     so far is the visitor giving up, and nothing in the daemon's own logs says
     why.

   - **The interruptions were OOM, not load, and the cgroup is 13 GiB
     (2026-10-30).** Every "the run died on its own" in this file has a second
     explanation, and it is not the host's load average:

     | reading | value |
     |---|---|
     | `memory.max` | **13 GiB** (not unlimited — an earlier entry in this file wrongly read it as `max`) |
     | `memory.peak` | **13.03 GiB**, i.e. the limit was reached |
     | `memory.events` | `oom_kill 20`, `max 301 233` |

     Twenty kills in this container's lifetime. Two things were feeding it:
     `target/debug/incremental` had grown to **74 GB** across many ~900 MB
     sessions (every feature-set permutation of `cargo clippy` adds one, and
     cargo *loads* them), and **the harness builds its own crates in the same
     cgroup** — `codex_thread_store`, `codex_core_plugins` and friends were
     compiling at 660–680 MB of RSS per `rustc` while a bench run was in flight.
     So "the host spiked" and "my run vanished" have been the same event all
     along, and the process that vanished was often the one holding the bigger
     share.
     - **What to do about it:** the incremental cache was deleted (74 GB); keep
       it from coming back by running builds with `CARGO_INCREMENTAL=0`, prefer
       one `--release` build over many debug-feature permutations, and check
       `ps -eo rss,comm --sort=-rss` before starting a long measurement — if a
       `rustc` for `thread-store`/`core-plugins` is running, that is not this
       repository's build and it is competing for the same 13 GiB.
     - **A symbol-bearing build is a memory event.** Building with
       `CARGO_PROFILE_RELEASE_DEBUG=1` to profile raised `oom_kill` from 21 to
       **23** in one round (a 36 MB binary, and `-C debuginfo` is expensive to
       compile). Profiling is worth it, but not alongside another build, and the
       counter should be read before and after.
     - **Verified after the cleanup (2026-10-30):** four full `just check` runs
       and a dozen bench runs left `oom_kill` at **20** — no new kills — with
       `target/debug` growing by about a gigabyte instead of accumulating another
       incremental session. It then went to **21** during a round that rebuilt
       both `MIN_RTO` binaries and ran a six-round A/B at a fifteen-minute load of
       13, with the harness compiling its own crates alongside: the cleanup
       reduces the pressure, it does not remove the other tenant. Watch the
       counter per run, not once.
     - **It also re-reads part of this file's history:** the `MIN_RTO` attempts
       that "died to host load" (47.9/97.5, 29–104, 3/32/77) were at least partly
       OOM kills of the run's own daemons, which is consistent with cells that
       took 1 561 s and 3 748 s before giving up.

   - **A `sudo` bench run leaves root-owned files behind, and two of them
     break the session (2026-10-30).** `just bench` and `just l3-accept` run
     under `sudo`, and two things they touch every time end up owned by root:
     `.git/index`, which the bench's own `git status` refreshes — fixed with
     `--no-optional-locks` — and files inside
     `~/.cache/molehill-bench/venv`, which `uv` writes when it re-syncs. The
     first makes every later `git` command fail with
     `.git/index: Permission denied`; the second makes `just check` fail in
     `bench-selfcheck` with `Permission denied` on `uv_cache.json`. Both are
     repaired with one `sudo chown -R dsh:dsh` over the path named in the error,
     and neither is a repository fault.

   - **Both carriers now pass that cell, and the price is visible in the same
     numbers (2026-10-30).** The TCP twin of `bulk-n` at `loss1`, three rounds
     with its own A/A twin, on the same host twenty minutes later:

     | carrier | `throughput_gbps` | same build again | `cpu_s_per_gbit` |
     |---|---|---|---|
     | `mhd` | 9.47 [9.02..10.41] | 9.91 [5.57..10.58] | 0.6431 / 0.6542 |
     | `tcp` | **16.14** [11.59..16.62] | 15.89 [8.38..16.21] | **0.4666 / 0.4738** |
     | both | 8 of 8 and 14 of 14 samples passed | | |

     So the cell's failure is gone for both carriers and what is left is a
     *rate*: **mhd carries 60 % of what TCP does under one percent loss**
     (9.5–9.9 against 15.9–16.1 Gbit/s), and costs **1.37×** per byte
     (0.643–0.654 against 0.467–0.474). Both A/A pairs agree to within 1.7 %, so
     the ratio is far outside either run's scatter even though the two runs are
     not one campaign — state it as a cross-run comparison, which is what it is.
     That 1.37× is the same gap item (1) has been chasing (1.34× committed), now
     measured at the condition that used to fail outright.
   - **The other `loss1` cells are clean too   - **The other `loss1` cells are clean too (2026-10-30, load 5.5).**
     `bulk-1`, `bulk-pair`, `rr-1` and `rr-16` at `loss1`, two rounds each with
     the A/A twin: **24 of 24 samples passed**, both arms 12 of 12.

     | cell | `throughput_gbps` (arm) | same build again | `cpu_s_per_gbit` |
     |---|---|---|---|
     | `bulk-1` | 3.97 [3.92..4.02] | 3.67 [3.65..3.69] | 0.584 / 0.570 |
     | `bulk-pair` | 7.14 [7.09..7.19] | 6.92 [6.90..6.94] | 0.617 / 0.619 |

     So the whole `loss1` condition is measurable again, on a host at load 5.5 —
     which is the other half of what this item asked for ("re-measure the loss1
     cells"), and the first time it has been true in this file's history.
   - **Item (2) is closed: the cell passes every sample   - **Item (2) is closed: the cell passes every sample (2026-10-30, load
     2.6 / 4.0 / 4.9).** `bulk-n` at `loss1`, six rounds, both builds fresh:

     | arm | result |
     |---|---|
     | `l4` | **7 / 7** |
     | `l4~aa` | **7 / 7** |

     **14 of 14**, with no failure of either shape. Two fixes got there and both
     matter:
     - **The product fix** was the window leak (below): the result-exchange shape
       went from 1 of 7 to 6 of 7 in its own A/B.
     - **The measurement fix** was the readiness gap: the run waited on the arm's
       declared endpoint — the **echo** port — while an arm registers **five**
       services in sequence, and a scenario that dials the *iperf* port could
       start before that listener joined. The visitor then got a reset in **20 ms**
       from a tool a hair from ready, with the backend listening and never
       accepting (its own log says `Server listening` and nothing else). The
       workload now waits on the port it is about to dial, which is only safe
       because the sink serves its whole lifetime instead of one test — with
       `-1`, a single readiness connection made every sample fail `control socket
       has closed unexpectedly` (0 of 14, measured the round before).
   - **Item (2): the cell now passes 6 of 7, and the fix was a window leak   - **Item (2): the cell now passes 6 of 7, and the fix was a window leak
     (2026-10-30).** Three earlier runs of this cell — 3 of 14, then 1 of 14 —
     were **all taken on a stale binary**: the results files say
     `provenance.binaries[0].stale: true`, because the binary in
     `target/release/` was from `1fbbd63` while HEAD had moved four commits on.
     The model recorded the field and it says so, which is the §10 rule doing
     its job; the paragraphs below stay as **context**, not evidence, and the
     numbers that count are the ones from the fresh build.
     - **Measured, with the run's own control.** `bulk-n` at `loss1`, six rounds
       per arm, `--aa` beside an A/B of two builds, host load 1.6 (one minute),
       both binaries `stale: false`:

       | arm | build | passed |
       |---|---|---|
       | `l4` | `2c1d83a`, before the fix | **1 / 7** (5 × no results, 2 × no connect) |
       | `l4~aa` | the same build again | **1 / 7** (5 × no results, 1 × no connect) |
       | `l4~b` | `d8eff14`, with the fix | **6 / 7** (1 × no connect) |

       The twin agrees with its own arm sample for sample, so the arms are not
       drifting, and the *result exchange* shape — the dominant one — is gone
       from the fixed arm entirely.
     - **The seventh sample is unexplained again, and one "harness fault"
       reading was wrong.** Its `stderr` says `Connection refused` with
       `wall_s: 0.02` and `connected: []` — an immediate reset, not the 0.3–0.4 s
       timer stall an older entry blamed, and with no connection ever made. The
       sink's log beside it was **zero bytes**, which looked like proof the
       backend never started; it is not. iperf3's stdout is block-buffered into a
       file, so a perfectly healthy sink writes nothing until its buffer fills.
       A readiness check built on that text failed **every one** of the next
       A/B's samples (`the iperf3 sink never started`, 24 of 24), which is what
       exposed the misreading. `Sink::ready` now asks only the two things it can
       know — our own process is alive, and the kernel reports the port
       listening — and the sink runs under `stdbuf -oL` so its log is usable as
       evidence the next time. Which leaves the seventh sample where it was:
       twenty milliseconds with no connection made says the visitor's SYN met no
       listener, and the probe that answers it is the *subject's* listener
       lifecycle, not the carrier's.
     - **What the defect was.** The credit a peer is granted follows
       consumption, and `Conn::read` was the only place `read` advanced. Two
       sites discarded received bytes without counting them: a frame arriving
       for a stream already retired, and `settle` removing a stream that ended
       with unread bytes. So every short-lived stream narrowed the lane by its
       unread bytes for as long as the connection lived — the window never
       reopened, and a lane carrying many short connections ends up
       `credit_blocked` with every reader up to date. Fixed by
       `release_unread`/`advance_read`. Which is also why the earlier "3 of 14"
       looked like a design limit: it was a leak that had already eaten most of
       the window by the second round.
     - **What the earlier captures still tell us, at the level of code that has
       not changed since.** The server's `mhd stalled` line fires with
       `credit_blocked=true` (21 of 34 samples in one round), `unsent_ms` 200 ms
       to 2 209 ms, the last one 19 ms after iperf3 gave up; the transfer before
       it is healthy at **10.4 Gbit/s** on 8 streams; the first four stream opens
       cost **335 ms** each (`INITIAL_RTO` plus one lost packet at 1 % loss)
       against 1.0–1.5 ms for every open after them. Those lines describe
       `conn.rs` and `pump.rs` as they still are, but the runs they came from do
       not satisfy §10, so they are leads, not measurements.
     - **Re-verified, and the remaining shape is the tool's listener, not the
       carrier (2026-10-30, load 0.57).** Six more rounds on a fresh build
       (`stale: false`): **5 of 7** on the arm and **7 of 7** on its A/A twin —
       **12 of 14**, and both failures are the `unable to connect to server`
       shape rather than the result-exchange one. With `stdbuf -oL` now on the
       sink, the artifacts for those two samples are readable and they say the
       backend was **not** the problem: its log carries `Server listening on
       2402 (test #1)` and it never accepted a connection, while the visitor's
       `meta.json` records `wall_s: 0.02` and `exit 1`. Twenty milliseconds and
       no connection made means nothing was listening on the address the arm
       dials — the *tool's* exposed port — at that instant, moments after
       `wait_target` had found it up.
     - **The readiness probe's gap, and what happened when it was closed
       (2026-10-30).** The run's readiness step probes the arm's declared
       endpoint, which is the **echo** port for every arm — so a scenario that
       measures the *iperf* port starts against a listener nothing had confirmed,
       which is a real gap in the model's own rule that an arm is ready when the
       workload's first packet would succeed.
     - **Closing it turned 12 of 14 into 0 of 14, and the reason is worth
       keeping.** Probing the iperf port with an ordinary connect made every
       sample fail with `iperf3 error: control socket has closed unexpectedly`:
       the sink runs as `iperf3 -s -1`, which serves **exactly one test**, and the
       probe *is* a test — it consumes the sink and the real client then finds
       nothing. Reverted. If the gap is closed later it must be closed by making
       the sink multi-test for its lifetime (it is already killed per sample) or
       by a check that does not complete a connection.
     - **And the failed experiment answers the question anyway.** The probe's
       connection was accepted and forwarded to the sink — that is what consumed
       it — so the **tool's iperf listener is up whenever a sample runs**. The
       twenty-millisecond `Connection refused` is therefore *not* a missing
       listener on the tool's side: it is a refusal delivered back through the
       tunnel, so the backend refused, or the tool closed the forwarded
       connection.
     - **The single-test sink is not it either (2026-10-30, load 0.5).** Removing
       `-1` from the sink so a stray connect could not consume it read
       **6 of 7** on the arm and **7 of 7** on its A/A twin — **13 of 14**, with
       the same one `unable to connect` shape. That is within noise of the
       12 of 14 with `-1`, so the flag was reverted: it is a documented safety
       property (a sink that exits on its own cannot linger across samples) and
       nothing measured here argues against it.
     - **What is left for that last sample:** the refusal arrives through the
       tunnel in twenty milliseconds from a live tool listener to a live backend
       listener, so the forward attempt itself is where to look — the server's
       data-channel pairing for a visitor it has just accepted.

   - **The width change does not touch the transparent path.** `just l3-accept`
     (root, three namespaces, sixteen checks) reads the same at four workers as at
     twenty: thirteen pass, and the two that fail are the known sixteen-flow
     lending pair (`the busy claim lost traffic while a lane was lent`,
     `lending-off either moved a lane or lost the workload`) — the same two, in the
     same order, on both widths. The other thirteen include the 16-flow
     byte-exactness check, so the change is not hiding behind a green summary.
   - **The phase table at the new default, and why item (1) ends here
     (2026-10-29).** One instrumented cell at four workers
     (`target/evidence/phases-w4.json`, `phases-w4b.json`), 246.7 Gbit carried,
     158 CPU-seconds in total:

     | phase | seconds | s/Gbit | share of all CPU |
     |---|---|---|---|
     | record layer `seal` (sender) | 21.58 | 0.0875 | 13.7 % |
     | record layer `open` (receiver) | 20.85 | 0.0845 | 13.2 % |
     | `tx_build` (sender) | 17.53 | 0.0711 | 11.1 % |
     | `rx_total` (receiver) | 13.47 | 0.0546 | 8.5 % |
     | `tx_send` (sender) | 10.35 | 0.0420 | 6.6 % |
     | `io_write` / `tx_send` (acks) / `io_read` | 10.35 | 0.0421 | 6.6 % |
     | **measured total** | **95.10** | **0.3855** | **60.2 %** |

     The record layer is the largest single line and it is **cheaper than TCP's**
     (0.172 against 0.264 s/Gbit, because 31.8 KB records amortise better than
     10.8 KB ones). What is left is 0.214 s/Gbit of carrier work spread over five
     phases of 0.012–0.071 each.
     Sampled per packet, `tx_build`'s 0.91 µs turn is stream selection 0.054,
     framing and copy 0.342, flight table 0.164, and **0.352 for the connection
     lock plus `poll_transmit`'s preamble** — and no single one of those is worth
     more than ~3 % of the cell. Batching the lock over eight packets would save
     ~0.22 µs of the 0.91 and land at 2.7–3.2 %; the clock read is 3 %; the two
     payload copies are load-bearing (the send buffer must hold the bytes for ARQ,
     and GSO needs one contiguous run, so neither copy can go). **Every remaining
     item is under the 4.35 % floor this run can resolve**, and the one change
     big enough to clear it is architectural — one task owning a connection's
     socket and its stream buffers, so the payload is never read back across a
     core — which is a redesign, not an optimisation of this one.
     So item (1) ends here, with the numbers that say so, and the work moves to
     the failure that costs more than 3 %: an eight-stream bulk cell that mhd
     cannot carry under one percent loss.
   - **One diagnostic kept**: a lane that decides its peer is gone now logs the
     silence age at `DEBUG` (`id`, `silent_ms`). It exists because a *client-side*
     pool reaping its own lanes is what turns an intermittent 5 s stall into a
     half-empty pool (`reaped dead tunnels reason="dead" from=4 to=2`, once in ten
     cells), and the age is the evidence that separates "the peer vanished" from
     "we never heard it at all". Twelve server-side reaps of `silent_ms=20009`
     were observed in four clean cells — retired lanes ageing out, harmless — and
     no client-side one reproduced on demand since.
     **What that says about the gate**: the difference between this carrier and a
     mature one is not a missing mechanism, it is where the work happens — the
     kernel's socket layer amortises a TCP stream's per-byte cost over a
     `sk_buff` it owns, and a userspace carrier pays per datagram for the same
     bytes. Quoting a reference implementation cannot change that; it can only
     shave the copies, which is what the item above is.
   - **The decision this leaves for the human** (the plan names it): ship
     `mhd` as a loss-tail-only carrier with an honest "costs ~1.5× TCP on a
     clean path, wins on lossy multi-flow tails" claim, or stop the carrier
     and delete it. Nothing in this branch is released, so both remain open.
     The correction above changes what the honest claim would have to say — the
     gap is ours to close, not the path's to forbid — but it does not change the
     fact that today's numbers are 1.41× TCP.
   - The local single-host proxy that guided the work (one forwarded TCP
     stream through an iperf3 pair, `cpu-split.sh` outside the tree) reads
     mhd 5.98 Gbit/s at 0.549 s/Gbit against TCP 4.91 at 0.462 — the same
     ordering, a smaller gap. The bench's namespaced topology amplifies the
     per-datagram cost, whichever half of the path it is charged to.
   - **Item (3): the stalled flows stall at their first reply (2026-10-29).**
     Three more instruments, each answering one question:

     | question | instrument | answer |
     |---|---|---|
     | does the kernel drop these packets? | per-interface `rx_drop`/`tx_drop`/errs in all three namespaces, printed after the arm | **one packet** across the whole arm (`l3srv0 tx_drop=1`) |
     | where does a stalled flow stop? | the visitor now reports its progress (`timed out after k/200 round trips`) | **`0/200`**: it connected, read the banner, and the first reply never came |
     | is the peer's credit what blocks it? | `credit_blocked` on the `mhd stalled` line | **false** in every sample; the only wait is 200–232 ms of flight = `MIN_RTO` |

     So a flow's request goes out, its reply never arrives, and nothing in either
     daemon nor in the kernel accounts for it. The cliff is sharp and reproducible:

     | lanes for the busy claim | flows per lane | visitor |
     |---|---|---|
     | 4 | 4 | 16/16 in 0.09–1.9 s |
     | 2 | 8 | 5/16, 13/16, 15/16 — the rest stall 6 s |

     and the same run can have both arms, so it is a property of the lane's flow
     count, not of the run.
   - **What that re-opens: the "the carrier is unstable" reading.** Earlier in this
     log the mhd arm's own A/A spread (13 % in one run, 21 % across another's
     rounds) was read as the carrier being unstable, against TCP's 0.97 %. With
     the host swinging between 1 and 87, part of that is the host drifting between
     the arms of a run, and the *interleaving* the model uses (`--aa` twins, and
     the A/B round order) is the only thing that separates the two. The claim is
     therefore **doubtful, not established**: what survives is that the runtime
     width change took the same arm's floor from 13 % to 4.35 % on a quiet host,
     which is a real improvement; what does not survive is the inference that the
     carrier itself was the unstable part.
   - **The measurement host is shared, and `/proc/loadavg` is its, not ours
     (2026-10-29).** The container is not isolated: the load average it reads is
     the *host's*, and the host swung between **1 and 87** during one afternoon
     (28 → 15 → 7 → 3.6 → 44 inside twenty minutes). Every bench run taken in a
     peak failed, and not subtly: `ip netns exec` alone outran the harness's own
     five-second preflight, and `pool_test`'s timing test failed in three of four
     `just check` runs and passed 11/11 plus 1/1 standalone on the same tree.
     **So a run must record the load it was taken at, and a run above a few is not
     evidence** — the model's `--aa` floor is the mechanism that was supposed to
     catch this, and it only catches it when the drift is inside the run rather
     than over the whole of it.
   - **What the next calm window measured, and why the floor is still 200 ms
     (2026-10-29).** One clean sample got through before the host spiked again:
     `cpu_s_per_gbit` **0.6723** at 8.97 Gbit/s with `MIN_RTO` at 20 ms, against
     the committed baseline's median **0.6494** (0.6393–0.6579). So the change that
     buys the transparent path **4.4×** of latency costs something on the clean
     bulk path — a retransmission for every ack that arrives later than 20 ms — and
     one sample cannot say how much. Reverted again, and the trade is now written
     where the decision is: `recovery.rs` carries both numbers.
     Which is also why the bench now records the **host load average** in every
     run's `meta` (`bench/src/bench/hostinfo.py`, `instruments.py`, and a sentence
     on both benchmarks pages): three cost cells in a row were taken at loads of
     44, 57 and 49 and none of them was evidence, and a reader of a results file
     has no way to know that today.
   - **The benchmarks pages describe the carrier that exists now
     (2026-10-30).** Both pages still carried a ~275-line section measuring the
     **KCP** carrier this release deletes, plus the switch value
     `MOLEHILL_DATA_CARRIER=kcp` — a value the code now warns about and ignores —
     and the configuration row `[client.data.tcp|kcp].tunnels`. All of it is
     replaced: the carrier axis is stated as a *path condition* (a clean path
     carries mhd, `--condition udp_blocked` carries the fallback), the two
     diagnostic switches are named with what they do, and the KCP-era figures are
     pointed at `benches/records/` as published history with the reason they are
     not a baseline. Both languages, same 13 sections each, and the docs gate is
     green.
     - **What remains of that debt:** the *other* tables on those pages still
       quote figures from the model this one replaced (the per-decision table's
       throughput and RSS numbers, for instance). They are not KCP claims — they
       are old-method numbers — and they need a sweep measured with the current
       model, which is a release-ritual job rather than a correction.
   - **Which copy can actually go, and why it is not a phase fix (2026-10-30).**
     Walking the four copy sites against what each layer can see:

     | copy | site | eliminable? |
     |---|---|---|
     | caller → send buffer | `io_write` | **no** — the caller's slice is only valid during `poll_write` |
     | send buffer → GSO run | `tx_encode` | **no** — `UDP_SEGMENT` needs the segments contiguous |
     | batch → receive buffer | `append` | **yes**, if the batch is owned per read |
     | receive buffer → caller | `io_read` | **no** — `poll_read` fills the caller's slice |

     So exactly one copy can go, it is worth ~4.4 % of total CPU, and the *ratio*
     would move from 1.39 to about 1.33 — a real narrowing that still does not
     reach the objective's `≤ TCP`.
     - **What it costs to get it:** the datagram contract becomes owned rather
       than borrowed — `RecvBatch::recv` allocating a `BytesMut` per read and
       freezing it, the `on_datagram` closures (`FnMut(SocketAddr, &[u8])`, four
       call sites), `Conn::on_datagram`, `apply_datagram` and
       `RecvBuf::insert`/`pieces` all moving to `Bytes`, plus the GRO split
       yielding slices of the run. That is the reassembly path, the most
       correctness-sensitive code in the carrier, and it is four files of
       signature changes rather than one phase.
     - **And even that one is not profitably removable, on arithmetic.** An owned
       datagram needs a buffer that outlives the read, so the region becomes
       per-read instead of reused. The safe way to get one is `vec![0u8; n]` —
       `recvmsg` needs *initialised* memory (`IoSliceMut` cannot point at
       uninitialised bytes, and the safe uninitialised route, `BorrowedCursor`,
       only serves `Read::read_buf`, not `recvmsg`). Zeroing a whole GRO run is
       ~55 KB per read, i.e. **~1.4 KB of memset per datagram, ≈0.14 µs** at
       memory bandwidth — against the **~0.3 µs** the copy costs. The change buys
       about half of what it was supposed to, which lands *below* the 4.35 %
       floor. Escaping the memset means new `unsafe` in a module that does not
       have it, and the lint policy wants a waiver argued for, not added late.
     - **Which is why it was not attempted.** Against a 100-commit branch that must
       stay shippable, a subtle reassembly regression costs far more than 4.4 %,
       and the prize does not reach the criterion anyway. **Item (1) therefore
       ends this objective unfinished and fully characterised**: the gap is
       user-space (kernel already 1.04×), the AEAD is optimal, the copies are the
       only removable item and only one of them is removable, and the change that
       would take it is a contract rewrite across the receive path.
   - **The copy is the second-largest item, and it is `rep movsb` (2026-10-30).**
     The same system-wide profile puts **5.01 % of every sample inside a single
     libc address**, and disassembling it confirms what it is:
     `162b87: f3 a4  rep movsb` — glibc's `memcpy`. With the daemon at ~25 % of
     the profile that is on the order of a fifth of its time in copying, which
     makes the copies the biggest thing after the AEAD and the only item left
     that a code change could remove.
     - The three following libc addresses (1.45 %, 1.04 %) are the same routine's
       other entry points, so the family is larger than the single symbol.
     - **Which copy, exactly, is still unattributed.** The callchains resolve to
       addresses (`perf report` cannot name libc's internals without debug
       symbols, and `-p` on the daemons sampled almost only kernel addresses), so
       "5 % is mhd's own copies" is *not* established — some of it belongs to
       iperf3 and the python probes in the same profile. The four sites that could
       be it are already metered: `append` (batch into the receive buffer),
       `io_read` (receive buffer out to the caller), `io_write` (caller into the
       send buffer) and `tx_encode` (send buffer into the GSO run).
     - **The arithmetic that makes this actionable:** removing one of the two
       copies on the receive side is worth ~0.3 µs of a 5.2 µs per-datagram
       user-space budget, i.e. ~6 % of user time or ~4.4 % of total CPU against a
       4.35 % floor. It is *at* the boundary, not comfortably past it — which is
       the honest reason it was not attempted with the rounds left, and the reason
       the next attempt should remove two copies at once (receive *and* send) so
       the effect is unambiguous.
   - **The ratio at HEAD, measured with its floors (2026-10-30).** Six rounds per
     arm with the A/A twin, one cell per carrier:

     | carrier | `cpu_s_per_gbit` | twin | A/A diff | floor | host load |
     |---|---|---|---|---|---|
     | mhd | 0.6570 [0.6348..0.7062] | 0.6470 | **0.16 %** | 7.34 % | 2.3 |
     | tcp | 0.4568 [0.4376..0.5096] | 0.4815 | 5.59 % | 11.59 % | 6.7 |

     So mhd 0.652 against TCP 0.469 is **1.39×**, and the floors are 7.3 % and
     11.6 % — the host was not quiet enough for better, so the *magnitude* of the
     gap is only good to about ±0.18. It is consistent with the committed 1.34×
     and with the 1.37× measured under `loss1`, and the ratio has not moved: the
     credit-leak fix changed whether the cell passes, not what a byte costs.
   - **A profiler exists after all, and the profile confirms the shape   - **A profiler exists after all, and the profile confirms the shape
     (2026-10-30).** `perf` was not installed, but `apt-get install linux-perf`
     works and the container has `CAP_SYS_ADMIN` (which `perfmon_capable()`
     accepts even at `perf_event_paranoid=2`). Kernel symbols stay restricted, so
     a profile of the *release* binary shows only addresses — build one with
     `CARGO_PROFILE_RELEASE_STRIP=false CARGO_PROFILE_RELEASE_DEBUG=1 cargo build
     --release` and pass it with `--binary`, and user symbols resolve at full
     optimisation. This is the method the item-(1) work was missing.

     System-wide sampling at 1 999 Hz for eight seconds of a `cost` cell
     (`/tmp/sym.data`, 174 804 samples), restricted to the daemon's binary:

     | symbol | share of all samples |
     |---|---|
     | `ring_core_…_chacha20_poly1305_seal_avx2` | **8.08 %** |
     | `ring_core_…_chacha20_poly1305_open_avx2` | **7.87 %** |
     | `mhd::conn::Conn::on_datagram` | 1.38 % |
     | `mhd::pump::flush` (closure) | 1.06 % |

     **Nothing else reaches one percent.** The two AEAD symbols are ~16 % of the
     whole system's cycles while the daemon is ~25 % of it, so the record layer is
     ~26 % of the daemon's own time — the same share the committed budget gives it
     — and the remaining three quarters are spread across hundreds of sub-1 %
     sites in the per-packet path.
     - **What that means for item (1):** there is **no hotspot to fix**. The one
       large item is the AEAD, and it is already the fastest implementation
       available (AVX2, from `ring`), so it is not a lever. What is left is
       diffuse per-byte work — copies, framing, locks — which is exactly what an
       architectural reduction in copies would remove, and exactly why no bounded
       change has moved the ratio: this file has now measured and reverted the two
       candidates (lock consolidation, and the syscall half) and the profile
       explains why both were flat.
     - **Honest bound on the claim:** the percentages are of the *whole system*
       profile, not of the daemon alone, because `perf report --comms` does not
       re-base them. The daemon's share (25 %) and the phase table's independent
       26 % agree, which is why the ratio is stated as ~26 % rather than read off
       the profile directly.
   - **Item (1)'s gap is *all* user space, and that rules out a whole class of   - **Item (1)'s gap is *all* user space, and that rules out a whole class of
     fixes (2026-10-30).** `cpu_s_per_gbit` is `utime + stime`, and the sum cannot
     say which half to attack — so the instruments now record the split
     (`cpu_user_s` / `cpu_sys_s` in a sample's evidence, from
     `/proc/<pid>/stat`). One `cost` cell per carrier, same host, back to back:

     | carrier | role | user | kernel | kernel share | `cpu_s_per_gbit` |
     |---|---|---|---|---|---|
     | mhd | client | 67.37 s | 28.44 s | 29.7 % | 0.6541 |
     | mhd | server | 80.00 s | 32.94 s | 29.2 % | |
     | tcp | client | 79.79 s | 42.31 s | 34.7 % | 0.4666 |
     | tcp | server | 65.05 s | 51.79 s | 44.3 % | |

     Normalised by the bits each carrier moved in its own cell — mhd 319 Gbit,
     TCP 512 — the two halves separate cleanly:

     | half | mhd | tcp | ratio |
     |---|---|---|---|
     | **kernel** | **0.192 s/Gbit** | **0.184 s/Gbit** | **1.04×** |
     | user | 0.462 s/Gbit | 0.283 s/Gbit | **1.63×** |

     **mhd's kernel cost per bit is already the same as TCP's.** The entire 1.37×
     is user-space work: the framing, the copies into and out of the stream
     buffers, and the lock traffic around them.
     - **What that rules out:** fewer or bigger syscalls — larger `SEND_RUN`,
       `sendmmsg`, fewer boundaries crossed. The kernel half is equal, so no
       amount of syscall batching moves the ratio. That was the cheapest
       remaining hypothesis and it is now dead by measurement.
     - **What it leaves:** the per-byte user-space work, which is the
       architectural direction the budget has pointed at all along — one owner of
       the socket and the stream buffers, so a byte is copied once instead of two
       or three times. The new finding is that this is *quantified*: **0.18 s/Gbit
       of user-space work to remove**, and the floor it must clear is 4.35 % of
       0.64, i.e. 0.028 s/Gbit. Removing a third of one copy would do it.
     - **Caveat stated:** one round per carrier, two separate runs, host at load
       5–10. The absolute cost is therefore context, but the *ratio between the
       halves* is what the claim rests on, and a 1.04× against a 1.63× is not a
       noise artefact of that size.
   - **A correction first: the "24 µs receiver" number was a mis-assigned role   - **A correction first: the "24 µs receiver" number was a mis-assigned role
     (2026-10-30).** Reading the same instrumented cell by *datagrams per run*
     rather than per run settles it, and the two sides swap places:

     | process | datagrams / run | `tx_build` per run | **per datagram** |
     |---|---|---|---|
     | client (sends acks) | 1.0 | 0.97 µs | 0.99 µs |
     | server (posts bulk) | 38.9 | 23.99 µs | **0.617 µs** |

     So the 24 µs is a run of **39 datagrams**, not one, and there is no anomaly:
     the sender spends 0.617 µs per datagram framing and copying a 1400-byte
     packet into its GSO run, which is the per-packet turn the committed budget
     already carries as `tx_build` 0.0711 s/Gbit. The entry that called this
     "backwards, 8.9 % of CPU, bigger than any phase in the budget" was reading a
     per-run cost as a per-datagram one; deleted.
     - **What the cell *does* say at HEAD**, now with the right denominators: the
       record layer is ~22 s per side of a 158 CPU-second run (**26.9 %**, the same
       share the budget was built on), `tx_build` is 0.62 µs per datagram on the
       sender, and `tx_send` is 21.7 µs per run of 39 datagrams — 0.56 µs of
       syscall per datagram. Those three are 0.26 of the 0.64 s/Gbit, and none of
       them is a surprise; the split has not moved.
     - **The lesson worth keeping:** a phase counter divided by its own event count
       is only interpretable once you know what an event *is*, and this file now
       has three phases whose events are runs, one whose event is a write and
       several whose event is a datagram. Dividing the wrong one produced a
       40-fold error and a confident, wrong diagnosis.

     `poll_transmit` is not the answer on inspection — `AckSet::packet` copies
     three fields, `next_stream_range` walks a two-entry map, and the credit frame
     is eight bytes. What is left is **waiting**: the pump takes the connection's
     mutex once per run, and the reader takes it once per datagram to copy up to
     64 KiB out of the buffer. A run that queues behind a reader's copy is charged
     the whole wait, and the average is dragged up by a minority of such runs —
     the same contention the one-lock-per-run experiment would have *worsened*,
     which is one reading of why that measured +0.35 % rather than a win.

     **The measurement that would settle it**: charge the mutex wait separately —
     time the acquisition, not the body, and report it as its own phase. If the
     wait is the 24 µs, the fix is on the *reader* (copy outside the lock, or hand
     the bytes over by ownership instead of by copy) and it is a real item-(1)
     lever with a denominator this file has not yet used. If the wait is small,
     the number is somewhere in the ack path and needs a profile. Not attempted at
     this host's load (15–23 during the round), which is why it is written down
     rather than measured.
   - **The phase split's shape is unchanged at HEAD (2026-10-30).** One
     instrumented `cost` cell (`target/evidence/phases-r25.*`, `work-r25/`) was
     taken with `MOLEHILL_MHD_STATS=1` to check that the split the item-(1)
     budget was built on still holds after the credit-leak fix and the traces.
     The raw lines are per **event**, and an event is not a datagram for every
     phase — a `seal` is a whole GSO run of ~23 datagrams, a `decode` is one
     datagram — so the only honest reading without per-phase byte denominators
     is the shape:

     | side | phase | µs per event | events |
     |---|---|---|---|
     | receiver | `open` | 22.6 | 976 012 |
     | sender | `seal` | 23.4 | 976 319 |
     | sender | `tx_send` | 21.7 | 524 488 |
     | receiver | `tx_build` | 24.0 | 583 562 |

     Both record-layer phases are ~22 s of a run whose CPU total was ~158 s, so
     the **26.9 % share the budget was built on still holds** — the split has not
     moved. Turning these lines back into `s/Gbit` needs the bytes each phase
     covers, which is the earlier table's method and not something to guess at;
     the committed table (0.3855 s/Gbit measured of 0.6406, phases in the item-1
     section) remains the reference.
   - **The per-datagram lock is not a lever, measured and reverted
     (2026-10-30).** The phase table charges 0.352 µs of the 0.91 µs per-packet
     turn to "lock + preamble", and the send path took the connection's mutex
     **once per datagram** — up to 44 times per run. Building the whole run under
     one guard was the obvious way to attack the largest item, so it was built
     and A/B'd against its own parent with the A/A twin beside it, six rounds per
     arm:

     | arm | `cpu_s_per_gbit` |
     |---|---|
     | `l4`, lock per datagram (parent) | 0.6328 [0.6198..0.7172] |
     | `l4~aa`, the same build again | 0.6482 [0.6244..0.7516] |
     | `l4~b`, one lock per run | 0.6350 [0.6225..0.6472] |

     **+0.35 % against a 9.81 % floor** — inside the noise, and slightly the
     wrong side of it. The host was at load 13 (fifteen-minute), which is why the
     floor is that wide, but the discipline is the same at any floor: a change
     with no measured gain is not kept. Reverted. What survives is a negative
     result worth having: either mutex acquisition is not what the 0.352 µs
     measures, or the effect is below what this host can resolve, and the
     architectural rewrite is still the only lever big enough to be seen.
   - **The `MIN_RTO` trade is settled: 20 ms does not cost more, it fails   - **The `MIN_RTO` trade is settled: 20 ms does not cost more, it fails
     (2026-10-30).** Two builds differing only in that constant, six rounds per
     arm with the A/A twin beside them, on a host at load ~1.5:

     | arm | build | result |
     |---|---|---|
     | `l4` | `MIN_RTO` 200 ms | **5 of 6** cells, 0.6779 [0.6276..0.7018] |
     | `l4~aa` | the same build again | **5 of 6**, 0.6640 [0.6493..0.6724] |
     | `l4~b` | `MIN_RTO` 20 ms | **0 of 6** — every one `control socket has closed unexpectedly` |

     The A/A floor came down to **1.74 %** with six rounds (it was 5.07 % with
     two), which is below the 4.35 % materiality floor — so the instrument can
     now resolve this cell, and the answer is not a cost difference but a
     categorical one: at 20 ms the connection dies, every time.
   - **And the dead-link rule was the first suspect, correctly (2026-10-30).**
     `DEAD_LINK` counts *retransmissions*, and the count only measures silence
     through the timer: at the default floor ten backed-off retries span minutes,
     at 20 ms they span a fraction of a second, so a busy host's ordinary
     scheduling delay was being read as a dead lane. `DEAD_FLOOR` now requires
     five seconds of silence as well — a no-op at the current setting, and a
     genuine correctness improvement to the rule.
   - **But it does not rescue 20 ms.** A second A/B with the floor in place had
     the 20 ms build fail every sample again (`14.74 s`, `17.70 s`, `16.60 s`,
     `21.01 s` — each dying early) before the host reached a load of 8.3 and the
     run was stopped as unusable, that time with the *200 ms* arm failing a cell
     too. So the dead-link rule is not what makes 20 ms fail; something else
     about a timer shorter than the path's own acknowledgement spacing is, most
     likely the spurious-retransmission pressure the constant's comment always
     warned about. That is the next thing to measure, and the decision stands.
   - **The `MIN_RTO` trade ran, and this run's own floor is wider than the   - **The `MIN_RTO` trade ran, and this run's own floor is wider than the
     effect it was asked to resolve (2026-10-30).** Two release builds of
     `9ee4666` — `target/evidence/molehill-rto200` and `molehill-rto20`, the only
     difference being `MIN_RTO` — were compared as an interleaved A/B with the
     A/A twin beside them, on the calmest window of the day (load
     **0.67 / 1.07 / 13.13**):

     | arm | build | `cpu_s_per_gbit` |
     |---|---|---|
     | `l4` | `MIN_RTO` 200 ms | **0.6712** [0.6568..0.6856] |
     | `l4~aa` | the same build again | **0.6388** [0.6365..0.6411] |
     | `l4~b` | `MIN_RTO` 20 ms | **0.6662** [one sample] |

     **The A/A floor is 5.07 %**, against a materiality floor of 4.35 % and the
     +3.5 % one earlier sample hinted at. So the run cannot resolve the trade in
     either direction — but it does say that the 20 ms build's point estimate is
     *below* the 200 ms build's, which is not what the earlier single sample
     suggested, and it removes that sample as a reason to keep the floor where
     it is. What it would take is stated by the model itself: most of this
     cell's metrics read "too noisy for rounds to fix — longer workloads, not
     more of them", so the next attempt should lengthen the workload rather than
     add rounds, on a host whose one-, five- and fifteen-minute loads are all
     under two.
     - **Both binaries are flagged `stale: true`, and the flag is wrong here.**
       `src/main.rs` has an mtime of 08:21 with no content change — `git status`
       is clean and `git diff` on it is empty — so the model's mtime comparison
       fired on a touch. Both binaries report `9ee4666` and `src/` has not
       changed since that commit (the three commits after it are `bench/` and
       this file). Verified rather than assumed, because the round before this
       one shipped a genuinely stale binary.
     - **Three of four attempts never reached a table.** They died in warm-up or
       round 0, each time on the harness's own five-second `ip netns exec`
       preflight or a cell that took 1 561 s, at loads of 47.9 / 97.5,
       29–104 and 3 / 32 / 77. Only the fourth, cut to two rounds, finished.
     - **A signal too small to claim:** `iperf3 error: control socket has closed
       unexpectedly` appeared **0 of 6** times on the 200 ms build, **1 of 6** on
       its twin and **2 of 6** on the 20 ms build. Same class as item (2)'s
       result-exchange failure; three samples out of eighteen is not evidence of
       anything, and it is recorded so the next run counts it deliberately.
   - **One measurement survived it, and it is a real lead on item (3).** On a calm
     window (load 1.4) the acceptance harness's sixteen-flow arm — one claim, four
     lanes — ran **16/16 in 1.517 s** with `MIN_RTO` at 200 ms and **16/16 in 0.344 s**
     with it at 20 ms, in the same topology, minutes apart. A strict
     request/response flow loses a packet every few hundred round trips and each
     loss then costs the *floor*, so the floor dominates that workload's latency by
     more than four to one. The floor is still 200 ms: lowering it buys that
     latency with a retransmission rate on the bulk paths that could not be
     measured, because the cost cell taken for it came back at a host load of 44.
     That cell, at a calm host, is the first thing the next window should run.
   - **A flake that blocks the gate, with its own numbers.** `pool_test`'s
     `a_saturated_pool_still_serves_the_next_visitor` failed **three of the last
     four** `just check` runs and passed **11/11 plus 1/1 standalone** on the same
     tree, with the stall instrument on. Its scenario — saturate one lane with
     `ENGINE_STREAM_CAP + 8` visitors, drop them, then demand one more — is the
     same shape as the two defects above, and the instrument shows a lost packet
     costing 200 ms and, with backoff, up to **714 ms**. So the flake and the L3
     cliff are probably one defect wearing three coats: something that makes a
     *new* stream's first bytes on a busy-then-quiet lane take far longer than the
     timer suggests.

   - **Item (3) re-measured in a calm window, and its attribution was wrong
     (2026-10-30, load 0.3–1.5).** Three `just l3-accept` runs back to back read
     **14/15**, **13/15**, **13/15**, and *which* checks failed moved between them.
     That alone kills the earlier reading of a fixed pair of lending checks:
     - **Lending is not the cause.** The lending-*off* control arm — same two
       claims, same budget, `lend = false`, so no lane ever moves — fails exactly
       like the lending arm (`8/16`, `6/16`, `0/200` per stalled flow), and the
       lending arm itself **passed once** (`PASS the busy claim stays byte-exact
       through the lane change`, 16/16 in 1.696 s). The check that failed in all
       three runs is the *sixteen-flow arm itself*, in whichever section reached
       it first.
     - **The cliff is a flake, not a cliff.** The same 16 flows over the same two
       lanes measured `16/16 in 0.094 s`, `14/16 in 5.010 s` and `6/16 in 6.102 s`
       in one afternoon. The old table's "4 flows/lane passes, 8 fails" was a
       host-load boundary: at load ~1 the 8-per-lane arm runs in **94 ms**, twenty
       times faster than the pass it used to record.
     - **The missing instrument now exists.** `Routes::pick` emits one `DEBUG`
       line per **newly placed** flow — claim, slot, the `flow::key` both ends
       compute, and the five-tuple — and `visitor.py` prints `FLOW <n>
       local=<ip:port>` so a visitor's flow number can be followed onto the
       tunnel. Both are per-flow, not per-packet, and cost one comparison per
       packet when off.
     - **What it answered, and what it did not.** All 16 flows are placed on
       **both** ends, 8/8 across the two slots, all inside one second, so nothing
       is misrouted or unplaced; two flows never received even the banner, and ten
       read it and then got no reply to any of their 200 round trips. Every
       counter stays at zero — `unclaimed`, `no_channel`, `overflow`,
       `queue_wait_max_ms`, and all four columns of `/proc/net/dev` in all three
       namespaces — so the loss is not at any place this code books a loss.
     - **The one stall-shaped fact.** In the client, the device-read gap and the
       carrier-write gap stop and restart at the **same millisecond** for
       **1.66 s** (`read_gap_at_ms == write_gap_at_ms`). A single whole-path
       stall, not one flow's, and the same field reads **5.0 s** in an arm that
       passed.
     - **The control says the tunnel is the unstable part, not the host.** The
       same run measures the same sixteen threads straight at the service, with
       no tool in the path. Across three runs that control read **22 774**,
       **23 829** and **22 945** round trips/s — a **4 %** spread — while the
       tunnel read **2 498**, **3 883** and **633**: a **6×** spread, and 9–36×
       slower. So "the shared host explains it" cannot carry this arm: a probe
       stable to 4 % in the same instant on the same host is exactly the contrast
       the arm exists for, and what moves is the tool. This also supersedes the
       width reading — the control was never the thing that changed.
     - **Runtime width is not the cause.** `TOKIO_WORKER_THREADS=8` on the same
       topology read **12/15** (three failures, both lending checks among them)
       against **14/15** at four workers, with the tunnel arm at **629** round
       trips/s: no better. Excluded, like the three mechanisms before it.
     - **The carrier is cleared, with both ends' counters agreeing
       (2026-10-30, load 0.8, `MOLEHILL_L3_STATS=1`).** The same arm, re-run:
       eleven of sixteen flows passed and five stalled, and the per-member
       counters say *nothing was lost between the two daemons*:

       | lane | client offered → | client injected ← | server injected → | server offered ← |
       |---|---|---|---|---|
       | 1 | 1429 | 625 | 1429 | 625 |
       | 2 | 820 | 1640 | 820 | 1640 |

       Each direction of each lane is mirrored exactly on the other end, with
       `no_channel=0`, `overflow=0`, `disconnected=0` and
       `peer_refused=0` everywhere, and `queue_wait_max_ms=0`. So the lane
       delivered every packet that was offered to it, in both directions, and the
       carrier's queues were never the constraint.
     - **What the timing says, and what it does not.** In that same run the
       client's **device read** was silent for **4 442 ms** (`read_gap_max_ms`,
       inside that arm's own window) while its carrier write never stalled
       (`write_gap_max_ms=1`), and the server's read was silent 1 882 ms. That is
       consistent with two very different stories and **does not choose between
       them**: either the visitors' packets were dropped before this end's TUN, or
       the visitors simply had nothing to send because they were waiting for
       replies. The mirrored per-lane counts above cannot distinguish them
       either. The claim counters refuse almost nothing (seventeen `unclaimed`
       on the server, everything else zero), which is one fact against wholesale
       dropping and is not decisive.
     - **The probe ran, and it closes the loss hypothesis (2026-10-30, load
       0.6).** `drop_snapshot` now brackets both lending arms and `drop_delta`
       reports what moved across them. Across the lend: **nothing**. Across the
       same load with lending off: **nothing**. No interface in any of the three
       namespaces dropped or errored a single packet, so the visitors' packets
       were not being dropped before the TUN — they were not being *sent*,
       because the flows were waiting for replies that took seconds to come.
     - **What that leaves is latency, and it is bimodal.** The one sixteen-flow
       arm that passed in that run did so at **21 332 round trips/s** through the
       tunnel against **23 658** straight at the service — a tunnel that costs
       ten percent when it works. The two that failed took **6.05 s** for the
       same work, which at 16×200 round trips is a per-flow wait of seconds.
       So the cell is not losing traffic and not short of window: it either runs
       at within ten percent of a direct path or it stalls, and nothing in
       between has been seen.
     - **The second claim was never the trigger, and a control proves it
       (2026-10-30, load 0.3).** The harness gained a fourth tunnel arm — the
       same sixteen flows, the same four lanes, **one** claim, lending off — so
       "a sibling claim starves the busy one" and "four lanes cost more than two"
       stop being the same experiment. It **failed too** (`12/16 in 6.039 s`),
       and in that run every tunnel arm failed while the direct control passed
       `16/16 in 0.099 s` at **21 327** round trips/s:

       | arm | configuration | result |
       |---|---|---|
       | `many` | 1 claim, default budget | **8/16 in 5.075 s** |
       | control | straight at the service | 16/16 in 0.099 s |
       | lending | 2 claims, 4 lanes, lend on | 11/16 in 6.061 s |
       | lending off | 2 claims, 4 lanes, no lend | 12/16 in 6.048 s |
       | **one claim** | 1 claim, 4 lanes, no lend | **12/16 in 6.039 s** |

       So the claim count, the lane count and the lending decision are all
       cleared: the sixteen-flow arm is **intermittently** slow, in every
       configuration. Reading the runs that have both shapes, the plain
       `many` arm alone has passed at 16/16 in 0.093–1.122 s and failed at
       8/16 and 14/16 — four failures in nine runs — so the two "lending" checks
       were failing because they run sixteen flows, not because they lend.
     - **The stalled flows never carry a byte, and the backend says so itself.**
       In the one-claim arm the echo service's own per-connection lines split the
       sixteen flows exactly in two: **eleven** read `reads=200 bytes=12800`
       (200 × 64 B, the whole workload) and **four** read `reads=0 bytes=0` —
       and those four are precisely the flows that printed no `FLOW` line, i.e.
       the four that timed out at `0/200`. So their connection was accepted, the
       banner was sent, and **the banner never reached the visitor**, which is
       why not one request ever existed to be lost. The per-lane counters agree:
       the lane carrying them shows `forwarded=616` out and `offered=211` back,
       mirrored exactly on both ends, so nothing was dropped *inside* the tunnel.
     - **Which names the lost packet: the first reply on a fresh flow.** Every
       loss counter the harness can read is zero — `no_channel`, `overflow`,
       `unclaimed` (sixteen packets), `queue_wait_max_ms`, and the kernel's own
       `rx_drop`/`tx_drop` deltas across the arm — so the banner is lost between
       the lane and the visitor, on the return path, for a flow that has just
       been placed. That is a *per-flow first-reply* defect, not a throughput,
       window or drop-count one, and it is the same shape the very first
       instrument reported: `timed out after 0/200` after reading the banner —
       except that for these flows even the banner is missing.
     - **The carrier is cleared to the frame, and the packet dies after
       injection (2026-10-30, load 1.3–1.7).** Two per-packet traces — `l3 frame
       out` where this end hands a frame to a lane, `l3 frame in` where the far
       end receives it — settle the tunnel half outright. A one-claim arm with
       four dead flows (`12/16 in 6.024 s`) read:

       | visitor port | client `out` | server `in` | hand-off |
       |---|---|---|---|
       | 54778 (dead) | 4 | **4** | 0.50 ms |
       | 54822 (dead) | 4 | **4** | — |
       | 54882 (dead) | 4 | **4** | — |
       | 54890 (dead) | 3 | **3** | — |
       | 54738 (live) | 206 | 206 | — |

       Every frame the client handed over arrived, with the timestamps half a
       millisecond apart. So the lane lost nothing, and the banner — five copies
       of it, the echo's own retransmissions — reached the server's **device
       write** and then vanished with no counter moving anywhere: the `nstat`
       probe added this round (routing errors, discards, listen-queue overflows,
       TCP errors and timeouts) reads **empty in all three namespaces**, and so
       does the interface-drop delta.
     - **The timing is the remaining clue.** For that dead flow the first banner
       crossed at `09:16:39.405` and the next three at `09:16:44.412` — **5.006 s
       later, within 0.4 ms of each other**, exactly the visitor's timeout. So the
       packet after the first was held for five seconds and then released in a
       burst, which is why the earlier runs' `read_gap_max_ms` reads 761 ms,
       1 882 ms and 4 442 ms depending on the run. A stall of that shape, on one
       end, in a run whose other end reports a one-second gap, is what the two
       daemons' read loops show — and nothing else in either log does.
     - **Two consecutive green acceptance runs, and the objective's other
     criteria checked mechanically (2026-10-30).** The suite that passes once may
     be a good draw, so it was run again at a load of 12–14: **16 PASS, exit 0**,
     every arm **16/16** (0.109 s / 0.090 s / 1.134 s / 1.122 s / 1.128 s). Two
     runs in a row at load 12–14 is a much stronger statement than one at load 1,
     and the lending arm — the intermittent one — passed both.
   - **"No new configuration key" is verified, not assumed.** `git diff
     v0.11.2..HEAD -- src/config/` touches two files and **every changed line is
     prose**: `KCP` → `mhd` in documentation comments and in the removal messages
     that tell a reader which key to delete. No field, no `serde` attribute, no
     alias, no new table. The branch adds no key and removes nothing a user could
     still write.
   - **The accept queue was one of the two defects, and it is fixed
       (2026-10-30).** The backend called `srv.listen(8)` while the arm opens
       **sixteen** connections at once, so the excess sat in the accept queue —
       the kernel completes the handshake, the *application* has not accepted, and
       no banner is sent. That is precisely the shape measured: visitor
       ESTABLISHED, nothing pending, nothing unacked, `0B of 5B` of banner, and
       the backend's own `CLOSED … reads=0` written only after the visitor had
       given up.

       With the backlog at **128**, three of the four tunnel arms pass **16/16**
       and the verdict goes from **13/15 to 15/16**:

       | arm | before | after |
       |---|---|---|
       | 16 concurrent flows | 8–16 of 16 | **16/16 in 0.111 s** |
       | lending | 2–13 of 16 | 8/16 in 6.073 s (still failing) |
       | lending off | 5–16 of 16 | **16/16 in 1.117 s** |
       | one claim | 11–16 of 16 | **16/16 in 1.122 s** |

       The accept timestamps confirm it: all sixteen are now accepted within
       **3 ms** of each other, where before the stragglers were accepted only
       after their visitor had timed out.
     - **Which splits item (3) in two, and both halves are now answered
       (2026-10-30).** The *banner* losses were the accept queue. The remainder
       was the lending arm's first-request stall — and with the queue confound
       removed, **lending is the differentiator after all**: the lending-off
       control passes 16/16 in 1.117 s while the lending arm failed 8/16 in
       6.073 s in the same run. The earlier "lending is innocent" reading was
       taken with the accept-queue defect in place, which cost both arms
       equally.
     - **And the next run passed everything.** `just l3-accept` printed
       **sixteen PASS and exit 0**, with every arm at 16/16:

       | arm | result |
       |---|---|
       | 16 concurrent flows | 16/16 in 0.105 s |
       | control, no tunnel | 16/16 in 0.090 s |
       | lending | 16/16 in 1.174 s |
       | lending off | 16/16 in 1.169 s |
       | one claim, four lanes | 16/16 in 1.188 s |

       Both checks this item was opened for — `the busy claim lost traffic while a
       lane was lent` and `lending-off either moved a lane or lost the workload` —
       are green, along with the two new controls. **The item is closed with one
       caveat stated plainly:** the lending arm is still intermittent, 8/16 in one
       run and 16/16 in the next, so the check can still go red on a bad draw.
       What is fixed is the systematic cause; what is left is a rate.

       ```
       timed out before the banner (pending=0 tcp_state=1 rto_ms=201 unacked=0)
       ```

       `tcp_state=1` is **ESTABLISHED**; `pending=0` says nothing arrived;
       `unacked=0` says nothing this end sent is outstanding; and `rto_ms=201`
       says the timer is a healthy derived value, not a backed-off one. So the
       visitor's connection is up, empty and idle, and no segment it sent is
       waiting for an acknowledgement — the banner is not being held anywhere on
       the visitor's side, and nothing there is retrying.
     - **What that pins down.** Combined with the rest of this section — the
       frame traces putting the banner in the server's hand 0.5 ms after the
       client let go of it, the per-lane counts mirrored exactly, all three
       namespaces' interface deltas empty, and `nstat`'s routing, listen-queue
       and TCP error counters empty — the banner is transmitted, arrives at the
       visitor namespace, and never reaches a socket that is demonstrably waiting
       for it. Every instrument this harness has now says the same thing, and the
       one that could say more is a packet capture inside the namespaces
       (`tcpdump`/`tshark`, neither installed).
     - **The blind write ran, and the defect is the return path alone
       (2026-10-30, load 0.85).** A stalled flow never sends, so the forward
       direction was untested for exactly the flows that fail. The probe now
       writes one request *after* the banner times out and listens for a second,
       and the backend's own per-connection counters close the loop:

       | flow | what the visitor saw | what the backend recorded |
       |---|---|---|
       | 0, 2, 12, 14 (stalled) | `pending=0 rto_ms=201 unacked=0`, then `TimeoutError` after the blind write | `reads=1 bytes=64` — **the blind write arrived and was echoed** |
       | 15, 10, 8, 11 (passed) | 200 round trips | `reads=200 bytes=12800` |

       So the **forward direction works for the same five-tuple that fails**: the
       64-byte request crossed, the echo answered it, and that answer never
       arrived — exactly like the banner before it. Placement, claims, lanes and
       the client's device-read are therefore all exercised successfully by the
       same flow that cannot hear a reply.
     - **Three more exclusions, and one hard constraint (2026-10-30).**
       - **Not a partial read.** The probe now reports how much of the banner
         arrived before the timeout, and every stalled flow reads **`0B of 5B`** —
         nothing at all, not a truncated reply.
       - **Not memory pressure.** The container's cgroup has a **13 GiB** limit
         with `oom_kill 20` recorded, so a failing acceptance run was checked
         before and after: `20` before, `20` after. The stall is the product's.
       - **And packet capture is impossible here.** `tcpdump` installs
         (`apt-get` worked), but the container has **no `CAP_NET_RAW`** in its
         effective, permitted or bounding set, so every capture attempt fails with
         `You don't have permission to perform this capture on that device`. The
         question this section reduces to — *who acknowledged the backend's
         replies* — therefore cannot be answered by watching the wire in this
         environment, and the instrument has to live in the product.
     - **The next instrument is in-product:** count what `inject_wire` returns
       for frames arriving on a lane (written / refused, with the errno), and
       report the receiving socket's `TCP_INFO` from the daemon's own side. Those
       two together say whether the frame reached the device and whether the
       kernel's view of the connection matches the application's.
     - **The backend never retransmitted, so its replies were acknowledged
       (2026-10-30, load 0.95).** The echo service now reports its own kernel's
       `tcpi_total_retrans` on the connection's closing line, which is the one
       number that separates "the reply was lost on the way" from "the reply was
       never needed again":

       | flows | backend reads | backend retransmissions |
       |---|---|---|
       | 5, 4, 10, 9, 13 (stalled) | **1** (the blind write) | **0** |
       | 3, 15, 8 (passed) | 200 | 0 |

       A reply stays unacknowledged in `tcpi_unacked` and is resent while it is
       not; `retrans=0` means every byte the backend sent — the five-byte banner
       and the 64-byte echo — was **acknowledged**.
     - **Which is the sharpest fact in this whole section, and it is a
       contradiction to resolve rather than a cause.** The visitor's socket is
       ESTABLISHED with an empty receive queue, and the backend's replies were
       acknowledged. Both cannot be true of the same socket unless the
       acknowledgement came from something that is not the visitor's socket. That
       is where the next investigation starts: not "where did the packet go" but
       "who acknowledged it", and the answer is inside the client namespace's
       stack, where the claim's address is a local address.


     - **The `unclaimed` counter names a real defect: the first SYN of every
       flow is dropped at arm start (2026-10-30, load ~1).** Sixteen frames per
       one-claim arm are counted `unclaimed` on the server, consistently
       (16, 17, 16, 17 across runs), and the five-tuple says exactly what they
       are:

       ```
       l3 device frame unclaimed proto=6 src=10.10.0.2:44672 dst=10.99.0.1:8443
       ```

       They are the **visitors' first SYNs**, one per flow, and they all land
       inside **1.5 ms** at the start of the arm (`09:36:08.2617` to
       `.2632`). The claim has no *live lane* yet at that instant — the client
       registers the claim and then dials its lanes — so the server's routing
       table has no entry for `10.99.0.1:8443` and the packets are dropped as
       unclaimed rather than held. Each affected flow then waits for its kernel's
       SYN retransmission, about **one second**, which is the slow half of the
       bimodal shape this arm has shown all along.
     - **What that does and does not explain.** It explains a one-second delay on
       every flow that loses its first SYN and nothing more: the visitor's
       timeout is five seconds, so a single SYN retransmission cannot by itself
       produce the `timed out after 0/200` failures. The banner — the packet the
       visitor actually waits for — is a separate loss, still unexplained, and
       the flows that fail do *connect* (sixteen `CONNECTED` lines against ten
       to thirteen `FLOW` lines, so the handshake always completes and the banner
       is what goes missing).
     - **What is now excluded, all by measurement, on this one cell:** the
       carrier (frames cross with 0.5 ms hand-off and identical counts), flow
       control (no credit, backlog or queue wait), kernel drops (`/proc/net/dev`
       deltas empty), the kernel's own error accounting (`nstat` empty: routing,
       discards, listen overflows, TCP errors and timeouts), the claim and lane
       counts (the one-claim control fails too), lending, runtime width, and TUN
       checksum/GSO offload (a build with plain-IP frames fails identically:
       11/16, 13/16, 12/16).

       | what the visitor saw | how many | what the backend recorded |
       |---|---|---|
       | 200/200 round trips | 5 | `reads=200 bytes=12800` |
       | `timed out after 0/200` | 5 | `reads=110–113 bytes≈7 KB error=ConnectionResetError` |
       | never got the banner | 6 | `reads=0 bytes=0` |

       So **the requests do reach the backend** — that hypothesis is dead — and
       five flows carried more than a hundred round trips before their socket to
       the echo service was **reset**. The six that never moved a byte were
       still *accepted*: the echo answered the handshake and sent its banner, and
       the banner never arrived. The loss is therefore on the **return** path (6
       flows) and in a **mid-transfer reset** (5 flows), not in the outbound
       direction.
     - **Every carrier-side explanation is closed for this run.** The one
       `mhd stalled` line the server wrote reads `unsent_ms=0 unacked_ms=208
       credit_blocked=false`, and the new backlog fields beside it are all zero
       (`backlog_streams=0`, `backlog_bytes=0`): nothing was waiting to go out,
       no reader was behind, and no credit was being withheld. Both ends placed
       **16 of 16** flows, and no reset, no dead lane and no drop appears in
       either daemon's log. What that leaves is the client's forwarding path —
       its socket to the backend was closed under it — and the frame it injects
       back into the device.
     - **The next run must turn `MOLEHILL_L3_STATS=1` on.** The per-member
       counters (`injected`, `unclaimed`, `no_channel`, `overflow`, `peer_refused`)
       are the only place that can say whether the six lost banners were
       injected and dropped by the kernel, or never injected at all — and this run
       had the switch off, which is why the question is still open with the
       answer written down one level away.
     - **The per-flow question has an instrument now (2026-10-30).** The echo
       service printed `PEER` and then per-read `RECV` lines from one thread per
       connection, interleaved and untagged, so a per-flow read count could not
       be read out of the log at all. Every connection now ends with one line
       that names it — `CLOSED <ip>:<port> reads=<n> bytes=<b>` plus
       `error=<kind>` when the peer reset it — so the question "did this flow's
       requests reach the backend, and with how much" is one `grep` against the
       address the probe printed for that flow (`FLOW <n> local=<ip>:<port>`).
       A reset is recorded rather than raised: one failed flow must not take the
       harness down with a traceback.
     - **A fifth run, after the carrier's window leak was fixed (2026-10-30,
       load 1.6):** **13/15**. The plain sixteen-flow arm passed **16/16 in
       1.122 s** and the control **16/16 in 0.091 s** (**23 513** round trips/s
       against the tunnel's **2 741**), so the leak fix changed nothing here —
       expected, because a lane in this topology carries one long stream, not
       many short ones. The two that failed are the same pair: the lending arm
       **8/16 in 6.360 s** and the lending-off arm **15/16 in 6.049 s**. The
       lending arm is the worse of the two in every run that has both, which is
       the one thing the flake does say consistently.

2. **P3b/P3c** — the unreliable datagram/L3 frame classes are in the wire but
   not yet wired into the UDP-forwarding and transparent paths; the header MAC,
   the unauthenticated-state budget, the PMTU probe, pacing, `SO_REUSEPORT`
   accounting on the client and the `SessionHealth`/carrier-rule evidence are
   not done. `mhd` streams currently carry those paths through the reliable
   stream, which is correct but loses the loss-isolation win. **The `l3` timeout
   above is this path**: the bench's transparent arm over mhd does not complete,
   which is the first thing to fix if the carrier is kept.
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
