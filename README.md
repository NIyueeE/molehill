<p align="center">
  <img src="assets/molehill.svg" width="257" height="257">
</p>

<h1 align="center">molehill</h1>

<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/github/license/NIyueeE/molehill.svg"></a>
  <img src="https://img.shields.io/github/v/release/NIyueeE/molehill.svg">
  <img src="https://img.shields.io/badge/rust-stable-93450a.svg">
  <img src="https://github.com/NIyueeE/molehill/actions/workflows/ci.yml/badge.svg">
</p>
<p align="center">
  <img src="https://img.shields.io/github/stars/NIyueeE/molehill.svg">
  <img src="https://img.shields.io/github/forks/NIyueeE/molehill.svg">
  <img src="https://img.shields.io/github/last-commit/NIyueeE/molehill.svg">
</p>

<p align="center">A secure, stable, high-performance reverse proxy for NAT traversal, with transparent (L3) clients.</p>

[English](README.md) | [简体中文](README.zh.md)

molehill exposes a service on a device behind NAT to the Internet through a server with a public IP, like [frp](https://github.com/fatedier/frp) and [ngrok](https://github.com/inconshreveable/ngrok).

The client chooses how to expose a service:

- **Forwarding (L4)** — the server binds a public port and relays connections
  into the tunnel. The usual shape, and what every tool in this space does.
- **Transparent (L3)** — the client **owns the public `ip:port` itself**. The
  server routes whole IP packets into the tunnel and the client's own kernel
  answers the visitor, so the backend sees the visitor's real source address
  and the server holds no connection state for the flow at all. Use this
  mode when the real source address matters — a mail server, a game server,
  anything that logs or rate-limits by peer. Linux and macOS clients and
  servers; Windows servers; a Windows client runs under WSL2.

<!-- TOC -->

- [molehill](#molehill)
  - [Features](#features)
  - [Benchmarks](#benchmarks)
    - [The v1.0.0 run](#the-v100-run)
  - [Quickstart](#quickstart)
  - [Configuration](#configuration)
  - [Deployment](#deployment)
  - [Documentation](#documentation)
  - [Development](#development)

<!-- /TOC -->

## Features

- **Transparent (L3) clients: the device behind NAT owns its public IP.**
  Linux and macOS run both ends; a Windows server can serve a transparency
  claim, while a Windows client runs under WSL2. A `[transparent]` block is a
  run mode of its own: the server binds nothing, routes whole IP packets into
  the tunnel, and the client's kernel answers the visitor — so the backend
  sees the visitor's real source address, TCP keeps its end-to-end semantics,
  and the server holds no socket and no per-flow state for the connection.
  Nothing is translated; both IPv4 and IPv6 are carried. It lowers into the same
  engine the forwarding path uses, so the wire and the data path are shared. The daemon installs no route
  itself: on Linux it attaches to a TUN device you created; on macOS and
  Windows it creates the ephemeral device because those platforms have no
  persistent equivalent, and the operator still owns the routes, forwarding
  and firewall rules. Serving L3 is the *server operator's* decision
  (`[server.transparent]`), and without it a claim is refused by policy before
  any device is looked at. See
  [Configuration](./docs/configuration.md#transparent-l3-services) and
  [Deployment](./docs/deployment.md#transparent-services) for the recipes and
  the privileges each platform needs.
- **High throughput** — measured against frp, rathole and nps on one host with the same method; the published numbers are [below](#benchmarks).
- **Small binary** — the `minimal` profile builds a **1.84 MiB** client binary and a **2.55 MiB** embedded one (measured 2026-10-17; see the [build guide](docs/build-guide.md)).
- **Client-authoritative services** — the server needs no per-service configuration: clients declare what to expose (including the public port) and the server enforces an `allow_ports` whitelist. A token per client identity authenticates the client.
- **Multiple servers, profiles and identities** — `[client.identities.<name>]` and `[client.servers.<name>]` are peer-level tables: a service names a server profile, and a profile owns its control/data endpoints, token, pool width, retry/heartbeat policy, carrier preference and data encryption. A server authorizes named `[server.clients.<name>]` entries, each with its own Noise public key, token and optional port whitelist. Every config carries `config_version = 2`; `molehill --check` shows the effective mapping.
- **Multiplexing** — every data channel of a forwarding service rides as a yamux stream over one of a fixed pool of tunnel connections (the server profile's `tunnels`, default 4) — no per-connection handshakes, fewer file descriptors, throughput beyond a single TCP flow, and head-of-line isolation (a lost segment stalls only its own tunnel). The pool is established at service start and never resized for load (a dead tunnel is repaired); the data plane itself runs over mhd (feature `mhd`)  — and falls back to TCP when an mhd session cannot be established, which is what `MOLEHILL_DATA_CARRIER` forces apart for a measurement. A transparent (L3) claim is the one shape that does not multiplex — its channels *are* its carrier connections, allotted by the lane budget and lent between claims as their flows come and go (`[transparent.data].lend`) — and the profile knobs are covered in [Configuration](./docs/configuration.md).
- **Security** — a token per authorized client is mandatory and the `allow_ports` whitelist bounds what any client can expose. The control channel always speaks Noise with the fixed KK handshake: both ends know each other's static X25519 key, so a man in the middle can impersonate neither, and a plaintext control leg is refused because it would publish the credential every data channel authenticates with. Both ends refuse to start without a key pair (`molehill --genkey`). One keypair per host, no PKI and no CA. A *profile's* data channels or an L3 lane may still run plain (`data_enable = false`) where the payload carries its own crypto.
- **An optional status API** — a token-gated `GET /status` on its own listener, answering what the client is carrying as JSON, so a panel or a script can read it. See [Configuration](./docs/configuration.md).
- **Hot reload** — services can be added or removed dynamically by hot-reloading the configuration file.

## Benchmarks

Single-machine comparison (`visitor -> server -> client -> backend`, all four
hops on one host), measured through the tunnel: the probes dial each tool's
exposed port, never the backend it forwards to. Method, chart reading and
reproduction: [Benchmarks](./docs/benchmarks.md); the decision tree behind the
settings, and the two numbers worth measuring on your own path:
[Configuration](./docs/configuration.md#choosing-your-configuration-decision-tree).

### The v1.0.0 run

Single host, `visitor -> server -> client -> backend`, all four hops on one
machine, measured through the tunnel: the probes dial each tool's exposed port,
never the backend it forwards to. One sweep on **2026-12-14** with the v1.0.0
binary's defaults (the `mhd` carrier over a pool of four UDP lanes that each
carry their own streams, the control channel and every record sealed with
AES-256-GCM, and a service's new streams placed on the carrier its traffic
suits) beside frp 0.72.1, rathole 0.5.0 and nps 0.26.10. One round, no A/A twin,
so every row is a per-cell reading rather than a speed difference between arms;
the comparability rule is in [Benchmarks](./docs/benchmarks.md#comparability).

The record is `benches/records/results-bench-v1.0.0.json`: revision
`v0.11.2-11-g93bb859`, clean tree, fingerprint `9e0c642f6b29cf1e`, and 172
measured triples. `just bench gate` reports **PASS** without a baseline; this
record is the next baseline.

![molehill and the peers over the stage schedule](assets/bench-v1.0.0-timeline.png)

The same run as small multiples, one panel per stage, a lollipop per tool:

![Interactive RTT per stage, per tool](assets/bench-v1.0.0-stages.png)

**Interactive stream RTT p99, per stage, on the visitor leg** (ms). Every
degraded stage is shaped, so no winner is marked in those columns; `clean` and
`clean#2` are unshaped. Sample counts and the full reading rules:
[Benchmarks](./docs/benchmarks.md#how-to-read-a-cell).

| tool | clean | rtt100 | loss1 | loss1_deep | loss5 | rate20 | rate100 | rate100_shallow | loss1_rate100 | jitter | clean (repeat) |
|---|---|---|---|---|---|---|---|---|---|---|---|
| molehill (L4) | 1.934 | 401.868 | 1053.948 | 1073.876 | 1654.997 | 426.805 | 197.491 | 3394.796 | 1187.981 | 108.630 | 2.344 |
| molehill (L3) | 1.471 | 401.625 | 1067.928 | 1069.747 | 1452.347 | 431.683 | 216.660 | 3941.060 | 1187.176 | 107.265 | 3.619 |
| frp | 1.641 | 401.593 | 1081.027 | 1057.870 | 2057.953 | 431.862 | 197.748 | 2904.542 | 1210.611 | 106.422 | 17.247 |
| rathole | 2.228 | 401.855 | 1059.825 | 1073.694 | 2441.820 | 436.156 | 197.902 | 3398.791 | 1212.432 | 106.033 | 2.633 |
| nps | 200.776 | 414.278 | 1069.295 | 1067.902 | 2122.145 | 429.066 | 197.086 | 3424.376 | 1220.308 | 115.860 | 101.394 |

**Against v0.11.2.** The previous tag published the same unshaped and shaped
visitor-leg cells, measured with the model it had then on a shorter schedule and
with no tool-free arm. Both are tag positions, so the two sets can be read side by
side. Read the difference as the release's direction; the gate never compares
across models. On the cells they
share, `molehill` (L4) reads **12.645 Gbit/s** at `clean` against 8.641,
**14.929** at `clean#2` against 7.066, and **12.547** at `loss1` against 6.950;
`jitter` goes from 0.019 to **13.714 Gbit/s**, and p99 at `clean` from 30.797 ms
to **1.934**; the capacity ramp holds 8 of 8 streams at 14.936 Gbit/s where
v0.11.2 held 8 of 8 at 8.696. `rtt100`, `rate20` and `rate100` read the same in
both runs, because the harness's own shaper bounds those cells and the proxy has
nothing left to show in them.

**Against the peers.** The reference tools are L4 forwarders, so `molehill` (L4)
is the arm compared; `l3` is this project's second architecture and has no peer
with a TUN path, which is why it sits in the tables beside `molehill` instead of
in the comparison. On the unshaped visitor leg `molehill` reads 1.934 ms p99
against 1.641 for frp, 2.228 for rathole and 200.776 for nps, and carries
12.645 Gbit/s of bulk against 6.102, 27.366 and 0.134. On the tunnel leg, where
each tool's own carrier lives, `loss1@tunnel` reads 65.718 ms for `molehill`,
104.605 for frp, 258.502 for rathole and 289.673 for nps; at `udp_blocked@tunnel`
it reads 1.711 ms against 10.373, 3.145 and 15.679. Per carried Gbit,
`molehill` spends 0.518 CPU-seconds against 0.555 for frp, 0.289 for rathole and
4.161 for nps.

The capacity ramp sustains **8 of 8** streams for the control arm, `molehill`
(both architectures) and rathole, **7 of 8** for frp and **5 of 8** for nps. The
half-close cell returns **65 536 bytes** for the control arm, `molehill` (both
architectures) and rathole, and **0 bytes** for frp and nps. nps carried nothing
at `loss5@tunnel` and `rate100_shallow@tunnel` (its tunnel reset on both the
first attempt and the retry); the record keeps those two cells as `-` with the
instrument's reason, and `just bench gate` reports them as peer findings.

These are one host's v1.0.0 readings: only same-schema, same-method, same-host
runs compare directly. The stage schedule, the run's own noise floor, the drift
and cost panels, and how to reproduce a run are in
[Benchmarks](./docs/benchmarks.md).

A deployment that wants the data plane unencrypted sets
`data_enable = false` on the server profile or on that service's profile and keeps the encrypted
control channel; the cost of that choice is measured at
[Benchmarks](./docs/benchmarks.md#what-each-configuration-choice-costs-per-decision-measurements).

The run's other charts are `bench-v1.0.0-capacity.png` (the load ramp),
`bench-v1.0.0-cells.png` (the timeline cells), `bench-v1.0.0-drift.png` (RSS, fds
and threads over the run) and `bench-v1.0.0-cost.png` (CPU-seconds per carried
Gbit).

## Quickstart

Download a binary from the [release](https://github.com/NIyueeE/molehill/releases) page, or [build from source](docs/build-guide.md) for another platform or a smaller binary.

As with frp, all service definitions live on the client side; the server only sets policy (a token and public key per authorized client, and the `allow_ports` whitelist).

You need a server with a public IP and a device behind NAT running the services you want to expose.

Assuming you have a NAS at home behind the NAT, and want to expose its ssh service to the Internet:

1. On the server which has a public IP

Create `server.toml` and adapt it to your needs. The control channel is always
encrypted — it carries the credential every data channel authenticates with — so
both files carry a Noise key pair. Generate one with `molehill --genkey`, keep
the **private** key here and give the **public** one to the client. Generate
the shared token with `molehill --gen-token` and use the same value as the
client entry's `token` and the client profile's `token`.

```toml
# server.toml
config_version = 2

[server]
# Master switch for dynamic registrations: only ports covered here can be claimed by clients
allow_ports = ["5202"]

[server.control]
bind_addr = "0.0.0.0:2333" # Port that molehill listens for clients

# Required: the control channel is always Noise
[server.noise]
private_key = "kQiSRtS3bs8BoGCJYgFnl1FLrTG1lV53Dj8jSjmg8tE=" # example key # security-scan:allow documentation example key

# Each authorized client: its Noise public key, from `molehill --genkey`, and its shared token
[server.clients.nas]
public_key = "zDdpcSQP+7Y5Mr+7UdEZMkz3gO6NGbQ1hko8/yt5knE=" # example key # security-scan:allow documentation example key
token = "use_a_secret_that_only_you_know" # Shared secret with this client # security-scan:allow documentation placeholder
```

Then run:

```bash
./molehill server.toml
```

2. On the host which is behind the NAT (your NAS)

Create `client.toml` and adapt it to your needs.

```toml
# client.toml
config_version = 2

# Your host's Noise private key, from `molehill --genkey`
[client.identities.nas]
private_key = "8JlJQXXN0lFqz5ghIjJRq3bfRiCDKJHuXxbfu5jIxWE=" # example key # security-scan:allow documentation example key

# The profile this client dials: where the server is, the shared token and the server's public key
[client.servers.edge]
control_addr = "myserver.com:2333" # The address of the server. The port must match `server.control.bind_addr`
token = "use_a_secret_that_only_you_know" # Must match the server's `[server.clients.nas].token` # security-scan:allow documentation placeholder
identity = "nas"

[client.servers.edge.noise]
public_key = "mEnUEACy9UrTBmwoCJb6fcKWBRdvfD9XzuBVsroOLFg=" # The server's public key, from `molehill --genkey` # security-scan:allow documentation example key

[client.services.my_nas_ssh]
server = "edge"
local_addr = "127.0.0.1:22" # The local service to forward
remote_bind_addr = "0.0.0.0:5202" # The public port to expose it at on the server
```

At startup the client registers `my_nas_ssh` on the server, which validates
the port against `allow_ports` and starts forwarding. Adding or removing
services in `client.toml` applies live via hot reload — no server-side edit
needed.

Then run:

```bash
./molehill client.toml
```

3. The client connects to `myserver.com:2333`; traffic to `myserver.com:5202` is forwarded to port `22` on the NAS.

Then `ssh -p 5202 myserver.com` reaches the NAS.

To run `molehill` as a background service, see the
[systemd units](./docs/deployment.md#systemd) or
[container deployments](./docs/deployment.md#container).

## Configuration

`molehill` determines the running mode — server, client or transparent — from
the config file, or you can force it with `--server` / `--client` /
`--transparent`. The full configuration specification, logging and tuning
options are in [Configuration](./docs/configuration.md); ready-to-run examples
are in [Deployment](./docs/deployment.md#worked-examples).

## Deployment

The same binary runs on both ends; the mode comes from the config file:

```bash
./molehill server.toml   # on the public server
./molehill client.toml   # on the device behind NAT
```

Ready-to-run configuration examples, systemd units and container recipes are
in [Deployment](./docs/deployment.md), which also covers the network
requirements and the deployment security notes.

## Documentation

For people running molehill:

- [Configuration](./docs/configuration.md) — full configuration specification, logging, tuning
- [Deployment](./docs/deployment.md) — ready-to-run configs, systemd units and container recipes
- [Transport](./docs/transport.md) — Noise Protocol setup
- [Benchmarks](./docs/benchmarks.md) — how the published numbers are produced, how to read them, how to reproduce them

For people changing it (contributor and governance docs are English-only by
decision — see [AGENTS.md](./AGENTS.md) §3):

- [Checks](./docs/checks.md) — what every gate runs, how to handle a block
- [Lint policy](./docs/lint-policy.md) — lint levels and waiver rules
- [Release](./docs/release.md) — release mechanics, versioning, test builds
- [Structure](./docs/structure.md) — what every file in this repo is for
- [Build guide](./docs/build-guide.md) — build customization, minimal binary
- [Internals](./docs/internals.md) — how control/data channels work
- [Contributing](./CONTRIBUTING.md) — setup and workflow
- [Security](./SECURITY.md) — reporting vulnerabilities
- [`HANDOFF.md`](./HANDOFF.md) — the current working state and the open threads; the closed records are in [`HANDOFF-archive.md`](./HANDOFF-archive.md)

## Development

molehill is written in Rust (2024 edition); `rust-toolchain.toml` declares
`channel = "stable"` with clippy and rustfmt components — never hardcode a
version. What each gate runs, and how to handle a block, is in
[Checks](./docs/checks.md).

```bash
just setup   # activate git hooks (core.hooksPath githooks) + install check tools
just check   # fmt / secrets / machete / docs / ruff (check + format) / clippy + audit / deny / outdated / test
just tag     # release review (githooks/pre-tag) + create the local v* tag
```

molehill is an independent project that began as a fork of
[rathole](https://github.com/rapiz1/rathole); see
[CHANGELOG.md](./CHANGELOG.md) for what each release changed and
[AGENTS.md](./AGENTS.md) for the repository rules.
