# Security Policy

## Supported versions

Only the latest release is supported. Fixes land on `main` and ship in the
next release.

## Reporting a vulnerability

Do **not** open a public issue. Use GitHub's private vulnerability reporting:

**Security → Report a vulnerability** on this repository.

You can expect a first response within a few days. If the report is accepted,
fixes are developed privately and released as soon as possible.

## Scope notes for molehill

- A client is authenticated by its Noise static public key: the control
  handshake matches the client's key against a `[server.clients.<name>]`
  entry, and that entry's `allow_ports` whitelist bounds what the client can
  register. Reports about bypassing either are in scope. The only tokens left
  are the status API's bearer tokens (`[client.status].token`,
  `[transparent.status].token`), which protect a read-only local endpoint.
- Transport-layer concerns (Noise handshake and key handling)
  are in scope. Transport docs: [docs/transport.md](docs/transport.md).
- Supply-chain reports (a compromised dependency or CI action) also go here;
  actions are pinned to commit SHAs and audited by `cargo audit` /
  `cargo deny`.
