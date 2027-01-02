# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- **`/status` reports each data endpoint's carrier decision.** `carriers[]`
  names the endpoint, the carrier chosen now, the configured preference behind
  it, the last decision's reason and age, and when a re-decision is due. A
  fallback to TCP is no longer visible only in the one `INFO` line that
  announced it. Additive to `schema_version` 1.

- **`/status` answers browser preflights and `HEAD`.** A cross-origin browser
  panel sends an `OPTIONS` preflight before a request carrying `Authorization`;
  `/status` now answers it with `204` and `Access-Control-Allow-Methods` /
  `Allow-Headers`, mirrors the `GET` headers for `HEAD` without the body, and
  sends `Access-Control-Allow-Origin` on every response including `401` and
  `405` (which also carries `Allow`). The bearer token is still required for
  `GET` and `HEAD`.

- **`/status` reports local-backend failures and splits non-active services.**
  `services[].actual.local_failures` counts failed local connection attempts and
  `last_local_error` names the last one; `summary.services` and
  `summary.claims` keep `down = configured - active` and add `disabled`,
  `registering`, `rejected` and `disconnected`. Additive to `schema_version` 1.

- **A delivery guard for tunnels that are alive but delivering badly.** Under
  60 % delivered, or at least 4 % re-sent with under 90 % delivered, over three
  one-second windows, a pool moves its endpoint's carrier decision to TCP and
  hands one tunnel over, at most once per 120 s cooldown.
  `MOLEHILL_TUNNEL_CARRIER_RULE=1` adds the probe and supersedes the guard; a
  forced carrier or a TCP pool stands it down.

- **Release archives carry working README links and a checksum recipe.**
  `tools/release_readme.py` rewrites the README relative links to the tag's
  absolute URLs in both the release workflow and the macOS arm64 action, and the
  release page documents `SHA256SUMS` verification.

- **Container image metadata.** The image carries OCI labels and a `HEALTHCHECK`
  on `molehill --version`; the deployment page states the no-shell exec limit and
  that there is no server health endpoint.

- **`--check` shows a transparent claim's lane budget.** The effective view
  prints `lanes=<n>` for a claim instead of the forwarding profile's
  `tunnels=4`.

- **`just mhd-cost` and `just test-netns` run the two ignored mhd diagnostics.**
  `mhd-cost` prices a bulk stream on loopback (Gbit/s and cpu-s/Gbit) as a
  seconds-long direction alarm for the engine's per-byte cost; `test-netns`
  runs the path-MTU clamp test in a fresh network namespace with a 1 280-byte
  v6 loopback, so the host's own `lo` is never reshaped.

- **`just bench peers check` reports whether each installed peer is its
  repository's latest release.** It compares the cached peers with GitHub's
  latest release without downloading and exits non-zero when one is stale or
  missing; `just bench peers fetch` installs the newest release. A release
  sweep starts with `check` then `fetch`, and because the resolved versions are
  part of the method record (`method.peer_versions`), a peer that moved since
  the previous record is a re-baseline: the gate runs without `--baseline`.

### Changed

- **The `mhd` receive path opens a bulk batch's sealed payloads off the
  pump.** A dialing pump used to apply every received datagram itself — parse,
  AES-GCM open, append — and the open was ~0.8 µs of the ~1.5 µs a datagram cost
  it, in the one task that capped `bulk-1`. A bulk-sized batch (eight sealed
  frames or more) is now planned under the connection lock, opened **in place**
  in the receive buffer by a per-lane `mhd-open` thread, and applied by the pump
  in arrival order, so the open overlaps the pump's receive and apply. A batch
  that is not a burst — a request, a response, a handshake — keeps the inline
  path, and the wire is unchanged. Interleaved A/B, pinned mhd, 4 rounds:
  **`bulk-1` 4.30 → 5.17 Gbit/s (+16.8 %)**, `bulk-n` 11.46 → 12.06 (+5.3 %);
  `transport` clean first-byte p99 72–78 µs (control 25–28),
  `transport-loss` detect 117–167 µs and `loss1` transport 41.8–42.4 ms, all
  unchanged. **Cost:** CPU per byte rose — the opener's in-place pass crosses
  cores, so `cpu_s_per_gbit` on `bulk-1` went 0.61 → 0.67 with `cpu_cores` +25 %
  and `rss_peak_mib` +11 % (three receive buffers a lane); `HANDOFF.md` records
  the measurement and the next step.

- **The `mhd` sender's AES-GCM seal moved off the pump's serial path.** A pass
  built its run — pick, header, payload copy, bookkeeping and the seal — and
  then posted it, so the seal (~35 µs of a ~110 µs pass) was paid by the one
  task that also had to build and send. The pump now builds a run unsealed,
  hands it to a sealer thread, and posts the **previous** run while this one is
  sealed. Only a sealed record whose stream has been acknowledged and whose
  flight is wide is deferred; an opening or small-flight record — a request, a
  handshake, a lone repair — is still sealed in the pump, so the latency cells
  pay nothing for the handoff. The wire is byte-identical
  (`a_deferred_seal_writes_the_packet_the_inline_seal_writes`). Interleaved A/B,
  pinned mhd: **`bulk-n` (8 streams) 10.00 → 10.98 Gbit/s (+9.8 %) at 1.02 →
  1.00 CPU-s/Gbit**; `bulk-1` 4.23 against 4.17 Gbit/s (inside the noise — that
  cell is bound by the receiver's per-datagram loop, not by the pump, and
  `HANDOFF.md` carries the measurement). `transport` clean first-byte p99
  69–83 µs and `transport-loss` detect 143–159 µs (one 362 µs sample), both
  unchanged; the cost is one `mhd-seal` thread per bulk lane.

- **The `mhd` pump no longer takes the connection lock for its per-pass
  statistics when the stats switch is off.** The pass's own clock, gap and
  yield fed only the `mhd window` line, yet three `shared.with` calls a pass
  ran in production too — three of a lane's lock acquisitions a pass out of
  about six. They are behind `MOLEHILL_MHD_STATS` now; an interleaved A/B on
  `bulk-1` read 4.29 against 4.29 Gbit/s (neutral) on a host that was still
  loaded.

- **Two per-packet costs left the `mhd` pump's hot path.** The stream pick
  takes the pass's own `now` instead of reading the clock twice a packet (1.3 %
  of the server's CPU on a bulk lane), and a retired record trims its stream's
  end-offset heap in place instead of taking the heap out of the map and back
  (two lookups and a move a record). Interleaved A/B against the build before
  them (3 rounds, clean loopback, pinned mhd, `bulk-1`): **3.83 to 3.98 Gbit/s**
  (+3.8 %). What is left is a pass of 44 packets at ~110 µs, a third of it
  ring AES-GCM at 1.6 GB/s on this CPU; `HANDOFF.md` carries the ceiling
  analysis and the one experiment that was rejected (trading the pump's yield
  for throughput cost the mixed cell's interactive tail).

- **An `mhd` pump takes the connection lock once per run, not once per
  packet.** A bulk lane built 44 packets a pass and acquired the connection's
  blocking mutex before each; `gprofng` priced that contention at 17 % of the
  server's CPU inclusive in `lock_slow` (13 % of it in `sched_yield` inside
  the spin) at 3.4 Gbit/s on `bulk-1`. One acquisition for the whole run —
  the unit the socket takes anyway — read **3.58 to 3.77 Gbit/s (+5.3 %)** and
  **0.75 to 0.67 CPU-seconds per Gbit (-10 %)** against the build before it in
  an interleaved A/B (3 rounds, clean loopback, pinned mhd, `bulk-1`).

- **The wire dialect is 6.2: a packet number is no longer the AEAD nonce.**
  `mhd` retransmissions re-send under the record's own packet number so the
  receiver's cumulative frontier can pass a lost packet and retire everything
  below it; the AEAD nonce is now a 64-bit salt that every numbered packet
  carries in its header, fresh for each transmission. Every stream packet is
  eight bytes longer; the control channel and registration are unchanged. A
  v6.1 peer (v1.1.0) is refused in both directions: upgrade both ends together.

- **The carrier-mix policy no longer cycles the pool under mixed HTTP/HTTPS
  traffic.** A mix target must hold for 2 s before the pool acts on it, a
  different target waits out a 10 s reshape cooldown after a reshape, and a pool
  converging on an accepted target keeps its spares until the target is reached
  instead of bouncing between `count` and `count + 1`. Failure repair is never
  delayed: a pool short of its count still dials at once.

- **Pool size changes name their cause.** The pool timeline and its logs separate
  failure handling (`+repair`, `-dead`) from carrier-mix convergence (`+mix`,
  `-mix`).

- **A configured status listener that cannot bind fails client startup**, with an
  error naming `status.bind_addr`, instead of running without its configured
  endpoint.

- **Hot reload is quieter and follows symlinks.** A service change is logged at
  `DEBUG`, a save's watcher burst rescans once, a symlinked or Kubernetes
  ConfigMap-style config reloads (the watcher follows the link target), and the
  duplicate pool-level `Listening at` lines are gone.

- **The mhd window line reports `phase=open|additive|recover`, `loss_permille=`
  and `datagram=`** (replacing `slow_start=`), and the 32 MiB socket-buffer
  shortfall is logged once per process at `INFO` with the sysctls that lift the
  clamp.

- **`--version` and `-V` agree.** The program name is `molehill`, both first
  lines read `molehill v<version>...`, and build metadata is formatted
  (`Commit SHA: <sha>`, not `Some("...")`).

- **A client may declare zero services.** Omitting `[client.services]` or
  writing it empty is valid, so removing the last service is expressible and
  hot-reloadable.

- **README and guide claims match the shipped defaults.** One connection is one
  stream on one tunnel; mhd lanes carry native streams; only client services
  hot-reload (`tunnels`, carrier, `data_enable` and L3 config restart the
  instance); the capacity is `tunnels x 56` streams (224 at 4, 448 at 8); the
  v1.0->v1.1 migration guide maps the profile-level keys. Deployment guidance
  drops the non-existent proxy example, corrects the bridge Compose client key
  to `control_addr`, documents 600 permissions with rootless Podman
  `--userns=keep-id` and the SIGTERM/SIGINT shutdown contract, and corrects the
  image size to ~1.7 MiB.

- **Benchmark pages mark their superseded readings in place**, and the
  2026-11-19 mhd loss cells (0.74 vs 2.10 and 0.11 vs 0.13 Gbit/s) are marked as
  predating the mhd window-recovery rule and not re-measured since.

### Fixed

- **`auto` carrier moves are not lost on one early refusal.** A bulk visitor
  connection offered a move at the one-second mark used to decline silently
  while its pool was still growing a tunnel on the target carrier, and a
  refused move left its half-close flag stuck on. Refusals now report back at
  once and leave the connection and its close behavior untouched, and the
  server re-offers every second (up to 20 times in total) so a proven bulk
  flow moves once the target tunnel is up. This extends development dialect
  6.2 in place with one session command before the 1.2.0 release tag.
- **Existing pools re-probe mhd after a fallback cooldown.** A tunnel pool that
  fell back to TCP kept dialing TCP for tunnel repairs for its whole life,
  even after the 60 s mhd retry cooldown elapsed; repair dials now offer mhd
  once that cooldown has elapsed, and a failed re-probe starts the cooldown
  again. A deliberate carrier switch's hold also keeps mhd off new probes for
  the whole hold even when a reachability event arrives during it.

- **A refusal by the buffer's time budget is recorded as a buffer refusal, not
  a window one.** The classification compared the peer's credit, the congestion
  window and the held-buffer ceiling, and left out the buffer's time budget
  (`buffer_budget()`, two products of the path) — so a bulk writer stopped by
  it was counted under `w`. On `bulk-1` at a 1 MiB `cwnd` the ledger read
  `refus=12301w` while `buffered` sat on its 1 MB budget and the flight held
  one send run; `window_bound()` reads that counter for the recovery evidence,
  so the label was not only a log line.

- **A missing range behind a later delivery is declared lost at the
  acknowledgement, not at the age deadline.** The delivery-time (RACK-style)
  rule: a small record sent before one the peer has just acknowledged has had
  that whole round trip to arrive, so the acknowledgement itself declares it
  lost. The packet threshold needs three later numbers and the age rule waits
  for its timer, so neither fired on a short flight: `transport-loss` (three
  packets in flight, the middle one dropped, a clean loopback leg) re-sent the
  hole 2.22-2.26 ms after the later packet went through, and now does so in
  0.11-0.15 ms. Bulk flights keep the packet threshold and the 9/8-round-trip
  age rule unchanged.

- **A small-packet `mhd` flow is no longer paced as a flood.** The pacer's
  flood gate compared datagram bytes — headers included — with acknowledged
  payload bytes; on a 64-byte request/response flow the framing is about as
  large as the payload, so a clean loopback path read as a flood and the pacer
  engaged. Its token unit is a full 1 400-byte datagram and each
  sub-millisecond token wait rounded up to Tokio's 1 ms timer tick, so about a
  fifth of requests paid 1.1 ms. The gate compares posted payload with
  delivered payload now. On the `transport` cell — the carrier against a raw
  TCP socket on the same path — the first-byte p99 went from 1.15-2.25 ms to
  71-86 µs (p50 56 µs; the raw TCP control's p99 is 21-37 µs). On a lossy path
  (10 ms delay, 1 % loss) a lone lost request is re-sent after about one round
  trip: first-byte p99 42.1-42.4 ms against raw TCP's 246-248 ms, which waits
  its retransmission timeout for the same loss (a fresh TCP connect there reads
  1.05 s).

- **`mhd` data endpoints on IPv6 use the datagram carrier.** The lane socket is
  bound to the peer's address family, so the default carrier establishes on
  `[::1]` instead of falling back to TCP with `EAFNOSUPPORT`; a failed lane's
  socket error now reaches the carrier's fallback line instead of only "the lane
  is gone".

- **`mhd` implements the documented path-MTU behaviour.** Each session reads
  `IP_MTU`/`IPV6_MTU`, shrinks its datagram to fit (shrink-only, rechecked once a
  second, `EMSGSIZE` handled), and sizes stream-frame chunking and pacing by that
  datagram, so a 1 280-byte path no longer fragments.

- **`mhd` recovers its congestion window after a loss** on delivery, RTT and
  loss-share evidence instead of freezing at the first drop: the clean path is
  unchanged, a single loss recovers in bounded round trips, heavy loss stays
  additive, and the window is never cut.

- **The `mhd` recovery evidence reads the path's loss, not the RTO's work.**
  Three faults kept a 1 %-loss path in additive growth: the loss share counted
  timer-declared re-sends (the whole stale flight) as lost and read 20-60 % on
  a 1 %-loss path; the "window is the limit" admission was the last write's
  outcome, cleared by a full write between two refusals; and the no-queue
  evidence used the pacer's posted-rate flood gate, which reads backwards for
  growth (a lane posting faster than the path delivers is window-limited, not
  queueing). The share now comes from the threshold declarations and the
  confirmations, the admission is a refusal count plus the unsent backlog
  judged when the phase is entered, and the no-queue evidence is the RTT alone.

- **A lost `mhd` packet no longer pins the cumulative acknowledgement
  frontier.** A repair re-sends under its record's own packet number, with a
  fresh AEAD salt, so the receiver's frontier walks past the hole and retires
  every record below it whatever stream carried it; a lost finish does the same.
  A re-sent record's acknowledgement is not used as a round-trip sample (Karn's
  rule), so the minimum the window is sized from cannot be dragged to the floor.

- **The `mhd` loss timer fires at the loss deadline it measures, not only at
  the retransmission timeout.** A packet's age bound (9/8 of the round trip, or
  the path's own round trip for a small flight) is what the age rule reads, so
  the timer is armed there; it becomes the exponential retransmission timeout
  only after a firing the peer answered nothing to, and a call that arrives
  before the connection's own deadline — the pump calls the timeout path on
  every millisecond read-poll wake while a stream is open — changes nothing.
  Before, a 200 ms timeout fired once and declared the whole stale window lost
  (13-21k declarations a second on a 1 %-loss lane), and the early calls were
  read as a silent path: the oldest record was probed and re-sent once per
  millisecond.

- **The `mhd` receiver remembers out-of-order numbers as runs.** One lost
  packet makes every later number out of order, and the set that stored them one
  at a time gave up after 256 numbers — after which the two runs an
  acknowledgement carries could only name what was inside that first window.
  Runs keep a whole flight in a few entries, so the runs name arrivals anywhere
  in it and the frontier can cross a reordered hole when it arrives.

- **The `mhd` congestion window follows the delivered bandwidth-delay
  product.** Its ceiling was `WINDOW_FLOOR` per millisecond of round trip —
  2.1 Gbit/s at any round trip — so a clean 20 ms path stopped at a 5 MiB
  window while the kernel carrier on the same path delivered more than three
  times as much. The ceiling is now the larger of that floor and twice the
  delivered bandwidth-delay product, capped at `MAX_CWND`, and the product uses
  the unclamped minimum round trip so a loopback path's window is not sized
  from the timers' one-millisecond floor.

- **A server hot reload that cannot bind keeps the running instance.** The
  replacement's listeners are preflighted before the old instance stops, a
  replacement that fails before its listeners are ready rolls back to the
  previous config, and a rejected reload is logged at `ERROR`.

- **SIGTERM shuts down gracefully like SIGINT**, and the process awaits the
  instance's teardown before exiting 0. In-flight visitor connections are not
  drained: accept loops stop, sessions and listeners close, and active
  connections are cut when the sessions close.

- **A transient server refusal is retried instead of being terminal.** A port
  another service or process holds, the mhd listener racing a previous teardown,
  or a transparent address another claim holds is retried with backoff (1 s
  doubling to 30 s), and refused services are replayed on reconnect and on
  `ServiceDropped`; a policy refusal stays terminal and reports once at `ERROR`.

- **A reconnect leaves no old tunnel pools alive.** Pools are shut down when the
  connection ends, persistent data channels release the pool after opening their
  stream, and a closed pool is hidden from `live_pools` and `/status`, so old
  pools cannot keep repairing with a stale session nonce or double-count tunnels
  and streams.

- **`--check` and `--show-config` apply the runtime's mode selection and address
  parsing.** A mode flag whose block is absent, a listener or dial address
  without a usable `host:port`, a status bind address with an empty port, and two
  enabled services claiming the same public endpoint on one server are refused
  instead of passing the check and failing at startup or first registration.

- **L3 diagnostics report the real prerequisite.** A missing `CAP_NET_ADMIN` on
  the daemon-created TUN path reports the tun-module/`CAP_NET_ADMIN` hint instead
  of a raw `ioctl(TUNSETIFF): Operation not permitted`; the server warns once when
  a claim has no route into the TUN and the client once when it has no source
  policy rule.

- **A Noise handshake from a client key absent from `[server.clients]` leaves one
  rate-limited server `WARN`** (no key material) instead of only `DEBUG`.

- **Release: `publish-crate` waits for the GitHub Release and GHCR jobs**, so a
  crate cannot publish for a tag whose archives were not validated.

- **`just interop` follows the release's dialect.** The matrix reads the peer's
  release from its `--version` output and maps it to a dialect: a peer that
  shares this build's dialect must forward in both directions, and one from
  another dialect must be refused in both. v1.2.0 speaks 6.2, so v1.1.0 (6.1)
  and v1.0.0 (6.0) are both refusal cases now; the forwarding branch stays for
  the next release that shares a dialect. Add a `DIALECTS` row when a release
  changes the wire.

- **Documentation corrections**: the deleted `src/common/forward.rs` is gone from
  the file map, the pairing wait reads two 5-second budgets, `--check <config>`
  examples carry the path, and the auto-detect systemd unit is noted as unable
  to run a combined config.

### Security

- **Unauthenticated ingress is bounded.** The transport selector, Noise handshake
  and protocol hello now run in the connection task under one 5 s deadline
  measured from accept, with at most 256 handshakes pending across the TCP
  listeners and 64 per peer IP; excess connections are closed at accept. A
  stalled peer can no longer block the accept loop or hold a task and socket past
  the deadline. (Upstream rathole #508, #324.)

- **A status token must be at least 8 characters and contain no whitespace**, and
  `--check` warns below 32 characters and on a config file readable by group or
  other (it can carry a private key or the token); an empty
  `[server].allow_ports` is warned about too, since it rejects every
  registration. Warnings go to stderr and change neither the exit status nor the
  effective view.

- **TOML parse diagnostics no longer echo secret values.** A malformed line
  reports file, line, column and kind with the value masked, in `--check` and in
  the hot-reload watcher's `ERROR` log alike.

## [1.1.0] - 2026-12-29

### Added

- **`molehill --gen-token`** prints one cryptographically random 256-bit token
  as 64 lowercase hex characters — safe as a status bearer token
  (`[client.status].token` or `[transparent.status].token`). Utility commands
  no longer print the startup banner, so the output is directly usable in a
  command substitution.

- **One profile per server a client dials, and one entry per authorized
  client on the server.** A forwarding client declares named
  `[client.identities.<name>]` (its Noise private keys) and
  `[client.servers.<name>]` (control and data endpoints, identity, pool width
  `tunnels`, reconnect cap, heartbeat timeout, carrier preference and data
  encryption); a service picks its profile with `server = "<name>"`. A server
  authorizes each client as a `[server.clients.<name>]` entry — its Noise
  public key and optional `allow_ports` scope — with no implicit default
  identity. The wire carries one Noise KK handshake and the server tries the
  authorized keys until one authenticates; that match is the whole client
  identity, and it selects the client's port whitelist for the session.
  `molehill --check` now prints the effective mapping while
  `molehill --show-config` shows it with secrets masked.
- **Secrets can be read from files or the environment.** Any token (a status
  bearer token) or private key accepts `env:NAME` or `file:PATH`; the value is
  resolved at load/reload and errors name the key.

- **Per-service and per-server-profile `enabled = false`.** A disabled service
  stays configured without starting. A disabled server profile keeps every
  service on it configured but starts neither them nor the profile's sessions;
  the status API reports those services as `disabled`, and `molehill --check`
  shows the profile's enabled state. Changing only a profile's `enabled`
  switch is applied live through hot reload as those services stop or start;
  every other profile edit still restarts the client instance.

- **Server INFO logs name the authorized client.** A control session and the
  services registered on it log the matched `[server.clients.<name>]` entry as
  `client=<name>`, so a multi-client server can be read without enabling DEBUG.

- **A 1-N operations runbook in the configuration guide** covers one client
  with N servers (with brief N-1 and N-N sections): service replication,
  disabling a profile, key rotation, protocol-upgrade windows, connection sizing,
  validation and observability.

- **The status API is now an ops view:** top-level `schema_version`, binary
  `version`/`commit`, `protocol_version`, `uptime_s`, a live `sessions` list,
  service `profile`/`session`/`data_transport`/`enabled` and rejection
  `error`, plus bounded concurrent session queries and `Cache-Control:
  no-store` / `X-Content-Type-Options: nosniff` headers.

- **`/status` maps profiles and sessions and explains failing sessions.**
  Additive to `schema_version` 1: `profiles[]` lists every configured server
  profile (enabled, identity, endpoints, carrier preference, configured
  `tunnels`, data encryption and the live `session_id`); `sessions[]` names
  the profiles using it and carries `state` (`connecting`/`connected`/
  `backoff`/`failed`), `failures`, `last_error` and `retry_in_ms`; service
  configuration adds `profile_enabled` and `session_id`. A reconnecting
  session now says why it is down even though it cannot answer the snapshot,
  and a disabled profile/service shows which layer switched it off.

### Changed

- **The carrier-move bulk check is event-driven, not polled.** Every forwarded
  connection held a 100 ms timer on the server and another on the client to
  discover whether it had carried four megabytes (client: one megabyte); a
  long-lived or idle connection never reached the threshold and kept both
  timers, and every connection open/close scanned a process-wide list under one
  lock. The byte counter now wakes the carrier policy when the threshold is
  crossed — the same threshold, reached sooner — and the client's running-group
  registry is a map keyed by group id, so connection churn is O(1) rather than
  O(active visitors).

- **A saturated mhd receive loop cooperates with the async runtime.** The
  kernel read loop drained the socket until it was empty without touching
  Tokio's cooperative budget, so one busy dispatcher could hold a worker
  through an arbitrarily long burst and starve timers, control traffic and
  other lanes on a saturated host. It now consumes one budget unit per batch,
  yielding at the runtime's normal fairness interval.

- **The mhd data path carries less per-packet bookkeeping.** Stream readers and
  writers park on lock-free per-stream atomic wakers; a write takes the
  connection lock once for its open/closed check and queue admission; sealed
  frames decrypt into one reusable per-connection plaintext buffer; and the
  in-flight recovery table is a sorted slab with tombstones and a moving head
  instead of a tree node allocated and freed for each sent and acknowledged
  packet. A per-stream end-offset heap makes byte-prefix confirmation local
  rather than a scan of the whole in-flight table. The wire, acknowledgement
  and loss rules are unchanged. 8-round smoke A/B runs in clean `bulk-1` and
  lossy `bulk-n` showed no regression; the readings are recorded in
  `HANDOFF.md`.

- **Dependencies and GitHub Actions refreshed.** `cargo update` moved 27
  packages to the newest stable versions (including tracing 0.1.45,
  tracing-subscriber 0.3.24 and vergen 10.2), a later patch moved tokio to
  1.55.1, and the CI action pins were rechecked against their latest releases.
  The structural pass adds `atomic-waker` 1.1.2, a dependency with no
  transitive crates.

- **The v1.1.0 benchmark sweep is a re-baseline.** The configuration-schema
  revision and the tokenless control plane changed three modules the method
  hash covers — `bench/src/bench/model.py`, `topology.py` and
  `targets/peers/base.py` — so the current engine hash
  (`5a35d5f5cf8605fb`) is a different instrument from the one that produced
  `results-bench-v1.0.0.json`. `benches/records/results-bench-v1.1.0.json` is
  171 measured triples at fingerprint `988260eca3999060`, revision
  `v1.0.0-16-g7bbc4cc`, six arms, one round, 4 h 42 m; `just bench gate`
  passes it without a baseline and it becomes the next one. The control arm,
  `molehill` (both architectures), rathole and nps hold 8 of 8 streams on the
  capacity ramp, frp 4 of 8; half-close delivers 65 536 bytes for the control
  arm, both architectures and rathole, and 0 for frp and nps. On the cells the
  two tags share, `molehill` (L4) reads 12.377 Gbit/s at `clean` against
  12.645 and 2.297 ms p99 against 1.934; the method fingerprint differs, so
  the gate refuses the two records as a baseline pair
  ([Benchmarks](docs/benchmarks.md#where-the-product-stands-against-the-peers-2026-12-29-this-model)).

### Removed

- **The v1.0 configuration schema is gone.** Every config now requires
  `config_version = 2`; a v1.0 file is refused rather than read, and
  `--migrate-config` is removed. The client-wide `[client].default_token`,
  `[client.control]`, `[client.data]` and `[client.noise]`, the server's
  `[server].default_token` and `[server.noise].public_key`, the
  `public_bind_addr` alias and the per-service `remote_addr`, `token`,
  `retry_backoff_max` and `noise` overrides are all gone — a client declares
  `[client.identities.<name>]` and `[client.servers.<name>]`, each service
  names its profile with `server = "<name>"`, and a server requires
  `[server.clients.<name>]` entries. The `[transparent]` block keeps its L3
  model and needs `config_version = 2`; its control token is removed below.
  Rewrite v1.0 configs: see "Migrating from v1.0 to v1.1" in
  `docs/configuration.md`.

- **The control-plane shared token is gone, and the wire dialect is 6.1.**
  The Noise static key pair is the entire client identity: a server
  authorizes a `[server.clients.<name>]` public key and a port scope, and
  nothing else. Removed fields: `[client.servers.<name>].token`,
  `[server.clients.<name>].token`, `[server.clients.<name>].previous_token`,
  `[transparent].default_token` and `[transparent.claims.<name>].token`; a
  config that still writes one is refused as an unknown field. The control
  handshake has no `Auth` message, `Ack::AuthFailed` is removed, and a service
  registration no longer carries an `auth` digest — the handshake's matched
  Noise key authorizes the session and every service registered on it. The
  session nonce still authenticates every data channel. Because the wire
  changed, the dialect is **6.1**: a v6.0 peer (including v1.0.0) is refused
  on the connection it happens on, in either direction, so both ends upgrade
  together. The only tokens left are status API bearer tokens
  (`[client.status].token` / `[transparent.status].token`), and
  `--gen-token` still makes one.

### Fixed

- **A transparent claim's `remote_addr` routes its data plane too.** The
  schema-2 lowering gave every claim the client-wide `[transparent.data]`
  default (or control endpoint) as its data address, so a claim that named
  another server for its control channel still opened its lanes to the first
  server. A claim's `remote_addr` now overrides both its control and data
  endpoints, with `[transparent.data].default_addr` applying to claims that do
  not name one.

- **`carrier = "tcp"` holds the whole pool to TCP.** The class policy that
  rebalances a mixed session's carrier mix ran even on a profile pinned to
  TCP, so it could ask for datagram spares and dial mhd despite the profile's
  preference. A TCP-pinned endpoint now stands the class policy down, and a
  carrier move to mhd is refused for it; `MOLEHILL_DATA_CARRIER` still wins as
  the process-wide measurement override.

- **A server profile's `carrier` preference reaches its registration.** The
  carrier declared in a service registration came from the build default, not
  the profile: a profile with `carrier = "tcp"` could still make its server open
  the mhd listener, and the profile's choice was invisible there. The
  advertised carrier now follows the profile (a forced `MOLEHILL_DATA_CARRIER`
  still wins), so primary and secondary profiles select their carriers
  independently.

- **A profile's `data_enable` is honoured when profiles share a control
  session.** A tunnel pool's encryption is fixed when it is built, while
  `data_enable` belongs to a profile; the pool was keyed only by the session's
  data endpoint, so whichever service established it first decided the
  transport of every service on that session — a plain profile that started
  first could send a Noise-requested profile's data channels in the clear.
  Pools are now keyed by the data endpoint **and** the data transport
  (`session:<endpoint>:<noise|plain>`), so each transport gets its own pool in
  either service name order, and the status report tracks every pool key of a
  session.

- **The status answer no longer loses a pool under load or waits forever for
  a slow session.** Pool snapshots now wait for the pool lock instead of
  omitting the pool when the lock is momentarily busy; every session is asked
  concurrently under one shared 100 ms budget; and the answer remains complete
  with the TCP carrier, where the mhd-only counters are explicitly `null`.

## [1.0.0] - 2026-12-14

### Added

- **A live visitor connection moves to the other carrier at a drain point**, and it
  does so **by default** — `MOLEHILL_STREAM_MIGRATION=0` on both ends is the switch.
  The striped scenario asserts that a move really happens during its eight-megabyte
  transfer, so the drain, the re-pair and the byte-for-byte check are covered
  together. The carrier a stream opens on used to be final: the class policy
  places *new* streams, and a visitor's streams are opened in its first second,
  before any evidence exists. A connection that has proved itself bulk is now
  stopped at a frame boundary, drained exactly, and paired again on channels of
  the other carrier — the same visitor socket, the same backend connection, no
  byte replayed. Only connections that have carried four megabytes for a full
  second are offered a move, so a short transfer never pays its drain.
  Re-measured with the move on by default against the same build with the kill
  switch set, in one run, with the run's own A/A twin: clean **8.470 →
  12.210 Gbit/s** and **0.885 → 0.535 s/Gbit** (the twin 12.077 / 0.541),
  `loss1@tunnel` **0.724 → 2.001 Gbit/s** (the twin 1.870), and the capacity
  ramp unchanged at **8 of 8** with the SLO intact at all eight levels. Every
  row is a median over the measured rounds; `just bench report` on the record
  prints the same readings. Against
  the same build with the carrier **pinned** to the kernel rather than moved,
  the clean cell reads 14.167 Gbit/s at p99 2.32 ms where the default reads
  12.197 at 1.59 — the pin buys throughput and pays the tail, which is the
  trade this feature exists to avoid making.
  The caveats are on the benchmarks page and in `HANDOFF.md`, and one of them is
  a limit of the mechanism rather than of the measurement: **a move needs the
  connection to have carried four megabytes**, so on a path that carries a
  thousandth of that in a stage (`loss5@tunnel`) no move fires at all — that cell
  is bimodal for the default and this feature does not change it. The move also
  does not win when the loss is on the **visitor** side, which is the case the
  kill switch is for.
- The pool leaves a carrier whose tunnels keep dying under traffic. Two tunnels
  lost while carrying traffic inside 30 s — or three inside two minutes, which
  is the same verdict for a path that degrades at one tunnel every forty
  seconds instead of collapsing — move the endpoint's carrier decision to TCP, so the next repair dials the other carrier instead of re-dialing one
  that is killing its own tunnels — no probe and no handover, because the
  tunnels it convicts are already gone. It is on by default and
  `MOLEHILL_TUNNEL_DEATH_RULE=0` turns it off. On the product's four-tunnel pool
  under a policer light enough to leave the tunnels alive (`chatty-shaped`,
  1 428 packets/s at 215 connections/s) it carried 215.00 and 214.98
  connections/s — the load generator's ceiling, 0.02 apart — against 163.65 and
  187.67 with it off. Measured on a two-tunnel pool
  under the chatty workload's policer: 199.9 connections/s in the policed stage
  with the rule against 138.7-157.8 without, 1-2 tunnels lost against 7-10, and
  12 mhd handshakes spent re-dialing a dying carrier in the runs without it. It
  never fires on a lossy path, where mhd is the carrier to keep.

- A forwarding group that lived for a minute and then ended says so at `INFO`.
  Which side ends a long-lived visitor's connection is otherwise invisible: a release
  run's records show the probe reporting `control socket has closed` with nothing on
  the tool's side, and one run cut a 150-second transfer thirty seconds short without a
  single line to say who did it. The line fires only for a group past a minute, so a
  healthy run's thousands of short visitors stay silent.

- A visitor that waited for its data channels says so at `INFO`. The line exists
  and fires past five milliseconds, but it was `DEBUG`: a release run keeps the
  default filter, so the one measurement that explains an SLO failure on a clean stage
  was absent from the record that reports the failure. It is `INFO` now, matching the
  server's own slow-open line, and it costs nothing on a healthy path — a healthy
  pairing waits about 2.6 ms, so the line never fires.

- A `half-close` cell checks whether a half-closed visitor still gets its
  answer. It sends a request, shuts its own send direction
  and still expects the rest of the response — the shape a
  `curl --data-binary @-` pipeline, a shell heredoc into a service, or any client
  that cannot know how much it is owed produces — so a tool that forwards the
  half-close as a close returns a truncated response with no error anywhere. The
  metric is the bytes that still arrive after the half-close; the backend owes
  them only *after* it has seen the visitor's end (a four-byte self-identification
  keeps every other scenario's echo path untouched), and the tool-free control
  arm states that the cell can read all of them. In its first runs it separates
  the field at once: two of the three reference tools returned zero bytes on
  every attempt while this repository's carrier, one peer and the control arm
  returned the whole tail. The `sweep` profile carries it now — it is a
  categorical cell, so one round decides it — and `just bench plot` draws it
  beside any other single cell the run carried, one axes per cell and its own
  scale, with a zero bar kept as the reading it is rather than drawn as an
  absence. The rate cells (`bulk-1`, `rr-16`) are a new `compare` profile
  instead, with three rounds and an A/A twin: a single round cannot order arms
  that a twin of one arm differs from by 1.5 %.

- A `stall` cell was built, measured twice, and removed. It held eight
  visitors that never read (4 KiB receive buffers, 48 MiB each offered) and timed
  a ninth — the operator's question "does one broken visitor cost the next one".
  On a clean path the ninth was served in 0.66–1.28 ms against the control
  arm's 0.85, and on a 1 %-loss path every arm read that path's own round trip
  (40.90–41.51 ms against 40.92). A cell whose readings *are* the control
  arm's number cannot order anything, so it is not a published metric. The
  finding — no tool in this set serialises a service's visitors — and the reason
  are in [Benchmarks](docs/benchmarks.md#what-the-model-cannot-answer).

- A staged run can start a named subset of its probe series
  (`just bench run --series interactive`). The three series are three separate
  measurements of one network — the staged `rtt_p99_ms` comes from the
  interactive one, `churn_per_s` from the churn one, and the datagram probe's two
  from its own — so running one at a time is how a diagnostic asks whether a
  second probe on the same host moves the first one's tail. The probe set travels
  in the run's fingerprint, and a subset is never a release configuration: a run
  without the interactive series has no staged `rtt_p99_ms`, and the gate refuses
  a clean stage it cannot judge.
- A staged cell carries the churn series' own shape — `churn_setup`,
  `churn_connect`, `churn_echo` and `churn_errors` — as evidence rather than as a
  metric, so a reader can see whether the arrival rate came with a tail. And a
  metric whose series could not answer is now absent *with its reason*: never
  started, started and produced no sample, or every attempt failed. An absent
  number with no explanation could mean a dead probe, a lost route or an analysis
  bug.
- A scenario asks whether a carrier decision reaches the streams that open
  after it. `two-wave` runs a warm stream, waits out a settle, then measures a
  fresh wave in the same session. The warm wave is what lets the pool read the
  service's class and converge, so the measured wave is the policy's first
  chance to place a stream where it belongs. A policy that never converges
  shows two equal waves, which nothing else in the model can tell apart from a
  pool that was never given the chance — so the scenario headlines throughput
  and keeps both waves as separate cells.

- A data channel opens in one round trip instead of two. The Noise handshake
  carries one payload each way now, so a stream whose lane the server already
  knows sends its tunnel hello *inside* the handshake's opening message and reads
  the acknowledgement *out of the reply*: the old shape needed a second flight
  after the handshake, and every visitor paid it. A lane's first stream still
  takes two flights, because the server has to reserve the lane's slot before it
  can answer; the two shapes are told apart by whether the opening carried a
  payload, so neither end has to agree in advance and a disagreement falls back
  instead of deadlocking. Measured on the `churn-16` cell: the open's p50 falls
  from 3 313 µs to 927 µs and 494 of the first 500 opens land under 1.5 ms
  where the previous shape managed 87. Measured against the previous build over
  six interleaved rounds, the tunnel carries 15.09 % fewer bytes per visitor
  byte — the one figure whose interval is tight enough to state, because the
  mechanism is literally fewer bytes: the hello and its acknowledgement now ride
  the handshake's own two messages instead of two records of their own. The
  cell's median round trip falls 23.6 % and its arrival rate rises 16.7 % in the
  same run, but both stay fragile at that sample count. A deployment whose
  arrivals are mostly serial sees the flight; one that is already saturated sees
  the queue.

- `MOLEHILL_MHD_STATS=1` reports the carrier's own cost. One line per second
  per process carrying the cumulative counters and phase timings: runs,
  datagrams and payload bytes in each direction, and the microseconds spent
  filling a run, posting it to the socket, and — sampled one datagram in sixteen
  — receiving, decoding, acknowledging and copying one. The switch was
  documented for the engine this release replaces; it now describes what the new
  one measures. Off by default, so a healthy run never reads the clock for it.
- A flow that stalls can be followed from the visitor to its lane. At
  `DEBUG` the transparent path logs one line per newly placed flow: the
  claim, the member slot it was routed to, the flow identity both ends compute
  for it, and its five-tuple. One line per flow, not per packet, so a busy log
  gains a line when a connection arrives and nothing afterwards. The L3
  acceptance probe prints each connection's own address beside its flow number,
  which is what joins the two ends of that trace.
- A stalled carrier says which side is behind. The `mhd stalled` line carries
  the receive backlog beside the two ages it already reported: how many streams
  hold bytes nobody has read, which stream holds the most of them, and how much
  in total. A connection blocked on the peer's credit and a connection whose own
  reader owes the peer a megabyte both used to look like silence — the first
  waits, the second does not — and the line now fires on either, at most once a
  second.
- `just bench phases` and `just bench observe` provide the two instruments used
  to measure the carrier's cost. `phases` reads the cumulative logs
  `MOLEHILL_MHD_STATS=1` writes and prints seconds per carried Gbit and
  nanoseconds per event for every phase the engine times, with each sampled
  phase scaled back to the round's real event count; `observe` samples a process
  set's resident set, descriptors and threads over time and prints peak, mean and
  last, so a plateau and a leak can be told apart. Both are contributor tools
  outside the check chain; the model still owns every claim.
- `just primitives` prices the data path's building blocks. One table, in
  the shapes the carrier uses them: a 1400-byte copy hot and through a 64 MiB
  ring, the allocation shapes a receive piece can take, `Bytes` clone, slice and
  split, and the record layer's AEAD through `ring` — the implementation `snow`
  uses, which is the one the profile shows. It asserts nothing; it answers "is
  this copy worth removing" with a number from this host.
- A fresh connection's arrival is now the number the model headlines. The
  `churn-16` cell opens a new connection per request and reported its *rate*,
  while the round trip of the first request on each connection — where a visitor
  actually waits for a channel — sat in a column nobody read. The headline is
  `rtt_p99_ms`, and `setup_p50_ms` keeps its number with a corrected definition:
  it times the visitor-to-server handshake, and the server accepts before it
  pairs, so it cannot see the tunnel. The in-process counterpart is one line at
  `MOLEHILL_MHD_STATS=1`: a visitor whose first byte took longer than 100 ms
  reports the two waits behind it — accept to channel pairing, and pairing to
  the first byte.
- `MOLEHILL_MHD_STATS=1` reads a visitor's arrival as a distribution, not as a
  threshold. Every ten seconds each forwarding service prints p50, p99 and max
  of both halves of an arrival — accept to channel pairing, and pairing to the
  first byte — so a window of thousands of connections can be read without a log
  line per connection. The same switch lowers the mhd slow-opening bar from
  100 ms to 5 ms and prints that line at `info`: an opening is the arrival path's
  whole cost, and a measured pairing p99 of fourteen milliseconds is invisible to
  a hundred-millisecond threshold.

### Changed

- **The published benchmark record is re-measured on this line and becomes
  the next baseline.** The bench model changed during the 1.0.0 line, so the
  record the previous line published is not comparable with this build by
  construction and the gate runs without a baseline: coverage, the endpoint
  invariant, the clean-stage SLO, the wedge and drift axes and the capacity ramp
  still judge the run, and only the regression half has nothing to compare
  against. `benches/records/results-bench-v1.0.0.json` is 172 measured triples at
  fingerprint `9e0c642f6b29cf1e`, six arms, one round: `molehill` and `l3` carried
  every declared cell, and the two peer cells that carried nothing (nps at
  `loss5@tunnel` and `rate100_shallow@tunnel`) are recorded with the
  instrument's reason. Against `v0.11.2`, whose sweep used the previous model on
  a shorter schedule, the cells both runs share read 12.645 Gbit/s at `clean`
  against 8.641 and 1.934 ms p99 against 30.797
  ([Benchmarks](docs/benchmarks.md#where-the-product-stands-against-the-peers-2026-12-29-this-model)).

- The bench's gate refuses a record there is nothing to judge. A file that names
  another model or schema, records an error, was cut short, holds no samples, or
  declares a profile whose arms it did not measure used to print `gate: PASS`
  with every counter at zero — an empty file did, and so did a 0.10.0 soak
  record. The endpoint invariant and the clean-stage SLO now fail when their own
  input is absent instead of reporting a checked zero, and the `half-close` cell
  is judged: a product arm that delivers fewer bytes than a half-closed visitor
  is owed fails the gate, where an arm reporting 0 passed
  ([Benchmarks](docs/benchmarks.md#the-gate)).

- Two metrics report what they measured. `udp_gap_p99_ms` took its gaps from the
  probe's loss markers as well as from its replies, and a marker is written
  *after* the five-second attempt timeout — one lost datagram on a `loss5`
  stage wrote a ~5000 ms "arrival gap". `churn_per_s` counted connections that
  never established: a setup attempt that timed out was recorded as one that
  succeeded, which raised the rate on exactly the stages whose connections were
  failing. Both now match their declared definitions, so a run measured before
  this change is not comparable with one measured after it.

- A capacity ramp that stopped on the instrument publishes no capacity figure at
  all. A level that died to a sink that never started was recorded as "the tool
  sustained N-1 streams", which the analysis reads as a capacity regression.

- The bench harness cannot lose an arm or a results file to its own diagnostics.
  A daemon that dies mid-stage reports an absent CPU time instead of a negative
  one (and a negative cost per carried gigabit); the post-arm host capture and
  topology rebuild are guarded, and the final arm's pointless rebuild is
  skipped; a start that raises can no longer leave its daemons and the pressure
  sampler running; `SIGTERM` unwinds like Ctrl-C instead of killing the process
  with its namespaces in place; teardown deletes the namespaces whatever the MTU
  restore did; a preflight refusal prints the message it was written to print;
  an unwritable `--out` is refused in the first second rather than after the
  first arm; and a missing reference-tool binary is a first-second refusal
  naming `just bench peers fetch`, not a `FileNotFoundError` two hours into a
  sweep.

- The bench retries an `iperf3` sample that failed in **setup** — under two
  seconds, with "unable to receive control message", "control socket" or
  "connection refused" in its reason — once, and records that it did. A sample
  that dies that early measured nothing: it met the previous sample's sink on its
  way out, which is the instrument's race rather than the arm's behaviour, and
  `AGENTS.md` §10's rule ("restart the external tool after a failed sample") is
  exactly this case.

- The bench records which carrier carried each cell. A staged or capacity
  cell's evidence now carries `carrier`: the endpoint's carrier at both edges
  of its window, the L4 pool's size per carrier, and the fallback, switch,
  reachability and rebuild events the client logged inside it, read from the
  daemons' logs. `meta.molehill_switches` records every `MOLEHILL_*` variable
  a run carried — it listed nine by name and omitted
  `MOLEHILL_TUNNEL_CARRIER_RULE`, which is the switch that arms the pool's
  carrier rule. `just bench gate` gained the bulk-spine check: a stage that
  declared bulk streams and carries no throughput sample fails for a subject
  or control arm and is reported as a finding for a peer. The v1.0.0 release
  record fails it on two `l3` cells (`loss5@tunnel`, `udp_throttled@tunnel`),
  whose bulk never started.

- `[client.control].default_remote_addr` is `[client.control].default_addr` and
  `[client.data].default_data_addr` is `[client.data].default_addr`: each key
  lost the word that repeated its table. The old names are refused with the
  replacement named; nothing else about them moved, and a per-service
  `remote_addr` or `remote_bind_addr` is unchanged. A `[transparent]` block
  takes the same two names under its own tables.

- **A configuration that cannot serve is refused when it loads.** A
  forwarding service's `local_addr` must be `host:port` with a usable port:
  a missing, non-numeric or zero port used to load, register and fail at the
  first visitor, and is now refused with the service named. On Linux a
  transparent `tun` name must be one the kernel can carry (1-15 bytes, no
  NUL), refused with the key named instead of at the first packet as a
  missing interface. Nothing that could serve before is refused now.

- The benchmark record is a re-baseline. The gate no longer treats every
  silence the same way: one inside a stage — the tool failing on a path it was
  measured on — fails the run, and one between two stages, where the harness is
  changing the path and waiting for the leg to go quiet, is reported with its
  length and does not. That is a change to the method (`bench/src/bench`), so the
  next record is not comparable with the previous tag's by construction: it is
  gated without a baseline and becomes the baseline the release after this
  one is measured against.

- The release record is the 2026-12-03 sweep, and the gate passes on it without
  a baseline: 173 arm/scenario/cell triples, the staged schedule and the load ramp
  for all six arms. `control`, `molehill`, `l3`, rathole and nps sustain 8 of 8
  streams; frp sustains 6. `benches/records/results-bench-v1.0.0.json` and the chart
  set in `assets/` are that run; the published tables in `README.md` and
  `docs/benchmarks.md` are generated from it.

- The logo is a new mark: the mole in its burrow, with the tunnel's two ends on
  either side of the ring (`assets/molehill.svg`). It is drawn for a light and a
  dark page, and follows the reader's colour scheme.

- The bench is the product's only feedback channel. A release record may claim a
  per-cell fact — the SLO held, a wedge or none,
  the capacity ramp, a categorical cell, which side of a declared threshold a
  reading falls on — and it may not claim that one arm is faster than
  another: one round carries no noise estimate of its own, and a twin of the same
  arm has been measured 1.5 % away from itself on a bulk cell. A difference claim
  belongs to `compare` (three rounds, a warm-up and an A/A twin, ~400 s), and the
  release record is the coverage and stability artifact. Both rules, the trust
  checklist behind them and the revision rule are
  [Benchmarks, "The standard"](docs/benchmarks.md#the-standard-what-this-bench-is-for-and-what-it-may-claim).
- The release schedule covers the deployment classes on the leg where each one
  actually happens. Eighteen stages: ten on the visitor's connection (a
  healthy path bracketing the walk, distance, light loss and the same loss with a
  queue that does not tail-drop, heavy loss, a 20 and a 100 Mbit uplink, the same
  100 Mbit with an 11 ms queue, a mobile path losing and rate-capped at once, and
  jitter) and seven on the tunnel's — the hop the tool owns and the only place
  a carrier's own transport can be measured (distance, light and heavy loss,
  bufferbloat, a 1 280-byte MTU, UDP policed, UDP refused). Two of the visitor
  rows are pairs that vary one parameter (a queue depth at one loss rate, then
  at one rate) and four conditions are walked on both legs, which is the
  controlled comparison the page now states: a reading from one leg is never
  compared with a reading from the other. The schedule is one release run of about
  five hours for six arms; `just bench gate` refuses a record missing a declared
  cell so coverage cannot shrink silently. Measured before it was written down: a
  1 280-byte MTU on the *visitor* leg moved no arm's reading (control 41.39, rathole
  8.96, molehill 3.82 Gbit/s against the clean cell's 40.45 / 9.83 / 4.00), and 1 %
  loss with a 100 Mbit cap put every arm on the shaper's own number — the class
  belongs on the leg that owns it or it measures the harness.

- A session that carries only bulk services moves its pool to the kernel
  carrier. The pool has read each service's class and used it to place
  *streams*; the tunnels themselves stayed on whatever carrier the endpoint
  preferred, so a client whose services are all bulk — a backup host, a mirror —
  kept every tunnel on the datagram carrier and its bulk traffic with it, at the
  gap the [benchmarks page](docs/benchmarks.md) records between the two carriers
  on a clean path. The pool now moves: the spare dial goes out on the kernel
  carrier and the over-represented carrier's idle tunnels are given back one per
  tick, so nothing carrying traffic is ever removed and a stream always finishes
  on the tunnel it started on. One datagram tunnel stays warm, because the class
  is a measurement that a later service can revise, and a flow that turns out
  conversational should land on a lane rather than pay a cold grow. A forced
  carrier (`MOLEHILL_DATA_CARRIER`) now stands the whole mix policy down, not only
  this half of it: before, a run pinned to `mhd` still grew kernel-carrier spares
  as soon as a second service's class appeared, so a pinned arm did not measure
  the carrier it named.
- Records are sealed with AES-256-GCM, keyed from the Noise handshake. The KK
  handshake is unchanged — it is what authenticates both ends and where the
  session's secrets come from — but the cipher that runs on every record is now
  `ring`'s AES-256-GCM, under keys derived through HKDF from the handshake's
  split and transcript (the transcript as salt, the direction's half as input
  key material), instead of the pattern's ChaCha20-Poly1305. One AEAD was a third
  of the data path's cycles — 17.4 % opening and 15.4 % sealing, sampled on a
  release build carrying bulk — and at record size it costs 0.371 ns per
  byte against ChaCha20-Poly1305's 0.526 (`just primitives` prices both). On
  the bench model's eight-stream bulk cell a run that the tool, not the visitor,
  filled carried 15.36 against 12.78 Gbit/s and spent 12.7 % less CPU per
  Gbit; a host phase where the visitor only offers 9.8 Gbit/s measures no
  difference on that cell, which is all such a cell can say. The mixed cell's
  interactive tail is unchanged: p99 4.07 ms against 4.96, inside that run's own
  scatter, p50 identical. The record's two-byte length header is now
  authenticated as associated data, which the handshake's own transport mode
  never did. This is a wire change: both ends upgrade together (dialect 6.0).
- The pool decides a carrier per service, from what that service carried.
  Which carrier suits a service is a property of the *workload* as much as of the
  path — measured on the leg the carrier crosses, a conversational flow's
  interactive tail is 11× tighter on the datagram carrier at 1 % loss while a bulk
  flow carries 2.8× more on the kernel one — and one deployment carries both. The
  pool reads each service's class from what its channels moved (a megabyte crossed,
  or a channel that ended under 64 KiB), sends a bulk service's new streams to
  the kernel carrier and a conversational service's to a tunnel no bulk stream
  occupies, and needs no configuration key to do it. A service nobody has watched
  stays where the pool already rides, a stream that is already running is never
  moved, and the preference always falls through to the least-loaded tunnel, so a
  wrong guess costs throughput and never a visitor.
- A sealed `mhd` channel on an established lane no longer waits for an opening
  acknowledgement. The plain path dropped that wait when stream registration was
  introduced; the sealed path kept it, so every new channel paid one round trip
  before it could carry a byte, and every visitor's channel setup paid it on a
  high-latency path. `DERIVED_REGISTERED_SELECTOR` (`0x04`) carries the same claim
  the plain selector makes — sealed, and the lane is already registered, so no
  answer is owed. Measured with 100 ms each way: a visitor's channel setup falls
  from 400 ms to 200 ms (the rest is the channel's own arrival), a channel open
  from p50 200 213 µs to 24 µs, and the mixed cell's interactive latency from
  p50 601 ms / p99 up to 4 179 ms to p50 401 ms / p99 401 ms — the same number
  the control arm with no tool in the path reports. A claim the server cannot honour
  refuses that one stream, as the plain selector's already does.
- A busy lane keeps credit back for a small stream's request. The opening
  reserve was keyed on the bytes a stream has ever written, so a chat stream that
  had carried megabytes over its life looked like bulk to it: when one bulk stream
  with a blocked reader held the connection's credit, the next request had nowhere
  to go. Measured on a 20 Mbit/s path under four bulk streams, a long-lived
  interactive stream stopped for 105 seconds; with `SMALL_STREAM_RESERVE`
  keeping eight payloads for any stream whose unacknowledged flight is small, every
  measured round carried interactive traffic through the same step. The reserve is
  taken inside the peer's credit, so no frame overruns the advertised window.
- A packet whose stream is small is re-sent on the path's own round trip. The
  retransmission timer's small-flight rule tested the *lane's* packet count, and a
  lane carrying bulk always has a wide flight, so the interactive packet inside it
  climbed the whole timeout ladder: on the same 20 Mbit/s step the p99 was
  2 391–4 946 ms; judged on the path's round trip with no backoff it reads
  215–1 605 ms in the rounds that measured, against the control arm's 502.
- An `mhd` stream no longer pays a Noise handshake of its own. A lane's first
  stream runs the KK handshake and its secret becomes the lane root; every later
  stream on that lane seals with a key derived from `(root, direction, stream id)`.
  The handshake phase of a channel open falls from 1 221 µs to 11 µs, a channel
  open under a bulk transfer from p50 1 414 µs / p99 41 ms to 211 µs / 9 ms, and
  the mixed clean cell's interactive p99 from 29–48 ms to 7.4–8.7 ms — for 13 %
  of the clean-path throughput. Forward secrecy on this carrier is now per lane
  rather than per stream; `MOLEHILL_MHD_SEAL=0` turns the path off for one process.
- The carrier's AEAD is AES-256-GCM through `ring`, at 671 ns for a
  1 400-byte packet against 2 805 ns for the ChaCha20-Poly1305 it replaces. On a
  clean path, `bulk-n` reads 85 % of its unsealed throughput instead of 54 %.
- The carrier comparison states its leg. The mhd-versus-TCP tables in
  `docs/benchmarks.md` and its Chinese mirror now say that every row but `clean`
  was measured with the condition on the *visitor* leg, so those rows price a
  visitor-side impairment rather than a carrier on an impaired path, and the
  lossy-path advantage claim is gone: the two carriers had never been compared on
  the leg they share, and the first such run (5 % loss, 100 ms, `bulk-1`) has the
  TCP carrier 1.6× ahead on throughput with mhd's interactive tail 20–30 % tighter.
  `docs/configuration.md` says the same in one row.

- The benchmark can measure the carrier directly. A new
  `transport` scenario runs the protocol harness twice per arm — a raw TCP socket
  on the control arm against an mhd stream on a tool arm — with the listener in
  the server namespace and the dialer in the visitor's, so the traffic crosses the
  shaped path rather than loopback. Four declared metrics come out of it: open,
  first byte, the wait after the first byte, and the harness's own error rate. The
  numbers they produce are the carrier's alone: an mhd stream opens in 3 µs
  against a TCP connect's 48, and a round trip costs 2.5× the bare socket's.

- A lossy path costs mhd most of its bulk throughput, and that is an open defect
  rather than a documented trade-off. On the leg the carrier crosses, a 5 %-loss
  100 ms path carries 0.11 Gbit/s against the clean cell's 3.71, and a 1 %-loss
  20 ms path carries 0.74 against the other carrier's 2.10. The cause is
  measured: the window's growth phase ends at the connection's first loss and never
  resumes, so on that 1 %-loss cell it sits at 1.1 MB against its own 5 MiB
  ceiling, refusing 1 900 writes a second with 3.4 MB queued behind it. Eight
  mechanisms have failed to move it, and the eighth — ending the growth phase only
  when the loss came with a standing queue — bought 66 % on the 5 %-loss cell and
  cost 16 % interactive failures on a rotating path, so it was reverted.
  [Internals](docs/internals.md#multiplexing) states the
  defect and what it means: nothing above the window decides a rate, so the window's
  growth rule is the whole send-rate policy.
- This is a re-baseline release for the benchmark. The engine changed —
  `bench/src/bench/model.py` gained the `l4-plain` arm and `Arm.noise_data`, so
  runs can measure the plain data plane, and the registry gained
  `mhd_lane_dup_pct`, the busiest carrier lane's share of the bytes it re-sent.
  A published record gathered by a different engine is not a comparable
  baseline, so `just bench gate` runs without `--baseline` and the record
  this release produces becomes the next baseline; the release notes say that
  rather than implying a comparison the fingerprints would refuse. See
  [docs/release.md](docs/release.md) and, for what the new metric means and when
  it is absent, [Benchmarks](docs/benchmarks.md).

- Each carrier now has a stated path condition, measured on the leg the carrier
  crosses. mhd is the carrier for an impaired path and TCP is the carrier for a
  clean one and for bulk. On an unshaped cell TCP is ahead on every axis (4.80
  against 3.71 Gbit/s, 0.12 against 0.16 ms at p99, and less than half the CPU per
  carried Gbit). On a path that loses packets mhd's interactive tail is 11×
  tighter at 1 % loss and 3.8× at 5 % — one lost segment costs the kernel TCP
  carrier its 200 ms minimum retransmission timeout, while mhd repairs inside the
  next round trip — and it carries less bulk at both loss rates (0.74 against
  2.10 Gbit/s, 0.11 against 0.13). The fallback keeps its meaning: it fires when a
  session cannot be *established*, which is a different question from which carrier
  is faster. The table, its method and its costs are in
  [Benchmarks](docs/benchmarks.md#where-mhd-wins-and-where-it-loses-2026-11-19).

- The congestion window's ceiling follows the path rather than sitting at a flat
  2 MiB. A loopback path's bandwidth-delay product is a small fraction of that, and
  the difference was a standing queue every small request waited behind: the first
  clean stage of the staged sweep reads 12.8–23.8 ms at p99 in the good case, where
  the flat ceiling read 135–291 ms once the bulk spine passed eight gigabits a
  second. A shaped path keeps its old window, because its product really is
  megabytes.
- A stripe group no longer widens, because nothing could use the width it
  grew. A group starts on the one data channel the pairing gave it and used to
  grow one more each time a send direction parked for the dwell and then moved
  again. A group that widens mid-transfer has to move frames between channels,
  which reorders them, so the number the growth produced had one reader — a
  debug line — and no path consumed it. The observation stays: a parked group
  that then moved is still logged with how long it waited. The width is now
  whatever the pairing decided, `MOLEHILL_STRIPE_COUNT` included.

- Two wire frame classes nothing sent are gone. A v5 carrier declared an
  unreliable datagram frame and an unreliable whole-IP-packet frame. No sender in
  this dialect ever produced either — a UDP service and a transparent claim both
  ride reliable streams — so the connection acknowledged them and dropped them.
  The tags are removed rather than carried as dead numbers: the packet kinds are
  now `Ack`, `Stream`, `Credit` and `Reset`, and the decoder refuses anything
  else. Both ends ship together inside this dialect, so no compatibility question
  arises; a peer that sends a retired tag is refused on the packet.

- The carrier's credit window is sixteen megabytes, not thirty-two. The
  window is what a lane's buffers are made of on both ends — the receive blocks
  a stream may hold, and the send buffer's ceiling, which is written in terms of
  it — so the resident cost of a lane scales with this one number. On the
  benchmark's four-lane cell the peak resident set falls from a median of
  370-438 MiB to 254-265 MiB across two interleaved A/Bs, with CPU per
  carried Gbit and throughput inside the run's own scatter, and the gates that
  are not about memory hold (`bulk-n` under one percent loss, 16 of 16 L3
  acceptance checks). The trade is on a long path: a lane stays full while its
  window covers `bandwidth × RTT`, so 16 MiB holds about 650 Mbit/s across
  200 ms where 32 MiB held 1.3 Gbit/s — a deployment that needs that rate on a
  long path raises `[client.data].tunnels`, which costs 0.5-0.8 MiB of resident
  memory per lane per end.
- The receive buffer keeps arrived bytes in pooled blocks, not one growing
  vector per piece. A piece used to be a `Vec` that doubled as data arrived and
  was allocated afresh for every datagram that started one, so a lane's
  footprint was the peak its receive buffer ever reached and the allocator kept
  that heap afterwards. Received bytes now live in 16 KiB blocks taken from a
  per-connection pool and given back the moment the reader passes them: a
  drained lane holds none, and the only slack is the last block of a run.
  Measured on the cost cell as an interleaved A/B against the build before it,
  resident peak 663-694 → 373-436 MiB, with CPU per carried Gbit and
  throughput unmoved and the receiver's copy-in phase 0.023 → 0.0161 s/Gbit.
- The carrier's send buffer is a queue of the writer's records, not one
  growing vector. Acknowledging a prefix used to memmove everything still
  owed down to the front — megabytes per acknowledgement at a 32 MiB window —
  and a chunk is now dropped whole instead. A packet draws its payload from the
  queue across record boundaries, straight into the run the socket is given, so
  the packetisation does not fragment. Measured on the cost cell: the sender's
  acknowledgement phase 0.0401 → 0.0287 s/Gbit, throughput 7.5 → 9.7 Gbit/s,
  CPU per carried Gbit 0.723 → 0.645, resident peak 496 → 628-774 MiB (the cell
  carries 30 % more, so more is in flight).
- BREAKING: `mhd` is now a native multi-stream carrier, and the KCP engine
  it was renamed from is deleted. A lane — one UDP connection of the pool —
  carries its own reliable streams: TCP forwarding, the transparent path and
  UDP services all ride one. Each stream is addressed by a byte offset, so a
  lost datagram costs one stream a round trip and never stalls the connection,
  and the connection acknowledges with a 64-bit bitmap. There is no yamux above
  an `mhd` lane and no KCP segment queue below it; yamux remains the TCP
  carrier's multiplexer. Noise is per stream, so every data channel is still
  encrypted exactly when `data_enable` says so. No configuration key
  changes: the data plane's keys were already carrier-neutral.
- The process sizes its runtime instead of taking one thread per core. A
  molehill process now starts `min(4, available cores)` worker threads, and
  `TOKIO_WORKER_THREADS` overrides it. The data plane is a few tasks that never
  block, so a worker per core spends real CPU looking for work: on the benchmark
  host the same delivered bytes cost about a third more CPU at one thread per
  core than at four, for both carriers. Throughput moves far less than cost, and
  a deployment that serves many concurrent services can raise the count.
- BREAKING: the data-plane carrier is named `mhd`. The carrier is this
  repository's own implementation, so it carries this project's name instead
  of another project's. The rename is end to end: the feature (`kcp` →
  `mhd`), the carrier name the registration puts on the wire (`"kcp"` →
  `"mhd"`), the diagnostic switch (`MOLEHILL_DATA_CARRIER=kcp` → `=mhd`), the
  statistics switch (`MOLEHILL_KCP_STATS` → `MOLEHILL_MHD_STATS`), and the
  status API's per-tunnel counters (`kcp_datagrams_out` / `kcp_retransmits` →
  `mhd_datagrams_out` / `mhd_retransmits`). No configuration key changes:
  the data plane's keys were already carrier-neutral.
- BREAKING: the wire dialect is 6.0. The registration carries the carrier
  name, so renaming the carrier is a wire change, and a wire change is a new
  dialect — and the carrier's own packets changed with the engine. A 5.x peer
  is refused on the connection it happens on, with the version it sent;
  upgrading means upgrading both ends.

### Fixed

- A stream the peer has finished is no longer dropped while its reader is
  still behind. The carrier retired a stream once both `fin`s had crossed and
  this end's bytes were acknowledged, which says nothing about whether the
  reader had taken what arrived: a `fin` leaves only after the bytes before it
  are acknowledged, and an acknowledgement means *arrived*, not *read*. A
  reader behind at that instant — a visitor socket whose write is blocked, on a
  path whose window holds megabytes — had the rest of its stream discarded and
  its next read answered with a clean end. A moved connection could therefore
  lose a window's worth of reply and still report both directions clean: the
  whole-matrix macOS leg read 5 627 904 of 8 388 608 bytes that way, with the
  transfer's own log saying the visitor had written every byte. A stream now
  retires only when its reader has caught up with the peer's `fin`, and the
  reader retires it there, so nothing is left in the stream table waiting for
  an acknowledgement that already happened.

- A lane that dies mid-stream is reported as a cut, not as an end. The
  carrier answered "the peer finished this stream" for *every* stream the
  moment the connection closed, so a reader that was still behind took the
  bytes it had for the whole stream and everything above it saw a clean short
  read — the same failure as the entry above, one layer lower. A stream now
  ends cleanly when its `fin` is here and every byte before it arrived,
  whether or not the connection around it survived; a stream whose lane ended
  with bytes missing or unterminated hands its reader those bytes and then an
  error, which the forwarding layer reports as a broken connection instead of
  forwarding a hole.

- A carrier move whose socket comes back late no longer loses the bytes the
  old backend connection still owed the visitor. The client kept a moved
  connection for five seconds; the server waits for its own receive direction
  to drain before pairing again, and that wait is deliberately unbounded, so a
  slow drain left nothing to continue on: the re-pair dialled a **second**
  backend connection and the reply still queued on the first was dropped
  silently (measured: 3 930 112 of 8 388 608 bytes, one move, the connection
  parked twelve seconds before the lookup). The connection is now kept for a
  minute — the table's bound is its size, not the clock — and a re-pair that
  finds no connection to continue **fails** instead of opening a second one,
  so the failure is a closed visitor rather than a short reply.

- A group that ended while its destination was catching up no longer drops the
  frames its stripe readers had already handed over. The receive direction ended
  on "every reader is gone", but a closed reorder channel still holds its queued
  messages — so a carrier move on a connection whose destination was backed up
  lost the tail of the stream, delivered as a clean end of file rather than an
  error (seen in CI: 65 536 bytes of a 8 MiB transfer, two frames). It now ends
  where it always should have: when the channel is closed **and** drained.

- A carrier move can no longer stall on its own drain. A stopped group hands the
  two halves of its socket back at different times — the source half the moment
  its send direction ends, the destination half only once its receive direction
  has finished writing — because waiting for both at once deadlocks any
  request/response service behind the tunnel: the backend answers only what its
  peer has read, and the half still being held *was* that peer. The re-pair then
  found no continuation, opened a second backend connection, and the visitor's
  transfer ended at a clean EOF part-way through (seen in CI: 3 432 448 of
  8 388 608 bytes, the reply's tail left on the abandoned connection). The
  continuation is now parked as soon as the source half arrives, with the
  destination carried as a promise it still is, and the re-paired group reads
  while the old one finishes.

- The published crate carries the crate and nothing else. `Cargo.toml`'s
  `include` list is root-anchored, so a local `bench/.venv` no longer contributes
  vendored `LICENSE`/`README.md` files to `cargo package` — and `cargo publish`
  no longer refuses a committed tree because of files it was about to ship.

- A carrier move no longer mis-reads a client's consent as a refusal. The move
  asks the client to stop first and waits for that answer before it stops its
  own direction; when the answer and the group's own end arrived together the
  wait could take the second for the first and drop a connection the group had
  already handed back.

- A carrier lane whose **acknowledged byte prefix stops moving** for fifteen
  seconds while it holds bytes is now **ended**, so the pool replaces it instead
  of keeping it. Such a lane is not distinguishable from a working one by
  anything else: it stays in the claim's member set, it accepts writes, and it
  answers keepalives, so the peer counts as alive while the claim delivers
  nothing. Measured on a diagnostic run of the eighteen-stage schedule, one lane
  starved for **67 s** with **14 167 453** retransmissions on one stream and the
  application's last 13 KiB never handed to the wire at all, and nothing replaced
  it (`HANDOFF-archive.md` §4.552). The prefix is what separates a wedged lane from a busy
  one: a lane in a legitimate repair storm moves it, and is never ended. A lane
  blocked on the peer's credit is excluded too — that is the far end's reader,
  and a fresh lane inherits the same one.

- The transparent client's "every lane is fed and silent" verdict now counts the
  frames its lanes **refused**, not only the ones they accepted. A lane's queue
  is a burst buffer that drops what it cannot take, and it is the answer for a
  transfer above the carrier's rate — so the accepted count stops moving exactly
  while the claim is worst, and the verdict could not be reached in the state it
  exists for. The verdict's own log line reports the accepted and refused counts
  apart, because they are the same silence to the peer and different repairs
  here.

- A claim that has just been rebuilt no longer loses its only lane to the
  allocator. A rebuild throws the claim's flow table away, so "no flows,
  therefore a spare lane" describes the rebuild and not the traffic: the pool
  lent that lane to the busiest claim within a second, and the connections that
  arrived in the window had nowhere to be placed — measured as two release-sweep
  stages on the `l3` arm whose `iperf3` could not open a data stream at all
  (`HANDOFF-archive.md` §4.549). The rule is now that a claim rebuilt inside thirty
  seconds is not a donor. The recovery triggers themselves are unchanged: a
  rebuild is what brings a wedged claim back, and with the lane protected it
  costs the claim nothing — measured, a longer trigger only made a 5 %-loss stage
  hang long enough for the harness to kill it.

- A lane whose peer is still acknowledging keeps repairing its lost range. A
  stream's repair was refused after sixty-four of them without the acknowledged
  base moving, which protects against a peer that retired the stream — but a peer
  that keeps acknowledging is waiting for exactly that range, so the refusal was
  a deadlock: the hole never filled, the base never moved, and the budget never
  refreshed. Measured on the bench's `l3-stall` profile: a 130-byte hole parked a
  lane's reader with bytes held, that claim's forwarding stopped for the rest of
  the stage, and the stage carried no bulk — which is what made two of the
  release sweep's eighteen `l3` stages produce no throughput at all. The
  connection now records when an acknowledgement last arrived, and two seconds of
  silence is what the budget needs before it applies.

- A claim is no longer rebuilt for being *unheard from*. The recovery judges
  "every lane is fed and silent" from the peer's reported `offered` counter, and
  that counter reads as a constant zero when the peer has not reported at all —
  so a busy claim on a lossy path satisfied the five-second window and was
  rebuilt, which re-pairs every visitor stream on it. Measured on the bench's
  release sweep: six rebuilds of one transparent claim in thirty minutes on a
  1 %-loss tunnel leg, and two of the `l3` arm's eighteen stages carried no bulk
  as a result. A lane with no report cannot be silent now, the window is 30 s
  (a TCP stream on a lossy path legitimately stands its peer still for seconds,
  and the recovery still fires inside a 120 s stage), and the silence path
  spends the same per-claim cooldown the other stall triggers do. This is one
  of two causes in that cell; the carrier wedge underneath it is open and
  recorded in `HANDOFF-archive.md` §4.548, which is why the release is not tagged.

- A stream whose prologue never arrives can no longer stop a whole tunnel. The
  per-tunnel accept loop read each stream's prologue before the next stream, with
  no bound: any client that opened a stream and wrote nothing held every later
  visitor on that connection. The read is now bounded and a stream that misses
  the budget is dropped.
- A data channel whose claim is withdrawn now falls back to the shared queue
  instead of being read as "stop the pool". The withdrawn-claim path returned
  nothing, the caller read that as the end of the pool, and a visitor that
  should have waited took the service's session down with it.

- A pool that carries both bulk and conversational services now keeps one tunnel
  free of bulk streams. A conversational open already preferred a tunnel no bulk
  stream occupies, but bulk is what takes them all: with every tunnel carrying
  bulk the placement choice was degenerate and an interactive flow queued behind
  a saturated tunnel. A bulk open now leaves the last bulk-free serving tunnel
  alone. Measured on the model's clean cell: the interactive p99 reads 1.72 ms
  against 1.78 ms and the worst sample 2.48 ms against 4.22 ms, with throughput
  level; the capacity ramp still reaches its ceiling (8 of 8) with the SLO intact
  at every level.
- One wedged stream no longer stops a whole lane. The packet picker's new-data
  branch accepted any stream with something outstanding, including one whose
  only outstanding work was a repair it had already been refused as stuck; it
  then produced a zero-byte range, and the refusal aborted the pass for every
  other stream on the connection. Twenty-four bulk streams on a 1 %-loss 20 ms
  path delivered 2.53 MB in ten seconds and then nothing at all; the regression
  test now holds that shape.
- A stream waiting behind a hole is no longer abandoned by its own repair budget.
  `REPAIR_LIMIT` exists for a peer that has *retired* a stream, but a stream whose
  acknowledged frontier is stuck behind a hole is a different case: the peer is
  alive and its reader is parked on exactly that range, and there the budget was a
  deadlock — the repair was refused as stuck, so the hole never filled, so the
  frontier never moved, so the budget never refreshed. Progress anywhere on the
  connection now gives every waiting stream its budget back. On the model's
  1 %-loss tunnel cell, two of four rounds go from a ceiling of 0.09 Gbit/s to
  **1.24-1.33 Gbit/s**; the other two still collapse, so the cell is bimodal and
  the remaining cause is open.
- A quiet stream's arrival frontier is now said again while the lane has nothing
  fresher to report. A report lost to a lossy path was never repeated for a
  stream that then went quiet, so the peer kept counting bytes its own reader had
  already taken against its window — 179 986 bytes still "in flight" after five
  idle seconds on a 1 %-loss path — and once that window filled nothing could be
  sent and no further acknowledgement could be earned. The stream whose bytes
  just arrived still goes first, exactly as before, so a busy lane pays nothing;
  a lane that has gone quiet repeats each waiting frontier once per 200 ms round.
- The pool's carrier rule acts on a losing verdict without probing first. A
  tunnel that stops delivering, or that is both re-sending and delivering less
  than 90 % of what the peer handed it, now moves the endpoint's carrier
  decision — so every later repair dials the other carrier, the fallback's own
  mechanism on measured evidence — and hands the convicted tunnel over. It
  probed first, and the probe's handover could not complete on the path that
  armed it: the drained tunnel died, ordinary repair refilled the pool on the
  losing carrier, and the service did not come back. A probe is also placed
  like any other tunnel now; routing every new stream to it first made the
  comparison a statement about placement on short-lived traffic. The rule stays
  off by default: it has not been measured to improve a cell.

- The server reports an mhd lane's health to the end that dialed it. A client's
  pool judges a tunnel on both ends' ARQ counters and on the bytes the peer
  handed it, and no server ever sent either for an mhd lane: the reporter was
  only ever started for a TCP tunnel, whose handle is `None` because the kernel
  holds its retransmit state. So `handed` read zero on every tunnel, and the
  pool's carrier rule — which suspects a tunnel on the bytes handed to it —
  could not suspect one at all. The report's three counters are deltas since
  the previous report now: the frame's fields are 32 bits wide, and a cumulative
  byte count saturated them within seconds on a busy lane, after which every
  window read zero.

- A carrier fallback and a carrier switch are each reported once at `INFO`,
  whatever the other did first. They shared one notice, so the first switch
  after a fallback — or the first fallback after a switch — was a `DEBUG` line,
  and a release run's `udp_blocked@tunnel` fallback went unrecorded that way.

- A pool's mhd dial tells the endpoint's carrier choice when it *succeeds*, the
  way it already told it when it failed. Only a pool's first establishment
  reported that, so an endpoint that had fallen back stayed on TCP in its state
  and its logs while mhd tunnels carried beside it.

- A transparent client whose default lane budget exceeds 1024 carrier
  connections is refused when the config loads. The ceiling was checked only
  against a written `[transparent.data].tunnels`, so a client with more than
  512 claims silently defaulted to two lanes each; the refusal names the
  default and the budget to write.

- A session's reconnect-backoff cap no longer depends on start order. Services
  started in the order the hash map yielded them, so two services on one
  endpoint with different `retry_backoff_max` values gave the session a
  different cap from one run to the next. They start in name order now, and
  the configuration page says which service decides the cap.

- A service's own `token` authenticates the control session it starts. The
  session's credential was always the client-wide `default_token`, so the
  documented way to reach a server with a token of its own — a service with
  its own `remote_addr` and `token` — was refused at authentication and never
  retried. The credential is part of a session's identity now: two services
  share a session when endpoint, keys and token all match, and a service whose
  token the server does not know is refused on a session of its own.

- Editing a running server's `[server]` block restarts the instance. The
  watcher compared only which blocks a file carried, so a changed
  `default_token`, `allow_ports` or listener address produced no event at all:
  the running server kept the old configuration, nothing was logged, and the
  watcher moved on. A client service edit was never affected.

- The carrier no longer lets a flight outlive its own retransmission timeout.
  This is the defect behind every stalled arrival this release had: a packet could
  sit unacknowledged for longer than `MIN_RTO` — a 16 MiB window on a busy lane
  holds more than a fifth of a second of data — while the timer that should notice
  it was armed from the *newest* packet, so a busy lane pushed it forward with every
  send and an old hole never expired at all. The symptom was one connection in a
  hundred arriving 0.85-4.1 s late, with the carrier's own counters reporting,
  correctly, that it had nothing to do. The write path now stops admitting bytes
  once the oldest packet carrying data has been outstanding for the connection's own
  retransmission timeout, which keeps the flight young enough that a timer firing
  on it means a hole and not a deep queue, and the timer is armed from that packet
  rather than from the newest one. Measured: the capacity cell's worst arrival over
  sixteen level-series falls from 3 000-5 000 ms to at most 166 ms, and the ramp
  climbs to level five where it had not passed level one. The bound is the connection's
  own timeout rather than a constant *because* the obvious constant costs: a flat
  100 ms bounds a 400 ms path to a quarter of its bandwidth, and that was measured
  (`rtt100` fell from 3.40 to 0.85 Gbit/s) before the bound was derived from the RTT.
  With the connection's own timeout, `bulk-n` is unchanged at 11.49 Gbit/s against
  an A/A twin's 11.53 over nine rounds, `bulk-n` through a 400 ms path reads 5.65
  against a twin's 5.29, and `churn-16` (2.49 ms p50, 20.31 p99) and `rr-16` (0.46,
  1.34) are unchanged against their own twins.

- An opening stream is exempt from the flight's age bound. The bound that keeps a
  flight from outliving its retransmission timer had one exception it needed and did
  not have: a new stream's handshake is not part of that flight. Without the exception
  a lane behind on acknowledgements — which is every lane on a lossy path — refused to
  start a stream at all, and the visitor waited for its data channel while the tool sat
  on the handshake. Measured as an interleaved A/B under a 100 ms, 1 % path: p50
  identical at 202.05 against 202.06 ms, and the tail 861.7 ms against 1 426.9, with
  the A/A twin at 861.5 confirming the difference. Throughput unchanged: 1.68 against
  1.71 Gbit/s, twin 1.45.

- A datagram that is not opening a stream no longer creates a connection. The
  listener's rule was "a decodable packet whose id it has never seen starts a
  connection", and the wire format carries no binding before the handshake — so any
  datagram that happened to decode got a `Shared`, a `Conn`, a sender task and a
  congestion window, unauthenticated, bounded only by `MAX_CONNECTIONS`. Measured: 29
  such lanes in one seven-minute run, their ids scattered across the whole `u32` range
  where the client's own minter is sequential. A real client's first datagram is a
  stream at offset zero carrying its selector byte, so a lane is now created only by
  one of those, and the strays are dropped for free.

- A forwarding loop wakes itself when it has nothing to do, and a parked
  reorder buffer now has a deadline. The stripe layer's receive loop wrote only
  when the next sequence number arrived and waited on its channel with no deadline,
  so one frame that never came stopped the destination for as long as the transfer
  lasted. Everything behind it piled into the reorder buffer, the bounded channel to
  the readers filled, the readers stopped draining their carrier streams, and the
  carrier reported — correctly — that it had nothing to do. The loop now wakes every
  40 ms regardless, and a reorder buffer parked behind a missing sequence for two
  seconds fails the group with a named reason instead of hanging it. Measured on the
  capacity cell: three runs in six read p99 7.7, 9.5 and 49.2 ms where none did
  before, and one climbs the capacity ramp to level five — and four runs in six still
  show one multi-second stall, so this is a liveness bound and not the fix. No
  regression on `churn-16`, `rr-16` or `bulk-n` against each run's own A/A twin.

- A stale drop report can no longer replace a freshly rebuilt transparent
  claim. A local rebuild deregisters the old claim, whose transparent task
  then reports `ServiceDropped`; that report can arrive after the replacement
  registration is already active. Re-registering on it replaced the fresh
  handle and left the claim dialling into `early eof` for ever. A service now
  ignores drop reports for two seconds after a rebuild, long enough for the old
  data plane's teardown to arrive.
- A stage boundary no longer makes the tunnel pool swap carriers around an
  interactive pairing. The traffic-class reading can flip twice in fifty
  milliseconds while the harness changes paths; the pool acted on each reading,
  gave an idle mhd tunnel back and immediately dialed its TCP replacement. Two
  interactive connections then timed out inside the next measured stage. After
  the first mix, a changed target must now persist for 500 ms before the pool
  resizes; the first mix still applies immediately.
- A lossy mhd lane no longer floods a drop-tail hop until the control channel
  times out. The congestion window deliberately stays open on loss, but the
  pacer only engaged when RTT inflation revealed a queue; a shaper can drop
  heavily without raising RTT, and the window's rate could override the drain
  gain anyway. The pacer now compares posted bytes with confirmed bytes over the
  same window, engages when posting runs ahead of delivery, and caps a paced
  lane at a fraction of confirmed delivery. The full timeline's heartbeat
  timeout and in-cell wedges are gone, and its gate passes.
- A transparent lane opened immediately after registration finds its queue.
  The server acknowledged a transparent registration before publishing its new
  data-channel handle. A client opens lanes on that acknowledgement, so a lane
  could arrive while the service was still absent from the registry and was
  closed as unknown — the post-block `early eof` storm. A transparent claim has
  no public listener and requests no lane before the acknowledgement, so its
  handle is now published first; the TCP and UDP ordering is unchanged.
- A busy transparent device no longer starves interactive flows. The TUN
  reader drained until `WouldBlock`, with no bound and no yield; under continuous
  bulk it could hold a worker indefinitely. It now returns after 32 frames and
  yields between batches. In the full-duration `l3` sweep the capacity ramp went
  from 6 of 8 to 8 of 8, its gate passes, and `clean#2` reads 2.99 ms.
- A transparent claim keeps its negotiated frame format when its last lane is
  replaced. Losing the last member removed the claim's routing entry, including
  the `Ip`/`Vnet` format its lanes carry. The replacement joined as a live member
  but recreated the entry without that format, so every device frame was dropped
  before the lane lookup: the capacity ramp saw a live lane, zero forwarded
  frames and a rising `no_channel` counter. A joining lane now restores the
  format carried by its start command, and a lane that disagrees with an existing
  claim entry is still refused before it takes a slot.
- A lane no longer hands a narrowing path a backlog it cannot drain. The
  carrier posted its egress as fast as the socket accepted it, and its send
  buffer was bounded in *bytes* — a sixteen-mebibyte credit window, which is four
  milliseconds of a thirty-gigabit path and one and a quarter seconds of a
  hundred-megabit one. A path that narrowed under a bulk stream therefore left
  tens of seconds of queued data in the lane, and every interactive stream
  sharing that hop waited behind it: measured as a resident silence of 15–45 s
  in the bench's tunnel-leg schedule, on a path whose own condition was one the
  product is expected to survive. A lane now paces its egress at the larger
  of its flight's rate and the rate the path is delivering, and bounds its send
  buffer by *time* (a hundred milliseconds of that rate). A path that shows no
  queue is left unspaced, so a clean lane keeps the throughput it had.
- A lane that is seeing a queue now paces below its rate, and a stream that
  repairs without progress gives the lane back. Pacing at exactly the delivered
  rate holds a drop-tail queue permanently full, which is invisible to the carrier
  and fatal to the control channel — its own socket on the same hop — so a visitor's
  pairing waited out an RTO ladder while a bulk transfer ran. The pacer drains to
  three quarters of the delivered rate while a queue is present and probes at five
  quarters while the path is empty, and the delivered rate is a windowed maximum so
  the drain phase cannot ratchet it down. A stream that has posted sixty-four
  repairs with no byte confirmed is no longer picked ahead of the lane's other
  streams: a peer that retired a stream acks nothing, and one such stream was
  measured re-sending 829 048 times while its lane carried a hundred megabits.
- `just bench gate` judges a silence where it happened. A silence inside a
  stage — the tool failing on a path it was measured on — fails the run; the same
  silence between two stages, where the harness is changing the path and waiting
  for the leg to go quiet, is reported with its length and does not. Judging both
  the same way made the axis a coin flip on one build (0 to 7 wedges on the same
  schedule) and failed two release sweeps whose every measured cell was clean.
- `just bench gate` reports where a silence was, not only how long. A wedge
  used to be one number per arm, which named no location: a silence inside a
  measured stage and one in the stretch between two stages — where the harness is
  changing the path under the tool — read identically, and the two point at
  different code. Each silence now carries the stretch it covered and either the
  stage it began in or the boundary it fell across.

- A transparent claim that has lost every lane gets one back. A claim whose
  lanes all ended — which is what a network that refuses the carrier's datagrams
  does to them — was dialled for by nobody: the lane allocator skips a claim with
  no lane on purpose (its lanes may still be joining) and the peer only asks for a
  channel when it has a visitor to place, which it cannot do without a lane. The
  client now dials a replacement for a claim that has had a grace period and still
  holds no lane, and a claim that has no lane no longer has its dial backoff reset
  on every tick by a plan that says nothing is short. On the server side, a claim
  whose task stopped serving while the service stayed registered now says so at
  `WARN` and reports the death the way an error does, so the service's control path
  ends and the client re-registers it instead of opening lanes into a queue nobody
  reads (`early eof`, for ever). A claim's lane failure also carries its reason at
  `WARN` now — it was `DEBUG`, which is why the first bench-standard record shows a
  claim carrying nothing for twenty minutes with no line saying why.
- A transparent claim no longer loses its data plane for the rest of the
  session when a carrier move cannot complete. A claim whose lane moved off a
  carrier that had started refusing its traffic asked the peer to drain the lane
  so its replacement could ride the other carrier; when that handover did not
  answer, the client kept the lane it had abandoned — and its allotment test
  counted that lane as serving, because a lane whose carrier is unreachable is
  still *live* in the hub's table. The peer then offered a replacement and this
  end refused it: `Ignoring a data channel request for 2: the claim holds the
  lanes it was allotted`. Measured on a network that refuses UDP under the
  carrier (`udp_blocked@tunnel`): 100 % interactive error on the next clean
  stage, 0 of 8 streams on the capacity ramp, a failed half-close cell and a
  455 s silence, for the remaining twenty minutes of the run. Three rules now
  hold: only a lane that is live, not draining and on the claim's current
  carrier satisfies its allotment; a dial that *restores* a lost lane no longer
  raises the want (only a lend, which transfers a lane, does), so a failed dial
  cannot inflate it; and a claim that cannot get a lane backs off from one second
  to thirty with a single `WARN` instead of a line a second at `INFO`. Regression
  tests: `a_lane_on_an_abandoned_carrier_does_not_satisfy_the_allotment`,
  `a_claim_that_cannot_get_a_lane_backs_off`; the acceptance test is the six-arm
  standard sweep, whose gate named this defect in the first place.

- A lane's first packet now reaches the peer. The datagram batch was sized from
  its *first* span and accepted a tail that was shorter, so the kernel split the
  tail into fragments of the first span's length. A lane opens with a 17-byte credit
  followed by a full segment, which therefore went out as thousands of 17-byte
  fragments; the receiver refused them as malformed, number zero of every lane
  never arrived, and the cumulative acknowledgement frontier — the only retirement
  path that covers an old number — stayed at zero for the lane's whole life. The
  batch now refuses a tail longer than its segment and the caller sends it whole.
  Measured on the protocol harness: refusals 13 → 0, `first_seen` 0 on every lane,
  and the frontier advancing 0 → 11 017 / 12 934 / 15 008.
- A staged cell that asked for bulk and carried nothing is a failure, not a fast
  stage. Its latency is a measurement of an idle path, so a cell with
  `streams > 0` and exactly zero carried bytes now reports `ok=False` with that
  reason, and `just bench gate` refuses it as an unmeasured round. Measured: five
  of six last-stage cells in one campaign carried nothing while reporting a pass,
  because a tool that stops forwarding scores its best number on its emptiest
  stage. The test is exactly zero — a rate-shaped stage legitimately reads small.
- A carrier that stopped delivering one direction no longer stalls a transfer.
  A lane's reader took one datagram per wake-up, so above roughly 700 datagrams a
  second its socket queue filled and the kernel dropped the rest — measured as 97 %
  of one direction — and a bulk transfer through a striped group stopped partway and
  never resumed. A wake-up now drains the socket until it is empty. Measured on the
  integration suite: ten of ten runs pass in 2.96–3.90 s, where the same cell
  previously failed about one run in four after 40–70 s.
- A packet that arrives after its stream ended no longer opens a new one. A
  retired stream on the accepting side was re-created by a late packet from the
  peer, which gave the server a channel for a visitor whose connection had already
  closed and left the window its bytes spent unrecovered. Stream ids are monotonic,
  so an unknown id below the highest accepted one is late, not new.
- A new stream can no longer be given an id a live stream still holds. Stream
  ids wrap, and the minter inserted without checking, so a wrapped id could replace
  a live stream's state — its keys, its reader's position and its place in the
  window — with no error anywhere. The minter now skips an id that is in use.
- A comparison the run cannot pair is reported, not crashed. `just bench report`
  raised `StatisticsError` when two arms carried a metric in disjoint rounds; it now
  returns an `unavailable` verdict whose reason names both arms' rounds.
- A striped data channel no longer gives up on a frame the carrier is still
  recovering. The reorder deadline was two seconds, shorter than a carrier stall
  measured at nearly twelve; a group now waits thirty, so the side that can still
  make progress decides when a transfer has failed.

- A transparent (L3) claim is reachable from the first packet. A claim's first
  data lane was read twice on the server — once as a stream prologue and again as a
  lane prologue — so the second read blocked and the lane was dropped as "named no
  lane". The claim never became routable and a visitor's connection to a claimed
  `ip:port` timed out. The lane id now travels with the channel: `just l3-accept`
  passes end to end, including lane lending between claims, `lend = false`, and the
  operator's lane cap.
- A refused packet no longer consumes a packet number, and a lane that cannot
  seal one closes instead of carrying on with a hole. An unspent number leaves a
  permanent gap in the peer's cumulative frontier, which the sender then repairs for
  ever.

- A stream's close can no longer overtake its own data. A multiplexed
  stream's FIN went out on a bookkeeping queue that leaves before any payload —
  right for a window update, wrong for a close whose frames were still queued:
  the peer read the FIN as the end of the stream and dropped what followed.
  Measured at the carrier seam: a stream that wrote 1 048 576 bytes delivered
  950 272 and then a clean EOF, and the same shape truncated striped forwards
  under load. A close now follows its own stream's data and still overtakes other
  streams'. TCP hid this behind its socket buffer; a carrier that backpressures
  the multiplexer exposes it, which is how it was found.

- A visitor no longer pays for another visitor's striping. The server kept
  one striping width for the whole process and grew it whenever *any* group's
  send direction parked; a group already forwarding kept the width it started
  with, so the only thing that grew was what the *next* visitor had to gather —
  under a lock that let one visitor collect its channels at a time. One bulk
  burst therefore made every later connection slower, including interactive ones
  that never needed a second channel. A visitor now starts on one channel and
  the process-wide width is gone from the arrival path. Measured on one build,
  `churn-16` (a fresh connection per request, 16 at once): round-trip p50
  34.66 ms → 2.5–4.5, p99 55.65 → 14.8–22.6, rate 453 → 2467–3523/s;
  `bulk-n` throughput 8.155 → 11.8–12.4 Gbit/s. The width is still an
  internal measurement override (`MOLEHILL_STRIPE_COUNT`), 1 in production.

- A stream's send buffer no longer depends on a packet number that may be
  lost for good. The acknowledgement block now carries the receiving stream
  and how many of its bytes have arrived with no hole (twelve bytes on every
  packet, and the dialect is still unreleased). The byte prefix is monotonic, so
  a stream whose per-packet records are all gone can still be freed — which the
  packet-number frontier cannot promise, because a retransmission takes a new
  number and the hole it left never fills. The wire is not compatible with a
  build from before this change; the dialect is 6.0 and unreleased, so both ends
  are this build.
- A stream that drains gives its send buffer's memory back. The buffer kept
  the peak it once reached for the stream's whole life, and a lane holds every
  live stream's peak at once, so a busy lane's resident set was a third larger
  than the work in it: an emptied buffer now shrinks to a small reserve. The
  cost cell's peak fell from 652 to 465 MiB with no measurable cost in CPU or
  throughput.
- A lost packet's acknowledgement can no longer stall a stream's buffer. The
  carrier declares a packet lost on the evidence of later packets, and the
  original may merely be reordered; its acknowledgement then arrives after the
  retransmission was queued. The recovery table deleted the record at the moment
  of the declaration, so that acknowledgement had nowhere to land, the stream's
  send buffer never learned the range had arrived, and its frontier stopped at
  the hole — the buffer then grew with everything written after it. The record
  is now kept until some transmission of the range is acknowledged, a rewind
  carries the lowest hole rather than the last one reported, overlapping
  acknowledgements are merged instead of hiding bytes behind a key the frontier
  never looks up, and the send buffers are capped at twice the credit window so
  a frontier that does stall costs the writer a wait instead of memory.
- A forced carrier is honoured by the tunnel pool. `MOLEHILL_DATA_CARRIER`
  pins one carrier so a measurement can tell the two paths apart, and the pool's
  rule already refused to move tunnels under it — but the entry point every move
  goes through did not, so a pool pinned to TCP could still dial mhd and shrink
  itself. The refusal now lives at that single point, which no path added later
  can bypass. Running the whole suite with the carrier forced exposed this; the
  three pool tests had never been run under a forced carrier.
- A cheap retransmission timer can no longer end a healthy path. The carrier
  ends a path after ten unanswered retransmissions, and that count measures
  silence only *through the timer*: at the default floor ten backed-off retries
  span minutes, but at a cheaper one they span a fraction of a second, so a busy
  host's ordinary scheduling delay was being read as a dead lane — a build whose
  floor was 20 ms failed six of six bulk cells with
  `control socket has closed unexpectedly`, against one of six at 200 ms. A path
  must now also have been silent for five seconds, which changes nothing at the
  default and is what a lower floor would need before it could be considered.
- A byte's dwell in the send buffer is now measured, on both ends. Stamped
  when a write makes a stream non-empty and charged when a packet finally carries
  its oldest owed byte, it is the only interval between "the write was accepted"
  and "the pump put it on the wire" — and it closes the userspace side of the
  carrier's latency question, by showing that no byte waits there.
- A parked stream reports how long it waited, in both directions. Every
  per-stage timer in the carrier measures work *inside* a stage, so nine of them
  read "fast" while a stream open took seconds: the time was in the intervals
  between stages, where a task waits to be polled again. `StreamIo` now stamps
  both directions and reports a park past twenty milliseconds, which is what
  showed the wait is a parked *reader* of about seven seconds while the writer
  never parks at all.
- A reader that missed its wake-up no longer waits for the pump's timer. The
  pump woke readers only when a receive batch arrived, so a reader whose wake-up
  landed while it was between polls stayed parked until the pump's own timer. The
  chain that produced was measured on the soak profile: a reader holding a
  megabyte unread, its advertised credit therefore frozen, the peer blocked on
  `credit_blocked` with sixteen megabytes queued, the forwarding connections never
  finishing, and the pool filling to its ceiling until it refused a visitor — which
  killed `iperf3`'s control connection. Readers are now woken on every pass, which
  costs a branch when the list is empty. Measured on that profile: the pool's peak
  live streams fell from 224 (its ceiling) to 17, and the ceiling refusals from
  2 to 0.
- A service no longer serves its visitors one at a time. The queue of data
  channels was an `Arc<Mutex<Receiver>>` and a pairing held that mutex for as long
  as it waited, so only one visitor could be waiting for a channel at any moment:
  the rest queued on the mutex, and one that found the queue empty waited out its
  whole pairing budget before the next could even look. The queue now owns both
  ends, takes under a short ordinary lock and waits on a notification the producer
  raises after every push — which is what the type's own documentation had claimed
  all along.
- A parked reader reports how many wake-ups it took. A stall says nothing
  about itself from inside the reader: it may have been ignored or it may have had
  nothing to read. The connection counts its own reader wake-ups and each park
  records the count it began at, which is what showed a reader woken hundreds
  of times over a seven-second stall, taking every wake-up and finding the buffer
  empty each time.
- The pool reports how long a stream slot was actually held. Its telemetry
  carried a count and nothing else, which cannot separate "the workload is wide"
  from "slots are taken and not returned": the soak reached the pool's ceiling at
  224 slots and again at 448, a count that grows with the space given to it. Each
  slot's whole life is now recorded, and the line gained the number returned since
  the last window with their mean and worst lifetime.
- The carrier's read of a slow stream now includes that stream's own
  retransmits. A stream that opens in seconds and a stream that opens in
  milliseconds look identical in every connection-wide counter; the per-stream
  count separates a queue from lost packets, and it is what showed a 3.8-second
  open with exactly one retransmission.
- A small flight's retransmission ladder stops at the wide timer. The cheap
  first step is what a stream open wants; an unbounded geometric climb is not.
  Without the cap a sample-less lane walked 20, 40, … 2 560 ms — summing to more
  than five seconds over nine timers, where the flat 333 ms it replaced summed to
  three — so the floor that made the first retry cheap made the *ladder* longer.
  Each step is now capped at the wide timer, and a test pins both the cheap first
  step and the ceiling.
- A stream opening on a lane that has never carried a sample no longer waits
  the burst's timer. The retransmission timer's starting value is the RFC 9002
  one (333 ms), which is right for a flight whose width is unknown: re-sending a
  thousand packets costs a thousand duplicates, so erring late is cheap. It is
  the wrong value for the one or two packets a stream opening puts in the air —
  and that case was measured to the millisecond: the dialer's own phase split
  showed a cluster of opens at 335–337 ms, and the server's wait for that
  stream's first byte read 752 ms. A flight of one or two packets on a
  sample-less lane now arms a 20 ms timer; the exponential backoff bounds the
  duplicates on a genuinely long path (20, 40, 80, 160 ms), and a wider flight
  keeps the wide value. Measured on the model's `capacity` ramp: the dialer's
  open latency went from p90 337 ms with 5 of 58 over 100 ms to p90 6.7 ms
  with 1 of 118 over 100 ms.
- A data channel's open is now timed from its start to the prologue that makes
  the server see it. The visitor's wait for a channel had been chased through
  nine stages of the machine; this counter showed it is the client's own stream
  open, matching the server's pairing wait to within a few hundred microseconds,
  and that the slow half of that open is the Noise handshake rather than the
  acknowledgement. DEBUG, and silent unless the open passes a hundred
  milliseconds.
- A control command can be timed from the queue to the socket, and a data
  channel's open from the spawn to its first poll. Every producer's send on the
  session's writer queue succeeds by construction, so a command that reaches the
  client late was either late in that queue or late on the wire; the frames now
  carry their queueing instant and a hundred-millisecond wait reports itself. The
  client's open task records the same for its own scheduling. Both are DEBUG and
  both are silent on a healthy run.
- A visitor's wait for its data channel is now measured, not only its
  timeout. The pairing logged a line when a whole budget expired, so a wait
  that came in under the budget — a hundred milliseconds, or three seconds — was
  invisible, and the `capacity` cell's latency looked like two unrelated defects.
  It is one: the same wait, arriving under the budget instead of past it. One
  DEBUG line per slow pairing records the measured duration.
- A cancelled control-channel read no longer desynchronises the session. A
  command frame is a tag byte plus a body whose width the tag decides, and the
  reader took them in two reads. The client's command loop reads inside a
  `tokio::select!`, so a read that had already consumed the tag and then lost the
  race was dropped — and the next read, starting over, took the body's first byte
  for a tag, after which every later frame was one byte out of phase. The bytes
  now live in the caller's state and a dropped future resumes the same frame; the
  reader also uses `read` rather than `read_exact`, because a cancelled `read`
  leaves the socket untouched while a cancelled `read_exact` has already consumed
  what it copied. Two tests pin it: a frame read across a cancellation, and one
  byte per write.
- A data-channel request can be followed from the server's queue to the
  client's command loop. Both ends log the request and its receipt, which is
  what showed a request leaving the server in zero microseconds and never
  reaching the client — the stall behind the `capacity` cell's five-second tail.
  The carrier's blocking connection mutex and runtime-worker starvation are both
  excluded by their own counters, and a hundred-millisecond acquisition of that
  mutex now reports itself.
- A data channel that stalls on its last leg is now visible. A channel that
  is opened and then waits for the pairing queue it belongs in is a visitor
  waiting for a channel that already exists, and no counter said so. One DEBUG
  line records any wait past a hundred milliseconds.
- A pairing budget that expires is now visible. A visitor whose channel
  request is answered a budget late pays the whole wait and then succeeds on the
  retry, so its only symptom was a latency the operator could see and the log
  could not. One DEBUG line records each expired budget with its attempt number
  and how many stripes had arrived.
- A stream that opens behind a bulk transfer always finds room to say so. The
  three budgets a write draws on — the peer's credit, the congestion window, the
  send-buffer ceiling — belong to the connection, so a bulk stream took them in
  arrival order and a stream opening behind it could not write its handshake at
  all: measured on the model's `capacity` ramp, the interactive probe's median
  stayed at two milliseconds while its tail read seconds. The last ten kilobytes
  of every budget are now reserved for a stream that has not yet written that
  much. The reservation is taken *inside* the peer's credit rather than on top of
  it, because a sender over the advertised window has its frames refused and
  re-sends them until the lane dies. It replaces a `STREAM_BURST` constant that
  never bound anything.
- A late opening says where its time went, on both ends. The dialer's
  `mhd stream opened and acknowledged` line gains the four numbers that separate
  an open's causes — credit, window, buffer and how many streams have bytes
  queued — and is joined by a second line only when the opening passed a hundred
  milliseconds. The server logs the same opening's three waits (selector,
  handshake, hello) past the same threshold. A healthy run pays nothing: the
  clocks are read only when an opening is already late.
- A lost datagram is re-sent as the hole, not as everything after it. The
  carrier kept one send cursor, so declaring a packet lost moved it back to that
  offset and the transmitter re-sent from there to the end of what was buffered:
  one lost packet on a full window cost the whole window in duplicates, and a
  lossy path paid that per loss event. A declared loss is now an owed *range*
  beside the cursor — merged with the ones it touches, trimmed as it is re-sent,
  dropped when the peer's prefix passes it — so fresh data keeps flowing and the
  re-send is the hole. Measured in the in-memory harness: one lost 1 349-byte
  datagram re-sent 12 000 bytes before the change and 1 349 after.
- A stream's opening packet no longer waits the burst's timer. The
  retransmission timer's floor is what a lost packet costs, and one floor was
  serving two different situations: a handshake's single outstanding packet,
  where a duplicate costs one datagram the peer drops by offset, and a burst of
  thousands, where re-sending the flight is a storm. A connection with one or
  two packets in flight now uses a 20 ms floor and everything wider keeps the
  200 ms one that survived every bulk A/B — the case the two earlier attempts at
  a global 20 ms floor were measuring, and failing. The cheap floor only binds
  where the round-trip estimate is already small, so a long path is unchanged.
- A stream that ends without being read gives its window back. The carrier
  grants a peer credit by consumption, so bytes a stream held when it was
  retired — its handle dropped, or the peer still sending into it — were counted
  against the peer's window for ever. On a lane carrying many short
  connections, such as the transparent path or a pool under churn, the window
  narrowed one dead stream at a time until the lane carried nothing, with no
  symptom beyond the sender reporting that the peer's credit was blocking it.

### Security

- `curve25519-dalek` is 5.1.0, which closes RUSTSEC-2026-0620 (a scalar
  multiplication bug in that crate's AVX-512 backend). `snow` 0.10.3 carries
  that requirement itself, so the fix travels with the ordinary dependency: the
  vendored copy this branch carried while 0.10.0 was the newest release is
  gone, and the crate published to crates.io resolves the same `snow` the
  binaries are built from.

### Known gaps

- **A transparent claim went silent for minutes with every signal reading
  healthy, and two mechanisms behind it are fixed here.** Both are marks a live
  lane must see cleared: a slot asked to retire (`draining`), and a slot the
  peer asked to stop taking flows (`peer_draining`). Either one staying set
  drops every new flow for the claim — the visitor's SYN disappears rather than
  being refused — while the lane reads held and idle and nothing reports a
  fault; a rebuild was the only cure. The retire wait could miss its only wake
  (`notify_waiters` stores no permit, and the waiter registered after reading
  the flag), and a drain *answer* could be matched to the wrong ask (answers are
  keyed by service and lane id, and a claim mints its lane ids from 1, so a
  cancelled drain's ack answered the next ask and the cancel was never sent).
  The wait now registers before it checks and re-checks on a timer, every
  terminal answer cancels the peer's mark, a peer's drain is a **lease** that
  expires when nobody has renewed it, and `MOLEHILL_L3_STATS` splits
  `unclaimed` into `unclaimed` / `no_slot` with the per-member flags, so a next
  sighting names the end. The sighting itself was never reproduced on demand,
  so this release does not claim the state is unreachable — it claims the two
  mechanisms are closed and that the counters now point at the owner
  (`HANDOFF-archive.md` §4.552, §4.553).

- **A moved connection that cannot be continued is closed, not continued.** A
  carrier move hands the visitor's backend connection back to this end and the
  next pairing picks it up; if that hand-back never arrives, the pairing now
  fails rather than opening a second backend connection, because a second
  connection is a hole in the middle of a stream. The trade is deliberate — a
  closed visitor over a silently short reply — and the three rules that make the
  hand-over exact are in `### Fixed` above. One thread inside it is measured and
  open: a move's drain has been seen to take twelve seconds (one stripe's end
  arrived ten seconds after the last frame), which the rules above survive but
  do not explain (`HANDOFF-archive.md` §4.562).

- A carrier decision is still learned after a session's first streams have
  opened, and a move is offered only to a connection that has carried four
  megabytes for a full second, so a cold bulk transfer spends its first seconds
  on the datagram carrier. The drain point is what bridges the rest: a
  connection that has proved itself bulk is stopped at a frame boundary and
  paired again on the other carrier, so the transfer finishes there. What the
  gap still costs is measurable on the same build, in two pairings of four
  rounds each: against its own kill switch the clean cell reads **12.210
  Gbit/s against 8.470**, and against the same build **pinned to the kernel
  carrier** — a separate three-arm rotation — it reads **12.197 against
  14.167**. So the move recovers most of what pinning buys without pinning
  anything, and a deployment that knows its traffic is bulk can still pin
  `MOLEHILL_DATA_CARRIER=tcp` and take the last 14 %. Both are directional;
  [Benchmarks](docs/benchmarks.md#against-a-pinned-carrier-in-one-run-2026-12-10-this-model)
  owns the method and the rows.

- The pool's **width** is where the remaining throughput is lost, not the
  carrier's speed. A session that proves itself bulk grows a kernel tunnel,
  then hands the spare back when the mix converges, then grows it again — inside
  one 63-second window: `4 → 5 → 6 → 5 → 6 → 5`, ending with three kernel
  tunnels of which one carries nothing and two carry the transfer (46.2 GB and
  46.1 GB), while the datagram lanes carry 0.7 GB of the 93 GB the window
  moved. Every retirement takes a tunnel with nothing on it — no stream, no
  reserved open, no pinned peer — so what the cycle costs is the dials that
  rebuild the lanes, never a cut stream. Whether closing that cycle recovers the
  gap above is unmeasured.

- A move is triggered by **volume and duration**, not by a connection that is
  slow. On `loss5@tunnel` the source is itself held to 56 KB/s by the same path,
  so the four-megabyte and one-second gates never both hold inside a stage:
  measured, 0 class proofs, 0 offers, 0 moves, and the default stays bimodal
  (0.04-1.97 Gbit/s across runs). A trigger keyed on a connection's rate is the
  recorded next instrument; two discriminators tried before it — the carrier's
  ARQ re-send share, and a destination-parking share of the group's life — both
  failed to separate the cells.

- The scheduler reacts to two kinds of event — a service's class, and a tunnel
  that dies under traffic — and not to a path that degrades quietly. The two
  rules that read a quality signal (`MOLEHILL_TUNNEL_CARRIER_RULE`,
  `MOLEHILL_TUNNEL_RATE_RULE`) ship **off**, and each one's own A/B failed to
  show it beating the death rule: the sender's counters see what the path
  dropped and not what the peer's queue refused. The missing instrument is a
  peer-side report of what it received; until it exists, a deployment whose
  path degrades gradually has the kill switch and the pin, and nothing
  automatic.

- Historical soak wedges have not been reproduced on demand, so this release
  does not claim to have fixed them. A wedge is a visitor stream that stops
  moving while the path and the process both stay up, and the soak's
  `wedge_count` axis exists to catch it. Five focused runs since the sightings,
  about eleven thousand samples an arm, read 0, and the final release
  sweep has no in-cell wedge. A run that wedges reports it; a run that does not
  does not prove the state unreachable, so the axis stays in the gate. A
  silence between stages is reported with its location and is not judged as an
  in-cell wedge
  ([Benchmarks](docs/benchmarks.md#the-standard-what-this-bench-is-for-and-what-it-may-claim)).

- A fresh connection still pays a stream open that TCP multiplexing avoids.
  The current per-decision `churn-16` measurement reads p99 7.03 ms on mhd
  against 6.64 on TCP, with 2 481 against 2 617 completed connections per
  second; reused `rr-16` connections are within 21 % on p99. These are
  cross-run readings with an A/A twin in each run, so they are directional at
  the percent level rather than a release-sweep ranking
  ([Benchmarks](docs/benchmarks.md#what-a-fresh-connection-costs-per-carrier-2026-11-12)).

- A visitor waiting for a data channel is shed after ten seconds, not
  twenty-five. Five pairing waits of five seconds each held a queue slot and a
  socket for 25 s, then closed the visitor anyway; a browser in front of the proxy
  gives up long before. Two waits still cover a legitimate slow open — a pool that
  has to dial a tunnel, which the client bounds at 15 s — and the second one is the
  retry that re-asks for the channels the first wanted. Measured on `churn-16`,
  `bulk-n` and `rr-16` against each run's own A/A twin: no regression, and
  `churn-16`'s tail moved from 20.4 to 19.4 ms inside its own scatter.

## [0.11.2] - 2026-10-20

### Added

- **The read-only status API is available to a transparent (L3) client.**
  `[transparent.status]` takes the same `bind_addr` and `token` as
  `[client.status]`, and the lowered L3 client runs the same listener: the
  answer carries the client's claims and lanes beside its pools.
- **Linux L3 device and address preparation.**
  A Linux transparent service now creates its persistent TUN device when one
  is missing (MTU 1400), and the client assigns each claimed address that is
  not already on the device — the same division macOS and Windows already
  have: macOS creates its utun and assigns the claimed addresses, and the
  Windows server creates its Wintun adapter. An existing device is used as it
  is, so pre-create it to choose another MTU; an address already assigned is
  left alone, so a second claim or a restart does not bounce a live interface.
  Routes, policy routing and forwarding stay the operator's on every platform,
  so the three are symmetric. Recipe B's manual server recipe gains the
  `accept_local` line it was missing.

### Changed

- **BREAKING: the status API separates configured from actual state.**
  Each service now carries `configured` (kind and addresses; a claim's
  `local_addr` is omitted because it has no local backend, and its lane count
  is on `claims[]`) beside `actual.state` (`active`, `registering`, `rejected`,
  or `disconnected`); each pool carries `configured.size` beside `actual.size`,
  `session_up`, total `streams`/`pending`, `idle_tunnels`, `busiest_streams`,
  `accepting_tunnels`, the handover counters and the per-tunnel counters; each
  claim carries `configured.lanes` beside `actual.lanes_live`, `actual.flows`
  and its lanes; and `summary` counts configured/active/down services and
  claims and configured/live pool tunnels. The flat 0.11.1 fields moved:
  `services[].{kind,remote_addr,local_addr}` and `.state` to
  `services[].configured.*` / `services[].actual.state`, `pools[].count` to
  `pools[].configured.size`, `pools[].size` to `pools[].actual.size`,
  `pools[].{grows,shrinks,handover,tunnels}` to `pools[].actual.*`, and
  `claims[].lanes` to `claims[].actual.lanes`; `pools[].carrier` is gone (the
  per-tunnel carrier remains). Update panels that read the old shape.
- **BREAKING: protocol v5.2, dynamic striping.** `[server.data].stripe_count` is removed: every TCP visitor is a stripe group that starts at one data channel and grows by one when a group reports path backpressure — its send direction parked for at least 250 ms and then moved a frame — capped by `MAX_STRIPES` and gated to one step per 500 ms, never shrinking. A group the server abandons before forwarding is released on the client at once, and a group that ends without seeing the peer close drops its own channels rather than parking them. `StartForwardTcp` is gone — the striped command is the only TCP forward — the registration carries `max_udp_workers`, and the resume selector stays removed. A v5.1 peer is refused on the connection it happens on; upgrade both ends together.
- **BREAKING: the UDP policy follows the path.** `udp_workers` becomes `max_udp_workers` (default 2, clamp 1..=64): the client starts one worker and the server asks for another on queue pressure, then retires an idle one. `udp_send_queue_size`, `udp_idle_timeout` and `udp_forwarder_ipv6` are removed: the queue uses CoDel (10 ms sojourn target), a peer mapping's lifetime follows its own largest gap (30-300 s), and the forwarder follows `local_addr`'s address family.
- **BREAKING: one global tunnel valve.** `[server.data].max_tunnels` caps every live multiplexed tunnel and every transparent lane of the server, not one client's session. Unset derives the cap from the process's open-file limit and 0 is unlimited; `[server.data].max_tunnels_per_client` is refused with the replacement.
- **The heartbeat cadence has an adaptive default.** With `[server.control].heartbeat_interval` unset the server declares 30 s up to eight sessions, 60 s up to 32 and 120 s above, computed from the live session count when each session authenticates. An explicit value (including 0, which disables it) replaces the tier.
- **BREAKING: Noise is fixed to KK and the wire tables are flat.** The
  handshake is always `Noise_KK_25519_ChaChaPoly_BLAKE2s`; both ends need their
  own private key and the peer's public key. `[client.transport]` becomes
  `[client.noise]`, `[server.transport]` becomes `[server.noise]`, and a
  service's `[client.services.<name>.transport]` becomes
  `[client.services.<name>.noise]`; `local_private_key` / `remote_public_key`
  are now `private_key` / `public_key`. `data_enable` (default true for a
  forwarding client, false for an L3 client) replaces `type`; `pattern`,
  `psk`, `psk_location`, `resume` and `proxy` are removed. The control
  channel is always KK and a plaintext control connection is refused; the
  data channels follow `data_enable`. The session key is the endpoint plus the
  two keys, so a service that targets another server with its own pair
  gets its own session while `data_enable` never splits one.
- **BREAKING: the retry keys are named for what they do, and default
  adaptively.** `default_retry_interval` and `retry_interval` (client and L3)
  become `retry_backoff_max`. Left unset, the cap follows consecutive
  failures - 1, 2, 4, 8, 16, 32, then 60 seconds - and an explicit value pins
  it. A config that still writes an old key is refused with the replacement.
- **BREAKING: TCP_NODELAY is always on.** The per-service `nodelay` key is
  removed; every forwarded connection — data channels, a claim's lanes and the
  client's connection to the local service — has it enabled. A config that
  still writes it is refused with that advice.
- **BREAKING: one lane budget for transparent claims.** A claim no longer has
  its own `tunnels` key; `[transparent.data].tunnels` is the client's single
  lane budget (default two lanes per claim, at least one per claim, at most
  1024), divided equally and then lent by traffic. Writing a per-claim
  `tunnels` is refused with the budget key to write instead.
- **BREAKING: one tunnel pool per forwarding session.** Every service of a
  control session now draws on the same `[client.data].tunnels` connections
  (default 4), and that key is the session's total width. A per-service width
  is gone: write `[client.data].tunnels` instead of
  `[client.services.<name>].tunnels`, and remove `[client.data].shared_pool`
  (one pool per session is the only shape). A UDP service's worker set no
  longer raises the pool: its channels are streams of the same pool.
- **The v0.11.2 benchmark record is the next baseline.** The sweep ran on
  2026-10-19 (90 samples, five arms, fingerprint `257343fa3fd158d3`) and
  `just bench gate` passed the absolute half without a baseline; the v0.11.1
  record is refused as a baseline because the method hash changed with the flat
  Noise configs. The record is
  `benches/records/results-bench-v0.11.2.json`, and the README and its chart set
  are refreshed from it. There is no cross-version performance claim: the
  changed method makes the fingerprints incomparable with v0.11.1's.

### Fixed

- **TCP forwarding works in a build without `multiplex`.** v5.2 made the
  striped command the only TCP forward, and the client refused it outside a
  `multiplex` build — so the `embedded` set (the smallest release artifacts)
  registered its services but every visitor hung. A group of one now runs over
  the direct data channel the server opened: the stripe registry is
  transport-agnostic and is compiled in every client build. The featureless
  and no-noise configurations also compile again (the stripe module follows
  `client`/`server`, the keepalive helper's socket2 imports are
  unconditional, and the two Noise-key tests are gated on `noise`).

## [0.11.1] - 2026-10-17

### Added

- **Transparent (L3) services are cross-platform.** Linux and macOS run both
  ends; a Windows server can serve transparent claims (Wintun, Administrator,
  `wintun.dll`). A Windows client is refused at config parse: Windows has no
  source-address policy routing, so its replies would not return to the tunnel;
  the refusal names the WSL2 path. macOS uses a daemon-created utun and assigns
  the claimed `/32`s, while the operator owns the pf `route-to` rule and routes;
  Windows uses a daemon-created Wintun adapter plus operator routes and
  forwarding. Linux keeps its persistent operator-created TUN and the same
  `ip rule`/`ip route` recipes.
- **Transparent (L3) carries IPv6 as well as IPv4.** The packet reader walks
  the IPv6 base header and the common extension-header chain (including
  fragments), reads TCP/UDP ports when they are reachable, and routes ICMPv6
  and non-first fragments by address; jumbograms are rejected. The same
  `Ip`/`Vnet` frame negotiation carries both families, the Linux GSO split
  handles IPv6, and Linux/macOS/Windows recipes use `/128` addresses and the
  family's forwarding/routing commands. A focused Linux IPv6 acceptance
  harness (`just l3-accept-ipv6`) covers the visitor path, transparency and a
  60 KiB stream on both wire formats.
- **Prebuilt `aarch64-unknown-linux-gnu` archives.** The release now ships ten
  archives; the new one serves arm64 Linux hosts that want the system glibc
  (NSS/DNS) rather than the static musl binary.

### Changed

- **BREAKING: protocol v5.1, incompatible with v5.0.** The hello carries a
  two-byte `major.minor` version, and a transparent data channel negotiates its
  frame format (`Ip` for bare IPv4 packets, `Vnet` for Linux virtio-net/GSO
  frames) in `StartForwardTransparent`. A Linux pair keeps the `Vnet` fast path;
  any pair with a plain-IP device uses `Ip`, with the Linux side splitting and
  checksumming at its boundary. A 0.11.0 (v5.0) peer is refused on the
  connection it happens on; upgrade both ends together. `5.1` is a dialect
  label, not a SemVer-compatible minor.
- **The L3 stats counter `not_ipv4` is now `not_ip`.** It counts packets whose
  version is neither IPv4 nor IPv6; IPv6 is no longer dropped there.
- **The TUN device layer is `tun-rs`.** One cross-platform API replaces the
  three audited Linux ioctls, so the crate has no production `unsafe` blocks
  left. The measured Linux cost was about 0.6 % on the L3 screen arm, inside the
  15 % materiality floor; the dependency remains covered by the audit/deny
  gates.
- **`transparent` now enables `carrier` and `noise`, not `multiplex`.** The
  carrier choice, fallback and lane budget are their own data-plane feature;
  `multiplex` includes it for the tunnel pool, but a transparent claim works
  without yamux because its traffic is one connection per lane. `noise` is
  explicit because the control channel is always Noise. Default builds are
  unchanged (all three are in the default set); a custom build that named
  `transparent` alone previously passed config validation and then refused
  every claim at runtime.
- **The benchmark harness is the top-level `bench/` uv project.** Its Python
  lives under `bench/src/bench/`, dependencies are pinned by `bench/uv.lock`,
  and one console script dispatches every command (`just bench <verb>`:
  `run`, `list`, `doctor`, `report`, `gate`, `compare`, `selfcheck`, `plot`,
  `peers`, `interop`, `udp-stress`, `l3`, `l3-census`, `mux`). The retired
  historical stall reproduction (`mux/repro_e2e.py`) is gone; the useful
  instruments remain under `bench/src/bench/utils/`.
- **A tool adapter now starts every arm.** The subject (`molehill`), the
  tool-free control and each peer (`frp`, `rathole`, `nps`) implement one
  `ToolAdapter` contract (`bench/src/bench/targets/`), so a new reference tool
  is an adapter plus a registry row rather than a branch in the runner. Peer
  caching is configurable with `--peer-dir` (`~/tmp/bench-peers` by default).
  The method fingerprint covers the method modules, the adapters and the
  probes; it deliberately excludes the CLI, the plotter and the diagnostic
  utilities.
- **The bench project is gated by ruff (lint + format) and pyright.** The
  configuration lives in `bench/pyproject.toml`; pyright runs in `standard`
  mode at zero errors, and the adapter layer opts into per-file `strict`.
  `just py-lint` and `just py-typecheck` are pre-commit gates, and Dependabot
  tracks `/bench`'s uv dependencies.

- **The v0.11.1 benchmark record is the next baseline.** The sweep ran on
  2026-10-18 (90 samples, five arms, fingerprint `f246a9601305cc75`) and
  `just bench gate` passed the absolute half without a baseline. The record is
  `benches/records/results-bench-v0.11.1.json`; the README and its chart set
  are refreshed from it. There is no cross-version performance claim: the
  changed method makes the fingerprints incomparable with v0.11.0's.

### Fixed

- **The L3 stats line reports its offered/forwarded rates per second, not per
  millisecond.** `MOLEHILL_L3_STATS=1` divided the sample delta by a
  millisecond window, so the printed `offered_per_s` and `forwarded_per_s`
  were 1000x low and integer truncation read zero below 1000 packets per
  window. The forwarding path is unchanged; only the opt-in telemetry is.

## [0.11.0] - 2026-10-17

### Changed

- **BREAKING: the control channel must use Noise.** The session hello that
  publishes the nonce every data channel of that session authenticates with was
  itself unencrypted on a plain control channel — an on-path reader got the data
  plane's credential for free, and the registration frames were rewritable in
  flight. Both ends now refuse to start without a Noise key pair (`molehill
  --genkey` prints one): the server without `[server.transport.noise]`, the
  client without `[client.transport].type = "noise"` and its keys, the
  transparent client without `[transparent.transport.noise]`. The
  per-connection selector stays for the *data* plane, so a service or a lane may
  still run plain where the payload carries its own crypto. Existing plain
  deployments add one key-pair block per end; forwarding clients that already
  ran Noise change nothing.

- **The data plane's shape is derived from the service type: `mode` is gone.**
  A forwarding service always multiplexes over its pinned pool; a transparent
  claim never does, because its channels *are* its carrier connections.
  `[client.data].default_mode` is refused with what the service type already
  decides.

- **The tunnel pool is pinned: `max_tunnels` becomes `tunnels`.** The pool used
  to be elastic — it started cold, grew on load and gave tunnels back when idle,
  so its width was a *result* rather than a setting. It is now dialed at the
  configured width (`[client.data].tunnels`, default 4) and never resized for
  load; a dead tunnel is repaired back to the count. `[client.data].max_tunnels`
  and `[client.data].idle_timeout` are refused with the replacement / the
  reason. Measured: one tunnel is the worst configuration on every path, two
  captures most of the lossy-path gain, and more keeps paying on a clean fast
  path ([benchmarks](docs/benchmarks.md#what-each-configuration-choice-costs-per-decision-measurements)).

- **The data plane's carrier is not a key: it is KCP, with TCP as its built-in
  fallback.** `[client.data].default_carrier` and the per-service `carrier` are
  gone — which carrier works is a property of the network, not of the
  deployment. `MOLEHILL_DATA_CARRIER` forces one apart for a measurement or a
  test.

- **The KCP send window is 8192 segments, not 2048**, and **the KCP carrier's
  datagram size follows the path** (it was pinned at 1400 and could only
  shrink). Both were throughput ceilings on exactly the paths where they
  mattered.

- **A transparent claim's lanes move to the other carrier when the one in use is
  measured to be losing its traffic.** Each lane carries its own identity; the
  server reports what it offered each lane and what that lane's queue refused
  there, and the client decides on that pair — the end that chooses the carrier
  can finally see the loss, which happens where the packets are *offered* and
  reads as zero in its own counters. A lane is retired only once both ends agree
  it holds nothing, so a running flow finishes where it is.

- **`[server.data].max_tunnels_per_client` now counts a transparent claim's
  lanes too**, so the operator's valve bounds every carrier connection a client
  holds, not just the multiplexed ones.

- **The feature names are intent names only.** `hot-reload` no longer exists as
  two spellings (its 22 code gates read the feature, not the dependency's
  name), and the feature table is a registry: every `[features]` row except
  `default` must be documented in the build guide.

- **The benchmark model is one runner again.** `benches/scripts/bench/` owns
  everything a performance number is produced by, and the soak sweep is a
  profile of it. Records measured with the model it replaced stay in
  `benches/records/` as published history.

- **A shaped stage states its queue depth, and the model records what the
  shaper dropped.** netem's implicit 1 000-packet default is a capacity as much
  as a depth — a qdisc holds `rate x delay` packets — so at `rtt100` it capped
  the shaped leg at 10 000 packets/s against a return stream of 37 600 and shed
  73 % of it, while every device counter in the evidence read zero, because
  `/proc/net/dev` cannot see a qdisc's drops. The classes that shape a delay
  now carry 10 000 packets (the value `loss1_buf` already used for "tail drops
  out of the way"), `loss1` states the 1 000 it means, each stage's qdisc drops
  and standing backlog travel in its evidence, and `dropped_packets` counts
  them. Numbers published for the shaped stages under the old default measured
  the shaper.

- **The wedge axis measures silence, and it used to measure something else.**
  `wedge_count` and `wedge_max_s` read gaps between interactive samples, and
  the probe is serial — so the gap was the *next attempt's own duration* — while
  the threshold sat at exactly the probe's attempt budget, making a single
  unanswered attempt a "silence" by construction. A 5 %-loss stage therefore
  reported two 5.1–5.5 s **successful** answers as a tool "going silent". A
  silence is now a run of consecutive unanswered attempts measured end to end,
  the threshold is two attempt budgets, and `ATTEMPT_TIMEOUT_S` bounds the whole
  attempt rather than each socket operation. Published `wedge_count` numbers
  mean something different now; the benchmarks page says what.

### Added

- **Transparent (L3) clients: the client owns the public `ip:port`.** A
  `[transparent]` block is a run mode of its own, and every entry it has is a
  claim: the client owns a public `ip:port` on a TUN device, the server routes
  whole IP packets into the tunnel, and the **client's own kernel answers the
  visitor** — so the backend sees the visitor's real source address and the
  server holds no socket and no per-flow state for the connection. It lowers
  into the same client engine the forwarding path runs on, so the wire and the
  data path are shared. Linux only, `CAP_NET_ADMIN` on the client and on any
  server that serves it; the daemon never creates, addresses or routes the TUN
  device, and a missing prerequisite is refused with the exact command to run
  instead of failing as silent packet loss. Serving L3 is the server
  operator's decision: `[server.transparent]` is that switch, and without it a
  registration is refused **by policy, before any device is looked at**. The
  wire moves to **protocol v5**, so both ends upgrade together. IPv6 is not
  carried (dropped and counted). Keys, the two operator recipes and the
  privileges each mode needs: [Configuration](docs/configuration.md#transparent-l3-services)
  and [Deployment](docs/deployment.md#transparent-services).

- **A transparent claim's lanes are lent to the claim that needs them.** The
  lane budget used to be split equally and left that way, so a claim carrying
  sixteen flows and a claim carrying nothing held the same number. The client
  now moves an idle lane to the claim furthest from a lane per talking flow —
  never below one lane, and only after the donor's lane has actually ended, so
  the connection count the operator pays for moves rather than grows. A single
  flow cannot be spread over two lanes (its packets have to stay in order), so
  the gain is per flow. Measured on a path whose carrier connections are the
  limit: **+27 % throughput** for one claim, at +8 % CPU per byte; on a clean
  fast loopback the difference is inside the noise.
  `[transparent.data].lend = false` holds the equal split static.

- **A transparent client holds two lanes per claim by default, not one.** A
  claim's data path is serialized per lane — one device reader and one injector —
  so a busy claim's throughput follows its lanes, and so does the pressure it
  puts on the reader every claim shares. Two is the largest value that keeps
  both axes, and both were measured (one host, five claims, eight inner flows):
  bulk alone reads 2.351 Gbit/s at one lane, **3.283 at two** and 5.191 at four;
  with an interactive stream beside the load — the capacity ramp, and the SLO's
  50 ms p99 — **two sustains all eight streams at a 2 ms p99 and 3.32 Gbit/s**,
  while **four sustains three** and reads 271 ms from four streams onward. Four
  lanes buys another 58 % of bulk throughput and spends the interactive stream's
  headroom doing it, so four is a configuration to ask for, not one to inherit.
  The trade is connections — `lanes x claims`, each a socket, ≈2.6 file
  descriptors and 0.5–0.8 MiB RSS on both ends, plus a slot in the server's
  `max_tunnels_per_client` valve — and a claim carrying a *single* flow gains
  nothing from any of them. **`tunnels` equal to the claim count restores the old
  behaviour**; the configuration page prices both the default and the ceiling.

- **A claim's flow placement is remembered, so a lane change cannot reorder a
  flow.** The hub used to route every packet by `hash % width`, which meant a
  lane *joining* re-placed every established flow.

- **The client can answer "what am I carrying" over an optional status API.** A
  `[client.status]` block with a `bind_addr` and a required `token` starts one
  read-only HTTP endpoint — `GET /status`, the only path and the only method —
  answering JSON: every service with its registration state, every live tunnel
  pool with per-tunnel bytes and KCP ARQ health, and a transparent client's
  claims and lanes. It carries `Access-Control-Allow-Origin: *` so a panel on
  another origin can read it (the split mihomo's external-controller made
  standard). It lives on the **client** and on its **own** listener: the pool
  and the lane allocator are the client's, and the control port carries the
  client's protocol — teaching it to sniff HTTP would put a parser on the one
  connection the data plane trusts. Absent, the block is off.

- **The server reports each multiplexed tunnel's ARQ health back to the
  client**, and **the tunnel pool's carrier rule can probe the other carrier
  instead of trusting its own counters**: a suspicion hands one tunnel to the
  carrier the pool is not riding, and compares carried bytes before deciding.
  A confirmed move drains the tunnel its evidence convicted — the least-loaded
  one only when that tunnel cannot drain — so the degrading carrier is the one
  that leaves, not whichever member happened to be idle. Still opt-in
  (`MOLEHILL_TUNNEL_CARRIER_RULE=1`), because the wiring run measured its
  trigger as rate-dependent; a probe whose window carried nothing is held
  rather than judged.

- **The bench model's verdicts are statistics, not a silent heuristic.** An
  exact sign test with its p-value beside the level the run's own length can
  test at, a bootstrap confidence interval over the paired difference, and
  **pre-registered** primary endpoints (`--primary`) so choosing the winner
  after seeing the numbers changes the file's identity. A cell that lost more
  than half its rounds is refused outright; a verdict that flips when one round
  is dropped is marked FRAGILE.

- **A path condition that polices UDP instead of refusing it**
  (`--condition udp_throttled`), **a `loss1_deep` condition** that separates a
  carrier's loss recovery from the shaper's own drops, and **a peer arm's tool
  version recorded beside its numbers** (`peer_versions`).

- **The gate chain classifies bench-only changes** (`benches/scripts/**`): the
  scripts are runtime tooling, never compiled, so the fast gate skips the cargo
  gates for them and pre-push skips the heavy ones. CI keeps the full chain —
  it is a latency split, never a coverage split.

### Fixed

- **Transparent (L3) bulk throughput: the device's own segmentation offload is
  now taken.** The TUN device is attached with `IFF_VNET_HDR` and declares
  `TUNSETOFFLOAD` (TCP and UDP, IPv4 and IPv6), so the kernel hands the reader
  GSO super-frames — one up-to-64 KiB read per ~44 MTU-sized packets instead
  of one read per packet. Measured on this host (kernel 6.12, a routed
  forward path): without the declaration a bulk TCP flow arrived as 576 071
  reads of 1 500 bytes; with it, as 59 160 reads averaging 65 212 bytes
  (`gso_type = TCPV4`) for the same 3.85 GB. Every read, routing lookup,
  batch hand-over, carrier write and ACK now covers a super-frame instead of
  a single packet, which is the packing the multiplexed path gets for free
  from the kernel's TCP stack. The frame travels the lane whole (10-byte
  virtio-net header included — a `NEEDS_CSUM` frame only checksums with its
  header present), so the transparent wire framing's length prefix moves from
  `u16` to `u32`; no two releases share a wire, and v5 is still untagged, so
  both ends upgrade together as always.

- **The `embedded`, `noise` and `transparent` feature combinations compile
  again** (the `NoiseConfig` re-export was gated on two stacked cfg
  attributes), and **the tunnel byte counters no longer take a process-wide
  lock on the IO path**.

- **KCP: a refused datagram is held, not dropped** (the pacer's denial, a
  partial `sendmmsg` and `EAGAIN` no longer wait a round trip for the ARQ), **a
  retransmission timeout clears the round trip it is timing**, **a session is
  no longer declared dead for being slow** (the reference's twenty-retransmit
  rule cannot tell a gone peer from a slow one), **a session no longer
  throttles itself for being busy** (its pacer read a queued keepalive PONG as
  congestion), and **a control frame sharing a datagram batch with payload is
  no longer fed to the ARQ and dropped**.

- **A tunnel pool's repair follows the endpoint's carrier preference**, and **a
  deliberate carrier switch is no longer undone by a reachability re-probe**.

- **Transparent lanes: a handover completes** (a peer's drain waited for the
  placement table to forget a flow — a minute — rather than for the lane to go
  quiet), **a retired or lost lane no longer leaves the peer writing into a
  channel that carries nothing** (a KCP session has no close handshake), **a
  forced carrier now stops the lane policy** instead of draining a lane for a
  switch that cannot happen, and **carrier reports are matched to their claim**
  before the lane id is consulted.

- **The transparent (L3) code compiles for musl**, so the static release
  binaries — and the container image built from them — carry L3 services: the
  TUN attach passed `TUNSETIFF` typed for glibc's `ioctl` signature, which
  musl's `c_int` request parameter refuses. The CI musl job and `just container`
  now name the whole default feature set, so the image a reader builds locally
  is the image the release publishes.

- **Dependencies refreshed ahead of the release**: `chacha20` moves off its
  yanked 0.10.1 to 0.10.2 (cargo audit's last allowed warning), and `libc`,
  `sha2`, `tokio`, `toml` take their patch releases. The `tokio` patch
  deprecates `AsyncFd::new` (an I/O-safety hole), so the TUN fd registers
  through `AsyncFd::register` instead — same semantics, with the ownership
  argument the safe path could not state.

## [0.10.0] - 2026-10-01

### Changed

- **Data-channel striping works, and a group's channels land on distinct
  tunnels by construction.** `[server.data]` `stripe_count > 1` spreads every
  visitor connection over that many data channels (a stripe group) on the
  elastic tunnel pool: the gather asks the client for one channel per stripe —
  a registration opens none itself, so a gather that merely waited for channels
  nobody was told to open timed out — and re-requests only the stripes still
  missing when a budget expires. The gather now **names the group** before its
  channels are opened (`CreateDataChannelForStripe`: service, group, stripe
  index and count), so the
  client knows which opens belong together: it grows the pool to the group's
  own count first (bounded by `max_tunnels`) and reserves one tunnel per stripe,
  falling back to sharing when the pool cannot grow that far — a group that
  cannot spread still works, exactly as before. Until this the K requests were
  indistinguishable from K unrelated visitors, and a cold pool — the elastic
  pool's default state is *zero* tunnels — put the whole group on one tunnel.
  `tests/integration_test.rs::striped_data_channels` now also asserts the
  client's pool reached its four stripes, and
  `tests/session_test.rs::a_striped_gather_names_its_group_on_every_request`
  pins the request vocabulary against a hand-written peer.

- **The tunnel pool can be shared and is elastic.** Three new client settings
  decide what a pool is, how large it may get and how long it lives; the
  shipped defaults keep today's shape. `[client.data].shared_pool` (default `false`)
  serves every service of a control session from **one** tunnel pool per
  carrier instead of one pool per service — the streams name their service on
  the wire already, so nothing else changes, and a session with several
  services pays for one set of tunnels instead of one set per service.
  `[client.data].idle_timeout` (default 60 s) is how long a pool with no
  streams, no pending opens and no pinned UDP peers must stay idle before it
  gives one tunnel back, and `[client.data.tcp|kcp].max_tunnels` (default 4,
  validated `>= 1`) is the cap it may grow to. Growth is the client's own
  decision — an open that would queue, a pool at 12 % of a tunnel's stream
  capacity, or a UDP service whose configured workers need more tunnels —
  and shrink is
  deliberately conservative: a tunnel carrying a live UDP peer is never
  removed, so a stateful UDP session keeps the source port its service sees.
  Two opt-in switches make the policy measurable rather than asserted:
  `MOLEHILL_POOL_STATS=1` prints one line per live pool per second (size,
  per-tunnel streams/pending/pinned, and the reason for each size change) and
  `MOLEHILL_PLACEMENT_STATS=1` aggregates each second's placements and their
  open latency. The server's `MOLEHILL_UDP_STATS=1` line now carries the
  affinity table's size, its evictions and each worker's pinned peers. See
  `docs/internals.md`, "The tunnel pool".


- **BREAKING (configuration)**: the pool has no initial size any more, so the
  keys that described one are gone — **`[client.data].default_count`, a
  service's `count`, a service's `pool_size` and a service's
  `heartbeat_timeout`, plus `[server].max_pool_size`**. A config that still
  carries one is refused before the start, naming every key and its
  replacement. What to write instead
  (the full table is in `docs/configuration.md`, "Migrating to 0.10"):
  per-service `udp_workers` (default 2) replaces the UDP `pool_size`; a TCP
  service's channels are opened on demand, one per visitor; the heartbeat
  timeout is no longer per service because one session carries one timer; and
  the server's valve is `[server.data].max_tunnels_per_client` (default 0 =
  unlimited). UDP-only
  keys on a TCP service (`udp_buffer_size`, `udp_idle_timeout`,
  `udp_send_queue_size`, `udp_forwarder_ipv6`, `udp_workers`) are **errors**
  now instead of being accepted and silently ignored, which is the defect this
  closes. See `docs/configuration.md` for every key's meaning.

- **The tunnel pool starts cold, and the first visitor pays for it.** With no
  initial size to configure, a service's pool is empty until something needs a
  tunnel: that first open grows the pool synchronously, so the first visitor
  after an idle period waits for one tunnel setup before its bytes move —
  2.0-3.2 ms on loopback (the M2a measurement). Nothing else changes: every
  later visitor finds a warm tunnel, the pool still grows on demand up to
  `max_tunnels`, and an idle pool still gives tunnels back after
  `idle_timeout` (never below one). A client with many rarely used services
  pays the setup per service on first use instead of holding a tunnel for each
  one for its whole lifetime.

- **BREAKING (protocol v4)**: the client speaks protocol v4 and the server
  serves v4 only, so **upgrade both ends together** — there is no compatibility
  window in either direction: a v0.9.0 server cannot serve a v0.10.0 client,
  and a v0.10.0 server refuses a v0.9.0 client's hello. Each side refuses the
  other's dialect on the connection it happens on and sends nothing back, the
  side that refused names the version it expected, and the client stops instead
  of retrying into the void. Both directions are pinned against the released
  v0.9.0 binary by `just interop`; the migration note is in
  `docs/configuration.md`, "Upgrading to 0.10 (protocol v4)". What the dialect
  buys: one
  control session per endpoint carries *every* service that dials it, each
  service proving its own credential, so a service the server refuses — a port
  outside `allow_ports`, a token that is not the server's — is rejected on its
  own instead of taking the connection and its siblings down with it, and a
  service whose listener died is re-registered on the same session. The
  heartbeat timeout is no longer a 40 s value the client guesses with: the
  server declares its cadence in the session ack, the client derives
  `max(10 s, 2 × interval + 5 s)` from it, and a configured
  `client.control.default_heartbeat_timeout` below that floor is refused the
  moment the session establishes — with both numbers in the message, and
  without retrying — rather than timing out a healthy server. (It cannot be
  checked earlier: the cadence is the server's to declare.) Existing
  configurations keep working unchanged; leaving that key unset now means
  "derive from the server", and `0` still disables the check. See
  `docs/configuration.md`, "Upgrading to 0.10 (protocol v4)", and
  `docs/internals.md`.

- **The log has a level contract, and a healthy run is quiet.** `ERROR` now
  means a human has to act, `WARN` something the tool handled and is worth one
  line, `INFO` lifecycle, and `DEBUG` one connection's business — so a visitor
  whose local service refused the connection is a `DEBUG` line, not the `WARN`
  it used to be, and a client retrying (started before its server, wrong token)
  is reported once and then at `DEBUG`. Sixteen `Failed to run the data
  channel: early eof` lines from a shutdown that went perfectly are gone; a
  client that starts before its server no longer prints a page of connection
  refusals. `tests/log_budget_test.rs` drives the real binary and fails if a
  healthy run emits a single `WARN` or `ERROR`, or repeats one message shape
  more than three times — the guarantee is measured, not intended. Details and
  the per-level table: `docs/configuration.md`, "What each level means".

- **The benchmark gate now judges what it says it judges.** `just bench-gate`
  compares a run against the previous release only when the two are comparable
  (the runs record their host, and a number from another host is context, not a
  baseline — the rule was documented but not enforced); the fd/RSS drift limits
  are applied to the `soak` leak axis they are calibrated for instead of to
  every test type; the interactive error-rate limit compares percentage points
  rather than a ratio, which had turned a 0.03pp wobble into a "+13%" failure;
  and a reference peer's swing is reported with its numbers instead of blocking
  this release. Anyone reading a `bench-gate` verdict, or reproducing one, is
  affected; the reasoning each fix rests on is in HANDOFF.md.
- **The gate checks the bulk spine per stage, not per run.** `just bench-gate`
  used to ask only that a stage-scheduled run carry *some* throughput samples
  somewhere; a stage whose bulk probe never connected reported "complete"
  because the other stages had plenty. Completeness now counts each stage's
  intervals inside its own window against a floor of one per 30 s (minimum
  one), and reports the recorded reason for a stage that carried none. The
  clean-tree verdict in a results file is fixed in the same pass: the pathspec
  that excludes the run's own output from `git status` never matched, so every
  artifact recorded `tree_clean: false` whatever the tree looked like — a field
  that had quietly stopped meaning anything.
- **The host key is now stable, so the comparison half of the gate can run.**
  Results carried the container hostname as the host identity, which changes on
  every container restart while the hardware does not — so two runs on the same
  machine were *refused* as different hosts, and every stored baseline was from
  a differently-named container. Every run now records `host_id` (machine-id +
  CPU model + core count, hashed) beside the hostname, and the gate compares
  that; files that predate the field fall back to the hostname and the gate
  says which key it used. Per-stage comparisons are also matched by
  **occurrence** rather than by name, so the return-to-`clean` stage — the
  recovery axis — is judged against the baseline's *return* stage instead of
  against its fresh start.

- **BREAKING (protocol): v3 is no longer served.** A v0.10.0 server refuses a
  client that still speaks protocol v3 — the connection it happens on is
  closed with no answer, exactly the way a *newer* client against an older
  server has always been refused — and the server keeps its listener. The v3
  path (one service per control connection, a registration carrying a
  requested channel count) is gone with it, together with the two-key service
  registry that indexed it. Both ends of a molehill deployment are the same
  binary, so a wire break is a fact to announce rather than a state to serve:
  upgrade both ends together, in either order, and the refused connection
  names the version it expected. The interop matrix's new-server/old-client
  case now pins the refusal, and
  `tests/integration_test.rs::a_v3_hello_is_refused_on_its_own_connection`
  pins it on this tree without the old binary.

- **BREAKING (configuration): a removed key no longer starts.** The keys the
  0.10 configuration surface removed — `[client.data].default_count`, a
  service's `count`, `pool_size` and `heartbeat_timeout`,
  `[server].max_pool_size`, a service's `health_check` — were stripped with
  a warning for one release. They are refused now, in one message naming
  every key found and what to write instead, because a key that secretes a
  compatibility path for one release is a key that never gets removed. The
  upgrade instruction in `docs/configuration.md`, "Migrating to 0.10" is the
  - **The Soak method was re-derived: the path is shaped once, the cells say how
  they were measured, and the release artifact carries the load axis.** Four
  changes to what a published benchmark number means, each with its A/B in
  HANDOFF.md ("Shaping scope, the rate cells, and the shaped-cell rule"):

  *The stage classes apply to the visitor's leg only.* Until now one HTB class
  shaped both the visitor leg and the tool's backend leg, so every injected
  delay was paid twice (a `rtt100` stage's interactive floor read 802 ms) and a
  `rate100` class carried 100 Mbit *in total* — around 42 % of nominal end to
  end on every arm. Measured on one binary, one method, only the scope changed:
  floors halve (802 -> 401 ms, 162 -> 82 ms), the rate classes read 91-100 % of
  nominal, the worst stage transition drops from 25-28 s to 7 s, and a saturated
  20 Mbit link's real queueing becomes visible (p99 7.4-8.3 s against the 2.0-3.8
  s the old scope hid by halving the offered load). `SOAK_SHAPE_LEGS=both`
  reproduces the old scope; the value used is in `meta.shape_legs` and in the
  gate's method keys, so runs across the change are refused, not compared.

  *A stage's bulk cell is the load over its whole window, and the cell names the
  side that measured it.* The peak interval was a property of the shaper's
  schedule; the reading is now span-weighted over the stage, and on a rate class
  — where the client's socket buffer defeats the sender's accounting by
  construction — it is the receiver's own window, marked `*` in the tables. A
  rate stage whose dial produced no receiver summary carries no reading and says
  why (`rate20`, whose client is still blocked 30 s past the boundary, is such a
  cell) instead of publishing the defeated side's zero.

  *A shaped stage's interactive cell is reported as context, not judged.* Three
  runs of one unchanged method move a shaped p99 cell by 5-24 % against the 25 %
  limit the gate applies per stage, so the gate now fails only a blow-up (3x)
  there and the README marks those columns and picks no winner in them.

  *The host key is a measurement as well as a name.* Every run records
  `host_calibration` (SHA-256 over a fixed 192 MiB buffer, median of three,
  1-2 % repeatable), and the gate refuses to compare two runs whose calibrations
  differ by more than 25 % — closing the hole that on a host without
  `/etc/machine-id` the identity key is only `cpu_model | nproc`.

- **The rate-shaped cells are measured with a bounded sender.** A rate shaper
  made the bulk client's socket buffer absorb the whole stage: its measured
  intervals then read zero bytes while the path kept carrying them, `rate20`
  never produced a summary at all, and the number it left was not merely
  unreadable but wrong — 0.0334 Gbit/s on a 20 Mbit path, 70 % above nominal,
  because the transfer outlived the stage it was measured in. The client's
  window on a **rate** class is now bounded (`SOAK_RATE_SOCKET_WINDOW`, default
  `256K`; `off` reproduces a run measured before it): the zero-byte share falls
  from 72-79 % to 13-14 %, `rate20` reads 0.0196 (98 % of nominal) and
  `rate100` 0.1000 against 0.0935-0.1081. The reading rule follows the
  measurement rather than the class, so a cell whose sender can speak is read
  from the sender again, and the receiver's window is left for the cells that
  still need it. `just bench-compare` also reports one verdict per metric
  now (throughput *and* interactive p99) instead of choosing one for the run —
  which is how the two A/Bs below were read.

- **The pool-size and shared-pool questions are answered.** Measured
  interleaved, one binary, matched load: raising `max_tunnels` from 4 to 8 does
  not help a mixed workload (at 15 or more streams the shipped cap wins all six
  steps on interactive p99, by 42-61 %), and a **shared** pool
  (`[client.data].shared_pool = true`) costs interactive latency against the
  shipped per-service default at nineteen of twenty steps (median p99 8.15 ms
  against 5.00) while the two are indistinguishable on throughput. The defaults
  do not change; the numbers behind them are in HANDOFF.md.

- **UDP's capacity ceiling is documented and measured.** A UDP service's
  datagram throughput is bounded **per pool**, not per worker: measured on one
  host, `udp_workers` at 1, 2 and 4 carried 1.14, 1.00 and 0.98 Gbit/s of
  1400-byte datagrams, unchanged by 16 or 64 visitors, and datagrams beyond it
  are dropped (the design's deliberate choice over head-of-line blocking other
  visitors, counted under `MOLEHILL_UDP_STATS` as `queue_full`). The
  configuration page says so beside the knob, and the measurement also settles
  the milestone row that asked for a shortest-queue assignment rule: there is no
  imbalance to correct (visitors spread evenly in every configuration, and the
  drop equals the excess over the ceiling to within 0.07 %).

- **A configuration that cannot serve is refused out loud.** The instance was
  spawned and its result only looked at when a later configuration change
  arrived, so a failure at startup left the process alive, silent and serving
  nothing — measured with the control port already held by another process:
  four `INFO` lines, "Running as a server" among them, an empty log afterwards
  and no listener. The failure now ends the process with the cause and a
  non-zero exit (`the instance stopped: Failed to listen at
  \`server.control.bind_addr\`: Address already in use`). A failure that arrives
  with a reload is reported the same way.

- **The comparability key measures the path, not just the CPU.** Every run
  records two tool-free calibrations now: the existing CPU workload (state) and
  a loopback-path probe (512 MiB through one socket pair, median of five,
  pinned to one CPU *in a child process of its own*, Gbit/s). They answer different questions — two container
  instances of one `host_id` measured 25-39 % apart on the clean cells of the
  two arms that reach the loopback ceiling while the CPU probe read 1.7 % apart
  — so a comparison is refused when either moves (the path within 15 %), and a
  file that predates a probe is reported as unverifiable for it rather than read
  as agreement. Unpinned, the probe read *bimodally* across processes (29.4-29.7
  against 34.2-34.4 Gbit/s on an idle host), which no tolerance can carry;
  pinned it repeats to ~1.5 % and drops ~5 % under four busy loops.

- **The release sweep publishes the load axis too.** `--test` takes a comma
  list and the ritual runs `--test=rrul,capacity`, so
  `results-soak-vX.Y.Z.json` carries "how many bulk streams it sustains before
  the SLO breaks" beside the staged schedule, measured on the same host at the
  same revision. The two are separate instruments and are never cross-checked.
  See `docs/release.md`, "Benchmarks", and `docs/benchmarks.md`, "Test types".

### Removed

- **`health_check` (the per-service health probe) is gone, and a service is no
  longer withdrawn from the server when its local backend goes down.** This is
  the transparent-visibility model: registration is the only thing that decides
  whether a service is visible, so a dead backend is a failed request for the
  one visitor who asked (connection closed or reset, like any reverse proxy in
  front of a dead upstream) instead of a service that silently disappears for
  everyone. The old behaviour could not tell "the backend is down" from "the
  process that accepts connections is up but broken", and its deregister/
  re-register cycle was itself a source of control-plane churn; the cause of a
  failed request now goes to the client's log, where an operator can see it.
  Operationally nothing needs to be done to recover a backend: it is enough to
  start it, and the service that was never deregistered forwards again. A config
  that still carries `health_check` is refused, in the one message that names
  every removed key and what to write instead (see "BREAKING
  (configuration)" above). See `docs/configuration.md`, "A local service
  that is down".

### Fixed

- **One visitor's unanswerable channel request no longer parks the whole
  service.** The server's accept loop paired visitors one at a time, so a
  request the client could not answer — a pool at its placement ceiling, which
  the client reports to nobody — held the accept loop for the visitor's whole
  25-second budget, every visitor behind it queued unanswered, and the k-th
  one was shed a full budget after the first. Pairing is per visitor now, with
  the number of pairings in flight bounded (128): a shed visitor costs that
  visitor and the service keeps accepting and forwarding. A stripe group's
  gather stays atomic (all-or-none under a lock), and a data-channel open the
  pool refuses is reported once per process on the client — INFO the first
  time, then DEBUG — so an out-of-capacity pool is visible instead of a stream
  of indistinguishable per-connection failures. Pinned by
  `one_unanswerable_visitor_does_not_park_the_service`, which fails with the
  serial loop (the second visitor shed 49 s after the first); it also caught a
  latent test defect — a read whose result was never checked, so a shed
  visitor's closed socket read as four zero bytes of "garbage".

- **A burst of new streams no longer stacks on one tunnel.** Growth used to be
  sampled only on the pool's 50 ms maintenance tick, so a burst that opened its
  streams back to back — a 20-stream `iperf3` bulk test — finished placing every
  one of them on the same tunnel before the first tick could see it, and that
  tunnel's interactive and control streams then queued behind the bulk. An open
  whose chosen tunnel is already at the growth threshold now grows first and
  places second, so the burst spreads over the tunnels it will use. The in-path
  growth skips itself when growing is wrong (a growth in flight, a refused
  growth holding the pool back, the pool at `max_tunnels`, a cold pool), and the
  maintenance tick keeps its role. Pinned by a test that fails with the whole
  burst on one tunnel when the in-path growth is removed.

- **A KCP data channel on an IPv6 path no longer fragments either.** The
  path-MTU clamp shipped in v0.9.0 read the kernel's MTU through `IP_MTU`, which
  answers for IPv4 only, so an IPv6 KCP session kept its 1400-byte datagram and
  the kernel split it on any smaller path — the same failure the v4 fix removed,
  where one lost fragment costs the whole datagram. The probe now asks
  `IPV6_MTU` for an IPv6 peer too (declared in-crate on top of `nix`'s socket
  option macros, so the crate still adds no `unsafe`), and the session shrinks to
  the path minus the 40-byte IPv6 header and the UDP header. The arithmetic and
  the shrink-only contract are unchanged.

- **A graceful server shutdown now ends the connections it was serving.** The
  listeners stopped, but a live control session — and every service listener it
  had bound, and every multiplex tunnel it owned — kept running until the
  process exited; the lazily-bound KCP listener was not stopped either, so its
  UDP port stayed bound for the life of the process. On a restart the old
  session could therefore keep answering on the ports the new server was about
  to bind (most visibly in a deployment that restarts in place), a restarted
  server could not bind a KCP port its predecessor still held, and a public
  port stayed held for as long as the shutdown took. Dropping the registrations
  ends each session, its services and its tunnels together, and the KCP
  listener is signalled with the same shutdown; the client sees the closed
  control channel and reconnects, which is what a restart is supposed to look
  like from its side.

- **A client that reconnects starts with fresh tunnel pools.** The pools used
  to survive a reconnect, but their tunnels carried the *previous* session's
  nonce: the new server refuses them as stale, so every open on a reused pool
  failed and the pool's own growth was refused too — forwarding stayed down
  until something else rebuilt the session. The pools are dropped with the
  connection now (the reconnect path re-registers and re-activates every
  service, each of which builds the pool it needs).

- **One stream past a tunnel's cap no longer takes the tunnel down.** A
  multiplex tunnel carries at most 64 concurrent streams, and the 65th used to
  be answered with a protocol error that terminated the whole connection: a
  burst that crossed the cap destroyed every service sharing that tunnel —
  every visitor on it failed at once — and the pool rebuilt from nothing. The
  one stream is refused now (the engine queues a reset for it, at `ERROR` once
  and then quietly) while the tunnel keeps serving the streams it already had.
  The refusal is a failure for the visitor that arrived at the wrong moment and
  nothing for anyone else. The placement ceiling — 56 of those 64 streams —
  keeps the case rare; this is what makes it survivable when it happens.

- **A service can no longer be parked for good by one unanswerable request.**
  The visitor accept loop pairs one connection at a time: it takes a visitor,
  asks the client for a data channel, waits, forwards, and only then accepts
  the next one. That wait had no bound, and a request the client cannot answer
  never comes back at all — a pool at its placement ceiling refuses the open
  and reports the refusal to nobody. One such visitor therefore stopped the
  service from accepting anything, permanently, even after every stream had
  been released and the pool was empty. It is reproducible without a
  benchmark: saturate a pool, drain it completely, then connect — the fresh
  visitor hung. The wait is a budget now (5 s) that asks again on expiry,
  because capacity usually comes back and at most one visitor is waiting, and
  only a visitor the client refuses five times in a row is dropped.

- **The pool grows before it has to refuse.** Growth needed 80 % of a tunnel's
  stream capacity — 51 of 64 — which a workload has to be shaped deliberately
  to reach: the benchmark's own peak is 20-21 concurrent streams per service,
  so the pool stayed at a single tunnel and everything queued behind it. It
  grows at 12 % instead, once a tunnel carries seven streams, which is where
  head-of-line blocking starts to show in the interactive stream.

- **A forwarded connection that moves nothing in either direction is closed.**
  A visitor whose stream wedged — the path recovered, the connection never did
  — held that stream for the life of the session, because nothing released it,
  and the pool had one less place to put a working visitor. A forward that
  moves no bytes either way for 300 s is closed now, which releases the stream.

- **The multiplex receive window is 32 MiB, not 64.** At 64 MiB a saturating
  bulk transfer starved the engine's own window accounting, so `iperf3` ended
  a completed transfer with `error - idle timeout for receiving data` and exit
  1 — a finished measurement reported as a failed one. The boundary is
  measured: 8, 16 and 32 MiB all finish with exit 0 on the same path, 64 MiB
  does not, and the smaller window costs no throughput.

- **A stalled tunnel writer is woken again.** A stream's reader and writer
  both park on the connection's per-stream command channel, and both stored
  their waker in the same slot. A reader that parked last — queueing a window
  update, which is what returns send credit to the other side — erased the
  writer's waker, so the credit that came back afterwards woke nobody: the
  stream's send direction slept until some unrelated resize happened to
  notify, and every visitor on that tunnel stalled for the rest of the
  session. The reader now parks in its own slot and the connection wakes both
  when a command leaves the channel (`src/mux/connection.rs`,
  `a_readers_channel_park_keeps_the_writers_waker` pins the slot discipline;
  the stripe livelock it produced is recorded in HANDOFF.md).

- **A tunnel whose connection died leaves the client's pool.** The pool had
  exactly one removal path — the idle shrink — and it requires the *whole*
  pool to be quiet, so a single stream that outlived its connection kept the
  dead tunnel, and its slot against `max_tunnels`, placeable for the rest of
  the session: every later open that landed on it failed with `Closed` while
  the pool kept reporting capacity. The pool now reaps a tunnel whose driver
  has ended on the next maintenance tick, without any idle/warm/cooldown gate,
  and dials a replacement when the dead tunnel was carrying something
  (`ShrinkReason::Dead`; `a_dead_tunnel_is_reaped_and_replaced` fails without
  the reap).
- **A window update or a stream close no longer queues behind bulk data.** A
  tunnel's frames all left through one FIFO, so the bodyless bookkeeping that
  the peer needs to make progress — the credit a window update grants, the FIN
  that ends a stream — sat behind however much payload the other streams had
  queued. Those frames now leave through a priority queue ahead of any data
  frame, the receiver scan round-robins instead of always serving the
  lowest-numbered ready stream, and the queue is bounded in bytes so one
  tunnel cannot hold an unbounded amount of payload ahead of a socket that is
  not draining (`src/mux/connection.rs`; the ordering, the FIFO discipline of
  payload and the bound are unit-tested).
- **A visitor whose data channel dies before the forward command is
  re-paired, not dropped.** The client dials the local service only *after* it
  receives `StartForwardTcp` on the channel, so a channel whose backend leg is
  already gone fails in exactly that window — and the server used to drop the
  visitor on the spot, closing its socket. Measured on the
  `rate100:120,rate20:120` reproducer: an iperf3 control connection paired with
  such a channel died as `control socket has closed unexpectedly`, and because
  every later dial of the stage inherited the failure the bulk spine recorded
  nothing at all. The visitor now asks for another channel, under the same
  `PAIR_ATTEMPTS` allowance a *missing* channel gets
  (`src/core/server.rs::serve_tcp_visitor`).
- **The Soak schedule drains a stage before reshaping the next one.** The
  method's `rate20` cell published "spine produced no intervals" for every
  tool, and the cause was in the harness: a stage boundary killed the bulk
  client and immediately changed the qdisc, so the old stage's kernel-side
  drain and FIN retransmissions shared the new, slower queue with the next
  stage's handshake. Measured with no tool in the path at all, a fresh connect
  timed out after 10.5 s and the next round trip took 3.5-6.7 s. The harness
  now waits at the *old* shaper until the netem queue is empty and the
  throughput port has no established connection (bounded by
  `SOAK_DRAIN_BUDGET`; both halves of that predicate were later widened, see
  the two bullets below), restarts the single-test `iperf3` backend
  before every stage's bulk attempt, and records the client's own failure text
  instead of a bare exit code. See `docs/benchmarks.md`, "The stage schedule".

- **The Soak drain reads the queue it claims to drain.** That wait had a hole
  in it: `tc` renders a `backlog` with a unit suffix (`b`, `Kb`, `Mb`, `Gb`)
  and the drain's pattern accepted only the bare `b`, so any queue large enough
  to print as `Kb` — which is every backlog at a rate-shaped transition — was
  read as *no qdisc at all*, and the drain returned without waiting for
  anything. It was a silent no-op at exactly the transitions whose queued bulk
  it exists to absorb, which is where every empty bulk cell of this cycle's
  sweeps was (`molehill`'s `rate20`, `nps`'s `jitter`): reproduced
  deterministically on the `rate100:20,rate20:20` transition, 3 of 3 runs dead
  before the change and 3 of 3 carrying their spine after it, with the suffix
  scale (KiB) checked against `tc -s -j` on the same instant. The drain and the
  transition now also record what they left behind, per stage
  (`drain_s`, `drain_expired`, `drain_final_backlog`, `drain_busy_sockets`,
  `spine_sockets`, `backend_restart`, `spine_attempts`,
  `spine_first_interval_s`), so a stage that starts on a busy path says so
  rather than leaving it to be guessed. No schedule, port set, load fraction or
  SLO changed. See `docs/benchmarks.md`, "The stage schedule".

- **A stage transition ends when the path is quiet, not when a timer runs
  out, and the bulk spine is redialed if it has to be.** Three things were
  wrong with the wait between stages, and all three are fixed together because
  they are one behaviour:

  *The wait could not be satisfied.* Its predicate was "the netem queue is
  exactly empty **and** the throughput port has no established connection", and
  neither half was decidable: the interactive, churn and UDP probes share the
  tool's class and leave ~1.2 KB queued permanently (measured with a 400 s
  budget — the queue settled at 1.2 KB and never reached zero), and
  `established` alone reads **0** from ~t+20 s while the killed client's
  `FIN-WAIT-1` sockets are still retransmitting megabytes. So the wait could
  only ever end by expiring, which made every transition timer-driven: whether
  the next stage's dial survived depended on whether the clock happened to
  allow enough time. It now waits for a queue *tolerance* (no more than one
  `lo` frame, 64 KiB) **and** for no socket in a state that can still send —
  `ESTAB`, `FIN-WAIT-1`, `CLOSE-WAIT`, `SYN-SENT`, `SYN-RECV`, and not the
  teardown states, which linger for minutes carrying nothing.

  *`SOAK_DRAIN_BUDGET` is a safety net, not the mechanism*, sized above the
  measured worst case (180 s against ~159 s: that is how long a `rate20`
  stage's killed 20-stream client takes to retransmit what its kernel holds at
  that stage's own 20 Mbit/s). A net that fires is recorded per stage, and both
  the tolerance and the state set travel in `meta`.

  *The spine is dialed at `SOAK_SPINE_RETRY_S` seconds into the stage* (default
  `0,25,50,80`) and stops at the first dial that carries intervals; a dial that
  has carried nothing is abandoned at the next offset, so a stuck one cannot
  eat the retry it exists to leave room for. A healthy stage never notices —
  its first dial runs the stage out — and a recovered stage is visible rather
  than silent: `spine_attempts` counts the dials and `spine_first_interval_s`
  records when bulk started.

  The result is a measurement whose start state is controlled rather than
  fitted: in the release sweep every one of the 32 tool-stages dialed on its
  first attempt, and the transitions cost less than the fixed budget they
  replaced (197 s per tool in total, against 840 s of budget expiry). See
  `docs/benchmarks.md`, "The stage schedule".

- **`just bench-gate` compares the method, and refuses a cell the method
  cannot measure.** Two things the release gate stated too weakly:

  *Comparability was checked as one integer.* `workload_version` is a single
  number for the whole model, and this cycle changed five method keys while it
  stayed `1` — the stage transition, the drain's predicate and budget, the
  spine's retry schedule — so the gate would have called two different
  instruments comparable and printed verdicts from the comparison. It now
  compares the runs' method records (`soak_check.METHOD_KEYS`: the schedule,
  the shaper classes, the load, the SLO, the probe rates and the transition
  settings) and refuses, naming every key that differs **and** every key one
  file does not record at all — an absent key is an instrument that file cannot
  describe, not a default to be assumed. Every blocking reason is reported, not
  just the first, because a baseline can fail more than one and naming only one
  would suggest that clearing it makes the pair comparable.

  *A degenerate cell was still published as a number.* At or over half of a
  stage's bulk intervals reading zero bytes — which is every rate-shaped stage,
  because netem holds each interval's bytes past that interval's own accounting
  window — the peak that remains is not a throughput measurement, and both the
  plot's tables and the README now print that share instead of a figure. The
  per-stage bulk table is generated by `just bench-plot` for the first time, so
  the README's bulk numbers and the tool cannot drift apart.

  *And the run now states its own noise.* The schedule measures `clean` at both
  ends of every timeline, so every run contains a replicate of one condition
  about an hour apart. `just bench-gate` reports that spread per tool — 18.83 to
  20.48 Gbit/s for molehill, 0.4 % for frp — and it is the scale a between-tool
  difference has to clear. It is reported, never judged: variance is data, and
  a threshold on it would be invented. Applied to this release's numbers, the
  clean path reads molehill 18.8-20.5 Gbit/s against rathole's 17.6-18.0:
  ranges that do not overlap, but a gap inside molehill's own replicate spread,
  so this run does not separate them either; frp is 3.1-3.4x behind, and
  molehill's clean latency (7.6-8.4 ms) is an order of magnitude better than
  rathole's (77.4-77.7 ms). See `docs/benchmarks.md`, "Comparability".

- **A `client`-only build compiles again, and so does `client,kcp`.** Two
  `#[cfg]` gates were left behind when the v3 path was deleted, both by
  removing the line *under* an attribute and leaving the attribute to attach
  itself to the next item: `read_register_result` became gated on `server` as
  well as `client`, so a `client`-only build could not find the reader its own
  session loop calls, and `common::owned_write` — which the noise and the KCP
  transports both use on either side — became `server`-gated, so `client,kcp`
  could not compile. CI's feature-powerset job and the `minimal` profile build
  have been red since the v4-only commit for exactly these two; `just powerset`
  (all 251 combinations) and `cargo build --profile minimal
  --no-default-features --features client` both pass now.

- **A datagram over `udp_buffer_size` no longer ends the UDP service on
  Windows.** The contract is that such a datagram arrives truncated to the
  limit, and POSIX does that in the kernel and reports the buffer's length;
  Windows fills the same buffer with the same prefix but reports
  `WSAEMSGSIZE`, and that read error was taken for a dead socket — so one
  oversized datagram ended the service's whole UDP pool, told the client the
  service was no longer exposed, and, on the way back, broke the forwarder that
  read the local service's oversized reply. The server now reads a
  whole-datagram buffer and applies `udp_buffer_size` to what it read, because
  a failed `recv_from` is also where the visitor's address is lost and the
  datagram could then be neither truncated nor routed; the client's connected
  socket reads the error as the full buffer it stands for.
  `udp_buffer_size_bounds_a_datagram_without_breaking_the_channel` pins both
  halves — it is the branch's Windows build job that caught this.

## [0.9.0] - 2026-09-25

> The published benchmark numbers were measured on `710186c`. This release
> differs from it by the platform-build fix CI forced, which is a no-op on the
> measured platform; the reasoning is in HANDOFF.md, "Provenance of the
> published v0.9.0 numbers".

### Changed

- **The benchmark model was replaced: the measurement matrix is retired and
  the Soak model ships in its place** (`benches/scripts/soak/`). A *cell* —
  one average per tool per network condition, cold-started per cell and
  reported as a median over reps — is replaced by a *workload over time*:
  every tool is driven through one identical workload (an interactive
  stream, N bulk streams, C short connections per second, a UDP session)
  while the path follows a scripted stage schedule that is changed in place,
  so the tool's session is never rebuilt and adaptation/recovery is part of
  the measurement. Test types: `capacity` (ramp the load until the
  interactive stream breaks the SLO), `rrul` (saturate and watch the
  interactive stream's RTT distribution over time), `soak` (the drift/leak
  axis), `cost` (CPU-seconds per carried Gbit at a fixed operating point)
  and `screen` (a fast development A/B, the two builds interleaved inside
  every load step with a sequential decision). Everything measured is
  externally observable, so the peers (frp, rathole, nps) are driven by the
  same workload and charted in the same panels; tools in a batch never share
  a shaper (one HTB class plus independent netem each) and the interactive
  probes run in their own processes so the harness is never inside the
  measured path. The retired matrix's runner, charts, gate and results
  (`benches/scripts/bench/`, `assets/benchmark-*.png`,
  `results-v*.json`) are removed; its numbers remain in git history and in
  the v0.8.x release notes and are never a regression signal against this
  model. Recipes: `just bench` / `bench-plot` / `bench-gate` / `bench-peers`;
  the release review now requires `results-soak-vX.Y.Z.json` and
  `assets/soak-vX.Y.Z.png`.

> **Measurement note.** Several A/B figures quoted below were first taken
> with the benchmark harness's broken `--ab` mode, which spawned the default
> binary on both sides of an interleave and therefore compared one binary
> against itself (fixed in `064c55a`; post-mortem in HANDOFF.md, "The `--ab`
> harness bug"). Those figures are withdrawn; the ones that stand were
> re-taken with the fixed harness and say so in their entry. A/Bs taken as
> two separate runs (the noise-stream pairs, the KCP experiments) and the
> in-process probes (µs, allocations, faults) were never affected. The
> branch-vs-`main` cumulative comparison and the v0.9.0 release matrix were
> run entirely with the fixed harness.

### Fixed

- **The KCP carrier builds on macOS and Windows again.** Its send batching
  (a reusable staging buffer plus one span per datagram) lived entirely inside
  the Linux-only `recvmmsg`/`sendmmsg` module, while the batch *shape* is what
  both the Linux and the non-Linux send arms consume — so the non-Linux arm
  referred to types that did not exist there and four CI targets failed to
  compile. The portable half now lives in `transport::dgram`, the Linux module
  keeps only the syscall machinery, and the non-Linux path (reassemble a split
  datagram, one `send_to` each) is what it always was.

- **A KCP data channel no longer fragments on a path smaller than its
  datagram.** UDP does not negotiate a path MTU: Linux fragments an oversized
  datagram by default, so on a 1280-byte path every 1400-byte KCP datagram
  became two fragments and one lost fragment cost the whole datagram — enough
  to take the KCP carrier from 0.37 Gbit/s to **zero** on a 1 %-loss path while
  the TCP arms were unaffected. Each session now reads the kernel's path MTU
  and shrinks its datagram to fit (IPv4; shrink-only; re-checked once a second
  because a session outlives the path it started on). The TCP carriers already
  had this from the kernel.

### Added

- **The benchmark can measure cold start** (`--test=reconnect`): how long from
  a client start until every registered service answers, per service, five
  repetitions per build, interleaved when two builds are compared. It is the
  first instrument for a cost every other probe is blind to — they all dial a
  running tool — and it reports ~154 ms on a clean loopback path on this host.

- **The UDP visitor path has drop counters** (`MOLEHILL_UDP_STATS=1`): the
  server's datagram reader distinguishes a full worker queue (the loss the
  design accepts instead of head-of-line blocking every visitor) from "no data
  channel was ready yet" (the registration/reconnect window), counts each, and
  logs both once a second under the same opt-in convention as the KCP and mux
  counters. Routing now returns its outcome instead of only counting, so the
  decision is testable without racing on process-global statics.

- **Noise session resume** (`[transport.noise] resume = true`, default
  off): a reconnect proves possession of the previous session's
  handshake hash with a MAC instead of repeating the handshake's key
  exchanges. The server issues a ticket (sealed with a key derived from
  its Noise static private key) after a full handshake; the client caches
  it and, on the next connect, sends it with a fresh nonce and MAC
  (transport selector `0x02`). Both sides then derive fresh record keys
  from the cached hash plus two nonces (HKDF-SHA256 over
  ChaCha20-Poly1305). Tickets expire after 24 h, a repeated
  `(ticket, nonce)` pair is rejected, and any failure declines cleanly so
  the client falls back to a full handshake. Measured on this host
  (release build, in-process pair over a duplex, the default pattern):
  **442.7 -> 38.5 us per connection pair** — the handshake's key
  exchanges are ~97% of the setup CPU and resume removes them. The
  tradeoff is forward secrecy on resumed sessions (their keys derive
  without a fresh DH), which is why it is opt-in. See docs/transport.md,
  "Noise session resume".
- **Data-channel striping** (`[server.data] stripe_count = K`): a visitor
  connection can be spread over `K` parallel data channels — a *stripe
  group* — instead of one. Each direction numbers its 32 KiB chunks and
  spreads them round-robin over the group; the receiver reassembles by
  sequence number, so the connection behaves like one stream whose ceiling
  and in-flight window are the sum of its channels'. The framing lives on
  the data channel (`StartForwardStripedTcp` command, `[seq][len]` frames,
  `src/stripe.rs`), not on yamux, so the engine's wire format — and 0.8.x
  peer interoperability — is untouched, and channels that do not carry the
  new command are byte-identical to before. Default `1` (off); TCP services
  only. An interleaved A/B against the parent revision with the fixed
  harness (loopback cell, 3 rounds, 8 s tests, both binaries' commit SHAs
  verified) measures **+48.7%** on 1-stream with non-overlapping rep ranges
  (10.73 -> 15.96 Gbit/s), 8-stream inside its spread (+5.1%), and a
  median-only cost side (churn -7.7%, CPU +40.8%, RSS +8.7%, sub-ms
  latency +5%); cpu-per-frame halves. Details and the inertness check at
  K=1: HANDOFF.md, "Stripe A/B (K=4)". See docs/internals.md,
  "Data-channel striping".
- The KCP data path (carrier `kcp`, `kcp` feature) carries opt-in
  attribution counters — the same instrument the mux engine's framing
  counters are for that engine. With `MOLEHILL_KCP_STATS=1` every
  molehill process logs a per-second `kcp-stats` line: datagrams
  in/out, retransmissions, acks and SACK gap notifications sent, pump
  rounds, and coarse per-phase milliseconds split across input, delivery,
  writer drain, wire drain and the ARQ update. Relaxed atomics at the
  existing sites; no wire-format or behaviour effect, default off.

### Changed

- The multiplexing engine (`multiplex` feature) is now maintained in-repo:
  rust-yamux 0.14 was vendored into `src/mux/` — wire-identical with the
  yamux specification, so 0.8.x peers keep interoperating — and the
  `yamux` crate dependency is gone. Vendoring is a move, not a rewrite;
  the deviations are mechanical (logging through `tracing`, `std`
  instead of `web-time`/`static_assertions`, upstream property tests
  dropped, the unused graceful-close subsystem removed). It puts the
  framing path under molehill's own rules and unlocks changes that
  call-site tuning cannot reach. The per-change record of the migration
  (what landed, what was measured and closed) is HANDOFF.md, "What
  landed".
- The mux engine is now tokio-native: it speaks tokio's `AsyncRead` /
  `AsyncWrite` directly instead of the futures-io traits behind a
  tokio-util `Compat` shim, so the `futures` and `tokio-util`
  dependencies are gone. The per-stream command channel is unbounded —
  the yamux send window is the real backpressure (a frame is only queued
  after its bytes consumed window credit), so the queue stays bounded by
  the credit the peer granted. No wire change.
- `poll_read` on a mux stream now delivers buffered bytes before
  attempting the window update (the update needs command-channel
  capacity, the delivery does not), and the connection's poll loop
  drains its queued frames within one poll instead of sleeping with
  frames still queued. Both close deadlock windows the futures-based
  engine did not have: a reader parked on a full command channel while
  holding buffered data starved the peer's sender of credit, and an
  idle writer plus drained receivers plus a quiet socket left the
  connection with no waker at all — the queued frames (window updates
  included) never went out until an unrelated timeout broke the cycle.
  The command channel stays bounded at 10 frames: the depth is pacing,
  not backpressure — an unbounded queue lets writers run whole windows
  ahead, the receiver's buffer grows with them, and the window update
  shrinks with the buffer, throttling the very sender it is meant to
  supply.
- `MultiMap` — the two-key map behind the server's control-channel
  registry — is now plain safe Rust: the second key is stored in both maps
  instead of sharing one heap item between them through raw pointers.
- The per-tunnel mux stream cap is raised from 32 to 64
  (`DEFAULT_MUX_MAX_STREAMS`), doubling the per-client concurrent
  data-channel ceiling at the default `count = 4` (128 -> 256). The
  yamux credit reservation grows from 8 MiB to 16 MiB of the 64 MiB
  connection receive window, leaving 48 MiB (75%) for the window
  auto-tuner; the pairing is guarded by a unit test that fails if the
  reservation ever swallows half the window (the configuration that
  measured a ~30x throughput drop). The per-tunnel data-channel ceiling
  was probed directly on one host with `count = 1`: 15 concurrent
  streams before (the cap minus the service's 16-stream pool and
  iperf3's control stream) versus 47 after, with the 16th and 48th
  opening failing in the respective runs. See HANDOFF.md, "What
  landed".
- `default_split_send_size` is now 32 KiB (the vendored yamux default was
  16 KiB). Re-measured on the fixed engine — the earlier 16 KiB preference
  came from a run polluted by the dead-receiver leak below and its numbers
  are not comparable: the 32 KiB split now measures +45.7% with
  non-overlapping reps on the single-tunnel 8-stream loopback cell and
  +5..9% on the shaped cells, everything else inside the spread.
  Re-measured again 2026-09-22 in the cumulative A/B against `main`
  (fixed-harness `--ab`, 3 rounds): the single-tunnel 8-stream loopback
  cell sits at **+0.3%** with the rounds alternating direction, so the
  +45.7% figure did not reproduce; the default stands on no-regression
  grounds, not as a proven throughput win.
- The Noise record stream (the `noise` transport) is leaner: reads
  accumulate the two-byte length header together with the ciphertext in one
  buffer — one `poll_read` sweep per record instead of a separate header
  read first — and a record that coalesces with its successor in a single
  wake is decrypted from the same buffer without an extra copy. The
  per-record `set_len` dance is gone, and with it the wrapper's `unsafe`
  code. Covered by new unit tests in `src/transport/noise_stream.rs`. An
  A/B against the parent revision on one host (3 reps, 8 s tests) measures
  **+9.0%** on the loopback 1-stream cell and **+8.0%** on the
  loss1_rtt10 8-stream cell — both with non-overlapping rep ranges; the
  remaining cells sit inside the run spread and claim nothing. Details and
  the full table: HANDOFF.md, "Leaner Noise record stream".
- A record whose plaintext fits the caller's read buffer is now decrypted
  **straight into that buffer** instead of being staged in the wrapper and
  copied out: the plaintext length is known from the ciphertext length, so
  tokio's `ReadBuf::initialize_unfilled_to` can size the output region
  exactly (a free slice view for the standard caller, a memset of just
  that region for uninit callers). No unsafe is added. The mux path
  benefits too, because yamux's writer splits a frame into a header write
  and a body write, so the body record aligns 1:1 with the frame reader's
  body ask. The +12.3% first measured on the noise loopback 8-stream cell
  did not reproduce under the fixed harness (that cell reads -7.5% in the
  cumulative A/B, `main` ahead in all three rounds), so no gain is claimed
  for it; the change stands on its mechanism. Details: HANDOFF.md,
  "Direct decrypt into the caller's buffer" and "Final cumulative A/B".
- Connection setup allocates almost nothing now. The handshake runs on
  stack buffers (its messages are bounded by the pattern's tokens, well
  under 300 bytes — the snowstorm original allocated two 64 KiB buffers
  per handshake turn), and the three 64 KiB record buffers come from a
  bounded pool (64 sets, ~12 MiB high-water): freed in one piece they
  exceed the allocator's trim threshold, so without a pool every
  connection re-faults and re-zeroes 48 pages. A counting-allocator +
  getrusage probe (release build) measures pair setup at **232 us, 28
  allocations and 4 KiB, zero minor faults — down from 312 us, 42
  allocations and 900 KiB**. The system-level churn gain first reported
  alongside it (+11.7% connects/s) did not reproduce under the fixed
  harness — the direct-mode loopback churn arm sits at parity in the
  cumulative A/B — so only the in-process setup probes are claimed.
  Details: HANDOFF.md, "Connection-setup allocation".
- Control frames on the mux data path (SYN/ACK/FIN/window update/ping) are
  now staged into one buffer with their 12-byte header and written in a
  single call instead of two. Larger frame bodies keep the two-phase write
  so a 16 KiB payload is never copied twice.
- The KCP data path amortizes its per-segment bookkeeping: the engine's
  outbound datagrams stage in a reusable ~46 KiB buffer and cross the pump
  channel as ONE message per batch (closed at 32 datagrams, the staging
  cap, or the engine's flush boundary — `Kcp::flush` now calls
  `Output::flush`), and the reader side coalesces consecutive segments
  into one channel message per ~16 KiB while the reader keeps up
  (per-segment granularity returns under reader backpressure). Channel
  messages and `Bytes` allocations per segment fall ~32x on the send side
  and ~8-11x on the receive side (measured by the new `blobs_out`
  counter); the wire datagrams, the byte stream and the ARQ semantics are
  unchanged — a pacer denial still drops only the denied datagram. An
  interleaved A/B against the parent revision with the fixed harness
  (3 rounds x 3 reps x 8 s, cells loopback / loss1_rtt10 / rtt100, kcp4
  arm + the loopback mux-off control, both binaries' SHAs verified)
  measures **+6.6%** on loopback 1-stream and **+7.6%** on loopback
  64-stream (both non-overlapping), **+9.3%** on loss1_rtt10 8-stream
  (non-overlapping), CPU -7.2% and cpu/kframe -20.7% (median-only); the
  loopback 8-stream cell's -39% is that cell's documented cold-start
  bimodality (0.4-3.2 Gbit/s modes), not a claim. One open cost: loopback
  RSS +73% median-only against its own parent (the coalesced-blob channel
  residency, bounded at ~32 MiB per session under a full reader stall);
  the cumulative figure against `main` — from the first valid
  branch-vs-main A/B — is **+194%** on that cell, the per-session staging
  and coalescing residency times the 64 concurrent sessions the cell
  holds. Details: HANDOFF.md, "Phase 1 A/B" and "Final cumulative A/B".
- Zero-copy receive on the KCP read path (link L1): the engine's own
  segment buffers cross to the reader channel **by ownership**
  (`Kcp::recv_owned` freezes each segment in place; the reader-channel
  message is a `ReadBatch` of parts), so both per-byte copies the receive
  path paid are gone — the Phase-1 receive batching is now free
  (reference-count moves, not memcpys). The engine's buffer-API `recv`
  became a thin wrapper over the same core and is test-gated; new engine
  tests lock the two read APIs byte-for-byte identical. Measured per
  delivered segment (interleaved A/B, 3 rounds x 3 reps, cells loopback /
  loss1_rtt10 / rtt100, kcp4 arm + the loopback mux-off control, both
  binaries' SHAs verified): the recv loop fell **0.72-0.79 -> 0.042-0.046
  us on loss1_rtt10 (-94%)** and 0.30-58 -> 0.045-0.051 us on loopback,
  with the segments-per-reader-message ratio held and the input/output
  phases unchanged; CPU / RSS / cpu-per-kframe moved favourably on every
  cell (median-only) and no attributable throughput regression. Details
  and the full table: HANDOFF.md, "Link L1 A/B".
- Zero-copy send for stream-mode PUSH datagrams (link L2): the engine
  emits a 24-byte header plus the segment's own payload buffer by
  reference (`DatagramSink::write_datagram`; the segment payload type
  moved from `BytesMut` to `Bytes`), and the adapter's batch carries the
  payload as a second iovec (`Span::Split`) that `sendmmsg` writes
  directly — the engine's staging buffer and the adapter's batch copy
  both disappear on the send path, so a sent byte is copied zero times
  between the app write and the syscall. The wire bytes are identical to
  the packed form (engine test locks them byte-for-byte, and the
  retransmit re-emits the same allocation); ack/probe datagrams keep the
  packed path. Measured (interleaved A/B, fixed harness, 3 rounds x 3
  reps, cells loopback / loss1_rtt10 / rtt100, kcp4 arm + the loopback
  mux-off control, both binaries' SHAs verified): no attributable
  throughput change — loopback 1-stream -0.2% and 64-stream -1.0%
  non-overlapping (the control arm's own noise on those cells is +/-9%),
  the 8-stream cells inside their spreads, and the rtt100 1-stream -40%
  tool claim is not attributable (that cell is bimodal on both binaries
  and the medians differ by rep count, inside its documented 7x spread).
  CPU moved favourably on loopback (-4.6%) and rtt100 (-11.3%),
  median-only; RSS +12.4%/+16.7% median-only on loopback/loss1 (a
  pacer-denied span now holds its payload `Bytes` instead of a staged
  copy, bounded by the 32-datagram batch). Details: HANDOFF.md,
  "Link L2 A/B".
- Zero-copy write on the kcp4+noise path (link L3): the Noise record is
  handed to the writer channel **by ownership** — the record buffer the
  AEAD encrypted into *is* the transport's buffer, gated by the
  `TAKES_OWNED` const so a plain-TCP transport keeps the pooled path —
  and the engine's `send_owned` shares it per segment with O(1) `Bytes`
  splits, so both remaining per-byte copies on that path are gone and a
  sent byte is copied zero times between the app write and the syscall,
  AEAD aside. The engine's slice `send` is now only the owned path's test
  oracle (byte-for-byte lock). Measured (interleaved A/B, fixed harness,
  3 rounds x 3 reps, cells loopback / loss1_rtt10, kcp4 arm + the mux-off
  control, both binaries' SHAs verified; the run was interrupted at the
  start of the rtt100 cell, so that cell is not part of the comparison):
  **+5.7%** on loopback 1-stream and **+24.4%** on loopback 64-stream
  (both non-overlapping, the latter exceeding the control arm's own
  +11.3% bias on that cell); the loss1_rtt10 -0.3%/-0.4% tool claims sit
  inside the cell's own ±7% rep spread with comparable retransmits, and
  the mux-off control's -10.3% on loopback 1-stream is that cell's
  ordering bias. CPU / RSS / cpu-per-kframe all median-only favourable or
  flat. Details: HANDOFF.md, "Link L3 A/B".
- Zero-copy send on the stripe path (link S1): the stripe send direction
  reads each chunk **directly into the payload region of its frame
  buffer** — behind the 10-byte header, written in front once the read
  length is known — and hands the whole frame to the stripe by ownership,
  so the send direction's staging copy is gone (the read buffer becomes
  the frame). The stripe write itself keeps the borrowed boundary, and the
  wire format and the round-robin/commit semantics are unchanged. An
  interleaved A/B against the parent revision with the fixed harness
  (3 rounds, 3 reps, 8 s tests, loopback cell, mux-stripe arm + the
  unstriped `mux` inertness control + the mux-off control, both binaries'
  commit SHAs verified) measures **+9.7%** on the stripe arm's 1-stream
  (17.098 -> 18.758 Gbit/s, the head ahead in all 3 rounds) — inside the
  cell's spread, so recorded as directional, not claimed — with 8-stream
  at parity and the unstriped control unchanged. The cost is the per-chunk
  frame buffer allocated per read instead of reused: RSS +10.7% and CPU
  +3.3% on the opt-in stripe arm (median-only). The same link's sibling
  on the default arms, M1 (owned mux frame bodies), was reverted after its
  A/B — it failed the gate on four cells (including both single-rep
  64-stream points) with RSS +25% on the default arms; the evidence and
  the identified cost mechanism are in HANDOFF.md, "Link M1 A/B".
  Details: HANDOFF.md, "Link S1 A/B".
- The KCP attribution instrument's delivery phase is split and a
  timer-scope bug fixed: the "deliver" timer's binding outlived its
  statement, so it booked the rest of the pump round (the SACK check, the
  ack flush, the wire drain, the liveness tail) into the delivery phase —
  the first per-segment table's "delivery 2.46 us" was mostly the wire
  drain. The phase is now block-scoped, `kcp-stats` gains
  `segments_delivered`, `recv_empty`, `ms_deliver_spill` and
  `ms_deliver_recv`, and the re-based loopback kcp4 table (1 rep x 8 s,
  both processes) reads: sender per segment — writer 0.60 us, wire drain
  2.55 us, input 0.09, update 0.01 (pump body ~3.26 us, pump rounds
  3002/s against 4842/s before send batching landed); receiver per
  segment — input 0.42, deliver 0.41 (recv loop 0.40, spill 0.01),
  output 0.42, with 8.0 segments per reader message. The original "sender
  delivery anomaly" is retired as an artifact; the re-aimed targets (the
  wire drain on the send side, the recv-loop copies on the receive side)
  are exactly what the zero-copy links above remove. Also recorded: the
  full-path copy map and the L1-L3/M1/N1/S1 link sequence in HANDOFF.md,
  "Zero-copy route".
- Lint-hygiene pass over the data path: in-code lint waivers fell from 49
  to 14 in production code (70 -> 25 including test modules) and the
  `unsafe` surface from 19 items to 8. No wire-format, protocol or
  scheduling change; the full suite and both clippy passes are green. The
  waivers were removed by fixing the code rather than by relaxing a level:
  `expect_used`/`unwrap_used` sites became real error paths, `cast_*`
  sites became `try_from` conversions whose unreachable fallbacks are
  benign, the vendored KCP engine's `input`/`flush` were split into the
  helpers their own `too_many_lines` reasons described, and `pump_tail`'s
  per-round state became one `PumpTailCtx` instead of twelve parameters.
  The dead `Config::set_split_send_size` setter was deleted.
- `src/transport/udp_batch.rs` — still the single audited unsafe site —
  now keeps `unsafe` only at the FFI boundary: the two zeroed `msghdr` /
  `sockaddr_storage` templates (musl's private padding fields rule out a
  struct literal), the kernel-ABI cast that reads a received address back,
  the `recvmmsg`/`sendmmsg` calls, and the `Send`/`Sync` impls the
  reusable descriptor arrays need. Everything else is safe: iovec pointers
  come from `ptr::from_mut` on bounds-checked indices, staged spans from
  range-sliced `Bytes`, and the send address from
  `socket2::SockAddr::from(peer)` instead of a hand-built storage — which
  also means a **scoped IPv6 peer now carries its flowinfo and scope id**
  onto the wire, where the hand-built storage dropped both.

### Fixed

- Multiplexed connections no longer accumulate dead stream receivers.
  The engine used futures' `SelectAll` for the per-stream command
  receivers, which drops a sub-stream once it reports its end; the
  tokio-native conversion replaced it with a `Vec` and never removed the
  finished receivers. Every stream ever opened stayed in the vector, and
  the connection's poll loop is O(receivers) — a client serving many
  short-lived connections (connection churn) ended up polling thousands
  of dead receivers on every poll: the single-tunnel churn rate measured
  -29% and the first-byte p50 3.1 -> 7.1 ms against the pre-conversion
  engine. Fixed by retaining only the live receivers.
- `molehill --genkey` on a binary built without the `noise` feature names
  the feature correctly now ("noise", previously "nosie"). The
  `feature_not_compile` helper is cfg-gated to exist exactly when one of
  its `#[cfg(not(feature = ...))]` callers does, instead of being
  `allow(dead_code)`d away in full-feature builds.
- The benchmark harness's `--ab` mode spawned the default binary on both
  sides of an interleave (every spawn site read a frozen global instead of
  the per-arm knob), so every interleaved A/B taken with it compared one
  binary against itself. The global is gone — the binary path lives only
  in `knobs`, which the interleave swaps — and a label collision between
  same-named worktree binaries (the sides silently overwrote each other)
  plus the unrecorded label-to-path mapping that let one verdict be read
  backwards are fixed too. Two more bench bugs found while running the v0.9.0
  matrix are fixed with it: the `--ab` work had wrapped the arm set in a
  per-round loop, so a plain `just bench` ran every arm — molehill's and every
  peer's — three times over (the matrix took 3x its documented wall time and
  the extra passes bought nothing), and `setup_nps`'s `web` symlink was the one
  non-idempotent step of the peer's tree, so the nps arm failed on the second
  cell of any matrix (it had only ever been measured on loopback before). Every
  figure in this section quoted from an affected run has been re-taken or
  explicitly withdrawn above.

- **The Soak harness had three defects that made parts of a run wrong or
  unreadable, all of them silent.** (1) The Noise keypair helper raised
  `NameError` on first use: the memo it read was never defined, so every
  `noise` / `kcp4` / `noise-direct` variant died before it measured
  anything. (2) The single-run lock and the stale-process sweep both
  identified a live run by the string `bench.py` — the runner the matrix
  retired — so concurrent runs stopped being refused and the sweep could
  kill a live run's processes. (3) The SLO, the soak/cost load fractions and
  the per-stage statistics were partly dead: `SOAK_SLO_RTT_P99_MS` and
  `SOAK_SOAK_LOAD_FRACTION` were accepted and ignored, the capacity verdict
  ignored the interactive error rate that its own SLO documents, and the
  charts computed every per-stage statistic against a time base that
  selected no samples at all (so no stage percentile was ever drawn). The
  runner now records the revision, the binary version, the endpoints each
  probe dialed and every knob it used, and `soak_check.py` re-checks the
  endpoint invariant, the series completeness and the absolute SLO against
  that record before it compares anything to a baseline.


### Changed

- **The Soak charts were rebuilt around one question per figure.** The first
  release's set mixed a linear RTT axis (a single 7000 ms outlier flattened
  every stage below 100 ms), a missing legend entry for the throughput line
  and a "loss events" panel that plotted a constant `1` for every loss. The
  set is now: the master (per tool, log RTT with per-stage p50/p99 and the
  bulk throughput over the shared stage schedule, wedges marked on the
  bottom edge), `-stages.png` (small multiples — one panel per stage, a
  lollipop per tool, so tool-vs-tool per condition reads at a glance),
  `-capacity.png`, `-udp.png` (RTT plus a sliding loss *rate* derived from
  the probe's own attempt stream), `-drift.png` (with every fitted slope
  printed) and `-cost.png`. Each figure carries its method constants and
  revision in the footer, and a tool keeps its colour across the whole set.
- **Unsafe is now denied crate-wide** (`unsafe_code = "deny"`, was `warn`),
  so an unexpected `unsafe` fails a plain `cargo build` instead of only the
  `-D warnings` gate. The one module that needs it — the `recvmmsg`/`sendmmsg`
  batching FFI — keeps its per-item `#[expect(unsafe_code, reason = ...)]`
  with a `SAFETY` comment; the alternatives were evaluated against their
  sources and are recorded in docs/lint-policy.md ("Unsafe"): `nix` cannot
  drop the `Send`/`Sync` proofs (its `MultiHeaders` is itself `!Send`) and
  `quinn-udp` would change the KCP send path's GSO semantics. Two clippy
  waivers were removed outright on the way: the KCP stats clock now converts
  nanoseconds with `Duration::as_secs_f64()` and masks the 32-bit protocol
  wrap instead of casting, so both cast waivers are gone.
- The python bench scripts are format-checked as well as lint-checked: the
  pre-commit chain now runs `uvx ruff format --check benches/scripts/`
  beside `uvx ruff check`, `just py-lint` runs both and `just py-fmt`
  auto-fixes. The ruff waiver list shrank to the one entry that is true of
  every script here (they measure PATH binaries), with the rest waived
  inline at their own sites and a named reason each.
- The docs-only path CI already had (`ci.yml` / `docs.yml`) is now mirrored by
  the hooks: `githooks/docs-only` classifies the staged paths (commit) or the
  pushed range (push), and a change limited to markdown, `docs/**` or
  `assets/**` runs only the two gates it can move — the secret scan and the
  docs-alignment check — instead of the whole Rust chain. Anything ambiguous
  (empty change set, new branch, tag push, or a commit mixing docs with code)
  falls back to the full chain, and deleting the classifier restores it.
- **HANDOFF.md was restructured and condensed** (1762 → ~770 lines): it now
  opens with the branch's state and the theme planned for the next update
  (measure the three unmeasured data-path axes — establishment, fragmentation,
  reconnect — then fix what they show), keeps the landed-work index, the
  gated candidate table and the open items, and compresses the historical
  measurement record to the verdicts, numbers and commits that carry it. An
  Everything measured before the Soak model is now bannered as **historical
  context, not evidence** — the matrix harness was proven wrong in ways that
  were invisible at the time (`--ab` spawned one binary on both sides, a
  verdict could be read with the sides swapped, the memory axis read a key
  that never existed, several headline figures never reproduced), so those
  numbers may not be quoted, compared or gated on. One verdict was corrected
  in place first (a throughput claim that did not exceed its own ordering
  floor); the rest was left as written and demoted.
- **The documentation set was given an ownership contract.** Every page now
  owns one topic and links to the others (the routing table is in AGENTS.md
  §3, the audience-and-scope table in docs/structure.md): the landing pages
  describe what is true now, `docs/benchmarks.md` (+ its Chinese mirror) is
  the home of the benchmark method — what is measured, how to read the
  charts, the stage schedule, the SLO, the test types, the per-decision
  measurements and how to reproduce a run — `docs/configuration.md` owns what
  each setting does and hands the measured costs to that page, and
  `docs/release.md` owns the ritual instead of re-explaining the method.
  Migration and deprecation narrative ("what replaced the old tables") is out
  of the user-facing pages; it lives in this changelog, the release notes and
  HANDOFF.md. `githooks/check-docs` now enforces the parts that can be
  grepped: every page has an owner, user-facing pages have a mirror with the
  same structure, and the READMEs link each page in their own language.
- **The configuration, transport and contributor documentation was aligned
  with the code it describes.** Five documented behaviours were wrong or
  unenforced and are now stated as they are: privileged ports inside an
  `allow_ports` range are *not* treated specially (the OS decides), the
  tunnel-count ceiling is 64 streams per tunnel, `retry_interval` is the
  backoff cap rather than a fixed interval (after three tries the client
  falls back to 1 s), `nodelay` only reaches the sockets the client owns,
  and a `psk` is silently unused unless the configured noise `pattern`
  carries a PSK modifier. The `x448` keygen promise was dropped (the
  shipped `snow` backend has no X448). The `count × 64` arithmetic, the
  `[client.data]` behaviour in a multiplex-less build and the
  `MOLEHILL_STRIPE_COUNT` override are stated where they belong, and the
  Chinese configuration page regained the facts it had dropped for
  `resume`. The landing pages, the release ritual and the contributor docs
  were re-grouped by audience (users vs contributors) and stripped of the
  retired measurement matrix's vocabulary.
- A release now fails fast on a stale ritual: `release.yml` refuses an
  undated changelog section and a missing `results-soak-vX.Y.Z.json` /
  `assets/soak-vX.Y.Z.png`, and both it and the test-build workflow take a
  concurrency group so two runs cannot race on the same release or cache.
  The `githooks/check-docs` gate now checks every command a hook runs (not
  only `cargo` ones), checks the reverse direction (a documented gate that
  no hook runs), and pins the docs index on both READMEs. `--version` now
  reports the commit SHA it always printed a line for, and marks a dirty
  tree.

## [0.8.1] - 2026-09-11

### Fixed

- A service whose control channel ended on its own — client shutdown, a
  connection reset, a heartbeat write failure — kept its public port bound on
  the server. The connection pool owns the bound listener, and it only ever
  stopped when a *new* registration took the service over, so a service
  nobody was driving any more still held its port: visitors reached nothing
  and the next registration of that service was rejected with `Port N is
  already in use` until the server was restarted. The pool now also watches
  its control channel's task and stops with it, releasing the listener (and
  the UDP socket) on both the TCP and the UDP path. Covered by
  `finished_control_channel_releases_its_ports`.

### Changed

- **The benchmark baseline is carried forward from v0.8.0.** This patch
  changes no forwarding path and no measurement code, so re-running the
  matrix would only re-measure the same build on a different day:
  `results-v0.8.1.json` and the charts are the v0.8.0 matrix unchanged, with
  the provenance recorded in the results meta. `just bench-gate` compares
  them against `results-v0.8.0.json` and reports no regression.

- CI skips the code chain for a change limited to markdown, `docs/` or
  `assets/`: those paths cannot move the Rust gates, so `ci.yml` filters them
  out and a new `docs.yml` runs the docs-alignment check instead — the one
  gate such a change can break. It needs no toolchain and finishes in
  seconds. A commit mixing docs and code paths runs both workflows, and the
  tag-driven release workflow is unaffected.

## [0.8.0] - 2026-09-11

> **The benchmark figures quoted per entry were measured when that change
> landed**, on the host then in use. The 2026-09-10/11 method revision
> (rate-cell shaping, throughput window convention, UDP capacity ladder)
> then re-measured the whole matrix against the committed defaults, so the
> figures are not comparable across entries. The authoritative, mutually
> comparable set is the README Benchmarks chapter, regenerated from
> `benches/scripts/bench/results-v0.8.0.json`; HANDOFF.md records that
> baseline's scope and its regression-gate waiver.

### Added

- The KCP adapter's SACK gap notification tightens from 50 ms / 32
  segments to 10 ms / 16: the cooldown now sits below the nodelay RTO
  floor, so a SACK beats the RTO backoff instead of firing after it
  (measured +9% on the loss1_rtt10 cell, flat elsewhere, no jitter-cell
  regression).

- The KCP data plane batches UDP datagram IO on Linux (`recvmmsg` /
  `sendmmsg`, up to 32 datagrams per syscall — the same amortization
  QUIC stacks get from UDP GSO): loopback throughput improves +32%
  (1-stream) and +8% (8-stream) on the kcp4 arm, with the weak cells
  flat; the wire format is untouched (datagrams are byte-identical).

- `just test-fast` and `just bench --profile smoke`: a quick verification
  loop (lib + core integration subset) and a ~2-minute molehill-only smoke
  matrix into `results-dev.json`; the bench runner's default `--out` derives
  from `Cargo.toml`'s version, so dev runs never merge into a release
  baseline.

- v0.8.0 benchmark re-baseline: `results-v0.8.0.json` and the README
  chapter/charts now describe the merged defaults (count=4, ring-
  accelerated noise) with three new cells (rate-limited r100/20 and
  r20/40, jittery j20/10) and six new metrics (CPU%, connection churn,
  sustained UDP capacity, a 64-stream scale point, a mixed bulk +
  interactive workload, per-rep min/max). The matrix self-throttles
  (nice 10, load-aware cooldown) and every probe socket is bounded.
  The v0.7.2 baseline ran a different container and single-tunnel
  default, so the old regression gate does not carry over;
  `results-v0.8.0.json` is the new baseline.

- Parallel multiplex tunnels by default (`[client.data].default_count = N`,
  default 4): data channels are spread round-robin over N tunnel connections
  per service, isolating head-of-line blocking (rtt10 HoL max 101 -> 81 ms)
  and aggregating beyond a single TCP flow (loopback 8-stream 4.3 -> 12 Gbps,
  1% loss 3.7 -> 7.1 Gbps in the bench matrix); a dead tunnel is skipped
  transparently. `1` reproduces the single-tunnel behavior.
- Per-service servers and auth: `[client.services.<name>].remote_addr`
  overrides `[client.control].default_remote_addr` for that service — its
  control channel and, by default, its data plane dial the given server —
  and `token` overrides `[client].default_token`, so one client can spread
  services across several molehill servers (region replicas, per-tenant
  servers, rolling migrations) even when the servers do not share a token;
  each server covers the registered ports in its own `allow_ports`.
- Per-service data-plane and control overrides: `[client.services.<name>]`
  accepts `mode`/`count`/`carrier` (defaults in `[client.data]`),
  `remote_addr`/`heartbeat_timeout`/`retry_interval`/`token` (defaults in
  `[client.control]` / `[client]`), so one client can mix data paths per
  service (e.g. a multiplexed interactive service next to a `direct` bulk
  service) and per-service heartbeat timeouts against servers with
  different heartbeat intervals. The pools were already per service; the
  server needs no changes — it adapts per connection and lazily opens its
  KCP listener on the first `kcp` registration.
- Optional KCP data tunnels (`[client.data].default_carrier = "kcp"`,
  feature `kcp`):
  multiplexed tunnels ride KCP-over-UDP sessions (fixed, recorded protocol
  parameters) behind a thin in-repo tokio adapter, with Noise kept on top
  when the control transport is `noise`; the server lazily binds its UDP
  listener on the first registration that declares the `kcp` carrier (see
  HANDOFF.md); idle-tunnel keepalive is a known limitation.
- Explicit data-plane endpoints: `[client.data].default_data_addr` (defaults to
  the service's control endpoint) and `[server.data].bind_addr` (defaults
  to the control listener) let operators move data channels onto a separate
  port or interface. The server binds a dedicated listener only when the
  two addresses differ; otherwise the control listener keeps accepting data
  connections exactly as before.
- Release-grade benchmark matrix (`just bench`): peer comparison against frp,
  rathole (upstream) and bore across loopback and weak-network cells
  (rtt/loss via netem, with a userspace delay-proxy fallback when
  `CAP_NET_ADMIN` is unavailable), chart + table rendering (`just bench-plot`)
  and a per-tag regression gate (`just bench-gate`) required before tagging.

### Changed

- Benchmark measurement method revision (2026-09-10). Rate cells shape `lo`
  with a `limit 2000`-packet queue (recorded as `netem_rate_limit`): the old
  shallow queue tail-dropped GSO segments and cost ~80% of the shaped rate,
  so a rate cell measured the shaper rather than the tool. Throughput
  sampling is isolated per repetition (fresh iperf3 server after a stall or a
  `server is busy` answer, a client bound never tighter than the historical
  `secs + 20`), keeps raw per-rep JSON under `iperf-raw/<arm> <cell>/`, uses
  one stated window convention (bytes over the measured window, with the
  receiver's own window beside it, and the receiver's count used when the
  sender's accounting is provably degenerate), and records a typed reason for
  every `null`. `audit_results.py` gates completeness (holes, nested fields,
  sampler output) and the endpoint invariant below; `docs/release.md` and
  AGENTS.md §10 state the comparability rules.

- The UDP capacity probe is now a ladder rather than a fixed two-point
  sample: 500 pps to the configured burst rate in 2000-datagram bursts with a
  1.5 s drain, reporting the highest step delivered within
  `max(2%, cell loss + 2pp)` plus the knee. It finds real knees (10 ms cell
  12 000 pps / 10.9 Mbit/s, 100 ms cell 1 000-2 000 pps / 0.7-1.4 Mbit/s) and
  a lower bound on unshaped loopback (27.2 Mbit/s, the ladder top), where the
  previous design only reported its own pacing back.

- The v0.8.0 benchmark baseline was re-measured on 2026-09-10/11 against the
  revised method (52 arms on host `0b073ddbf222`; the audit reports zero
  holes, zero arm errors and no endpoint violation), and the README
  chapter/charts were regenerated from it. Because the revision changed the
  shaping model, the throughput window/accounting and the host, **every
  number in the chapter is a fresh same-host measurement — the previous
  v0.8.0 rows and the v0.7.2 regression baseline are not comparable.** The
  re-derived conclusions from this run: Noise retains ~58%/76% of plain
  throughput, `count = 4` aggregates at 8 streams (19.5 vs 9.2 Gbit/s on
  loopback, 12.3 vs 4.5 at 1% loss), and the KCP carrier stays far behind TCP
  wherever the path is not the bottleneck (1.1 vs 14.9 Gbit/s at 8 streams,
  ~3x RSS) with UDP-only paths and rtt100 session quality as its uses. A
  UDP-under-load weakness seen in two earlier runs (100% paced-pinger loss in
  the 10 ms cell) did **not** reproduce in this one (2%), so it is recorded as
  variance rather than a finding.

- Fixed a measurement regression that invalidated an intermediate baseline:
  the throughput sampler dialed the iperf3 backend instead of the tool's
  exposed port, so it reported the loopback ceiling with the tunnel bypassed.
  Entries now record the endpoint, the sampler raises when the two ports are
  equal, and the audit fails such a run. With the endpoint fixed, the
  weak-cell limits are visible again and honest: the 20 Mbit/s cell measures
  1-stream (0.009 Gbit/s) with its 8-stream slot `null` and a recorded
  timeout reason, and every `null` in the file carries its reason.


- The logo was replaced with the mole + volcano + data-stream design
  (`assets/molehill.svg`), and per-run bench artifacts
  (`results-arms-*.json`) are no longer tracked — only the release
  snapshots (`results-vX.Y.Z.json`) and charts stay committed.

- Docs now present molehill as an independent project: the rathole fork is
  kept as provenance (README / README.zh provenance note, AGENTS.md §7,
  `docs/release.md` versioning, the crate doc comment and the Cargo
  description) instead of as the project's identity. The fork point and the
  continued version line stay documented and unchanged.

- Benchmark peer binaries are cached under `~/tmp/bench-peers` instead of
  `/tmp/bench-peers`, which session cleanup wipes (forcing a re-download
  through the rate-limited GitHub API); `PEER_DIR` still overrides it.

- **BREAKING (protocol v3)**: every connection between client and server
  starts with a one-byte transport selector (`0x00` plain / `0x01` noise,
  on TCP connections and KCP sessions alike), and the service registration
  carries the data-plane carrier the client will use (`tcp`/`kcp`). The
  server accepts whatever the client speaks on one listener — its
  `[server.transport]` block is keys-only — and opens its KCP UDP listener
  lazily on the first `kcp` registration, rejecting with a precise reason
  when the bind fails or the binary lacks the `kcp` feature. Per-service
  encryption: `[client.services.<name>].transport` accepts `type`
  (`"noise"` / `"plain"`, unset = follow `[client.transport].type`)
  plus per-service `noise` keys — one client can run plain and encrypted
  services side by side (e.g. a service dialing a different server with its
  own public key), and the client is no longer generic over one transport
  (`ClientStream`/`ClientTransport` enums). Both ends
  must upgrade together (protocol version mismatch is a hard error).
- `snow` is upgraded to 0.10 (MSRV 1.85, edition 2024): the u16-framed
  record stream wrapper is vendored in-repo (`src/transport/noise_stream.rs`,
  ported from snowstorm 0.4.0 — unmaintained and pinned to snow 0.9, so a
  real upgrade requires owning the wrapper; Apache-2.0 attribution in the
  file header) and `pin-project` joins the `noise` feature. No behavior or
  wire change (measured throughput identical to the snow 0.9.6 build); the
  wrapper is now ours, which unblocks the leaner-record-stream work
  (HANDOFF). `Builder::local_private_key`/`remote_public_key`/`psk` now
  return `Result` and validate key/PSK lengths at build time — a wrong-size
  key surfaces at handshake setup instead of mid-handshake.
- KCP data tunnels: the ARQ send/receive windows are doubled (2048/4096
  segments, ~2.8/5.7 MiB in flight at MTU 1400 — the old 1024/2048 capped
  throughput at BDP/RTT, e.g. ~0.28 Gbps at 40 ms tunnel RTT). Measured
  with the bench matrix: +29% single-stream on the 1%-loss/10 ms cell
  (0.29 -> 0.38 Gbps) and +20% on the 5%-loss/100 ms cell, loopback
  unchanged. A 5 ms flush interval was tried and rejected: it regressed
  loopback 8-stream ~3x (busier update timer under saturation). The
  adapter-level PING/PONG keepalive (2 s, NAT warm + RTT probe) is now
  documented as present; dead peers are still only confirmed on the next
  write (~20 RTOs). KCP's measured role: UDP-only paths (TCP blocked by
  firewall/NAT) and latency-first interactive traffic on high-loss,
  high-RTT links (5%-loss/100 ms cell: udp p50 601 vs 813 ms and hol max
  gap 1444 vs 2963 ms, kcp4 vs the noise-TCP arm).
- The Noise data path now runs ring's hardware-dispatched
  ChaCha20-Poly1305 (`snow`'s ring-accelerated resolver, part of the
  default feature set; `snow` is now a direct dependency, `snowstorm`
  keeps the stream wrapper): measured +29% loopback single-stream
  (3.81 -> 4.92 Gbps) and +25% 8-stream (11.80 -> 14.75 Gbps) end-to-end
  on x86-64, and +7%/+16% on the 1%-loss/10 ms cell. No wire change —
  every pattern gets the accelerated cipher; the pattern hash (BLAKE2s
  default) only runs once per connection in the handshake.
- **BREAKING (transport)**: the `tls` and `websocket` transports are removed.
  `[client.transport]` / `[server.transport]` accept only `"plain"` (default)
  and `"noise"`, and the `[client.transport.tls]`,
  `[client.transport.websocket]`, `[server.transport.tls]` and
  `[server.transport.websocket]` blocks, the `TlsConfig`/`WebsocketConfig`
  types, and the `native-tls` / `rustls` / `websocket-*` cargo features with
  their dependencies are gone. Migrate to `noise` (docs/transport.md); if TLS
  termination is still required, run nginx or a CDN in front of molehill.
  Old configs naming the removed values or blocks fail loudly at startup.
- **BREAKING (configuration)**: the client/server layout is now three blocks
  per side. `[client]` keeps `default_token`; the client-level `prefer_ipv6`
  was removed (it had no effect in the running code — only the per-service
  `prefer_ipv6`, which steers the UDP forwarder's bind choice, is live); the
  control channel moved to `[client.control]` and the data plane to
  `[client.data]`. The client-wide defaults are `default_`-prefixed so they
  read distinctly from the per-service overlay keys:
  `[client.control]` (`default_remote_addr`, `default_heartbeat_timeout`,
  `default_retry_interval`) and `[client.data]` (`default_mode`,
  `default_count`, `default_carrier`, `default_data_addr` — replacing `mux`,
  `mux_tunnels`, `tunnel`, `tunnel_addr`), while `[client.services.<name>]`
  carries the overlays (`remote_addr`, `heartbeat_timeout`,
  `retry_interval`, `token`, `mode`, `count`, `carrier`, `protocol`,
  `transport`, `udp_forwarder_ipv6`, `udp_send_queue_size`). The service
  key `type` was renamed to `protocol` (it selects tcp/udp and collided
  with the transport `type`), `prefer_ipv6` to `udp_forwarder_ipv6` (it
  only steers the UDP forwarder's bind choice), `udp_sendq_size` to
  `udp_send_queue_size`, and the per-service transport toggle is
  `transport.type` (`"noise"`/`"plain"`). On the server,
  `bind_addr`/`heartbeat_interval` moved to `[server.control]`,
  `kcp_bind_addr` became `[server.data].bind_addr`, and
  `[server.data].carriers` is **gone** — the registration carries the
  client-declared carrier (v3) and the server opens the listener on first
  use. `[server.transport]` lost its `type` key: it holds only the Noise
  keys, and the server accepts both plain and Noise connections (v3
  transport selector byte); a client that decides to encrypt (noise-vs-
  plain benchmark in the README is the price list) needs no server-side
  `type` agreement. The transport value `"tcp"` is now `"plain"`,
  `[client.transport.tcp].proxy` moved to `[client.transport].proxy`, and the
  dead transport-level `nodelay`/`keepalive_secs`/`keepalive_interval` keys
  were removed (fixed internal defaults; the per-service `nodelay` remains).
  Old keys are rejected by `deny_unknown_fields`, never silently ignored;
  the full migration table is in docs/configuration.md.
- Bounded per-tunnel yamux buffering: the receive window is fixed at 64 MiB
  per tunnel with 32 streams (was: yamux's own 1 GiB / 512, and configurable).
  With the old defaults a lossy link accumulated unbounded backlog — measured
  211 MiB avg / 620 MiB peak RSS in the client process at 1% loss (10 ms
  RTT); the new defaults keep every cell of the bench matrix at its previous
  throughput (the auto-tuner needs allocatable credit headroom,
  ~window/2RTT per stream; 16 MiB / 32 streams measured 30-65% slower on
  delayed links) while bounding the loss backlog at ~35 MiB avg / ~69 MiB
  peak. The values are internal constants, no longer config keys — yamux
  couples them (`window >= 256 KiB * streams`), so exposing both invited
  misconfiguration. Applies to TCP and KCP tunnels alike.
- The client tunnel driver is now event-driven: announcing a freshly opened
  stream is a polled future instead of an awaited socket flush inside the
  driver loop, so a backpressured tunnel can no longer stall inbound frame
  processing (window updates, data) while an open is in flight.
- The transport-arm feature `kcp` is part of the default feature set, so the
  standard `cargo build --release` binary covers the tcp/kcp arms. Slim
  builds (`embedded`, the `minimal` profile, the container recipe) keep
  their explicit feature lists and are unaffected.
- Benchmark entries are PEP 723 python scripts run via `uv run` (no shell test
  entries); peer tools (frp, rathole, bore) are fetched as the latest
  GitHub release binaries — never built from source. The matrix measures per
  tool and cell: through-tunnel TCP
  throughput (1/8 streams), connection-path RTT, data-path RTT, UDP session
  quality (RTT/loss/jitter/max gap), a head-of-line probe and RSS (schema v3).
  Runs are resumable and continue on error: each completed arm is printed and
  checkpointed to the results file immediately, `--tools/--cells/--variants`
  select subsets, and results merge unless `--fresh` is given. Molehill runs
  mux / mux-off / mux1 / noise / kcp4 variants (mux-off on the loopback cell
  only).
- Benchmark charts split into a plain-TCP peers chart (molehill default mux
  vs frp / rathole / bore) and a molehill-family chart isolating the costs of
  multiplexing (mux vs mux-off) and encryption (mux vs noise); the
  encrypted chisel peer was removed — its SSH tunnel is not comparable on the
  plain-TCP axis.
- The python bench/test entries are now linted by ruff in the pre-commit gate
  (`ruff.toml`, waivers documented there), and the uv/PEP 723 convention is
  part of AGENTS.md.
- The multiplexing-cost comparison covers the loopback cell only (mux-off
  runs loopback by design; the weak-cell multiplexing behavior is told by
  the tunnel-count axis — count = 4 vs count = 1 — in the count chart). The
  README benchmark section is reorganized around a configuration-selection
  guide (when to keep or turn off mux, plain vs noise) and a methodology
  section documenting the test discipline and known limits.
- Documentation policy: governance and contributor docs are English-only —
  the four `*.zh.md` governance mirrors were dropped; user-facing docs
  (README, configuration, transport) keep Chinese mirrors, and the Chinese
  configuration (`docs/configuration.zh.md`) and transport
  (`docs/transport.zh.md`) pages were added. AGENTS.md §2/§3 and the
  docs-alignment check were updated to match.
- Releases are published **directly** — the GitHub Release is created public
  from `CHANGELOG.md` notes as soon as the build matrix finishes; the draft
  stage is gone and the human checkpoint is the tag push itself.
- New `githooks/pre-tag` release review (light, seconds): tag↔version match
  (incl. `Cargo.lock`), dated non-empty changelog section, committed bench
  results/chart, container-job greps, plus an advisory audit checklist
  (CHANGELOG & docs, container build, benchmark gate, deliberate-release
  confirm). git has no native tag hook, so it fires via `just tag` and again
  inside pre-push on every `v*` tag push (before the heavy gates); the
  pre-commit / pre-push / pre-tag responsibilities are now separated in
  docs/checks.md.
- Benchmark data hygiene: the missing/failed cells of the v0.8.0 baseline
  are filled from targeted same-host re-runs — the peer tunnels at the
  rate-limited cells (frp/rathole/bore 1-stream now measured, previously
  null; the 8-stream slots stay `null` by design — see the known
  limitation below), the loss2b25 steady-RTT probes, churn at rate20,
  and every HoL probe that previously recorded fake zero RTTs now records
  `null` with its reason. The benchmark backends now run **per arm** (a
  wedged iperf3 server can no longer poison every later arm of a cell;
  EADDRINUSE retries + SIGKILL cleanup), the 8-stream test runs after the
  cheap probes so a wedge cannot contaminate them, and every throughput
  failure carries the iperf3 stderr in `partial_metrics` instead of a bare
  null. The charts mark missing data with an 'x' and the README tables are
  emitted mechanically from the raw results (full per-cell count/carrier
  tables, adaptive decimals). Known limitation, recorded in the
  methodology: on the low-rate rate20 cell, eight parallel iperf3 streams
  wedge iperf3's single-test server on the shaped loopback path
  (GSO-sized segments × the netem packet limit buffer seconds of data), so
  its 8-stream slot is `null` with the timeout reason in `partial_metrics`
  — consistently across all tools (rate100 measures both).
- Configuration docs restructured around the measured data: a decision
  tree (mermaid) with the v0.8.0 benchmark costs now guides the
  `mode`/`count`/`carrier`/transport choices before the specification, in
  both languages. The `examples/` directory is gone — every example config
  (minimal, full, noise, udp, unified, proxy, iperf3) and the
  systemd/container deployment files now live as code blocks in
  docs/configuration.md, and the config test suite parses those blocks
  directly (it previously read the `examples/` files), so the shipped
  examples keep being validated.

### Fixed

- The container image (and the musl release binaries it is built from) now
  include the `kcp` feature: the explicit feature lists in `release.yml`
  and `just container` omitted it while the default set — and the docs —
  include KCP, so `default_carrier = "kcp"` failed with a config error on
  the GHCR image. Verified with a `x86_64-unknown-linux-musl` check of the
  exact feature set.

- The KCP protocol engine is now maintained in-repo as molehill's own
  module (`src/kcp/`), re-implemented from the reference C implementation
  by skywind3000 instead of the `third_party/kcp` path dependency: cargo
  strips path dependencies when publishing, so `cargo publish` used to
  compile against the unpatched registry version and fail verification.
  `cargo package` now verifies cleanly. Aligned with the reference: fast
  retransmit is ack-timestamp-gated (`IKCP_FASTACK_CONSERVE` semantics —
  the old dep feature of the same name was inverted and shipped the
  aggressive variant), the timeout ssthresh halves the flush-entry cwnd,
  window probing starts after 5 s, and stream-mode `send` reports partial
  progress; the unused accessors, the `tokio`-feature code and the
  conv-adoption hook are trimmed.

- The committed charts are regenerated with the canonical cell order and
  the canonical footer (targeted re-runs no longer shuffle the axes or the
  footer cell list).

- Benchmark chart values: a measured zero is labelled `0` (a zero-height
  bar was indistinguishable from an absent slot, e.g. the UDP-loss panel
  showed empty-looking cells), and sub-1 cost metrics keep three significant
  digits (`kcp4`'s mixed-bulk 0.029 Gbit/s used to print as `0.0`).

- Benchmark charts only draw rows and cells that actually take part in a
  comparison: the molehill-vs-peers per-cell panels skip the cells the
  plain-TCP peers do not run (those molehill-only stories live in the
  count/carrier charts), the mux chart is a single loopback row (mux-off is
  loopback-only by design), and the cost chart's 64-stream panel omits
  `mux1` instead of drawing an empty slot. The HoL probe now records a
  connected pinger that completes zero or one round trip as a stall (the
  elapsed wait) instead of `null`, which used to vanish from the chart
  (frp/rathole at rate20_rtt40).

- Benchmark charts and runner: an absent measurement now renders as a grey
  `x` instead of a fake `0.0` bar (the cost chart drew `mux1`'s unmeasured
  64-stream and mixed-bulk slots as zero), the runner skips by design the
  probe it would otherwise wedge — the 64-stream scale point above an
  arm's `count × 32` yamux ceiling —
  recording the reason in `partial_metrics`, and a failed iperf3 run
  reports iperf3's own error/exit status instead of a bare
  `KeyError: 'sum_received'`. `mux1`'s mixed-bulk probe is re-measured at
  9.0 Gbit/s now that the over-ceiling scale test no longer leaves the
  shared iperf3 server wedged.

- Benchmark probes: the steady-ping probe reconnects on stall or EOF (no
  more probe-wide `TimeoutError` on burst loss; the EOF recv-spin is gone),
  the churn probe no longer `IndexError`s when every connection fails
  (reports zeros with `success_pct`), the HoL pinger records `null` instead
  of fake 0 ms when it gets no samples (single-sample gaps are `null` too),
  and a failed mixed-bulk transfer records its reason alongside the echo
  half of the metric.

- Benchmark throughput now measures **through the tunnel** (iperf3 dials the
  tool's exposed port); previously it dialed the backend directly, so every
  tool reported the loopback iperf3 ceiling (~46 Gbit/s) regardless of tool or
  network cell. Historical results files and charts are not comparable to the
  new schema.
- Benchmark runner hardening: a global lock refuses concurrent runs (they
  used to reap each other's live processes through the stale-pid sweep, which
  now also never touches processes owned by a running runner); SIGTERM takes
  the Ctrl-C cleanup path (arms killed, netem qdisc removed, full meta
  checkpointed); a killed `--fresh` run can no longer destroy the previous
  results file (it is backed up first); mid-run checkpoints carry the full
  meta instead of only the schema; per-metric failures record `null` plus a
  `partial_metrics` list instead of faking `0.0` or discarding the arm; a
  backend bind failure records that cell's arms as errors instead of aborting
  the whole matrix; retransmit counts belong to the median throughput rep;
  leaked iperf3 backends are now reaped by the sweep (workdir in cmdline).

## [0.7.2] - 2026-09-05

### Changed

- Adopted the rust-agents-template lint set in full: `pedantic` (deny) and
  `missing_docs` (warn) are declared in `Cargo.toml` and the whole codebase
  passes them; the public API and config structs are now documented. The
  unused `lazy_static` dependency was replaced by `std::sync::LazyLock` and
  dropped.

### Fixed

- UDP forwarding keeps **session affinity** for every remote peer: the
  server routes all datagrams of one peer address through a single data
  channel (previously the per-datagram pool load balancing split a burst
  across channels), and the proxy client keeps one local outbound socket per
  peer for its whole session, surviving channel re-sharding and channel
  loss. Stateful UDP sessions — e.g. Minecraft Bedrock (RakNet), QUIC,
  WireGuard — no longer tear in half with `pool_size > 1`; the pool now
  shards distinct peers, not packets. The server also replaces dead UDP
  data channels to keep the pool at its configured size.

## [0.7.1] - 2026-09-05

Project base rebuilt on [rust-agents-template](https://github.com/NIyueeE/rust-agents-template).
No forwarding-behavior changes; the git history was also rebuilt in this
release (upstream rathole history intact; the fork's development commits
squashed into one release commit per version).

### Added

- Layered git hooks under `githooks/`: pre-commit fast gates (fmt, staged-
  changes secret scan, unused-dependency check, docs↔code alignment, strict
  clippy) and pre-push heavy gates (audit, deny, outdated, tests); activate
  with `just setup`
- `githooks/check-docs`: verifies the governance docs still describe the code
  (hook commands, lint tables, edition, toolchain channel, README doc index,
  CI/release wiring)
- `githooks/check-secrets`: blocks commits that stage credential-shaped
  lines (`security-scan:allow` marker to waive a documented line)
- Modular bilingual governance docs: `docs/checks.md`, `docs/lint-policy.md`,
  `docs/release.md`, `docs/structure.md` with `*.zh.md` counterparts
- Dependency policy via `cargo-deny` (`deny.toml`: licenses, bans,
  advisories, yanked crates) wired into pre-push and CI
- `just` recipes: `setup`, `fmt`, `test`, `check`, `powerset` (cargo-hack
  feature powerset), `container` (scratch image)
- `.github/workflows/test-build.yml`: manual per-commit, per-platform CD
  test builds that never publish
- `CONTRIBUTING.md`, `SECURITY.md` (private vulnerability reporting with
  molehill-specific scope notes), `.editorconfig`, Dependabot config for
  cargo and GitHub Actions, PR template, issue-template config
- `rust-toolchain.toml` now declares `clippy` and `rustfmt` components
- All GitHub Actions pinned to commit SHAs (Dependabot tracks the `# vX`
  comments)

### Changed

- CI restructured: the full check chain runs via `just check`; the
  feature-powerset, per-feature test matrix, minimal-size check, and
  cross-platform builds remain dedicated jobs
- Release workflow enforces the changelog-driven policy: a missing
  `## [x.y.z]` section in `CHANGELOG.md` fails the release before anything
  builds; notes are only ever extracted from the changelog; releases are
  created as drafts
- `AGENTS.md` rewritten as repository rules (self-check, waiver discipline,
  docs↔code alignment, commit convention, tag-push policy, provenance from
  rathole and the upstream-anchored versioning); architecture details moved
  to `docs/structure.md` and `docs/internals.md`
- READMEs gained a Development section (hooks activation, `just setup` /
  `just check`) and a split documentation index; the stale `rust-1.95.0+`
  badge now reflects the `stable` channel

### Removed

- Legacy `.githooks/pre-commit` (superseded by the layered `githooks/` chain)

## [0.7.0] - 2026-08-26

Major release: the server no longer needs per-service configuration — clients
declare what to expose and the server enforces policy. **Protocol bumped to
v2: upgrade both ends together** (mismatched peers fail loudly with a
"please update" message; no compatibility with 0.6.x, by design).

### ⚠ Breaking changes & migration

1. **`[server.services.*]` removed.** The client is now authoritative.
   - Move each service's server-side `bind_addr` into the client's
     `remote_bind_addr`.
   - Delete all per-service `token = ...` lines; both sides now use one
     required `default_token`.
   - The server now requires `allow_ports` (see below).
2. **Protocol v2**: hello/auth/registration framing changed; the fixed-size
   ack gained framed variants (`RegisterRejected(reason)` replaces
   `ServiceNotExist`).
3. Auth is anchored to `default_token` on each side instead of per-service
   token tables.

### Added

- **Dynamic service registration**: clients send a framed `RegisterService`
  (name, type, `remote_bind_addr`, pool size) right after authentication;
  the server validates against its policy, binds the endpoint eagerly, and
  acknowledges — port conflicts surface as precise rejections delivered to
  the client.
- **Server-side policy knobs**: mandatory-for-registration `allow_ports`
  whitelist (empty/missing rejects *all* registrations), explicit listing
  required for privileged ports (<1024), optional `max_pool_size` clamp.
  Rejections are terminal for that service run: the client logs the server's
  reason once and stops retrying until config/restart.
- **Per-service tuning**: `pool_size` (default 8 TCP / 2 UDP),
  `udp_buffer_size` (default 2048, up to 65535 — wire-compatible),
  `udp_idle_timeout` (default 60s), `udp_sendq_size` (default 1024).
- **Multiplexing**: one tunnel connection per service carries every data
  channel as a yamux stream. The `multiplex` feature is part of the default
  feature set and `mux = true` is the default. rust-yamux auto-tunes stream
  receive windows towards the bandwidth-delay product; tunable via
  `mux_receive_window` / `mux_max_streams`. The initial end-to-end stall was
  traced to yamux's lazy outbound-stream SYN (a read-only pooled stream never
  emitted its first frame); the client driver now sends a zero-length SYN
  kick, with a read-first regression test and a full
  `{tcp,tls,noise,websocket} × {mux±}` integration matrix. `mux = false`
  keeps the one-connection-per-channel path available.
- **Container image parity**: the release musl builds and the scratch image
  now include multiplexing, and the publish workflow smoke-tests the pushed
  image (`--help` plus manifest inspection).
- **Colored, span-aware logging**: level-coded colors (ERROR red, WARN
  yellow, INFO green, DEBUG cyan, TRACE purple), visible span context
  (`handle{service=ssh}:`) on every line, ANSI only on TTYs (`NO_COLOR`
  respected), source target appended at debug/trace.

### Performance

- Loopback benchmark vs v0.6.4 and frp 0.71.0 (plain TCP, same machine):
  throughput is loopback-saturated and statistically identical across all
  tools (~64 Gbit/s aggregate); the differentiator is connection-path
  latency — echo RTT p50 **0.249 ms** with mux enabled vs **0.380 ms** for
  frp (~35% lower), p99 **0.319 ms** vs **0.594 ms** (~46% lower). Chart in
  the README; raw data and reproducible scripts in `benches/scripts/bench/`.
- With `multiplex` enabled (default), concurrent visitors no longer pay a
  TCP(+TLS/Noise) handshake per data channel, and steady-state file
  descriptors drop from one-connection-per-channel to a single tunnel.
- Memory comparison added: average RSS (server + client) sampled under
  loopback iperf3 load — molehill 0.7.0 mux **16.9 MiB** (35.8% of frp),
  mux=off 16.8 MiB (35.7%), v0.6.4 16.5 MiB (35.0%), frp 47.1 MiB.
  `run_bench.sh` now records RSS and the chart includes the memory panel.

### Changed

- Service endpoints bind eagerly at registration time so conflicts surface
  immediately as rejections instead of pool retry loops.
- Hot reload of client services registers/unregisters over existing control
  channels instead of tearing down physical connections.
- UDP oversized-datagram drop threshold follows the receiver's configured
  `udp_buffer_size` instead of a compile-time constant.
- CI now also checks the no-hot-reload `server,client`-only feature
  combination (clippy + lib tests) and runs integration tests serially to
  avoid timing flake between the TCP and UDP suites.
- CI minimal-size job now looks for `target/minimal/molehill` (the custom
  Cargo profile's actual output path), fixing the size step failure.

## [0.6.4] - 2026-08-25

### Added

- Client-side health check (`health_check`) for TCP services: the client probes the local service and, after `max_failed` consecutive failures, drops the service's control channel so the server stops serving it and visitors fail fast; the service is re-registered automatically once it recovers. Supports `tcp` and `http` probe types with configurable `interval`, `timeout`, `max_failed`, and `http_path`
- `HANDOFF.md` now holds all planned work and future design documents (data-channel multiplexing, configurable pool sizes, QUIC transport, buffer pooling, single control channel, and the former README planning items); the README planning section was removed in favor of it

### Changed

- TCP_NODELAY is now enabled by default on every leg of a forwarded service (both ends of data channels, visitor-facing sockets, and the client's connection to the local service) instead of only on the outer transport connections; the per-service `nodelay` option still allows opting out
- TCP keepalive (20s/8s) is enabled by default on data channels and visitor sockets, so pooled idle channels that were silently dropped by NATs/middleboxes are detected instead of being handed to visitors
- The bidirectional TCP copy buffer is raised from tokio's 8 KiB default to 32 KiB per direction (`copy_bidirectional_with_sizes`)
- UDP datagrams are now framed into a reused buffer and emitted with a single write (one TLS/Noise record per packet) instead of three writes with per-packet heap allocations; the server's receive path no longer allocates per packet
- UDP packets larger than the 2048-byte buffer are now dropped in-stream (the channel stays usable) instead of tearing down the whole data channel

### Fixed

- The UDP connection pool logged "Failed to run TCP connection pool" as its error context
- Upgraded `h2` to 0.4.16 to fix RUSTSEC-2026-0258 (unbounded empty DATA frames; `h2` is pulled in by the optional console feature's hyper/tonic chain)

## [0.6.3] - 2026-08-05

### Added

- Strict lint rules in `Cargo.toml`: `unwrap_used`, `expect_used`, `panic`, `dbg_macro`, and `undocumented_unsafe_blocks` are denied; `unsafe_code` is warned
- Complete configuration example covering every option in `examples/full/`
- Container deployment examples (Docker/Podman Compose and Podman Quadlet) in `examples/container/`
- Startup log banner with version, git describe, and target triple; timestamps on log lines
- Detailed usage guide, usage notes, and troubleshooting section in `docs/configuration.md`

### Changed

- Container image is now assembled from the release build's static musl binaries on a `scratch` base (~8 MiB) instead of compiling inside the builder stage
- x86_64/aarch64 musl release artifacts now build with the full rustls feature set (static, OpenSSL-free)
- CI updated to `actions/checkout@v7` and the `stable` toolchain
- Client logs show the service name and remote address instead of a hex digest
- `docs/transport.md` and `docs/internals.md` rewritten to match the current implementation (Noise PSK, connection pooling, heartbeat, hot reload)
- README restructured with a Deployment section and a documentation index; `README.zh.md` synced to the new structure
- Updated dependencies (anyhow, vergen, tokio, clap, openssl, etc.)

### Fixed

- Config validation now rejects proxies without host/port and `remote_addr` without a port at startup instead of panicking at runtime
- UDP packet headers declaring a length above the receive buffer are rejected instead of causing oversized allocations
- TCP and UDP integration tests no longer share exposed ports, eliminating flaky parallel test failures
- Release packages now include the Chinese README (`README.zh.md` instead of the non-existent `README-zh.md`)
- Expired TLS test certificates regenerated
- Removed regenerable TLS key files from the repository (kept in `.gitignore`)
- Log message typos (`Shutting down gracefully`, `identity`)

## [0.6.2] - 2026-05-02

### Added

- Added Noise PSK (pre-shared key) support with configurable `psk` and `psk_location` fields
- Added UDP pool load balancing: each data channel gets its own worker task sharing the same socket via `JoinSet`
- Added unit tests for protocol message serialization/deserialization (`Hello`, `Auth`, `Ack`, `ControlChannelCmd`, `DataChannelCmd`, `UdpTraffic`)
- Added cargo test step for non-macOS ARM targets in CI pipeline
- Added `prefer_ipv6` config option at both client-level and per-service
- Added benchmark documentation section in `CLAUDE.md`
- Added `MaskedString` and Proxy Support documentation in `CLAUDE.md`

### Changed

- Pinned CI Rust toolchain to `1.95.0` via `dtolnay/rust-toolchain@master`
- Updated `README.md` and `README.zh.md` with Noise PSK, `prefer_ipv6`, and WebSocket transport documentation
- Expanded `CLAUDE.md` with source structure details, connection pooling, and build profile descriptions
- Fixed typo in TLS config example: `pkcs12 = "identify.pfx"` → `pkcs12 = "identity.pfx"`

### Fixed

- Resolved deferred TODO items: Noise PSK support and UDP pool load balancing are now implemented

## [0.6.1] - 2026-05-01

### Added

- Added `src/common/`, `src/config/`, `src/core/` submodule structure with module re-exports
- Added embedded (noise-only) test run and binary smoke test (`--help`) to CI pipeline
- Added `molehills.service` (server systemd unit file)
- Added `should_retry_accept()` helper for transient resource exhaustion errors (EMFILE, ENFILE, ENOMEM, ENOBUFS)
- Added safety documentation for `MultiMap` unsafe code blocks

### Changed

- Reorganized source tree into `src/common/`, `src/config/`, `src/core/` submodules
- Upgraded `toml` from 0.5 to 1.0, `sha2` from 0.10 to 0.11, `rand` from 0.8 to 0.10, `async-socks5` from 0.5.1 to 0.6.0
- Upgraded `vergen` from 8 to 10.0.0-beta.8 with separate `vergen-gitcl` crate
- Migrated `base64` API from top-level functions to engine-based API (`base64::engine::general_purpose::STANDARD`)
- Updated `build.rs` for vergen 10 API
- Upgraded GitHub Actions from node20 to node24 (`actions/checkout@v6`, `upload-artifact@v7`, `download-artifact@v8`)
- Moved `panic = "abort"` from release profile to dev profile
- Switched nonce generation from `rand::thread_rng().fill_bytes()` to `rand::rngs::SysRng::try_fill_bytes()`
- Renamed systemd example files from `rathole*` to `molehill*` with corrected service descriptions and mode flags
- Updated `CLAUDE.md` with improved command examples, source structure documentation, and build profiles

### Fixed

- Fixed CI toolchain alignment with project and multi-arch Docker build (removed `--locked` flag)
- Fixed `cargo publish` with `--allow-dirty` for Cargo.lock drift in CI
- Fixed systemd service flag assignments (server/client mode flags were inverted)
- Fixed `fdlimit::raise_fd_limit()` ignored return value warning

### Removed

- Removed stale FIXME comment in UDP data channel code
- Removed `async-trait` dependency (resolved upstream in `async-socks5` 0.6.0)
- Removed old `ratholes@.service` systemd file (replaced by `molehills.service`)


## [0.6.0] - 2026-04-23

### Added

- New project branding: renamed from `rathole` to `molehill` with new logo and updated documentation
- Added `justfile` with `just check` command chain (cargo check, clippy, fmt, audit, machete)
- Added `CHANGELOG.md`
- Added `rust-toolchain.toml` pinning Rust 1.95.0
- Added `CLAUDE.md` project documentation for contributors
- New CI workflow `ci.yml` with cargo audit, cargo machete, and cargo-hack feature-powerset checks
- Enhanced `release.yml` with GHCR Docker publishing and automatic changelog extraction

### Changed

- Upgraded Rust edition from 2021 to 2024
- Upgraded Rust toolchain from 1.71.0 to 1.95.0
- Upgraded `clap` from 3.x to 4.x with derive features and `ValueEnum`
- Replaced `backoff` with `backon` 1.6 for retry logic
- Replaced `bincode` with `postcard` for serialization
- Upgraded `tokio-rustls` from 0.24 to 0.26
- Upgraded `rustls-native-certs` to 0.8
- Upgraded `vergen` from 7 to 8 with `gitcl` backend
- Updated `build.rs` for vergen 8 API
- Updated author and description metadata in `Cargo.toml`
- Reformatted `README.md` and `README-zh.md` with centered layout, badges, and fork attribution
- Updated all internal references from `rathole` to `molehill`

### Removed

- Removed `.rustfmt.toml` (nightly-only `imports_granularity` incompatible with stable)
- Removed outdated documentation: `docs/benchmark.md`, `docs/out-of-scope.md`, and `docs/img/` directory
- Removed old `rust-toolchain` file (replaced by `rust-toolchain.toml`)
- Removed old CI workflow `.github/workflows/rust.yml` (replaced by `ci.yml`)
- Removed `atty` dependency (unmaintained)
- Removed `rustls-pemfile` dependency (functionality merged into rustls)
