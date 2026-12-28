# Transport

The control channel always uses Noise with one handshake:
**Noise_KK_25519_ChaChaPoly_BLAKE2s**. KK authenticates both ends — the
client knows the server's static key and the server knows the client's — so a
man-in-the-middle cannot impersonate either, and a config cannot select an
anonymous suite. That match is the whole authorization: the server accepts a
client only when the client's static public key is one of its
`[server.clients.<name>]` entries, and no shared token is involved. Every
record of the session — control traffic and a TCP lane's data alike — is sealed
with **AES-256-GCM** under keys derived from that handshake, so the handshake
is what authenticates and its own cipher only runs once per session. This page covers the keys, the one switch that controls data
encryption, and the per-profile and L3 overrides. The v1.0 → v1.1 config
migration is on [Configuration](configuration.md#migrating-from-v10-to-v11).

## Noise Protocol

The [Noise Protocol](http://noiseprotocol.org/noise.html) encrypts connections
with X25519 keys and no PKI. Every handshake is fresh, so each connection
derives its own keys.

### Generate a keypair

Run `molehill --genkey` on each host. It prints an X25519 private
key and its public key:

```sh
$ molehill --genkey
Private Key:
cQ/vwIqNPJZmuM/OikglzBo/+jlYGrOt9i0k5h5vn1Q=

Public Key:
GQYTKSbWLBUSZiGfdWPSgek9yoOuaiwGD/GIX8Z1kkE=
```

(Do not use a keypair from the Internet, including this one.) Each host keeps
its own private key and writes the **other** host's public key.

```toml
# Server side
[server.noise]
private_key = "the server's private key"

[server.clients.laptop]
public_key = "the client's public key"

# Client side
[client.identities.host]
private_key = "the client's private key"

[client.servers.edge.noise]
public_key = "the server's public key"
```

Both keys are required and must decode to 32 bytes, or the daemon refuses to
start and names the block and the key. On the client the private key lives in
`[client.identities.<name>]` and the server's public key in the server profile's
`[client.servers.<name>.noise]`. The same pair also seeds the data plane, so one
keypair per host is the normal deployment.

### The fixed pattern

There is no `pattern` key, no `psk` / `psk_location`, no
`resume` and no dialing proxy. The handshake is KK with
ChaCha20-Poly1305 and BLAKE2s in every build; a config that still writes any of
those keys is refused with the replacement (or the note that there is none).
The BLAKE2s hash and ChaCha20-Poly1305 cipher run during the one-time
handshake; session records use AES-256-GCM.

### Control and data channels

The control channel is always encrypted with the client's pair. It
publishes the session nonce the data channels authenticate with, so a plaintext
control leg would hand that credential to everyone on the path; a server
refuses a plaintext control channel on the connection it arrives on.

The **data channels** follow `data_enable` on the server profile:

- `true` (the client default) protects every data channel. A TCP tunnel or a
  direct channel is wrapped in the same KK record stream; an `mhd` stream is
  sealed with a key that its lane's handshake derived, and only a lane's first
  stream performs that handshake. Both ends pay the cipher's CPU per byte, the
  path learns nothing about the forwarded payload, and on the `mhd` carrier
  forward secrecy is per lane rather than per connection.
- `false` sends the data channels plain. The visitor's own TLS/SSH is the
  end-to-end protection in that deployment, and this hop spends no CPU on a
  second encryption. The control channel stays encrypted either way.

```toml
[client.servers.edge.noise]
public_key = "the server's public key"
data_enable = false # this profile's data channels are plain; the control channel is still KK
```

The server needs no switch: it accepts a plain data channel from a client that
chose `data_enable = false` and a Noise one from everyone else, on the same
listener.

### Per-profile overrides

A server profile owns its data-encryption switch and its server's public key.
A service has no Noise table of its own: it names a profile with
`server = "<name>"`, and every setting — the pair and `data_enable` — comes from
that profile. To put a service on another pair or switch, give it another
profile:

```toml
[client.servers.flat]
control_addr = "example.com:2333"
identity = "host"
[client.servers.flat.noise]
public_key = "example.com's public key"
data_enable = false # this profile's data channels are plain

[client.servers.region-b]
control_addr = "region-b.example.com:2333"
identity = "region-b-host"
[client.servers.region-b.noise]
public_key = "region-b's public key"
```

The pair is the session's identity: services on profiles that name the same
host identity and the same server share one control connection, and a different
pair gets a session of its own. `data_enable` alone never splits a session. It
does split the data plane: services of one session that ask for different data
transports each get their own tunnel pool, so a profile's `data_enable` is
honoured whichever of them starts first.

### Transparent (L3) clients

An L3 client writes the same three keys under `[transparent.noise]`. Its
control channel is KK; its lanes default to **plain**
(`data_enable = false`), because what a lane carries is the visitor's own IP
packets and the visitor's TLS is the end-to-end protection:

```toml
[transparent.noise]
private_key = "the client's private key"
public_key = "the server's public key"
data_enable = false

[transparent.claims.web]
remote_bind_addr = "10.99.0.1:8443"

[transparent.claims.web.noise]
data_enable = true                 # only this claim's lanes are encrypted
```

A claim may also override the keypair to reach a second server; unset fields
inherit `[transparent.noise]`.

### Migrating

The v1.0 client-wide `[client.noise]` is gone. Add `config_version = 2`, move
your `private_key` into a `[client.identities.<name>]` entry and your server's
`public_key`, `data_enable` and address into a `[client.servers.<name>]` profile,
and give each service `server = "<name>"`. On the server, `[server.noise]` keeps
only `private_key`, and each client's public key moves to its own
`[server.clients.<name>]` entry. The control-plane token fields are gone too: a
server profile has no `token`, a `[server.clients.<name>]` entry has no `token`
or `previous_token`, and `[transparent]` has no `default_token` or claim
`token` — the keys above are the authentication, and the only token left is the
status API's. `[transparent]` also needs `config_version = 2`. The full mapping is
[Migrating from v1.0 to v1.1](configuration.md#migrating-from-v10-to-v11).
