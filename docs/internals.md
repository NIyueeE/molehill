# Internals

## Concepts

- **Service**: the entity whose traffic needs forwarding (e.g. an SSH server)
- **Server**: the publicly accessible host running molehill in server mode
- **Client**: the host behind NAT running molehill in client mode; it holds the services to be exposed
- **Visitor**: someone who connects to a service through the server
- **Control session**: an authenticated connection between the server and one client endpoint, carrying the control commands of *every* service the client registers there (protocol v6.1). Two services share it when they declare the same endpoint and the same KK key pair — the control channel is always Noise and the matched client key is the session's identity, so a profile that names another server, or another identity (its own keys), gets a session of its own, while `data_enable` alone never splits one
- **Data channel**: one stream of forwarded traffic between the server and the client — either a dedicated transport connection, a yamux stream inside a TCP tunnel, or one of `mhd`'s own streams inside a lane. It names what it carries with a prologue: four bytes for a direct channel (the service), eight for a transparent lane (service and lane), twelve for a stream of a multiplexed tunnel (service, tunnel and the stripe group that asked for it); see "Forwarding"
- **Lane**: one carrier connection of the pool. A TCP lane is a yamux session; an `mhd` lane is a UDP connection with its own packet numbers, acknowledgements and streams, and no multiplexer above it
- **Tunnel pool**: the lanes one control session keeps for its services — one pool per data endpoint and data transport, keyed by both (see "The tunnel pool")
- **Stripe group**: a set of `K` data channels that carry one visitor connection together (see "Data-channel striping")

## Startup and registration

In client mode, molehill groups its configured services by the named `[client.servers.<name>]` profile each service names with `server = "<name>"`. Every group dials **one control session** — the Noise KK handshake with the profile's host identity is the authentication — and registers its services on it. The profile also names the host Noise identity (`[client.identities.<name>]`) the session dials with and the server's public key (`noise.public_key` on the profile). The server owns no service configuration: each `Register` carries the service's name, type and public endpoint (`remote_bind_addr`), and the server validates it against the matching client identity's policy before exposing anything — that client's `allow_ports` whitelist (or the server's default), the declared data-plane carrier (which only decides whether the mhd listener is opened), and port conflicts (which surface as precise rejections because the bind precedes the ack). The user-facing rules and error messages are in [Configuration](configuration.md).

On success the server binds the endpoint and starts serving visitors. On failure it answers `RegisterRejected` for **that registration alone** — the session and the services beside it keep running. The reason is the server's own sentence, and the client classifies it because the wire carries no rejection class: a condition that can clear on its own (a port another service holds, the mhd listener racing the previous teardown, a transparent address another claim still holds) is retried with backoff (1 s, doubling to 30 s; one `WARN`, then `DEBUG` per attempt), while a policy refusal (`allow_ports`, a missing `[server.transparent]`, a device the operator must prepare) stops the service and is reported once at `ERROR`. A refused service is replayed on a reconnect and on `ServiceDropped` — the server's policy may have changed underneath it — and the client never reloads itself to retry. A registration carries no pool size — the channel pool is the client's own concern (see "Forwarding").

A session reconnects on its own after a retryable failure (a dead connection, a timeout), **shuts the tunnel pools down** it built on the old connection and re-registers everything it carries — including a service the server had refused, because that verdict belonged to the old session — each service building the pool it needs. Shutting a pool down drains its tunnels (dropping each entry's shutdown sender ends its driver), stops its maintenance tick, and hides it from `live_pools`: an old data-channel task may hold a handle for a moment, and a closed pool takes no new opens, so a pool from a previous session can neither repair with the stale nonce nor appear as a second pool. A graceful server shutdown ends the sessions it was serving — service listeners, pools and tunnels together — rather than leaving them bound until the process exits. One failure is terminal for the session instead, because only a human can fix it: the server is older than the client's protocol version (it closes the connection without answering the hello, or answers in another dialect). An unauthorized key fails in the handshake itself and the server logs the refusal; the client never gets a session.

## Authentication

A session has one authentication: the Noise KK handshake's static key match. The server holds the public keys it authorizes (one `[server.clients.<name>]` entry each); it tries them as the client's first handshake message arrives, and the one that authenticates is the client's identity for the whole session. There is no `Auth` message, no session digest and no per-registration credential — v6.1 removed them with the control-plane token. A client whose static key is not in the table fails the handshake and gets no session; the server logs `no authorized client identity for this Noise key`. Every service the session registers is authorized by that same match, and each registration is still validated against the client's `allow_ports` scope.

**Session nonce.** The server sends a random 32-byte nonce in its hello, and the client answers `Ack::SessionOk { heartbeat_interval_secs }` after the handshake. The nonce is not an authentication credential for the session — the Noise key match already is — but it is the data plane's credential: a data channel or tunnel authenticates by sending it back, and the server refuses a channel whose nonce belongs to a session it no longer holds.

**Service registration.** Every `Register` carries the service's name, type and endpoint, and is validated against the matched client's `allow_ports` scope (or the server's default) before the endpoint is bound. A rejected registration costs that service alone — the session and its siblings keep running — and the reason carries what refused it: a policy refusal is terminal until the session is replayed, while a transient one (a bind conflict, a held claim) is retried by the client with backoff (see "Startup and registration"). There is no per-service token or credential digest.

### Protocol versions

The protocol version rides in every hello, and this build speaks and serves one
dialect: **v6.1**. The version is two bytes (`major.minor`), so a hello is read
at the width its own dialect declares and two dialects cannot be read as each
other. v6.0 was the carrier's dialect: the registration carries the data-plane
carrier's name (`"mhd"`), the carrier's packets are a different engine's — one
UDP pool whose lanes carry their own sealed streams, instead of KCP segments
under yamux — and the record layer's cipher changed with it (see "The record
layer"). v6.1 removes the control-plane shared token: no `Auth` message, no
`Ack::AuthFailed`, and a registration with no `auth` digest — the Noise key
match authorizes the session and every service on it. Everything above the
carrier — the selector byte, the session handshake, the service prologue, the
striping frames, the UDP framing — is what v5.2 had. (0.8–0.9 spoke v3, 0.10
v4, 0.11.0 v5.0, 0.11.1 v5.1, 0.11.2 v5.2, 1.0.0 v6.0, 1.1.0 v6.1; a release
that changes the wire takes the next number, and one that changes nothing on it
keeps its predecessor's — v1.2.0 keeps v6.1, so v1.1.0 and v1.2.0 interoperate.)
The rule — a dialect is a `major.minor` number, the releases with the same wire
share it, the number moves with the tag that introduces a wire change, and a
peer from another dialect is refused — lives in AGENTS.md §5; what it means on
the wire is here: the reader checks a three-byte prefix (variant tag plus the
two version bytes) before it waits for the digest, so a peer from another
dialect is refused instead of hanging on a hello of a different width. A server
that does not serve the client's version closes the connection instead of
answering, and the client turns that into a terminal error naming the likely
cause (a server older than the client) rather than a retry loop. A *client* of
another dialect is refused the same way, so upgrading across a wire change
means upgrading both ends, in either order, with one refused connection telling
you which side is behind.

### The record layer

Every session — the control channel and a TCP lane's data channels alike — is a
byte stream cut into records: a `u16` little-endian length, the ciphertext, and a
16-byte tag. The **handshake** is Noise KK and stays exactly that; the **record
cipher is this project's own**, `ring`'s AES-256-GCM keyed from the handshake
through HKDF — input key material is the direction's half of the handshake's
split, the salt is its transcript hash, and the info is a versioned label plus
the direction (`src/transport/record.rs`). Both ends derive the same pair and use
opposite halves, and the transcript binds a record key to *this* handshake, which
is the same argument a lane's root makes for its streams.

Three things follow from owning the layer, and the last one is a measurement:

- **The length header is authenticated**: it is the record's associated data, so a
  record cannot be re-framed, truncated or moved to another position. The
  handshake's own transport mode carries no associated data at all.
- **A nonce is a record's place in the stream**: a per-direction `u64` counter in
  a 96-bit field, never repeated under one key, and the two ends see the same
  order because the transport is a byte stream. A session that reaches the end of
  the counter fails on the record it is on rather than reusing one.
- **AES-GCM because the handshake's ChaCha20-Poly1305 was a third of the data
  path.** Sampled on a release build carrying bulk over the kernel carrier,
  **17.4 %** of the process's cycles were in `chacha20_poly1305_open_avx2` and
  **15.4 %** in `..._seal_avx2`. At the size a record is, AES-256-GCM takes
  **12.2 µs** per 32 KiB against ChaCha20-Poly1305's **17.3 µs** (0.371 against
  0.526 ns per byte), which `tests/primitives_test.rs` prices on this host
  (`just primitives`). The handshake keeps its ChaChaPoly because it runs once
  per session and nothing measured rides on its cipher.

## Forwarding

When a visitor connects to a registered service's endpoint, the server asks the session for one more channel for that service — `CreateDataChannelFor(service_id)`, which names the service because a session carries several. The client opens a data channel back (a fresh connection, a yamux stream inside a TCP tunnel, or one of `mhd`'s own streams inside a lane), and the server marks it with a `StartForwardTcp`/`StartForwardUdp` command; the pair then copies the visitor's bytes bidirectionally.

A data channel opens with a prologue that names what it carries, before anything else: the session nonce identifies the *session*, not a service, so a channel has to say which one it is for. There are three shapes, and the widest one is what a pooled stream sends:

| where | bytes | fields |
|---|---|---|
| a direct data channel | 4 | service |
| a transparent claim's lane | 8 | service, lane |
| a stream of a multiplexed tunnel | 12 | service, tunnel, **stripe group** |

A direct channel writes its prologue right after its hello; a stream of a multiplexed tunnel writes it right after the stream is opened, because a tunnel belongs to the session. Routing is per **stream**: one tunnel may carry streams of several services (which is what a shared pool produces), and each stream's prologue is what decides the queue it lands in. The server reads the prologue before routing, so a stream naming a service that is not registered on that session is dropped on its own, without touching the tunnel or the session.

Each group has its own identity. A visitor's channel used to be anonymous: the client opened one per request, dropped it in a service-wide queue, and the server took whichever was at the head. With several opens in flight that let a visitor's own channel be delivered to another visitor, and the waits added up — measured as a pairing p99 of 20.1 ms beside a worst channel open of 7.6 ms in the same second, and as a pairing *median* below the open's, which is only possible when channels are exchanged between visitors. A channel now names the group that asked for it, and the server delivers it to **that** pairing; the shared queue still serves plain visitors and any channel whose group has already given up, because a channel is a scarce resource the pool has already charged. Zero in the group field is "no group".

A registration carries no channel count, so the client owns its channels: a UDP service opens **one** data channel as soon as the registration is accepted — its `max_udp_workers` (default 2, clamp 1..=64) is the ceiling, not a count, and the server asks for another only when its queues are under pressure — a TCP service opens none, and either opens one more for every `CreateDataChannelFor` — or, for a striped visitor, for every `CreateDataChannelForStripe`, which names the stripe group and the stripe's place in it. New channels are also requested on demand: per visitor for TCP, and for a UDP channel that dies, so the set keeps its size and never passes the ceiling (see "The tunnel pool").

The server's accept loop hands every visitor to its own pairing task, so one visitor's wait for a data channel costs that visitor and nothing else, and the accept loop keeps accepting. The pairing wait is a budget that re-requests rather than giving up — two 5-second waits, 10 s in all — and a visitor the client refuses for the whole budget is shed — its socket closed, one failed request — while the service and its other visitors keep going. The number of pairings in flight at once is bounded (`MAX_CONCURRENT_VISITORS`, 128), which is what keeps a wedged service from growing unbounded tasks: each in-flight pairing owns one visitor socket and one data channel, and the listeners' backlog keeps the rest. A visitor whose channel request the client cannot answer — the pool at its placement ceiling — used to hold the accept loop for the whole 25-second budget it then had, so every visitor behind it queued unanswered and the k-th one was shed a full budget after the first; measured, that is a service parked behind one visitor (`tests/pool_test.rs`, `one_unanswerable_visitor_does_not_park_the_service`). A stripe group's gather is the one pairing that stays atomic: its K channels are consumed all-or-none under a lock, so concurrent visitors cannot interleave two gathers' channels.

A data-channel open the client's pool refuses (every tunnel at the stream ceiling, or a growth the server's valve refuses) fails that one visitor, and the condition is reported once per process on the client — INFO the first time, then DEBUG — so an operator can see a pool that is out of capacity instead of a stream of indistinguishable per-connection failures.

For UDP, the server maintains a per-service **session-affinity table**: a single reader task accepts datagrams from the service socket and routes every peer address to one data channel for the entry's lifetime (TTL-evicted after 300 s of inactivity). Routing every peer to a fixed channel — instead of letting all workers race on the socket — is what keeps one peer's packets on one path; the pool shards *distinct peers*, not packets.

### Data-channel striping

Every TCP visitor is a stripe group. The server starts it at **one** data channel (`MOLEHILL_STRIPE_COUNT` overrides that opening width for a measurement) and labels it with `StartForwardStripedTcp(group, index, K)`; the width is decided at pairing and never changes afterwards, because a group that widened mid-transfer would have to move frames between channels, which reorders them. A global target that grew with every visitor's backpressure made each *later* visitor pay for one earlier burst, which measured as 8× the arrival latency at width four against width one (`HANDOFF.md`, "the stripe width is the arrival tail"). A quiet path therefore pays one channel. The pair then forwards the connection over the group (`src/stripe.rs`):

- Each direction numbers its chunks (`[u64 seq][u16 len][payload]` frames, 32 KiB payloads) and spreads them round-robin over the group's channels.
- The receiving side reassembles by sequence number: out-of-order chunks wait in a bounded reorder map, contiguous ones are written to the destination. A frame always travels whole on one channel (a half-written frame cannot move — it would corrupt that channel's framing); a channel that refuses a frame *before* any byte of it is committed is skipped for that frame, so one backpressured channel does not stall the group.
- A channel that ends mid-frame (not at a frame boundary) breaks the group instead of leaving the reassembler waiting for a sequence number that will never arrive.

**The drain-point move.** A group whose connection has proved itself bulk is stopped at a frame boundary and paired again on the other carrier without the visitor noticing: the server offers the move, the client stops its send direction on that boundary as its consent, both ends drain exactly (the receive direction ends only once every frame its peer produced has been delivered), and each end hands its socket back so the next pairing continues the *same* visitor connection and the *same* backend connection. **The two halves of that socket come back at different times, and that is deliberate.** The source half is free the moment its send direction ends; the destination half is handed over only after its receive direction has finished, because its last write may still be parked behind the far side's backpressure — and a request/response service (an echo, a proxy) reads only once its own answers have been taken. Holding the source half until the destination is free therefore deadlocks the move: nothing reads the connection, the backend cannot answer, and the parked write never completes. Measured in this project's CI, the receive direction was still parked two seconds after the send direction had ended, the re-pair found no continuation and opened a second backend connection, and the visitor's transfer ended early at a clean EOF (`HANDOFF-archive.md` §4.558). The continuation is parked as soon as the source half arrives, with the destination half carried as a promise, so the re-paired group starts reading while the old one is still finishing (`src/stripe.rs`, `src/core/client.rs`).

**Move offers, refusals and the offer budget.** The offer fires once a group has carried `MIGRATION_BULK_BYTES` (4 MiB) and reached `MIGRATION_MIN_AGE` (1 s). The client's `prepare_move` answers synchronously: if it consents it stops its group at a frame boundary (`stop_running_group`), and the server's `peer_done` resolves when that group's receive direction drains cleanly. On every non-consent — a path re-sending datagrams at or above `MOVE_MAX_PATH_RESENT_PCT`, a pool that does not yet carry a tunnel on the target carrier, or a group no longer running — it sends `SessionCmd::MoveDeclined(ServiceId, [u8; 4])` over the existing `refuse_tx` session-command channel instead of staying silent. `MoveDeclined` is appended last to `SessionCmd` (postcard tag 5 after `ChannelRefused` tag 4) while dialect 6.2 is unreleased and still extended in place (AGENTS.md §5); earlier variant tags do not move, and a wire test pins tag 5 and the round trip.

The server's offer loop keeps a per-offer receiver registered in the module-local `MOVE_OFFERS` map (keyed by the process-unique `GROUP_IDS` bytes, removed by `MoveOfferGuard` on every return path). Each explicit `MoveDeclined` stores `hand_back = false` at once — so a group that is not moving keeps `dest.shutdown()` at its natural end — and re-sends `PrepareMove` after `MOVE_OFFER_RETRY_PAUSE` (1 s), up to `MOVE_OFFER_MAX_TRIES` (20 offers in all, covering `MIX_RESHAPE_COOLDOWN` 10 s plus `MIX_DWELL` 2 s and a tunnel dial with margin). A timer tick never abandons an outstanding offer, because an unanswered ask and a peer already stopping at a frame boundary look the same from outside; `biased` also lets `peer_done` win a tie against both a refusal and a tick. Only a refusal at the budget cap ends the loop with `Ok(false)`, and it spawns a holder that keeps `control` until `task` finishes — dropping `control` early would drop `control.stop` and fire `stop.changed()`, cutting the group's send direction. Path-loss refusals repeat on the same 1 s cadence and leave the group on its datagram carrier for the budget, keeping bulk on mhd where re-sending is high.

**What "finished" means at the carrier, and the two windows a move has.** A stream is finished only when its peer's `fin` has arrived *and* every byte before it has been **read** (or when the peer aborted it): an acknowledgement confirms arrival, not consumption, so a reader that is behind when the `fin` lands is the ordinary case on a backpressured path, and retiring the stream there would truncate it while looking clean. A connection that ends with a stream unfinished is a **cut**, not an end: the reader gets the bytes that did arrive and then an error, never a quiet EOF, so nothing above can mistake a truncation for a complete stream (`HANDOFF-archive.md` §4.562). The drain above is exact because of that rule. The move has two windows of its own: the old group's drain is deliberately unbounded — dropping the socket because the drain is slow is itself a truncation — so the parked connection is kept for a minute, a leak guard for connections nobody claims rather than a budget; and a re-pair that finds **no** connection to continue fails instead of dialling a second one, because a second backend connection is a hole in the middle of a stream by construction.

The backpressure signal is measured where the traffic waits, not on the pairing path. A group's send direction parks when it cannot move a frame — every stripe refusing it, or the one writable stripe parking mid-frame — and a contiguous wait of at least `STRIPE_BACKPRESSURE` (250 ms) that then makes progress is one group reporting that one more stripe would have added one more window. Short parks are ordinary window flow and are not reported; a dead peer never reports, because no frame completes. A group's width never comes from another visitor's history. **Nothing consumes that report**: the plan once grew one stripe per parked group, but the number it grew had one reader — a debug line — and a group that widened mid-transfer would reorder its frames, so the observation is a log line and the width is what the pairing decided (`HANDOFF-archive.md` §4.529).

A group the server abandons before forwarding it — the visitor gave up or the session ended inside the pairing budget, or a gathered channel broke — is **released on the client** (`ReleaseStripedGroup`). The stripes that arrived are already parked there, and their channels are pool capacity the server will never use; the release drops them at once instead of at the registry's TTL, and tombstones the group id so a stripe still in flight when the release was written does not park after it. On the group's own side, a direction that ends without seeing the peer close must take its reader tasks with it: they own the read halves, and a reader left parked on a peer that still holds its stream would keep the group's channels out of the pool for good (`tests/pool_test.rs`, `a_saturated_pool_still_serves_the_next_visitor`).

The gather asks for its channels *before* its first wait, because a
registration opens none itself: the tunnel pool's tunnels are established at
session start, so a gather that
waited for channels nobody was told to open would simply time out. What it asks *with* is the
whole of the stripe-group change: instead of K plain `CreateDataChannelFor`
requests (which the client cannot tell from K unrelated visitors, so their
placement is whatever the pool happens to have) it sends one
`CreateDataChannelForStripe(service, group, index, count)` per stripe, so the
client knows which opens belong together and reserves one tunnel per stripe —
spreading over the tunnels the pool holds (sharing them when the group is
wider), and
falling back to sharing when it cannot reach that many. D24 therefore holds at
any arrival timing. The wait is a budget that
re-requests only the stripes still missing, and a gather the client refuses for
the whole budget is shed like any other visitor, which is the one pairing that
stays atomic: its K channels are consumed all-or-none under a lock, so
concurrent visitors cannot interleave two gathers' channels.

Three things follow from the arithmetic: the visitor's throughput ceiling is the sum of its channels' ceilings (at the shipped width of one a group has one channel, so this is the single-flow case; the sum is only realised when the benchmark-only `MOLEHILL_STRIPE_COUNT` widens a group), its in-flight window is the sum of the channels' windows, and each channel's framing work is driven by its own task. The cost is the reorder buffering (bounded by the engine's per-stream window plus one reorder queue per direction) and one data-channel wire addition — the striped command rides *after* the unchanged `StartForward*` commands, and channels that do not carry it keep the unstriped path's bytes, so the yamux wire format is untouched. Striping applies to TCP services; UDP keeps its one-channel-per-peer shape, where session affinity is the stronger constraint.

### The tunnel pool

A pool is the client's unit of connection management. One control session owns one pool per data endpoint and data transport, keyed `session:<data-endpoint>:<data-transport>`: services of the session that speak the same transport draw on the same connections, while plain and Noise profiles of one session each get their own pool because a pool's encryption is fixed when it is built and `data_enable` is per profile. The session owns it, so dropping one service never tears the pool down. The data endpoint is part of the key because two endpoints cannot share a tunnel; the **carrier is not**, because the carrier is a property of the tunnels, not of the group: one pool holds tunnels of both carriers when its session's traffic asks for both (the mix below), so two pools on one key would only be two answers to the same question. A pool lives as long as the connection that built it: when that session stops or reconnects the client shuts it down, draining its tunnels and stopping its repair tick, and the registry `live_pools` reads omits it from then on.

**Placement** is least-loaded-first: each open takes the tunnel with the fewest established streams plus reserved-but-unfinished opens, and the round-robin cursor only breaks ties. A stripe group's channels arrive as back-to-back requests that *name the group*: the client reserves, for each stripe, a tunnel the group does not already hold — a preference with a floor, so a group wider than the pool still forwards by sharing. Two further preferences ride on top, and both are *floors rather than constraints* — the walk falls through every tunnel in turn, so a pool that cannot satisfy one serves the open exactly as it would have:

- **a bulk service's streams take the kernel carrier's tunnels** and **a conversational service's take a tunnel that no bulk stream occupies**, so an interactive request is queued behind nothing but its own service's traffic. Which carrier a service belongs on is not a key: the pool reads a class from what each service carried — one observation per megabyte a channel crosses (bulk), one per channel that ends under 64 KiB (an exchange) — eight observations to a reading, two agreeing readings to a decision, and a service nobody has watched stays where the pool already rides. A group's byte threshold wakes its reader when it is crossed instead of being polled, so an idle long-lived connection holds no timer.

**The pool's own carrier mix follows the same class**, one step coarser: a session that carries both kinds splits the tunnels in proportion to what each kind carried, with the kernel carrier never taking all of them; a session whose *every* service is bulk moves the pool to the kernel carrier, keeping one datagram tunnel warm; and a session whose services are conversational (or unwatched) keeps the endpoint's preference, because the datagram carrier is already what that preference names. The mix moves one tunnel at a time — it holds up to two spare tunnels on the short carrier (`SPARE_MAX`), then gives an over-represented carrier's idle tunnel back — so nothing that is carrying traffic is ever removed; while the mix changes a stream stays on the tunnel it started on, and a pool that cannot give a tunnel back settles up to two over its configured count rather than dropping a flow. (The drain-point move described above can move one bulk visitor connection; it is not the mix.) After the first mix, a changed target must persist for **500 ms** before the pool resizes: a stage boundary can flip the observed class twice in fifty milliseconds, and trimming one carrier immediately before dialing the other stalled the interactive pairing the next stage was about to measure. A **forced** carrier (`MOLEHILL_DATA_CARRIER`) puts the whole policy aside — the mix and the bulk-only move alike: that switch is a measurement arm or an operator's answer, and both would be lies if the policy overrode them. A profile pinned to `carrier = "tcp"` stands the policy down the same way for that server. Reshaping for the mix is *optimisation*, and it is damped on its own clock. A target must hold for **2 s** (`MIX_DWELL`) before the pool acts on it — one megabyte's class proof is not a schedule — and after a reshape a *different* target waits out a **10 s** cooldown (`MIX_RESHAPE_COOLDOWN`), so ordinary mixed traffic, whose class flips many times a minute, no longer drives tunnel churn (issue #13's five `7 -> 8 -> 7` cycles in three seconds). Inside one accepted target the pool keeps converging without waiting: it may hold up to `SPARE_MAX` spares, and while the short carrier is still owed a tunnel it keeps them rather than giving an over-represented tunnel back — a pool converting several tunnels stays wide and settles to its count once the split is reached, instead of bouncing `7 -> 8 -> 7` mid-conversion. Failure repair is outside all of this: a pool short of its count dials at once, with no dwell and no cooldown. A size change's cause is carried in its reason — `+repair` for a lost tunnel replaced, `+mix` for a spare added, `-mix` for an idle spare given back, `-dead` for a dead tunnel reaped — in the `MOLEHILL_POOL_STATS` timeline and the `reason` field of each `pool-stats:` line. A pool that added the other carrier's tunnels under a pin was a measurement defect, not a feature (HANDOFF-archive.md §4.514).

A weighted score was deliberately not used: placement is a scheduling decision inside one client, and the S1 telemetry below is what would justify a smarter rule.

**Size is a configuration decision; repair is the runtime one.** The pool establishes the server profile's `tunnels` connections when the session's first service activates and keeps them, apart from the bounded carrier-mix spares above. It is never resized for load and idle tunnels are never reaped, so the capacity a deployment offers is a function of its configuration rather than of what it happened to be doing a minute ago — which is also what makes a run's numbers comparable: an elastic pool's size is a *result*, and a result depends on history.

The count is the operator's: the profile's `tunnels`, default 4. A UDP service's worker set no longer raises it — a worker is a stream and shares the pool's tunnels, so the fan-out costs streams rather than connections.

**Repair** is the only establishment after startup: the 50 ms maintenance tick reaps dead tunnels and dials one replacement per tick while the pool is short of its count. It is deliberately not growth — a dead tunnel is replaced whether or not it was carrying streams, so a single failure cannot shrink a deployment permanently — and the number of *established* tunnels is what a reader watches: `size` below `count` in the pool-stats line is a pool whose repair is being refused. A refusal (the server's `[server.data].max_tunnels` valve, or a dial that cannot be established) holds repair back for a cooldown rather than letting a 50 ms tick become a dial storm; a tunnel's death releases that hold, because a retry is meaningful again exactly then.

A per-tunnel carrier handover retires one tunnel at a time, without touching its streams — the pool-level analogue of the lane drain above. The pool's replacement already rides whatever carrier the endpoint prefers (that is what repair dials), but a pool whose tunnels all still ride the *old* carrier keeps them for their whole lives: repair replaces only what dies. The handover makes the move possible while everything lives. Excluding a tunnel from new placements marks it draining — its established streams keep running to the end, a stream cannot move without reordering it — and only when it holds no stream and no pinned UDP peer is it removed, its slot refilled by the repair dial on the new carrier. At most one tunnel is in a handover at a time, and both of its waits are bounded, for the same reason the lane drain has a budget: a drain that waits for a long-lived flow past its budget is called off and the tunnel returns to service; a replacement that cannot be established (UDP blocked, server down) releases the handover so ordinary repair dials the live preference instead. A pool is never left one tunnel short for ever. Placement refusal during the window is short-lived pressure, not saturation, so it does not report the "raise `tunnels`" line. The mechanism has no trigger of its own: it exists for the diagnostic hatch (`MOLEHILL_TUNNEL_SWITCH_AT`, [configuration.md](configuration.md#diagnostics-switches-opt-in)) and for a quality rule to call, exactly as the lane machinery did before its policy landed.

The quality rule uses the same evidence-first shape as the lane policy, on the **peer's** numbers. Each mhd tunnel carries its own ARQ counters — what its session emitted and what it re-sent (an RTO or a fast re-send), counted per session, not per process — and the accepting end reports its half on the control channel every 50 ms, with the bytes it handed that tunnel: the deciding end cannot see a loss that happened at the *other* end's sender, and a policed path destroys exactly those datagrams. The reports are deltas (the frame's fields are 32 bits wide and a cumulative byte count saturates them in seconds on a busy lane); the client adds them to 64-bit totals.

The rule differences two samples a second apart. A tunnel that **stops delivering** (under 60 % of what the peer handed it) or that is **fighting and losing** (at least 4 % re-sent *and* under 90 % delivered), for three consecutive windows, is a carrier to leave: it moves the endpoint's carrier decision to TCP — so every later repair dials TCP, the fallback's own mechanism on measured evidence instead of on a dial that happened to fail — and hands **that** tunnel over through the handover above (a tunnel pinned to a UDP peer cannot drain, so the move falls back to the least-loaded member rather than stalling). The handover is best effort by design: on the path that armed the verdict a tunnel can die while it drains, and the repair then refills the pool on the carrier the decision now names. A tunnel that is only re-sending while still delivering is a path to *measure*: the rule hands one tunnel to the other carrier and **places new streams over the pool's tunnels as it always does** — routing every new stream to the probe first, as the first cut did, compares placement rather than carriers on short-lived traffic — then judges the two by carried bytes per second: materially more moves the endpoint's decision under the same switch cooldown, materially less gives the tunnel back and backs off ten minutes, and a probe that carried nothing in its window is held rather than judged. The rule is one-sided by construction — a TCP tunnel's retransmit state stays in the kernel, so only mhd's degradation is visible in userspace, and only mhd → TCP moves come from this rule (a move back is the lane policy's business, on the L3 evidence chain).

Beside it, and **on by default** because it needs neither volume nor a window of traffic, is the **death rule**: tunnels that die while carrying traffic are counted, and two inside 30 s — or three inside two minutes, the same verdict for a path that degrades at one tunnel every forty seconds rather than collapsing — move the endpoint's decision to TCP. It costs no handover — the tunnels it convicts are already gone, so the repair that follows simply dials the other carrier — and it is the one carrier decision whose evidence separates the two classes cleanly on this workload: over the `chatty` timelines the policed stage lost 2-13 tunnels, while the 5 %-loss stage and the clean stages either side lost none. `MOLEHILL_TUNNEL_DEATH_RULE=0` turns it off. On the policed timeline it fires within a second of the point the fallback would, because the fallback's own trigger is the same death arriving as a failed dial; what it is for is the shape where repairs keep **succeeding** on a path that keeps killing tunnels, which is a pool that would otherwise re-dial a losing carrier indefinitely.

Beside both is the **delivery guard**, and it is **on by default**: it is the safety net for a tunnel that is *alive but delivering badly* — no death, no failed dial, and no stream long enough to reach the 4 MiB drain-point move. Once a second it differences the same peer health counters and reuses the carrier rule's measured verdicts: a tunnel that delivered under 60 % of what the peer handed it, or that re-sent at least 4 % of its datagrams while delivering under 90 %, for three consecutive windows. Its action is bounded three ways: the endpoint's carrier decision moves to TCP through `CarrierChoice::prefer` (held for `SWITCH_COOLDOWN`), **one** tunnel is handed over through the handover above, and the guard does nothing further for a `SWITCH_COOLDOWN`, so a path that stays bad is not drained tunnel by tunnel. It never probes and never moves a TCP tunnel back; `MOLEHILL_TUNNEL_CARRIER_RULE=1` supersedes it (the rule runs the same verdicts plus the probe), as do a forced carrier and a pool already on TCP.

`MOLEHILL_TUNNEL_CARRIER_RULE=1` switches the rule on; it is **off by default** because no measurement has shown it improving a cell. On the `chatty` workload under a 1 250 packets/s policer the fallback moves the pool to TCP within seconds, before a verdict confirms; on a 5 %-loss leg a short-connection load collapses on mhd before the rule has the volume it requires (HANDOFF.md, "the carrier-policy validation"). `MOLEHILL_TUNNEL_CARRIER_RULE=0` switches it off ([configuration.md](configuration.md#diagnostics-switches-opt-in)); the hatch is independent of it.

The pool answers oversubscription by sharing tunnels. Placement refuses a tunnel at `TUNNEL_STREAM_CEILING` (56 of the engine's 64, counting reserved-but-unfinished opens as well as established ones), so the pool's ceiling is `count × 56` streams. An open that finds every tunnel at the ceiling waits briefly (`CAPACITY_WAIT`, 250 ms) for a stream to retire and is then refused with a typed error — a failure the operator can act on by raising `tunnels`, rather than a silently degraded pool. The sizing guidance and the measurements behind it are in [Benchmarks](benchmarks.md#what-each-configuration-choice-costs-per-decision-measurements).

The mux engine carries at most `DEFAULT_MUX_MAX_STREAMS` (64) streams; a 65th is answered with a **reset of that stream**, which fails the open that asked for it and leaves every other stream on the connection running. (The first v0.10.0 build answered it with a session-terminating goaway instead, which took the whole tunnel and every visitor on it down — that is what a shaped sweep measured; see HANDOFF.md.) Placement still refuses a tunnel at `TUNNEL_STREAM_CEILING` (56 of the 64, counting reserved-but-unfinished opens as well as established ones), because refusing a stream is worse than placing it elsewhere — but the ceiling is now a preference, not the only thing standing between a burst and a dead tunnel. With a pinned pool it is the *only* bound: when every tunnel is at the ceiling an open waits briefly for a stream to retire and is then refused with a typed error, which is the pool asking for a larger `tunnels` rather than a failure nobody can attribute.

The ceiling is tested with a stalled connection: under loss a visitor's socket stops draining, so its copy task blocks on the write, stops polling its reader, and the peer's flow-control window closes behind it — and nothing in TCP ends that, because the application waiting for a reply has no timeout of its own. Both copy sites therefore run `copy_bidirectional_with_idle`, which closes a connection that has moved no bytes in *either* direction for `FORWARD_IDLE_TIMEOUT` (5 minutes) and reports it. Activity, not direction or age, is what the deadline measures: a slow trickle is never reaped however long it lives.

Three UDP invariants ride along:

- **A peer pins its tunnel.** The server's affinity table points a peer at one data channel; the client's own route table points the same peer at the channel its traffic arrives on, which is a stream of one tunnel. A pinned peer therefore keeps its channel for the session's life, so a live UDP session is never re-sharded onto another tunnel — which would change the local source port the service sees. A tunnel that dies anyway ends those peers' sessions, UDP semantics.
- **A new source never creates a channel.** The worker set of a UDP service is the set of channels the client opened for it — one at start, more only on the server's request; a datagram from an address with no affinity entry is assigned to a live worker (or dropped when none is ready), never answered by dialing a new channel.
- **A channel with live routes keeps its tunnel.** Repair replaces a *dead* tunnel, never a live one, so a UDP channel carrying peers is never moved.

The **S1 observation** is opt-in and aggregated, so a normal run stays silent and a measured run stays readable:

- `MOLEHILL_POOL_STATS=1` — one INFO line per live pool per second: the pool's key, carrier, size, configured count, live streams, pinned peers, the per-tunnel `streams/pending/pinned` triple, and the timeline of size changes with their reason (`+repair`, `+mix`, `-mix`, `-dead`).
- `MOLEHILL_PLACEMENT_STATS=1` — one INFO line per second per process aggregating that interval's placements: how many, how many fell back, the candidate and chosen load sums, `mean_spread` (the average gap between the best and the worst candidate — what a smarter rule could have won, and the number the S2 decision reads), and the open latency's mean and maximum. INFO like every other switch in the family: the switch is the consent, so no extra log level is needed.

`MOLEHILL_MUX_STATS=1` (the framing counters) is unchanged and independent.

### Multiplexing

With the `multiplex` feature (part of the default feature set), a registered
**forwarding** service runs over a **fixed pool of lanes**, established when
the service activates and held for its lifetime; a dead one is repaired back to
the count. A TCP lane is announced with a tunnel hello so the server upgrades it
to a yamux session; an `mhd` lane is a UDP connection whose first stream's hello
names the session, and later streams of the same lane reuse it. The shape is not
a key: a forwarding service always multiplexes, and a
[transparent claim](#transparent-l3-services) never does, because a claim's
channels *are* its carrier connections. Data-channel opens
take the least-loaded lane, and a dead lane is skipped transparently. The
pool's width is the server profile's `tunnels`
and it belongs to the session; both are described in "The tunnel pool" below. The
tunnels dial the profile's data endpoint (`data_addr` when set, else its
`control_addr`) and
are accepted by the server's data listener — the control listener itself when
the addresses match, otherwise `[server.data].bind_addr`. From then on:

- `CreateDataChannelFor` no longer dials a fresh TCP(+Noise) connection; the client simply opens a new stream on the lane, and the stream's prologue names the service it carries.
- On an `mhd` lane the stream is the carrier's own: byte offsets, a connection-wide acknowledgement bitmap and credit live in `src/transport/mhd/`, with no yamux and no record layer between the visitor's bytes and the lane's packet scheduler. A lane's first stream runs a Noise KK handshake; its secret becomes the lane root, and every later stream on that lane derives its own key from `(root, direction, stream id)` — so one stream still cannot read another's bytes and a reordering still cannot desynchronise a counter, while a later stream starts without a handshake at all. Forward secrecy is now per lane on this carrier and per connection on TCP. On a TCP lane the stream is a yamux stream over the Noise-wrapped connection, as before.

The cost is the unit of authentication. A lane must let its receiver authenticate each datagram alone, so its cipher runs once per packet — 1 400 bytes at the ceiling, less once the path MTU shrank the datagram. The current per-decision measurement in [Benchmarks](benchmarks.md#where-mhd-wins-and-where-it-loses-2026-11-19) owns the clean-path CPU, memory and throughput readings; the historical seal-floor runs remain in [HANDOFF-archive.md](../HANDOFF-archive.md) §4.522–§4.530. `MOLEHILL_MHD_SEAL=0` does not remove the cost, it **moves** it: without the lane root a later stream falls back to its own handshake and is sealed as records.
  A later stream on a registered lane also says so on the wire (`DERIVED_REGISTERED_SELECTOR`, `0x04`):
  sealing a stream means there is no handshake to carry the hello, so without that byte every open waited for an
  acknowledgement the plain path had already stopped waiting for — one round trip per channel, measured at
  200 213 µs against 24 µs once the claim is made. A claim the server cannot honour refuses that stream, not the
  lane, which is the same trade the plain selector takes.
- An `mhd` stream's reader and writer use lock-free per-stream atomic wakers, so
  parking neither takes the connection lock nor joins a shared list with the
  other streams. A write takes the connection lock once for both its
  open/closed check and queue admission; a sealed frame opens into one reusable
  per-connection plaintext buffer. The in-flight recovery records are a sorted
  slab with tombstones and a moving head rather than a tree node per packet:
  lookup and range scans binary-search it, cumulative acknowledgement retires
  from the head, and compaction runs when tombstones outnumber the live records.
  A per-stream end-offset heap keeps byte-prefix confirmation local to the
  ranges that prefix reaches instead of walking the table.
- The AES-GCM seal of a bulk record runs **off the pump's serial path**. A pump
  builds a run of up to `SEND_RUN` packets into one of two buffers without sealing
  it, hands it to a per-lane `mhd-seal` thread, and posts the run it handed over a
  pass earlier — so one run's seal overlaps the next run's build and send. Only a
  sealed record whose stream has been acknowledged and whose flight is wide is
  deferred; an opening or small-flight record is sealed in the pump, because its
  seal is a fraction of a microsecond and the handoff round trip would be latency
  on the packets that must not wait. The wire is unchanged: the deferred packet is
  byte-identical to the inline one. A lane that never defers a run never starts
  the thread.
- The same pipeline runs on the way **in** for a bulk batch. A pump receives a
  batch (up to `SEND_RUN` datagrams in one `recvmsg`), plans it under the
  connection lock — which sealed stream frames this connection already holds a
  key for — hands it to the lane's `mhd-open` thread, which opens those payloads
  in place in the receive buffer, and applies the batch in arrival order while
  the next batch is being received. Only a burst of eight or more sealed frames
  is deferred; a small batch (a request, a response, a handshake) is applied
  where it lies, so a ping-pong flow never waits for a thread.
- A small stream has its own room and its own timer, and both are keyed on the flight rather than on the
  lane. The peer's credit is one number for the whole connection, so a bulk stream whose visitor stopped
  reading freezes it and every other stream's room goes to zero; the lane keeps eight payloads of a bulk
  writer's budget back for any stream whose *unacknowledged flight* is small, and the receiver accepts exactly
  that much past its own frontier — inside the second window `MAX_BUFFERED` already holds. The same predicate
  decides the retransmission timer: a packet with a small flight behind it is declared lost on the path's own
  round trip, with none of the 9/8 reordering allowance and none of the backoff, because nothing can be
  reordered behind it and one datagram costs one datagram to send again. What this fixed was measured: a
  long-lived interactive stream stopped for **105 seconds** when one bulk reader stalled, and a 20 Mbit/s rate
  step read p99 4 946 ms against the control arm's 502 until the timer was keyed the same way.
- A lane's window never closes on a loss, and it does not freeze where the first drop landed either. Three phases:
  the clean path's **open** phase, in which every acknowledged byte buys a byte of window (the flight doubles per
  round trip); the **additive** phase a loss moves it to, one payload per window acknowledged; and **recover**, in
  which the lane probes upward exponentially again on evidence that the window, not the path, is the limit. A
  threshold loss — three packets behind the largest — is what reordering looks like and is never charged to the
  window; the evidence, not the loss declaration, decides when exponential growth returns. The evidence is
  re-read on every acknowledgement: no queue in the round trip (`pacing_needed` — the smoothed round trip at its
  minimum and the socket not posting twice what the peer confirms), the writer refused by the window itself
  rather than by credit or the buffer, and a declared-lost share under 15 % of the last window's worth of
  confirmed plus lost bytes (a lane starts at 100 % because it has no sample yet). Heavy loss therefore stays
  additive, and no phase ever cuts the window: a loss is repaired by retransmission, not charged to the pipe. A
  **repair is admitted outside the window**, so a lane that is losing packets carries a flight several times its
  `cwnd` — measured at 2.3 MB against a 1.1 MB window on a 1 %-loss 20 ms path. The per-lane window line carries
  the phase (`phase=open|additive|recover`) and `loss_permille` beside the numbers that price it: `sent` against
  `ack`, `rep` as the share of what left that was a range already sent, `late` for acknowledgements that landed
  after the lane had declared the packet lost, and `refus`/`stop` for the bound or budget that ended the passes.
  The loss cells have **not** been re-measured under this rule: the 1 %-loss reading (0.73 Gbit/s against the TCP
  carrier's 1.94) and the 5 %-loss one (0.108 against 0.133) were taken under the old first-loss latch
  (`HANDOFF-archive.md` §4.501), and the A/B sweep the release record needs is still owed. What the code now
  guarantees is the shape: a clean path is unchanged, a single loss recovers in bounded round trips, heavy loss
  stays additive without collapsing the window.

- A lane's recovery is its own, and it is deliberately small. Every packet
  that carried stream data schedules an acknowledgement, and so does every credit
  change; there is no delayed-ack timer, so the block rides whatever packet the
  end builds next and a packet carrying only an acknowledgement takes no packet
  number (it can never leave a hole in the peer's number frontier). Loss is
  declared by a three-packet threshold, by a **later delivery** — a small record
  sent before one the peer has just acknowledged has had that whole round trip
  to arrive, so the acknowledgement declares it lost with no reorder allowance
  (RACK's delivery-time rule; a record merely reordered behind the later one is
  re-sent once, in place, and the receiver drops the duplicate by offset) — or
  by a reorder window measured from the peer's frontier, whichever names it
  first. The timer is armed at that window's
  deadline — 9/8 of the round trip after the oldest unacknowledged record, the
  path's own round trip for a small flight — so the age rule runs when its
  evidence does, instead of first running at the retransmission timeout and
  finding the whole window stale at once. A firing then declares what has crossed
  its bound; one that finds nothing stale, or that follows a firing the peer
  answered nothing to, re-sends **one** oldest range as a probe and climbs the
  exponential retransmission timeout, so a silent path is probed once per RTO
  and a probe cannot multiply what is in flight. A call before the connection's
  own deadline changes nothing: the pump calls the timeout path on every
  millisecond read-poll wake while a stream is open. **A packet number names a
  record; a salt names the transmission.** A retransmission — of data or of a
  finish — re-sends its bytes under the record's own number, with a fresh
  64-bit salt for the AEAD nonce, so the receiver's cumulative frontier walks
  past the hole and retires every record below it whatever stream carried it
  (v6.2: the salt rides every numbered packet's header). The receiver remembers
  out-of-order numbers as **runs**, so the two runs an acknowledgement carries
  can name arrivals anywhere in the flight rather than only the first few
  hundred numbers above the frontier. While a stream is live
  the pump wakes at most a millisecond apart — that
  is what keeps the worst fresh-stream open at 2.6 ms instead of 21.5, at a cost of
  about 2 % of a core per idle lane — and it sleeps on a timer when every stream
  has ended. Stream ids are monotonic: the minter skips an id a live stream still
  holds, and a packet arriving for a retired stream is dropped and gives its window
  back rather than opening a new one.

- The server feeds accepted streams into the same pool/pairing logic used for plain channels.
- Per-stream framing is identical to the plain path (the service prologue, then the `StartForward*` command), which keeps the stream path and the connection path testable against each other.
- The framing engine is maintained in-repo (`src/mux/`, vendored from rust-yamux 0.14 — wire-identical with the yamux specification; the vendoring rationale and its per-lever outcomes are recorded in HANDOFF.md "What landed" / "Optimization route"). It carries only the TCP carrier; `mhd` has its own stream engine. It is tokio-native (tokio IO traits, no compatibility shim on the data path) and auto-tunes each stream's receive window towards the bandwidth-delay product, avoiding the fixed-small-window throttling known from stock yamux deployments.
- yamux opens outbound streams lazily (the SYN flag rides on the first outbound frame). Because this protocol is server-speaks-first, the client driver kicks each fresh stream with a zero-length write so a read-only pooled stream is announced immediately.
- A stream's close is ordered **behind that stream's own queued data**, ahead of other streams' only. The connection keeps a bookkeeping queue for bodyless frames (window updates, and closes for streams with nothing queued) so a control frame never waits behind megabytes of bulk payload — but a close for a stream whose frames are still queued goes to the data queue instead. A close that jumped its own data told the peer the stream had ended early and the frames behind it were discarded: measured as a stream delivering 950 272 of 1 048 576 bytes and then a clean EOF (`src/transport/mhd/pump.rs`, `a_multiplexed_stream_carries_four_streams_without_losing_bytes`). TCP hides that hazard behind its own socket buffer; a carrier that backpressures the mux exposes it.
- A stream's two users park on the connection's per-stream command channel independently, so each has its own waker slot: a *reader* waiting to queue a window update and a *writer* waiting for send credit would otherwise share one slot, and the later park would erase the earlier one's waker — a writer that then never wakes until an unrelated resize happens to notify, which stalls every visitor on that tunnel. The reader's park lives in its own slot (`Shared::reader_park`) and the connection wakes both when a command leaves the channel.

A plain (unmultiplexed) data channel is a transport connection of its own: nothing
is multiplexed and each visitor connection pays the full connection setup (TCP
connect plus, with `data_enable`, the fixed KK handshake). That is a design trade-off, not
a performance claim — the measured comparison lives in
[Benchmarks](benchmarks.md#what-each-configuration-choice-costs-per-decision-measurements).
Two things still open such channels: a transparent claim's lanes, and every
channel of a build without the `multiplex` feature; a forwarding service in the
default build always multiplexes.

### Transparent (L3) services

A transparent (L3) client reverses the ownership of the public endpoint. It is
a run mode of its own — `[transparent]`, lowered into the very `ClientConfig`
the forwarding path runs on (`TransparentClientConfig::lower`), so nothing
below this line has a second code path to follow: one `ServiceType::Transparent`
service per claim, and the client engine is the same one. Each such
registration declares `ServiceType::Transparent`, and its `bind_addr` is a
public `ip:port` the **client claims** rather than a listener the server binds:
`bind_service_endpoint` returns `BoundEndpoint::Transparent` (nothing to bind),
and the address's uniqueness is kept by a server-wide claim — `Registered::claim`,
a `Claim` value held for the lifetime of the registration — so a second client
claiming the same endpoint is rejected with a precise reason instead of silently
stealing the first one's visitors.

**A lane leaves its claim by agreement, and each side's mark has a bound.** The dialer decides a lane should go — a handover, a lend to a busier claim — and asks the peer to stop placing new flows in it; the peer marks the slot `peer_draining`, stops placing, and answers whether it is already empty. The dialer then marks its own slot `draining` and the lane ends when the flows it already carries are done; only then does the slot go back to the pool. Both marks are therefore "this lane takes no new flow until further notice", and both used to be checkable only by the *other* end's cooperation — so a lost cancel, or a wake nobody received, left a mark on a healthy lane for ever: every new packet for that claim was dropped, the lane read held and idle, and only a rebuild cleared it (`HANDOFF-archive.md` §4.552, §4.553). Each mark now has a bound of its own: the dialer's wait registers before it checks and re-checks every five seconds, and a peer's drain is a **lease** — its own budget is thirty seconds, so a mark nobody renewed for forty-five has nobody waiting on it, and the slot takes flows again. The counters say which case it was: `unclaimed` is a packet no claim registers yet, `no_slot` is a registered claim whose members all refuse, and the per-slot line carries `draining` / `peer_draining`.

A claimed endpoint is carried by a **lane set** — one or more data channels, each
a *lane* of the claim, and each a carrier connection of its own (a claim never
multiplexes) — and it moves **batches**, not packets: the device
is drained until it runs dry or has yielded 32 frames, every packet is framed
where it is read into its lane's buffer, and the run of frames is handed over and
written as one unit. The reader then yields before the next batch, so a
continuously busy device cannot monopolize the worker that serves interactive
flows and rebuilds. That is the same lever as a WireGuard super-packet, one layer
up: the far side still reads one frame at a time, while the carrier pays one
header, one acknowledgement and one syscall per *batch* instead of per packet.
Because the flush happens the moment the batch ends, the first packet of a burst
waits for nothing — the batching only collects what was already queued. A claim
with one lane pays that batching and nothing else: it has nothing for a
multiplexer to multiplex, so a frame on every packet would buy nothing (see
[Benchmarks](benchmarks.md#the-transparent-l3-wire-question-the-acceptance-harness)).

How a claim's lane set is opened, held and repaired:

- The client opens the claim's **lane count** in one go the moment its
  registration is accepted. The count is derived, not written per claim:
  `[transparent.data].tunnels` is one budget of connections for all claims,
  divided equally among them and never below one
  (`TransparentClientConfig::claim_lanes`), so a client that writes no budget
  gets `DEFAULT_CLAIM_LANES` (two) per claim. No multiplexer sits above a lane:
  a `tcp` lane is a TCP connection, a `mhd` lane an mhd session. A transparent
  lane opens with the eight-byte service + lane prologue; every other data
  channel keeps the four-byte service prologue, so the server knows which
  service — and therefore which endpoint — a lane carries before the first
  packet.
- The server answers each channel with
  `DataChannelCmd::StartForwardTransparent(format)` (tag 3 plus one format
  byte), and from then on it carries IP traffic framed `[u32 length][frame]` in
  both directions by `IpTraffic` (`src/protocol.rs`). The format is fixed for
  the claim: `Ip` is one bare IPv4 or IPv6 packet per frame; `Vnet` is the Linux
  device's whole frame — the 10-byte virtio-net header followed by the packet
  or GSO super-frame. A pair of Linux devices negotiates `Vnet`, preserving the
  GSO fast path; any pair with a plain-IP device negotiates `Ip`, and the Linux
  side converts at its boundary (`src/transparent/frame.rs`): it splits a GSO
  super-frame into checksummed IPv4 or IPv6 segments on the way out, completes a
  `NEEDS_CSUM` packet, and prepends the zero virtio-net header on the way back
  in. The frame travels **whole** in `Vnet` mode: a `NEEDS_CSUM` frame only
  checksums with its header present, and a super-frame only re-segments at the
  far end when its `gso_size` arrives intact. There is no address tag, because
  the addresses are inside the packet; a zero-length frame, or one shorter than
  the header its format requires, is a protocol error rather than an empty
  packet.
- The server supervises the set, and it is not told the set's width: the
  channels the client opens *are* the set, and the hub discovers the width from
  the lanes that actually join, widening by one whenever a join finds every
  slot taken. While a claim still has another member, a lane that ends keeps its
  slot — a replacement inherits it, so the packets placed in it resume there
  while the surviving lanes are untouched. Losing the **last** member removes
  the claim's routing entry; the replacement then starts a fresh entry and
  restores the `Ip`/`Vnet` format from its start command before routing resumes.
  A format that disagrees with an existing entry is refused before the lane
  takes a slot. Every lane that ends is replaced (the same
  `DataChannelRequest` path a UDP worker's replacement takes), the claim staying
  held while it waits. The server publishes a transparent claim's new channel
  queue before acknowledging its registration; the claim has no public listener
  and requests no lane before that acknowledgement, so this closes the window in
  which an immediately opened lane was closed as an unknown service. A service
  ignores drop reports for two seconds after a rebuild: the old transparent task
  reports its own teardown as `ServiceDropped`, and that stale report must not
  replace the handle the rebuild just registered. A channel that arrives after a
  lane ended is paced: 250 ms
  (`TRANSPARENT_REPLACE_BACKOFF`) before the start command is written, so a peer
  that cannot serve it is not polled in a tight loop.
- Which lane a packet rides is decided **per flow**, and the decision is kept:
  a flow is placed once, on its first packet, into the least-loaded live slot,
  and the hub's placement table (`ClaimSlots::route`) is what routes every
  later packet of that flow. The hash (`src/transparent/flow.rs`, over the
  protocol and the two endpoints sorted — address bytes, then port) is the
  *tie-break* between equally loaded lanes, which is what lets both directions
  of a flow — and both ends of a claim, which see opposite ones — agree without
  a word on the wire. Per *flow*, never per packet: each lane is one ordered
  carrier, so a flow that stays on one lane arrives in the order its sender
  wrote it, while a flow dealt out packet by packet would be interleaved across
  carriers that drain at their own speeds and injected — by the far end, which
  injects what it reads — out of order. A flow whose lane dies is **not moved**:
  the dead lane's slot stays in the set, so its flows are dropped (and counted
  `no_channel` on that slot) until the replacement joins it. Moving them would
  reorder them against what the dead lane had already delivered.
  The table is what makes a lane change safe: a lane joining, or one being lent
  to another claim, cannot move a flow that is already talking, and a *new* flow
  never lands in an empty slot. An entry is forgotten after 60 s of silence in
  either direction (`FLOW_IDLE_EVICTION`, the same number as the UDP peer
  mapping), which is safe because a flow that quiet has nothing in flight to
  reorder; past `MAX_TRACKED_FLOWS` a new flow is placed by the hash alone, so a
  visitor cannot grow the table without bound.
- Lanes are lent, and the flow count is what decides. The configuration
  gives every claim an equal share of `[transparent.data].tunnels`, which is the
  right starting point and the wrong steady state. Once a second the client's
  allocator
  (`src/transparent/lanes.rs` decides, `LanePool` in `src/core/client.rs` reads
  the hubs and dials) moves at most **one** lane, from a claim that has a lane
  with no flow in it and more than one lane, to the claim furthest from a lane
  per talking flow. A lane is only asked to end when it holds **no** flow at
  all — the condition `Routes::retire_lane` re-checks under the hub's lock — and
  the receiver's lane is dialed only once the donor's has actually ended, so a
  swap never holds more carrier connections than the budget at any instant (the
  server's valve and the operator's bill both see a swap, not a growth).
  `[transparent.data].lend = false` turns the moving off and leaves the equal
  split static; everything else about the claim — its lanes, its placement, its
  replacement bookkeeping — is the same, which is what makes the key a usable
  control in a measurement rather than a second code path.

  **The allocator is a starting policy, not a performance lever, and that is
  measured rather than assumed.** Four rules were tried against a paired
  `l3-pair` run and none reached 0.75 of a four-tunnel forwarding pool (the
  default is 0.519 of it): ranking by flows, ranking by packets per lane, a
  thresholded form of the latter, and letting a claim lend its *only* lane when
  it carries nothing. Two of them cost the lossy cell outright (0.615 and 0.0002
  of the four-tunnel arm) and the reachability relaxation cost it 36 %. The
  reason is the shape of the demand: `shortfall` counts **flows**, and a flow
  table holding a thousand short connections is short of a thousand lanes for
  ever — an entry survives `FLOW_IDLE_EVICTION` past its last packet — so the
  claim that is merely talkative outranks the one carrying the bytes (7.1 M
  packets per lane against 2 305) and wins every plan. What moves throughput is
  the **budget**, set in configuration: a claim at one lane carries 2.35 Gbit/s,
  at two 3.28, at four 5.19, with the interactive SLO paying for the last step
  (benchmarks.md, "the L3 data path"). Re-litigating the allocator has been
  measured to be a dead end; the record is in HANDOFF.md, "shortfall counts
  flows" and its neighbours.
  Two consequences: **a single flow cannot be sped up by more
  lanes** — its packets have to stay in order, which is why placement pins it to
  one lane — so the parallelism a claim gains is per *flow*, and the target is
  one lane per talking flow; and a claim is never reduced below one lane, which
  is what keeps it reachable. The signal is the placement table's own per-slot
  `flows` count, so what the allocator sees is what the router does.
  **What caps a claim is neither the allocator nor the per-packet path.**
  Measured on the same shape: L3 spends 0.58 s of CPU per carried Gbit against
  the forwarding path's 0.98, its lane pumps are idle three quarters of the time,
  and four times the flight (`WINDOW_FLOOR`), four times the device drain width
  and a sixty-packet TUN queue each leave throughput inside the run's own noise.
  The term that moves is the one the *visitor's* TCP pays: through a claim it
  pays the **tunnel's** round trip (3.6 ms measured, against a 1.4 ms carrier
  estimate and 0.14 ms on the forwarding path, which terminates the flow
  locally), and a window-limited flow gets `window ÷ that round trip`. A claim
  therefore carries what its visitor's flows keep in flight over the path, and
  its two lanes are a starting share of a budget rather than the thing to
  optimise. The measurement record is HANDOFF.md, "The structural hypotheses,
  measured".

Both ends run the same hub
(`src/transparent/hub.rs`): one reader per TUN device, a **lane set** per
claimed endpoint — the data channels carrying it, one bounded queue each, one
slot of the set each — and an endpoint table that decides which packet belongs
to which claim. A slot outlives the lane that held it: a replaced channel
takes the slot its predecessor left, so the routing target of a packet never
moves when a channel does. They differ in the end they inspect:

- the **server** routes by **destination**: its host routes the claimed address
  into its device, so the packet the kernel hands it is one whose *destination*
  the claimed endpoint names (`Direction::Destination`);
- the **client** recognises its return traffic by **source**: its host *is* the
  claimed address, so what it reads from its device is what its own kernel
  emitted *from* that address (`Direction::Source`).

A packet that carries a port matches the exact `(ip, port)` entry. A packet with
no port to route by — ICMP, and the fragments after the first, which carry no
transport header — matches on the address alone, and only when exactly one
service claims that address: with two services on one address there is nothing
to choose by, so it is dropped rather than guessed. A packet the device produced
that belongs to nobody is counted (`unclaimed`) and dropped; nothing is logged
per packet.

The claim is re-checked on the way in, in both directions. What comes off a
channel is parsed and matched against the endpoint that channel carries before
it is injected into the local kernel, so a compromised or buggy peer cannot
steer traffic into an arbitrary local address. On the client that check doubles
as an allow-list, because the client is the end that owns local addresses.

The daemon installs no route, policy rule or firewall
rule on any platform. On Linux it creates a missing TUN device first and then
attaches to it (an existing device is used as it is), verifying what it
depends on: the device must exist on both ends; on the client, every claimed
address must be one the host carries and `rp_filter` (the device's and `all`)
must read 0; on the server, a registration is rejected if the device cannot
be created or opened, or `ip_forward` is off. The interface check reads `/proc/net/dev`,
not `/sys/class/net`: sysfs is not filtered by network namespace, so a daemon
in its own namespace would see the host's devices and miss its own.

The one host state the daemon creates is the device itself — and, on the
client, the claimed addresses that are not already on it — which is exactly
what macOS already does (a utun and its addresses) and what the Windows server
does for its adapter. An existing device is left as it is (pre-create it to
choose its MTU), and an address already assigned is left alone. Everything
around them — the pf rule, the routes, the policy rules and forwarding — is the
operator's on every platform. The recipes are in
[Deployment](deployment.md#transparent-services).

IPv4 and IPv6 are both carried. The IPv6 parser
walks the common extension-header chain (Hop-by-Hop, Routing, Fragment,
Destination Options, Authentication Header, Mobility, HIP and Shim6) under both
a packet-length bound and a header-count ceiling; TCP/UDP ports are read when
the transport header is reachable, while ICMPv6, ESP, and the non-first
fragments are routed by address alone. IPv6 jumbograms are rejected, as is an
extension chain that runs past the packet. A packet whose version is neither 4
nor 6 is dropped and counted (`not_ip`). A claim's lane set is spread **per
flow**, so the claim's throughput is the sum of its lanes while one flow still
cannot exceed one lane; a lane that dies takes its flows' packets with it until
its replacement joins the slot, and a portless packet (ICMP/ICMPv6, a later
fragment) hashes on its addresses alone, so the fragments of one datagram can
take different lanes — IP reassembly is order-insensitive, which is what makes
that safe. And the
network stays the operator's: nothing here installs a route, a rule or a
netfilter rule. `MOLEHILL_L3_STATS=1` prints the data path's cumulative
counters (`forwarded`, `dropped(not_ip, malformed, unclaimed, no_channel)`,
`channel_errors`) once a second per data path, and one line per lane slot of
every claim on that device (`live`, `forwarded`, `no_channel`), which is how a
run is observed without logging per packet and how a lane set is told from a
stack.

## UDP

The visitor-facing socket has **one reader**: a single task takes one datagram per
`recv_from` and the affinity table picks the channel, "so a single reader also
means one slow worker can never stall other peers". Its capacity is therefore a
property of the pool, not of the worker set — measured, the then-current
`udp_workers` at 1, 2 and 4 carried 1.14, 1.00 and 0.98 Gbit/s of 1400-byte datagrams, with 16 or 64
visitors alike, and the datagrams beyond that are dropped rather than queued
without bound (`MOLEHILL_UDP_STATS` counts them; the measurement is recorded in
HANDOFF.md, "D27's evidence, measured"). `transport::udp_batch`'s `recvmmsg`
batching — used by mhd's socket loop — is the lever if that ceiling ever needs to
move; this reader takes one datagram per syscall.

UDP services are forwarded over the same data channels, framed with a small header (source address + length). On the server side, each peer is pinned to one data channel by the session-affinity table above. On the client side, a per-service hub maps every peer address to exactly one local forwarder socket for the peer's whole session — the `(ip, port)` tuple the local service sees stays stable across channel re-sharding and channel loss — and pins the peer's outbound traffic to the channel its inbound traffic arrives on, falling back to any live channel when that one died. An idle forwarder is cleaned up after the mapping's lifetime, which follows the peer's own largest observed gap (four times it, clamped to 30-300 s); re-binding after that changes the local source port, which stateful protocols notice as a new session. Datagrams larger than the service's `udp_buffer_size` are dropped in-stream while the channel stays usable. All queues enqueue with `try_send` and drop on overflow: UDP semantics, and a single slow peer can never stall others sharing the channel.

### UDP drop counters (`MOLEHILL_UDP_STATS`)

The visitor-datagram reader never blocks: a full worker queue drops the
datagram (what UDP peers already tolerate) rather than head-of-line blocking
every other visitor, and the reader separates "no data channel is ready yet" —
the registration/reconnect window — from queue pressure. Both drops were
previously visible only as `debug!` lines, so "is the queue depth right?" could
not be answered with evidence.

With `MOLEHILL_UDP_STATS=1` the server logs one
`udp-stats: affinity table and per-worker pinned peers` line a second per live
pool, carrying the service endpoint, the affinity table's live size
(`affinity`), its cumulative TTL evictions (`evictions`), the live worker count
and each worker's `pinned` peers (the peers whose affinity entry points at it)
as `worker:peers` pairs, plus the cumulative `queue_full` and `no_worker` drop
counters separately; being cumulative, per-second rates come from consecutive
lines. The pinned counts live on this line rather than a line of their own:
they *are* the affinity table, cut by the channel each peer is pinned to. The switch is independent of
`MOLEHILL_MHD_STATS` because a run can exercise
the UDP path with no mhd session in existence. The runner records whichever
`MOLEHILL_*` switches a run inherited in its results meta (`instrumentation`),
so an instrumented run is never mistaken for a clean one.

### mhd datagram size follows the path MTU

A mhd datagram is one UDP packet, and UDP does not negotiate a path MTU the way
TCP does: Linux's default `IP_MTU_DISCOVER` for UDP fragments an oversized
datagram instead of reporting an error, so a 1400-byte mhd datagram on a
1280-byte path becomes two fragments and **one lost fragment costs the whole
datagram** — a 1 % fragment loss becomes ~2 % datagram loss, which at the
carrier's ARQ cost is the difference between working and not (measured on
`loss1_mtu1280`: the mhd arm goes from 0.37 Gbit/s to zero while the TCP arm is
unaffected, because the kernel does this arithmetic for TCP).

Each session therefore reads the kernel's path MTU (`getsockopt(IP_MTU)` on a
throwaway socket connected to the peer, or `getsockopt(IPV6_MTU)` for an IPv6
one — an option `nix` does not name, so the crate declares `Ipv6Mtu` itself with
that crate's `sockopt_impl!` macro and no `unsafe`) and shrinks its datagram
size to fit, before the pump drains any application data and again once a second
while the lane is awake (and before the first pass after any longer idle), because a session outlives the path it started on. The
size is **shrink-only**: a later probe reporting a larger path is ignored, so a
route change cannot oscillate the segment size, and a session that needs a bigger
datagram starts a new session. A path that refuses an oversized datagram outright
(`EMSGSIZE`, where `DF` is in force or a platform refuses instead of fragmenting)
is handled the same way on Linux: the session shrinks to the 1280-byte path's datagram
(1 232 bytes for IPv6, 1 252 for IPv4) and carries on rather than ending the lane.
The session's size is what drives the things that depend on it: stream frames
chunk at that size (a sealed frame one tag smaller), and the pacer's token budget
is spent in datagrams of that size. The fixed buffers and the reserve constants
stay at the engine's 1 400-byte ceiling.

Two limits worth knowing: the probe answers only on Linux, the one platform
where the dependency it needs is declared — elsewhere a session keeps the
previous behaviour and relies on kernel fragmentation, which is also what an
oversized datagram does on any path whose MTU cannot be read; and the size is
never *grown*, so there is no configurable MTU: the engine's 1400-byte default
is the ceiling. The `EMSGSIZE` shrink, like the probe, exists on Linux alone. A probe that answers below the smallest frame the carrier can
build (60 bytes) is ignored rather than obeyed, and the per-lane window line
prints the session's current `datagram`. The `#[ignore]`d netns test
`ipv6_path_mtu_clamps_on_a_shrunk_loopback` asserts that both ends of a live pair
on a 1 280-byte loopback land on 1 232 bytes; `just test-netns` runs it in a
fresh network namespace (it needs `unshare -n`) and it fails loudly where the
loopback was not shrunk.

### What a mhd lane does with its own rate

Three bounds decide how fast one lane puts bytes on its wire, and they are
products of the path rather than constants chosen for the fastest one.

**The window** (`cwnd`) is grown by acknowledgements in the phases above (open,
additive, recover) and is never cut — neither on a threshold loss nor on a timer
loss: three packets behind the largest is what reordering looks like, and halving
for it would throttle a lane that lost nothing. The recovery evidence, not the
loss declaration, decides when exponential growth returns. Its ceiling is the
larger of two products of the path, capped at `MAX_CWND`: `WINDOW_FLOOR` per
millisecond of measured minimum round trip — 2.1 Gbit/s at any round trip, and
what keeps a short path from being given a deep standing queue — and **twice the
delivered bandwidth-delay product**, `2 × delivery × raw minimum round trip`.
The second term is what lets a lane follow a fast path; the first alone caps it
at 2.1 Gbit/s however clean the path is. The product uses the *unclamped*
minimum round trip: the timers keep their one-millisecond floor, but a window
sized from that floor would be twenty times the real product on a
fifty-microsecond loopback path. Both terms read the *minimum* estimate, never
the queued one, so a queue cannot raise its own ceiling.

**The rate** is spent by a pacer in the pump. On a path with no queue it posts
from a token bucket at the larger of `cwnd / srtt` and 5/4 of the rate its
acknowledgements demonstrate. The demonstrated rate is a **windowed maximum**
over two round trips: a decayed estimate would ratchet itself down whenever the
drain phase spent less than the measured rate. The bucket engages when the
smoothed round trip rises above the minimum, **or when the lane posts payload at
more than twice the payload rate the peer confirms** — compared payload against
payload, because a small-packet flow's framing is about as large as its payload
and a wire-rate comparison read a clean 64-byte request/response flow as a
flood, engaging the pacer on a lane with no queue. A drop-tail shaper can lower
delivery without raising RTT, and an RTT-only gate let a lane flood the hop
until the
control channel's heartbeats timed out. While engaged, the rate is 3/4 of
confirmed delivery, not the window's larger allowance: that allowance is what
filled the queue. Pacing at exactly the delivered rate keeps a drop-tail hop
**permanently full**, which the carrier cannot see and which starves everything
else on that hop — the control channel is its own socket there, so each packet it
loses costs it a retransmission ladder and a visitor's pairing waits seconds for
a channel open. A path with no queue is left unspaced, because an unconditional
pacer measured 30 % of a clean lane's throughput.

**The buffer** is bounded by *time*, not by bytes: a writer stops when the lane
already holds two bandwidth-delay products of the path it is actually on. The
credit window and `MAX_BUFFERED` are byte counts chosen for a fast path — sixteen
mebibytes of credit is four milliseconds of a thirty-gigabit path and one and a
quarter seconds of a hundred-megabit one — so a stage that narrows the path under
a bulk stream would otherwise hand the lane a backlog that takes tens of seconds
to drain.

**Socket buffers are read back, not requested.** A lane asks the kernel for
32 MiB of send and receive buffer, and a `setsockopt` that succeeds is not a
buffer that was given: Linux clamps both to `net.core.rmem_max` / `wmem_max`,
which a stock host leaves at 208 KiB — a hundred and fifty times smaller than
the ask — and reports success. The carrier therefore reads the granted pair back
after setting it (`src/transport/mhd/pump.rs`), logs it once per process at
`INFO` when it fell short,
and exposes it to the tests as `mhd_socket_buffers()`, which the integration
suite prints beside a truncated visitor: whether a burst had room, or was
dropped into a quarter-megabyte queue, is otherwise invisible from a log.
The 265 MiB four-lane RSS cell is a workload-dependent upper bound, not the
default footprint — a local 10 s / 8-flow probe peaked at about 15 MiB.

Two rules keep one stream from owning a lane. A stream that has posted
`REPAIR_LIMIT` repairs with **no byte of its own frontier confirmed** stops being
picked, because a peer that retired a stream acknowledges nothing and the repairs
would otherwise be re-queued for ever while every other stream waits behind them;
the budget restarts the moment the frontier moves. And repairs are offered ahead of
new data only while that budget holds, which is the same rule seen from the other
side.

## Heartbeat

The server **declares** its cadence: `Ack::SessionOk` carries the configured `[server.control].heartbeat_interval` seconds, or the adaptive tier when it is unset (30 s up to 8 sessions, 60 s up to 32, 120 s above), and it sends one `HeartBeat` command per session on that cadence (`0` means it sends none).

The client **derives** its timeout from that number — `max(10 s, 2 × interval + 5 s)`, two missed beats plus slack — and there is one timer per session, not per service. A configured profile `heartbeat_timeout` is an explicit constraint: a value at or above the derived floor is honored, a value below it is refused with both numbers, because it would declare a healthy server dead and reconnect on a loop. `0` disables the check; a session with neither a declared cadence nor a constraint has no timeout.

## Hot reload

When the config file changes, the watcher compares the old and new configs: general changes (Noise keys, addresses, data-plane settings) trigger a full restart of the instance. The server's block is process-level, like the L3 client's: any edit inside it is a general change, so a server restarts rather than diffing — it owns no per-service configuration, and an edit that produced no event would leave it running on the old whitelist and listeners with nothing in the log. Client service-level changes are applied without restarting the session:

- an **added** service (or one whose service block changed) is registered on the session that owns its endpoint — the session is created if this is the first service to dial it, and a re-registration on the same session keeps the service's id so the server takes the previous endpoint over;
- a **removed** service is deregistered (`Deregister(service_id)`): the server drops that service's listener and releases its public port, while the session and its other services are untouched;
- a service whose **server profile changed** is deregistered from the session it left and registered on the session that owns the new endpoint.

A service the server reported dropped (`ServiceDropped(service_id)` — its listener could not be served any more) is re-registered on the same session, which rebuilds its channel pool.
