<!-- HANDOFF-archive part 04/11: Open threads for the next cycle. Entries none. The records below are verbatim; the index in HANDOFF-archive.md is generated from them by githooks/archive-index. -->
## Open threads for the next cycle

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
    per-service inheritance it is the pool's width, not a default; the final
    name is open (`tunnels` today).
  - The UDP-derived floor becomes the deepest demand across every UDP service
    that draws on the pool, and validation and runtime must read the same
    source; the first-service-width defect below disappears with the model.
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
- **Recipe B's single-IP client side is a documentation gap (found
  2026-10-19).** With the claim on the server's own public address, the client
  assigns that address to its TUN, so the kernel treats it as local and the
  client's control channel to `<server-ip>:2333` loops back to itself.
  `docs/deployment.md` says the client side is "recipe A's, unchanged"; that is
  not sufficient. Verified in a network namespace: demote the `local` table
  (`ip rule add pref 200 lookup local; ip rule del pref 0`) and add
  `ip rule add pref 100 iif lo to <server-ip> lookup main` — locally generated
  traffic then leaves via the gateway while inbound visitor packets are still
  delivered locally. Both language pages need the extra steps, and a single-IP
  acceptance case would keep it from regressing. A documentation and
  acceptance gap, not a data-path defect.
- **Naming decision pending: `[client.data].tunnels` vs `default_tunnels`
  (raised 2026-10-19).** The key is the client-wide default for every service
  that does not write its own `[client.services.<name>].tunnels`, which is
  exactly what `default_token`, `default_remote_addr` and
  `default_retry_interval` signal, so the unprefixed name reads as an
  inconsistency. It is `tunnels` today because the per-service key has the same
  name (the `default_` family is used where the child key is named
  differently), and because 0.10 deliberately replaced `default_count` with
  `tunnels` when the pool became pinned — the old "initial size" reading no
  longer applied. Options: a sentence in the configuration page naming it the
  default for services (cheap, preferred while the line is stabilizing), or a
  rename to `default_tunnels` through the removed-keys migration (parser
  refusal, the `githooks/check-docs` removed-key table, both language pages, an
  invalid-config test and an `[Unreleased]` entry). A rename leaves the
  per-service `tunnels` and `[transparent.data].tunnels` (a lane budget) alone.
  Superseded (2026-10-19) by the one-pool decision above: with no per-service
  inheritance the key is the pool's width, not a default, so `default_tunnels`
  no longer describes it. The final name is open.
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
  and `from_str`; `just bench selfcheck` loads each arm's config). **The general
  hole is open**: a rule enforced at runtime rather than parse time has no
  check that names it; start the next one in `from_str`.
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
- **Deferred by operator decision for v0.11.1 (2026-10-18): macOS/Windows L3
  real-host acceptance, the `tun-rs` screen A/B and the lending measurement.**
  Linux `l3-accept` on both wire formats remains the only end-to-end L3
  evidence; the macOS pf/utun and Windows Wintun/routing recipes are documented
  but unvalidated on hardware. No tun-rs performance claim or lending claim is
  made from this release. These are accepted gaps, not blockers.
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
- **Repository settings are a human's to make**: branch protection for `main`
  and the release secrets. Nothing in this repository can enable them; they are
  the last release item outside the tree.


---

## Full handoff body before the 2026-11-06 consolidation

This is the body of `HANDOFF.md` as it stood at commit `6c50265` (5,460 lines), kept
verbatim as history. The research notes, round-by-round investigations and
superseded conclusions live here; **none of its numbers describe the current
tree** unless `HANDOFF.md` says so.

# HANDOFF: current state and the plan

> **2026-11-03.** This page is the execution document: where the tree stands,
> what is measured, what is open, and what happens next. It is deliberately
> short — the running narrative of every cycle, with its refutations and its
> numbers, is in [HANDOFF-archive.md](../HANDOFF-archive.md), which this page
> indexes. Per AGENTS.md §3 this is an agent page: user-facing facts belong on
> the docs pages, shipped behaviour in [CHANGELOG.md](../CHANGELOG.md).

## Where the tree stands

| | |
|---|---|
| Branch | `feat/v1.0.0` |
| Version | `1.0.0` in `Cargo.toml` **and** `Cargo.lock` |
| Changelog | `## [Unreleased]` empty; one dated `## [1.0.0] - 2026-11-01` |
| `just check` | green end to end (both hook layers) |
| `just interop` | 3 of 3 — 6.0 and v0.11.2 refuse each other on the connection it happens on, and each keeps serving its own dialect |
| Bench peers | frp 0.71.1, rathole 0.5.0, nps 0.26.10, cached |
| `benches/records/results-bench-v1.0.0.json` | **absent on purpose** — no record is committed that its own gate refuses |
| Wire dialect | 6.0, unreleased; its commands may still be extended in place |

**No tag has been created and none will be by an agent.** Publishing is a human
act (AGENTS.md §5); what is missing is a gate that passes every time, and the
numbers that say why are on this page.

### mhd's last clean stage has never carried bulk, so the pair never existed (2026-11-05)

Every full-scale timeline record of this cycle, for mhd, has **no bulk throughput in its
last clean stage**:

| run | `clean` (first) | `clean#2` (last) |
|---|---|---|
| m88 | p99 285.99, **7.31 Gbit/s** | p99 23.51, **none** |
| m90 (two builds) | 146.03 / 25.79, 6.54 / 6.61 Gbit/s | 23.65 / 23.60, **none** |
| m95 | 302.13, 4.10 Gbit/s | 22.54, **none** |
| m102 (**TCP**) | 120.00, 13.54 Gbit/s | 19.54, **12.20 Gbit/s** |

So the sentence this file has been repeating — "the first stage is the SLO failure and
the last stage is fine" — was comparing a stage with four bulk flows against a stage
whose bulk instrument **had died**, every time. The `iperf3` cell reports
`control socket has closed unexpectedly` in the original and in the retry, while the
boundary echo probe answers in 5.5–6.0 ms, and my round-two lenient path kept the
stage's *latency* while recording the loss as a typed absence — which is why the number
looked fine and the row looked green.

TCP's pair is fair (13.54 against 12.20 Gbit/s) and its gap is real: 120 against 19.5 ms.
mhd's pair has to be re-measured before anything can be said about mhd's own first-versus-
last gap, and before condition 1 can be attributed to either.

What the wedged stage looks like from inside, on the server, during `clean#2` of m95:

```
mhd-stats: writes refused, by the bound that refused credit=16 window=269 aged=0 opening=0
```

— the response direction refused by the **peer's credit** sixteen bytes short of its
window, and by its own congestion window, with the age gate silent and no stall line at
all. On the client, in the same seconds, two or three datagrams a second are refused as
`malformed` and one or two as `malformed_decode`, which on loopback with no corruption
means a datagram was written that the decoder rejects. And the sink, for the whole 150
seconds, reports `0.00 Bytes` on all four streams before its idle timeout.

So the bulk flows are wedged end to end while a one-byte request through the same tool
answers in six milliseconds: the server has bytes to send and a window that refuses it,
the client has a stream that is not being read, and the backend has four connections with
nothing arriving. That is the next reproduction to build, and it is a *throughput*
defect in the carrier, not a harness one.

### FIXED: the L3 acceptance passes end to end (2026-11-05)

The prologue had been read twice. The fix is the small one from the entry below: the channel
queue **carries the key it was delivered with** (`ChannelQueue::rx` is now
`Receiver<(u32, C)>`, `push` takes the group), and the claim path uses that key as the lane id
instead of reading four more bytes off the wire. `read_lane_half` is gone — it existed only for
the doubled read.

`just l3-accept` now passes every check it makes, exit status 0:

```
VISITOR OK
REQUESTS n=3 size=65536 ok
VISITOR OK
REQUESTS n=2000 size=64 ok
PASS an idle claim lends a lane to the claim carrying more flows than lanes
PASS the busy claim stays byte-exact through the lane change
PASS with [transparent.data].lend = false no lane moves, and the claim serves byte-exactly
PASS the operator's valve refuses a claim's surplus lane, naming the cap
PASS one claim on the same four lanes carries the same load
PASS the claim serves byte-exactly on the lanes it got
```

So the transparent L3 path works end to end — the visitor reaches the claim, bulk and small
requests are byte-exact, the lane-lending allocator moves a lane between claims without a byte
lost, `lend = false` holds still, and the operator's valve refuses a surplus lane naming its
cap. That is the first of the objective's conditions to move from failing to passing, and it
moved by reading a key that was already in hand rather than by reading the wire again.

The lesson is worth keeping: the defect was invisible because both halves of the prologue are
**eight bytes and the same shape**, so the second read blocked rather than corrupting anything,
and the only line that said so ("named no lane: Failed to read the v4 lane prologue") had been
in the log for several rounds before it was read.

### The L3 deadlock's root cause: the prologue is read twice (2026-11-05)

The server said it itself, in a line this file had not grepped for:

```
Transparent channel for 10.99.0.1:8443 named no lane: Failed to read the v4 lane prologue
```

twice, sixteen seconds after the client's dial.

Both halves of the prologue are eight bytes — four of service id and four of either a stream's
group or a claim lane's id — and the two codecs double as each other:

- `read_stream_prologue` reads **all eight** bytes and returns `(ServiceId, group)`;
- `read_lane_half` reads the **second four** and returns the lane id.

And the server calls **both** on one channel: the `DataChannelHello` arm of the dispatcher
reads the whole prologue with `read_stream_prologue`, and then the claim path
(`run_transparent_service`) calls `read_lane_half` for four bytes the client never wrote a
second time. So the claim's channel blocks on that read, fails, is dropped with `continue`, and
`Routes::join` is never reached — which is the whole of the symptom: `member=0 live=false`, the
visitor's SYN unclaimed, no lane ever joined.

The comment above the dispatcher already describes the intended design and names a function that
does not exist: "a direct data channel names its service right after the hello; a transparent
lane names itself beside it (see `read_channel_prologue`)". That lookup — read the service id,
find out whether the service is a claim, then read the right second half — was never written,
so the server reads eight bytes and then four more.

Two ways to fix it, and the second is smaller:

- write `read_channel_prologue` as described: read four bytes, look the service up, then read
  the second half as a lane or a group. That is the design the comments promise;
- or hand the second half through: `do_v4_data_channel` already *has* it as `group`, and for a
  claim those four bytes **are** the lane id, so the claim path can be given
  `LaneId::new(group)` instead of reading anything. No wire change, no new lookup, and the
  prologue is read exactly once.

The second is what the next change does, and `just l3-accept` is the one command that decides it.

### The claim's lane reaches the right address over mhd, and the server never dispatches it (2026-11-05)

Two more lines — the handshake's start and finish, and the dial's resolved address — narrow it
again, one acceptance run each:

| step | evidence |
|---|---|
| the claim resolves its dial address | `data channel: resolving the dial address service=0 addr=10.10.0.254:2333` **twice** |
| the handshake completes | `data channel: handshake done service=0` **twice**, within a millisecond |
| the server accepts it | `Handshaking a control session` **once** — the control session, and nothing else |
| the server joins a lane | `lane joined` **never**, `member=0 live=false` |

So the address is right, the dial succeeds, and the server logs **no data channel at all**. The
resolution is not the bug and the client is not silent any more.

What that leaves is specific: the claim's lanes are **mhd lanes over UDP on the same port**, so
they never appear as a TCP accept — they arrive on the server's UDP dispatcher as a lane, whose
first bytes are the prologue naming the claim. The client's side of that handshake completes;
the server's side must then hand the lane to `forward_transparent` for the named claim, and it
does not — `Routes::join` is never reached, so the claim is never routable and the visitor's SYN
is dropped as unclaimed.

That is now one dispatch wide on the server, and it has no line of its own: the mhd lane path
logs its own progress (`mhd lane admitted`, window lines, stall lines) and none of it names the
claim the lane was opened for. The next change is a line where a claim's prologue is read on the
server — before and after the claim is looked up — and it will say whether the prologue is
refused (unknown claim, wrong service, a dialect mismatch) or accepted and then dropped between
the lookup and `forward_transparent`.

### Both ends of the lane dial now speak, and they say: the client dials, the server never joins (2026-11-05)

Two `debug!` lines, one at each end of the claim's data channel — `open_data_channel` on the
client (`service`, `claim`, whether it is a stripe) and `forward_transparent`'s join on the
server (`claim`, `slot`, `lane`, `carrier`) — answer in one acceptance run what five rounds of
reasoning could not:

| end | what it printed |
|---|---|
| client | `dialling a data channel service=0 claim=Some(10.99.0.1:8443) stripe=false` **twice** |
| server | `lane joined` — **never** |
| server counters | `claim=10.99.0.1:8443 member=0 live=false lane=-` |

So the client is not lazy: it dials the two lanes its `transparent_lanes: 2` asks for, at claim
setup, before any packet exists. The server never accepts one, and `Routes::join` is never
reached, which is why the routing table has no claim and the visitor's SYN is dropped as
unclaimed.

And the dial itself is silent in a way that is now specific: `spawn_data_channel` does log a
failure (`debug!("{:#}", e)`), and the client's log has **no line after the two dials** — no
error, no establishment, nothing. So the channel neither failed nor completed before the
acceptance gave up: it is stuck inside `run_data_channel`, between the spawn and whatever the
server would have seen.

That is the whole question now, and it is one function wide: `run_data_channel`'s dial —
the transport connect and the lane prologue write — needs the same two lines, one before each
step. Then the acceptance says whether the client never gets a connection to the server's data
listener, or gets one and never writes the prologue that names the claim.

### The eager first lane was tried and refuted; the instrument that would have said so (2026-11-05)

The smallest no-protocol fix for the L3 deadlock was to have a claim dial its first lane at
service registration instead of waiting to be asked, at the point where the service becomes
active (`open_channels(&active, slot.channels)` followed by `join_lane_pool`). It compiles, the
352 unit tests pass, and **the acceptance still fails with the same counters**:

```
l3-stats: role=server claim=10.99.0.1:8443 member=0 live=false lane=- carrier=- …
l3 device frame unclaimed proto=6 src=10.10.0.2:47886 dst=10.99.0.1:8443
```

The client's log for that run has eleven debug lines and **not one of them mentions a lane, a
channel or a prologue**, so the dial either never ran (that activation site is not on this
claim's path) or ran and was refused before anything reached the wire. Either way the change
was not verified, so it is reverted rather than kept on the strength of its reasoning.

The lesson is the same one this file keeps recording: the reasoning was sound — a routable claim
needs a lane, and nothing asks for it — and the *site* was wrong, and only an instrument would
have said which. `open_data_channel` writes no line of its own, so there is no way to tell a
dial that never happened from a dial that was refused.

So the next change is an instrument at each end of that dial, before another fix:

- `open_data_channel`: one `debug!` naming the service, the endpoint when it is a claim, and
  whether the request was queued — a dial that never happens and a dial that is refused look
  identical today;
- the server's accept path for a claim's data channel (`forward_transparent`): one line per
  join, naming the endpoint and the slot — that is the other end of the same question, and it
  is what `live=true` in the counters would mean.

With those two lines the acceptance says which end is silent, and the fix is then a fact rather
than a plausibility.

### Why L3 drops the first packet: a claim is routable only once a lane joins (2026-11-05)

The two switches that already exist (`MOLEHILL_L3_STATS=1`, and the `debug` line the unclaimed
drop writes) name the mechanism without any new code.

The server's own counters, one line per claim:

```
l3-stats: role=server claim=10.99.0.1:8443 member=0 live=false lane=- carrier=- flows=0
          forwarded=0 no_channel=0 offered=0 enqueued=0 …
```

and the packet it dropped:

```
l3 device frame unclaimed proto=6 src=10.10.0.2:55630 dst=10.99.0.1:8443
```

So the server reads the visitor's SYN from its TUN, `Routes::pick` asks
`EndpointTable::endpoint_for(info, Destination)` for `(10.99.0.1, 8443)`, and that lookup misses
— because **a claim enters the routing table only when a lane joins it**
(`Routes::join`, `hub.rs:715`), and no lane has joined (`live=false lane=-`).

And no lane joins because a lane is opened *lazily*: the client mints one when it has traffic of
its own to put into the tunnel, and this claim's first packet is **inbound**. So the packet that
would create the lane is the packet that needs the lane:

1. the visitor's SYN reaches the server's TUN and is read;
2. the claim is not in the routing table (no lane ever joined), so the packet is dropped as
   unclaimed and no LANE REQUEST is triggered;
3. the client has nothing to send, so it never asks for a lane either;
4. the counter stays at zero for the life of the topology.

That is a deadlock at the first packet, not a routing bug and not the container, and it is why
the acceptance reports only a timeout: every symptom downstream of step 2 is silence.

The fix is a design choice and belongs in the L3 path, not here: a claim must have a lane
**before** its first inbound packet — either the client opens one when the claim is registered,
or the server can ask for one when a packet arrives for a claim it knows about but cannot route.
The second is smaller and self-healing; the first is what the control plane already has the
vocabulary for.

### The L3 failure is in the product, and the counters say exactly where (2026-11-05)

The acceptance's failure was attributed by injecting one TCP connect from the visitor into a
running topology and differencing the two TUNs' counters. For a TUN, `tx_packets` is what the
kernel handed to userspace (the product read it) and `rx_packets` is what userspace wrote back
into the kernel (the product delivered it).

| counter | before | after |
|---|---|---|
| server `l3srv0` tx_packets | 22 | **30** |
| client `l3cli0` rx_packets | 0 | **0** |

So the visitor's packets **do** reach the server's TUN and **are** read by the product — eight
packets for one connect, which is the SYN and its retries — and **nothing is ever written into
the client's TUN**. Both devices work in the direction the product uses them (the client's own
`tx_packets` is 2, its stack wrote into the TUN and the product read it), the client has
`10.99.0.1/32` on `l3cli0` with the device UP, and both namespaces have `ip_forward=1`.

So this is not the container and not the routing: it is the **server → client relay inside the
product**. The visitor's packet is read on the server and never arrives at the claim's own
stack, and no log line names a drop — the L3 path is silent in both directions, which is why
the acceptance could only report a timeout.

The next places to look are the two ends of that relay: the server's L3 egress (does it frame
the packet it read and send it toward the claim's group) and the client's L3 ingress (does it
receive such a frame and write it to the TUN). Both are unlogged, so the first change is an
instrument at each end rather than another guess.

### L3 acceptance fails at the first thing it checks (2026-11-05)

`just l3-accept` builds the three-namespace topology with the real binaries and fails with:

```
FAIL the service never became reachable from the visitor
VISITOR FAIL timed out
```

The server and client both come up correctly, which is why this is not a startup problem: the
client logs `Running as a transparent (L3) client`, attaches to its TUN
(`Transparent data path attached to the TUN device tun=l3cli0 direction=Source`), establishes
the control session, and registers the claim — `Registered, exposed at 10.99.0.1:8443
service=web`. What fails is the only thing that matters: a visitor in the third namespace
cannot reach that address.

So one of two things is true, and this round did not distinguish them:

- **the claim's forwarding is broken** — the visitor's packets arrive at the client's TUN and
  are not carried, which is a product defect on the L3 path;
- **this container cannot run the topology's TUN devices** to the standard the acceptance
  needs — the devices are created (the client attached to one) but packets do not traverse
  them, which is an environment limitation that no code change fixes.

The distinction is one command away and is the next thing to run: `ping`/`tcpdump` on
`tun=l3cli0` inside the client namespace while the visitor sends, and a `sysctl` read of
`net.ipv4.ip_forward` in the client's namespace. A device that receives nothing points at the
environment; a device that receives and does not forward points at the claim.

This is the first of the objective's conditions to fail outright rather than read as unstable,
and it is recorded as failing rather than skipped.

### The gate items, measured: `check` and `interop` pass; capacity reads 1 to 8 (2026-11-05)

The objective's remaining conditions were untouched for twenty rounds while the first stage
was chased. This round measured three of them.

**`just check` passes** end to end on `71eef8f`: the heavy chain (audit, deny, outdated, the
serial test suite, both clippy passes, fmt, machete, the python gates, docs alignment)
reports `pre-push checks passed`.

**`just interop` passes**: three tests — a new server refuses an old client and keeps
serving, an old server refuses a new client and says so, and an old server rejects an unknown
dialect and survives.

**capacity does not yet read as a measurement.** Six ramps of the same scenario, three on an
early-cycle build and three on the current one:

| build | readings |
|---|---|
| pre-overdraft (round 12) | **3, 1, 1** |
| current (`71eef8f`) | **1, 1, 8** |

A single reading spans the whole ladder, so nothing can be concluded from one — including from
the `3` this round began with, and including a claim of regression against the published
`results-bench-v0.11.*`, whose `capacity_streams` is 8 for every arm. That baseline is not a
like-for-like comparison in any case: its method fingerprint is `257343fa3fd158d3` and this
cycle's runs carry `99a635024d8b174f`, because the probes, the workloads and the engine all
changed while the first stage was being chased. The gate refuses a baseline whose method
record does not match, which is the right behaviour and which this cycle has now triggered.

What the six ramps *do* say is worth as much as the number they fail to produce: **one of them
reached 8**, so eight concurrent bulk streams are attainable on this host, and the spread is
the same bimodality the first stage has. The capacity condition and the SLO condition are one
defect — an arrival's tail under bulk load, either ~23 ms or ~110 ms for a whole stage — and a
capacity number measured while the mode is undamped is measuring the mode.

### The whole first-stage ledger, and the ratchet hypothesis refuted (2026-11-05)

Every soak's first clean stage, by build, with the bulk rate beside it:

| build | p99 | bulk | |
|---|---|---|---|
| flat 2 MiB ceiling | 290.6 | 8.39 | fail |
| flat | 135.5 | 8.64 | fail |
| flat | 23.5 | 6.84 | pass |
| flat | 22.5 | 7.86 | pass |
| flat | 17.0 | 7.08 | pass |
| flat | 12.8 | 7.07 | pass |
| path-scaled ceiling (smoothed) | 23.3 | 8.23 | pass |
| path-scaled (smoothed) | 23.7 | 8.21 | pass |
| path-scaled (smoothed) | 109.8 | 8.01 | **fail** |
| path-scaled (smoothed) | 122.3 | 8.08 | **fail** |
| path-scaled (smoothed) | 23.8 | 8.12 | pass |
| path-scaled (**minimum** RTT) | 102.1 | 8.79 | **fail** |
| path-scaled (**minimum** RTT) | 38.3 | 7.49 | pass |

Three things this ledger says, and one it refuses to:

- the flat ceiling **never** passed above 7.9 Gbit/s (0 of 2) and always passed below it (4 of
  4). That separation is why the ceiling was changed;
- after the change the fast regime passes **more often than not** (4 of 7 in 8.0–8.8) and the
  good mode improved fivefold (23.5 against 135.5) — but the bad mode is still there, at 102
  and 110 and 122;
- **the minimum-RTT ceiling did not remove it** (102.1 at 8.79). The ratchet — a queue raising
  the estimate that admits a deeper queue — was a real risk and is now ruled out as the cause
  of the bimodality, by the intervention that would have removed it;
- what it refuses to say is *which* runs fail. Rate alone does not decide it: 8.01 and 8.08
  failed while 8.12, 8.21 and 8.23 passed. Something not yet instrumented sets the mode for a
  whole stage, and every candidate tested so far — refusals, loss, runtime saturation, the
  half-close grace, `FirstByte`, the accept queue, the queue's depth, the estimate's ratchet,
  and now the minimum — has been measured and excluded.

That is the state to hand over: the mechanism of the *good* mode is understood and the
mechanism of the *bad* mode is not, and the SLO's first stage on this host fails for TCP too
(120.0 ms in the same cell), which is why the remaining gate work moves ahead of it rather
than behind it.

### Four runs after the ceiling: better in the fast regime, still bimodal (2026-11-05)

Four `soak` campaigns on the path-scaled ceiling, all with a first-stage bulk rate between
8.0 and 8.2 Gbit/s — the regime that failed every time before the change:

| run | `clean` p99 | its bulk | `clean#2` p99 |
|---|---|---|---|
| m123 | **23.3 ms** | 8.23 Gbit/s | 13.3 |
| m131 | **23.7** | 8.21 | 6.3 |
| m132 | **109.8** | 8.01 | 4.1 |
| m133 | **122.3** | 8.08 | 23.2 |

So the change is **real but not sufficient**. What it bought is a frontier that moved: before
it, every run at or above 8.3 Gbit/s failed and the best failing reading was 135.5; now the
regime's *best* readings are 23.3 and 23.7 — a 5.7× improvement on the good side — while two
of four runs still fail at 110 and 122. The distribution is bimodal with the two modes at
about 23 and about 115, and the ceiling moved the good mode from "the slow side of the knee"
to "inside the SLO" without collapsing the bad one.

That is consistent with what the mechanism can and cannot do: shrinking the standing queue
from 3.85 MB to 0.06–0.75 MB cuts the wait in front of a small packet by the same factor, and
23 ms is what a 0.7 MB queue costs a three-round-trip handshake at eight gigabits. Cutting it
further needs one of:

- **fewer round trips in an open** — sealing, which deletes two of the three (and is still
  blocked by the striped deadlock);
- **a queue a handshake does not share**, i.e. small traffic on its own socket;
- **a smaller floor** — 256 KiB is already the estimator's granularity, so this road is
  nearly out of room at 8 Gbit/s.

The first is the one the whole cycle has been pointing at, and it now has a number: two of
three round trips are the difference between the passing mode and the failing one.

### The window ceiling was forty times the path, and now it is the path (2026-11-05)

The ceiling is now the floor scaled by the measured round trip instead of a flat two
mebibytes, and the change is verified *inside* the run that measured it rather than by the
number it hoped to move. The server's own window line, in the first clean stage:

```
lane=3  cwnd=262144  flight=59356   ceiling=262144  srtt_us=1000
lane=2  cwnd=262144  flight=356136  ceiling=262144  srtt_us=1000
lane=1  cwnd=786432  flight=747580  ceiling=786432  srtt_us=3591
```

- **the ceiling binds**: `cwnd` stops at 262 144 on two lanes, exactly the floor;
- **the flight is ten times smaller**: 59 KB to 747 KB, against the 3.85 MB that line used to
  read — the standing queue in front of every small packet is a tenth of what it was;
- **the feedback is bounded and visible**: when a lane's estimate rises to 3.6 ms its ceiling
  rises to 786 432, which is the same floor times the path. An inflated estimate raises its
  own ceiling, and that is now readable in the line that moves it.

And the stage it was measured on is the first one in the fast regime that passes:

| stage | p50 | p99 | bulk |
|---|---|---|---|
| `clean` | 2.57 ms | **23.32 ms** | **8.23 Gbit/s** |
| `clean#2` | 2.38 | **13.25** | 6.47 Gbit/s |

At 8.23 Gbit/s the six-run separation said this stage could not pass — every previous run at
or above 8.3 read 135 to 291 ms. One run is not a claim, and 8.23 sits just under the old
cohort's lowest failing rate; what is established is that the mechanism took effect exactly as
designed, and that the stage passed on a draw that used to be a failure.

The next run in the same regime decides whether that is the ceiling or the lottery.

### At 8.4 Gbit/s the runtime is idle and the handshake is ten times slow (2026-11-05)

The slow-open line answers what "delivery, not admission" means, on the same 290 ms stage
(3 006 of them):

```
mhd client slow data channel: group=32 started_us=6 open_us=13482 ready_us=13485 cmd_us=13494
```

- **`started_us = 6 µs`**: from the task being spawned to its first poll. The runtime is
  *not* saturated — the dispatcher, the pool, the scheduler are all doing their work in
  microseconds while eight gigabits a second of bulk flows past;
- **`open_us = 13 482`**: the stream open — three round trips of tiny packets — takes 13.5 ms,
  against 1.34–1.38 ms in the runs whose spine stays under 8 Gbit/s. A factor of ten, and it
  accounts for the arrival's whole tail.

So the delay is not the tool's scheduling and not its send path: it is that a small packet,
on a lane carrying eight gigabits a second, waits about 4.5 ms per hop — which is the shape
of a **socket receive queue** holding a few thousand bulk datagrams ahead of it. One
connection, one UDP socket, one FIFO: the carrier's own round-robin cannot reach a packet
that the kernel has not delivered yet.

And one anomaly worth naming, because it says the flight is not actually bounded: in that
stage the window line reads `cwnd=2097152` — the ceiling exactly — while the stall line
reads `flight=3847348`. **A flight 1.75 MB wider than the window it is supposed to obey.**
Writes are refused on `cwnd - flight`, so those bytes cannot have come through the ordinary
path; either `cwnd` shrank after they were admitted, or the opening overdraft added them a
reserve at a time. Either way a standing queue of that size is exactly what puts 4.5 ms in
front of every small packet, so **the flight's real bound is the next thing to fix**, and it
is the same fix for both problems.

### Six soaks: the arrival passes exactly when the bulk spine stays under 8 Gbit/s (2026-11-05)

Six `soak` campaigns, the first clean stage's p99 against that same stage's bulk throughput:

| `clean` p99 | bulk | |
|---|---|---|
| **290.6 ms** | 8.39 Gbit/s | fails |
| **135.5** | 8.64 | fails |
| 23.5 | 6.84 | passes |
| 22.5 | 7.86 | passes |
| 17.0 | 7.08 | passes |
| **12.8** | 7.07 | passes |

**No overlap**: every run at or above 8.3 Gbit/s failed the 50 ms limit and every run at or
below 7.9 passed it, with the worst passing reading 23.5 against the best failing one 135.5 —
a gap of 5.8× between the groups. Six points is not a curve, but a separation with no
overlap in six tries is the strongest quantitative statement this cycle has produced about
the first stage, and it names the regime: the arrival is fine until the bulk spine crosses
about 8 Gbit/s on this host.

Two hypotheses about *why* it crosses were tested against the 290 ms run and both are dead:

- **it is not refusal.** `opening=0` for the whole stage: not one opening write was refused by
  any bound, so the reserve overdraft from the previous round is not what this stage needs;
- **it is not loss.** The stall lines in that stage read `worst_stream_retransmits=0`,
  `unacked_ms=0`, `credit_blocked=true` — nothing lost, nothing waiting for an
  acknowledgement, and the queue is behind the peer's credit, not behind the network.

So at 8.4 Gbit/s the carrier refuses nothing, loses nothing, and the arrival is still twelve
times slower than the same arrival at 7.1. The delay is in **delivery**, not in admission: the
next candidates are the ones that scale with rate — the runtime's own scheduling of the
dispatcher under tens of thousands of datagrams a second, and the receive path's queueing —
and both are measurable with instruments that already exist (`spawn → first poll` for the
former, `backlog`/`parked_at` for the latter).

### Three suspects eliminated for the bulk wedge, and the instrument that names it (2026-11-05)

The wedge is "four bulk visitor connections whose bytes never reach the tool's forwarding",
and four things were checked against a run that has one (m111, wedged from `rtt100` on):

- **the half-close grace is not it.** `spawn_grace` fires 40 times over the whole run and
  **zero** times in the wedged window — so no bulk group had a direction cut after ten idle
  seconds;
- **no visitor was dropped at pairing.** `dropping the visitor` never appears in the run;
- **`FirstByte` is not it.** The arrival wrapper is a pure pass-through — it delegates
  `poll_read` and only observes the fill — so it cannot consume a visitor's bytes or report
  an EOF that did not happen;
- **the client's `frames=0 bytes=0` is not a symptom.** In a bulk *send* test the client's
  source is `iperf3 -s`, which sends nothing; a source read that returns nothing there is
  correct.

What the log showed instead: in the wedged window the server has exactly one class of
send loop waiting on a read — small groups (`frames=2 bytes=166`) — and **no send loop at
all waiting on the four bulk visitors**, while the join of pairing lines to group lines
lists six server groups that started and never finished their send direction, four of them
consecutive (13687, 13690, 13691, 13694).

So the bulk visitors are accepted, produce no pairing failure, and never get a running
group. The path from "accepted" to "forwarding started" has exactly one silent exit in it:
`pair_striped_group` returns `Ok` on more than one condition, and `serve_tcp_visitor`
**ignored the value**. A visitor could therefore be accepted, wait, and be dropped without a
single line naming it.

That is now instrumented: every visitor logs its pairing outcome (`stop_pool` true or false,
or the error) on the span that carries its address. The next wedged run will say whether the
four bulk visitors were paired at all, and if not, which exit took them.

### Four soaks: the last stage is tight, the first is bimodal, and it tracks bulk rate (2026-11-05)

Four `soak` campaigns on one build, one after another, with the arithmetic of both clean
stages and the bulk spine beside each:

| run | `clean` p99 | its bulk | `clean#2` p99 | its bulk |
|---|---|---|---|---|
| m107 | **135.5 ms** | 8.64 Gbit/s | 3.5 | none |
| m108 | **23.5** | 6.84 | 3.5 | 5.95 |
| m111 | **22.5** | 7.86 | 3.5 | none |
| m112 | **290.6** | 8.39 | 3.6 | 2.58 |

Two facts, both new and both sharp:

- **the last clean stage is 3.5 ms at p99 in all four runs, within a tenth of a
  millisecond.** Whatever the arrival path's problem is, it is not there: a warm stage with
  no shaped history behind it inside the same process reads the same number every time.
  That is the tightest distribution this file has ever recorded for an arrival metric;
- **the first stage is bimodal, and the split tracks the bulk spine's rate.** The two runs
  whose first stage passed carried 6.84 and 7.86 Gbit/s of bulk; the two that failed carried
  **8.64 and 8.39**. Four for four, in the direction that says an arrival gets slow when the
  bulk spine is fast — which is the same sentence this cycle started from, now with a number
  attached to "fast" (about 8 Gbit/s on this host) and with the arrival path's own stability
  measured separately.

That also explains why the last stage's bulk sometimes dies without hurting it: when the
spine does not reach that rate, the arrival does not queue behind it. The two observations
are one observation.

The relationship is across runs, not a controlled experiment — the next one to run is a
sweep with the bulk spine *throttled* to a fixed rate and the arrival measured at each, which
turns a correlation into a curve and says where the knee is.

### `just bench gate` passes: both clean stages, capacity 8 of 8, full coverage (2026-11-06)

A complete five-arm sweep on a freshly built binary (the previous one measured a **stale** binary — `just
bench doctor` reports `stale=True` and the number that disagreed, 91.98 ms, came from that build). Two hours
and eighty-three samples later:

```
gate: profile sweep fingerprint 1421e66cb2be72f0 revision v0.11.2-592-gff0bae7
coverage: 83 measured arm/scenario/cell triples
endpoint invariant: 57 samples carry a dialed endpoint
SLO: 4 clean-stage cells gated
drowned cells: 0 refused
drift: checked the run cells' slopes and wedges
capacity: molehill 8 of 8, l3 8 of 8, frp 8 of 8, rathole 8 of 8, nps 0 of 8
gate: PASS
```

molehill's own numbers:

| cell | p99 | throughput | errors |
|---|---|---|---|
| `timeline[clean]` | **22.50 ms** | 7.57 Gbit/s | 0.0 % |
| `timeline[clean#2]` | **23.08 ms** | — | 0.0 % |
| capacity L1–L8 | 3.1–24.5 ms | — | ramp 8 |

**The gate's one failure from two cycles ago — `timeline[clean]` p99 81.83 ms on a clean stage — is gone**,
and the two conditions the objective names first are met on this run: both clean stages are inside fifty
milliseconds with zero errors, and capacity is sustained at eight of eight.

What remains before a release record is the regression half, which the gate only judges with a baseline:
`just bench gate --baseline <previous release>` compares against `benches/records/`, and that is where
`bulk-n` within fifteen percent and the TCP comparison live. Neither has been run against this tree yet.

Also recorded, because it cost two rounds: **`just bench doctor` is the first thing to run after a container
restart** — the binary survives in `target/` while the sources' mtimes do not, so a stale build silently
measures the previous tree. One `cargo build --release` turned a 91.98 ms failure into a 22.50 ms pass.

### Same build, same profile: `clean` reads 22.5 ms in one sweep and 92.0 in the next (2026-11-05)

The second full sweep after the deadline fix was gated, and the two runs of the **same binary** disagree by
four times on the number that blocks the gate:

| run | `timeline[clean]` | `clean#2` |
|---|---|---|
| m22 | **22.515 ms** | 22.344 ms |
| m23 | **91.984 ms** | 23.481 ms |

Everything else in m23 is either green or unmeasured: **capacity L1–L8 all read 2.7–23.8 ms (8 of 8, ramp
8)**, `clean#2` is 23.5 ms, and the coverage failures are only the arms that never ran — the sweep stops
after two or three of its five arms, which is a runner problem this cycle has now seen twice.

So the first-stage tail is **bimodal, not fixed**: the same code produces a clean p99 of 22 or of 92 ms
depending on the run. That is what a per-stream handshake tail looks like — `open_us` p90 45.8 ms and max
101.5 ms measured in an earlier cycle — and it means the deadline fix did what it claimed (the striped
*stall* is gone: eleven of twelve integration runs) without touching the *latency* tail at all.

Two things therefore stand between this tree and its gate, and they are independent:

1. **the sweep must finish its arms** — coverage cannot be judged from two of five, and a run that dies
   silently after the second arm wastes forty minutes and reports nothing about why;
2. **the first-stage tail must come down** so the clean p99 is not a coin flip between 22 and 92.

Also worth recording for whoever runs this next: the container was recreated between rounds (its `/tmp` is
gone, load average reset), which is why the m23 file survives only in `/home/dsh/tmp` and the first thing to
re-check on entry is that `str`, as `AGENTS.md` says.

### The sweep's clean stages are now 22.5 and 22.3 ms, and the sweep still aborted (2026-11-05)

The first sweep after the deadline fix, and the headline number is the one the gate has been failing for
two cycles:

```
[molehill] timeline  clean: 22.515 ms @ 8.29 Gbit/s   clean#2: 22.344 ms
```

**Both clean stages are under the fifty-millisecond SLO**, against the 81.83 ms that was the gate's single
failure. For comparison in the same run: l3 reads 1.774 and 1.620 ms, so the carrier is thirteen times
slower than a hand-written userspace tunnel on an idle loopback — but it is inside the contract now.

The sweep itself did not finish: it ran `molehill` and `l3` and then exited **1** with no error line, and
its own summary reads `run: -` for both (no throughput) and `L1..L8: -` for capacity, though the results
file holds 36 samples including 18 capacity ones. So the summary's dashes are a display or metric-selection
problem, not an absence of data — and the capacity verdict cannot be read from a run that stopped after two
of five arms.

That is where this stands: the SLO that blocked the gate is met, the run that would prove it did not
complete, and the next step is one clean re-run of the same profile with the failure explained rather than
assumed.

### The reader was not waiting for ever — it was giving up first (2026-11-05)

Every entry since round 43 assumed the group reader waited **for ever** for a missing frame. It does not.
It waits `STRIPE_REORDER_DEADLINE`, and that constant was **two seconds** — shorter than a carrier stall
this same cycle measured at **11.9 seconds**.

So the sequence was never a deadlock in the reader: the reader failed the group, the carrier was still
working on the frame it owed, and the failure looked like proof that the transport could not deliver it.
The stripe layer was racing the transport and winning.

Raising the deadline to thirty seconds — chosen against the transport's own bounds (keepalive 2 s, dead-path
floor 5 s, longest measured recovery 12 s), so the layer that can still make progress is the one that
decides — gives the first decisive result of this cycle:

**eleven complete out of twelve**, against a baseline of thirteen in twenty-four (seven and six in the two
batches that make it up). That is far outside the batch-to-batch scatter that has swallowed every previous
candidate, and it is explained by a mechanism rather than a correlation.

It also re-frames four earlier results, and this file should say so plainly: removing the pinned watermark,
repairing the frontier, widening the bitmap and separating "held" from "delivered" were all attempts to
make the transport deliver a frame *within two seconds*. They made the transport worse at a job it had less
than two seconds to do. The reader had been given the wrong deadline all along.

### The held field, implemented properly, is worse than doing nothing (2026-11-05)

The previous entry settled the design: carry `held` beside `prefix`, let the sender retire flight on
`held` **without moving any frontier**. It was implemented exactly that way — the acknowledgement grew from
28 to 36 bytes, `Recovery::release_held` stopped counting the records whose bytes the peer holds, the
frontier stayed where it was, and the unit suite was green.

Twelve runs: **one complete**. And the partials are not scattered — they are stacked at **450 560 and
483 328**, four hundred and forty kilobytes, an early stop this cycle has never seen before.

So freeing the flight on what the peer holds is worse than leaving it pinned, and much worse than the
baseline. The reason is not hard to see in hindsight and is worth recording: the flight total was doing
work beyond congestion control. It was the only thing keeping the sender's write rate near what the far
reader could consume, and a reader that has stopped consuming was, in effect, protected by a window that
counted bytes it had *received* rather than bytes it had *read*. Releasing that proxy floods the far
buffer, and the far buffer is where the deadlock starts.

Reverted.

That is the fourth structural proposal this cycle to be measured and refused — the pinned watermark's
removal, the repair of the frontier, a wider bitmap, and now the separation of "held" from "delivered" —
and each was aimed at a mechanism that had been *proved*, not guessed. The deadlock is real. What these
four results say together is that its cure is not in the acknowledgement at all: it is in the reader that
stops.

### The held offset cannot replace the prefix, and the test that says why (2026-11-05)

The previous entry proposed that the receiver report the highest offset it **holds** instead of the
contiguous prefix. Implemented as a straight replacement — `arrived_prefix` becomes `held_high()` — the
unit suite refused it in one line:

```
a_loss_re_sends_the_hole_and_not_what_follows_it
  left: None      the first frame re-sent is the hole itself
```

The reason is exact. The sender applies the prefix through `advance_to`, which moves **`base`** — and
`base` means "everything below this was delivered **contiguously**". `next_repair` skips ranges ending at or
below `base`, so a prefix that names held-but-not-contiguous bytes tells the sender the hole has been
delivered and the hole is then never repaired. The test is the whole argument, and it is right.

So the two numbers must travel separately: the contiguous prefix keeps its meaning and its effect on
`base`, and a **new `held` field** — eight more bytes on the acknowledgement — is used by the sender only
to retire flight, never to move a frontier. That is the version to implement, and it needs the recovery
table to distinguish "delivered" from "no longer need to carry", which is a change of the same size as the
acknowledgement's own.

Worth recording because it is the closest this cycle has come to a fix aimed at a proven deadlock: the
design is now settled, and the only thing between it and a measurement is the plumbing.

### The mid cluster is a deadlock between two layers, and the prefix cannot break it (2026-11-05)

One failing run at 3 844 608 bytes, read from both layers at once:

```
group 1: written=3844608  highest=122  delivered=119      three frames missing
server 1: parked=1  base=950570  ack=950570  flight=645172  cwnd=28329
client 1: own_below=2567
```

The client's cumulative watermark is **2567 and moving**, so packets keep arriving and being acknowledged.
The server's byte frontier for its stream stands at 950 570, exactly what the client's prefix reports, and
its flight — six hundred and forty-five kilobytes, twenty-three times its window — cannot retire.

The two facts are only consistent one way: the client **holds** the bytes, and cannot say so. Its prefix is
`arrived()`, which is the run contiguous **from `read`**, and `read` is pinned by the group reader waiting
for frame 119. A hole at frame 119 therefore pins the prefix no matter how much of the stream the receiver
is holding behind it — and the sender, told nothing, keeps six hundred kilobytes in flight until its window
closes and its writer parks.

So the mid cluster is a deadlock across two layers: the group reader waits for a frame, the transport waits
for the reader, and **the only instrument that could break it reports a quantity that conflates "not
received" with "not yet read by the application"**.

The fix is on the receiver's side of that number, and it does not need the wire changed: a receiver that
holds bytes up to some offset is entitled to say so, because its own buffer is bounded by the window the
sender respects. Reporting the **highest offset held**, beside the contiguous one, lets the sender retire
what has arrived without pretending the application has read it — which is exactly the difference between
the two numbers that has been missing since round 43.

### The eager stale scan is withdrawn: age is not loss in a deep flight (2026-11-05)

Round 61 added a scan on the acknowledgement path that declared a record lost when it was older than the
loss delay **and** numbered below the bitmap's reach. Its premise was that such a record could never be
declared lost otherwise, which is true — but it also assumed that being older than the loss delay means
something is wrong. On a loopback lane with six hundred kilobytes in flight and a one-millisecond round
trip, **every record in the flight is older than the loss delay all the time**: four hundred and fifty
packets at five milliseconds of delay is a deep queue, not a hole. So the scan declared records lost for
being queued, repaired them, and re-sent bytes the peer already had.

Removing it entirely, on twelve runs: **seven complete**, exactly the baseline, with the partials at
3 942 912 and 4 103 168 — the mid cluster, unchanged.

So it is withdrawn rather than kept. It was neutral in measurement and wrong in reasoning: a rule that
declares loss from age alone, on a path whose whole design is a deep flight, cannot be right, and keeping
it "because it seemed principled" is the same error as keeping a change because it seemed right.

That also closes the repair hypothesis the previous entry left open: the repair machinery's sixteen hundred
repairs a run are not the limiter either, since removing the eager half of them changes nothing.

### The duplicate does reach number zero — and makes the transfer worse (2026-11-05)

The mechanism was verified directly this time, with the receiver's own watermark on the window line:

```
before: server lane 0..3  own_below = 0     first_seen = 1
after:  server lane 0..3  own_below = 3577, 4015, 5223, 5092   first_seen = 0
```

With the first data packet genuinely posted twice, **number zero arrives**: the watermark starts at zero
and walks forward to thousands on every connection, which is the first time this cycle has seen it move at
all. The mechanism the previous entry described is real and the cure works.

The transfer, however, gets worse. Twelve runs: **three complete**, against a baseline of seven and six,
with the partials clustering at 531 456 and 564 224 — an early stall that the previous twelve-run batch did
not have. And the previous batch's eight-of-twelve came from a *broken* condition (the duplicate fired on
the first build after one inbound number, not on the first post at all), so it measured nothing and its
number is withdrawn.

So the pinned watermark is **not** what limits this transfer: removing it entirely, and provably, makes the
outcome worse. That is worth more than the fix would have been. It means the watermark's cost has been
masked by something that the watermark itself was holding in check — the most likely candidate being the
repair path, which in a pinned connection is spending its time on ranges that cannot help, and in an
unpinned one starts re-sending the bytes it believes are missing.

Reverted. The instruments stay: `own_below`, `first_posted`, `first_seen` and `first_seen_below` on the
window line are what made this answerable in one run.

### Number zero is lost before the peer's socket exists, and one duplicate fixes it (2026-11-05)

One line of logging on each side settles what thirty rounds of counters could not: the **first data
packet posted** and the **first data packet seen**.

```
client posted lane=0..3  number=0
server  seen  lane=0,2,3 number=1  below=0     the client's number 0 never arrived
client  seen  lane=0,2,3 number=0  below=0     the other direction is fine
```

The dialling end posts number 0 at 17:34:29.388 and the far end's first number seen is **1**, twenty-two
milliseconds later. So a lane's very first datagram is sent **before the far socket is associated**, and
it is lost with no trace: the kernel drops nothing (its queue never held it), the receiver refuses
nothing (it never saw it), and `posted` counts it because the socket accepted it.

That single loss is the whole of the pinned watermark. `AckSet::below` advances only when the number
*equal to it* arrives, so with number 0 gone it stands at zero for the connection's life. Everything the
sender subsequently issues is retirable only through the sixty-four-number bitmap, and the flight — six
hundred kilobytes against a window of sixty — can never come down.

**The fix is one duplicated datagram.** A lane's first numbered packet is now posted twice. The first copy
races the far socket and is lost as before; the second arrives. Fourteen hundred bytes, once per lane.

Measured on twelve runs: **eight complete**, against a baseline of seven and six — the best result this
cycle has recorded, though a twelve-run batch cannot resolve eight from seven on its own. What makes it
worth keeping is that it is aimed at a measured mechanism rather than at a correlation, and a confirmatory
batch is the next step. The instrumentation that found it was reverted with an experiment in the same file
and has to be re-added to re-verify the mechanism directly.

### A five-hundred-and-twelve-number bitmap is not better either (2026-11-05)

The previous entry's conclusion was that the seventy-two-hundred-byte flight needs an acknowledgement
that can name more than sixty-four numbers, so the bitmap was widened to **512 numbers** — eight words,
the acknowledgement growing from 28 to 84 bytes — with the wire codec, the set, the slide across words and
the window test all updated and the unit suite green.

Twelve runs: **five complete**, against a baseline of seven and six. Not a improvement, and inside the
noise of a twelve-run batch; the acknowledgement also costs fifty-six more bytes on every packet, which on
a full datagram is four percent of the wire.

So it is reverted. The rule this cycle has applied to every other candidate applies to this one: a change
kept only because it seemed right is a change nobody measured. The width of the acknowledgement is
therefore **not** the lever, and the pinned watermark has now survived every mechanism that could explain
it — a refused frame, a withheld acknowledgement, an unposted packet, a kernel drop, a frontier repair
from the sender, and an acknowledgement too narrow to name the hole.

What is left is the one thing none of those instruments looked at: **the receiver's own `below` when its
reader is stuck**. `below` advances only when a number arrives *equal to it*, and its walk is what turns
the acknowledgement's cumulative field into progress. If the receiver's `below` never advances past a hole
even though every number above the hole has arrived, then the sender is told the truth about the bitmap
and a lie about the frontier — and every retirement path in the sender trusts the frontier first.

### Both forms of frontier repair are harmful, and the second is catastrophic (2026-11-05)

The pinned watermark has one obvious cure: re-send the bytes the frontier is stuck under. It has now been
tried twice, and both times the measurement refused it.

| form | gate | twelve-run result |
|---|---|---|
| repair the frontier range every round trip, every stream | none | **4 complete** (round 63) |
| the same, only while the flight has closed the window | `flight > cwnd` | **0 complete** |

The second is not merely worse than the baseline (six or seven of twelve): it is the worst result this
cycle has recorded, with every partial stopping below one megabyte. The mechanism is not mysterious in
hindsight — `next_repair` answers the **lowest** offset it holds, so queuing the frontier range puts it
permanently at the head of the repair queue and the pump serves it on every pass, starving every other
stream. The more precisely the repair is aimed, the more completely it starves the connection.

So the frontier cannot be repaired from the sender, and the search has to move to the receiver's side of
the acknowledgement: the byte prefix and the cumulative watermark are both pinned by the same hole, and
the only way out is an acknowledgement that can say "I have everything except this one number" — which is
what the bitmap already says, and what its sixty-four-number width is too narrow to carry.

That is a wire change, and this dialect is still unreleased, so it may be made in place: **widen the
acknowledgement's bitmap from 64 to 512 numbers**, which covers six hundred kilobytes of flight — the
size the measurements keep stalling at — instead of eighty.

### Every number taken is posted, and number zero is the one that never arrives (2026-11-05)

Two cumulative per-connection numbers, which are the same kind of number on the same object:

| connection | posted_total | own_last_number | difference |
|---|---|---|---|
| client 0–3 | 3 660 / 2 771 / 3 767 / 2 903 | 3 571 / 2 697 / 3 686 / 2 822 | 89 / 74 / 81 / 81 |
| server 0–3 | 4 992 / 3 817 / 5 115 / 3 892 | 4 929 / 3 771 / 5 051 / 3 843 | 63 / 46 / 64 / 49 |

`posted` exceeds `last number taken` on **every** connection, by 46 to 89 — and that surplus is exactly the
control datagrams, which repeat a number and take none. So **no packet number is ever taken without a
datagram being posted**: the "issued but not posted" reading two rounds ago was the global-versus-per-
connection mismatch again, not a defect.

What remains is one number: **`below` is zero on several lanes** while `own_last` is 3 510. `below` is the
cumulative watermark — "every number under this one arrived" — so a value of zero says the receiver never
got **packet number 0**, and its staying at zero for the connection's life is the pinned watermark `wire.rs`
documents: the cumulative path retires nothing, the bitmap covers only `largest − 64 ..= largest`, and
every record between them can never be retired, acknowledged or declared lost.

So the defect is far smaller and far more specific than thirty rounds of search assumed: **the first packet
of a lane never reaches the peer, or is never sent, and everything above it is then unretirable.** The next
check is one line of logging — the first number posted on each lane, and whether the peer ever acknowledges
number zero — which separates "burnt before the lane existed" from "posted and still not there".

### Every number is acknowledged, and the counter names now say what they count (2026-11-05)

Two solid results, then the process fix that should stop this file's recurring mistake.

**`numbers_seen` equals `numbers_acked` on all eight connections, and the refusal count is zero** — a
receiver frames every number as its own and inserts every one of them into its acknowledgement set. So a
refused frame cannot be what pins a watermark, and acknowledgements are not being withheld.

**The window line's counters now carry their convention in their names**:
`numbers_issued_per_s`, `numbers_built_per_s`, `acks_applied_per_s`, `posted_datagrams_per_s` and
`received_datagrams_per_s` for the per-second windows, and `*_total` for the lifetime counters that never
reset. This is not cosmetic. Four rounds — 72 through 76, plus this one's first read — were spent on
comparisons that were meaningless because one side of the subtraction was a window and the other a
lifetime total, or because the two sides counted opposite directions. Each looked like evidence; none was.
A field name that states the convention makes that class of error visible in the line itself, which the
prose in this file demonstrably was not enough to do.

So the confirmed state is: the path is reliable (kernel drops are zero), every framed number is
acknowledged, no frame is refused, and the transfer still stops with a flight that will not retire. The
next instrument has to be one whose two sides are the same kind of number — the per-second issued count
against the per-second posted count on the *same* connection, which the renamed fields now make safe to
compare.

### The kernel drops nothing at all, which retires the whole loss line (2026-11-05)

`/proc/net/udp` ends every line with that socket's own **drops**, and it is kernel truth: nothing in this
code can inflate or hide it. Sampled once a second across four complete runs of the striped test:

**every socket, every sample, `drops` = 0.**

So no datagram was lost, dropped, or discarded by any UDP socket in any of those runs — and the "loss"
this file chased from round 72 through 75 was, in all three of its forms, an artefact of comparing two
counters that measure different events (a direction against its opposite, a build against a post, one
socket's count against another socket's).

That is worth having closed decisively, because it constrains where the stall can be. Every mechanism the
loss line implied — retransmission failures, repair loops that send nothing, acks that never arrive — is
now excluded **by the kernel**, not by our bookkeeping. The stall is therefore not a transport-loss
problem at all: it is a *progress* problem, inside the carrier, with a reliable path underneath.

Twelve runs of the sealed striped test after these fixes read **seven complete** — the baseline — so none
of the instrumentation rounds changed the behaviour they measured. The partials are 3 942 912 (three
times) and 465 920, plus one run that failed before the transfer started.

### The per-connection counters cannot measure loss, and the kernel's own can (2026-11-05)

The per-connection "posted" counter was incremented where a packet is **built**, not where it is posted —
so the 2–14 % "loss" of the previous entry was partly "built but never sent". Moving the count to the
post, where the socket accepted the run, gives:

```
lane 0: server posted 1652  client received 1828   (-176)
lane 1: server posted 1722  client received 1854   (-132)
lane 2: server posted 1899  client received 1855   ( +44)
lane 3: server posted 1653  client received 1829   (-176)
```

The client now reads **more** than the server posted, on three of four lanes. Two counters that should
differ only by loss differ by ten percent in **both** directions, which means they are not measuring the
same events — a single `Shared` carries datagrams from more than one socket, and a lane id does not name
one socket. That is the **third** population-style error on this question in three rounds (the first two
were the direction subtraction and the build/post confusion), and the right response is to stop
attributing loss with counters this code owns.

The kernel keeps the authoritative number per socket: every line of `/proc/net/udp` ends with that
socket's **drops**, and `RcvbufErrors` in `/proc/net/snmp` is the namespace total. Sampling
`/proc/net/udp` once a second during a run gives each lane socket's own drop count, with no bookkeeping
of ours in the path at all.

That is the next measurement, and it needs no code: run one failing case and read the per-socket drops
beside `ss -uan` during it. If the drops are zero, then the datagrams are not being dropped anywhere and
the disagreement is entirely in what these two counters count — which is worth knowing too, because it
would mean the carrier's own loss accounting has never measured loss either.

### Correcting it: the "loss" was two directions subtracted from each other (2026-11-05)

With the end named, the asymmetry dissolves into a mirror:

```
server lane 0:  posted 2232  received  253
client lane 0:  posted  297  received 2188
```

Server lane 0 posted 2 232 and the **client's** lane 0 received 2 188; the client posted 297 and the
server received 253. So the earlier "gap" was **one end's send volume minus the same end's receive
volume** — two unrelated directions — and every "lost datagram" this file has quoted since round 72 is
that artefact, including the 3 306.

The meaningful pair is **across ends, one direction**: server posted against client received, per lane:

| lane | server posted | client received | missing |
|---|---|---|---|
| 0 | 2 232 | 2 188 | 44 (2 %) |
| 1 | 2 255 | 2 211 | 44 (2 %) |
| 2 | 2 206 | 1 898 | **308 (14 %)** |
| 3 | 1 317 | 1 317 | **0** |

So there *is* a real per-lane loss, and it is between zero and fourteen percent — not the fifty percent the
wrong subtraction implied, and not enough to explain a wholesale stall on its own. Lane 2 loses 308 of
2 206 and lane 3 loses none, so the loss is neither universal nor lane-symmetric.

That is the second time this cycle a metric that looked decisive was a population mistake — the first was
the hand-off median compared across different populations in round seven. Both are the same shape: two
numbers that look comparable because they are the same field, and are not.

The next measurement is the one this pair implies: **the loss rate per lane over time**, not its lifetime
total — a lane that loses a fixed handful at start-up is a different defect from one that starts losing at
a particular moment.

### The loss is not uniform: one lane posts twice what it reads (2026-11-05)

Per-connection lifetime totals, from a run that stalled at 793 600 bytes:

| lane id | posted | received | difference |
|---|---|---|---|
| 0 | 4 926 | 2 593 | **+2 333** |
| 1 | 3 852 | 4 907 | −1 055 |
| 2 | 2 606 | 3 324 | −718 |
| 3 | 2 683 | 3 228 | −545 |

One lane id posts nearly twice what it reads while the others read more than they post — which is what a
lane sending into an address nothing reads looks like, with the other lanes' surpluses being the packets
they *do* receive from their own peers.

It is not yet conclusive, and this file should say why: both daemons run in one process in this test, so a
lane id names **two** `Conn`s (one per end) that share the number, and the last line for an id is whichever
end printed last. The attribution needs one more field — **which end** — beside the lane id.

That is a one-line addition and it closes a search that began in round 43 with a stalled reorder loop and
has since excluded every mechanism inside the carrier in favour of one outside it: the kernel drops
datagrams posted to a socket nobody reads, and the carrier's own counters cannot see a drop that happens
after `sendto` returns success.

### 3 306 datagrams are posted and never read, against 315 in a passing run (2026-11-05)

The lifetime counters remove the boundary ambiguity of the window pair, and they show a real loss for the
first time this cycle:

| run | posted total | received total | **never read** |
|---|---|---|---|
| passed | 37 272 | 36 957 | **315** |
| failed at 3.94 MB | 39 000 | 35 694 | **3 306** |

So a failing run loses **8.5 % of its datagrams between two sockets**, and a passing run loses 0.8 %. That
is not a bookkeeping artefact: the totals are monotonic, they count the same events on both sides, and
the difference is exactly the datagrams that left a socket and were never read.

It also reconciles every instrument that came before. The host's `RcvbufErrors`, `SndbufErrors` and
`InErrors` are all zero, so these are **not receive-buffer overflows**: at loopback a datagram sent to a
port nothing is listening on is dropped with an ICMP unreachable while `sendto` returns success, and a
socket whose send queue is full at the moment of a non-blocking send the same way. The sender cannot see
either — `posted` counts what the socket *accepted*.

That is the shape the whole search kept hitting from the other side: a peer whose `largest` never
advances while the sender posts, a flight that cannot retire, a window that stays at zero, a writer that
parks, and a frontier that cannot move — with every counter inside the carrier reading healthy, because
the loss happens **outside** the carrier, in the kernel, on the way to a socket that is not there.

The next measurement is per lane: `posted − received` attributed to each `Conn`, and each `Conn`'s peer
address over time. A lane whose peer port changed — a re-dialled pool entry — would send to an address
nothing reads, and that is the first thing to check.

### Numbers are never taken without a build, and the window counters cannot see a loss (2026-11-05)

Two counters that had never been compared — packet numbers taken and packets built — close one exit and
open a measurement question:

```
issued = 17 652   built = 17 652   (gap 0)
posted = 18 273   received = 17 097
```

**Issued equals built**, so the previous entry's thousand-and-seventy-six unseen numbers are not numbers
consumed without a packet: `encode_stream` failing after `next_number` would show here and does not.
(`posted` is larger than `built` because acknowledgements and credit updates repeat a packet number by
design and are posted without taking one.)

But `posted − received = 1 176`, and that is the first time this cycle has seen a gap in that pair. It is
**not yet evidence**: both are per-second windows that reset, so the last window's datagrams are counted
as posted and never as received when the run ends under them. A boundary artifact and a real loss look
identical in window counters.

So the next change is to make that pair **cumulative** rather than per-window — two monotonic counters,
reported once a second without being reset, and compared at the end of a run. `posted_total −
received_total` is then exactly the datagrams that left a socket and were never read, with no boundary
ambiguity, and it is the last quantity on this path that has not been measured cleanly.

### Acks arrive at 132 a second and the peer is 1 076 numbers behind (2026-11-05)

The acknowledgement counters answer the previous entry's question, and the answer is neither of its
options:

```
lane=2  applied=132  recv=178  cwnd=26980  flight=351912
        own_last=2610  largest=1534  base=950570  repairs_at_base=4  repairs_above=1621
```

- **acks are applied** — 132 a second, alongside 178 datagrams a second, so the peer is answering and
  the answers are landing;
- **the flight is thirteen times the window and does not retire**, so those answers retire nothing;
- **`own_last` is 2 610 and `largest` is 1 534**: the sender has issued a thousand and seventy-six
  packet numbers the peer has never seen.

That last pair is the whole of it. The bitmap covers `largest − 64 ..= largest`; the cumulative path is
pinned at zero by the lost first packet; so every record numbered above 1 534 — which is every record in
the flight — is **in neither mechanism**: never acknowledged, never declared lost, never retired. The
window stays at zero, the writer stays parked, and the peer keeps answering with the only number it can
still see.

And the earlier instruments now read consistently with that: `posted == received` counts *datagrams*,
most of which carry acknowledgements and credit (they repeat a packet number, by design), and
`recv_beyond = 0` says the peer's buffer holds nothing beyond a frontier that its own reader cannot
advance.

So the defect is not that acknowledgements stop and not that they are dropped: it is that the sender can
issue a thousand numbers beyond anything the peer has seen while every acknowledgement it applies is
about the numbers *below* that gap. The next step follows directly: **the acknowledgement's `largest`
must advance** — and if the peer's receive path is not seeing those datagrams, the place to look is what
`largest` is computed from when the peer's own reader is stuck.

### A killed run poisons every later one, and the symptom looks like a product failure (2026-11-05)

The acknowledgement counters were installed and then produced **no valid measurement**, because the
first two batches were void — and the way they were void is worth recording, since it can silently waste
any batch in this file.

A `cargo test` that is killed (by a timeout, or by cancelling a background loop) leaves its **test
binary alive**, and that binary **holds the test's fixed ports** (2333 and 2334) in `LISTEN`. Every later
run then fails at startup with

```
Failed to run the control session: Failed to connect to 127.0.0.1:2333: Failed to connect TCP socket
```

which reads exactly like the product failing to come up, while the server process is fine and the test
never started. Three runs were discarded that way before the ports were checked; `ss -ltn | grep :2333`
and `pgrep -af 'deps/integration_test-'` name the culprit in one line each.

Two rules for this harness, learned the hard way twice (round 7 was the same trap in the bench topology):

- after killing a test or a bench run, **verify the fixed ports are free before the next sample**;
- `pkill -f` on a pattern that also appears in the loop's own command line kills the loop — the pattern
  must match only the child (`target/debug/deps/integration_test-<hash>`, not `integration_test`).

Once cleaned, the first valid run stalls at **138 240 bytes** — earlier than the 465 KiB cluster, so a
third stop point exists. The acknowledgement counters are in place and unmeasured.

### A parked writer whose peer has acknowledged everything it ever saw (2026-11-05)

The early cluster's first instrumented stall shows two things at once. The group is short **three
frames** this time (`highest` 122, `delivered` 119) — a gap, not the tail — and beside it:

```
lane=2  parked=1  base=175964  ack=175964  below=142  largest=141
lane=0  parked=1  base=58660   ack=58660   below=53   largest=52
```

`below = largest + 1` is the healthy value: every packet number the peer has seen, it has. `base =
ack` says its byte prefix matches the sender's frontier. And the writer is nevertheless **parked**,
which means `cwnd - flight` is zero — and if every number the sender issued had been acknowledged, the
flight would be empty and the window wide open.

The two states cannot both be current, so the pair reported is **stale**: the acknowledgement fields are
the *last one received*, and if acknowledgements have stopped arriving, they freeze at the last good
value while the flight behind them grows. That is a third flavour of this stall, distinct from the tail
frame the framing fix addressed and from the pinned watermark before it: **the acknowledgements stop**.

The next instrument is the obvious one and it is small: **count acknowledgements received per second**,
beside the datagrams received and the stream's `ack_pending` state. If acknowledgements stop while the
peer still holds arrived bytes, the defect is in the peer's decision to send one — and `ack_pending` is
the field that decides it.

### Fixed: a packet could claim bytes it did not hold, and they were skipped for ever (2026-11-05)

The wire question was answered first and it pointed inward: **posted 37 417, received 37 432** — every
datagram one end posted was read by a socket, and the refusal counters stayed silent even after the two
places that discarded `on_datagram`'s result began counting. So nothing was lost between sockets and
nothing was refused: the bytes were **never in a datagram**.

`SendBuf::append_to` copies from the stream's chunk list and **stops at the first chunk it does not
have**, answering nothing; the caller had already framed the packet with the *requested* length and
then advanced the send point by that same length. When `trim` had dropped chunks the frontier passed,
the packet therefore claimed more bytes than it carried, and the difference was skipped **for ever**:
in no packet, covered by no acknowledgement, and waiting at the stream's frontier while every counter
in this file read zero.

`SendBuf::present(offset, len)` now answers how many bytes are really in the chunk list, and the header,
the seal and the send point all take that number. `append_to` returns what it copied and the caller
asserts the two agree.

Measured on twelve runs: **seven complete**, which is the baseline — and the partials are **all in the
early cluster** (465 920 four times, 564 224 once), where the baseline's eleven partials had **eight in
the middle cluster** between 3.5 and 6.9 MB. The mid-cluster stalls are gone; the early one remains,
and it is the next target.

### The frame never arrived, and both ends' counters are out of candidates (2026-11-05)

The binary question the previous entry left is answered: **the peer's receive buffer holds nothing
beyond its contiguous frontier** — `recv_beyond_pieces` and `recv_beyond_bytes` read **zero on every
lane, in every sample**, of a run that stalled at 3 670 016 bytes. So the missing frame did **not**
arrive and was not waiting to be walked; the "arrived but cannot pass it" branch is excluded.

Everything on the send side has now been excluded by measurement, each in its own run:

| candidate | how it was excluded |
|---|---|
| not built | `written == handed_over` (gap 0) |
| built and dropped | `built == posted` (7 730 = 7 730) |
| frame did not fit | `"frame does not fit"` — zero lines |
| seal failed | `no_key = 0`, and a failure would close the lane |
| never declared lost | the timer declares it; `retx` in the thousands |
| repaired but not sent | `retx == posted` |
| refused by the peer | `datagrams refused` never prints |
| dropped by a full buffer | host `RcvbufErrors`, `InErrors`, `SndbufErrors` all zero |
| arrived, cannot be walked | `recv_beyond_* = 0` |

Ten instruments, ten negatives, and the packet still leaves a socket that says it posted it and does not
arrive at a socket that says it received nothing. That is not a bookkeeping question any more: it needs
an observation **at the wire**, between the two sockets, which no counter in this carrier can make.

The next step is a different instrument class — a capture on the loopback path for one failing run
(`tcpdump -i lo udp port 2333` into a pcap, filtered to the lane's ports), or a send/recv datagram pair
counted at the socket boundary either side. Either answers in one run what ten counters could not: does
the datagram leave, and does it arrive.

### Correcting that entry: the timer was already armed from the oldest record (2026-11-05)

The previous entry said the loss timer is armed "from the newest activity", and that is **wrong**.
`Recovery::arm` computes `base = self.oldest_data_time().unwrap_or(now)` and sets `timer = base + rto`:
the timer has been armed from the oldest packet that carries stream data since the round that fixed the
seven-second reader. So the timer fires — the three thousand retransmits in these runs come from it —
and it is not being pushed forward by a busy lane.

Two more candidates are then excluded by the logs rather than by reasoning:

- **`repair_sent` trimming before the packet is posted**: `encode_stream` failing would do exactly
  that, and `"frame does not fit"` appears **zero** times in every failing run;
- **the seal**: a failed seal closes the lane and counts `no_key`, which reads zero.

So the last frame's record is declared stale, its range is queued, the pump builds it (built equals
posted), and the peer still does not acknowledge it — or the peer holds the bytes and its `arrived()`
cannot pass them. Those two are now the entire remaining question, and the difference is one field the
receiver does not report yet: **whether its receive buffer holds any range at or above the frontier**.

If it does, the frame arrived and the bug is in the receive-side contiguity walk; if it does not, the
frame never arrived and the bug is in the send side's build. That is the next instrument, and it is on
the peer, not on the sender every entry since round 43 has examined.

### The unacknowledged gap is exactly one stripe frame, and nothing follows it (2026-11-05)

Three numbers side by side on a stalled stream settle what rounds 43 to 63 were circling:

```
written = 1016126   handed_over = 1016126   (gap 0)
handed_over - base = 32778                  (= 32768 + 10: one stripe frame and its header)
base = ack = 983348
```

So every byte the writer produced was handed to a packet — **nothing was left unsent, and nothing was
built and dropped** — and the peer acknowledges all but **exactly one frame**, the *last* one that
stream sent.

That is the whole mechanism, and it explains every failed fix in this file. A packet number is declared
lost either by the cumulative watermark (pinned at zero by one lost first packet) or by the bitmap,
which needs a **newer** number to have arrived. The missing frame is the newest thing on its stream:
there is nothing after it, so no gap can ever form, so it is never declared lost — and its bytes are
never re-sent. The only thing that could declare it is the timer, and the timer is **armed from the
newest activity** on a lane that four streams keep busy.

That is why repairing the frontier on its own clock made things worse (four of twelve against six): it
fired every round trip for every stream, flooding the repair queue, instead of firing once for the one
frame nothing else can reach.

The next change is precise and small: **arm the loss timer from the oldest unacknowledged record, not
from the newest activity.** A record at the end of a flight that nothing follows then ages out and is
repaired, which is the one case the whole mechanism misses.

### Repairing the frontier itself makes it worse, which inverts the conclusion (2026-11-05)

The natural fix for the previous entry's ratio — fourteen frontier repairs against two thousand one
hundred above it — was to give the frontier its own clock: when a stream's frontier has not moved for a
round trip, queue the range that covers it, chosen by offset rather than by packet number.

Measured on twelve runs: **four complete**, against a baseline of six or seven. Worse, and reverted.

That result is more informative than the ratio was. If re-sending the range that *covers* the frontier
does not unblock the stream — and actively hurts, presumably because it floods the repair queue with a
range the peer cannot use — then **the byte the frontier is stuck on is not in a range that can be
re-sent**. It was never appended to a packet.

Which moves the search entirely off the recovery machinery and onto the send buffer's own accounting:
`SendBuf::append_to` decides which bytes of a stream go into a packet, `head`/`cursor` track what has
been handed over, and `written` counts what the writer produced. A stream whose `written` is ahead of
every range any packet ever carried would look exactly like this from every counter in the file: no
gap in the reorder map, nothing unsent, nothing refused, the peer inserting bytes, and a frontier that
cannot move because the bytes at it never left.

That is the next thing to instrument, and it is one line: **how many bytes of a stream have been
appended to packets** (`sent`, which the send buffer already tracks) beside `written` and `base`.

### 99.4 % of the repairs cannot unblock the stream (2026-11-05)

Two counters on the two places a declared loss becomes a repair — the acknowledgement path and the
timer's — split every repair by which side of a stream's frontier it lands on. One failing run:

```
max repairs_at_base = 14        repairs that cover the frontier
max repairs_above    = 2163     repairs that land above it
```

**Fourteen out of two thousand one hundred and seventy-seven.** The repair machinery is not idle and
it is not broken: it re-sends, continuously, ranges that by construction cannot move the frontier the
stalled stream is waiting on. That is why every counter this file has quoted since round 43 looked
healthy — `retx` grows, `posted` equals it, the peer accepts everything — and the transfer still stops.

It also explains the previous entry: the stale scan added to the acknowledgement path **never fires**,
because the timer is doing the declaring (3 112 retransmits in that run came from there). The timer's
scan takes records older than the loss delay in number order, and the records that cover a frontier
sitting a megabyte into the stream are not the oldest ones — the oldest are their predecessors, whose
bytes the peer already acknowledged by prefix, so their repairs are skipped as below the base (round
53's fix). The one range that matters is neither the oldest nor the newest.

So the next change is in the declaration's *choice*, not in its trigger: when the oldest records are
all below the frontier, the scan has to reach the record that **covers** it — the range that starts at
or before the base and ends after it — and declare that one, every time the frontier has not moved for
a round trip.

### The parked writer, and the record nothing could ever declare lost (2026-11-05)

The per-stream instrument fires on the first failing run: **one writer parked for 11 880 ms**, and the
line beside it names the bound:

```
lane=3 parked=1 oldest=11596ms cwnd=63403 flight=527868 base=ack=1533710 below=0 largest=5821
```

`window = cwnd − flight = 0`: the flight is eight to eleven times the window, so every write on that
stream is refused and its loop parks. The flight cannot retire because **`below` is zero** — the
cumulative path retires nothing at all — and the bitmap retires only `largest − 64 ..= largest`. The
byte hole the frontier sits on corresponds to a packet number hundreds of numbers below the window, so
it is **in neither mechanism**: never acknowledged, never declared lost, never re-sent.

`on_timeout` does scan the whole flight for records older than the loss delay and declares them stale —
but the timer is **armed from the newest activity**, and a lane carrying four streams always has newer
activity. On a busy lane the timer may never fire, so the only loss declarations that happen are the
bitmap's, which cannot reach the record that matters.

The stale scan now also runs on the acknowledgement path, restricted to the records the bitmap cannot
reach (`number < largest − 64`, older than the loss delay, eight per call). It is kept as a correctness
fix: a record outside the window is otherwise unrecoverable by construction.

Measured on twelve runs: **six complete**, with partials at 8 169 984 (the closest this cycle has come
— 97.4 %), 4 103 168, 286 720 and three at 465 920. Six is the baseline, so no improvement is claimed.

So declaring the record lost is not sufficient. The next question is one number: whether the range a
stale declaration repairs actually **covers** the byte the frontier is stuck on, or sits above it — the
same question the repair counters asked in round 43 and never answered for a declared-stale range.

### The stall instrument is blind to a parked writer on a busy lane (2026-11-05)

Both ends' group lines are in one file and they show the freeze from the sending side:

```
group 1: sourced 4073984 -> 4139520 -> 4172288 (frozen) | written 160768 -> ... -> 3670016 (frozen)
```

`sourced` — bytes this group read **from its source** — freezes at 4.17 MB while the visitor still has
eight mebibytes to give. So the fault is in the `send_loop`, not in the receiving side that every
earlier entry examined: the loop stopped reading its source.

The loop parks in `StripeSender::poll_send`, whose `poll_write` reaches `Conn::write`, and `write`
answers 0 when `room = credit.min(window).min(held)` is zero — the congestion window or the peer's
credit. `write` does set `unsent_at` on a short write, which is what `Conn::waiting` reports… and the
stall line still never printed in any of these runs.

**That is a blind spot in the instrument, not in the counter.** The pump's stall line needs a pass that
built *nothing* while bytes were queued. A lane carrying four streams is never idle: three of them keep
producing packets, so the pass always builds something, and the one parked writer is invisible — for
hundreds of seconds, in every failing run this cycle.

So the loop closes as a fixed point: a pinned watermark means records do not retire, a flight that does
not retire keeps `window` at zero, a zero window parks the send loop, a parked loop reads no source, no
source means no new data, no new data means no new acknowledgements, and no acknowledgements leave the
watermark pinned. Every counter in the carrier is consistent with that and every instrument pointed at
the wire agrees there is nothing wrong with the wire.

The next instrument is the missing one: **a line for a strand's writer parked while the lane is still
building packets** — `Conn::waiting` already knows the age; what is missing is reporting it per stream
rather than only when the whole pass is empty.

### The echo is excluded for the third time, now on a metric that can resolve it (2026-11-05)

The previous entry's first candidate was the test's own echo: `io::copy` over both halves of a socket
cannot read while it is blocked writing, so a carrier that applies backpressure could stall it against
itself, and the symptom would be exactly what the group line shows — no gap, and a source that stopped
producing.

The decoupled echo (reader → bounded queue → writer) was measured on the bytes-delivered metric:
**six complete of twelve**, with partials at 3 775 488, 4 398 080, 4 398 080, 1 481 728, 1 867 776 and
302 080. The baseline is thirteen of twenty-four, whose two batches read seven and six.

**Six is the baseline.** So the echo is not the cause — and this is the third time it has been
measured, the first two on eight-run samples that could not have resolved it either way. Reverted.

What that leaves is the previous entry's second candidate, one hop further out: the **client's** group
stopped reading its source. The instrument for it is already installed — `sourced` per group — so the
next run reads the client's own group state at the moment the server's group goes idle.

### The group is idle, not stuck: `delivered` equals `highest` (2026-11-05)

A per-group counter of bytes read **from the group's source** settles the direction of the fault:

```
group 1: sourced=4172288 written=3670016 highest=114 delivered=114 idle_ms=860
group 2: sourced=3702784 written=3844608 highest=122 delivered=118 idle_ms=3635
```

Group 1 has **no gap at all**: `delivered` equals `highest` (114), so the reorder loop has released
every frame it has seen and is waiting for a frame that has not been sent. The visitor's byte count at
the stop was 3 670 016, which is exactly `written` — so the visitor stopped reading because the group
stopped writing, and the group stopped writing because nothing more arrived.

So the stall is **upstream of the receiving group**: the peer's `send_loop` — whose source is the echo
backend — stopped producing. Group 1's own `sourced` (4.17 MB) is its *other* direction and was still
moving.

That is a different shape from every entry before it in this file, which all assumed a *gap* in the
reorder map. There is no gap: the pipeline is simply empty.

Two candidates, and the next run separates them:

- **the echo backend stopped**: the test's `io::copy` echo cannot read while it is blocked writing, so
  a carrier that applies backpressure can stall it against itself. This file has "refuted" that twice
  on eight-run samples — comparisons that could not resolve anything, as the last two rounds showed —
  so it deserves a proper A/B on the bytes-delivered metric;
- **the client's group stopped reading its source**: the same question one hop further out.

### All four stripes stop together, so the stall is the source (2026-11-05)

The stall line carries a number that had not been read carefully:
`stripe group stalled behind sequence 123 with 1 frame(s) parked`. One frame parked, and `highest`
125 — so the reorder loop is missing **one** frame and has only **one** frame waiting behind it.
With four stripes that means the group's source stopped after 125 frames in total: the other stripes
did not run ahead and pile up, they stopped too.

That dismantles the last version of the story in this file. It is not one stripe whose carrier
stalled while the rest carried on; at the moment of every partial stop the whole group is at the same
frame, which means **the thing feeding it stopped producing**.

The feeder is the forwarding loop: it reads the visitor (on the server) or the backend (on the client)
and writes frames into the group. For it to stop producing while the carrier is healthy — built equals
posted, the peer inserts bytes, nothing is refused, and **no stall line ever fires** — it must be
parked on its source read, and the source must be a socket with nothing in it. A visitor that wants to
send 8 MiB and whose socket is empty is a visitor whose bytes the tool has already read… or a visitor
the tool has stopped reading, which is the same thing from the counters' point of view.

So the next instrument is on the feeder: **bytes read from the group's source per second**, per group,
under the stats switch. If that number is zero at a stall while the visitor still has bytes to send,
the tool stopped reading its visitor; if it is zero and the visitor has nothing left, the visitor
stopped writing and the question moves to the harness's own writer.

### Naming the laggard stream: no change either (2026-11-05)

The stall's two clusters — 455 KiB and 3.5–6.9 MB — put the earliest one at frame 14, and fourteen
mod four is stripe 2, which is the stripe on the lane whose watermark read zero. So the story this
round tested was: one lane loses its first packet, its watermark is pinned at zero for the
connection's life, its records retire only through the 64-bit window, and once the window passes a
record that lane stops delivering.

The escape from a pinned watermark is the byte prefix, and it names one stream per acknowledgement.
Round-robin over the live streams made it worse (two of eight against five); naming the **laggard** —
the stream whose frontier is furthest behind — is the version that always helps the stream that needs
help. Measured on twelve runs: **six complete, and the partials at 465 920, 531 456, 3 185 664,
4 365 312, 4 725 760 and 7 347 200**.

The baseline is thirteen of twenty-four complete, and the two twelve-run batches that make it up read
seven and six. **Six is the baseline.** No improvement, reverted.

That is the sixth mechanism excluded for this stall — after the RTO, the socket queue, the retirement
past the peer's word, the sealed-payload clamp, the `AHEAD` window and the round-robin prefix — and
every one of them was excluded by a measurement rather than by an argument. The next thing to look at
is not the acknowledgement at all: it is the stripe layer's own read loop, because every partial stop
so far has been reported there (`stripe group stalled behind sequence N`) and the carrier's counters
have been healthy or merely pinned in every case.

### The baseline's own scatter: 13 of 24 complete (2026-11-05)

The twelve-run baseline was repeated on the same build, which is the first thing any A/B on this
metric needs — the metric's own scatter:

| batch | complete (8 388 608) | partials |
|---|---|---|
| first | 7 of 12 | 6 859 264 · 5 250 048 · 4 824 064 · 4 365 312 · 465 920 |
| repeat | 6 of 12 | 3 942 912 · 3 844 608 · 3 702 784 · 3 578 880 · 465 920 · 465 920 |

**Combined: 13 of 24 complete (54 %), eleven partials in two clusters — three at 465 920 bytes (455
KiB) and eight between 3.5 and 6.9 MB.**

So the floor for any change on this path is a completion rate that moves well outside 13/24: the
binomial scatter of a 54 % rate over twenty-four runs is roughly ±20 points, which means a change has
to take the path to the high seventies before it can be called an improvement, or the partials have to
shift clearly — all eight of the middle cluster up, not two of them.

That is the standard every stride change from here is judged by, and it is stricter than the eight-runs
comparisons that produced three "no difference" verdicts in a row.

### The stride baseline is bytes delivered, not a pass rate (2026-11-05)

Twelve runs of the sealed striped test — `MOLEHILL_MHD_SEAL=1 cargo test --test integration_test --
--test-threads=1 striped_data_channels`, eight runs a side is not enough to resolve anything around
fifty percent — give a distribution rather than a coin:

| delivered | runs |
|---|---|
| 8 388 608 (the whole transfer) | **7** |
| 6 859 264 | 1 |
| 5 250 048 | 1 |
| 4 824 064 | 1 |
| 4 365 312 | 1 |
| 465 920 | 1 |

So the baseline is **seven of twelve complete, and five partials spread from 0.47 MB to 6.9 MB**. That
is the right metric for this work from here on: the byte count carries about four bits of information
per run instead of one, so a change can be judged on the same twelve runs that a pass rate cannot
resolve. Fisher's exact test on eight runs a side, which is what the last few rounds used, can only
resolve differences of about forty-five points — which is why three separate changes were each
measured as "three of eight against five of eight" and none of them could be told apart from noise.

Every stride measurement from here states both numbers: how many runs completed, and where the
partials stopped.

### The watermark is at zero for the connection's life, and rotating the prefix is worse (2026-11-05)

Two more results, one a structural fact and one a refuted fix.

**Structural.** The sender's own highest issued number and the peer's `largest`, side by side:

```
lane=2 own_last=4639 peer_largest=4512 below=0 base=1925414 num=4596
lane=1 own_last=3382 peer_largest=3357 below=0 base=2047664 num=3358
lane=0 own_last=3900 peer_largest=3875 below=0 base=2089648 num=3876
```

`own_last` and `peer_largest` are close — the numbers *are* getting through — and **`below` is zero on
every one of them**: the peer's cumulative packet watermark has never advanced past 0, for the
connection's whole life. Numbering starts at 0, so `below = 0` means **packet 0 never arrived**: one
lost first packet pins the watermark for ever, exactly as `wire::ACK` documents, and from then on
every retirement depends on the 64-bit window sliding past each record.

**Refuted fix.** The documented mitigation is the byte prefix, and it names one stream per
acknowledgement. It is set to the stream that just received a frame, so a stream that has *stopped*
receiving is never named again. Rotating the named stream round-robin across live streams looked like
the obvious repair; measured, it takes the sealed striped pass rate from **five of eight to two of
eight**. Naming a stream whose frontier has not changed is a no-op for the peer, and the stream that
needed the update gets it one time in N. Reverted.

So the prefix-starvation theory is out as well, and the mechanism that remains is the one the format
documents: a single packet lost at the start of a connection, a watermark stuck at zero, and every
stream's retirement leaning on a 64-bit window that cannot carry a long-lived hole.

### Built equals posted, and the wider window does not help (2026-11-05)

Two of the three candidates from the previous entry are now measured and both are out.

**Nothing is built and thrown away.** Per-second datagram counts, summed over a failing run:
**built 7 730, posted 7 730** — exactly equal. So every packet the sender recorded did reach the
socket, and the pump's run handling is not the defect.

**The `AHEAD` bound is not it either.** Raising the receiver's out-of-order window from 256 to
16 384 — enough to cover the largest flight a 16 MiB buffer can hold in packets — changes the sealed
striped pass rate from five of eight to **four of eight**. No improvement, inside noise, and it costs
memory; reverted.

So the facts that now have to be explained together are these, and they are narrower than ever:

- every packet is posted (7 730 = 7 730);
- the peer keeps **inserting** bytes (117 KB a second in the run before, up to 2 MB of total inserts
  in this one);
- the peer's `largest` and `below` stay **frozen hundreds of numbers** below the packet that covers
  the frozen frontier, with its bitmap all ones;
- `retx == posted`, so the repairs the sender sends are exactly the repairs it intends;
- the hole sits at a byte offset that two live records cover, and neither is ever acknowledged.

A peer that inserts bytes but never advances its marks is receiving packets whose numbers it does not
record as new. With the window wide enough that cannot be the gap set. The next instrument is
therefore on the *receive* side of the marks: how many packets `AckSet::arrived` accepted as **new**
versus as **duplicates**, per second, beside the bytes inserted.

### The peer's `largest` is below the packet that carries the frozen bytes (2026-11-05)

Reading `largest` — the one mark this cycle had never printed — settles what `Ack::contains` was
being asked and answers it in the negative:

```
lane=0 base=994110 num=1785 below=1760 largest=1759
lane=1 base=983348 num=1761 below=1761 largest=1760
lane=2 base=983348 num=1804 below=1779 largest=1778
```

**The peer's highest-seen packet number is below the number of the packet whose range covers the
frozen frontier.** So that packet was recorded as sent by the sender, and the peer never received it
— and because `largest` cannot advance past a number it has not seen, nothing above it can ever be
acknowledged, and the sender's gap rule (which compares against `largest`) can never declare them
lost either.

Meanwhile the receive path is alive: 117 KB a second are being inserted, which by these numbers can
only be duplicates of ranges at or below `largest` — the repairs of old data — while every packet
numbered above it fails to arrive.

Two candidate mechanisms, and this round did not separate them:

- **the `AHEAD` bound.** `AckSet::AHEAD` is 256 and the gap set drops arrivals beyond it, by design,
  so that a peer far ahead of a hole has its data re-sent rather than tracked. But a re-send takes a
  *new* number from the same monotonic counter, so with the sender's numbers already thousands past
  the hole, every re-send is discarded the same way. That is a deadlock by construction — and the
  observed `largest` sitting *below* the hole is not quite its signature, so it is a candidate and
  not a finding;
- **a packet recorded and never posted.** `next == written`, `flight` holds hundreds of kilobytes,
  and the pump logs no error — but nothing yet counts built datagrams against posted ones.

The next instrument separates them in one run: **datagrams built versus posted per second**, beside
the peer's `largest`. If built exceeds posted the discard is in the pump; if they are equal, the
packets left the socket and the `AHEAD` trap is what took them.

### The receiver inserts 117 KB while its frontier stands still (2026-11-05)

A per-stream counter of bytes inserted into the receive buffer, summed per lane, answers the last
ambiguity of the previous entry:

```
lane=0 inserted 1279698 -> 1397002 (+117304) | base 994110 -> 994110 | ack 994110 -> 994110 | retx 1820 -> 1996
lane=2 inserted 1782126 -> 1899430 (+117304) | base 983348 -> 983348 | ack 983348 -> 983348 | retx 1526 -> 1834
```

So the repairs **are** arriving and being inserted — 117 KB between two samples, on two lanes with
*identical* deltas, which is what re-sending the same fixed set of ranges every second looks like —
and the byte frontier does not move. The receiver is confirming, from its own side, the conclusion
the sender's counters reached in round 43: **the repairs land above the hole.**

The packet marks say the same thing once more, with the numbers side by side:

```
lane=0 base=994110 ack=994110 below=1760 bits=ffffffffffffffff num=1785 covering=2 pending=1 at=1463326
```

The record covering the frozen frontier is packet **1785**, the peer's watermark is **1760**, and its
bitmap is all ones — so by `Ack::contains` the peer *has* packet 1785, and the sender should have
retired the range, absorbed it into `acked`, and advanced `base` through it. It did not. Two records
cover the frontier and neither was absorbed; one repair is owed a megabyte higher.

So the disagreement is now between two functions in one file: `Ack::contains` says the covering
packet arrived, and the retirement path did not act on it. The next instrument is one line inside
`Recovery::on_ack` for that number — whether it was still in `in_flight` when the ack arrived, and
what `contains` answered — and it is one run away.

### One stream's prefix per acknowledgement, and the stream that needs it stops being named (2026-11-05)

`wire.rs` documents this failure mode and its mitigation in the same paragraph: a packet number is
never retransmitted under the same number, so one real drop stops `below` for the life of the
connection, everything that scrolls out of the 64-bit window is declared lost, its record is
forgotten, and the acknowledgement it would have carried lands nowhere. The mitigation is the byte
prefix: twelve bytes per packet naming one stream's frontier, monotonic across losses.

Reading the sender of that field:

```
    /// The stream whose arrived prefix rides this end's acknowledgements.
    arrived_stream: u32,
    /// How many of that stream's bytes arrived with no hole.
    arrived_prefix: u64,
```

and it is set to **whichever stream last received a frame**. On a lane carrying four stripes that
means the acknowledgement names the stripe that moved most recently — and a stripe that has stopped
receiving, which is exactly the one whose frontier is stuck, is **never named again**. Its last
reported prefix is frozen, `advance_to(prefix)` becomes a no-op, and the only remaining mechanism is
the 64-bit bitmap the paragraph above says cannot carry it.

That is a real limitation of the current format rather than a bookkeeping slip, and it matches the
observed shape: four stripes, three of them reporting a frontier that does not move, `retx == posted`
because the repairs are of ranges the peer's prefix never mentions.

It is not yet the whole cause, and this file should not claim it is: in the failing run the peer's
reported prefix for the stalled stream **equals** the sender's frontier (48 bytes), so the peer
genuinely holds nothing beyond that byte. Rotating the named stream would therefore not move it —
the bytes are not there.

So the last ambiguity is one counter, on the peer, per stream: how many bytes `RecvBuf` **inserts**
per second, beside the sender's posted repairs for that stream. If inserts are zero while repairs go
out, the packets are not arriving; if inserts are non-zero and `arrived()` does not move, the insert
path has a hole. Either answer ends the inference.

### The watermark never leaves zero: the opening packet of a stream is never sent (2026-11-05)

The stall line the stripe layer already writes names the frame
(`stripe group stalled behind sequence 123 with 1 frame(s) parked`, and 123 mod 4 is stripe 3), and
the window line names the stream:

```
lane=2 stream=5 base=48 next=32826 covering=3 num=10 below=0 pending=0 retx=50 posted=50
lane=0 stream=5 base=48 next=24634 covering=3 num=10 below=0 retx=38 posted=38
lane=1 stream=5 base=48 next=32826 covering=3 num=10 below=0 retx=25 posted=25
```

Three readings, and together they name a defect this cycle has already fixed twice on other paths:

- **`below = 0` while all sixty-four bitmap bits are set.** The peer has acknowledged sixty-four
  packets and its cumulative packet watermark has never advanced past zero. That is only possible if
  the packet numbered at the very start of these streams **never arrived** — the bitmap covers the
  64 most recent, so everything older is invisible, and retirement leans entirely on that window;
- **`base = 48`** on all three lanes: the byte frontier stopped after 48 bytes while `next` is thirty
  thousand. So the peer holds 48 bytes and nothing more;
- **`retx == posted`** on every one (50/50, 38/38, 25/25): each declaration produced its repair, so
  the repair machinery is working — it is repairing ranges the peer cannot use, because the hole
  sits below the bitmap's reach.

So this is the same class as the two never-sent packet numbers already fixed (a refused packet and a
failed seal each consuming a number), one level further out: **a number is consumed without a packet
going out, at a stream's opening.** That poisons the watermark for the connection's life, and once
64 packets have passed, the hole is out of the bitmap's reach and the stream can never be
acknowledged again — a stall that no repair can fix, which is exactly what the counters show.

The next check is one counter: per stream, packet numbers **consumed** versus packets **posted**. The
two never-sent-number bugs were both found by reasoning about that identity; measuring it directly
would find the third without another round of inference.

### The early stall has a different signature: a group stuck at frame 124 and a watermark at zero (2026-11-05)

After the `arrived()` fix the sealed striped test passes five of eight, and the three failures stop
much earlier than the ones that fix addressed. Their instruments read:

```
group 1: highest=125 delivered=123 written=3975680 idle_ms=1848
lane=0  base=1007974 next=1040752 covering=1 num=2228 below=0 bits=ffffffffffffffff pending=0
```

Three things are new here and none of them is the shape just fixed:

- the group stalls at **frame 124** with only 125 frames ever written, so this is the *first*
  megabyte of a transfer, not a long transfer's tail;
- `idle_ms` 1 848 — the group stopped moving about two seconds before the last sample, and the
  visitor's byte count froze at exactly `written`;
- one lane's peer reports **`below = 0`** with all sixty-four bitmap bits set: it has acknowledged
  sixty-four packets without ever advancing its cumulative packet watermark. Retirement by prefix is
  impossible on that lane; only the bitmap path can retire anything, and `base` sits a megabyte
  ahead of where prefix-based retirement would leave it.

So this stall is not the same defect, or not only it. What is missing to finish the diagnosis is one
mapping: **which lane and stream carry the frame the group is waiting for**. The group knows its
stripe count and the reorder loop knows the gap; the lanes know their stream ids; nothing ties them
together in a log line. The next change is that tie — one line at group start naming each stripe's
stream, and one at a gap naming the frame and the stripe it should have come from.

### Fixed: the arrival frontier walked only its first piece (2026-11-05)

`RecvBuf::arrived()` reported `max(first_piece_end, read)` — the first piece and nothing else. A
32 KiB stripe frame arrives as twenty-five sealed packets, so the frontier advanced by one piece per
read and could not move at all while the reader waited for a frame the reorder loop would not
release. That is the shape the marks described: the peer's bitmap said the covering packet had
arrived (`below` at its number, all sixty-four bits set) while the byte frontier stood still.

It now walks the contiguous chain from `read`, stopping at the first hole.

Measured on the sealed striped test, eight runs each way:

| | pass | fail |
|---|---|---|
| before | **3 of 8** (this cycle, after the two packet-number fixes) | 5 |
| after | **5 of 8** | 3 |

and the unsealed path is unchanged at 5 of 5.

Not cured: the three remaining failures stop at 465 920 / 433 152 / 465 920 bytes — the *earliest*
stopping point this file has recorded, from the very first round of the cycle — so they are a
different stall from the one this fix addressed, and the next run should be read with the same
instruments already installed (the group state line, the covering packet number, and the peer's
marks).

### The peer says the covering packet arrived, and its byte prefix does not move (2026-11-05)

Two facts added — the packet number of the record covering the stalled frontier, and the peer's
`Ack { below, bits }` — and the previous entry's conclusion had to be corrected on the way: in the
failing run there was **no** sample with a stalled frontier and nothing covering it. Every stalled
sample had two to four records covering the frontier, so something *is* owed there.

What the marks say, in a stalled sample:

```
lane=0 base=1247424 next=2035838 covering=2 num=4477 below=4477 bits=ffffffffffffffff
```

- **`num = 4477`**, the packet whose range covers the frozen frontier;
- **`below = 4477`**: every packet numbered below it arrived, by the peer's own word;
- **`bits = 0xffff…f`**: all sixty-four numbers below the watermark arrived too.

So the peer reports the covering packet as **arrived**, while its byte-space prefix (`arrived()`)
stays frozen at `base`, and the sender never retires that range. Both ends agree on the packet and
disagree on the bytes in it.

That is a much sharper statement than the last one and it moves the search into one seam: how an
arrived packet's `SentRange` becomes a byte-space acknowledgement. On the sender that is
`SendBuf::ack(offset, len)`, which absorbs `[offset, offset+len)` and then advances `base` while
`acked` covers it contiguously; on the receiver it is `RecvBuf::arrived()`, which reports
`max(first_piece_end, read)` — **only the first piece**, never walking a contiguous chain of them.

`arrived()` is the more suspicious of the two now: a frame's bytes arrive in many pieces (a 32 KiB
stripe frame is twenty-five sealed packets), and a frontier that advances by one piece per *read*
cannot move while the reader is waiting for a frame the reorder loop will not release — which is
exactly the stall's shape.

The next change is to make `arrived()` walk the contiguous chain from `read` and count every piece
it passes, then measure the sealed striped pass rate again: before this cycle's fixes it was two to
three of eight, and after them three to four.

### The sender repairs above the frontier and never the hole itself (2026-11-05)

One line from the previous run had the answer in it and was read too quickly:

```
lane=3 base=196716 next=983388 ack=196716 repair_at=783236 pending=1
```

**The repair queue's head is 783 236 and the frontier is 196 716.** So the sender is not short of
work — it is repairing a range **well above** the hole — and the hole at the frontier has **no
obligation at all**. That is why the queue reads empty at the other samples: the range the peer is
waiting for is never in it.

So the mechanism narrows to the **declaration** of a loss, which happens in exactly two places: the
timer (`on_timeout`, oldest tracked packet) and the acknowledgement path (the ranges a peer's
`AckSet` says it is missing). Neither has ever declared the range that covers the frontier.

Three facts now bound it:

- the peer **refuses nothing**: `datagrams refused` sums all six reasons and never prints, so it is
  not `over_window`, not a retired stream, not a seal failure;
- the host's own UDP counters read **zero** `InErrors`, `RcvbufErrors` and `SndbufErrors`, so
  nothing was dropped by a full receive buffer either;
- `repair_sent` is called only where a packet is **built**, and `send_run(...).await?` aborts the
  pump on a post error rather than discarding quietly — so a consumed obligation did reach the
  socket.

Which leaves the one place not yet measured: **why the range covering the frontier is never
declared lost.** The next instrument is the peer's `Ack { prefix, blocks }` and the sender's
`in_flight` keys, side by side for the stalled stream, for one second. If the peer's blocks cover
the frontier's range while its prefix sits below it, the peer is telling the sender it *has* those
bytes — and then the bug is in what the peer puts in `blocks`, not in what the sender does with it.

### The repair queue is empty while the frontier is stuck: obligations are consumed, not delivered (2026-11-05)

The user chose to keep chasing it, so two more facts were added to the window line — the repair
queue's **head** and its **length** — and they answer the question the previous entry could not:

```
lane=3 base=957748 next=2013484 ack=957748 repair_at=0 pending=0 posted=538 retx=1032
lane=2 base=954164 next=2009900 ack=954164 repair_at=0 pending=0 posted=560 retx=1076
```

- `base == ack` again, frozen at the peer's word;
- `next` a megabyte ahead: everything was sent;
- **`pending=0` and `repair_at=0`**: the repair queue is **empty** — the sender believes it owes
  nothing at all;
- and **`retx` (1 032 declarations) is twice `posted` (538 repair packets)**: obligations are being
  created and then consumed without a packet reaching the wire for them.

So the mechanism is no longer a mystery of selection: **an obligation is spent without the bytes
being posted.** `repair_sent` trims a range when a packet for it is *built*; if that packet never
reaches the socket — a built packet discarded before the post — the range is gone, the peer never
sees it, and its frontier can never move past it.

That is the last thing to confirm, and it is one counter: **packets built versus packets posted**,
per second, on the lane. `stats::note_post` already counts the post; the build side needs the same.
If built exceeds posted during a stall, the discard is the bug and it lives in the pump's run
handling — a much smaller place than the twelve the cycle has searched.

### Stop and ask: the stall has outlived three attempts and every named suspect (2026-11-05)

`AGENTS.md` §9 says to stop after three failed attempts on one problem, write the findings down
and ask. This is that point, and this entry is the account.

What is **established** about the stall (sealed striped, and the production wedge — same shape):

- the reorder loop of one stripe group sits on **one missing frame** while the readers have seen
  up to fifty frames beyond it (`highest` 254, `delivered` 122);
- that stripe is one mhd stream, and it stops delivering while the other three on the same lane
  carry on (frames 124–254 arrive);
- the stalled stream's frontier `base` equals the peer's last cumulative `ack` **to the byte**, on
  two different runs and two different lanes — so nothing is misretired and the peer's word is
  honest;
- `next == written`: nothing is left unsent;
- repairs are **posted** (1 120 of 2 030 declarations) and the peer **refuses nothing**;
- `flight` stays at hundreds of kilobytes the peer never acknowledges.

What has been **refuted**, each by its own measurement: an RTO (the slow-open distribution is not
quantised), a socket receive queue (`Recv-Q` 0 across thirty samples), a retirement past the
peer's word (`base == ack`), a peer reporting bytes it lacks (same), the sealed-payload clamp
(the range is recorded with the clamped length), `SendBuf::trim` failing to prune stale repairs
(it prunes them), and the receiver dropping the frames as retired-stream traffic (four such drops
in a whole run, all on one id at startup).

So the remaining contradiction is exact and I have not found its cause: **the peer's first missing
byte is at `base`, the sender posts repairs continuously, the peer refuses nothing, and the
peer's frontier never moves** — therefore the byte at `base` is not in the repairs that go out,
and nothing in the sender's bookkeeping says so.

Three attempts on this have failed (the frontier pair, the posted-vs-declared pair, and the
`next_repair` pruning read). Per the rule, this stops here and asks the human which way to spend
the next rounds.

### Repairs are posted, the peer accepts everything, and the missing byte is never in them (2026-11-05)

Two more counters separate "declared lost" (a decision) from "repair packet posted" (a fact), and
at a stall they read:

```
lane=2 base=950570 next=2032244 written=2032244 retx=2030 posted=1120 ack=950570 flight=469216
```

So the repairs *are* going out — 1 120 of them against 2 030 declarations — the peer refuses
nothing, and:

- **`base` equals `ack` again**, to the byte, on a different run and lane: the frontier matches the
  peer's word, so retirement is not retiring anything the peer lacks;
- **`next == written`**: nothing is left to send;
- **`flight` is 469 KB**: the sender still holds records the peer has not acknowledged.

Put together, the picture is now narrow enough to state as a contradiction: the peer's first
missing byte is at 950 570, the sender posts repairs continuously, and the peer's frontier never
moves — so **the byte at 950 570 is not in any repair packet that goes out**. Nothing is lost on
the wire (the peer refuses nothing) and nothing is misretired; the repair *selection* is offering
ranges that do not include the one byte everything is waiting for.

That is the last place in this path that has not been measured, and it is one function:
`next_repair` takes the lowest key in `SendBuf::repairs`, clamps it up to `base`, and returns
`None` when the clamped range is empty — without ever removing that entry. A `repairs` map whose
lowest key sits *below* `base` therefore returns `None` for ever while higher repairs are trimmed
away by `repair_sent`, which is exactly a stream that keeps posting repairs and never fills its
frontier's hole.

The next change is to make `next_repair` skip entries that are entirely below `base` (and drop
them), and to count the times it had to skip: a number that is non-zero at a stall confirms the
hole was unreachable by construction.

### The frontier and the peer's word are identical, so retirement is not the bug (2026-11-05)

The window line now carries `worst_base` (the stream's delivery frontier) and
`last_ack_prefix` (the peer's last cumulative word), and at a stall they read:

```
lane=3 cwnd=262144 flight=997084 worst_base=1309660 worst_next=2039422
       worst_written=2039422 worst_retransmits=2108 last_ack_prefix=1309660
```

**`base` and `ack_prefix` are equal to the byte.** So the two candidates this file named
are both excluded: the sender has not retired a range the peer lacks, and the peer has not
reported bytes it does not hold. `next == written` says everything has been sent, `retx=2108`
says repairs are still going out, `flight` is nearly a mebibyte — and the peer's word does not
move past 1 309 660.

So the peer's frontier is frozen at a point where **the sender believes it owes nothing there**:
the repairs it does send are of *other* ranges. The bytes the peer is waiting for are not being
re-sent, and the range that covers them is in the sender's live set (it is above `base`) without
ever being declared lost.

Two instrument errors were found and fixed on the way, both of the same family as the rest of this
file: `worst_stream()` filtered on *unsent* bytes, so it reported "no worst stream" at a stall
whose stream had caught `next` up with `written`; and the window line's default `0` could not be
told from a real stream id `0`.

The next question is narrow: which live range covers the frozen offset, why it is never declared
lost, and whether its repair is being skipped by the scheduler's `next_repair` — the one place
that decides what a stream with nothing unsent is still owed.

### The stalled lane repairs for ever and retires nothing (2026-11-05)

The per-second window line now carries the worst stream's own numbers (`worst_next`,
`worst_written`, `worst_unsent`, `worst_retransmits`), and the first sealed failure it caught
reads:

```
lane=1 cwnd=20235 flight=788414 worst_next=2065022 worst_written=2065022
       worst_unsent=1081674 worst_retransmits=1928
writes refused, by the bound that refused credit=0 window=0..14 aged=9 opening=0
```

Four facts, and together they name the mechanism:

- **the flight is thirty-nine times the window** (788 KB against 20 KB), so the lane refuses every
  write: `next == written` says the writer has nothing more to give, and what it did give is
  stuck in flight;
- **the stream has repaired 1 928 times** — a repair loop, not a stall for want of work;
- **the age gate is closed** (`aged=9` refusals a second), which is the gate doing its job on a
  flight that never drains, and is also why no *new* data could paper over the hole;
- **the peer rejects nothing** — `datagrams refused` never prints in the whole run — and sealing
  is healthy throughout (`sealed_sent` 1 300/s, `unsealed_tags=0`, `no_key=0`).

So the sender re-sends, the peer accepts every datagram it receives, and **no record retires**.
The fault is therefore not the wire and not the seal: it is either the peer's acknowledgement —
its `AckSet` not covering ranges it has accepted — or the sender's retirement, which fails to
clear a record whose bytes the peer reports having.

The next instrument is that pair, for the stuck stream: the oldest unretired range (offset, len)
on the sender and the peer's last `Ack { prefix, blocks }`. Whichever of the two is wrong will say
so in one line, and it is the same pair the production wedge needs.

### The stall is one stream, one frame: `highest` 254, `delivered` 122 (2026-11-05)

A group's state is now reported once a second with the stats switch on
(`spawn_group_monitor`), because the line at a group's *end* cannot describe a stall — a stalled
group never reaches its end, which is why this took several rounds.

The first sealed failure it caught:

| group | highest | delivered | written | idle |
|---|---|---|---|---|
| 2 | **254** | **122** | **3 910 144** | 4.1 s → 6.2 s, growing |
| 3 | 254 | 254 | 8 268 288 | finished |
| 1 | 258 | 231 | 7 514 624 | still moving |

So the readers of group 2 have **seen frame 254** and the reorder loop has **released frame 122**:
frames 123 through 254 are sitting in the reorder map, and the loop is waiting for **one missing
frame, sequence 123**, while `written` stays frozen.

That is a precise statement and a new one: the stall is **one frame on one stripe**, and because a
stripe is one mhd stream, it is **one mhd stream that stops delivering** while the other three on
the same lane carry frames 124–254 without trouble. It also rules out the reorder loop itself: it
is doing exactly what it should with a gap, and the bytes it is waiting for never arrive.

So the defect is inside a single stream's delivery on a healthy lane — the same shape the
production wedge has (four bulk connections, one or more of which stop while the rest move). The
next instrument is that stream's own account at the stall: its `next`/`written`/`retransmits`,
its `AckSet` frontier, and whether the peer's cumulative acknowledgement has advanced past the
gap. If the frontier has passed it, the sender believes the missing bytes are delivered and no
repair will ever be asked for; that is the one failure mode that explains a permanent stall with
nothing reported.

### The sealed striped failure does not reproduce in-process, and the attempt taught a lesson (2026-11-05)

Three tests were added, and the third one is an honest negative.

- `four_sealed_streams_carry_thirty_two_kib_frames` — four sealed streams, each written a **32 KiB
  frame at a time** (what the stripe layer does, and the shape no unit test had), 1 MiB per
  stream: **passes**, byte-exact.
- `frames_through_loss(sealed)` and its two tests — the same transfer with one datagram in five
  hundred dropped in each direction, sealed and unsealed: **both pass**.

The first version of the lossy test **failed** (stream 3 stopped at 165 293 of 262 144 bytes) and
looked like the reproduction this cycle wanted — four streams, frames, loss, a stall. It was the
harness: the loop advanced the clock but never called `on_timeout`, so a lost datagram was never
re-sent. The carrier's own account at the stall said so plainly in hindsight — `cwnd=262144`,
`flight=291384`, `backlog_streams=0`, three streams complete — a window closed by a flight that
nothing was repairing. With the timer driven the same test passes in 0.01 s.

So the lesson is the same family as the others in this file: **a stall is reproducible only if the
harness does what the runtime does**, and the missing `on_timeout` was invisible because the
transport still moved most of the bytes. Two of the twelve stalls this cycle chased could have
been this shape.

What that leaves for the sealed striped integration failure is exactly what the unit harness does
not have: the stripe layer's own loop, the echo backend, real sockets, and eight mebibytes.

### The send run is a local optimum at 44, and the lever is somewhere else (2026-11-05)

Both directions from the shipping constant were measured, one `soak` each, same build
otherwise:

| `SEND_RUN` | slow opens | of those p50 / p90 | first stage p50 / p99 | its bulk |
|---|---|---|---|---|
| 8 | 5 530 | 10.53 / **22.76** ms | 13.10 / 68.03 | 6.20 Gbit/s |
| **44** | **213** | 10.84 / 32.14 | **2.51 / 23.03** | **6.89** |
| 96 | 7 853 | 16.71 / **35.27** (max 1 619) | **58.78 / 165.64** | 3.32 |

So 44 is a **local optimum on both sides** — twenty-six times fewer slow opens than eight
packets a run, thirty-seven times fewer than ninety-six — and the first stage is three to
twenty times better at 44 than at either neighbour. The burst geometry is not the lever, and the
constant as shipped is the best of the three by a wide margin.

That is the second hypothesis about the handshake's 20–180 ms tail to be tested and rejected
(the first was an RTO, the third a socket queue). What is left is what the cycle started with:
the open is three round trips of tiny packets, and the only way to make three into one is
sealing — which is built, tested, and blocked by the striped path's deadlock.

### Smaller send bursts are worse: the A/B, and its numbers (2026-11-05)

The last hypothesis had a mechanism and a one-constant test: the sender builds up to `SEND_RUN`
packets (44, about 61 KB) per syscall, so an interactive packet that arrives mid-run waits for
the run. Reduce the run and the wait should shrink.

Measured, same build otherwise, one `soak` each:

| | `SEND_RUN = 44` | `SEND_RUN = 8` |
|---|---|---|
| slow opens in the run | **213** | **5 530** |
| of those, p50 / p90 | 10.84 / 32.14 ms | 10.53 / **22.76** ms |
| first stage p50 / p99 | **2.51 / 23.03** | **13.10 / 68.03** |
| first stage bulk | 6.89 Gbit/s | 6.20 |

So the tail's *shape* did improve — p90 32.14 to 22.76, which is the mechanism working as
predicted — and everything else got worse: **twenty-six times as many opens were slow**, the
stage's median rose fivefold and its p99 tripled. Five and a half times as many syscalls for the
same bytes is more CPU per byte, and every small packet now queues behind more processing rather
than less.

Reverted. The hypothesis was half right (a shorter run does shorten the worst wait) and the trade
is wrong by a wide margin, which is exactly what the objective's priority order — latency, then
throughput, then memory, then processor — says to check rather than assume: a change can improve
the statistic it was aimed at and lose on the metric that matters.

### The handshake's tail is neither a timer nor a queue (2026-11-05)

Two mechanisms were tested against the slow opens and both are excluded.

**Not an RTO.** `MIN_RTO_SMALL_FLIGHT` is 20 ms and the slow opens' p50 is 20.18 ms, which looked
like a lost handshake packet repaired by the timer — a distribution quantised at 20, 40, 60 ms.
It is not: the 763 slow opens decay smoothly (0–10 ms 194, 10–20 201, 20–30 158, 30–40 82,
40–50 33, and a long tail to 190). A timer produces spikes at its own period; this is a wait
proportional to something continuously varying.

**Not a socket queue.** The receive queue of every UDP socket in the server's namespace, sampled
thirty times a second apart during a load stage, read **0** every time. The receiver is keeping
up; there is nothing piled in front of the handshake's datagram at the kernel.

So the wait is inside the tool, not in the kernel: the open's three round trips are each fast
(`accept → pairing` 0.058 ms, `paired → first byte` 0.022 ms, `resume` 4–14 µs), and yet the
whole open occasionally takes 20 to 180 ms with nothing refused, nothing lost and no queue.

One more fair pair, meanwhile — the second in the cycle, and both stages passing with bulk on
both:

| stage | p50 | p99 | bulk |
|---|---|---|---|
| `clean` | 2.51 ms | **23.03** | **6.89 Gbit/s** |
| `clean#2` | 2.39 | **7.38** | **5.55 Gbit/s** |

So the fair pair exists twice now, and both times the failing reading came from the run whose
spine was faster (8.83 against 6.89). The relationship the six-run ledger found — pass below
about 8 Gbit/s, fail above — still holds, and the handshake's unexplained 20–180 ms tail is what
the failure is made of.

### The gate's one failing cell is the handshake's tail, and sealing is its fix (2026-11-05)

The sweep's failing stage decomposes cleanly, and it is not the regime the earlier entries
chased:

| cell | p50 median | p99 median | p99 p90 | verdict |
|---|---|---|---|---|
| `clean` | **3.0 ms** | **51.4** | 116.0 | fails (81.8 for the cell) |
| `clean#2` | 2.5 | 3.2 | 23.8 | passes (23.5) |

So the *median* arrival is the same in both stages — three milliseconds — and only the **tail**
differs. The earlier "bad mode" (p50 8.8–11.3, the ratchet hypothesis) is a different phenomenon
and is not what the gate is failing on.

The tail is the handshake, counted by the client's own INFO line: in that stage **102 slow
opens**, `open_us` p50 **20.18 ms**, p90 45.82, max 101.45, against three thousand arrivals —
3.4 % of them paying a 20-to-100 ms stream open, which is what a p99 of 51 ms is made of.

That closes the loop this cycle opened in round seven: the arrival's cost is its per-stream
handshake (three round trips), the handshake's tail is what pushes the first stage's p99 over
the line, and **sealing deletes two of those three round trips**. It is built, tested, and off by
default because enabling it deadlocks the striped path in about five runs out of eight — and
that deadlock is now the single bug between this cycle and a gate pass.

Two of its causes are already fixed (a refused packet and a failed seal each consuming a packet
number for ever). What remains is inside the stripe layer over sealed streams, where the packet
is clamped to `MAX_SEALED_PAYLOAD` while the frame is 32 KiB, and the reorder loop's `written`
is the byte count the visitor's EOF is measured against.

### The release gate is one SLO cell short, and it says so itself (2026-11-05)

A full-scale `sweep` on the product arm, then `just bench gate` on the record. The gate's own
verdict, verbatim:

```
coverage: 18 measured arm/scenario/cell triples
endpoint invariant: 16 samples carry a dialed endpoint
SLO: 2 clean-stage cells gated
drowned cells: 0 refused
drift: checked the run cells' slopes and wedges
capacity: l4 sustained 8 of 8 stream(s)
gate: 1 FAILURE(S)
  - SLO: l4 / timeline[clean] p99 81.8327 ms > 50.0 ms on a clean stage
```

So of everything the objective asks for, the gate now fails **one** item:

- **coverage** — every declared cell measured, nothing refused or drowned;
- **endpoint invariant** — every throughput sample dialled the tool, not the backend;
- **drift and wedge axes** — checked, clean;
- **capacity — 8 of 8**, with all eight levels inside the SLO (p99 23.4–24.4 ms on every one);
- **SLO** — `timeline[clean#2]` **passes at 23.46 ms**; `timeline[clean]` fails at **81.83 ms**.

And the run's own shape says what that failure is: the first stage carried **8.83 Gbit/s** of bulk
and the last carried none (the wedge took it), so the stage that fails is the one with the fast
spine — the same bimodality the last four soaks showed at 12.8, 16.0, 17.0 and 23.3–23.8 ms, and
the same regime the path-scaled ceiling moved from 135–291 ms into the twenties.

That is the whole of the release argument now: **one cell, in one regime, and the mechanism of
that regime's bad mode is the last thing standing between this cycle and a gate pass.** The
objective's own conditions are otherwise met in a single record for the first time — capacity,
coverage, the endpoint invariant, drift, `just check` and the L3 acceptance.

### The wedge again, this time with the carrier's counters silent (2026-11-05)

A `soak` on the build that carries the L3 fix. Its first stage is the best this cycle has
recorded — **p50 2.54 ms, p99 16.03 ms at 8.0 Gbit/s** — and its last clean stage wedges
exactly as before (`throughput_gbps` absent).

The per-visitor line, in that stage's window, and the counters beside it:

| reading | value |
|---|---|
| visitors forwarded and returned (`stop_pool=false`) | **9 486** — every probe and churn visitor |
| visitors dropped at pairing | **0** |
| pairing budgets expired | **0** |
| `mhd stalled` lines in the window | **0** |

So in this wedge the carrier is not merely quiet, it is **healthy by its own accounting**: no
unsent bytes, no unacknowledged flight, no refusals, no dropped visitors, and sixty-odd
micro-visitors a second served normally throughout. The four bulk connections are accepted,
paired and forwarding — they simply never drain, and nothing in the carrier is holding their
bytes.

That eliminates the last carrier-side explanation this file had for the wedge. What remains is
the path *before* the carrier: a forwarding loop that is neither reading its visitor (whose
socket is full, which is why `iperf3` blocks) nor writing into the carrier (which would show as
an unsent or a stall). A loop parked in neither of those places is parked on a queue between
them, and that is where the next instrument goes.

The first stage's 16.03 ms is worth recording on its own: with the path-scaled ceiling, a
Gbit/s-8 run has now read 12.8, 16.0, 17.0 and 23.3–23.8 ms, against 135–291 ms before it. The
bad mode (102–122) has not recurred in the last four runs, though four runs is not yet a claim.

### The bulk bytes are not in the carrier at all (2026-11-05)

The instrument pre-registered last round answers its first question on the first wedged
stage it sees, and the answer is not the one the previous entry guessed. During a wedged
`rtt100` (a hundred milliseconds of delay, four bulk flows, the interactive probe serving
normally):

| reading | client | server |
|---|---|---|
| receive backlog, all four lanes | **0 bytes, every second** | **0 bytes** |
| in flight | — | **0**, with `cwnd` 9.8–15.9 MB and `slow_start=false` |
| stall lines | none | none |
| bulk first-frame reads in that window | **0** | **0** |
| stripe groups started in that window | 600 (all 64-byte requests) | 600 |

So nothing has arrived at the client because **nothing ever left the server**, and nothing
left the server because it had nothing to send: `flight` is zero, its own receive backlog is
zero, and it is not refusing anything. The four bulk connections' bytes are sitting in the
**visitor's** socket, unread — while six hundred small connections through the same lanes are
served normally, in microseconds, all through the same stage.

That corrects round 13's sentence. The 697 bulk frames counted there were a **whole-run**
count compared against a **per-stage** claim — the same population error this file keeps
making, in the same direction — and in the wedged stage itself the count is zero on both
sides. The wedge is **upstream of the carrier's data path**: the tool stops reading four
bulk visitor connections, and everything after that is a consequence.

The leading suspect is now in `stripe.rs` and not in the carrier at all: `spawn_grace` arms
when **either** direction of a group ends and aborts the other after **ten seconds without
activity**. A bulk visitor that has been idle for ten seconds — which is exactly what a
hundred-millisecond shaped path produces — has its read side cut, and from then on the
visitor's socket is never drained again. That would look precisely like this, on both
carriers, and only for connections that outlive a shaped stage.

It is a hypothesis with a mechanism and a test: instrument whether `spawn_grace` fires on a
`send_loop` that is still owed bytes (the counters it prints already carry `highest` and
`delivered`; it needs the visitor's read side and the group's own byte count), and if it
does, the grace must be **conditioned on the dying direction's work being done** rather than
on the survivor being busy.

### The fair pair, at last: both clean stages with bulk, both inside the SLO (2026-11-05)

The same `soak` schedule, one hour later, does not wedge — and it is the first run in this
cycle where **both clean stages carried bulk and both met the SLO**:

| stage | p50 | p99 | throughput |
|---|---|---|---|
| `clean` (first) | 2.52 ms | **23.51** | **6.84 Gbit/s** |
| `clean#2` (last) | 2.24 ms | **3.51** | **5.95 Gbit/s** |

That is the pair the previous entry said had never existed, and it changes two sentences in
this file:

- **mhd's own first-versus-last gap is 23.5 → 3.5 ms at p99**, a factor of 6.7, with both
  inside the 50 ms limit — not the 302 → 22 and 146 → 23 this file has been quoting, which
  compared a stage with four bulk flows against one whose bulk instrument had died;
- **the target is reachable on this carrier.** Two clean stages, one run, real bulk both
  times, both passing. What is not reachable is *stability*: the wedge appears in about
  half of these runs, and when it does the stage loses its whole bulk spine.

So the objective's condition 1 is not blocked by a design flaw in the arrival path; it is
blocked by an intermittent loss of the bulk spine after a shaped stage, which is the
defect the previous entry localised between the server's stripe write and the client's
stripe read.

The instrument the previous entry pre-registered is in this build — the per-second `mhd
window` line now carries `backlog_streams`, `backlog_bytes`, `worst_stream` and
`worst_ready_ms`, the receive-side mirror of the send-side numbers — and this run has no
wedged stage to show it. It stays installed for the next one.

### The bulk wedge is inside the carrier: one second, then nothing (2026-11-05)

Reproduced on a **fifteen-minute** schedule instead of the thirty-minute sweep — the
`soak` timeline ends with a clean stage after `loss1`, `rtt100` and `loss5`, and its last
clean stage loses the bulk exactly as the sweep's does (`gbps` absent,
`control socket has closed unexpectedly`). That makes this defect reproducible in a
quarter of an hour with debug traces on.

Four instruments agree on the same minute, and they are the first set that does:

| what | evidence |
|---|---|
| iperf3's own JSON, second by second | second 0–1: **4 063 232 bytes** across four streams; second 1 through 120: **0,0,0…**, then the sink's idle timeout closes the control socket |
| the sink | `0.00 Bytes` on all four streams for the whole 180-second stage |
| the server's stripe send loops | **697** first-frame reads of `bytes=32768` — the visitor's bulk was read and framed |
| the client's stripe layer | **0** bulk frames ever; its largest `receive direction finished` in that window is `frames=4 written=167` |

So ~3.9 MB is accepted by the tool, read by the server's forwarding loops, framed and
handed to the carrier — and the client's stripe reader never sees a single bulk frame,
while 64-byte requests through the same lanes are served continuously in microseconds.
The bulk bytes are sitting unread on the client's streams (the earlier wedge read
`credit=16` — the peer's window 16 bytes from exhausted — which is the same fact from the
other side).

**Where that leaves the search**: not the harness (measured twice), not the sink, not the
server's forwarding, not the arrival path. It is between the server's stripe write and the
client's stripe read, i.e. the carrier's own data path for four concurrent bulk streams
after a lossy stage — and the client holds the bytes without a reader consuming them.
The next instrument is the client's per-stream reader state for those four streams
(`Conn::backlog`, `parked_at` and `wakes` already exist): a reader that is parked for
120 seconds with a heap of bytes behind it names the defect that a park of two seconds
did not.

### Found: an arrival could not write a byte while bulk held the window (2026-11-05)

The first stage's tail has a counter of its own, and the full-scale debug run prints it:
**18 492 `mhd opening refused` in the first two minutes** of the run, of 18 496 in the whole
run, and every one of them names the same bound:

```
opening refused: credit=11726577 window=0 held=28962992
                 flight=3847348 cwnd=2097152
```

`window` is `cwnd - flight`: the ceiling is `SLOW_START_CEILING` (2 MiB), the bulk spine's
flight is **3.85 MB**, so the difference is **zero** — and at zero an arriving stream cannot
write its handshake, whatever its credit (11.7 MB) or the buffer (28 MB) would allow. The
reserve that exists for exactly this case could not help, because it was a *share* of the
minimum and the minimum was already zero.

An opening now **overdraws the congestion window by `OPEN_RESERVE`**: the reserve is a lane
budget it can spend, not a fraction of what happens to be left. Measured on the short
timeline, which reproduces the state in three minutes:

| | `mhd opening refused` |
|---|---|
| before | **2 410** |
| after | **1** |

That counter is the honest evidence for this change, and it is the first one in this cycle
that moved by three orders of magnitude on the mechanism it names. What it does **not**
establish is latency: the paired A/B on that cell is **unresolvable** — the run's own A/A
twin differs by **+133.65 %** on `timeline[clean] rtt_p99_ms` and the other arm by
+115.59 %, and the model's planning line says about **53 rounds** would be needed to resolve
its 15 % floor. So the change is kept because an arrival that cannot write is a defect by
construction, and the latency is recorded as *not measured* rather than as improved.

Also worth recording, because it is cheap and it discriminates: the refusal line itself,
counted, is a better first-stage instrument than the probe's p99 — it is a carrier counter
with no probe in it.

### The first clean stage fails for TCP too, so it is not mhd's (2026-11-05)

The comparison objective condition 2 asks for, on the cell that decides the release,
and the first time this cycle has run it: the same full-scale timeline, the same host
(load 0.73), with `MOLEHILL_DATA_CARRIER=tcp`.

| stage | p50 | p99 |
|---|---|---|
| `clean` (first) | 29.83 ms | **120.0 ms** |
| `clean#2` (last) | **1.22 ms** | **19.54 ms** |

**TCP misses the 50 ms SLO on the first clean stage by the same factor mhd does**, with
the same first-versus-last gap. A yamux-over-TCP data path and an mhd lane share almost
nothing except the topology, the probes and the fact that *a tool is in the path at all*
— so the first stage's tail is not a property of either carrier's design.

Where TCP's version of it lives is measured, because the probe's split was in this run:

| window | connect p50 | echo p50 |
|---|---|---|
| t = 0–25 s | 0.223 ms | 3.036 ms |
| t = 25–50 s | 0.281 | **31.999** |
| t = 50–150 s | 0.28–0.30 | 32.5–34.4 |

`connect` never moves — so this is not the accept queue, not ephemeral-port exhaustion,
not the listener. The **wait for the echo steps up tenfold at t ≈ 25 s and stays there**,
which is a small request queueing behind the bulk spine: the same sentence this file
wrote about mhd, in a different carrier, an order of magnitude larger.

Two consequences for the objective, and they are uncomfortable but they are what the
data says:

- **condition 1 as stated — both clean stages at or under 50 ms — is not currently
  reached by either carrier on this host**, so it cannot be used to judge mhd until it
  is reached by TCP as well. "mhd must pass a cell that TCP fails" is not a carrier
  property;
- the first stage measures **cold start plus the bulk spine**, which the earlier
  `--warmup-rounds 1` diagnostic already showed (34.7 ms against 135.3), and which the
  archive records as a method property. The honest options are to state the SLO on a
  stage that is not the run's first, or to make the *product* avoid accepting visitors
  until it can serve them promptly — and the second is a real change, not a
  measurement, because it is the same for both carriers.

What is mhd's own, and remains: on the warm stage it reads 22.5 ms at p99 against TCP's
19.5, and its arrival performs a per-stream handshake that TCP does not — which is the
11.5 ms term the accounting closed last round, and the reason sealing is still the lever
worth unblocking.

### The plan's stages, as they actually stand (2026-11-04)

The plan was re-cut this cycle: instead of one fixed chain (sealing → RACK/PTO →
scheduler → BBR), it runs four independent work fronts and lets each measurement
say which one is next. Everything below is judged by its own A/B against the
run's own floor, and nothing is called a win because it is cleverer.

| stage | state |
|---|---|
| **A1** load-generator health | **done.** The bench echo backend's two directions are decoupled (16–19 → 22–27 MiB absorbed while its peer reads nothing), and the change's *justification* was refuted on the way: 16 MiB of room means an 8 MiB echo cannot have blocked, so "the backend was the stall" is withdrawn. A permanent check runs it: `bench/src/bench/utils/echo_check.py` |
| **A2** a stage's shape | **done.** Every staged cell now carries `interactive_per_s` (per-second n/p50/p99/max/failures), `interactive_cadence` (the probe's own intervals and missed cadences), the churn rate asked for beside the one achieved, and the window's edges in unix time. `series_logs` names the probes' files instead of pasting every sample into the results file as text |
| **A3** what the gate can see | **done.** The SLO is judged on *held stages* only (`hold_s`), a clean stage with no round trip **fails** instead of passing silently, and a ramp that stops short of `streams_max` fails instead of printing a line. Re-checked against the published `v0.11.2` record, which still reads `gate: PASS` |
| **B** position of the first stage | **done, and it is the carrier's.** One full-scale run, same binary, control and molehill together: control's first `clean` stage p99 **2.57 ms**, molehill's **112.85 ms** (44×), 38× its own p50. The server's `paired_p99_us` 112 454 agrees to 0.4 %. *The follow-up run that was meant to confirm a fix is **void** and is not a regression: its host carried a five-minute load average of **4.74** against **0.84** in the reference run, and its first stage read p50 66.9 ms — that run measured the host, not the carrier* |
| **B2** the harness's four lost stages | **half done.** A failed bulk instrument no longer deletes its stage's arrivals (four cells per run were being discarded, including the last clean stage); the `iperf3` wedge itself after `loss5` is still open |
| **C** no per-visitor handshake | **wired, tested, OFF.** The root is now the handshake's *secret* split salted with its transcript (not the transcript alone). Sealing deadlocks a four-stripe group: 3 of 6 runs pass with it on, 6 of 6 with it off, so it ships behind `MOLEHILL_MHD_SEAL` until that is fixed |
| **D** fewer round trips per arrival | not started; `StartForward` speculation is the cheap half, a server-initiated visitor stream the large one |
| **E** recovery and control | not started. The refusal mix is honest (credit 64 %, window 29 %, age gate 7.5 % at 0.3 scale), and the age gate has since been caught blocking a stream whose flight was ~0 |
| **F** scheduling | **not refuted, and now the strongest remaining lever**: the tail was measured as a small record queueing on a lane carrying bulk (`us == hs_us`, share 1.000), which is what class-aware transmit order exists to prevent |
| **G** release gate | **fails on one thing**: the first clean stage's p99, whose within-campaign spread is larger than the 50 ms limit. Coverage is complete when the harness cooperates |

The gate, measured on the last full-scale run before this cycle's changes:
eight of eight stages measured, `clean#2` 1.89 / 3.91 ms, `clean` 6.06 / **134.1** ms
— the first stage is the only SLO failure and the only thing between this branch
and a release record.

**What the first stage costs, and where**: an arrival's channel spends **its whole
open inside the per-stream Noise handshake** — `us == hs_us` with a share of
1.000 at p50 and p90, `ack_us` zero, and on the server `hs_us == total_us` with
the selector and hello at zero — while credit reads 16.5 MB and the buffer sits
at its ceiling. On an idle lane that handshake is 1.8 ms; under bulk its median
among the slow openings is **11.5 ms** and its p99 128.7, because two small
records have to be scheduled on a lane that is carrying megabytes. The count of
round trips is what sealing deletes, and *when* those records get the wire is
what scheduling owns.


## The goal, and what may not change

The objective: **make `mhd` the more reasonable first carrier — better than
TCP where it can be, and honest where it is not.** The trade order is fixed and
binding:

> **latency > throughput > memory > processor**

Ties are broken by that order, not by which number is easier to move.

What may **not** change, under any redesign below:

- **The configuration model and every field's meaning.** No key added, removed,
  renamed, re-defaulted or re-scoped. `src/config/` may change only prose that
  names the carrier (`KCP` → `mhd` in a doc comment or a removal message).
  `diverged`/`REMOVED_KEYS` behaviour stays exactly as it is.
- **`Carrier::{Tcp, Mhd}`, the `"mhd"` wire tag, the TCP fallback path**, and
  the runtime choice between them.
- **No new privilege and no new `unsafe`.** The crate-wide deny and the
  per-module opt-ins of [docs/lint-policy.md](../docs/lint-policy.md) hold.
- **Log levels** follow the contract in
  [docs/configuration.md](../docs/configuration.md) — `tests/log_budget_test.rs`
  fails a healthy run that emits one `WARN`/`ERROR`.
- **Both languages** for user-facing pages, in the same commit.
- **A number is only a claim** when it clears its metric's materiality floor
  *and* the run's own measured noise (AGENTS.md §10). A mechanism that would
  explain a number is not evidence that it produced it.

## What is measured, on this tree

Everything below was produced by the bench model on this host. Absolute values
describe this machine; the shapes and the orderings travel.

### Warm: a connection that already exists

| cell | mhd | TCP | note |
|---|---|---|---|
| `rr-16` p50 / p99 | **0.46 / 1.32 ms** | 0.44 / 1.34 | at parity |
| `rr-1` p50 / p99 | 0.098 / 0.130 ms | — | |
| `bulk-n` throughput | **10.98–11.49 Gbit/s** | 10.90 | A/A twin 10.88–11.53 |
| `capacity_streams` | **8 of 8** (good window) | 8 | = `streams_max` |

The last clean stage of a 0.2-scale timeline — the warm state — is the best
arrival measurement this cycle has:

| stage | n | p50 | p90 | p99 |
|---|---|---|---|---|
| `clean#2` | 850 | **1.87** | **2.27** | 15.07 |
| TCP, same cell | — | 2.24 | 2.59 | — |

**At the median and the ninetieth percentile the warm carrier beats TCP.**

### Cold: a visitor that has just arrived

`churn-16` is **sixteen concurrent workers, each opening a fresh connection per
request**: 6 400 arrivals in a round, about **four thousand a second**. (The
`churn_per_s: 16` field in the model's parameters belongs to the *timeline's*
churn probe — a different instrument at one arrival every 62 ms. Reading it as
this cell's rate is what withdrew the concurrency explanation for a dozen rounds,
and it was wrong; see the correction below.)

| cell | mhd | TCP |
|---|---|---|
| `churn-16` p50 | 1.95–2.51 ms | 2.24 |
| `churn-16` p99 | **17.97–21.75 ms** | **2.58** |
| `churn-16` rate | 3 500–4 061 /s | 6 728 /s |

**Where an arrival's time goes, in one second of a measured round.** Every stage
is timed behind `MOLEHILL_MHD_STATS`, at one five-millisecond-or-finer scale, as
a per-second window:

| segment | p50 | p99 | max |
|---|---|---|---|
| accepting the visitor (`accept_us`) | 15 µs | — | 133 µs |
| opening a channel: placement + Noise handshake + prologue (`open_us`) | **1.73 ms** | 4.66 ms | 7.6 ms |
| **waiting for a channel to be provided (`wait_us`)** | 0.95 ms | **20.1 ms** | 50.9 ms |
| writing the pairing command on it (`write_us`) | 2 µs | 7 µs | 15 µs |
| the visitor's first byte after pairing (`first_*`) | 13 µs | 117 µs | 575 µs |

**Read the two bold rows together, because they decide the diagnosis.** The
pairing's p99 is more than twice the *worst* open the client performed in the
same second, so the tail is not a slow handshake. And the pairing's *median* is
below the open's median, which is only possible when a visitor is served by a
channel that was already in flight for somebody else.

That is the mechanism: **channels are interchangeable.** The client opens one per
request, hands it to a shared queue, and `pair_striped_group` takes whichever
channel is at the head — so with sixteen opens in flight, a visitor's own channel
can be delivered to another visitor and the waits add up. The control is the same
pairing at sixteen arrivals a second with no bulk beside it: **one pairing in
~480** over five milliseconds, against 471 of ~480 in a scheduled stage's first
`clean`. Bulk is what puts a queue in front of an arrival, and the queue's depth
is what one open costs.

The four explanations this replaces, and why each is now retired: the tail is not
a stall (the multi-second ones are fixed), not the handshake alone (a 4.66 ms p99
cannot make a 20.1 ms one), not the command write (2 µs), and not the forwarding
loop (13 µs after pairing).

The first stage of a timeline is where this lands as an SLO failure. Across the
23 timeline records this cycle produced:

| | first `clean` | last `clean#2` |
|---|---|---|
| p99 median | **179.9 ms** | **6.06 ms** |
| p99 range | 36.3 – 800.9 | 3.2 – 375.7 |
| under the 50 ms SLO | **3 of 23** | **18 of 21** |

and per-stage, in one 0.2-scale run:

| stage | n | p50 | p90 | p99 |
|---|---|---|---|---|
| `clean` (first) | 621 | **12.13** | 51.65 | 103.70 |
| `clean#2` (last) | 850 | **1.87** | 2.27 | 15.07 |

**The same binary, the same stage definition, sixty times apart at the median,
in one run.** That is the defect the gate reports, and it is why a single
"carrier is fast/slow" summary is not a usable statement.

### What the old instruments still say

The pairing diagnostic fires once per successful pairing, at and past 5 ms,
behind `MOLEHILL_MHD_STATS=1`. It is the *conditional* distribution of the slow
subset, not the population's — 25 % of arrivals in a `churn-16` round — so it is
read as "how bad is the slow part", never as a median:

| field | p50 | p90 | p99 | max |
|---|---|---|---|---|
| `accept_us` | 17 µs | 25 µs | 37 µs | 62 µs |
| `paired_us`, on pairings over 5 ms | 8.0 ms | 17.6 ms | 29.1 ms | 57.8 ms |

and per stage at 0.2 scale, out of ~480 visitors, the count of pairings over
5 ms: `clean` **471**, `loss1` 243, `loss5` 4, `clean#2` **1**. The probe's own
rate field confirms the last stage was fully loaded (`churn_per_s` 15.99–16.005
in `clean#2` in all 23 records), so no stage's numbers are an idle artefact.

### What landed this cycle, each with its own measurement

| change | evidence |
|---|---|
| one-flight open (hello and ack inside the handshake) | open 3 313 → **927 µs** idle; `wire_per_visitor_byte` −15 % |
| the flight may not outlive its timer, openings exempt | capacity worst arrival **3 000–5 000 → ≤ 204 ms**; `loss5` tail 1 427 → **862 ms** in an interleaved A/B |
| a lane needs an *opening* datagram | 29 stray lanes → **0**, by a test rather than by a run |
| a stage restores its own condition | a cascade that cost five stages now costs none |
| the reorder loop wakes itself; a parked buffer has a deadline | three rounds in six read p99 7.7–49 ms where none did |
| pairing patience 25 s → 10 s (`PAIR_ATTEMPTS` 2) | no regression on three cells |
| three diagnostics at one 5 ms scale | the tail became visible at all; it had been measured 4× too coarse |
| `Cargo.lock` records 1.0.0 | a release build now leaves the tree clean |

## What is open

Each item states its own gate. A change that misses its gate is reverted, and
the reason is recorded — not tuned around.

### O1. The first `clean` stage fails the SLO (latency, blocking)

`timeline[clean]` p99 is 36–801 ms against a 50 ms bar, in 20 of 23 records,
and the first stage's median is 12.13 ms against the last stage's 1.87 in the
same run. The mechanism is localised (above): a queue of interchangeable channels
in front of an arrival, whose depth is what one open costs.

- **Gate**: both clean stages independently under 50 ms p99 with error rate
  under 0.5 %, in a full-scale run, with the first stage's hold unchanged.
- **Not allowed**: a warm-up round, a shortened first stage, dropping the stage,
  or averaging the two.

### O2. `churn-16` p99 is 8× TCP (latency)

17.97–21.75 ms against 2.58 at ~4 000 arrivals a second from sixteen concurrent
workers. The median is level (1.95–2.51 against 2.24). Same mechanism as O1, on a
cell with no bulk: the pairing's p99 is 20.1 ms while the worst open in the same
second is 7.6 ms, so the waits are adding up across concurrent arrivals rather
than each one being slow.

- **Gate**: within the run's own A/A floor of TCP's 2.58 on an interleaved A/B,
  with `rr-16` and `bulk-n` unmoved.

### O3. Throughput under loss and on a long path (throughput)

`loss1` p99 is one RTO for every tool in the record (molehill 1 076, frp 1 065,
rathole 1 058), so a p99 claim there is a claim about TCP's retransmission, not
about this carrier. `rtt100`'s 1.70 Gbit/s is 16 MiB ÷ 400 ms over four lanes —
the window is the ceiling by arithmetic.

- **Gate**: `bulk-n` within 15 % of its baseline on an interleaved A/B, and no
  shaped stage regressed, when recovery or the window changes.

### O4. The harness loses cells to an intermittent sink failure

A `control socket has closed unexpectedly` costs 0–3 stages per run,
arm-independently, and one `rathole` capacity cell aborted after 7.83 s. This is
not the carrier: it hits every arm, the tool's group outlives the client's own
exit, and a stage's condition is now restored properly.

- **Gate**: a full sweep with no missing cell for any arm. Until then a
  coverage failure is an instrument result, not a product one.

### O5. Constants nothing measures

`MAX_CWND`, `MAX_BUFFERED`, `OPEN_RESERVE`, `SEND_RUN`, `KEEPALIVE`,
`DEAD_AFTER` are unexercised by every measurement this cycle made. The audit
that says so is in the archive ("P4′: the constants audited").

- **Gate**: a constant is changed only with the cell that shows it binding.
