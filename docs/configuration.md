# Configuration

`molehill` picks its run mode from the configuration file: at least one of
`[server]`, `[client]` or `[transparent]` must be present, as in the
[Quickstart](../README.md#quickstart). A file may carry more than one block,
but then the mode must be chosen with `--server` / `--client` /
`--transparent`; without a flag the process refuses to guess. A host that wants
two roles runs two processes.

Ready-to-run configurations, systemd units and container deployments live
in [Deployment & examples](./deployment.md).

See [Transport](./transport.md) for the Noise keypairs and the data-encryption switch.

Page index:

- [How to configure](#how-to-configure)
- [Deployment topologies: 1-N, N-1 and N-N](#deployment-topologies-1-n-n-1-and-n-n)
- [Choosing your configuration (decision tree)](#choosing-your-configuration-decision-tree)
- [Dynamic service registration](#dynamic-service-registration)
- [Multiplexing (`multiplex` feature)](#multiplexing-multiplex-feature)
- [Transparent (L3) services](#transparent-l3-services)
- [Logging](#logging)
- [Tuning](#tuning)
- [Status API](#status-api)
- [Examples & deployment](#examples--deployment)
- [Usage notes](#usage-notes)
- [Troubleshooting](#troubleshooting)

## How to configure

The **client owns the service definitions** and the server owns only the
policy:

- The client declares each forwarded service in its own config — including
  the public address it should be exposed at (`remote_bind_addr`).
- The server has **no** per-service configuration. When a client connects, it
  registers its services at runtime; the server validates every registration
  against its `allow_ports` whitelist before exposing anything.
- A client and a server authenticate with their Noise keys: the server
  authorizes each client identity by its static public key and port scope, and
  a client declares each server it dials as a named profile.
- Every configuration file starts with `config_version = 2`. Version-1
  configurations are not read; see
  [Migrating from v1.0 to v1.1](#migrating-from-v10-to-v11).

A process runs in exactly **one** of three modes, and the file says which:
`[server]`, `[client]` (forwarding) or `[transparent]` (L3 — see
[Transparent (L3) services](#transparent-l3-services)). A mode is a property of
the *process* — its capabilities, its sockets, its TUN device — so a file
carrying two blocks needs a flag to pick one, and a host that wants two roles
runs two processes. `--server` / `--client` / `--transparent` override what the
file says.

A typical setup:

1. Generate one X25519 keypair per host with `molehill --genkey` (see [Transport](./transport.md)); the keys are the client's identity. If you want the status API, generate its bearer token with `molehill --gen-token` (32 random bytes, lowercase hex).
2. Write `server.toml`: `[server]` with the `allow_ports` whitelist, `[server.control].bind_addr`, `[server.noise].private_key`, and one `[server.clients.<name>]` entry per client (its `public_key`, optionally its own `allow_ports`).
3. Write `client.toml`: `[client.identities.<name>]` (your private key), `[client.servers.<name>]` (the server address, identity and the server's public key), and one `[client.services.<name>]` block per service: `local_addr` (where your service listens), `remote_bind_addr` (the public endpoint) and `server = "<profile>"`.
4. Start the server first, then the client. Both run indefinitely; the client retries automatically while the server is unreachable.

### Server profiles and host identities

Every `[client]` block is the same model: a client holds named server
profiles (`[client.servers.<name>]`) and named host Noise identities
(`[client.identities.<name>]`), and each service names the profile it belongs
to with `server = "<name>"`.

```toml
config_version = 2

[client.identities.office]
private_key = "8JlJQXXN0lFqz5ghIjJRq3bfRiCDKJHuXxbfu5jIxWE=" # security-scan:allow documentation example key

[client.servers.edge]
control_addr = "203.0.113.10:2333"
data_addr = "203.0.113.10:2343" # optional; defaults to control_addr
identity = "office"

noise.public_key = "mEnUEACy9UrTBmwoCJb6fcKWBRdvfD9XzuBVsroOLFg=" # security-scan:allow documentation example key
noise.data_enable = true # default for services on this profile

[client.services.ssh]
server = "edge"
local_addr = "127.0.0.1:22"
remote_bind_addr = "0.0.0.0:5202"
```

- `[client.identities.<name>]` requires `private_key`: one host Noise private
  key, base64 32 bytes.
- `[client.servers.<name>]` requires `control_addr`, `identity` (naming an
  entry under `[client.identities]`) and `noise.public_key` (the server's
  key). It may also
  set `data_addr` (defaults to `control_addr`), `enabled` (default `true`),
  `tunnels` (pool width, default 4), `retry_backoff_max`,
  `heartbeat_timeout`, `carrier` (`auto` keeps the measured policy; `mhd`
  starts on the datagram carrier and still falls back; `tcp` never dials
  `mhd` for that server) and `noise.data_enable`.
- The profile owns every session-scoped setting: endpoints, identity, pool
  width, retry cap, heartbeat timeout, carrier and data encryption. A service
  cannot override them — a service block is only its protocol, `local_addr`,
  `remote_bind_addr`, `server`, `enabled` and the UDP keys. Services that share
  a server profile share one control session and its data pool.
- `enabled = false` on `[client.servers.<name>]` keeps every service on that
  profile declared but starts neither those services nor the profile's
  sessions; the services stay listed as `disabled`. Unset or `true` starts
  them. With hot reload, changing only this switch is applied as those
  services stop or start — it does not restart the client instance; any other
  profile key change still does. It is the off switch for one server in a 1-N
  deployment.
- `enabled = false` on a service keeps that service declared without starting
  it even when its profile is enabled; the status API reports it as
  `disabled`.

### Multiple clients on one server

A server can authorize several clients, each with its own Noise public key
and port whitelist:

```toml
config_version = 2

[server]
allow_ports = ["5202-5299"] # default for clients without their own list

[server.control]
bind_addr = "0.0.0.0:2333"

[server.noise]
private_key = "kQiSRtS3bs8BoGCJYgFnl1FLrTG1lV53Dj8jSjmg8tE=" # security-scan:allow documentation example key

[server.clients.laptop]
public_key = "zDdpcSQP+7Y5Mr+7UdEZMkz3gO6NGbQ1hko8/yt5knE=" # security-scan:allow documentation example key
allow_ports = ["5202"] # optional; defaults to [server].allow_ports

[server.clients.nas]
public_key = "6Dubgx25MX0g3d4dfpQ46wgNL7wu+ekWxQnv3yuJzWc=" # security-scan:allow documentation example key
allow_ports = ["5210"]
```

`[server.clients.<name>]` is required — the server has no default client
identity. Each entry requires `public_key` and may narrow that client's scope
with `allow_ports`. A client's Noise private key must be the private half of
an authorized `public_key`; one public key may name only one entry.

The handshake is one Noise KK handshake on the wire: the server reads the
initiator's first message once and tries the authorized public keys until one
authenticates. The matching entry is the whole client identity and selects
that session's port whitelist.

### Server ingress limits

The server bounds unauthenticated TCP ingress on its control and data
listeners with internal limits — there is no configuration key for them:

- A connection has **5 seconds from accept** to finish the transport selector,
  the optional Noise handshake and the protocol hello. A peer that stalls
  before the hello is closed at the deadline, so one slow connection cannot
  hold a task and a file descriptor for ever; the deadline is logged at
  `DEBUG`.
- At most **256** handshakes may be pending across all TCP listeners of one
  server, and at most **64** from one peer IP. A connection over either bound
  is closed at accept and reported once per process at `WARN` (later
  occurrences at `DEBUG`).
- The mhd (UDP) ingress has its own bounds: a per-stream 10-second
  crypto-and-hello deadline and a bounded connection table.

These are denial-of-service bounds, not capacity limits: a normal deployment
does not reach them, and a healthy run adds no log line for them. `--check` and
the status API report nothing about them.

### Secrets from files or environment

A token or private key may be written as `env:NAME` or `file:PATH` instead of
a literal. The value is resolved when the configuration is loaded, including
on reload; the error names the key that could not be resolved. Relative
`file:` paths are relative to the process working directory and one trailing
newline from the file is removed. This works for status tokens
(`[client.status].token`, `[transparent.status].token`) and every
`private_key`.

### Checking a configuration

`molehill --check <config>` validates through the same resolution the daemon
runs and prints the effective mapping: identities, server profiles (including
each profile's `enabled` state), endpoints, data transport, pool width, and the
service ↔ profile assignment (including each service's effective `enabled`
state). Secrets are masked. **What it refuses is what startup refuses**: a mode
flag whose block is absent (`--client` on a server-only file, and the reverse),
an address without a usable `host:port` (any listener bind or dial endpoint,
including `[client.status].bind_addr`), a status token shorter than eight
characters or containing whitespace, and a second enabled service claiming the
same public endpoint on the same server (same transport — TCP and UDP on one
port are two sockets; two different servers may expose the same endpoint). It
exits non-zero on any refusal, and honors `--server`, `--client` and
`--transparent` when a file carries more than one mode block.

`molehill --show-config <config>` prints the same effective view for
inspection. A `[transparent]` config lowers to explicit identities, profiles
and services internally, so its effective view shows those generated names; a
claim's profile prints `lanes=<n>` (its effective lane count: two per claim by
default, or the `[transparent.data].tunnels` budget divided among the claims),
never the forwarding pool's `tunnels`.

**Warnings.** `--check` and `--show-config` also write warnings to stderr
without changing the exit status or the stdout view: a `[server]` whose
`allow_ports` is empty or missing (every registration is rejected by policy), a
status token shorter than 32 characters (`molehill --gen-token` makes a
64-character one), and a config file readable by group or other (it can carry a
Noise private key and the status token; use `chmod 600`).

### Migrating from v1.0 to v1.1

The v1.0 configuration schema is removed in v1.1: a config without
`config_version = 2` is refused, and there is no compatibility mode. Rewrite
a v1.0 file:

- For a **server**: add `config_version = 2`; drop `[server].default_token`
  and `[server.noise].public_key`; add one `[server.clients.<name>]` entry per
  client with its `public_key` (the old `[server.noise].public_key`).
  `[server.noise]` keeps only `private_key`.
- For a **client**: add `config_version = 2`; add a `[client.identities.<name>]`
  with your private key; add a `[client.servers.<name>]` carrying the old
  `[client.control].default_addr` (`control_addr`), `identity`, optional
  `data_addr` from `[client.data].default_addr`, and the profile's
  `noise.public_key` from `[client.noise].public_key`;
  give every service `server = "<name>"`. The client-wide `[client.control]`,
  `[client.data]` and `[client.noise]` tables and the client-wide
  `[client].default_token` are gone, as are the service-level `remote_addr`,
  `token`, `retry_backoff_max` and `noise` overrides — move each of them onto
  the server profile it belongs to. Four keys have no home in the v1.1 client
  and are **silently reset** if they are not moved, so map each one explicitly:
  `[client.data].tunnels` → `[client.servers.<name>].tunnels`,
  `[client.noise].data_enable` → `[client.servers.<name>].noise.data_enable`,
  `[client.control].retry_backoff_max` → `[client.servers.<name>].retry_backoff_max`,
  and `[client.control].default_heartbeat_timeout` →
  `[client.servers.<name>].heartbeat_timeout`. The `data_enable` mapping is the
  one that changes a security property: an old `false` left behind becomes the
  profile default `true`, so write `data_enable = false` on the profile when the
  old config had it off. The transparent block's `[transparent.data].tunnels`,
  `[transparent.noise].data_enable` and `[transparent.control].retry_backoff_max`
  / `default_heartbeat_timeout` keep their names and meanings.
  `[transparent]` also needs `config_version = 2` and follows the token removal
  below.
- **No control token exists.** The control plane has no shared token: the two
  Noise key pairs (the client's `private_key` ↔ the server's
  `[server.clients.<name>].public_key`, and the server's
  `[server.noise].private_key` ↔ the client profile's `noise.public_key`) are
  the whole identity, and
  `[server.clients.<name>].allow_ports` is the authorization. A file that
  writes `[client.servers.<name>].token`,
  `[server.clients.<name>].token` or `previous_token`,
  `[transparent].default_token` or `[transparent.claims.<name>].token` is
  refused as an unknown field. Keep a token only for the status API
  (`[client.status].token` / `[transparent.status].token`).

A v1.1 client config after the rewrite:

```toml
config_version = 2

[client.identities.home]
private_key = "8JlJQXXN0lFqz5ghIjJRq3bfRiCDKJHuXxbfu5jIxWE=" # security-scan:allow documentation example key

[client.servers.edge]
control_addr = "203.0.113.10:2333"
identity = "home"

noise.public_key = "mEnUEACy9UrTBmwoCJb6fcKWBRdvfD9XzuBVsroOLFg=" # security-scan:allow documentation example key

[client.services.ssh]
server = "edge"
local_addr = "127.0.0.1:22"
remote_bind_addr = "0.0.0.0:5202"
```

And the matching server:

```toml
config_version = 2

[server]
allow_ports = ["5202"]

[server.control]
bind_addr = "0.0.0.0:2333"

[server.noise]
private_key = "kQiSRtS3bs8BoGCJYgFnl1FLrTG1lV53Dj8jSjmg8tE=" # security-scan:allow documentation example key

[server.clients.home]
public_key = "zDdpcSQP+7Y5Mr+7UdEZMkz3gO6NGbQ1hko8/yt5knE=" # security-scan:allow documentation example key
```


## Deployment topologies: 1-N, N-1 and N-N

Pairing is per edge: a `[client.servers.<name>]` profile names one server, and
that server's `[server.clients.<name>]` entry authorizes the client's Noise
public key. The three common shapes differ only in how many such edges share an
end. This section concentrates on 1-N, the shape for one client process that
must reach several servers; N-1 and N-N are summarized at the end.

The edges below are forwarding profiles (`[client]`). A transparent (L3)
client has no `[client.servers]` table: a claim dials the client-wide server
unless `[transparent.claims.<name>].remote_addr` (with an optional per-claim
`[transparent.claims.<name>.noise]`) selects another. The same key, upgrade
and per-edge rules apply there; its connection count is the lane budget
described under [Transparent (L3) services](#transparent-l3-services).

### 1-N: one client, N servers

One client process carries N server profiles:

```text
one client process
 ├─ [client.servers.jp]  ── session/pool ── jp server
 ├─ [client.servers.eu]  ── session/pool ── eu server
 └─ [client.servers.us]  ── session/pool ── us server
```

Every service names exactly one profile with `server = "<name>"`. The profile
owns its control and data endpoints, identity, pool width, carrier preference,
retry and heartbeat settings, and `noise.data_enable`. A non-primary profile is
not special: its `carrier` preference works exactly like the primary's — `mhd`
or `auto` starts on mhd where the feature is built in, `tcp` keeps that profile
off mhd — and `MOLEHILL_DATA_CARRIER` pins the whole process for a measurement.

**Keys and names.** The client may reuse one `[client.identities.<name>]` across
all N profiles. Each server keeps its own `[server.noise].private_key`,
authorizes the client as one `[server.clients.<name>]` entry with
`public_key = "<CLIENT_PUBLIC>"`, and its own public key is written in that
client profile's `noise.public_key`. Names are local labels: a server can call
its entry `office` while the client calls its profile `edge`; the key match is
what authorizes the edge. To limit the blast radius or revoke one server
independently, give that server its own `[client.identities.<name>]`; the
process count stays one.

**Services and replication.** To publish the same local application on several
servers, declare one service block per server: distinct service names, the same
`local_addr`, and each with its own `remote_bind_addr` and `server` profile.
There is no automatic copy, load balancing or failover between profiles. A
failed server leaves its own services `disconnected`; services on the other
profiles keep running. For one public address across several servers, put DNS,
a load balancer or another availability layer in front of them.

**Disabling a server profile.** Set that profile's `enabled = false`. Its
services stay declared, so the configuration still documents them, but the
client opens no session for the profile and releases its registered public
endpoints. With hot reload, changing only `enabled` is applied as those
services stop and start without restarting the client instance; setting it
back to `true` or removing the key resumes the services whose own `enabled`
is not false. Every other profile edit remains a general change and restarts
the client, so use `enabled` for maintenance rather than deleting service
blocks.

**Key rotation.** There is no control token: only public keys are distributed.
For the client key, generate a new pair with `molehill --genkey`, add the new
public key as another `[server.clients.<new-name>]` entry on every server while
the old entry still works, switch the client identity (a new
`[client.identities.<name>]` referenced by the profiles, or the private key in
the shared identity), verify the new sessions, then remove the old entries. For
a server key, generate a new pair, replace that server's
`[server.noise].private_key`, and replace `noise.public_key` in every client
profile that dials it; the server and client cannot overlap two Noise keys, so
sessions to that server fail between the two edits. Every `[server]` edit
restarts the server instance, and any client identity or profile-key edit
restarts the client instance: all profiles reconnect, so plan a window rather
than relying on `enabled` for a key change. Per-server client identities let
you rotate one server's authorization entries at a time and keep the other
edges' keys valid, but they do not avoid the client restart.

**Protocol upgrades.** A client speaks one dialect at a time. In a 1-N
deployment the client and all N servers must run the same dialect (currently
v6.2; v6.1, including v1.1.0, and v6.0, including v1.0.0, are refused in both
directions). There is no mixed-version serving path: upgrade the servers and
the client in one window, check that every binary reports the same build
(`molehill --version`) and, where the client's status API is enabled, that
`/status` reports `protocol_version` `6.2`; then verify that the profiles
reconnect.

**Resources.** Each active session establishes its own pinned tunnel pool.
With the default `tunnels = 4`, N active forwarding profiles that do not share
a session mean N control connections and 4N configured carrier connections on
the client, plus their file descriptors and NAT mappings. A carrier handover
can hold up to two spare tunnels per pool while its carrier mix converges, so
budget for up to 6N live carrier connections in the worst case. Ten servers at
the defaults is ten sessions and forty configured carrier connections, with up
to twenty temporary spares. Lower `tunnels` per profile for small services, or
share one profile only when the services really belong to the same server and
session. On each server, `[server.data].max_tunnels` counts every multiplexed
tunnel and every transparent lane that server holds across all its clients,
including handover spares.

**Validation and visibility.** Run `molehill --check <config>` on the client and on
every server: it validates local syntax and references, but it cannot know
whether a remote server lists the client's public key, allows the port, or
speaks the same dialect; those appear on the first connection. Server INFO logs
name the matched authorization entry (`client=<server.clients name>`);
[Logging](#logging) lists the lines that carry it. The client's `/status` lists each
configured service's profile, session endpoint and enabled state, each
session's connected state and counts, and every pool's carrier, tunnels and
bytes. A `connected: false` session means it did not answer that probe; the
client log carries the reason.

### N-1: N clients, one server

One server authorizes N clients by giving each its own
`[server.clients.<name>]` entry (public key, optionally `allow_ports`). Each
client has its own profiles and services and dials the same control endpoint
with the same server public key. Sessions and services are isolated per client;
server permissions are per entry, while `[server.data].max_tunnels` is
server-wide. The `client=` label in server INFO logs tells the clients apart;
removing one entry revokes exactly that client.

### N-N: N clients, N servers

Each client can contain profiles for any subset of the servers, and each
server lists the public keys of whichever clients dial it. Pairing is still
per edge: there is no global registry or automatic service discovery, and both
sides of every edge must be configured. The same key ownership, replication,
`enabled` switch, rotation, upgrade and resource rules apply per edge; the cost
and the number of keys to rotate grow with the number of edges. For large
meshes, use external configuration management and inventory tooling for the
server lists and public keys.

## Choosing your configuration (decision tree)

The first choice is the mode: `[client]` forwards to a local application,
`[transparent]` owns public addresses instead (see
[Transparent (L3) services](#transparent-l3-services)) — and it is a choice
about the process, not about a service, so it comes before anything below.

The defaults — a pinned pool of `tunnels = 4` multiplexed connections, a Noise
control channel (required), and a data plane that tries mhd before falling back
to TCP — are the right starting point for almost everyone. Deviate only when the tree says so, change one thing at a time, and
measure the result on your own path: the published runs, their numbers and how
to reproduce them are
in [Benchmarks](benchmarks.md). This page owns **what each setting does**.

```mermaid
flowchart TD
    A["Start: defaults<br/>tunnels=4,<br/>control Noise (required)"] --> B{"Does a service's payload<br/>carry its own crypto<br/>(TLS, SSH, WireGuard)?"}
    B -- Yes --> C["that service: data_enable = false<br/>- cheaper, and no less protected"]
    B -- No --> D{"Many concurrent<br/>visitor connections?"}
    C --> D
    D -- "> 224 concurrent" --> G["tunnels = 8 or higher<br/>(448 channels)"]
    D -- Typical --> H["keep tunnels = 4"]
    G --> I{"Path quality?"}
    H --> I
    I -- "High pure latency +<br/>UDP game (100ms+ RTT)" --> J["measure mhd vs TCP<br/>with MOLEHILL_DATA_CARRIER"]
    I -- Otherwise --> Z["Done - tune per server profile:<br/>[client.servers.*] overrides"]
    J --> Z
```

### What each choice costs (what you trade)

| Decision | Option | What you give up / gain |
|---|---|---|
| `tunnels` | `1` | one tunnel for everything: no aggregation across flows, and every stream shares the tunnel's loss and backpressure |
| `tunnels` | `4` (default) | aggregates concurrent connections (224 data channels at 56 per tunnel) and isolates head-of-line blocking between tunnels; a single connection is one stream on one tunnel |
| `tunnels` | `8+` | more parallel tunnels (more NAT mappings) and a proportionally higher connection ceiling (8 = 448 data channels) |
| `carrier` | `"auto"` (default) | the data plane dials mhd and falls back to TCP when a session cannot be established, because which one works is a property of the network and not of the deployment. `MOLEHILL_DATA_CARRIER` forces one apart for a measurement and stands the class policy down. The fallback is about *establishment*, not about *which is faster*; which carrier wins depends on the path ([Benchmarks](benchmarks.md#the-same-comparison-on-this-tree-2026-12-07)). A session whose services are all bulk moves its pool to the kernel carrier, keeping one datagram tunnel warm; a session carrying both kinds rebalances the pool by what each kind carried, damped so a target must hold before the pool resizes and a completed reshape earns a cooldown ([Internals](./internals.md#the-tunnel-pool), [Benchmarks](benchmarks.md#where-mhd-wins-and-where-it-loses-2026-11-19), which states each row's leg). The class policy places new streams and never removes a tunnel that carries traffic. An on-by-default **delivery guard** covers a tunnel that stays alive but delivers badly — under 60 % of what the peer handed it, or re-sending at least 4 % while delivering under 90 %, for three consecutive one-second windows — moving the endpoint's carrier decision to TCP and handing one tunnel over, at most once per cooldown ([Internals](./internals.md#the-tunnel-pool)). Separately, a visitor connection that has proved itself bulk is **moved at a frame boundary** to the other carrier once it has carried four megabytes for a second — both ends stop, the group drains exactly, and the same visitor connection is paired again, with the backend connection kept. A refused offer leaves the running connection and its close behavior unchanged and is retried every second (up to 20 offers in total), so a bulk flow can still move once the pool has grown a tunnel on the target carrier. That move is on by default and is worth 44 % throughput and 29 % CPU per carried bit on a clean path ([Benchmarks](benchmarks.md#moving-a-live-stream-to-the-other-carrier-2026-12-08-this-model)); `MOLEHILL_STREAM_MIGRATION=0` on both ends turns off the per-connection move (the pool's carrier mix still follows the class policy), which is the answer for a path whose loss is on the **visitor** side rather than the carrier's, the one condition it does not win. On a path that eats most of the datagrams, pinning `MOLEHILL_DATA_CARRIER=tcp` is the explicit answer; the automatic path is for deployments that carry both kinds |
| `carrier` | `"mhd"` | starts on the datagram carrier and still falls back to TCP when a session cannot be established; the class policy and the drain-point move still apply, so bulk traffic can move to the kernel carrier. A forced `MOLEHILL_DATA_CARRIER` still wins |
| `carrier` | `"tcp"` | never dials mhd for that server: sessions start on TCP, the class policy does not grow datagram spares, and a move to mhd is refused. A forced `MOLEHILL_DATA_CARRIER` still wins |
| `data_enable` | `false` | data channels are plain; lowest per-byte cost. The control channel stays KK |
| `data_enable` | `true` (forwarding default) | every data and lane channel is protected: a TCP tunnel by a KK handshake of its own, an `mhd` stream by a key derived from its lane's handshake, so only a lane's first stream pays that handshake. The CPU cost is the AEAD per byte; after the lane's first stream, a new stream adds no extra round trip |
| pool establishment | (no key) | the pool's `tunnels` connections are dialed at session start, not on the first visitor: pool establishment is not paid at request time, and the cost is `tunnels` idle connections |
| `max_udp_workers` | 2 (default) | UDP only: the ceiling on the service's worker set. It starts one data channel and grows only when the server asks (queue pressure), then retires an idle worker; distinct visitors shard across the live workers and one visitor is never split across channels. It does not raise the datagram ceiling, which is near **1 Gbit/s per service** regardless of the worker count (1.14 / 1.00 / 0.98 Gbit/s at 1 / 2 / 4 workers; the single reader is the limit — [Benchmarks](benchmarks.md#the-udp-queue-question-a-molehill-only-diagnostic)) |

The measured cost of each option — including the figures these trade-offs come
from, and their provenance — is in [Benchmarks](benchmarks.md#what-each-configuration-choice-costs-per-decision-measurements).
The v1.1.0 release sweep and its per-leg tables are in
[Benchmarks](benchmarks.md#where-the-product-stands-against-the-peers-2026-12-29-this-model).

Validate the choice with the exposure you care about: `ping` / in-game
feel for latency, `iperf3` on the exposed port for raw throughput, and the
real traffic of your service. To compare two configurations or two builds on
your own hardware, [Benchmarks](benchmarks.md#reproduce-it-yourself) has the
commands.

Full configuration specification. This block is a reference, not one runnable
file: a process runs one mode, so split it into `server.toml` and `client.toml`
(the [deployment examples](./deployment.md#worked-examples) do), or pass
`--server` / `--client` when one file carries both blocks — a file with both and
no flag is refused as having no single mode.

A client may declare **no services**: omit `[client.services.<name>]` entirely
(or write an empty `[client.services]` table) and it is a valid client that
registers nothing. This is also the hot-reloadable state reached by deleting the
last service.

```toml
config_version = 2 # Necessary. The schema version; v1.0 configurations are refused

[client.identities.host] # One named host Noise identity per client host
private_key = "8JlJQXXN0lFqz5ghIjJRq3bfRiCDKJHuXxbfu5jIxWE=" # Necessary. The client private key, base64 32 bytes

[client.servers.edge] # A named server profile: one control session and data pool
control_addr = "example.com:2333" # Necessary. The server's control endpoint
# data_addr = "example.com:2343" # Optional. Data-plane endpoint; defaults to control_addr. The mhd sessions dial that address over UDP, so a TCP control channel and the mhd data plane can share one port (distinct protocols)
identity = "host" # Necessary. The `[client.identities.<name>]` entry this profile dials with; its `private_key` is the client identity the server authorizes by its `public_key`
# enabled = true # Optional. `false` keeps the profile's services declared but starts neither them nor its sessions. Changing only this switch is applied live on hot reload
# tunnels = 4 # Optional. This session's single pool width: the configured number of carrier connections for every service on this profile. A carrier handover can hold up to two spares. Default: 4. Must be `>= 1`; values above 64 are clamped
# retry_backoff_max = 30 # Optional. Cap of the reconnect backoff, not a fixed interval: the delay grows by a factor of 3 with jitter and is capped at this value (jitter can make one sleep up to twice the cap). Unset = adaptive: 1, 2, 4, 8, 16, 32, then 60 s as consecutive failures grow
# heartbeat_timeout = 65 # Optional. Application-layer heartbeat timeout. Unset (the default) derives it from the cadence the server declares in the session ack: `max(10 s, 2 × server.control.heartbeat_interval + 5 s)`. A value below that floor is refused when the session connects, as a fatal error for that session; 0 disables the check
# carrier = "auto" # Optional. "auto" (default) keeps the measured policy, "mhd" starts on the datagram carrier and still falls back, "tcp" never dials mhd for this server

noise.public_key = "mEnUEACy9UrTBmwoCJb6fcKWBRdvfD9XzuBVsroOLFg=" # Necessary: the KK handshake is fixed. The server public key, base64 32 bytes
noise.data_enable = true # Optional. Encrypt this profile's data channels (tunnels and lanes). Default: true; the control channel is always Noise

[client.services.service1] # A forwarding service, on the "edge" profile
protocol = "tcp" # Optional. The protocol that needs forwarding. Possible values: ["tcp", "udp"]. Default: "tcp". A service that must own its public ip:port instead is not a forwarding service at all: it belongs to a `[transparent]` block, which is its own run mode — see "Transparent (L3) services" below
server = "edge" # Necessary. The `[client.servers.<name>]` profile this service belongs to
# enabled = true # Optional. `false` keeps this service declared without starting it, even when its profile is enabled
local_addr = "127.0.0.1:1081" # Necessary. The address of the local service that needs to be forwarded; it is dialed, so it must be host:port, and a value without a usable port is refused when the config loads
remote_bind_addr = "0.0.0.0:8081" # Necessary. The public address this service is exposed at on the server. Must be covered by the server's `allow_ports`. Two enabled services on one server may not expose the same ip:port over the same protocol — the loader refuses it (as does `--check`)

[client.services.service2]
protocol = "udp"
server = "edge"
local_addr = "127.0.0.1:1082"
remote_bind_addr = "0.0.0.0:8082"
max_udp_workers = 2 # Optional. UDP services only: the ceiling on this service's worker set (1..=64). The client starts one data channel and opens another only when the server asks, up to this value; idle workers retire. Default: 2
udp_buffer_size = 2048 # Optional. UDP receive buffer in bytes. Default: 2048, maximum 65535

[server]
allow_ports = ["6000-6999", "8080"] # Necessary to enable dynamic registration. Empty or missing: ALL registrations are rejected (and `molehill --check` warns). A requested port is admitted when one of these entries contains it — a literal port, or a range covering it, privileged ports (<1024) included

[server.control]
bind_addr = "0.0.0.0:2333" # Necessary. The address that the server listens for clients. Generally only the port needs to be changed
heartbeat_interval = 30 # Optional. The interval between two application-layer heartbeats. Unset = adaptive: 30 s up to 8 sessions, 60 s up to 32, 120 s above. Set to 0 to disable heartbeats

[server.data]
# bind_addr = "0.0.0.0:2343" # Optional. Data-plane listener; defaults to `server.control.bind_addr`. The mhd UDP listener binds here too on the first `mhd` registration — with the default address, TCP control and UDP mhd coexist on one port (distinct protocols)
# max_tunnels = 0 # Optional. The server-wide valve on live carrier connections: every multiplexed tunnel and every transparent lane of every client counts against it. Unset derives the cap from the process's open-file limit; 0 is unlimited. A connection over the cap is refused with a typed answer naming it, and the session keeps running

[server.noise]
private_key = "kQiSRtS3bs8BoGCJYgFnl1FLrTG1lV53Dj8jSjmg8tE=" # Necessary. This server private key, base64 32 bytes

[server.clients.host] # Necessary: one entry per authorized client, by its Noise public key. The entry is the client's whole identity — no token
public_key = "zDdpcSQP+7Y5Mr+7UdEZMkz3gO6NGbQ1hko8/yt5knE=" # Necessary. The client public key, base64 32 bytes

[server.transparent]
tun = "molehill0" # Optional. The server's TUN device. Default: molehill0 on Linux and Windows, auto (a free utunN) on macOS. Linux: the daemon creates it if missing and uses an existing one as it is; macOS/Windows: the daemon creates it; the operator routes/forwards
```

## Dynamic service registration

There are no `[server.services.*]` blocks anymore. The lifecycle is:

1. The client authenticates with its Noise key pair; the server matches the
   client's static key to a `[server.clients.<name>]` entry. That entry is the
   whole authorization: an unauthorized key fails the handshake, and the
   matched entry's `allow_ports` (or the server's default) bounds the session.
2. For each configured service the client sends a `RegisterService` message:
   name, `protocol` (tcp/udp/transparent), `remote_bind_addr`, the data-plane
   `carrier` it will use (tcp/mhd — a `mhd` carrier triggers the server's lazy
   UDP listener) and the UDP buffer size. The channel count is not part of the
   message: the client opens the channels it configured (one per visitor for
   TCP, `max_udp_workers` for UDP, the carrier's lane share — long-lived connections
   — for a transparent claim) and the server asks for another when a visitor
   arrives or a channel ends.
3. The server validates:
   - **whitelist**: the requested port must be covered by `allow_ports`;
     an empty/missing `allow_ports` rejects *every* registration (this is
     how you disable the feature entirely);
   - **privileged ports**: there is no separate rule — a whitelist entry
     (literal or range) admits the ports below 1024 inside it like any
     other port. Binding one still fails unless the server has the OS
     privilege (root, or a lowered
     `net.ipv4.ip_unprivileged_port_start`), so when the server is
     privileged, list the privileged ports it should expose literally;
   - **conflicts**: if the port is already bound, the registration fails
     with `Port already in use`.
4. On success the server binds the port immediately and starts forwarding.

Rejections are permanent for that service run: the client logs the exact
reason from the server and gives up until you fix the configuration or
restart it. A name only labels the server's log lines — the server identifies
a service by its session and id, so two clients may register the same name;
re-registration from a restarting client takes over cleanly.

## Multiplexing (`multiplex` feature)

The `multiplex` feature is part of the default feature set. A registered
forwarding service runs over its session's **fixed pool of tunnel connections**
(the server profile's `tunnels`, default 4), shared by every service on that
profile, and every data channel it carries
becomes a stream inside one of them — a yamux stream on a TCP tunnel, mhd's own
stream on an mhd lane. This removes the per-connection
handshake latency (TCP connect plus, with `noise`, the Noise handshake) and cuts
FD usage under many concurrent visitors. The shape is not a key: a forwarding
service always multiplexes (there is no `mode` to write), and a
[transparent claim](#transparent-l3-services) never does.

- The decision belongs to the client alone; the server adapts per connection
  automatically.
- Per-tunnel buffering is bounded by internal defaults (32 MiB yamux receive
  window, 64 streams) — bounded loss backlog; the values are fixed because
  yamux couples them (see internals.md). The pool's *placement* ceiling is 56
  streams per tunnel, eight below the engine cap, so a tunnel is not refused at
  the engine's own limit; that ceiling is the capacity below.
- **The pool is established at session start and pinned.** All `tunnels`
  connections are dialed when the session activates, so the first visitor does
  not pay the pool-establishment cost (it is paid before the visitor arrives),
  and the capacity a deployment offers does not depend on what it happened to be
  doing a minute ago. The pool is never resized for load, and idle tunnels are
  never reaped. A carrier handover can hold up to two spare tunnels while the
  mix converges; they are returned as over-represented tunnels become idle, so
  a pool's live size can be up to two over its configured width.
- **Repair is the one exception**, and it is not growth: a tunnel that dies is
  replaced until the count is met again, so a single failure cannot shrink a
  deployment permanently. What is *not* repaired is the configured width
  itself — raising capacity needs `tunnels` raised and the client restarted,
  which is the point: capacity is a configuration decision, not a runtime one.
  The edit is a profile change, so it restarts the client instance rather than
  applying on hot reload, and the new pool is dialed on that restart.
- `tunnels = N` is how many carrier connections the session's pool holds.
  Independent flows isolate head-of-line blocking (a lost segment stalls only
  its own tunnel) and aggregate beyond a single flow's congestion window. That
  aggregation is across **concurrent connections**: one connection is one
  stream on one tunnel — the stripe width is fixed at one at pairing, and only
  the benchmark-only `MOLEHILL_STRIPE_COUNT` starts a group wider — so a single
  flow cannot use more than one tunnel's capacity.
  If a tunnel dies, opens transparently fall through to the survivors and the
  repair tick dials a replacement. Default: 4. `1` removes cross-tunnel
  aggregation, so every stream shares one tunnel's loss and backpressure. The
  measurements behind the sizing are in
  [Benchmarks](benchmarks.md#what-each-configuration-choice-costs-per-decision-measurements).
- **What happens when the load exceeds the pool** is sharing, not growth: the
  streams spread over the tunnels that exist, up to 56 per tunnel, and a
  visitor that arrives when every tunnel is at that ceiling waits briefly for a
  stream to retire and is refused if none does. Size `tunnels` for the
  concurrency you expect; the measurements behind the sizing are in
  [Benchmarks](benchmarks.md#what-each-configuration-choice-costs-per-decision-measurements).
  **Capacity is `tunnels × 56` concurrent data channels per session/profile**,
  shared by every service on that profile with no per-service quota: the default
  four tunnels carry **224**, and eight carry **448** — not 512, because the
  placement ceiling is 56, not the engine's 64. A busy service can consume the
  whole pool; add a profile (and a server) when services need separate capacity.
  The client's `/status` reports each pool's configured and live size and its
  stream utilization (`actual.streams`, `busiest_streams`), which is how a pool
  near its ceiling is seen before visitors are refused ([Status API](#status-api)).
- **The data plane chooses the carrier.** It dials mhd
  (feature `mhd`, in the default set) and falls back to TCP when a session
  cannot be established, because which of the two works is a property of the
  network between the two ends: UDP may be blocked, shaped, or fine today and
  blocked tomorrow. A fallback is announced once at `INFO`; it is remembered
  for 60 s, and the first channel, pool or pool-repair dial after that offers
  mhd again.
  The fallback decides what a new channel dials; an established connection
  stays on its tunnel while the class mix changes, and only the separate
  drain-point move changes its carrier (see [Internals](./internals.md)).
  To *measure* the two paths apart — or to reproduce a test that needs TCP —
  `MOLEHILL_DATA_CARRIER=tcp|mhd` forces one and disables the fallback; the
  comparison itself is in
  [Benchmarks](benchmarks.md#what-each-configuration-choice-costs-per-decision-measurements).
  With data encryption on, an mhd lane's first stream runs the Noise KK
  handshake and later streams derive their keys from the lane root. A TCP lane
  still carries its data channels as yamux streams; an mhd lane carries its own
  native streams, so `tunnels` applies to both as the pool width. The
  server opens its UDP listener lazily — the first registration that
  declares the `mhd` carrier triggers the bind, and a bind failure is a
  precise registration rejection; servers whose clients never use mhd never
  open the UDP socket. The listener binds on the data address
  (`[server.data].bind_addr`, default = the control address) and each
  session authenticates with the control session's nonce exactly like a TCP
  tunnel. If neither side sets a data
  address, **TCP control and UDP mhd share one port number**: TCP and UDP
  are distinct protocols, so both sockets bind the same port without
  conflict (remember to open both protocols in the firewall/NAT).
- A build without the feature rejects `[server.data]` as an unknown key
  (`deny_unknown_fields`). Delete that table and every data channel is a
  connection of its own.

**Binding the data plane separately.** By default both planes use the
`control_addr` of the server profile. To put the data plane on its own port,
set both sides:

```toml
# server.toml
config_version = 2

[server]
allow_ports = ["5202"]

[server.control]
bind_addr = "0.0.0.0:2333"

[server.data]
bind_addr = "0.0.0.0:2343"

[server.noise]
private_key = "kQiSRtS3bs8BoGCJYgFnl1FLrTG1lV53Dj8jSjmg8tE=" # Necessary. This server private key, base64 32 bytes

[server.clients.echo]
public_key = "zDdpcSQP+7Y5Mr+7UdEZMkz3gO6NGbQ1hko8/yt5knE=" # Necessary. The client public key, base64 32 bytes; the handshake is fixed KK
```

```toml
# client.toml
config_version = 2

[client.identities.host]
private_key = "8JlJQXXN0lFqz5ghIjJRq3bfRiCDKJHuXxbfu5jIxWE=" # Necessary. The client private key, base64 32 bytes

[client.servers.edge]
control_addr = "server.example.com:2333"
data_addr = "server.example.com:2343"
identity = "host"

noise.public_key = "mEnUEACy9UrTBmwoCJb6fcKWBRdvfD9XzuBVsroOLFg=" # Necessary. The server public key, base64 32 bytes; the handshake is fixed KK
noise.data_enable = true # Optional. Encrypt this profile's data channels (tunnels and lanes). Default: true; the control channel is always Noise

[client.services.echo]
server = "edge"
local_addr = "127.0.0.1:8080"
remote_bind_addr = "0.0.0.0:5202"
```

The server binds a second TCP listener on `[server.data].bind_addr` and opens
the mhd UDP socket there on the first mhd registration; open **both** TCP and
UDP on that port. A profile's `data_addr` is where its services' data plane
connects; unset, it is the profile's `control_addr`.

**Server profiles own the overrides.** A `[client.servers.<name>]` profile is
the unit of session and pool: its `control_addr` and `data_addr`, `identity`,
`tunnels`, `retry_backoff_max`, `heartbeat_timeout`, `carrier` and
`noise.data_enable` apply to every service that names it with `server = "<name>"`.
A service cannot override any of them; to give a service different settings,
give it another profile. A service's heartbeat is not a per-service knob: one
session carries one timer, derived from the profile's `heartbeat_timeout` or
the server-declared cadence.

**Multiple servers.** A service names a `[client.servers.<name>]` profile
(`server = "<name>"`), and the profile owns its `control_addr`, optional
`data_addr` (defaulting to `control_addr`), identity, pool width,
retry/heartbeat policy and carrier preference; one client can therefore spread
services across servers and can put a server's data listener on its own
address. Every server authorizes the client by its Noise public key: the
profile's `identity` presents a static key that must be the private half of a
`[server.clients.<name>].public_key` entry on that server, and that entry's
`allow_ports` (or the server's own list) must cover the services registered on
it. The client derives each session's heartbeat timeout from the cadence that
server declares, so servers with different cadences coexist. Each profile's
`identity` names a `[client.identities.<name>]` entry carrying its private key.

The operational recipe for one client talking to N servers — replication,
disabling a profile, key rotation, upgrades and sizing — is under
[Deployment topologies](#deployment-topologies-1-n-n-1-and-n-n).

The wire-level design — tunnel upgrade, per-stream framing and windows, and
why pooled streams need a SYN kick — is in [Internals](./internals.md).

## Transparent (L3) services

A transparent (L3) client gives the **client** the public `ip:port` instead of
having the server bind it. The client's host carries the claimed address on a
TUN device, the server routes whole IP packets into the tunnel, and the client's
own kernel answers the visitor — so the backend sees the visitor's real source
address, TCP keeps its end-to-end semantics, and the server holds no socket and
no per-flow state for the connection.

It is **its own run mode, with its own model**: a `[transparent]` block (with
`config_version = 2` at the top, like every config), started with
`molehill <config> --transparent` (or on its own, since the block says what the
process is). The model keeps its user-facing shape — `control`, `data`,
`noise`, `status`, `claims` — and lowers internally to the same explicit
identities, server profiles and services a forwarding client writes by hand
(which is what `molehill --check <config>` / `--show-config <config>` shows for it). Every
service it has is a **claim** on a public address, so
there is no `protocol` key to switch an entry's meaning and the keys a
forwarding service would use have no home in the schema at all: `local_addr`,
`nodelay` and the UDP-only keys cannot be written, rather than being written and
refused. A `[client.services.<name>]` entry with `protocol = "transparent"` is
refused with a message pointing here, and a file carrying both a `[client]` and
a `[transparent]` block names no single mode, so it is refused unless `--client`
or `--transparent` chooses one — a host that both forwards and claims runs **two
processes**, which is also what keeps `CAP_NET_ADMIN` off the one that does not
need it.

It runs on **Linux and macOS**, and a **Linux, macOS or Windows server** can
serve it. Windows **cannot be a client**: its stack has no source-address
policy routing, so an application's replies would not return to the tunnel; a
Windows client config is refused at parse time with the WSL2 guidance. The
`transparent` feature is part of the default set. A config that asks for a
client on an unsupported platform, or in a build without the feature, is
refused at parse time with the reason and the supported alternative.

The device lifecycle follows the platform, and the daemon owns only the
device and, on the client, the claimed addresses. On Linux it creates a
persistent TUN device when one is missing and attaches to an existing one as
it is; on the client it also assigns each claimed address that is not already
on the device. The routes, policy rules and forwarding switches stay the
operator's, and the process needs `CAP_NET_ADMIN`. On macOS the daemon creates
an ephemeral `utunN` and, on the client, assigns each claimed address (`/32`
or `/128`), and the operator owns the pf rule and routes; the process needs
root. On Windows the daemon creates a Wintun
adapter, and the operator owns the route, forwarding and firewall rules; the
process needs Administrator and `wintun.dll` beside the binary. Both IPv4 and
IPv6 are carried: the parser understands the IPv6 base header, the common
extension-header chain (including fragments), and TCP/UDP ports; ICMPv6 and ESP
are routed by address alone. IPv6 jumbograms are rejected as malformed, and a
transport header behind an extension this parser does not understand is routed
address-only. A packet whose version is neither 4 nor 6 is dropped and counted.

**Serving L3 is the server operator's decision.** On the server the
`[server.transparent]` table is the switch: without it a transparent
registration is refused by policy, before any device is looked at, so a client
can never be what makes the server open a device or ask the kernel for the
capability. A server that only forwards `tcp`/`udp` services therefore
needs no capability for this feature at all. Enabling L3 does not change the
control channel: it remains KK. L3 lanes follow
`[transparent.noise].data_enable`, which defaults to `false`, and a claim may
override it under `[transparent.claims.<name>.noise]`. The server accepts the
mode each client declares; `[server.noise]` does not force a claim's lanes to
plaintext.

**The daemon creates only the device and, on the client, the claimed
addresses.** It installs no route, no policy rule and no firewall rule on any
platform: on Linux it creates a missing TUN device and verifies what the
operator configured. An existing device is left as it is, so pre-create it to
choose its MTU; on the client, an address already on the device is left alone.
macOS creates its utun and, on the client, assigns the claimed addresses, and
the Windows server creates its Wintun adapter. It leaves that state in place
when it stops. Everything around them stays with the operator on every
platform: the server's forwarding and per-claim routes, the client's policy
rule and table route, macOS' pf rule, Windows' route and firewall rules. The
recipes are in [Deployment](./deployment.md#transparent-services).

| Key | Meaning |
|---|---|
| `[transparent]` | **the mode**: this block is what makes the process an L3 client, and it is where the client-wide half lives (`tun`, `control`, `data`, `noise`); the config also needs `config_version = 2` at the top |
| `[transparent.status]` | the optional read-only status API, the same shape as `[client.status]`: `bind_addr` (a `host:port`) and `token` — one non-whitespace run of at least 8 characters; `--check` warns below 32 and `molehill --gen-token` makes a 64-character one |
| `[transparent.claims.<name>]` | one claimed public address. The name identifies the claim (shown in logs) |
| `[transparent.claims.<name>].remote_bind_addr` | the public `ip:port` the client **claims**. Its port must be covered by the server's `allow_ports` — a claim is a registration like any other; the address has to be local on the client (the recipes assign it to the TUN device). IPv4 is written as `10.99.0.1:8443`, IPv6 as `[2001:db8::1]:8443` |
| `[transparent].tun` | the TUN device the client attaches to. Default: `molehill0` on Linux and Windows, `auto` (a free `utunN`) on macOS |
| `[transparent.data].tunnels` | the **lane budget**: how many carrier connections this client holds for all of its claims together, divided equally among the claims. One lane **is** one connection (a claim never multiplexes), and every claim keeps at least one. Default: **two lanes per claim** — a measured knee, and the trade it makes is priced in the note below this table. The division is where the lanes *start*: a claim carrying more flows than it has lanes takes an idle lane from a claim that can spare one (never its last), so the budget decides how many connections exist and the traffic decides who holds them. A budget below the claim count is refused with the number to write; the ceiling is 1024 lanes per client, and the default is subject to it as well — more than 512 claims are refused unless you write a budget; a budget that is not a multiple of the claim count leaves the remainder unallocated — the allocator redistributes the shares, it does not spend what the division left over, so write a multiple when you want every lane used |
| `[server.transparent]` | **the switch**: the presence of this table is what lets the server serve L3 at all. Absent, every transparent registration is refused by policy before any device is looked at |
| `[server.transparent].tun` | the TUN device the server attaches to. Default: `molehill0` on Linux and Windows, `auto` (a free `utunN`) on macOS |

**`tun` is the interface, not a label.** On Linux the daemon creates or
attaches to exactly this name, and every operator route and rule must use it;
on macOS `auto` resolves to a free `utunN` (logged, so a static pf rule needs
an explicit `utunN`); on Windows it names the Wintun adapter. The server and
client each have their own value, and they need not match.

**The lane budget defaults to two lanes per claim.** A claim's data path is
serialized per lane — one device reader and one injector — so a busy claim's
throughput follows its lanes, and so does the pressure it puts on the reader
every claim shares. More lanes raise the
bulk ceiling but can consume the interactive stream's SLO headroom; the dated
measurements and their pre-v0.11.0 caveat are in
[Benchmarks](./benchmarks.md#the-l3-data-path-what-limits-it-2026-10-10-this-model).
The cost is paid in connections: `lanes × claims` sockets, plus a slot per lane
in the server's `[server.data].max_tunnels` global valve (unset derives the cap
from the process's open-file limit; `0` = unlimited).
A claim carrying a *single* flow gains nothing from additional lanes, so a
client that serves many claims — or whose claims each carry one connection —
should write `tunnels` and pay for fewer. **Upgrading:** this default was one
lane per claim; writing `tunnels` equal to the claim count keeps that behaviour.

Per-claim keys mirror a forwarding service's: `remote_addr`,
`retry_backoff_max`, and `noise`. `[transparent.noise]` carries the KK key
pair (the client's whole identity on the wire) and the lanes' switch:

`remote_addr` overrides `[transparent.control].default_addr` for that claim's
control channel and data plane; a claim without one sends its lanes to
`[transparent.data].default_addr` when that is set, else to its control
endpoint.

- **The control channel is KK, always.** The session nonce it publishes is the
  credential every lane authenticates with, so a plain control leg would hand
  that credential to everyone on the path. Its keys live in
  `[transparent.noise]` and are required.
- **The lanes are plain by default.** What a lane carries is the visitor's own
  IP packets — the visitor's TLS is the end-to-end protection, and per-packet
  encryption spends CPU the carried flows did not ask for.
  `data_enable = true` turns lane encryption on with the same pair.
- A claim may override the pair or the switch with
  `[transparent.claims.<name>.noise]`; unset fields inherit
  `[transparent.noise]`.
- There is no dialing proxy key.

and `[transparent].tun` is where a device is named.

A claim has no carrier key. Each lane rides whatever the data plane dials (mhd,
falling back to TCP), and the carrier's session *is* the data channel, with no
multiplexer above it. What a claim does
choose is how many lanes it gets (`[transparent.data].tunnels`). A claim never
multiplexes: its lanes are its carrier connections, and its throughput is the
sum of them. The measured comparison with a pooled stream is in
[Benchmarks](./benchmarks.md#the-transparent-l3-wire-question-the-acceptance-harness).

`[transparent.data]` takes `default_addr` and `tunnels`, plus `lend`
(default `true`), which is whether an idle lane of one claim may be lent to a
sibling carrying more flows than lanes. `lend = false` holds the equal split
static; the mechanism's worth depends on what limits the path
([Benchmarks](./benchmarks.md#what-each-configuration-choice-costs-per-decision-measurements)), and this is the
key that turns it off. The count itself has a different meaning here. A
forwarding `tunnels` is a pool's width; a claim's is a budget of connections,
because there is no pool: each claim's share is `tunnels / claims`, never below
one, so `[transparent.data].tunnels = 4` with two claims gives each of them two
connections, and `tunnels = 1` with two claims is refused with `2` to write. A
claim's inner flows are spread across its lanes (one flow per lane, by a hash of
its five-tuple), so more lanes are how a claim that carries many concurrent
connections gets more than one connection's worth of throughput.

### What the operator must prepare

The platform decides which half is the operator's:

| | Linux | macOS | Windows (server only) |
|---|---|---|---|
| Device | daemon creates the persistent TUN when missing; pre-create it to choose the MTU | daemon creates a `utunN` | daemon creates the Wintun adapter |
| Claimed address | daemon assigns `/32` or `/128` when it is not already on the device | daemon assigns each claimed `/32`/`/128` | not assigned; the claim is routed |
| Routing | operator (`ip route`/`ip rule`) | operator (`route` + pf) | operator (`New-NetRoute`) |
| Privilege | `CAP_NET_ADMIN` | root | Administrator + `wintun.dll` |
| Checks | device, address, `rp_filter`, `ip_forward` | daemon creates/assigns; operator owns pf/routes | daemon creates; operator owns route/forwarding/firewall |

- **Linux:** a missing device is created and, on the client, a missing claimed
  address is assigned; an existing device is left as it is. The client needs
  `net.ipv4.conf.<tun>.rp_filter` and `net.ipv4.conf.all.rp_filter` at `0`;
  the server needs `ip_forward = 1`. A missing prerequisite is refused with the
  exact command to run.
- **macOS:** the client's claimed `/32` or `/128` addresses are assigned by the daemon. The
  operator installs the pf `route-to` rule that sends replies from those
  addresses back into the utun; the server enables `net.inet.ip.forwarding` and
  routes each claim to its utun. Use a fixed `tun = "utunN"` when the pf rule
  is static; `auto` logs the actual name. Assigned addresses live for the
  process's lifetime: a removed claim's address stays until restart.
- **Windows:** the server's Wintun adapter is created by the daemon. The
  operator adds a route for each claim and enables forwarding/firewall rules;
  the client is not supported (use WSL2).

The worked recipes are in [Deployment](./deployment.md#transparent-services).

### A worked example

```toml
# server.toml - the server binds nothing: it routes 10.99.0.1/32 into its TUN
# device. The last table is the switch; without it the registration is refused.
config_version = 2

[server]
allow_ports = ["8443"]

[server.control]
bind_addr = "0.0.0.0:2333"

# The control channel is always Noise — required
[server.noise]
private_key = "kQiSRtS3bs8BoGCJYgFnl1FLrTG1lV53Dj8jSjmg8tE=" # Necessary. This server private key, base64 32 bytes

[server.clients.web]
public_key = "zDdpcSQP+7Y5Mr+7UdEZMkz3gO6NGbQ1hko8/yt5knE=" # Necessary. The client public key, base64 32 bytes; the handshake is fixed KK

[server.transparent]
tun = "molehill0"
```

```toml
# client.toml - the client owns 10.99.0.1:8443 and carries the address on its own
# TUN device, where the application binds it. One block, one mode: claims only.
config_version = 2

[transparent]
tun = "molehill0"

[transparent.control]
default_addr = "203.0.113.5:2333"

# The control channel's key pair — required
[transparent.noise]
private_key = "8JlJQXXN0lFqz5ghIjJRq3bfRiCDKJHuXxbfu5jIxWE=" # Necessary. The client private key, base64 32 bytes
public_key = "mEnUEACy9UrTBmwoCJb6fcKWBRdvfD9XzuBVsroOLFg=" # Necessary. The server public key, base64 32 bytes; the handshake is fixed KK

# The same read-only status API a forwarding client serves (optional)
# [transparent.status]
# bind_addr = "127.0.0.1:9090"
# token = "a-long-random-string" # security-scan:allow documentation placeholder

[transparent.claims.web]
remote_bind_addr = "10.99.0.1:8443"
```

The service on the far side of that claim is the visitor's own traffic: a
transparent client forwards nothing, so it has no `[transparent.services]` — a
host that *also* forwards runs a second process with a `[client]` block.

Two services may claim the same address when their ports differ, and a packet
with no port to route by — ICMP, and the fragments after the first — is
delivered only when exactly one service claims that address; otherwise it is
dropped rather than guessed. `MOLEHILL_L3_STATS=1` prints the data path's
cumulative counters once a second (see
[Diagnostics switches](#diagnostics-switches-opt-in)); how each side decides
which packet belongs to which service is in
[Internals](./internals.md#transparent-l3-services).

## Logging

`molehill`, like many other Rust programs, use environment variables to control the logging level. `info`, `warn`, `error`, `debug`, `trace` are available.

```shell
RUST_LOG=error ./molehill config.toml
```

will run `molehill` with only error level logging.

If `RUST_LOG` is not present, the default logging level is `info`.
Utility commands (`--genkey`, `--gen-token`, `--check <config>`, `--show-config <config>`)
print only their requested result, without the startup
banner, so their stdout can be redirected or captured directly.

Log lines carry colored levels (red ERROR, yellow WARN, green INFO, cyan DEBUG, purple TRACE) and the active span context, e.g. `handle{service=ssh}:`, so every line of a busy server tells you which service produced it. Colors are enabled only on terminals; redirected output stays plain (also honoring `NO_COLOR`). At `debug`/`trace` level the source module is appended to each line.

On the server, the control-session, service-registration and control-channel
`INFO` lines carry `client=<name>` — the matched `[server.clients.<name>]`
entry — and the registration/control-channel lines also carry `service=<name>`.
The per-service `Listening at` lines carry only `service=`.

### What each level means

The level says who has to act, not how alarming the event sounds:

| Level | Means | Examples |
|-------|-------|----------|
| `ERROR` | a human has to do something; the tool cannot fix it | a registration the server refused **by policy**, as the client logs it (the server's own line for the same event is `WARN`), a listener that cannot accept, the backoff giving up |
| `WARN` | the software handled it, and it is worth one line | a service a hot reload could not start, a transient registration refusal the client retries with backoff (first refusal only; later attempts are `DEBUG`), a background repair that had to replace a tunnel |
| `INFO` | lifecycle: something started, stopped or changed state | a service registered, a control channel established, a shutdown |
| `DEBUG` | one connection's or one session's business | a visitor whose local service refused the connection, a data channel that ended, a retry after the first, the lane a new flow was placed on |

These rules keep a busy log readable:

- **A failed request is one closed connection.** If `local_addr` refuses the connection, the line is `DEBUG`; `docs/configuration.md#a-local-service-that-is-down` describes what the visitor sees.
- **A repeating condition is reported once.** A client that starts before its server produces one `INFO`/`WARN` and then `DEBUG` until it recovers; a healthy run emits no `WARN` or `ERROR` at all. `tests/log_budget_test.rs` measures exactly that against the real binary, so the guarantee is enforced rather than intended.
- **`RUST_LOG=debug` is the troubleshooting level** and is expected to be voluminous: it is where per-connection detail lives.

### Diagnostics switches (opt-in)

The switches below come in two kinds: the reporting ones turn on aggregated
diagnostics — one `INFO` line per second per subject, off unless set — and the
rest change behaviour or schedule a diagnostic move, each stating its own
shipping default in its row (most are off; the tunnel death rule is on).
Enabling a reporting switch opts into lines that would otherwise require raising
`RUST_LOG`:

| Switch | Emitted | Carries |
|---|---|---|
| `MOLEHILL_MUX_STATS=1` | one line per second per tunnel | cumulative yamux framing counters (`written`, `read`, `bytes`) — frames per second, and with a CPU sample, CPU per frame |
| `MOLEHILL_MHD_STATS=1` | one line per second per process; the arrival and channel windows are one line per second per forwarding service while it carries traffic | the carrier's cumulative counters and phase timings: runs, datagrams and payload bytes in each direction (`rx_runs`/`rx_datagrams`/`rx_bytes` and `tx_*`), and the microseconds spent in `tx_build` (the state machine filling a run), `tx_send` (the syscall that posts it), `rx_total` (one received datagram, entry to return) and its three parts — `decode`, `ack`, and `append`, the payload copy into the stream's buffer. `tx_build` and `tx_send` are timed on every pass; the receive phases are sampled one datagram in sixteen, so a reader divides by their `_n`. **`lane_seal` is the lane cipher's own seal** — once per datagram — and it is printed beside the record layer's `seal` and `open`, so the lane cipher's per-datagram cost can be read separately from the record layer's per-record cost. [Benchmarks](benchmarks.md#where-mhd-wins-and-where-it-loses-2026-11-19) owns the measured carrier comparison. The per-second **visitor arrival** line is the split — one line a second, because a five-second cell printed nothing against a ten-second window. `paired_*` is accept to channel pairing and `first_*` is pairing to the visitor's first byte, each as p50, p99 and max over the window — the numbers that say whether a slow arrival is a pool with no channel or a forwarding loop that did not answer. Its client-side counterpart, **`client data channel, open to prologue`**, reports the same window from the other end — `open_*` for the pool's placement plus the lane's open, `ready_*` through the tunnel prologue — because a pairing wait read on one end alone cannot say which end spent it. Six slow-wait lines are printed beside it, at `info` while this switch is on: four at the same **five-millisecond** scale, so that one wait can be read as a whole and split between the two ends: a slow mhd stream **opening** with its own split (`sel_us` selector, `hs_us` handshake, `hello_us` hello and acknowledgement), a slow **pairing** (`wait_us` until a channel exists, `write_us` for the command written on it, `paired_us` for the two), a slow **client-side open** (`us` with `hs_us` and `ack_us`), and a slow **client-side data channel** (`started_us` from spawn to first poll, `open_us` for the pool's placement plus that open, `ready_us` through the prologue) — and two at **one millisecond** on the sealed opening's own path, `mhd opening write waited for room` (`wait_us`: the selector byte waiting for the connection's admission) and `mhd tunnel open_stream took a millisecond or more` (`open_us`: the lane open that contains it, which carried a whole round trip until `DERIVED_REGISTERED_SELECTOR`). Both lines name the group the request asked for, but that is a label of intent and not an identity: a channel is handed to the pairing that takes it from a queue, so the two ends' windows are compared as distributions rather than matched event for event. One scale is the point — an instrument set four times coarser than the wait it is looking for reports a healthy system. **Collected only while this switch is set**, so a default run does not read the clock for them |
| `MOLEHILL_TUNNEL_STATS=1` | one line per second per process | the bytes each multiplexed tunnel has carried, as `index:delivered/written` in the pool's tunnel order (the pool-stats line beside it names the tunnels) — the L4 analogue of the lane counters, and the reading that says whether tunnels on different carriers carry materially different rates. The counters themselves are two relaxed per-poll adds on each tunnel; this switch only starts the reporter |
| `MOLEHILL_MHD_SEAL=0` | nothing (it changes behaviour) | turns **lane-root sealing off** for one process. Sealing is on by default and is where an `mhd` lane's confidentiality comes from: a stream's key is derived from its lane's handshake, so a later stream starts without a handshake of its own. The hatch exists so the sealing cost can be A/B'd in one variable, and it is **not a deployment knob**: with it set, every `mhd` lane payload crosses the network readable, and only the control channel and any TCP tunnel stay sealed. `MOLEHILL_MHD_SEAL=1` (or unset) is the shipping behaviour |
| `MOLEHILL_STREAM_MIGRATION=0` | nothing (it changes behaviour) | turns the drain-point carrier move **off** for both processes. A bulk visitor connection is stopped at a frame boundary, drained exactly, and paired again on the other carrier, so the class policy can place a connection that opened before any evidence existed. It wins on a clean path and on both lossy **carrier** cells; it does not win when the loss is on the **visitor** side, where the moved connection sat on the kernel carrier's ceiling in two runs, and that is what this switch is for. Set it on the server **and** the client: both ends have to agree, and one variable is what makes the answer true of both |
| `MOLEHILL_POOL_STATS=1` | one line per second per live pool | the pool's key, carrier, size, configured count, UDP floor, live streams, pinned peers, the per-tunnel `streams/pending/pinned/carrier/phase` entry, any handover in flight (`id/target:phase`), the per-tunnel cumulative mhd `datagrams_out/retransmits` pair the carrier rule judges (`-` where the tunnel does not ride mhd), and the timeline of size changes with the reason for each (`+repair:1->2`, `+mix:7->8`, `-mix:8->7`, `-dead:2->1`, `-handover:2->1`; `+mix`/`-mix` are optimisation convergence, `+repair`/`-dead` are failure repair) — a healthy run has no repair or death events, and a pool whose `size` sits below its `count` is a pool whose repair is being refused |
| `MOLEHILL_PLACEMENT_STATS=1` | one line per second per process | that interval's placements: how many, how many fell back to another tunnel, the candidate and chosen load sums, `mean_spread` — the average gap in stream slots between the best and the worst candidate at the instant of a placement, i.e. what a smarter rule could have won — and the open latency's mean and maximum |
| `MOLEHILL_UDP_STATS=1` | one line per second per process | the UDP affinity table's size, its evictions, and each worker's pinned peers |
| `MOLEHILL_DATA_CARRIER=tcp\|mhd` | nothing (it changes behaviour) | forces the carrier the data plane dials, for a test or a measurement that needs the two paths apart: `mhd` makes an mhd failure final instead of falling back, `tcp` skips the attempt entirely. Not a deployment knob — the carrier is chosen at runtime because which one works is a property of the network — and a value that is neither is reported and ignored. To measure the *fallback* rather than force it, block UDP on the path instead: that is what the bench model's `udp_blocked` condition does, and it measures the product's own decision |
| `MOLEHILL_CARRIER_SWITCH_AT=<seconds>` | one line when it fires, per claim | at that many seconds after the pool starts, moves every transparent claim of the client to the other carrier and asks the peer to drain its busiest lane, so the replacement is dialed on the new carrier. The drain is the same two-sided one the automatic policy uses: the lane stops taking new flows on **both** ends, keeps the flows already on it (so nothing is reordered), and is retired only once both agree it holds none — which means a lane still carrying a long-lived flow is not taken, and the switch's effect is the new flows that follow. It exists to **measure** what a carrier switch buys and what it costs — the production behaviour is a measured decision inside the client, not a knob — and a value that is not a whole number of seconds is reported and ignored |
| `MOLEHILL_TUNNEL_SWITCH_AT=<seconds>` | one line when it fires, per pool | at that many seconds after a multiplexed pool starts, the L4 analogue of the switch above: the pool excludes one tunnel of the carrier its tunnels currently ride from new placements, keeps the flows already on it (so nothing is reordered), and retires it only once it holds no stream and no pinned UDP peer — the repair then dials the replacement on the other carrier. A tunnel that never quiets (a long-lived flow) returns to service after the drain budget, and a replacement that cannot be established releases the handover so ordinary repair takes over — a pool is never left one tunnel short for ever. It exists to **measure** what a per-tunnel handover costs and what its replacement captures, the same way the L3 hatch does for claims; it is not a deployment knob, and a value that is not a whole number of seconds is reported and ignored |
| `MOLEHILL_TUNNEL_DEATH_RULE=0` | one line per carrier change | turns **off** the pool's death rule, which is **on** by default: tunnels that die while carrying traffic are counted, and two inside 30 s — or three inside two minutes, for a path that degrades gently instead of collapsing — move the endpoint's carrier decision to TCP — no probe, no handover, because the tunnels it convicts are already gone. A path that kills mhd tunnels is a path mhd cannot work on, and a lossy path (where mhd is the carrier to keep) never kills one: measured over the `chatty` timelines, 0 deaths on the 5 %-loss stage and on the clean stages, 2-13 on the policed one. The switch exists for a measurement arm and for a path whose cause the rule cannot know |
| `MOLEHILL_TUNNEL_RATE_RULE=1` | one line per carrier change | turns on the pool's **rate rule**, **off by default**: it judges the carrier on how many streams it finished in a window against this pool's own recent best — a fifth below, three windows running, moves the endpoint's decision to TCP. Measured on `chatty-shaped` it detects the policer and still switches too late (170.2 and 188.1 connections/s in the policed stage against 215.0 for the death rule), because a rate needs a window while a death is immediate evidence. A measurement arm, not a policy |
| `MOLEHILL_TUNNEL_CARRIER_RULE=1` | one line per probe event or move, per pool | turns the multiplexed pool's carrier rule **on** for this process (off by default — see why below). The delivery-verdict half is now always on as the bounded delivery guard; this switch adds the probe and supersedes the guard. Once a second the rule reads what the peer handed each mhd tunnel, and what this end received and re-sent. A tunnel that **stops delivering** (< 60 % of what the peer handed it), or that is **fighting and losing** (≥ 4 % re-sent *and* < 90 % delivered), for three consecutive windows moves the endpoint's carrier decision to TCP and hands that tunnel over: every later repair then dials TCP, which is the fallback's own mechanism on measured evidence instead of on a dial that happened to fail. A tunnel that is only re-sending (≥ 4 %) while still delivering is a path to *measure*: the rule hands one tunnel to the other carrier through the same no-disruption handover the hatch drives, places new streams over the pool's tunnels as it always does, and compares the two carriers on carried bytes — materially more moves the endpoint's decision (under the same switch cooldown), materially less gives the tunnel back and backs off ten minutes, and a probe that carried nothing in its window is held rather than judged. The floors and the one-sided shape (mhd → TCP only; a TCP tunnel's retransmit state stays in the kernel) are in [internals.md](internals.md#the-tunnel-pool). **Why it is off by default**: it has never been measured to improve a cell. On the `chatty` workload under a 1 250 packets/s policer the fallback already moves the pool to TCP within seconds, before a verdict confirms; on a 5 %-loss leg a short-connection load collapses on mhd before the rule has the volume it requires (HANDOFF.md, "the carrier-policy validation"). Arming it is an operator's decision, made knowing that.
| `MOLEHILL_L3_WIRE=ip` | selects the plain-IP wire on that end, if the negotiated format has not already chosen it | a diagnostic override for the mixed-format path: it forces `StartForwardTransparent` to `Ip`, so a Linux↔Linux pair exercises the same conversion a macOS/Windows peer uses. Values `ip`/`vnet`/`auto`; anything else is reported at debug and ignored. Do not deploy it as a tuning knob — the server negotiates the format from both devices |
| `MOLEHILL_L3_STATS=1` | one line per second per transparent data path, one per retired lane, and one per claim slot of every claim on its device | the data path's cumulative counters — `forwarded`, `dropped(not_ip, malformed, unclaimed, no_slot, no_channel)`, `channel_errors` — then its gaps and rates (`read_gap_max_ms`, `write_gap_max_ms`, `queue_wait_max_ms`, `offered_per_s`, `forwarded_per_s`), which are what say whether frames stopped arriving, stopped being queued, or stopped being carried. A **retired lane** gets one `gone` line with what it carried and lost (`offered`, `enqueued`, `overflow`, `disconnected`, `injected`). Then **each claim slot**: `live`, `lane`, `carrier`, `flows`, `forwarded`, `no_channel`, `offered`, `enqueued`, `overflow`, `disconnected`, `injected`, the peer's own report of that lane (`peer_offered`, `peer_refused`), and `draining` / `peer_draining`. That is how a lane set is told from a stack (all the traffic on `member=0` is a claim that is not spreading), `no_channel` on a slot is the traffic a dead lane dropped, and the `peer_*` pair is the half this end cannot see — the one a carrier is judged on when the loss is at the offering end |

The counters are cumulative, so a reader that knows the window — or takes the
first and the last line of a run — gets per-second rates and cost per unit. The
pool and placement lines are the S1 observation of the shared pool (what it
does, and why the numbers are aggregated rather than per event:
[internals.md](internals.md#the-tunnel-pool)). `MOLEHILL_STRIPE_COUNT` is an
internal measurement override for the width a visitor's group *starts* at; the
production default starts at one, without a configuration key.

## Tuning

The step-by-step way to pick `tunnels` and the data-encryption switch for
your workload is the [decision tree](#choosing-your-configuration-decision-tree)
above (with the trade-offs and how to validate them). This section covers
the per-connection knobs.

From v0.4.7, molehill enables TCP_NODELAY by default on every TCP connection: the control channel, the data-plane tunnels, both ends of each data channel, the visitor-facing sockets, and the client's connection towards the local service. This benefits latency and interactive applications like SSH, RDP and Minecraft servers.


TCP keepalive is also enabled by default on these sockets (20s idle time, 8s probe interval), so pooled data channels that were silently dropped by NATs or middleboxes are detected instead of being handed out to visitors.

### Host socket buffers for the mhd carrier

The mhd data plane asks each UDP socket for a **32 MiB** receive and send
buffer; the carrier's own window is 16 MiB per connection. Linux clamps a socket
request to `net.core.rmem_max` / `net.core.wmem_max` — **208 KiB on a stock
host** — and still reports success, so the request is not the buffer that was
granted. A process that is granted less than it asked for says so **once at
`INFO`**, naming the pair it got and the two sysctls. To honour the ask on a
host that carries mhd bulk:

```bash
sysctl -w net.core.rmem_max=33554432
sysctl -w net.core.wmem_max=33554432
```

Make it persistent with `sysctl.d`; the process re-reads the granted sizes at
startup. A clamped socket does not fail — the window still bounds what can be in
flight — but a burst overruns the buffer far sooner, which is what shows up as
retransmits and a collapsed bulk rate rather than as an error. At the engine's
1400-byte datagram (the ceiling; a session shrinks to the path MTU), 10 Gbit/s
is about 893 000 packets per second; per-packet AEAD is the carrier's structural
cost
([Internals](./internals.md#mhd-datagram-size-follows-the-path-mtu)).


## Status API

An optional, read-only view of what a running **client** is carrying: its
profiles, services, sessions (with their connection and failure state), their
tunnel pools with per-tunnel bytes and mhd ARQ health, each data endpoint's
carrier decision, and a
transparent client's claims and lanes. JSON over one HTTP endpoint. The
frontend is a separate program, following the split used by mihomo's
external-controller: point a panel or a script at the endpoint. This daemon
ships no UI.

```toml
config_version = 2

[client.identities.host]
private_key = "8JlJQXXN0lFqz5ghIjJRq3bfRiCDKJHuXxbfu5jIxWE=" # Necessary. The client private key, base64 32 bytes

[client.servers.edge]
control_addr = "server.example.com:2333"
identity = "host"

noise.public_key = "mEnUEACy9UrTBmwoCJb6fcKWBRdvfD9XzuBVsroOLFg=" # Necessary. The server public key, base64 32 bytes; the handshake is fixed KK
noise.data_enable = true # Optional. Encrypt this profile's data channels (tunnels and lanes). Default: true; the control channel is always Noise

[client.status]
bind_addr = "127.0.0.1:9090"   # default suggestion: the loopback
token = "a-long-random-string" # required; one non-whitespace run, at least 8 characters (`--check` warns below 32, `molehill --gen-token` makes 64) # security-scan:allow documentation placeholder

[client.services.echo]
server = "edge"
local_addr = "127.0.0.1:8080"
remote_bind_addr = "0.0.0.0:2334"
```

The token must be at least eight characters and contain no whitespace; load
refuses anything shorter or with whitespace, and `--check` warns below 32 — the
generated token is 64 hex characters (256 bits).

**The answer is layered.** Top-level metadata identifies the contract and
process: `schema_version` (bump on an incompatible shape; additive fields leave
it alone), `version`, `commit`, `protocol_version` and `uptime_s`. `summary`
counts services, claims, pools and sessions. `summary.services` and
`summary.claims` each report `configured`, `active`, `down` (`configured` -
`active`), and split the rest into `disabled`, `registering`, `rejected` and
`disconnected`, so an intentionally disabled entry can be read apart from an
outage.

**Profiles.** `profiles[]` lists every server profile the client runs on — each
configured `[client.servers.<name>]` entry, including disabled and unused
ones, or for a transparent client one lowered profile per claim — with `name`,
`enabled`, `identity` (the `[client.identities.<name>]` it dials with),
`control_addr`, resolved `data_addr`, `carrier` (`auto`, `mhd` or `tcp`: the
configured preference, never what a live tunnel happens to use), `tunnels`
(resolved pool width; `null` on a build without `multiplex`; an L3 claim's
traffic uses its lane budget, not this field), `data_enable`, and `session_id`
(the live session carrying the profile's enabled services, or `null`). A
disabled profile, or one with no enabled service, has `session_id: null`.

**Sessions.** `sessions[]` lists every control session (`id`, `endpoint`,
`profiles`, `connected`, `state`, `failures`, optional `last_error` and
`retry_in_ms`, `services`, `pools`) whether or not it answered this request; a
session added by hot reload is visible, and two sessions on one endpoint are
two entries. `profiles` names the configured profiles whose enabled services
use that session (several when profiles share one). `connected` says whether
the session answered this request's snapshot inside the shared 100 ms budget.
`state` is what the session's own reconnect loop last knew: `connecting`
(resolving, dialing or handshaking), `connected`, `backoff` (waiting to retry)
or `failed` (a fatal protocol or heartbeat error ended the task and needs a
human). `failures` counts consecutive failed attempts in the
current outage, `last_error` is the last failure sentence while it lasts, and
`retry_in_ms` is present in `backoff`. A busy session can therefore read
`connected: false` with `state: "connected"` if it missed the 100 ms probe; a
reconnecting one reads `state: "backoff"` with the reason; a fresh one reads
`state: "connecting"`.

**Services.** `services[].configured` is the resolved shape: `kind`, `enabled`
(effective: `false` when the service itself or its server profile is disabled,
and then the actual state is `disabled`), `profile_enabled` (the profile's own
switch; with `enabled` this tells which layer turned it off), `profile` (the
`[client.servers.<name>]` name it uses), `session` (the server endpoint it
dials), `session_id` (the `sessions[].id` carrying the profile's enabled
services, or `null`), `data_transport` (`noise` or `plain`), `remote_addr` and
`local_addr` (omitted for a transparent claim). `services[].actual.state` is
`active`, `registering`, `rejected`, `disabled` or `disconnected` when no
session answered; a rejected service also carries the server's `error`
sentence, while a `disconnected` service is where an unreachable session shows
up: read its session's `state` and `last_error`. A service the server refused
for a condition that can clear — a bind conflict, or an address another
registration still claims — stays `rejected` with that `error` while its
retries back off, then reports `registering` and `active` once one succeeds; a
policy refusal stays `rejected` until a reconnect (a server restart with a
wider policy) or a config reload replays it. Additions and removals at runtime
follow hot reloads. `actual.local_failures` counts failed connections to the
service's local backend since the service's session placed it, and
`actual.last_local_error` is the latest failure sentence (absent while none has
failed); a dead backend leaves `actual.state` at `active` because there is no
health check (see [A local service that is down](#a-local-service-that-is-down)).

**Pools.** `pools[].configured.size` is the width asked for; `actual.size` is
what is live (up to two over the configured width while a carrier mix holds
spares), `session_up` is false when the owning session did not answer (the
registry's stale counters are suppressed), and `actual.streams`, `pending`,
`idle_tunnels`, `busiest_streams` and `accepting_tunnels` are the utilization
view. `grows`, `shrinks`, `handover` and the per-tunnel counters are actual.
When `session_up` is false, those live counters and `tunnels` are zero or
empty; `configured.size` remains. A live pool is no longer dropped because its
snapshot lock was momentarily busy — the status query waits for the snapshot.
A pool belongs to one connection: a reconnect (or a client shutdown) shuts the
old session's pools down, so `pools` shows one per endpoint and transport rather
than one per reconnect.
`claims[].configured.lanes` is the budget share; `actual.lanes_live` and
`actual.lanes` are what is attached. On a **TCP** carrier the two mhd-only
counters are `null`; the tunnel, its carrier and its delivered/written bytes are
still present.

**Carriers.** `carriers[]` lists every data endpoint an answering session has
made a carrier decision for, one entry per endpoint and session; the decision
is per endpoint because the network path is, and a profile that has not dialed
its data plane yet has none. `carrier` is the carrier chosen now (`mhd` or
`tcp`); `preference` is the configured preference the choice was made under
(`auto`, `mhd` or `tcp`); `reason` is the last decision's own sentence — the
initial choice, the mhd failure that fell back to TCP, the evidence behind a
deliberate switch, or mhd coming back; and `since_s` is how long ago it was
taken. `reconsider_in_ms` appears while a
re-decision is due: the mhd re-probe after a fallback, or the end of a
switch's hold. A fallback to TCP is therefore readable here even though its
`INFO` line is printed once; once a fallback's cooldown has elapsed, a new
channel probes mhd again while `carrier` keeps saying `tcp` until mhd actually
comes up. A build without a carrier choice reports an empty list.

```json
{
  "schema_version": 1,
  "version": "1.1.0",
  "commit": "v1.1.0",
  "protocol_version": "6.2",
  "uptime_s": 1234,
  "summary": {
    "services": { "configured": 2, "active": 1, "down": 1, "disabled": 0, "registering": 0, "rejected": 0, "disconnected": 0 },
    "claims": { "configured": 1, "active": 1, "down": 0, "disabled": 0, "registering": 0, "rejected": 0, "disconnected": 0, "lanes_configured": 2, "lanes_live": 1 },
    "pools": { "live": 1, "tunnels_configured": 4, "tunnels_live": 4, "streams": 2 },
    "sessions": { "configured": 1, "connected": 1 }
  },
  "profiles": [
    { "name": "edge", "enabled": true, "identity": "host", "control_addr": "server.example.com:2333", "data_addr": "server.example.com:2333", "carrier": "auto", "tunnels": 4, "data_enable": true, "session_id": 0 }
  ],
  "sessions": [
    { "id": 0, "endpoint": "server.example.com:2333", "profiles": ["edge"], "connected": true, "state": "connected", "failures": 0, "services": 1, "pools": 1 }
  ],
  "services": [
    {
      "name": "db",
      "configured": { "kind": "tcp", "enabled": true, "profile_enabled": true, "profile": "edge", "session": "server.example.com:2333", "session_id": 0, "data_transport": "noise", "remote_addr": "127.0.0.1:8080", "local_addr": "127.0.0.1:8081" },
      "actual": { "state": "disconnected", "local_failures": 0 }
    },
    {
      "name": "web",
      "configured": { "kind": "transparent", "enabled": true, "profile_enabled": true, "profile": "edge", "session": "server.example.com:2333", "session_id": 0, "data_transport": "noise", "remote_addr": "10.99.0.1:8443" },
      "actual": { "state": "active", "local_failures": 0 }
    }
  ],
  "pools": [
    {
      "key": "session:server.example.com:2333:noise",
      "configured": { "size": 4 },
      "actual": {
        "session_up": true,
        "size": 4,
        "streams": 2,
        "pending": 0,
        "idle_tunnels": 3,
        "busiest_streams": 2,
        "accepting_tunnels": 4,
        "grows": 0,
        "shrinks": 0,
        "handover": null,
        "tunnels": [
          { "index": 0, "streams": 2, "pending": 0, "accepting": true, "carrier": "mhd", "delivered_bytes": 0, "written_bytes": 0, "mhd_datagrams_out": 9, "mhd_retransmits": 0 }
        ]
      }
    }
  ],
  "carriers": [
    { "session_id": 0, "endpoint": "server.example.com:2333", "carrier": "mhd", "preference": "auto", "reason": "auto: mhd first", "since_s": 1234 }
  ],
  "claims": [
    {
      "name": "web",
      "endpoint": "10.99.0.1:8443",
      "configured": { "lanes": 2 },
      "actual": {
        "state": "active",
        "lanes_live": 1,
        "flows": 2,
        "lanes": [ { "slot": 0, "flows": 2, "handover": false } ]
      }
    }
  ]
}
```

The example mixes a forwarding service (`db`) and an L3 claim (`web`) to show
both shapes; a real answer is one mode or the other. The `tunnels` array is
truncated; the counts cover the whole pool.

A transparent (L3) client writes the same block as `[transparent.status]`; the
answer carries its claims and their lanes beside its pools.

Without the block, the feature is off: no listener or endpoint. With the block:

- `GET /status` is the report: it answers `application/json` when the request
  carries `Authorization: Bearer <token>`, and `401` with a
  `WWW-Authenticate: Bearer` challenge otherwise. The comparison runs over a
  digest, so timing leaks nothing about the token. `HEAD /status` answers the
  same headers without the body. `OPTIONS /status` answers a browser's
  preflight (`204`, no body) without requiring the token and names
  `GET, HEAD, OPTIONS` as the allowed methods and `Authorization` as the
  allowed header. Any other method is `405` with `Allow: GET, HEAD, OPTIONS`;
  any other path is `404`.
- The answer lists every configured service and claim beside its actual
  state, and every live pool with its configured width beside its live
  tunnels, stream distribution and per-tunnel counters; each data endpoint's
  carrier decision names its carrier, reason and age. `disconnected` marks
  a configured entry no session answered for; a session between reconnects is
  a gap in the report, not an error: what is still known is what is shown.
- `Access-Control-Allow-Origin: *` is sent on every response, the `401` and
  `405` included, so a browser panel on another origin can send its bearer
  token and read both the report and a refusal; responses also carry
  `Cache-Control: no-store` and `X-Content-Type-Options: nosniff`.
- The listener is bound at startup: when `bind_addr` cannot be bound the client
  fails to start with an error naming `status.bind_addr` (or
  `transparent.status.bind_addr`), rather than running without its configured
  endpoint.
- Why the client and not the server: the tunnel pool and the lane
  allocator are the client's, and the server's own per-tunnel health
  arrives at the client as the tunnel report — one process already holds
  the full picture. The control port carries the client's protocol and its
  authentication, not HTTP; teaching it to sniff requests is a parser on
  the one connection the data plane trusts, which is why this is a
  separate listener.

**Upgrading from 0.11.1:** the flat fields moved under `configured` and
`actual`: `services[].{kind,remote_addr,local_addr}` -> `services[].configured.*`,
`services[].state` -> `services[].actual.state` (a transparent claim's
`local_addr` is omitted; its lanes are `claims[].configured.lanes`), `pools[].count` ->
`pools[].configured.size`, `pools[].size` -> `pools[].actual.size`,
`pools[].{grows,shrinks,handover,tunnels}` -> `pools[].actual.*`, and
`claims[].lanes` -> `claims[].actual.lanes`. `pools[].carrier` is gone; use
`pools[].actual.tunnels[].carrier`. `summary` is new. Update a panel or script
that reads the old shape.

Binding it beyond the loopback publishes the machine's own topology —
make that decision deliberately, with the token, and behind whatever the
host already has.

Use `curl` with one header and one path to read the JSON.

```sh
# Per-tunnel health: what each tunnel carried, and what its carrier made it re-send
curl -sS -H 'Authorization: Bearer <token>' http://127.0.0.1:9090/status \
  | jq '.pools[].actual.tunnels[] | {index, carrier, delivered_bytes, mhd_retransmits}'

# Watch the re-send counter: a carrier losing traffic re-sends by the thousands,
# a healthy one sits at ~nothing (this is the signal the carrier rule acts on)
watch -n 1 "curl -sS -H 'Authorization: Bearer <token>' http://127.0.0.1:9090/status \
  | jq '.pools[].actual.tunnels[].mhd_retransmits'"
```

## Examples & deployment

Worked examples for the common scenarios — minimal, Noise, UDP, one file,
iperf3 — plus the systemd units and the container / compose / Quadlet
deployments are in [Deployment & examples](./deployment.md).

## Usage notes

### Heartbeat

- The client derives its timeout from the cadence the server declares in the session ack: `max(10 s, 2 × server.control.heartbeat_interval + 5 s)`. Leave the server profile's `heartbeat_timeout` unset unless you want a different one; a value below the derived floor is refused when the session connects, naming the server's interval and the floor it needs — that session stops with an `ERROR` and is not retried, while the process and its other sessions keep running — and `0` disables the check. The floor follows the cadence the server declares at that moment, so a value that fits a quiet server (30 s cadence, floor 65 s) is refused by a busy one (60 s cadence, floor 125 s).
- One session carries one timer, so the timeout is a session-level fact owned by the server profile; a service cannot override it, because a service that wanted faster detection would still share the timer with its siblings. Give the service a different profile to give it a different timer.
- Set `server.control.heartbeat_interval = 0` to disable heartbeats; the client then has no cadence to derive a timeout from.

### A local service that is down

- **A service is registered for as long as its client runs.** There is no health check and no health-driven deregistration: `local_addr` does not have to be up when the client starts, and nothing is withdrawn from the server when it goes down.
- A visitor whose request cannot be forwarded to `local_addr` (connection refused, timeout, ...) gets a **failed request for that connection only** — the same thing any reverse proxy in front of a dead backend does. The visitor's client sees the connection close or reset; the reason is logged on the client (`service=<name>`). Other visitors and every other service of that client are unaffected.
- Recovering a backend needs no action from molehill. Start it whenever you like, and the already-registered service forwards again — and a backend that flaps does not cost the client a re-registration cycle.

### UDP services

- The datagram limit follows the service's `udp_buffer_size` (default 2048 bytes, up to 65535): a datagram larger than it is **truncated to that size** on the way in — the first `udp_buffer_size` bytes are delivered and the rest is discarded — so the channel stays usable but the payload is short. Measured on a `udp_buffer_size = 1024` service: a 2000-byte datagram arrives at the backend as 1024 bytes and its reply reaches the visitor as 1024 bytes. Size it for the largest datagram the service sends, configure it identically on both ends, and remember that the server enforces its own copy received at registration time.
- **Session affinity**: all datagrams from one visitor address travel a single data channel and leave the client through one dedicated local socket for the visitor's whole session, so stateful UDP services (game servers like Minecraft Bedrock/RakNet, QUIC, WireGuard, ...) see a stable `(ip, port)` and their sessions stay intact.
- A mapping (and its local socket) is cleaned up when the peer has been quiet for its adaptive lifetime: four times the largest gap observed for it, bounded to 30-300 s. The next datagram re-binds a fresh socket, which changes the source port the local service sees.

### Transports

Transport setup — the KK keypairs and `data_enable` — is documented step by
step in [Transport](./transport.md): generate one keypair per host and write
the peer's public key beside your private key.

- **Data encryption** is the only transport switch: `noise.data_enable` on the
  server profile (default true for a forwarding
  client, false for a transparent one). The control channel is always KK and
  has no switch.
- **No proxy.** The dialer has no proxy implementation; a config that still
  writes a proxy key is refused at startup.

### Hot reload

- Editing the client config while running: general changes (Noise keys, addresses, and profile-level data-plane settings such as `tunnels`, `carrier` and `noise.data_enable`) restart the instance; adding, removing, or modifying a service applies without a restart (services are unregistered/re-registered over the existing control channels). Changing only a server profile's `enabled` switch is applied as those services stop or start without restarting the instance; every other profile edit restarts it. A transparent (L3) client is one instance for its whole config: any change to `[transparent]` restarts it.
- Editing the server config while running: any change to `[server]` restarts the instance. The server owns no per-service configuration, so there is nothing to apply incrementally; its clients reconnect and re-register on their own.
- Keep the file valid while editing — an invalid config is rejected at startup or reload, and the previous state keeps running.

### Multiple services and instances

- One client config can forward many services (multiple `[client.services.<name>]` blocks), and several clients can connect to the same server. Service names are the table keys of one client config, so they are unique within that client; the server identifies a service by its session and id rather than by its name, so two different clients may register the same name — it only labels the server's log lines.
- To run several independent molehill pairs on one host, use different ports for the control and data listeners and separate config files (the [systemd units](./deployment.md#systemd) show templated instances).

## Troubleshooting

| Symptom | Cause / fix |
|---|---|
| `Server rejected service <name>: Port N rejected ... allow_ports` | The requested `remote_bind_addr` port is not whitelisted on the server, or the server has dynamic registration disabled. This is a policy refusal: the service stays `rejected` until a reconnect (a server restart with a wider policy) or a config reload replays it. Fix `allow_ports` and restart the server, or reload the client. |
| `Port N is already in use` | Another service (or another program) holds that port on the server. The client treats the refusal as transient and retries with backoff (1 s, doubling to 30 s), so the service becomes active on its own once the port is free — no client restart or config reload needed. If it never frees, pick a different `remote_bind_addr` port. |
| `Protocol version mismatched ... Please update` | One side runs a molehill that does not speak this build's dialect, **v6.2** (v1.1.0 serves v6.1, v1.0.0 serves v6.0, and every older release its own dialect). A peer of another dialect is refused on the connection it happens on, in either direction; upgrade both ends together. |
| The client stops naming its protocol after a server's hello never arrives | The server is older than this build: it reads the version, fails its own check and closes that connection. Upgrade the server first, or run a client of the server's version. |
| `Failed to do noise handshake` on the client; the server logs one `WARN` `Refused a Noise handshake: the client key is not in any [server.clients] entry` (later failures at `DEBUG`) | The client's Noise identity is not a `[server.clients.<name>].public_key` on that server, or its private key is not the half of one. Authorize the client's public key in a `[server.clients.<name>]` entry; the Noise key is the whole client identity — there is no token to match. |
| `Refused an ingress connection: 256 handshakes are pending (or one peer holds 64)` in the server log | The server is holding its maximum unauthenticated TCP handshakes: a peer that never finishes its handshake, or a flood. The connection is closed at accept. This is a DoS bound, not a capacity limit — see [Server ingress limits](#server-ingress-limits). |
| `Failed to connect to <addr>: Connection refused` | Server not running, wrong `[client.servers.<name>].control_addr` port, or `server.control.bind_addr` not reachable. |
| Config starts but the connection fails with a resolve error (`failed to lookup address information`) | These address keys are only checked for a `:` in the string, not parsed as socket addresses: `[client.servers.<name>].control_addr`, `.data_addr`, `server.data.bind_addr`. A bare IPv6 literal such as `"::1"` therefore passes startup and has no port, failing when the address is resolved. Always write host **and** port, bracketing IPv6 literals — `"[::1]:2333"`. (A service's `remote_bind_addr` is parsed as a `SocketAddr` and rejected at startup instead.) |
| Repeated `Heartbeat timed out` | The network path drops the connection, or the server stalls. A configured timeout *below* the derived floor does not appear here — it is refused when the session connects. |
| Noise handshake fails | Keypairs do not match: each side needs its own private key and the other side's public key. |
| UDP traffic not flowing | Check `protocol = "udp"`; datagrams larger than `udp_buffer_size` are truncated to it; a mapping is re-bound after its adaptive idle lifetime. |
| Stateful UDP sessions (games, QUIC, WireGuard) break mid-session | Ensure both ends run a version with UDP session affinity (≥ this fix); a peer quiet for its adaptive lifetime is re-bound to a fresh local socket (new source port) on the next datagram — keep it talking or accept the re-bind. |
| `Failed to read cmd: early eof` warnings | The peer closed the channel (restart or shutdown); the client reconnects automatically. |
| An IPv6 claim's visitors get nothing | On Linux, check that the `/128` is on the device (the daemon assigns it when missing), add the `ip -6 rule from <addr>` and the `ip -6 route` in table 100, and enable `net.ipv6.conf.all.forwarding=1` on the server. The refusal prints the exact commands when the local address is missing. macOS needs an `inet6` pf rule; Windows needs a `/128` route and IPv6 forwarding. |
| `Interface <tun> does not exist. Prepare it first` (Linux; client, or a registration rejection on the server) | On Linux the daemon creates a missing device, so this means creation failed (check that `ip` is on `PATH` and the process has `CAP_NET_ADMIN`) or the device disappeared. Run the `ip tuntap add dev <tun> mode tun` and `ip link set <tun> up mtu 1400` lines the message prints (recipes: [Deployment](./deployment.md#transparent-services)). macOS/Windows create their own device. |
| `This server does not serve transparent (L3) services: [server.transparent] is not configured` (registration rejection) | The server's own switch is off, so the registration was refused by policy before the device was looked at. Add the table to the **server's** config if this host is meant to route the claimed address, or drop the service from the client. |
| `Transparent service claims <ip>, but no local interface carries it` | The client must own the address it claims. For IPv4 run the `ip addr add <ip>/32`, `ip rule add from <ip> lookup 100` and `ip route add default dev <tun> table 100` lines; for IPv6 the same commands with `ip -6` and `/128`. The refusal prints the exact family's commands. |
| `Reverse-path filtering is on (net.ipv4.conf.<tun>.rp_filter = 1)` | Injected packets carry the visitor's source address, which a strict check drops. Run the `sysctl -w` line the message prints; both `net.ipv4.conf.<tun>.rp_filter` and `net.ipv4.conf.all.rp_filter` must read `0`. |
| `Address <ip:port> is already claimed by another transparent service on this server` | Two clients claim the same endpoint; the first claim is held for the lifetime of its registration. Give one of them another address or port. |
| `protocol = "transparent"` is refused inside a `[client.services.<name>]` entry, with a message naming `[transparent.claims.<name>]` | A client that owns its public address is not a forwarding client: move the entry to a `[transparent]` block and start that process with `--transparent`. See [Transparent (L3) services](#transparent-l3-services). |
| A v1.0 config is refused with `` `config_version = 2` is required; the version-1 configuration schema was removed in v1.1.0 `` | Add `config_version = 2` and rewrite it to the current schema: see [Migrating from v1.0 to v1.1](#migrating-from-v10-to-v11). |
| The config is refused for an unknown field (`default_token`, `[client.control]`, `[client.data]`, `public_bind_addr`, a service's `remote_addr` / `token` / `noise`) | Those keys belong to the v1.0 schema and were removed. A client declares a `[client.identities.<name>]` and a `[client.servers.<name>]` instead, and every service names its profile with `server = "<name>"`; a server declares `[server.clients.<name>]`. See [Migrating from v1.0 to v1.1](#migrating-from-v10-to-v11). |
| The config is refused for an unknown field `token`, `previous_token` or `default_token` on a server profile, a `[server.clients.<name>]` entry, `[transparent]` or a claim | The control plane has no shared token: the Noise key pair is the whole client identity and `[server.clients.<name>]` authorizes a public key and a port scope. Delete the field; keep a token only for the status API (`[client.status].token`, `[transparent.status].token`). See [Migrating from v1.0 to v1.1](#migrating-from-v10-to-v11). |
| A `[transparent]` block refused at startup with the platform reason, or with a message naming the missing `transparent` feature | A transparent client runs on Linux and macOS with the `transparent` feature (part of the default set). Windows can serve transparent clients but cannot be one; run the client under WSL2 (Linux) or on Linux/macOS. |
| A claimed address's visitors get nothing, and `MOLEHILL_L3_STATS=1` counts `unclaimed` drops | The routing is incomplete: the server needs a route for the claimed address into its device and the client the `from <ip>` rule plus its table route (see [Deployment](./deployment.md#transparent-services)). `unclaimed` is a packet whose destination no claim registered yet (the reconnect window), `no_slot` is a registered claim whose members all refused it — a retirement that has not finished — and `no_channel` means a member's queue was full, or that the member a flow is placed on is gone; the per-slot lines say which, and their `draining` / `peer_draining` flags say whose retirement it is. |
