# Checks

Three layered gates guard the repository, split by moment and weight:

| Moment | Gate | Weight | What it guards |
|--------|------|--------|----------------|
| every commit | `githooks/pre-commit` | fast (~1 min) | code quality: fmt, secrets, machete, docs sync, ruff lint + format, bench-model self-check, clippy ×3 |
| every branch push | `githooks/pre-push` | heavy (minutes) | security & dependency policy & freshness & tests (audit, deny, outdated, test) |
| every release tag | `githooks/pre-tag` | light (seconds) | release state: tag↔version, changelog section, bench assets, the container job's own strings + advisory checklist |

Pre-commit provides the fast per-commit quality loop, pre-push the heavyweight
loop every branch push pays, and pre-tag a light release-readiness review. A
tag-only push runs that review and stops there — the tagged commit's heavy gates
ran when its branch was pushed, and
re-running them on the tag would make the release depend on the local machine. git has no native tag hook, so pre-tag fires at the two tag moments:
`just tag` runs it before creating the tag, and pre-push runs it for every
`v*` tag in a push (before the heavy gates, so a violation fails fast). It is
not part of `just check` — it needs a release state (dated changelog section,
committed bench results) and would fail on ordinary development commits.
release.yml re-enforces the version and changelog invariants remotely. CI runs
pre-commit + pre-push via `just check` on every pull request and on pushes to
`main`/`dev` **that touch code**, and its `check` job adds one step `just check`
has no local equivalent for: a secret scan of the pushed range
(`githooks/check-secrets --range <base>...HEAD`), because the hook's own scan
reads staged changes and nothing is staged in CI. A push that only deletes a branch carries no
commits, so both workflows skip it (`github.event.deleted`) — the same rule
pre-push applies. A change limited to markdown, `docs/` or
`assets/` cannot move the Rust gates, so `ci.yml` filters those paths out and
a second workflow, `docs.yml`, runs the doc gates for them instead — the
docs-alignment check, which is precisely what a docs edit can break. A commit
mixing docs and code paths runs both workflows.

Beyond that chain, CI runs jobs this page does not cover — the feature powerset,
the alternative feature-set test matrix, the minimal-size build, the native musl
test jobs, the cross-platform builds and the musl checks of what `release.yml`
ships. Their roster, and what each one guards, is owned by the "Automation" table
in [structure.md](structure.md).

## Tools

The cargo gates need `cargo-machete`, `cargo-audit`, `cargo-outdated` and
`cargo-deny`, and the python gates need `uv`; `just setup` installs what is
missing and activates the git hooks. The python toolchain (ruff, pyright and
the plot extra) is the `bench/` project's: it is pinned in `bench/uv.lock`, and
`uv run --project bench --locked` installs it on first use. The setup routine —
which tools must be on PATH, and `cargo-hack` for `just powerset` — is in
[AGENTS.md §1](../AGENTS.md).

## The docs-only path (both fast and heavy gates)

A change whose paths are all markdown, `docs/**` or `assets/**` cannot move
the code gates, so both hooks classify it with `githooks/docs-only` before
running anything and take a two-gate path instead:

| Where | Runs | Skips |
|---|---|---|
| `githooks/pre-commit` | `githooks/check-secrets`, `githooks/check-docs` | fmt, machete, `just py-lint`, `just py-typecheck`, the bench-model self-check, both clippy passes |
| `githooks/pre-push` | `githooks/check-docs` | audit, deny, outdated, tests |

A change limited to the `bench/` project or its published records takes the
same shortcut, in both hooks (classified by `githooks/benches-only`: every path
under `bench/`, or under `benches/records/`): the project is runtime tooling —
`uv run` entries and shell helpers — never compiled, linked or depended on by
any Rust target, so fmt, machete, both clippy passes and the whole heavy chain
cannot move. The gates that can move all still run: the secret scan, the docs
check, `just py-lint`, `just py-typecheck` and `just bench-selfcheck` in
pre-commit; the docs check in pre-push. A push mixing docs with benches — or
either with code — fails both classifiers and takes the full chain. CI does
**not** take this shortcut (`ci.yml`'s only ignore-list is the docs one), so a
benches-only change still runs the full Rust chain there — the hook path is a
latency split, never a coverage split, and the classification is deliberately
wider than "python": the shell helpers under `bench/` are equally compile-free.

Three properties keep this path from becoming a bypass:

- the classifier reads the **actual change set** — the staged paths for a
  commit, the pushed commit range for a push — and the three patterns are
  exactly `ci.yml`'s `paths-ignore` / `docs.yml`'s `paths`, so the hooks and CI
  can never disagree about what "docs-only" means (`githooks/check-docs`
  asserts the three agree);
- the two gates a docs-only change *can* still break always run: the secret
  scan (a leaked key in a README is still a leaked key) and the docs-alignment
  check (which is what such a change moves);
- anything ambiguous falls back to the full chain: an empty change set, a new
  branch with no remote to diff against, a **tag push that also carries a
  branch** (never docs-only; the release review runs first, then the branch's
  heavy gates), and a commit that mixes docs with code paths. A tag-only push
  is not ambiguous: it runs the release review and stops there. A
  **deletion-only push** is not ambiguous either: the refs it names carry no
  commits, so there is nothing for audit, deny, outdated or the tests to
  judge, and pre-push stops after classification. Deleting a `v*` tag is
  excepted — that is a release act, so it takes the full chain.

`githooks/docs-only` is the classifier itself: paths on stdin, exit 0 when all
of them are docs. Deleting it makes both hooks run the full chain again, which
is the safe direction.

Lines that must carry a secret-shaped string (e.g. key-format documentation)
take a `security-scan:allow` marker with a reason; `check-secrets` skips them.

## On every commit — `githooks/pre-commit`

| # | Gate | Command | Purpose |
|---|------|---------|---------|
| 1 | fmt | `cargo fmt --all -- --check` | code style |
| 2 | secrets | `githooks/check-secrets` | secret scan on staged changes (or on a pushed range with `--range <base>...HEAD`, which is what CI scans — nothing is staged there) |
| 3 | machete | `cargo machete` | unused dependencies |
| 4 | docs | `githooks/check-docs` | docs ↔ code alignment (includes the feature-name registry: every `[features]` row must be documented in docs/build-guide.md; and the explicit feature lists that build the release artifacts — `release.yml`'s full-set musl entries, the CI musl check's full-set list, `just container` — must equal Cargo.toml's default set); and the archive's generated index is verified against its verbatim parts and every cited §4.N (`just archive-index` regenerates it), every per-directory `AGENTS.md` is linked from the root one, a markdown link check proves every relative link resolves (an anchor must name a heading its target holds; the archive is cited by section, not by anchor), and every action a workflow uses is pinned to a commit with its release named beside it |
| 5 | python lint | `just py-lint` | ruff check + format over the `bench/` project and `tools/` (config in `bench/pyproject.toml`; auto-fix: `just py-fmt`) |
| 6 | python types | `just py-typecheck` | pyright standard over `bench/src` and `tools/`; the adapter files opt into strict |
| 7 | bench model | `just bench-selfcheck` | the performance model's own rules: metric registry, verdicts, comparability (see "The performance model", below) |
| 8 | clippy | `cargo clippy --all-targets -- -D warnings` | strict lints, default features |
| 9 | clippy (gates) | `cargo clippy --all-targets --no-default-features --features server,client -- -D warnings` | feature-gated code paths |
| 10 | clippy (harness) | `cargo clippy -p mhd-transport-harness --all-targets -- -D warnings` | the bench's protocol-level harness (`bench/transport_harness`), a workspace member that links this crate: gates 8 and 9 build only the default members, so without this row a change on either side can break the tool silently |

Clippy runs three times — default features, `server,client` only, then the
harness — instead of once with `--all-features`, because the second pass covers
the minimal no-default-features build that the default-feature pass never
compiles and the third covers the workspace member the product's passes never
build. `just check` runs the identical chain.

Gate 10 exists because the harness is a **second package in the same
workspace**: it shares `Cargo.lock` (so it is built from the versions the
product ships, not a fresh resolution) but not the default-member selection
(so the product's clippy passes never see it). `githooks/benches-only` matches
that: a `.rs`, `Cargo.toml` or `Cargo.lock` anywhere under `bench/` is **not** a
benches-only change, because it is code that is compiled.

## On every branch push — `githooks/pre-push`

| # | Gate | Command | Purpose |
|---|------|---------|---------|
| 11 | audit | `cargo audit` | RustSec security advisories |
| 12 | deny | `cargo deny check` | licenses / bans / advisories policy (deny.toml) |
| 13 | outdated | `cargo outdated --root-deps-only` | outdated direct dependencies |
| 14 | test | `cargo test --quiet -- --test-threads=1` | test suite (serial by design) |

Tests run **serially** (`--test-threads=1`): the integration suite spawns real
server/client pairs on fixed ports; parallel execution races on them.

**These gates run in order and stop at the first failure, so a gate that cannot reach
the network hides everything after it.** `cargo audit` fetches the RustSec database on
every run, and when that fetch fails — no route to `github.com`, a proxy, a DNS outage —
the push stops at gate 11 and gates 12–14 have **not run at all**, which is not the same
as having passed. Prove it by hand before believing a green tree during an outage:

```bash
cargo audit  # with --no-fetch, to read the local database offline
cargo clippy --all-targets -- -D warnings # gate 8, run alone
cargo test --quiet -- --test-threads=1    # gate 14, run alone
```

Two more details apply during an outage: the duplicate-crate `warning[duplicate]`
lines `cargo audit` prints are informational (a graph with two versions of `base64` is
normal here), and running `cargo audit` with the `--no-fetch` flag proves the
*database's* verdict rather than
that it is current — so say which of the two you ran.

A push that carries a `v*` tag runs the release review (`githooks/pre-tag`,
below). A tag-only push stops after the review; a push that also carries a
branch runs these heavy gates for the branch. The tagged commit's heavy gates
ran when its branch was pushed.

## On every tag — `githooks/pre-tag`

A light release review for the next `v*` tag (AGENTS.md §5). Fires at tag
creation (`just tag`) and again on tag push (inside pre-push, evaluated
against the tag's commit — so re-pushing an old tag reviews that tag's state,
not the working tree). All checks are seconds-fast string matches against the
reviewed commit; nothing here is a heavy gate. A tag-only push stops after this review;
the heavy gates are not re-run on the tag.

| # | Check | Purpose |
|---|-------|---------|
| 14 | tag name ↔ `Cargo.toml` version; `Cargo.lock` in sync | release identity |
| 15 | exactly one dated `## [x.y.z] - YYYY-MM-DD` section in `CHANGELOG.md`, with prose in it and an empty `## [Unreleased]` | release notes single source |
| 16 | `benches/records/results-bench-vX.Y.Z.json` + `assets/bench-vX.Y.Z.png` committed, **and the results file's recorded revision has no code change between it and the reviewed commit** | benchmark ritual deliverables, and numbers that describe the state being released (AGENTS.md §10, "prove provenance") |
| 17 | `Containerfile` + release.yml GHCR job / image tags / `--help` smoke test | container build review (mechanical part) |
| 18 | advisory checklist: CHANGELOG & docs audit, container review, benchmark gate, a green CI run for the commit, deliberate-release confirm | human/agent review items |

Row 15's three rules are one extractor, `githooks/changelog-notes`, called by
this review and by `release.yml` — the local verdict and the release cannot
disagree. At tag creation (local mode only) it additionally requires a clean
working tree and that the tag does not exist yet. On a tag push (evaluated
against a commit), missing bench assets are a note instead of a failure — a
historical tag legitimately predates the ritual, and re-pushing one to fix a
failed release must stay possible. The advisory checklist is printed but not
enforced mechanically — no gate can review prose.

## One-shot run

```bash
just check   # pre-commit + pre-push — exactly what CI's `full check chain` job runs
just tag     # release review (githooks/pre-tag) + create the local v* tag
just tag-check   # run only the release review, without tagging
```

`just check` is the whole hook chain, not the whole of CI: the feature powerset
and the transparent test-target check, the alternative-feature test matrix, the
minimal-size build, the musl checks and native musl tests, and the five
cross-platform builds run only there (roster: [structure.md](structure.md),
"Automation"). `just powerset` reproduces the `features` job; the rest need a
target toolchain no recipe installs.

Other recipes: `just fmt` / `just py-fmt` (auto-fix), `just test` (the full
serial suite), `just test-fast` (lib tests + the core integration subset,
~1 min), `just powerset` (the `features` job: feature powerset via cargo-hack,
then the transparent test targets),
`just py-lint` (ruff check + format, also in the pre-commit gate),
`just py-typecheck` (pyright, also in the pre-commit gate),
`just py-fmt` (ruff's auto-fix), `just bench-selfcheck` (the performance model's
own checks, also in the pre-commit gate), `just bench-deps` (iperf3 + iproute2
on the benchmark host), `just primitives` (the data path's primitive cost
table: copy, allocation, the record layer's AEAD — a table, not an assertion),
`just mhd-cost` (the ignored mhd loopback cost diagnostic: Gbit/s and
cpu-s/Gbit, a direction alarm in seconds), `just test-netns` (the ignored
network-namespace tests: the mhd path-MTU clamp on a 1 280-byte v6 loopback,
in a fresh netns), `just container` (scratch image), and `just interop`
(the interop matrix, below). The performance model's own commands are
`just bench <verb>`, in the section below.

## Outside the chain: the interop matrix (`just interop`)

Every other test compiles **both** ends from the working tree, so no gate in
the chain can see a wire-format break: a change that stops this build from
talking to the previous release passes all of them. `just interop` tests that
path with a real server and a real client as subprocesses, one of them the
*released asset* — a binary built from today's tree cannot test yesterday's
protocol.

`bench/src/bench/harnesses/interop.py` (run as `just bench interop`) downloads the
newest release (asset for this host, cached under `~/tmp/interop`;
`MOLEHILL_OLD_TAG=vX.Y.Z` skips the release listing and pins a release other
than the previous one), prints `MOLEHILL_OLD_BIN=…`, and the recipe hands that to
`cargo test --test interop_test`. The test reads the peer's own `Build Version:`
line (`--version`) and looks its release up in a schema/dialect table, so the
four cases cover both kinds of release:

- **Same dialect** — the previous release keeps this build's dialect (v1.1.0
  and v1.2.0 both speak v6.1): compatibility. Nothing on the wire changed, so
  the two versions must forward for each other in both directions (old server
  with new client, new server with old client), and each server must refuse an
  unknown dialect (v99.0) on that connection alone while keeping its listener.
- **Different dialect** — `MOLEHILL_OLD_TAG=v1.0.0` pins a peer whose v6.0 this
  build refuses: refusal. Each side refuses the other on the connection it
  happens on — the old server closes on the new client and the new client says
  why instead of retrying, the new server closes on the old dialect's hello —
  while the refusing process keeps serving a peer of its own version.

A peer version outside the table fails the matrix loudly instead of having a
mode guessed for it.

It is **not** part of `just check` or CI: it needs network access and a GitHub
release asset, and a CI runner has neither the previous release nor a reason to
trust one. It is a local and pre-release step — `docs/release.md` lists it in
the tag ritual, and `tests/interop_test.rs` **skips loudly** (never silently)
when `MOLEHILL_OLD_BIN` is unset: the cases are `#[ignore]`d, so a plain
`cargo test` reports them as ignored. That keeps a plain `cargo test` honest
about what it did not check.

### Transparent-L3 acceptance (`just l3-accept`)

`just l3-accept` runs `just bench l3`, which runs
`bench/src/bench/harnesses/l3/run.sh`: three network namespaces, a real `molehill`
server and client, and a visitor whose connection is owned by the **client**
namespace — the server routes the packets into its TUN while holding no socket
and no conntrack entry for the flow, and the backend sees the visitor's real
address.

It also measures: each arm is bracketed by `/proc/net/dev` samples inside the
namespaces, and `bench/src/bench/harnesses/l3/wire_report.py` turns them into carried
packet sizes and the ceiling a header compressor could reach. The method and the
numbers it produced belong to [benchmarks.md](benchmarks.md#the-transparent-l3-wire-question-the-acceptance-harness);
its verdict was that compression is not worth building.

The same run also covers the server's own switch, negatively: it restarts the
server without `[server.transparent]` **after deleting that namespace's TUN
device**, so the refusal it asserts on must be the policy one — a server that
checked the interface first would answer with the missing-device recipe
instead. That ordering is the point: a client's registration must never be what
makes a server reach for `/dev/net/tun`.

It is Linux-only (a TUN device) and root-only (`CAP_NET_ADMIN`) for its veth
pairs, TUN devices, routes and `ip rule`, so it is **not** part of `just check`
or CI. Without root it **skips loudly**: it prints `SKIP` with the exact `sudo`
command and exits 77, never a silent pass. The harness prepares every network
step itself; the daemons' own device step is not exercised by this run.

`sudo -n env MOLEHILL_L3_WIRE=ip just l3-accept` runs the same acceptance on the
plain-IP wire, forcing the Linux devices through the same frame conversion a
macOS/Windows peer uses. That is the gate for the mixed-format path; the
default run covers the Linux↔Linux `Vnet` path.

`sudo -n just l3-accept-ipv6` runs the focused IPv6 acceptance
(`bench/src/bench/harnesses/l3/run_ipv6.sh`): a visitor on an IPv6 path reaches a
client-owned `/128` through the tunnel, the backend sees the visitor's IPv6
address, the server holds no socket for the flow, and a 60 KiB stream
round-trips byte-exactly. Add `MOLEHILL_L3_WIRE=ip` for the same run on the
plain-IP wire, which exercises IPv6 GSO splitting and checksums. It is
root-only and outside the check chain for the same reasons as `l3-accept`.

macOS and Windows cannot reuse this topology (no Linux network namespaces), so
their runtime checks are **manual**: create the utun/Wintun, assign or route
the claim, apply the pf/forwarding rule, and prove a visitor reaches the
backend with its real source address. CI compiles both targets and runs the
unit/config tests; it does not run a privileged L3 pair on them. The recipes
are in [deployment.md](deployment.md#transparent-services).

### The performance model (`just bench`)

`bench/src/bench/` is the repository's measurement standard and its only
runner: a declared metric registry, one topology for every arm (the product's
configurations, the reference tools and a control with no tool in the path),
scenarios that each state the claim they support, conditions and timelines that
change the path in place, and verdicts that clear the run's own measured noise
floor before they claim anything. Its method is owned by
[benchmarks.md](benchmarks.md#the-bench-model-the-measurement-standard).

One of its commands is in the check chain, and the rest are measurements:

| Command | In the chain? | What it is |
|---|---|---|
| `just bench-selfcheck` | **yes** — a fast gate in `githooks/pre-commit` | the model's own checks: the metric registry is consistent, the verdict rules do what they say, comparability refuses what it must, the probes compile, the plotter's table renderer reads a synthetic record, and — when a release binary is present — every arm's config is built, parsed and loaded by that binary. No root, no topology, no plot extra, about a second. |
| `just bench` | no | a campaign (`--profile smoke\|dev\|full\|stage\|soak\|screen\|sweep`): root-only (three network namespaces), minutes to hours, results outside the tree unless `--out` says otherwise |
| `just bench doctor` | no | what this host can measure, and what it cannot (root, TUN, iperf3, the peer binaries) |
| `just bench list` | no | the registry: every metric, condition, timeline, arm and profile |
| `just bench report` / `just bench compare` / `just bench gate` | no | render a stored run; A/B two of them (or refuse); gate a release run |
| `just bench plot` | no | the charts and markdown tables of a results file |
| `just bench peers check` | no | compare the installed peers with their repositories' latest releases (network; nothing downloaded); exit 1 when one is stale or missing — the step before a release sweep |
| `just bench peers fetch` | no | fetch the peer tools' latest release binaries into `~/tmp/bench-peers` (override with `--peer-dir`) |
| `just bench interop`, `just bench udp-stress`, `just bench l3`, `just bench l3-census`, `just bench mux`, `just bench phases`, `just bench observe` | no | the supporting instruments in `bench/src/bench/harnesses/`: `phases` turns the carrier's own meters into a per-phase budget, `observe` samples a process set's resident set over time |

The model asserts nothing about the tool and gates nothing in CI: it produces
numbers and verdicts, and the gate decides whether a *release* run may be
published. `docs/release.md` owns the ritual. The self-check stays in the fast
gate so the *rules* are enforced even when nobody is measuring — a metric
definition that contradicts the code, or a comparability rule that stopped
refusing, fails a commit rather than a campaign.

## When a gate blocks you

Fix the code first; a waiver is the last resort. The discipline that governs one
— code-level only, minimal scope, with a reason — is owned by
[Lint policy](lint-policy.md) and [AGENTS.md](../AGENTS.md).