# tests/AGENTS.md — local rules for the integration suite

Adds to [../AGENTS.md](../AGENTS.md); where they disagree, the root file wins.

What is here: one binary per contract (`integration_test`, `session_test`,
`pool_test`, `log_budget_test`, `interop_test`, `primitives_test`,
`noise_keys_test`, `startup_failure_test`, `status_api_test`,
`status_tcp_carrier_test`, `hot_reload_test`, `mhd_default_test`,
`carrier_policy_test`, `client_lifecycle_test`, `server_lifecycle_test`,
`config_check_test`, `server_ingress_test`, `status_diag_test`,
`watcher_symlink_test`), the shared helpers in `common/`, and the TOML fixtures
under `for_tcp/` and `for_udp/`.

The rules that bite:

- **Serial, always.** `cargo test -- --test-threads=1` (what `just test` runs).
  These binaries bind fixed ports and start real processes; parallel runs
  collide.
- **The fixed ports are 2333/2334.** A killed test leaves its binary holding
  them, and every later run fails at startup with "connection refused", which
  reads like a product bug. Check `ss -ltn | grep :2333` and
  `pgrep -af 'deps/integration_test-'` before believing a failure.
- **A healthy run emits no `WARN` and no `ERROR`.** `log_budget_test` drives
  the real binary and fails on a single one; never relax it by adding a loud
  line to a hot path (AGENTS.md §9, "Log levels").
- `common/mod.rs` carries the one sanctioned module-level
  `#![allow(dead_code)]` (a shared helper module compiled into several
  binaries) — do not add a second.
- A test that needs a port reserves it from the OS (`common::ports`), never by
  hardcoding a new one.

Owner pages: [docs/checks.md](../docs/checks.md) (what runs when),
[docs/internals.md](../docs/internals.md) (the contracts under test).
