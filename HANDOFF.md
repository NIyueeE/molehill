## 0. Where to start right now (read this first)

> **State (2026-12-31).** **v1.1.0 is released** (tag `v1.1.0` at `50796a6`,
> release run 52544577245 green — ten archives + `SHA256SUMS`, GHCR `:v1.1.0` /
> `:latest`, crates.io `molehill-rathole` 1.1.0; the previous tag `v1.0.0` at
> `05d548c`, whose 2026-12-14 release restored the 2026-12-12 publication
> withdrawn the same day, [`HANDOFF-archive.md`](HANDOFF-archive.md) §4.556; PR
> #9 reads merged after the sanctioned history rebuild). **v1.2.0 is prepared,
> not released:** `Cargo.toml` is at `1.2.0` (`b2ab8c7`), the work is on
> `main` under `[Unreleased]`, and **the release sweep has not run yet** —
> `benches/records/results-bench-v1.2.0.json`, the chart set and the README
> benchmark numbers are still to be produced on a quiet host, then the dated
> `[1.2.0]` section, `just bench gate`, `just tag-check`, and the human's tag
> push (AGENTS.md §5; the tag is the human's act).
>
> **The v1.2.0 line that landed** (three commits plus the version bump, `just
> check` green, all eight new test binaries green): the plan's P0/P1/P2 items
> (issue #14) — the mhd default path (IPv6 lane bind, the documented path-MTU
> probe with a shrink-only per-session datagram, and loss-window recovery on
> delivery/RTT/loss evidence); the carrier-mix damping (#13: a 2 s target dwell,
> a 10 s reshape cooldown, no mid-conversion bounce) and the default-on delivery
> guard; the client lifecycle (transient rejections retried with backoff, a
> reconnect shuts the old pools down, closed pools hidden from status); the
> server lifecycle (preflighted hot reload with rollback, SIGTERM/SIGINT
> graceful shutdown); config/check (mode/address/duplicate-endpoint validation,
> the status-token policy and permission warnings, zero services, TOML secret
> redaction, the L3 capability hint and route/rule warnings, `--check` lanes,
> `--version`); status (CORS preflight and HEAD, local-backend failure counters,
> split non-active summary counts); the upstream rathole ports (bounded
> unauthenticated ingress #508/#324, symlink-aware watcher #359, `publish-crate`
> ordering #491); and the P2 docs/release-hygiene pass. v1.2.0 speaks dialect
> **6.2**: the mhd loss fixes need a packet number to be re-sendable, so the
> AEAD nonce moved to a per-transmission salt in the header. v1.1.0 (6.1) is
> therefore refused in both directions; the interop matrix's same-dialect
> branch has no released peer in this cycle and the refusal cases cover v1.1.0
> and v1.0.0.
>
> **What remains open** is §4's list — the P0-1 loss cells are unit-tested but
> **not re-measured**, the delivery guard is unmeasured, the scheduler gaps
> (B/C/F), the L3 field confirmation, a twelve-second drain's latency, three
> bench leftovers, the Pillow alert, the `/status` client-only/pull-only limit,
> the preflight capacity warning and signing/attestation left out of v1.2.0, and
> the `run_with_config` library entry (#514/#325) not ported.
>
> Acceptance and the carrier trade are §4 C's record and
> [`docs/benchmarks.md`](docs/benchmarks.md)'s tables: the move against its own
> kill switch, the same build pinned to the kernel carrier, and the acceptance
> run, each with its measured floor beside it. `just bench report` prints every
> one of them from the record.

## 1. Current state

| fact | value |
|---|---|
| branch | `main` tracks the v1.2.0 work; **`v1.1.0` is tagged at `50796a6`**, with `v1.0.0` at `05d548c` before it |
| pull request | **#9 — merged.** The rebuilt tree was force-pushed to `main` (the §8 sanctioned history exception), so the PR view reads merged and ran no CI on this head |
| version / dialect | `1.2.0` in `Cargo.toml` (**prepared, not released**; `b2ab8c7`); wire **6.2** — the salt/nonce change, so v1.1.0 (6.1) and v1.0.0 (6.0) are refused in both directions; `SUPPORTED_PROTO_VERSIONS` is 6.2 alone |
| carrier | `mhd` by default with a TCP fallback; `MOLEHILL_DATA_CARRIER` pins one for a measurement |
| scheduling | per-service class into placement and the pool's mix; **a drain-point move is on by default**, `MOLEHILL_STREAM_MIGRATION=0` on both ends is the switch |
| release record | `benches/records/results-bench-v1.1.0.json`, measured **2026-12-29 at `7bbc4cc`**: fingerprint `988260eca3999060`, 171 triples, 4 h 42 m, `just bench gate` **PASS** without a baseline. It is a re-baseline: the config-schema/tokenless revisions moved `engine_hash` to `5a35d5f5cf8605fb` (v1.0.0's was `069a1e63aa592b03`), so the gate refuses the v1.0.0 record as a baseline pair and this record becomes the next baseline. **v1.2.0's sweep is pending** (not yet measured); peers fetched 2026-12-31 resolved frp 0.73.0 where v1.1.0's record used 0.72.1, and the new `just bench peers check` tooling lives in the hashed `targets/peers/fetch.py`, so the v1.2.0 record is expected to be a re-baseline (gate without `--baseline`). The previous record is `results-bench-v1.0.0.json` (2026-12-14 at `93bb859`, 172 triples, fingerprint `9e0c642f6b29cf1e`) |
| release notes | **`[Unreleased]` carries the v1.2.0 work; no dated `[1.2.0]` section exists yet.** The release commit moves it to `## [1.2.0] - <tag day>` and leaves `[Unreleased]` empty; `[1.1.0] - 2026-12-29` remains the latest dated section, and `githooks/changelog-notes 1.1.0` still extracts its notes |
| release | **v1.1.0 published 2026-12-29** (release run 52544577245 green — ten archives + `SHA256SUMS` on the GitHub Release, GHCR `:v1.1.0` and `:latest` at the same index digest, crates.io `molehill-rathole` 1.1.0). **v1.0.0 published 2026-12-14** (run 49337798462, same three channels). **v1.2.0 not released** — prepared; the sweep and the human's tag push are pending |
| acceptance | the paired run in §4 C: 12.210 against 8.470 Gbit/s, 0.535 against 0.885 s/Gbit, capacity 8 of 8; the tail unresolved at the run's own resolution |
| dependencies | **every direct dependency is at its latest stable release** — re-audited 2026-12-28: `cargo update` moved 27 packages to their newest compatible stable versions (including tracing 0.1.45, tracing-subscriber 0.3.24 and vergen 10.2), a later patch moved tokio to 1.55.1, and the structural pass adds `atomic-waker` 1.1.2, which has no transitive dependencies; `cargo outdated --root-deps-only` reports none, and the CI action pins are at their latest releases (only `taiki-e/install-action` needed a bump, v2.91.1 -> v2.91.10). `postcard` **2.0.0-rc** remains the control channel's codec, so crossing 1 -> 2 is still a new dialect (AGENTS.md §5), not a dependency update. |
| bench tree | **the package is layered, and its fingerprint is a closed set**: the method modules, `targets/`, `probes/` and `pressure.py` are hashed; `cli.py`, `plot.py`, `paths.py`, `selfcheck.py` and `harnesses/` are declared outside it in `runner.py`, and `just bench-selfcheck` now fails a module in neither set, a stale declaration, and a hashed module that imports a harness. The self-check suite is 1 240 checks. The v1.1 config-schema and tokenless-control revisions changed `model.py`, `topology.py` and `targets/peers/base.py`, so the engine hash is now `5a35d5f5cf8605fb` over 23 files (v1.0.0's `069a1e63aa592b03` is older), and under the current peers and iperf3 the sweep fingerprint is `988260eca3999060`. The v1.1.0 sweep ran on 2026-12-29 as a re-baseline; the two 2026-12-28 attempts aborted on host contention (§7). `just` is the one entry point, in eight layers, and `just doc <words>` finds the page that owns a topic |
| gates | `just check` **green on the v1.2.0 tree** (2026-12-31: fmt, machete, ruff, pyright, bench selfcheck 1 240 checks, clippy ×3, the full serial suite — 543 lib tests and every integration binary — audit, deny, outdated, docs alignment, secret scan); the two feature-leg test builds compile; `just bench gate` / `just tag-check` await the sweep. §7 has the evidence, §4.565 the v1.0.0 release's |
| open | **the v1.2.0 release sweep, then the tag (the human's act).** §4's Open threads list the remaining experiments and the v1.2.0 deferrals (P0-1 unmeasured, delivery guard unmeasured, preflight capacity warning, signing/attestation, `run_with_config`), the `/status` client-only/pull-only limit and the bench-only Pillow alert (upstream fix merged, 13.1.0 due 2027-01-02; no patched release as of 2026-12-28) |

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

- **The configuration schema is versioned, and v1.1.0 carries schema 2 only.**
  `config_version = 2` is required. The version-1 schema, its default client and
  server blocks, its aliases and `--migrate-config` are removed rather than
  carried forward. Client services name explicit `[client.servers.<name>]`
  profiles; profiles name explicit `[client.identities.<name>]` host identities;
  servers authorize explicit `[server.clients.<name>]` entries. Any incompatible
  key change *after* a schema is released needs a new schema version and a
  migration note, not an implicit fallback; schema 2 was edited in place before
  the v1.1.0 tag (the control-token removal) and is released with it, so the
  next incompatible change is schema 3. The
  control plane carries no shared token: the Noise static key pair
  is the client identity and `[server.clients.<name>]` authorizes a public key
  and a port scope; the only tokens are status API bearer tokens. The wire moved
  to 6.1 with that removal (schema 2 is unchanged). v6.2 decouples the mhd
  carrier's AEAD nonce from its packet number: every numbered packet carries a
  64-bit salt (fresh per transmission) that is the nonce, and a retransmission
  re-uses the record's number so the receiver's cumulative frontier can pass a
  hole. Eight more header bytes on stream packets; control channel unchanged.
  The user approved the wire change for 1.2.0 ("a minor upgrade; as long as it
  improves or does not regress").
- **Wire changes require the next dialect**; dialects 6.0 and 6.1 are released
  and fixed, and 1.2.0 carries 6.2. `just interop` proves a peer of another
  dialect refuses on the connection it happens on, in both directions, and that
  a peer of the same dialect forwards in both (the branch stays for the next
  patch release; no released peer shares 6.2 yet). Tags sharing a number are
  compatible; no two dialects are; a dialect is `major.minor`.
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
  was consumed on 2026-12-11 without anyone clicking it
  (`HANDOFF-archive.md` §4.556). A release tag
  is created only on an explicit human request, and a published release is
  withdrawn only on one too.
- **Never create or push a release tag.** Only a human asks for that; a release
  record is written only when every gate in §7 and the
  [release ritual](docs/release.md) passes.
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

**v1.2.0's record is pending.** The sweep has not run yet (2026-12-31); until it
does, the latest committed record is the v1.1.0 one below, which describes the
v1.1.0 tree and is not a v1.2.0 measurement. When the v1.2.0 sweep runs,
`benches/records/results-bench-v1.2.0.json` becomes the next baseline.

The latest committed release baseline is `benches/records/results-bench-v1.1.0.json`,
measured on **2026-12-29 at `7bbc4cc`** (`v1.0.0-16-g7bbc4cc`): six arms, one
round, **171 measured arm/scenario/cell triples**, clean tree, fingerprint
`988260eca3999060`, 4 h 42 m (16 923 s against an 18 500 s budget). `just bench
gate` passes it without a baseline and it becomes the next one; the gate's own
lines are §7. It is a **re-baseline**: the configuration-schema and tokenless
revisions changed `model.py`, `topology.py` and `targets/peers/base.py`, so the
engine hash is `5a35d5f5cf8605fb` where v1.0.0's was `069a1e63aa592b03`, and the
gate refuses the v1.0.0 record as a baseline pair. Capacity is 8 of 8 for
control, `molehill`, `l3`, rathole and nps, **4 of 8** for frp; half-close is
65 536 bytes for control, both product architectures and rathole, zero for frp
and nps. `l3` recorded no interactive reading at `udp_blocked@tunnel` (all 25
attempts failed); the cell stays `-` with the instrument's reason and the gate
reports the silence as a between-stage wedge rather than a violation.

The previous baseline was `benches/records/results-bench-v1.0.0.json`, measured
on 2026-12-14 at `93bb859`: 172 triples, fingerprint `9e0c642f6b29cf1e`, `just
bench gate` PASS without a baseline (its gate lines are §4.565). Against
`v0.11.2`, measured with the previous model on a shorter schedule, the cells the
two runs shared read 12.645 Gbit/s against 8.641 at `clean` and 1.934 ms against
30.797 at `clean`'s p99. The v1.1.0 record's comparison paragraph is on
[benchmarks.md](docs/benchmarks.md); the two tag records are context only, not
a gated pair.

Nothing in this release claims a performance improvement. The release sweep is
a one-round coverage artifact; the cycle's own 8-round A/Bs for the mhd
hot-path work were no-regression readings and none cleared the model's floors
(§5). Nor can the two tag records be compared: `just bench compare` refuses
them for the differing engine hash and host id, the tool-free control arm moved
13% and 11% at `clean` and `clean#2`, and the product arm's same-condition
`clean` → `clean#2` spread was +18% (v1.0.0) and −12% (v1.1.0). No cross-tag
improvement or regression is claimable from them; the published tables state
the same limit.

The superseded `c8b8e6f` record (87 triples, 2026-12-03) and the older `p3330`
one are in `HANDOFF-archive.md`, "The 1.0.0 line's closed exploration": neither
describes this tree, and neither is a regression baseline.

---

## 4. Open problems

Each is written as symptom → what is unknown → the next experiment → the
pre-registered pass and rollback. **The pass and rollback criteria are fixed
before the experiment runs**; a run that changes them afterwards is not evidence.

Three questions are live: **B**, **C** and **F** below. C is the carrier
scheduler's record: what it decides, what that decision cost, and the two policy
questions still open on it.

**The numbered records §4.546-§4.565 are in
[`HANDOFF-archive.md`](HANDOFF-archive.md), numbers unchanged** — the scheduler's
pinned-carrier rotation, the fixed-on-the-way list, the two truncation cycles
(§4.558, §4.559, §4.562), the L3 claim's silence (§4.552, §4.553) and the two
verification rounds (§4.560, §4.561), all moved on 2026-12-13; then §4.563-§4.565
for the tree landing, the release and the rollback's closure. What each of them
left behind is collected once below, in **Open threads**, so nothing closed is
mistaken for live work. A reference to `§4.NNN` with no page named is in the
archive once NNN is above §4.545, and in this file otherwise.

The record of every question closed before this cycle (§4.1-§4.382, the mhd
engine's development, the L3 cycle, the mux and carrier work) is in the archive
with its numbers unchanged. Current per-decision numbers live in
`docs/benchmarks.md`; C carries the trade they were read in.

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
### Open threads (what the closed records left)

The experiments below are open, plus a `/status` scope limit, one external
dependency alert and the items v1.2.0 deliberately deferred. Each experiment is
the next step for whoever takes it on.

- **The L3 claim that goes silent: fix in, field confirmation pending.** Two
  mechanisms are closed with tests that fail on the code before them (a retire
  wait that could lose its only wake; a drain answer matched to the wrong ask),
  and both marks a live lane carries are now bounded — a five-second re-arm on
  the retire wait, a forty-five-second lease on the peer's drain. The lease is
  read off the **wall clock on the placement path** (a 250 ms gate on the packet
  that looks), not by the idle sweep: a claim whose flows are all long-lived
  places no new flow for minutes, and a check that waited for one let a lost
  cancel keep a lane out of service — found on 2026-12-13, when that dependency
  cost the `l3` arm its capacity ramp. The field half is still owed: neither
  mechanism was reproduced on demand, so the next sweep that hits it has to
  confirm it. The instrument is in place and costs
  nothing: `MOLEHILL_L3_STATS=1` splits `unclaimed` (no claim registers yet) from
  `no_slot` (a registered claim whose members all refuse) and prints
  `draining` / `peer_draining` on every member line
  ([archive](HANDOFF-archive.md) §4.552, §4.553).
- **A move's drain was seen to take twelve seconds** — one stripe's end arrived
  ten seconds after its last frame, the move survived it, and what the delay
  costs is latency, not correctness. Why is unmeasured
  ([archive](HANDOFF-archive.md) §4.562, end of cause 3).
- **Three bench leftovers**, none in the release's path: the four `analysis.py`
  verdict bugs (they affect `compare` and a baseline comparison, not the
  single-round gate), the `udp-blast` probe's own ceiling (not in the `sweep`
  profile), and the `frp` arm's default transport — decided, and documented on the
  benchmarks page rather than reconfigured ([archive](HANDOFF-archive.md) §4.561).
- **A bench-only dependency alert has no patched release yet.** GitHub reports a
  moderate Pillow advisory covering 13.0.0, the version locked for the bench's
  optional plotting extra. The upstream fix is merged for the 13.1.0 milestone
  (release issue due 2027-01-02), but as of 2026-12-28 PyPI's latest is 13.0.0,
  so there is no update to take. Product binaries do not ship Pillow.
- **`/status` now maps profiles, sessions and services, explains failing
  sessions and answers browser preflights, but remains client-only and
  pull-only.** `profiles[]` lists every configured profile with its
  enabled/identity/endpoints/carrier/tunnels and live `session_id`; `sessions[]`
  names its profiles and reports `state` (`connecting`/`connected`/`backoff`/
  `failed`), `failures`, `last_error` and `retry_in_ms`; configured services add
  `profile_enabled` and `session_id`. `carriers[]` reports each data endpoint's
  carrier decision: the chosen carrier, the preference behind it, the last
  decision's reason and age, and the time to a re-decision.
  `services[].actual.local_failures` and `last_local_error` count failed local
  backend connections; `summary.services` and `summary.claims` split the
  non-active counts into `disabled`, `registering`, `rejected` and
  `disconnected` (`down` keeps `configured - active`); `OPTIONS` preflights and
  `HEAD` are answered and every response carries `Access-Control-Allow-Origin`.
  There is still no server-side status endpoint and no history or Prometheus
  surface: a panel polls this client, and an N-server deployment still needs
  each server's logs for its half of the state.
- **The scheduler gaps** are §4 B, C and F: a move needs volume and duration, so
  a slow-and-small cell never triggers one; there is no continuous path-quality
  estimate (the carrier rule still ships off, refuted by its own A/B; the
  delivery guard added in v1.2.0 acts on the measured delivery verdicts only
  and is unmeasured as a cell); and the pool's width policy — the
  `4 → 5 → 6 → 5 → 6 → 5` cycle inside one 63-second window — is damped by the
  v1.2.0 mix gate (2 s dwell, 10 s reshape cooldown) while the width policy
  itself is still open. Each has a measured price and a pre-registered next
  experiment.
- **The v1.2.0 changes that need a measurement before they are claimed.** The
  P0-1 window recovery is unit-tested and, on 2026-12-31, measured at
  `loss1@tunnel` against pinned TCP (same binary, `MOLEHILL_DATA_CARRIER`,
  `stage`/`cost`, 2-3 rounds, `MOLEHILL_MHD_STATS=1`): pinned TCP reads
  5.63-5.73 Gbit/s (0.40-0.43 s/Gbit); pinned mhd's good rounds read 2.25-2.30
  Gbit/s (2.0-2.1 s/Gbit, about 2.5x below TCP, the window at its 5.24 MB
  ceiling), but rounds still collapse intermittently to 0.004-0.52 Gbit/s.
  Three evidence faults found on the way are fixed in `conn.rs` (the timer's
  re-send batch counted as loss; the last-write window-bound bit; the pacer's
  posted-rate gate used as the no-queue evidence) and the recovery now reads
  the RTT queue signal alone. The remaining collapse is the upload direction's
  repair storm: the timer's 9/8 x RTT reordering window re-declares a small
  flight before its acknowledgement returns, the receiver sees ~80 % duplicate
  bytes, and repairs fill the flight, so the new-data window is never full
  (`bound=false` in the window trace). `loss5@tunnel`, `clean` and the
  `mtu1280` cells are **not re-measured**; the delivery guard is unmeasured as
  a cell. The v1.2.0 release sweep is the first record that will carry them.
- **The loss path and the window now follow the path; the ACK format is the
  next structural limit (2026-12-31, `loss1@tunnel` diagnostics).** Three more
  changes landed after the evidence fixes above, each with a unit test:
  - **The timer is armed at the loss deadline** (9/8 of the round trip after
    the oldest live record; the path's own round trip for a small flight) and
    **ignores a call before its deadline**. The pump calls `on_timeout` on every
    millisecond read-poll wake while a stream is open; a call that early was
    read as a silent path, so the oldest record was probed and re-sent once per
    millisecond, and that was the "repair storm" in both directions. The
    exponential RTO is now what a firing the peer answered nothing to falls back
    to. Measured before: the client's repair share was 59-75 % of what it sent;
    after the early-call guard in the final diagnostic it is 4.6-9.0 %.
  - **The receiver's out-of-order memory is runs**, not a set of 256 numbers:
    one loss makes every later number out of order and overflowed the set, after
    which the two runs an ACK carries could name only the first 256. Runs keep a
    whole flight, so the runs name arrivals anywhere in it and the frontier can
    cross a reordered hole.
  - **The window ceiling is now `max(fixed, 2 x delivered BDP)`**, capped at
    `MAX_CWND`, with the unclamped minimum RTT for the product. The fixed term
    (256 KiB per millisecond) is 2.1 Gbit/s at any round trip: on the 20 ms
    `loss1` leg the lane sat at exactly its 5 242 880 B ceiling. After, `cwnd`
    reaches the 16 777 216 B cap.
  **Measured** (same binary, pinned mhd, `stage`/`cost`, `loss1@tunnel`,
  2 rounds, `MOLEHILL_MHD_STATS=1`, host load ~2 so diagnostics and not release
  evidence): **2.81 / 3.27 Gbit/s** (1.81-1.86 s/Gbit, 5.2-5.8 cores) against
  **1.26 / 1.52 / 0.52** before these three changes and pinned TCP
  **5.63-5.73 Gbit/s** (0.40-0.43 s/Gbit). No collapse in the final rounds; an
  intermediate build still produced one 0.09 Gbit/s round, which the early-call
  guard removed. **What remains is the acknowledgement format**: the ACK carries
  a 64-number bitmap, two runs and one stream's byte prefix, and a packet number
  cannot be re-sent because it is the AEAD nonce (`cipher.rs`), so a frontier
  pinned by the first lost number makes most of a wide flight unreportable: the
  timer re-declares, ~13-18 % of the server's bytes are repairs and ~18 % of
  acknowledgements land after a declaration. **That gap was then closed in
  1.2.0 at the user's direction (dialect 6.2):** the AEAD nonce moved to a
  per-transmission 64-bit salt and a repair re-sends under its record's number,
  so the frontier passes a hole and the whole flight below it retires (below,
  and the wide-lossy-flight unit test). `loss5@tunnel`, `clean`, `mtu1280` and
  the delivery guard are still unmeasured as cells; the sweep is owed.
- **The wire change landed: 1.2.0 is dialect 6.2.** The AEAD nonce is a
  64-bit per-transmission salt every numbered packet carries; a repair re-sends
  the **finish and the data** under the record's own number, so the receiver's
  cumulative frontier walks past the hole and retires every record below it.
  Karn's rule had to come with it: a re-sent record's acknowledgement is not a
  round-trip sample (the peer may be answering the original copy; the first
  cut sampled the time since the re-send, dragged `min_rtt` to the floor, which
  pinned the window ceiling at 256 KiB and collapsed the cell to 0.009-0.11
  Gbit/s). Measured on the diagnostic (pinned mhd, `loss1@tunnel`,
  `stage`/`cost`, 2 rounds, load ~2, `MOLEHILL_MHD_STATS=1`): **2.80 / 4.90
  Gbit/s, 1.05-1.07 s/Gbit** (wire 1.09-1.10 bytes per visitor byte), repairs
  **3.7-4.6 %** of the bytes sent, late acknowledgements **1.6-2.7 %**, and the
  frontier ends at the head of the flight (`last_ack_below` within a few
  thousand of `largest`). The same run before the wire change (v12k) read
  2.81 / 3.27 Gbit/s at 1.81-1.86 s/Gbit with 13-18 % repairs and ~18 % late.
  A second pair ran while another session's job held the host (load 6-9):
  1.24 / 0.64 Gbit/s with the same healthy counters (repairs 4-11 %, late
  ≤2 %, frontier moving), and the clean pair under load 11 read mhd **7.92
  Gbit/s** (0.94 s/Gbit) against TCP **13.42** (0.61) — no clean regression is
  readable across that noise (v1.1.0's record had 8.85 against 13.85 under its
  own conditions), so the sweep owns the clean number. Unit tests: a wide
  lossy flight keeps its frontier (repairs <10 %, timer share <10 %, frontier
  at the head), a lost opening is re-sent under its number, the salt round
  trip, the AckSet run test, and Karn's rule. `just interop` 5/5 against
  v1.1.0 and 5/5 with `MOLEHILL_OLD_TAG=v1.0.0` (both are refusal modes now).
- **Latency: the carrier's own tail was the pacer misreading small packets
  (2026-12-31).** Direct carrier measurement — `--profile full --scenarios
  transport` (raw TCP control beside the mhd stream on the same path), then
  `transport-loss` and `cost` — found mhd's first-byte p99 at **1.15-2.25 ms**
  against the control's 21-37 µs, with p50 only 56 µs: a bimodal ~1 ms step on
  ~20 % of requests. The request leg (server read completion minus client
  post) carried it, not the response (14-20 µs). Raising `READ_POLL` from
  1 ms to 10 ms changed nothing; tracing the pump's send and token events
  found the **pacer's flood gate** — `posted_rate > 2 × delivery` compared
  datagram bytes (headers included) with acknowledged payload bytes. On a
  64-byte request/response flow the framing is about as large as the payload
  (625 KB/s posted against 275 KB/s delivered on the loopback cell), so a clean
  path read as a flood, the pacer engaged, and its token unit is a full
  1 400-byte datagram: a sub-millisecond token wait rounds up to Tokio's 1 ms
  timer tick (~20 % of requests, exactly the measured share). The gate now
  compares **posted payload with delivered payload** (`Conn::posted_payload`
  / `posted_payload_rate`). Measured after: first-byte p99 **71-86 µs** (p50
  56 µs, p90 69 µs, max 221-445 µs) for reuse and fresh, against the control's
  21-37 µs; `cost` clean interactive RTT p50 1.14-1.20 ms / p99 2.37-4.16 ms
  against the control's 2.07-2.10 / 3.62-3.75 (the stage's own spread, so no
  regression from the wider window); `transport-loss` detect 2.22-2.26 ms —
  the age deadline plus the 1 ms timer tick on a 1 ms-clamped loopback RTT,
  unchanged by the gate fix and the cell a delivery-time detector would have to
  beat. New test `a_small_packet_flow_is_not_a_flood` pins both sides (a clean
  small-packet sample does not pace; a payload flood still does).
  **The delivery-time (RACK) rule then took that cell to 0.11-0.13 ms.** A
  small record sent before one the peer has just acknowledged is declared lost
  at the acknowledgement (`Recovery::declare_delivery_lost`): the acked packet
  has been on the path for the round trip the acknowledgement measured, so the
  hole has had that long to arrive. The packet threshold needs three later
  numbers and the age rule waits for its timer; on a three-packet flight
  neither could fire, and the acknowledgement's own round trip is enough. What
  it costs is reordering tolerance for small records: one reordered behind the
  later one is re-sent once, in place under its own number, and the receiver
  drops the duplicate by offset. The bulk rules did not move — the packet
  threshold and the 9/8-round-trip age rule are untouched — and the two
  reordering tests (`a_reordering_path_carries_the_stream_without_repairing`,
  `a_path_that_reorders_and_loses_still_carries_the_stream`) still pass with
  no repair budget spent. Measured after: `transport-loss` 3 rounds **108 /
  126 / 134 µs**; `transport` clean first-byte p99 73-98 µs and `loss1`
  42.05-42.07 ms (unchanged — a lone lost packet has no later delivery to cite,
  so the age rule still owns it); 3 new unit tests pin the rule, its narrow
  scope (a wide record is left to the other rules) and that a record sent in
  the same instant is not "before" one. **Re-measured after the one-lock-per-run
  change** (7ea6f27): `transport` clean first-byte p99 **74-82 µs** and
  `transport-loss` **123-153 µs** — the latency cells are unchanged, so the
  lock's longer hold costs the small-packet path nothing.
  **Under loss the carrier's own tail beats the kernel's**: `transport` on
  `loss1` (10 ms delay, 1 % loss, 64-byte request/response) reads first-byte
  p99 **42.10-42.37 ms** (reuse and fresh; p50 20.13 ms; stream errors 0;
  fresh open p99 12-17 µs) against raw TCP's **245.9-247.6 ms** — a lone lost
  segment waits the TCP RTO there — and a fresh raw TCP connect under that
  loss reads open p99 1.048-1.053 s (the cell hit its 120 s budget after 1 695
  of the 4 000 requests, none failed; mhd completed all 4 000). `transport` is not part
  of the sweep, so the release record will not carry these numbers; the
  benchmarks page's carrier-cost section is where they belong if published.
- **Throughput at HEAD, and where the two carriers sit (2027-01-01).** The
  product's policy is that mhd owns latency (the default) and the kernel
  carrier owns throughput (the drain-point move and the class policy), so the
  two are priced separately. Measured clean on loopback, pinned, 2 rounds, dev
  profile (host load ~2: diagnostics, not release evidence):
  **`bulk-1`** one stream — mhd **3.69-3.70 Gbit/s** (0.74 s/Gbit), the kernel
  carrier **5.58-5.59** (0.43), the raw TCP control **39.1-40.1**;
  **`bulk-n`** eight streams — mhd **7.79-9.70** (1.12-1.19), the kernel
  carrier **13.66-14.24** (0.65-0.66), control **40.2**. So the product's
  throughput region is its TCP path (the auto `clean` timeline cell read
  12.38 Gbit/s in the v1.1.0 record against 14.17 pinned to the kernel
  carrier), and mhd carries about two thirds of that — one single stream
  about 66 % of the kernel carrier's and a tenth of a raw TCP socket's.
  **Not the congestion window**: raising `WINDOW_FLOOR` 4× (256 KiB → 1 MiB)
  read 3.91-3.99 Gbit/s and 9.64-9.78 — the flight grows the queue and the
  rate does not move (the 1 MiB run left the loopback ceiling self-consistent
  at ~4 Gbit/s, which is the receiver's processing). **`gprofng` on an
  unstripped build** (wrapper binary, `bulk-1` pinned mhd, 3.4 Gbit/s under
  the profiler) puts the per-byte cost at: **libc `memcpy`/copy routines
  32 % of the server's CPU and 42 % of the client's**, ring AES-GCM
  (`_aesni_ctr32_ghash_6x` and the seal/open wrappers) **20-24 %**, the
  connection's `parking_lot` mutex `lock_slow` **17 % inclusive** on the
  server (13 % of it `sched_yield` inside the spin), and the mhd pump's own
  bookkeeping (`apply_stream_payload` 35 % inclusive on the client, with
  `Recovery::arm` / `note_index_added` / `hash_one` under 1-2 % each). One
  change came straight out of that: **the pump takes the connection lock once
  per run instead of once per packet** (44 fewer blocking acquisitions a
  pass). Interleaved A/B against the build before it (--ab-arm l4, 3 rounds,
  clean loopback, pinned mhd, `bulk-1`, 2027-01-01): **3.58 → 3.77 Gbit/s
  (+5.3 %)** and **0.75 → 0.67 CPU-seconds per Gbit (−10 %)**; `bulk-n` read
  9.38-9.99. (The earlier cross-run reading, 3.69-3.70 → 4.00-4.04, was not
  interleaved and is superseded.) The hold is a whole pass, so its effect on
  the mixed cell's interactive tail is still to be A/B'd on a quiet host.
- **The single-stream pace is one pump pass, not the window (2027-01-01).**
  **Decisive:** temporarily raising `WINDOW_FLOOR` from 256 KiB to 1 MiB moved
  `cwnd` and `ceiling` both to 1 048 576 in the window line **and left
  throughput at 3.91-3.99 Gbit/s**. The flight sits at one send run (44
  packets, `flight=57 948`), the sender does 8.5-9.2k passes a second at
  ~110 µs each, and the writer is refused by the **buffer's time budget**
  (`buffer_budget() = 2 × delivery × min_rtt` with the 1 ms-floored minimum
  ≈ 1 MB) — which the refusal label reports as `w` because the classification
  omits `in_time` (a finding to fix with a test: `refus=w` on a cwnd of
  1 MiB is not a window refusal, and `window_bound()` reads that counter for
  the recovery evidence). A pass is `flush` 67-73 µs (build + seal + GSO
  `sendmsg`), `yield_now` ~13 µs, gap ~1-16 µs. **The pump's CPU ceiling is
  ~5.5 Gbit/s at ~1.9 µs/packet** — seal 0.83, `sendmsg` 0.41, `append_to`
  0.09, pick 0.09, `on_sent` 0.07, encode 0.03 — so the measured 4.0-4.25 is
  that pass running ~75 % CPU-busy. **Ring AES-256-GCM is the floor:** 1.6 GB/s
  on this Xeon E5-2666 v3 (AES-NI, no VAES), 20.4 % of the server's and 24.5 %
  of the client's CPU. Past it, the seal has to run in parallel with the build
  (a pipeline) or the cipher is a wire decision (dialect 6.3); neither is
  attempted, and removing a copy per direction is the cheaper next step.
  **Two per-packet costs were removed:** `next_stream_range` now takes the
  pass's `now` (two `Instant::now` a packet were 1.3 % of the server's CPU),
  and a retired record's end-offset heap is trimmed in place (removed and
  re-inserted per record before). Interleaved A/B against the build before
  them: **3.83 → 3.98 Gbit/s (+3.8 %)** (noisy host). **Rejected: replacing
  the per-full-run `yield_now` with the runtime's `consume_budget`.** It read
  +3.5 % on `bulk-1` alone (3.73 → 3.86 Gbit/s) but the mixed `cost` A/B put
  the interactive p99 at 8.0 ms against 4.8 ms: the pump that never yields
  holds the worker and the lock through a pass, and the small stream pays.
  Latency first — reverted, with the reason kept at the yield site. The host
  sat at load 5-8 from another session for all of these, so the model's own
  report marks every mixed-cell comparison FRAGILE; the throughput readings
  held across rounds, and a quiet-host `cost` A/B is owed.
- **Where mhd's throughput gap to its own TCP carrier actually is, and what
  closing it needs (2027-01-01, goal round 1).** The pass is the unit: a
  `bulk-1` pass is 44 packets in ~110 µs — `flush` 67-73 µs (`poll_transmit`
  ~50 µs, of which seal 0.80 µs/packet; `sendmsg` GSO ~17 µs), `yield_now`
  ~13 µs, and the rest is the pump waiting on the connection lock while the
  dispatcher retires ACKs and the writer appends to a send buffer (top-level
  `lock_slow` is still 12.5 % of the server's CPU; the pump holds the lock for
  the whole build). `stripe::send_loop` is 21.4 % of the server's CPU:
  `recv` on the backend socket 10.2 %, and the channel write 9.9 % of which
  **`SendBuf::write`'s `Bytes::copy_from_slice` is 5.04 % and its malloc
  0.98 %**, plus 3.0 % waiting for the lock. `AsyncWriteOwned` already exists
  (the Noise stream uses it) but the stripe writes through `tokio::io::split`'s
  `WriteHalf`, which cannot forward an owned write, and `CarrierStream`
  implements the trait by copying. **Two levers, neither attempted:**
  (a) a stripe sink that carries ownership into the carrier (stripes write
  `Bytes`; `StreamIo` takes them into `SendBuf` without copying) — about
  6 % of the server's CPU and the same shape on the client; (b) **the seal
  pipeline**: build+seal is serial in one pump, so a double-buffered run and one
  sealer thread per pump (seal 36 µs behind a build 50 µs + send 17 µs) is the
  only path past the ~5.5 Gbit/s pump ceiling and toward the TCP carrier's
  5.59 — the round's goal of >=90 % of it (bulk-1 >=5.0, bulk-n >=12.5) is not
  met and will not be by micro-trims. **(b) landed in round 3 — see the seal
  pipeline bullet below; (a) is still open.** **Landed this round:** the refusal
  classification now includes the buffer's time budget (`in_time`), so a
  buffer refusal stops being logged and counted as a window one and stops
  feeding `window_bound()`; the pump's three stats-only `shared.with` calls a
  pass are behind `MOLEHILL_MHD_STATS`. Interleaved A/B (bulk-1, 3 rounds,
  load ~7): **4.29 against 4.29 Gbit/s, 0.62 against 0.63 CPU-s/Gbit** — the
  round is neutral, as three uncontended lock acquisitions a pass should be;
  the `cost` A/B of the same pair is unreadable at load 6-10 (the old arm
  happened to take two load spikes: p99 9.02 and 6.56 ms against the new arm's
  2.00-3.97) and is not a result. **Still open from the round before:** the
  quiet-host `cost` A/B for the per-run lock batch and the yield.
- **Tried and reverted: a second sender pump per lane (2027-01-01, goal round
  2).** One pump per lane pays the build (AES inside it), the send and the
  yield in turn, so a second pump sharing the lane's pacer (the pacer now sits
  behind one mutex per lane) was expected to overlap one's send with the
  other's build. Interleaved A/B, `bulk-1`, 3 rounds, pinned mhd: **one pump
  3.75 Gbit/s at 0.68 CPU-s/Gbit against two pumps 3.55 at 0.78** — no gain and
  more CPU. The single pump is already ~90 % busy once flush and yield are
  counted (`one pump pass stage=flush` p50 91 µs of a ~110 µs pass), so the
  only thing a second task overlaps is the ~13 µs yield, and that does not pay
  for a second build racing for the same lock and a second 1 ms idle poll.
  Reverted. The pump's serial work is the build (~70 µs, seal ~35) and the send
  (~21 µs): the **seal pipeline** — a helper sealing one run while the pump
  builds and sends the other — is the remaining lever.
- **The seal pipeline landed: AES-GCM off the pump's serial path (2027-01-01,
  goal round 3).** `Conn::poll_transmit_deferred` builds a packet exactly as
  `poll_transmit` does and, for a sealed record whose stream is acknowledged
  and whose flight is wide, reserves the tag's room and returns a `SealJob`
  instead of sealing; the pump builds a run unsealed into one of two buffers,
  hands it to a `mhd-seal` thread, and posts the run handed off a pass earlier
  — the seal (~35 µs of a ~110 µs pass) now overlaps the next build (~30 µs) and
  its send (~20 µs). An opening or small-flight record is still sealed in the
  pump: the handoff would be latency on exactly the packets that must not wait.
  An unsealed lane defers nothing, and both the byte-equality of the two paths
  and the no-root case are tests. Interleaved A/B on the committed tree
  (`--ab-arm l4`, 4 rounds, pinned mhd): **`bulk-n` 9.998 → 10.982 Gbit/s
  (+9.8 %), 1.022 → 0.998 CPU-s/Gbit**; **`bulk-1` 4.230 → 4.169 (-1.4 %,
  inside the spread: 3.62–4.34 against 3.91–4.26)**, 0.627 → 0.617 CPU-s/Gbit.
  `transport` clean first-byte p99 69–83 µs (control 26–31) and
  `transport-loss` detect 143/159/362 µs (a one-shot cell whose baseline read
  99–153). Cost: one thread per bulk lane — the model read `threads_peak` 22 →
  26 and flagged it exploratory. A second interleaved A/B on the committed
  binary (`7ee5646`) read **`bulk-n` 10.707 → 11.542 Gbit/s (+7.8 %), 1.02 →
  0.98 CPU-s/Gbit**, and the two loss cells on it: `transport-loss` detect 156
  [143..231] µs, `transport` under `loss1` 42 166 / 42 327 µs first-byte p99.
- **Why `bulk-1` did not move: neither the pump nor the window is its limit
  (2027-01-01, goal round 3).** With the pipeline the sender's pass is 54 µs p50
  (build 30 + post 21, seal off it) at 11.8k passes/s against the baseline's
  7.2k, and the pump is still starved 32 % of its passes with an **empty**
  queue (the refusal snapshot on a stopped pass shows `queued=0`). The lane is
  window-closed while it starves — `cwnd=262144` (= `WINDOW_FLOOR`, `hops=1`
  because the RTT estimate is floored at 1 ms), `flight` 181–290 KB, 14–16k
  window refusals a second — but **raising `WINDOW_FLOOR` 4× only moved flight
  to 1.39 MB with throughput unchanged** (4.05 → 4.11 Gbit/s, dev profile), so
  the extra flight became queue and not rate. The ceiling is downstream of the
  sender: the receiver's pump handles ~368k datagrams/s in one task (~1.5 µs a
  datagram, of which the AES-GCM open is ~0.83 µs), which is the same rate the
  sender reaches. So the next `bulk-1` lever is the **receive** path (a
  decrypted batch off the pump's serial path, or fewer bytes through the
  cipher), not the send pump; on `bulk-n` the pump *was* the limit, which is
  why the pipeline pays there and not in `bulk-1`. **Round 4 took the receive
  path — see the receive-pipeline bullet below.**
- **The receive pipeline: `bulk-1` 4.30 → 5.17 Gbit/s, at a CPU price
  (2027-01-01, goal round 4).** Round 3 left the ceiling in the **receiver's**
  pump: one task spent ~1.5 µs a datagram (AES-GCM open 0.83, append 0.14, ack
  0.09, decode 0.06, lock and loop the rest) and stopped at ~368k datagrams/s =
  4.1–4.2 Gbit/s while the sender's pump starved and the lane's window sat
  closed. The mirror of the seal pipeline now runs on the way in:
  `Conn::plan_opens` takes the lock **once for a received batch** and answers
  which sealed stream frames this connection already holds a key for, a per-lane
  `mhd-open` thread opens them **in place** in the receive buffer
  (`OpenJob::open`, `StreamCipher::open_in_place`), and the pump applies the
  batch in arrival order under one lock (`Conn::on_opened`). Only a batch of
  >= 8 sealed frames (`OPEN_DEFER_MIN`) is deferred: the pipeline holds a batch
  until the next one is planned, so a request, a response or a handshake keeps
  the inline path — the same reason the send side seals a small flight inline.
  A frame whose stream is retired between plan and apply is dropped with the
  window returned, and a tag that does not verify falls back to the inline path
  and is counted exactly as before. Two tests pin it
  (`a_batch_opened_off_the_lock_delivers_what_the_inline_path_does`,
  `an_opened_batch_with_a_bad_tag_is_refused_by_the_inline_path`). Interleaved
  A/B against `7ee5646`, pinned mhd, 4 rounds: **`bulk-1` 4.300 → 5.165 Gbit/s
  (+16.8 %), every round 5.02–5.24 against 4.23–4.37**; **`bulk-n` 11.458 →
  12.063 (+5.3 %)**; `transport` clean first-byte p99 72–78 µs (control
  25–28), `transport-loss` detect 117/154/167 µs, `transport` under `loss1`
  41.8–42.4 ms — all unchanged. **The cost is CPU per byte:** `cpu_s_per_gbit`
  on `bulk-1` went 0.612 → 0.672, `cpu_cores` 2.55 → 3.18 (+25 %),
  `rss_peak_mib` +11 % (three receive buffers a lane). The client's CPU per
  Gbit rose 0.255 → 0.32: `rx_total` fell 559 → 288 ms/s (the open left the
  pump) but `append` rose 55 → 100 ms/s (it now copies plaintext another core
  wrote), the opener thread costs ~0.35 core, and the per-batch handoff added
  ~6k syscalls/s. **The next lever is that cross-core pass**: let the opener
  apply the batch too (kernel → opener → stream buffer, one pass) instead of
  decrypting in the buffer the pump then re-reads; after that, `bulk-1`'s limit
  is the sender pump again (12.2k passes/s at ~75 µs: build 30, post 22,
  yield+gap 23). The pipeline is on the **dialing** pump: the listener's
  dispatcher (a server-side receive — a download) still opens inline, and the
  same treatment is owed there.
- **Tried and reverted: splitting the dialing pump into a receive task and a
  sender task (2027-01-02, goal rounds 5-6).** Mirrored the listener's shape:
  `receive_loop` owns `Rx` and reads the socket, `spawn_sender` builds and
  posts, on a dialing lane too. Measured interleaved against `eb5f478`
  (pinned mhd, `--ab-arm l4`):
  - split with inline open (no `mhd-open` thread, `ab13`): `bulk-1` **4.259 @
    0.654** against **4.982 @ 0.679** — dropping the receive pipeline on a
    separate task loses to keeping the pipeline on the one pump.
  - split keeping `Rx` + `mhd-open` inside the receive task (`ab14`, wake at
    end of drain): `bulk-1` 5.250 @ **0.705** against 4.926 @ **0.687**.
  - split plus **per-batch `wake_pump`** (`ab16`, quiet host, load ~2, 4
    rounds): `bulk-1` **5.536 @ 0.769** against **5.052 @ 0.675** (+9.6 %
    throughput at **+14 % CPU/Gbit**, `cpu_cores` 3.20 -> 4.00, syscalls
    **101 878 -> 161 439 (+58 %)**); `bulk-n` 12.066 @ 1.079 against 11.941 @
    0.996; `cost` `cpu_s_per_gbit` **1.015 against 0.898** (interactive p99
    directionally worse in 3 of 4 rounds, inside its fragile floor). The
    latency triple held (clean 67-86 us, `transport-loss` 134-232 us, `loss1`
    41.6-42.4 ms). **Reverted whole** (`git checkout -- pump.rs`): two tokio
    tasks buying throughput with scheduler/wake syscalls moves CPU the wrong
    way for a CPU-per-byte goal. (An `ab17` probe that stubbed `probe_path_mtu`
    to `None` ran only at load 16-18 from another session and was stopped
    half-finished; its numbers are discarded, never quoted.)
- **Arm identity correction: `l3` in an `--ab-arm l4` table is NOT the TCP
  carrier.** `l3` is `Arm("l3", "l3")` (`kind == "l3"`), which runs
  `--transparent` (L3 TUN, no per-stream multiplex, and on a clean leg its
  `carrier.first_carrier` is `mhd` too — `ab16-cost` `carrier` evidence). The
  product TCP carrier on the L4 data plane is pinned with
  `MOLEHILL_DATA_CARRIER=tcp`: measured on `molehill`/`l4` earlier in
  `tp-tcp1.json`/`tp-tcp8.json`, **`bulk-1` 5.59 Gbit/s at 0.42 CPU-s/Gbit** and
  **`bulk-n` 13.66-14.24 at 0.65-0.66**. Compare pinned mhd against that pin
  (e.g. two wrapper scripts `exec env MOLEHILL_DATA_CARRIER={tcp,mhd}` passed
  via `--binary`/`--binary-b` with `--ab-arm l4`), not against `l3`. Likewise
  `transport` (`workloads.py` `run_transport`) runs `transport_harness` in
  `--mode mhd` against the `control` arm's `--mode tcp` raw socket: it prices
  the **mhd engine itself** (clean first-byte ~72 us vs ~26 us raw TCP; `loss1`
  ~42 ms vs raw TCP's ~246 ms 200-ms-RTO tail), never `MOLEHILL_DATA_CARRIER`.
- **Where `eb5f478`'s CPU actually goes (gprofng function shares, 2027-01-02).**
  Collected on `bulk-1` (dev) and `cost` (screen) while the host carried load
  ~17 from other jobs — **CPU shares are quoted, throughput is not**.
  Client `bulk-1` (9.48 s CPU): AES-GCM `open` 23.3 % inclusive; libc
  `memset`/`memcpy` block **17.7 %**, of which **`stripe_reader` itself is
  0.936 s** (its per-frame `BytesMut::zeroed(len)` `memset` + `calloc` 0.150 s,
  then overwritten by `read_exact` which copies 0.277 s inside
  `StreamIo::poll_read` — after `initialize_unfilled()` zeroes the slice again),
  `Piece::append` 0.344 s; `send` to the visitor 11.4 % (~one syscall per 32
  KiB stripe frame from `recv_loop`); `recvmsg` 5.8 %; `free` 2.2 % (mostly
  `recv_loop` freeing those `Bytes` on another task's thread) + `madvise` 1.5
  % + `realloc` 0.9 %. Server `bulk-1` (10.05 s): AES-GCM `seal` 22.6 % (on
  `mhd-seal`), `sendmsg` (GSO) 14.9 %, backend `recv` 7.7 %,
  `StreamIo::poll_write` -> `SendBuf::write` `Bytes::copy_from_slice` copy
  0.50 s + malloc 0.10 s and `SendBuf::append_to` 0.29 s, `lock_slow` 2.6 %.
  `cost` server (128.8 s CPU) shows the lock convoy and buffer churn at full
  mix: `sched_yield` alone **4.02 s (3.1 %)** inside `lock_slow` (inclusive
  **5.70 s**) plus futex syscalls in `lock`/`unlock` (~2.2 s);
  `StreamIo::poll_write` memcpy **5.65 s** + `malloc` **1.06 s** +
  `SendBuf::trim` `free` **0.78 s**; `std::sync::mpmc` seal-job channel +
  `SyncWaker::notify` syscalls ~2.2 s. One mechanical defect behind the
  `realloc` share: `Pipeline::handoff` did `std::mem::take(&mut self.jobs[which])`
  and `Sealed` returned only `(run, ok)`, so every deferred run re-grew a
  `Vec<SealJob>` from capacity 0 and freed it on `mhd-seal`; `RxInner` likewise
  allocated `opened`, `jobs` and `flags` afresh per batch. Round 7+ cuts these
  in order: recycle the stripe frame buffers (no `zeroed` per frame, one
  header read loop, reuse `send_loop` frame and `Sleep`), then recycle the
  pipeline job/flag/index vectors across handoffs, then address `SendBuf`
  chunk allocation/copy and lock hold times.
- **Deferred from v1.2.0** (recorded, not done): a `--check`/startup capacity
  warning (the `tunnels x 56` formula is documented and `/status` shows pool
  utilization); release signing/attestation (the `SHA256SUMS` verification is
  documented, and the rationale is in `docs/release.md`); the additive
  `run_with_config` library entry (upstream #514/#325); and a per-service quota.
- **The threading posture is the human's decision, and this round changed
  nothing for it.** The binary already runs a `multi_thread` runtime
  (`src/main.rs`, `min(cores, 8)` workers, `TOKIO_WORKER_THREADS` to override),
  so "add multithreading" is not a missing implementation: it is a question of
  whether to restructure. The evidence says more workers cost (0.93 s/Gbit at
  twenty against 0.64 at four), and that the binding costs are per-byte work
  (84 % of CPU in the kernel) and per-connection serialization (one yamux driver
  per tunnel; the lane's blocking lock, where sixteen workers expired four
  pairing budgets against one at four). §3 and the archive hold the numbers.

### Archive pointers

The numbered records this page has moved — the closed questions A, D, E, G, H,
I, the 1.0.0 exploration, the dependency pass, the release-tooling entries, the
truncation and L3 cycle on 2026-12-13 (§4.546-§4.562), the tree landing and
release on 2026-12-14 (§4.563-§4.564), and on 2026-12-28 the rollback's closure
and the v1.0.0 gate evidence (§4.565; the full withdrawal account is §4.556 in
the archive) — are in [`HANDOFF-archive.md`](HANDOFF-archive.md) with their
numbers unchanged: §4.1-§4.545 under the topics in §8, and §4.546-§4.565 under
the later part sections ("The truncation cycle and the L3 claim", then the tree
landing, release and closure). Each moved record says what it settled; none of
them is open work. Read the archive's Contents before re-deriving anything: a
question that looks new is very likely one that closed with a measurement
already in it.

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
- **The mhd stream hot path is lock- and allocation-light by construction.**
  Readers and writers park on per-stream `AtomicWaker`s; a write takes the
  connection lock once and the pump takes it once per run rather than once per
  packet; sealed frames open into one reusable per-connection
  buffer; in-flight records live in a sorted slab rather than one `BTreeMap`
  node per packet; and a per-stream end-offset heap makes byte-prefix
  confirmation local. The slab build's 8-round smoke A/B against the previous
  binary read **5.920 against 5.968 Gbit/s** and **0.470 against 0.476 s/Gbit**
  in clean `bulk-1`, **11.002 against 10.873 Gbit/s** and **0.620 against
  0.633 s/Gbit** in `bulk-n` at 1% loss. An isolated 8-round A/B of the
  prefix-index build against that slab build read **5.975 against 5.984
  Gbit/s** and **0.461 against 0.470 s/Gbit** clean, **10.931 against 10.967
  Gbit/s** and **0.631 against 0.625 s/Gbit** at 1% loss. None of these
  differences cleared the bench model's floors, so they are not claims; they
  are the no-regression readings behind the changes. An earlier 10-round loss
  test read the index at 10.82 against 10.95 Gbit/s and led to a conservative
  revert; the isolated re-test is what restored it.
- **The mhd connection is not being rewritten as a single-owner actor on this
  evidence.** Re-tested 2026-12-28 with `MOLEHILL_MHD_STATS=1`: in clean
  `bulk-1` the connection-lock wait was p50 = p99 = 0 µs, max 3 µs on the
  server and 77 µs on the client; in 1%-loss `bulk-n` it was p50 = p99 = 0 µs,
  max 9 µs and 38 µs. `seal`, `tx_build` and the copy phases dominate, not
  waiting for the lock. A single-owner actor would therefore have to pay for a
  new command/wakeup layer with no measured lock time to remove; the remaining
  copy budget is bounded (the one-owner study's 1.39x -> ~1.22x projection) and
  the receive zero-copy variant was already measured and reverted. Revisit only
  if a sampled cell shows non-zero lock waits.

### Sub-floor buffer/alloc cleanups tried and reverted (2027-01-02, goal round 8)

Three small memory-allocation cleanups were built, unit-tested and measured
with interleaved A/B (`--ab-arm l4`, `screen` profile, 4 non-warm-up rounds,
pinned mhd), and **all reverted** because none cleared the model's materiality
and interval legs on declared endpoints (`analysis.verdicts`:
`throughput_gbps` materiality **10 %**, `cpu_s_per_gbit` **15 %**, `cpu_cores`
**15 %**; `claim` additionally needs `ci == beyond` and `primary`):

1. **Stripe frame-buffer recycling (was local commit `2a0e4ee`, reverted).**
   Recycled `Vec` frame buffers back from `recv_loop` (`try_send` into an 8-slot
   channel), `send_loop` reused `frame` and one `Sleep` via `reset`, header
   read in one loop instead of `read_u8` + `read_exact`. 27 stripe tests +
   default/minimal clippy green. A/B vs `eb5f478` (`stripeA-*.json`):
   - `bulk-1`: throughput 4.689 -> 4.685 (`indistinguishable`, CI[-0.19,0.19]);
     `cpu_s_per_gbit` 0.716 -> 0.695 (`indistinguishable`, 2.96 % below the
     **15 %** materiality floor, even though CI ratio [0.014,0.037] is all one
     side and `sa=1.0`); `cpu_cores` 3.18 -> 3.08 (`indistinguishable`).
     Context `evidence.cpu_s` client fell ~9 % (system CPU ~20 %), but
     `evidence.cpu_s` is not a declared endpoint and did not lift
     `cpu_s_per_gbit` past its materiality floor.
   - `cost`: throughput (`indistinguishable`, −1.5 %), `cpu_s_per_gbit`
     0.937 -> 0.907 (`indistinguishable`, CI ratio [0.026,0.126], below 15 %
     floor), `rtt_p99_ms` **5.050 -> 5.349 ms (`indistinguishable`, model's own
     median — not hand-picked `samples` subsets)**.
   - `bulk-n`: throughput 10.845 -> 10.932 (`indistinguishable`).
2. **Seal/open pipeline vector recycling on top of (1) (was local commit
   `15f1754`, reverted).** Returned `Vec<SealJob>` in `Sealed` (fixing
   `mem::take` leaving capacity 0), `plan_opens`/`open_jobs` filled caller
   vectors, `RxInner` rotated scratch buffers. 174 mhd tests + clippy green.
   A/B vs (1) (`pipeB-*.json`):
   - `bulk-1`: throughput 4.976 -> 5.164 (`indistinguishable`, `delta_pct`
     −3.64 in model convention), `cpu_s_per_gbit` 0.673 -> 0.639
     (`indistinguishable`, 5.37 % < 15 % floor).
   - `cost`: throughput 9.190 -> 10.129 (`indistinguishable`, **9.27 % < 10 %
     materiality floor**, CI [-2.32, -0.49], `sa=1.0`); `cpu_s_per_gbit`
     0.920 -> 0.882 (`indistinguishable`, 4.2 % < 15 % floor);
     **`rtt_p50_ms` 1.954 -> 1.509 ms — the only `directional` verdict with
     `better=l4~b` and `material=True`** (CI [0.38, 0.49]); `rtt_p99_ms` 7.397
     -> 4.265 (`directional`, CI straddles threshold).
   - `bulk-n`: all `indistinguishable`.
3. **`SendBuf` `BytesMut` spare-chunk pool (uncommitted, dropped).**
   `write` filled pooled `BytesMut` and `trim` returned `try_into_mut()` back
   into an 8-buffer pool; 175 mhd tests green. `bulk-1` (`sendD-bulk1.json`,
   all measured rounds `ok=True`, clean 194 s run): throughput 4.955 -> 5.241
   (`indistinguishable`, 5.46 % < 10 % floor), `cpu_s_per_gbit` 0.651 -> 0.638
   (`indistinguishable`, 2.13 % < 15 % floor). Its `cost` A/B was **aborted for
   host storage/memory reclaim storms** (raw evidence
   `bench-20270102-050706/round0/arm-l3/iperf-raw/l3-stage-clean/meta.json` and
   `stderr.txt`/`stdout.json`: iperf3 `timed_out: true` after 106.1 s with
   empty stdout/stderr, cgroup `memory.events.max` = 604 275; `vmstat` `wa`
   50-60 %, `b` 20-32, `cs` 45-55k/s from other sessions). Its `bulk-n` A/B was
   **discarded as environment-poisoned**: ambient load spiked to 34.4 mid-run
   and both mhd arms collapsed (`l4` 6.06 / 2.31 / 6.51 / 4.38 Gbit/s, `l4~b`
   6.73 / 5.54 / 4.09 / 2.30) while `control` TCP held 44.8-49.1 Gbit/s.

5. **Single-stripe inline receive loop (uncommitted, reverted).** For
   `reads.len() == 1` skipped `stripe_reader` task spawn, mpsc channel,
   `BTreeMap` reorder and per-event `timeout` and read/delivered frames
   directly on the `recv_loop` task with a reused `Vec` payload (`finish_recv`
   shared the EOF/`hand_back` tail). Two unit tests + 24 `stripe::` tests, 271
   `transport::` tests, default/minimal clippy and 4 integration binaries
   (`carrier_policy_test`, `status_tcp_carrier_test`, `mhd_default_test`,
   `log_budget_test`) all green; release binary built clean. Pre-registered
   A/B against `eb5f478` (`/tmp/molehill-open4` vs single-stripe release,
   `single1-bulk1.json`, `--ab-arm l4 --rounds 6` plus `--primary` on both
   `throughput_gbps` and `cpu_s_per_gbit`):
   - `throughput_gbps` 4.7615 -> 4.9235 Gbit/s (`indistinguishable`, 3.3 %
     below the 10 % floor, CI straddling;
     model: `the run resolves 18.6 % against a 10 % floor — about 14 rounds
     would reach it` — 28 samples took 1113 s because host `sync`/page-cache
     release between samples took ~38 s each under external disk load);
   - `cpu_s_per_gbit` 0.7005 -> 0.6491 (`indistinguishable` — **7.9 % below the
     15 % materiality floor, `ci` state `within`**, even though CI ratio
     [0.0255, 0.055] is all positive, i.e. CPU per bit did drop consistently
     by ~8 % but less than the 15 % gate asks for);
   - `cpu_cores` 3.238 -> 2.981 (`indistinguishable`, `sa` straddling).
   Per §2 (`a change that does not beat its own gate is reverted whole`)
   reverted with `git checkout -- src/stripe.rs`. Pinned goal code is now
   identical to `eb5f478` plus `auto`-only Commit C (`162b0cc`).
**Method lessons recorded so the next round does not misread `just bench`:**
- `--ab-arm` names the second build `l4~b`, and `analysis.py` marks every
  `~b` verdict `twin=True`. `_aa_lines` only prints `twin` verdicts whose
  state is `claim`, and `twin` pairs are exploratory for `primary` (`_apply_family`:
  primary defaults to the scenario `headline` metric only). Read
  `analysis.verdicts(d)` or run a proper `compare` instead of grepping summary
  text for `l4 vs l4~b` — summary silence on `l4 vs l4~b` means zero twin
  claims printed, not that the pair was not computed.
- `claim` (`_decide`) requires `material` (`>=` materiality floor: 10 %
  throughput, 15 % CPU/Gbit), `p <= alpha_eff`, `ci` beyond the materiality
  threshold, and `primary` (`--primary <metric>` pre-registers a metric on a
  scenario whose `headline` is something else — `bulk-1`'s headline is
  `throughput_gbps`, so `cpu_s_per_gbit` is non-primary unless `--primary`
  names it!). With `n=4` pairs `min_attainable_p` is 0.125 and bootstrap CI
  over 4 pairs rarely lands entirely beyond a 10-15 % threshold — **a run
  aiming to justify a change needs enough rounds (e.g. `--rounds 6-8`) and an
  effect large enough to beat 10 % throughput or 15 % CPU/Gbit.**
- `compare A.json B.json` requires identical method fingerprint and host
  provenance and **both files run with `--aa`** (else `_no_aa_warning`
  downgrades every difference to `directional`).
- Buffer/alloc trims of 2-9 % `cpu_s` (and <5 % `cpu_s_per_gbit`) are real
  hygiene but do **not** clear this model's 15 % CPU/Gbit floor. Reaching
  `cpu_s_per_gbit <= 0.55` from ~0.64-0.67 needs a **structural** cut (>15 %
  total CPU per bit): fewer user-space copies/reassembly structures on the
  clean in-order receive path, fewer per-packet lock/clock acquisitions, or
  routing bulk to TCP in `auto` where TCP already costs less per bit (`0.42`
  on `bulk-1`, `0.65` on `bulk-n` from `tp-tcp*.json`).
### `auto` fallback re-probe and switch-hold fix (2027-01-02, goal round 8)

Two state-machine defects in `CarrierChoice` and its pool wiring (audit of
`carrier.rs` / `client.rs` during this goal):

1. **A pool that fell back to TCP never offered mhd again on its own.** The
   pool's repair `preferred` closure was `move || choice.carrier()`:
   `on_mhd_failure` sets `chosen = Tcp` for 60 s, and nothing flips `chosen`
   back unless a *new* pool or an L3 lane happens to call `try_mhd()` after
   the cooldown and succeeds (`reached_mhd`). On an L4 endpoint that already
   has a pool, tunnel repairs kept dialing TCP for the whole session even
   after UDP recovered — contradicting `configuration.md`'s "after 60 s"
   re-probe promise. Repair `preferred` now calls the new
   `CarrierChoice::dial_preference()` (`Mhd` iff `try_mhd()`, else `Tcp`):
   repairs dial TCP during cooldown, offer **one** mhd tunnel per repair once
   cooldown expires (the existing mhd dial closure already calls
   `reached_mhd()` on success and `on_mhd_failure()` on failure, so a failed
   probe re-arms the 60 s cooldown and a succeeded one flips `chosen` back
   without touching existing TCP tunnels).
2. **`reached_mhd` during a quality-switch hold made `try_mhd()` true inside
   the hold.** `prefer(Tcp)` stores both `retry_at_ms` and
   `switch_allowed_at_ms` at `now + SWITCH_COOLDOWN`; `reached_mhd`'s hold
   branch keeps `chosen = Tcp` but clears `retry_at_ms` to 0 — and `try_mhd()`
   only checked `retry_at_ms`, so after any reachability event `try_mhd()`
   answered `true` inside the 120 s hold (and with the new `dial_preference()`
   would have let pool repairs dial mhd inside a quality hold). `try_mhd()`'s
   non-`chosen==Mhd` branch now requires both `now >= retry_at_ms` and
   `now >= switch_allowed_at_ms`, keeping `prefer_inner`'s
   `retry_at_ms >= switch_allowed` invariant untouched.

Tests (pure unit tests in `carrier.rs`, no network fault injection):
`a_quality_switch_hold_keeps_try_mhd_false_after_reached_mhd` (hold keeps
`try_mhd`/`dial_preference` false through `reached_mhd`, opens when hold
expires) and `dial_preference_re_probes_mhd_after_a_fallback_cooldown`
(initial mhd -> fallback TCP during cooldown -> mhd offered after cooldown
while `carrier()` still reports TCP -> failed re-probe backs off again ->
`reached_mhd` restores mhd). Docs `configuration.md` and `configuration.zh.md`
updated together (repair dial added to the 60 s re-probe sentence);
CHANGELOG under `Fixed`. Pinned-carrier benches stand this policy down
(`forced_carrier()`), so this change targets `auto`/`mhd`-preference
deployments and is validated by unit + integration tests rather than a
pinned throughput claim.
### `auto` move refusals, bounded re-offer, and the measured bulk map (2027-01-02, goal round 11)

**Baseline map3 on `463d68b`** (binary `/home/dsh/tmp/molehill-463`,
`--profile screen --scenarios bulk-1,bulk-n --arms control,l4 --rounds 4 --aa`,
primaries `throughput_gbps` / `cpu_s_per_gbit` on both scenarios, method
fingerprint `db7d080bc5e5dfbf`; files `/home/dsh/tmp/map-*-bulk.json`, verdicts
`/home/dsh/tmp/map3-compare.txt`; all three `compare_files` refused=False):

- **pinned TCP vs pinned mhd: 8 claims, all TCP.** `bulk-1` 5.679 vs 4.957
  Gbit/s (+14.56 % claim); `cpu_s_per_gbit` 0.429 vs 0.682 (-37.11 % claim);
  `bulk-n` 14.905 vs 10.624 Gbit/s (+40.29 % claim), `cpu_s_per_gbit` 0.629 vs
  0.993 (-36.67 % claim); cores/RSS/threads claims follow (map3-compare.txt).
- **`auto` (unpinned) already moved `bulk-n`** to TCP (`wire_per_visitor_byte`
  1.008-1.009, 14.775 Gbit/s @ 0.614) but kept **`bulk-1` on mhd** (4.973 @
  0.686, wire 1.0625, exactly pinned-mhd's shape): `auto` vs pinned TCP carried
  a -37.42 % `cpu_s_per_gbit` claim (TCP better) and a -14.21 % throughput
  direction on `bulk-1` only. So the single-flow bulk missed the move.

**Root cause (read from code, then reproduced in the wires).**

- `pair_striped_group` sent `PrepareMove` **once**, at `MIGRATION_MIN_AGE`
  1 s with 4 MiB carried, although its comment promised repeated offers. The
  client's `prepare_move` at that instant calls `note_proven_bulk` and checks
  `pool.carries(Tcp)` at once - but the pool's `MixGate` needs `MIX_DWELL` 2 s
  (and up to `MIX_RESHAPE_COOLDOWN` 10 s) before it grows a kernel tunnel, so
  the first offer was refused and there was never a second. `bulk-n`, with 8
  groups, had later offers and moved; `bulk-1` stayed on mhd for life.
- The offer set `hand_back = true` before sending and nothing ever stored it
  back: a refused offer left a non-moving group with `hand_back = true`, and
  `recv_loop` skips `dest.shutdown()` for such a group at its natural end - the
  visitor's FIN is swallowed.

**Fix (`c347e64`).** One `SessionCmd` appended in place while dialect 6.2 is
unreleased (AGENTS.md §5; §5's v6.1 in-place extension is the precedent):
`SessionCmd::MoveDeclined(ServiceId, [u8; 4])` (postcard tag 5, after
`ChannelRefused` tag 4; a wire test pins the tag and the round trip). The
client's `prepare_move` stays synchronous: consent is still `stop_running_group`
(server sees `peer_done`), and **every** other branch - path re-sending at or
above `MOVE_MAX_PATH_RESENT_PCT`, pool without a tunnel on the target carrier,
group not running, service not carried, no pool, `carrier_for` None - sends
`MoveDeclined` over the existing session-command channel. On the server,
`MOVE_OFFERS` (process-unique `GROUP_IDS` key, removed by `MoveOfferGuard` on
every exit) wakes the mover: it stores `hand_back = false` at once and re-offers
after `MOVE_OFFER_RETRY_PAUSE` 1 s, up to `MOVE_OFFER_MAX_TRIES` 20 offers
(10 s reshape cooldown + 2 s dwell + tunnel dial with margin). A timer tick
never abandons an outstanding offer (an unanswered ask and a peer stopping at
its frame boundary look identical from outside); `biased` lets `peer_done` win
ties; only a refusal at the cap ends the loop with `Ok(false)`, spawning a
holder that keeps `control` alive until `task` ends so `control.stop` is not
dropped early. Path-loss refusals repeat harmlessly on the same cadence and
leave bulk on mhd that whole budget - that carrier's advantage zone is kept.

Tests: `protocol.rs` tag-5 + round trip; `server.rs` guard cleanup/delivery unit
test; paused-clock behaviour test `a_refused_move_leaves_the_group_running_and
_delivers_its_fin` (20 refusals -> `Ok(false)`, one pairing, no re-pair, map
cleaned, visitor gets clean EOF); `carrier_policy_test::
a_refused_early_move_keeps_one_backend_connection_and_clean_fin` (a real `auto`
pair, paced bulk crossing the 1 s offer: all bytes reach one backend connection
exactly once and end in a clean EOF). Docs: CHANGELOG `Fixed`,
configuration.md + configuration.zh.md (same sentence), internals.md mechanism
paragraph.

**After: map4** (binary `/home/dsh/tmp/molehill-c347e64`, commit `c347e64`,
same command and method fingerprint `db7d080bc5e5dfbf`; files
`/home/dsh/tmp/map4-*-bulk.json`, verdicts `/home/dsh/tmp/map4-compare.txt`):

| arm | bulk-1 Gbit/s | bulk-1 s/Gbit | bulk-1 wire | bulk-n Gbit/s | bulk-n s/Gbit |
|---|---|---|---|---|---|
| auto | 5.9195 | 0.4972 | 1.0269 | 15.2663 | 0.6193 |
| pinned TCP | 5.6287 | 0.4211 | 1.0099 | 14.8492 | 0.6200 |
| pinned mhd | 4.9916 | 0.6768 | 1.0637 | 11.0142 | 0.9928 |

- **`auto` vs pinned TCP: 1 claim** (`bulk-1` rss_peak_mib A.l4 -34.16 %);
  `bulk-1` throughput is now **indistinguishable** (+5.2 % B, inside the 10 %
  floor; baseline was -14.21 % directional) and `cpu_s_per_gbit` is -15.32 %
  directional (0.4211 vs 0.4972, threshold 15 pct, not a claim); `bulk-n` no
  throughput or CPU difference.
- **`auto` vs pinned mhd: no claims**, directional only: `bulk-1` +18.6 %
  throughput / -26.6 % CPU/Gbit; `bulk-n` +38.6 % / -37.6 %.
- **pinned mhd vs pinned TCP: 8 claims** (TCP better, same shape as baseline):
  `bulk-1` +12.76 % throughput, -37.79 % CPU/Gbit, -29.61 % cores, -36.64 %
  rss; `bulk-n` +34.82 % throughput, -37.55 % CPU/Gbit, -28.65 % rss, -21.43 %
  threads.
- **candidate `auto` vs baseline `auto` (`463d68b`)**: directional only
  (`bulk-1` +16.00 % throughput, -37.89 % CPU/Gbit, -21.55 % cpu_cores; the
  paired rounds were not unanimous / host drift); direction and size match the
  move. `bulk-1` wire 1.0269 sits between pure TCP 1.0099 and mhd 1.0637: the
  group moved mid-transfer once the 2 s dwell had produced the tunnel, so the
  residual mhd share is that dwell, not another missed offer.
- **The >=5.0 Gbit/s wording**: `auto` `bulk-1` 5.92 clears it and is 105.2 %
  of the same-run pinned TCP; pinned mhd's own `bulk-1` median is 4.99 (A/A twin
  5.06, baseline 4.957), which is reported as measured and **not claimed** as an
  improvement - this fix does not touch the pinned-mhd path.

**Cost on the same tree** (`--profile screen --scenarios cost --arms control,l4 --rounds 3 --aa`,
primaries `rtt_p99_ms`, `cpu_s_per_gbit`, `throughput_gbps`; three files,
fingerprint `81d7ad1096fc1480`, `/home/dsh/tmp/cost-{tcp,mhd,auto}.json`, verdicts
`/home/dsh/tmp/cost-compare.txt`; medians of the measured rounds, `clean` cell):

| arm | rtt_p99 ms | rtt_p50 ms | Gbit/s | s/Gbit | cores | threads | wire |
|---|---|---|---|---|---|---|---|
| auto | 1.8398 | 1.0411 | 11.5782 | 0.5852 | 6.701 | 28 | 1.0136 |
| pinned TCP | 2.2836 | 1.1283 | 13.8224 | 0.5888 | 8.076 | 22 | 1.0094 |
| pinned mhd | 2.5920 | 1.4694 | 11.3663 | 0.8963 | 10.124 | 28 | 1.0643 |

- **`auto` vs pinned TCP: 2 claims** - `throughput_gbps` +19.38 % A.l4 (pinned
  TCP carries more bulk in the mix: 13.82 vs 11.58) and `threads_peak` -21.43 %
  A.l4. Directional: `rtt_p99_ms` 2.2836 vs 1.8398 (**auto 19.4 % lower**, B.l4),
  `cpu_cores` 8.076 vs 6.701 (auto fewer), `cpu_s_per_gbit` indistinguishable
  (0.5888 vs 0.5852), `udp_rtt_p99_ms` 10.8395 vs 1.5021 (auto lower).
- **`auto` vs pinned mhd: no claims**, directional: `rtt_p99_ms` 2.592 vs
  1.8398 (auto -29 %), `cpu_s_per_gbit` 0.8963 vs 0.5852 (auto -35 %),
  `cpu_cores` 10.124 vs 6.701 (auto -34 %), `udp_rtt_p99_ms` 2.2585 vs 1.5021.
- **pinned mhd vs pinned TCP: 4 claims** - `cpu_s_per_gbit` -34.31 % A.l4,
  `cpu_cores` -20.23 %, `rss_peak_mib` -16.09 %, `threads_peak` -21.43 % (pinned
  TCP cheaper); directional `udp_rtt_p99_ms` 10.8395 vs 2.2585 (mhd lower).
- So `auto` is not dominated by either pin: against pinned TCP it wins the
  interactive tail (directional) and the core count while matching CPU per bit,
  and loses mixed-load bulk throughput (claim); against pinned mhd it wins
  throughput, CPU per bit and the interactive tail. Host drift between the
  three files was large (the control arm against itself: throughput 79.34 /
  86.98 / 105.03 Gbit/s), which inflates the printed thresholds (14.257 % for
  throughput) and is why only unanimous paired rounds are called claims. The
  TCP cost file also lost its warm-up control sample to a `TimeoutExpired` in
  `ip netns` (a harness hiccup; that sample has `ok:false`); its three measured
  control rounds were complete.
- **Why the mixed-load throughput sits between the pins.** The `auto` cost
  client log (`pool-stats` in the round's work dir) shows the pool starting at
  4 mhd, adding two TCP, giving one mhd back, adding a TCP: **3 TCP + 3 mhd**
  during the bulk stage (six tunnels, two spares over the configured four),
  then 3 + 2 at convergence; the pinned-TCP pool was 4 TCP. The bulk spine
  therefore had 3 TCP tunnels in `auto` against 4 pinned, with the interactive
  class left on mhd. That is the 13.82 vs 11.58 Gbit/s difference, and the same
  run carries it on 6.70 cores against 8.08 and 1.84 ms p99 against 2.28 ms. It
  is the isolation trade, not a missed move: `wire_per_visitor_byte` 1.0136 puts
  the bulk bytes on TCP (pinned TCP 1.0094, pinned mhd 1.0643).

**The pinned-mhd latency floors** (candidate `c347e64`, `MOLEHILL_DATA_CARRIER=mhd`,
`--profile full`, `--no-aa`):

- `transport` clean (arms control,l4, rounds 2): mhd first-byte p99 **67 / 69 /
  73 / 77 us** (reuse and fresh across the two rounds; raw TCP control 23 / 26 /
  26 / 29 us; stream errors 0; recovery p99 4-5 us). **Floor <=100 us met.**
- `transport` under `loss1` (arms l4, rounds 2): first-byte p99 **41.810 /
  42.121 / 42.158 / 42.194 ms** (reuse and fresh; errors 0). **~42 ms met** (the
  raw-TCP control's 200-ms-RTO tail under the same loss is 245.9-247.6 ms in the
  record above).
- `transport-loss` detect (arms l4) **follows the host's wake state, not the
  binary**: on a cold-idle host it reads ~207 us for both builds, and warmed it
  reads ~126 us. Candidate cold (117 / 144 / 231; 146 / 291 / 317; 122 / 174 /
  205 / 206 / 230 / 253 / 287 / 291; interleaved 116 / 179 / 204 / 211 and 120 /
  189 / 294 / 309): n=22, median 206 us, range 116-317, 9/22 <= 200. Baseline
  `molehill-463` cold (138 / 155 / 183 / 185 / 193 / 222; interleaved 177 / 265 /
  293 / 376 and 151 / 278 / 286 / 360): n=14, median 208 us, range 138-376, 7/14
  <= 200. **Warmed** (a short `smoke` `bulk-1` run immediately before the cell,
  the state the earlier records were taken in): n=24 over four runs, median 126
  us, range 73-284, **22/24 <= 200** (the two over are 251 and 284). The host is
  `intel_pstate` `powersave` (1.2 GHz when idle; `/sys/.../scaling_cur_freq` read
  1200000 through both, so the wake cost is not in that read, but the warm-up is
  what moves the cell). The recovery and seal paths are untouched and the
  baseline binary reproduces the cold reading, so there is no candidate-specific
  regression: **the <=0.2 ms floor is met on a warmed host (median 126 us), and
  both builds' cold-idle readings (median ~207 us) are reported rather than
  hidden.**
- The four-round pinned-mhd `bulk-1` median 4.9916 (A/A twin 5.0606, baseline
  4.957) sits on the 5.0 line; the six-round confirmation below reads 5.0152.

**Six-round confirmation of `bulk-1`** (`--profile screen --scenarios bulk-1 --arms
control,l4 --rounds 6 --aa`, primaries throughput and CPU; fingerprint
`527e959e25d52574`; files `/home/dsh/tmp/b1-{mhd,tcp,auto}-6r.json`, verdicts
`/home/dsh/tmp/b1-6r-compare.txt`; per-run control drift <= 2.54 %):

| arm | bulk-1 Gbit/s | s/Gbit | wire | A/A twin Gbit/s |
|---|---|---|---|---|
| auto | 5.8378 | 0.5002 | 1.0269 | 5.7730 |
| pinned TCP | 5.6098 | 0.4395 | 1.0097 | 5.5740 |
| pinned mhd | 5.0152 | 0.6771 | 1.0637 | 5.0446 |

- **`auto` vs pinned TCP**: no throughput or CPU/Gbit difference survives (one
  claim: `bulk-1` rss_peak_mib A.l4 -34.05 %). `auto` throughput is **104.1 %** of
  the same-run pinned TCP and 116.4 % of pinned mhd.
- **`auto` vs pinned mhd**: directional only - +14.09 % throughput, -35.37 %
  CPU/Gbit, -21.24 % cores for `auto`.
- **pinned mhd vs pinned TCP**: claims `cpu_s_per_gbit` -35.09 % A.l4,
  `cpu_cores` -28.87 %, `rss_peak_mib` -37.86 %; throughput +11.86 % directional
  - pinned mhd is **89.4 %** of pinned TCP at six rounds (its own A/A twin spans
  4.989-5.105 Gbit/s, so 90 % is inside the run's scatter). The `>=5.0 Gbit/s`
  wording is met by `auto` (5.84) and at the median by pinned mhd (5.015, range
  4.989-5.105); the `>=90 % of the same-run pinned TCP` wording is met by
  **`auto` (104.1 %), not by pinned mhd (89.4 %)**. No improvement is claimed for
  pinned mhd, whose path this commit does not touch.

**`auto` on a UDP-blocked tunnel leg (the fallback).** `--condition udp_blocked
--condition-leg tunnel --profile screen --scenarios bulk-1 --arms control,l4
--rounds 4 --aa` on the candidate (`/home/dsh/tmp/udp-blocked-auto-bulk1.json`):
`l4` carried `bulk-1` at median **5.630 Gbit/s** (5.2574 / 5.6247 / 5.6357 /
5.6399), **0.4325 s/Gbit** (0.4215-0.4420) and `wire_per_visitor_byte` **1.0095**
(1.0094-1.0105) - the TCP carrier's own overhead, so the mhd dial could not
establish and the fallback carried the flow at pinned-TCP level (pinned TCP
`bulk-1`: 5.610 @ 0.4395, wire 1.0097). Clean `auto` on the same method reads
5.92 Gbit/s and wire 1.0269, and its client log records `data endpoint will try
this carrier first carrier="mhd"`. The re-probe after the fallback cooldown and
the delivery guard stay test-covered (`carrier.rs`
`dial_preference_re_probes_mhd_after_a_fallback_cooldown`,
`a_quality_switch_hold_keeps_try_mhd_false_after_reached_mhd`; `multiplex.rs`
`the_delivery_guard_moves_a_tunnel_that_is_alive_but_undelivering`), not
benched.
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
| 15 | Split the dialing pump into `receive_loop` + `spawn_sender` (with or without `mhd-open`, with per-batch `wake_pump`) | `bulk-1` +9.6 % throughput costs +14 % CPU/Gbit (0.675 -> 0.769), syscalls +58 %, `cost` CPU 0.898 -> 1.015; reverted uncommitted |
| 16 | Raise `WINDOW_FLOOR` 4x (256 KiB -> 1 MiB) on `bulk-1` | flight rose to 1.39 MB, throughput unchanged (4.05 -> 4.11 dev) — the window is not `bulk-1`'s limit; reverted |
| 17 | Stripe `Vec` frame-buffer recycling (`BytesMut::zeroed` removed per frame) | 27 tests green, client context `cpu_s` 9 %, but model `indistinguishable` on all declared metrics (`bulk-1` CPU/Gbit 3.0 % vs 15 % floor); reverted |
| 18 | Seal/open handoff `Vec<SealJob>`/`OpenJob`/`flags` capacity recycling | `cost` throughput 9.27 % (<10 % floor, `indistinguishable`), `rtt_p50` `directional` only; `bulk-1` `indistinguishable`; reverted with #17 |
| 19 | `SendBuf` pooled `BytesMut` chunk allocations | `bulk-1` `indistinguishable` (throughput 5.5 % <10 %, CPU/Gbit 2.1 % <15 %); `cost`/`bulk-n` runs destroyed by host I/O reclaim storms; dropped uncommitted |
| 20 | Fuse single-stripe receive loop (no reader task / mpsc / reorder map / per-frame timer) | 6-round pre-registered A/B: throughput `indistinguishable` (3.3 % <10 % floor, host scatter 18.6 %), `cpu_s_per_gbit` −7.9 % consistent CI but <15 % floor (`within`) `indistinguishable`; reverted |

One row is **not** in this table because it worked: the striped group's reorder
deadline was **2 s**, shorter than an 11.9 s carrier stall, so the reader failed
the group before the transport could finish. Thirty seconds gives **11/12**
integration runs against 13/24. That is the only structural change this cycle
that moved a number, and it moved the *bulk* stall, not the clean tail.

---

## 7. Environment and reproduction

**Tools and entry points**

- `just` — the one entry point, in eight layers (`just` alone lists them);
  `just doc <words>` searches the pages, `just build-release` builds what the
  bench measures, and every recipe below is one of its groups.
- `just check` — the full chain (fmt, machete, ruff, pyright, bench selfcheck,
  clippy three times, serial tests, docs, secrets).
- `just bench doctor` — **run this first after any container restart.** The
  release binary survives in `target/` while source mtimes do not, so a stale
  build silently measures the previous tree: one `cargo build --release` turned a
  91.98 ms "failure" into a 22.50 ms pass.
- `sudo -n env MOLEHILL_MHD_STATS=1 just bench run --profile sweep --out ~/tmp/<name>.json --force`
  — the full sweep, six arms, ~5 hours at scale 1. `just bench gate <file>` judges
  it; add `--baseline <record>` for the regression half.
- **A diagnostic of the l3 arm** — about an hour, and the instrument the L3
  record asks the next sweep to use:
  `just bench run --profile full --scenarios timeline --arms l3 --rounds 1 --warmup-rounds 0 --no-aa --binary ~/tmp/arm-l3-stats --out ~/tmp/l3.json --force`,
  where that wrapper is `exec env MOLEHILL_MHD_STATS=1 target/release/molehill "$@"`.
  `MOLEHILL_MHD_STATS=1` prints the per-end drop breakdown once a second at
  **`INFO`** and costs nothing measurable; `unclaimed` / `no_slot` and the
  per-member `draining` / `peer_draining` flags are what name a stuck
  retirement (§4.553, archive). For a *trace* instead, use
  `RUST_LOG=molehill=debug` — knowing that it writes ~500 MB a stage and that a
  daemon starved by its own logging is not the same experiment.
- `just interop`, `just l3-accept` — dialect refusal and the L3 acceptance run.
- `just mhd-cost`, `just test-netns` — the two ignored mhd diagnostics: the
  loopback per-byte cost (Gbit/s and cpu-s/Gbit; seconds, no root) and the
  path-MTU clamp on a 1 280-byte v6 loopback in a fresh netns (needs
  unprivileged `unshare -n`, or sudo where that is disabled).
- **`just mem-index` / `just mem-query <words>`** — the local ranker over
  the decision record (HANDOFF, the archive parts, the docs and the source
  comments). The index is derived and uncommitted, one directory per commit
  under `~/tmp/molehill-mem/`; build it after a checkout and then ask it the
  questions that have no §4.N yet.
- **Peer binaries live in `~/tmp/bench-peers`.** `just bench peers fetch`
  resolves each tool's *latest* GitHub release and records what it loaded in
  `meta.method.peer_versions`, so the version line in a result is evidence rather
  than configuration. `just bench peers check` makes the same comparison without
  downloading and exits non-zero when an installed peer is not its repository's
  latest release — run it (then `fetch` if needed) before a sweep; the resolved
  versions are part of the method record, so a peer that moved is a re-baseline.
  On 2026-12-31 that is frp 0.73.0, rathole 0.5.0 and nps 0.26.10 (v1.1.0's record
  used frp 0.72.1); rathole's releases follow the project's move to
  `rathole-org/rathole`.

**Current gate evidence (v1.2.0 tree, then the v1.1 tree's release evidence)**

| gate | result |
|---|---|
| v1.2.0 tree | `just check` **green** on 2026-12-31 at `b2ab8c7` (the version bump; the work is `217e36a`, `7435587`, `aa14d25`): 543 lib tests (2 ignored) and every integration test binary, including the eight new ones, clippy three times, ruff/pyright, docs alignment, bench selfcheck 1 240 checks, secret scan, audit/deny/outdated; the two feature-leg test builds compile. `just bench gate` and `just tag-check` await the sweep; `just interop` is green against v1.1.0 and v1.0.0 (next row) |
| `just interop` (v1.2.0) | **green** on 2026-12-31 (v6.2 build) — 5 passed against v1.1.0 (v6.1: different dialect, refused both ways, unknown dialect refused locally on both servers) and 5 passed with `MOLEHILL_OLD_TAG=v1.0.0` (v6.0: refusal both ways). The matrix reads the peer's release from its `--version` output and maps it to a schema/dialect row; the same-dialect forwarding branch has no released peer in this cycle |
| issue #14 acceptance | **run 2026-12-31** on the deterministic items: `mhd_default_test` 1, `carrier_policy_test` 1, `client_lifecycle_test` 4 (two added after the pass: empty-services hot reload, policy-refusal replay), `server_lifecycle_test` 2, `config_check_test` 11, `status_diag_test` 6, `watcher_symlink_test` 1, `server_ingress_test` 3, `transport::mhd` 158 (2 ignored), `transport::multiplex` 49, `transport::pool` 12, `transparent` 113, regressions (hot_reload 2, log_budget 2, startup_failure 4, status_api 4), interop 5 + 5, `check-docs`, the release-README rewrite; `just mhd-cost` (1.360 cpu-s/Gbit loopback) and `just test-netns` (1232-byte v6 sessions) run. **Item 1 (loss cells, A/A) and the veth/fragmentation half of item 3 are not measured** — pending a quiet host |
| `just check` (v1.1) | **green** on the v1.1 tree, 2026-12-29 — the whole chain: 504 lib tests (1 ignored), all integration test binaries, clippy three times, ruff 0.17.7 and pyright, docs alignment, bench selfcheck 1 240 checks, pre-commit and pre-push layers |
| `just powerset` | **green** on this tree, 2026-12-29 — library feature combinations, plus `cargo check --tests --no-default-features --features server,client,transparent` |
| `just interop` | **green** on `81889c0`, 2026-12-29 — 3 passed, 0 failed. The first run failed 3/3 on the test's own bugs: three separate `ports::free()` calls reused the same stable port, and the raw hello still had the one-byte v3 layout; both are fixed in `9b6c6be` |
| CI | **green on `50796a6`**, 2026-12-29, run 52530801801 — the release commit's full chain: every job passed, including `full check chain`, the feature powerset, `test noise`, `test noise + multiplex`, `test server lib`, `test client lib`, `test transparent lib`, both macOS builds and the Windows build/tests; the Docs run 52530801825 is also green. It was green on `81889c0` before it (run 52428757176); the red runs before that (622ce00, d0d84a1, 9b6c6be) carried the same two failures, fixed in `81889c0`: shared fixtures and the hot-reload writer put the multiplex-only `tunnels` key in a no-multiplex build's config, the status tests asserted a pool width a no-multiplex build does not have, and two Windows config tests predated schema 2 (one missed `config_version = 2`, one embedded a Windows path unescaped in a TOML basic string) |
| `just bench gate` | **PASS** without a baseline on `benches/records/results-bench-v1.1.0.json`, 2026-12-29: 171 triples at fingerprint `988260eca3999060`, revision `['v1.0.0-16-g7bbc4cc', True]`; 108 staged cells with a throughput sample; 105 endpoint-invariant samples; SLO on 4 clean-stage cells; capacity control/`molehill`/`l3` 8 of 8; half-close 2 subject cells carry the tail; drift checked; the `l3` `udp_blocked@tunnel` silence is a between-stage wedge, reported not judged; frp's 4 of 8 is a peer finding |
| `just tag` / tag push | **v1.1.0 tagged at `50796a6`**, 2026-12-29 — annotated tag object `3fa4444c`, tagger date 2026-12-29 14:45:22 UTC; `just tag` passed the pre-tag review, and the tag-only push passed the pre-push release review. Pushed after the explicit human go-ahead (AGENTS.md §5) |
| Release | **v1.1.0 published 2026-12-29**, release run 52544577245 green — ten build legs, `every artifact built`, GHCR, `Create GitHub Release` and `Publish to crates.io` all succeeded. Verified independently: the Release has 10 archives + `SHA256SUMS`, and `sha256sum -c` passes on all ten; the release notes equal `githooks/changelog-notes 1.1.0` output; GHCR `:v1.1.0` and `:latest` return the same index digest `sha256:9a157bfc0f6e16e23aad8c8711a116d123214b777f56732128d89aa2a4e67f0b` (linux/amd64, linux/arm64); crates.io `molehill-rathole` 1.1.0 exists, not yanked, published 2026-12-29T15:00:13Z. The gnu archive's binary reports `Build Version: 1.1.0`, `Commit SHA: Some("50796a6")` |
| v1.1.0 release gates | **all done**: the sweep ran on a quiet host on 2026-12-29, all six arms in 16 923 s, and `just bench gate` passes without a baseline (§3, and the gate row above); the tag was pushed after the explicit human go-ahead and the release run is green (rows above). The failed 2026-12-28 attempts aborted on the `control` arm's `timeline` (`ip netns exec … python3` timed out at 8 s) while another session ran 8–9 `rurouting` CPU processes; their results stay in `~/tmp/bench-v1.1.0-aborted-130057.json` and `~/tmp/bench-v1.1.0-aborted-2-134915.json`, never release artifacts. The v1.0.0 record and its gate evidence are §3 and §4.565 |

**Host and harness traps (each cost real time)**

- **The local chain does not build CI's feature legs.** `just check` compiles the
  test targets with default features only and `just powerset` checks the *library*
  across combinations, so a `#[cfg]` mistake inside a test file survives both and
  fails in CI's matrix. After touching cfg-gated test code, build the legs by hand:
  `cargo test --tests --no-default-features --features server,client,noise,hot-reload,multiplex --no-run`
  and `--features server,client,transparent`. Two commits on 2026-12-12 were red for
  exactly this (`cannot find function … in crate`).

- **`cargo test` stops at the first failing test target, so one CI failure
  hides the next.** The `test noise` leg on 9b6c6be showed only
  `hot_reload_test`; fixing it exposed shared fixtures failing in
  `integration_test`, and then the status tests. Run the whole feature leg
  locally (`cargo test --no-default-features --features
  server,client,noise,hot-reload -- --test-threads=1`) after the first fix,
  not one target at a time.

- **Fixed ports.** The integration test binds 2333/2334. A killed test leaves its
  binary alive holding them, and every later run fails at startup with
  "connection refused", which reads like a product failure. Check
  `ss -ltn | grep :2333` and `pgrep -af 'deps/integration_test-'` first.
- **`pkill` self-match.** A pattern that appears in the loop's own command line
  kills the loop. Match the child only, or use a bracket pattern (`[i]perf3`).
- **Network namespaces.** A bench that dies leaves `mhbvis`/`mhbsrv`/`mhbcli`
  behind; delete them before the next run, and never delete one while a bench is
  still running — that is how one sweep was destroyed.
- **Another session's CPU load kills a sweep through the instrument, not the
  product.** Both 2026-12-28 v1.1.0 attempts died on the `control` arm's
  `timeline`: `ip netns exec … python3` timed out at 8 s while another session
  ran 8–9 `rurouting` processes (load 13–17 on 20 cores). The same shape is
  §4.543 in the archive. A missing `control` `timeline` fails the coverage gate,
  so abort and rerun on a quiet host; check `uptime`, `pgrep -af
  'rurouting|pcbworld'` and `just bench doctor` before starting, and keep
  aborted results in `~/tmp`, never in `benches/records/`. The 2026-12-29 run
  completed all six arms in 16 923 s on a quiet host (load below 1 at the
  start, no other session's heavy process). The 2026-12-31 v1.2.0 attempt was
  stopped about ten minutes in, at the user's request, while another session
  ran `rurouting` processes (load 3–13); its artifacts stay in
  `~/tmp/bench-20261231-045006` and
  `~/tmp/bench-v1.2.0-aborted-20261231-045006.json`, never a release artifact,
  and the v1.2.0 sweep is still pending on a quiet host.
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

`HANDOFF-archive.md` holds the research record. Its index at the top is the way in; the body is not in date order.

| topic | what is there |
|---|---|
| **The truncation cycle and the L3 claim** (moved 2026-12-13) | §4.546-§4.562 with their numbers unchanged: the scheduler's pinned-carrier rotation, the three truncation fixes of §4.558/§4.559/§4.562, the L3 claim's silence and the two mechanisms behind it (§4.552/§4.553), the two verification rounds (§4.560/§4.561) and the fixed-on-the-way list (§4.547-§4.551) |
| **The tree lands on `main`, and the pre-tag round** (moved 2026-12-14) | §4.563: the account the live §0 carried until 2026-12-14, verbatim — the withdrawal and the history rebuild, the truncation closures, the review round's pins and page repairs, UPX 5.3.1 and the action pins — and then the seven commits that followed it, each with the evidence that closed it |
| **The 1.0.0 release, and the closure of its rollback** (appended 2026-12-15 and 2026-12-28) | §4.564: the release is out; the macOS runner fleet and two test-port fixes. §4.565: the last two rollback items close, and the v1.0.0 release's gate evidence |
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

Entry point for a specific question: the generated index in `HANDOFF-archive.md`
gives one row per `§4.N` — date, state, what it settles, and the `part:line` to
read — beside the eleven verbatim parts and what each holds. A citation is
looked up by number, never by reading a part whole; `just archive-index` regenerates
the index from the parts, and `just check` fails a hand-edited record or a
citation that resolves to nothing. When a question has no number yet,
`just mem-query <words>` ranks the same corpus on this machine.
