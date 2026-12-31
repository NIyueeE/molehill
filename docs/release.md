# Releases


Releases are **tag-driven**. The only trigger of a release is pushing a `v*`
tag; `.github/workflows/release.yml` owns the whole flow and no other path
publishes a release.

## Versioning

molehill's version line began at v0.6.0 — the point where it forked from
[rathole](https://github.com/rapiz1/rathole); upstream's last release was
v0.5.0 — and has been numbered independently since.
[Semantic Versioning](https://semver.org/spec/v2.0.0.html) applies within
that line.

The **wire protocol** has its own `major.minor` number, and it moves with the
release line: a change takes the next number with the tag that introduces it,
and a peer whose number differs is not compatible. Two releases that change
nothing on the wire share a number and interoperate (0.8.x and 0.9.x are both
v3; 1.1.0 and 1.2.0 are both v6.1). A change to either half is a new dialect,
not a compatible extension: 0.11.1 speaks v5.1, which deliberately breaks
0.11.0's v5.0 in a patch release, and 0.11.2 speaks v5.2. The rule, the current
dialect and the release line are in AGENTS.md §5; the wire consequences are in
[internals.md](internals.md), "Protocol versions".

## Release notes: CHANGELOG.md is the single source

`CHANGELOG.md` is maintained in
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) format.

- During development, record notable changes under `## [Unreleased]`.
- Before tagging, move that content into a dated section:
  `## [x.y.z] - YYYY-MM-DD` (the git tag is the same version with a `v`
  prefix, e.g. `v0.7.1`), leaving `## [Unreleased]` empty. The section must be
  the only one for that version and must contain prose, not just headings:
  every extractor takes the first match, so a stray duplicate in front of the
  real section would be published as the notes.
- A missing or empty changelog section **fails the release** — the workflow
  errors out before building anything. Fix: add the section, delete the tag,
  re-push. Never hand-edit release notes on GitHub.
- The rules are implemented once, in `githooks/changelog-notes`, which the tag
  review and `release.yml` both call: the local verdict and the published notes
  cannot diverge.

## Tag-push policy: no casual release pushes

Commits are always allowed — the fast gates guard them and they trigger
nothing public. Pushing a `v*` tag is a deliberate release act; the rule and its
five preconditions are stated in [AGENTS.md §5](../AGENTS.md). The release
workflow enforces the version and changelog ones mechanically, and the local tag
review (`githooks/pre-tag`, next section) checks most of the others before the
tag exists. Re-tagging is allowed only to fix a failed release (delete the tag,
fix, re-push).

## Tag review: `githooks/pre-tag`

Releases are published **directly** — there is no draft stage — so the
human checkpoint is the tag push itself, and a light release review runs at
the two tag moments (responsibilities of the three hooks are split in
[checks.md](checks.md)):

- **Locally**: `just tag` runs the review against HEAD, then creates the
  annotated tag for `Cargo.toml`'s version. `just tag-check` runs only the
  review.
- **On tag push**: git has no native tag hook, so `githooks/pre-push` re-runs
  the review (against the tag's commit) for every `v*` tag in the push. A
  tag-only push stops after the review; a push that also carries a branch runs
  the heavy gates for the branch — the tagged commit's heavy gates ran when its
  branch was pushed.

The review mechanically verifies tag↔version match (including `Cargo.lock`),
exactly one dated non-empty changelog section with an empty `[Unreleased]`,
the committed bench results/chart, and
the container job structure (GHCR job, image tags, `--help` smoke test),
then prints an advisory checklist — CHANGELOG and docs audit, container
build review, benchmark gate, a green CI run for the commit, deliberate-release
confirmation — that only a
human/agent review can clear. Bench assets are required at tag creation; on
a re-push of a historical tag they degrade to a note (the ritual postdates
older tags, and re-pushing one to fix a failed release must stay possible).
It is deliberately light: heavy gates
(audit/deny/outdated/test) belong to pre-push and CI, and release.yml
re-enforces the version and changelog invariants remotely.

## Benchmarks: per-tag ritual

The method — what is measured, how a metric is defined, the conditions and
timelines, the SLO, the scenarios, and how to reproduce a run — is owned by
[benchmarks.md](benchmarks.md); this section owns the ritual a tag depends on.
The ritual produces three artifacts and one verdict: the results file
(`benches/records/results-bench-vX.Y.Z.json`), the chart set in `assets/`, the
refreshed README benchmark numbers, and `just bench gate`'s verdict on the run
(plus its comparison against the previous tag when a baseline is given).

The sweep uses one profile of the benchmark model, so the staged schedule, the
load ramp and the half-close cell travel in the same artifact: `--profile sweep`
runs the `timeline`, `capacity` and `half-close` scenarios over the six arms the
profile names (the tool-free control first, then `molehill`, `l3`, frp, rathole
and nps). The schedule and the ramp are two instruments and never cross-check
each other — the schedule answers what happens as the path changes over time,
the ramp answers where the ceiling is — and every cell records the scenario and
stage it came from, so the gate compares like with like.

Peers are frp, rathole (upstream) and nps, each fetched as the **latest GitHub
release** binary, never built from source, with the resolved versions recorded
in the results meta. The model is the `bench/` uv project, pinned by
`bench/uv.lock` and run through its console script (`just bench <verb>`); its
only third-party runtime dependency is the optional `plot` extra.

1. `just interop` — the interop matrix
   ([checks.md](checks.md#outside-the-chain-the-interop-matrix-just-interop)):
   this build against the previous release's binary. A wire-format change first
   meets a real old peer here, and nowhere else, so run it **before** the sweep
   — it is seconds. A release that changes the dialect must see both
   cross-version directions **refuse** each other on the connection it happens
   on, with the refusing process still serving a peer of its own version; a
   release that keeps the dialect must see both directions **forward** (old
   server with new client, new server with old client), with an unknown dialect
   refused locally on both servers.
2. `just bench peers check`, then `just bench peers fetch` — refresh the peer
   binaries to their **latest stable GitHub release** (never a source build;
   cached per release; `--peer-dir` overrides `~/tmp/bench-peers`). `check`
   compares each installed peer with its repository's latest release without
   downloading and exits non-zero when one is missing or older, so a sweep
   cannot start from a stale cache; `fetch` downloads the newest release and
   prints the resolved versions. The versions used travel in the results meta
   (`method.peer_versions`), and the gate's comparability check includes that
   record: a peer that moved since the previous release makes the two records
   non-comparable, so the gate runs without `--baseline` and the new record
   becomes the next baseline (record that in CHANGELOG.md and HANDOFF.md).
3. `just bench --profile sweep --binary target/release/molehill \
   --out benches/records/results-bench-vX.Y.Z.json`
   — run the sweep. **The profile's arm list is the requirement**: a run whose
   arms are not `control,molehill,l3,frp,rathole,nps` produces a file that looks like a
   release artifact with a missing architecture or an empty peer comparison in
   it, so name them explicitly if the profile ever changes. The `l3` arm is the
   product's second architecture; it has no peer to be compared against (frp,
   rathole and nps are forwarding proxies with no TUN path), so its contrast is
   `molehill` (L4) and the control arm — and the README has to say so, or the
   row reads as a fourth tool. The release artifact path is passed
   explicitly: the default `--out` is `~/tmp/bench-<stamp>.json`, which is
   scratch and never the committed evidence. Before the run: the tree must be
   clean and the binary freshly built, because a number has to describe code
   someone can check out (AGENTS.md §10). The results meta records the revision
   and `tree_clean` separately — the revision names the commit, and
   `tree_clean` excludes the results file the run is writing, so an uncommitted
   *source* change is the only thing that makes it false.
   Budget: the sweep profile's timeline is eighteen stages — ten on the visitor
   leg, seven on the tunnel leg — which is ~35–45 minutes per arm with the
   between-stage drains, so the six arms — the tool-free control first, then the
   product's two architectures and the three peers — are **five hours** on this
   host, plus the ramp. The control arm is not optional: it is the floor every
   other arm's reading is read against, and a release record without it has no
   scale of its own. `--scale 0.2` shortens the holds without changing the
   schedule's *shape*, and the fingerprint records the scale, so a shortened run
   can never be mistaken for the published one. A record that is missing a cell
   the schedule declared is refused by `just bench gate`: coverage that shrinks
   silently is the one failure a reader cannot see.
4. `just bench plot benches/records/results-bench-vX.Y.Z.json --out-dir assets/`
   — renders the chart set and prints the markdown tables: the master (per
   arm, the interactive stream over the stage schedule with its per-stage
   p50/p99 and the bulk throughput, wedges marked), the small multiples, the
   capacity curve, the UDP ladder, the drift panels and the cost bars; the
   figures are written per results file, so the release renames/moves the ones
   the README embeds and deletes the previous tag's. Two naming rules make the
   set addressable: each figure is renamed to `bench-vX.Y.Z-<figure>.png` (the
   README embeds those names), and **`bench-vX.Y.Z.png` is a copy of the timeline
   figure** — it is the master a reader links without picking a panel, and
   `githooks/pre-tag` fails a tag without it. Update the README
   Benchmarks section with them and their numbers.
   The release review enforces the provenance half of this step: the results
   file records the revision it was measured at, and `githooks/pre-tag` fails
   the tag if `src/`, `Cargo.*`, `build.rs` or `bench/src/bench/` changed between
   that revision and the reviewed commit. That is what the measurement priced,
   and a chart describing code that is no longer in the release is what the
   check prevents. A test change is not in the list: a test is in neither the
   artifact nor the harness, so fixing one cannot make a published number
   describe different code. Doc and asset commits after the sweep are fine; that
   is how the ritual lands it.
5. `just bench gate benches/records/results-bench-vX.Y.Z.json \
   --baseline benches/records/results-bench-v<previous>.json`
   — the gate: coverage (every cell the scenarios declared), the bulk spine (a
   stage that declared bulk streams carries a throughput sample), the endpoint
   invariant, the SLO on the clean stages, the drift and wedge axes, the
   capacity ramp, and the regression half when a comparable baseline is given.
   It blocks the tag on a violation; a peer that misses the SLO is reported
   with its number and does not block the tag. The gate runs locally before
   tagging and never in CI (shared runners are too noisy for performance
   numbers); weak-network cells need `CAP_NET_ADMIN`. The method, the
   thresholds and the comparability rules are in
   [benchmarks.md](benchmarks.md#the-gate).

   **A method-changing release is a re-baseline release.** When the change
   touches the method's code (`bench/src/bench/`'s engine modules, the
   adapters or the probes), or a peer moves to a newer release (the resolved
   versions are part of the method record), the published record is not
   comparable with the previous tag by construction: run this gate **without
   `--baseline`**, then record in `CHANGELOG.md` and `HANDOFF.md` that the new
   record is the next baseline. The gate's absolute half (coverage, endpoint invariant, SLO,
   drift, wedge, ramp) still applies; only the regression half has nothing to
   compare against, and the release notes say so instead of implying a
   comparison that the fingerprints would refuse.

The soak model's records (`results-soak-vX.Y.Z.json`, also in
`benches/records/`) were measured with the model this one replaced. They stay
as published history and are never a regression baseline for a `bench` run:
the two schemas are different instruments, and `just bench gate` refuses a baseline
whose method record does not match.

The same refusal now operates inside `bench` itself, on two keys: the
**analysis version** (the statistics are part of what a number means — a
results file reduced by an older analysis is refused as a baseline, though
either file can still be re-rendered by the current code) and the
**pre-registered endpoints** (`--primary`). After a model revision, the
records measured under the previous one must be re-measured before they can
gate anything; the recorded version is what lets the gate enforce this.

## Comparing two builds (development screening)

Outside the release ritual, the `screen` profile answers whether a direction is
worth pursuing in minutes. It measures one condition and workload across two
builds (or two configurations of one build) in the same rotation, with a
per-metric verdict that clears the run's own noise floor:

```bash
# build both, then one interleaved A/B
just bench --profile screen --ab-arm molehill --binary-b /path/to/other/build \
     --out ~/tmp/bench-ab.json
just bench compare ~/tmp/bench-ab.json ~/tmp/bench-ab-first.json
```

This is the development-time form of
[benchmarks.md](benchmarks.md#running-it)'s two-build comparison. It runs in
minutes and reports "no claim" when the difference is inside the instrument's
own scatter.

## What the release workflow does

1. **pre-release checks**: Cargo.toml version ↔ tag version, CHANGELOG
   section present, the benchmark ritual's artifacts committed, `cargo audit`.
2. **builds** (ten artifacts): a nine-target matrix — linux gnu + musl, aarch64
   gnu + musl (native arm64 runners), arm/armv7 musl (`embedded` feature, via
   cross), macOS x86_64 on an Intel runner, Windows msvc — plus the arm64 macOS
   artifact as its own job. The full default feature set
   (`server,client,noise,hot-reload,multiplex,mhd,transparent`) is
   built by the x86_64/aarch64 legs, including the two GHCR image architectures;
   linux artifacts are UPX-compressed. Every leg smoke-tests its binary with
   `--help`, the Linux ones again after UPX (a packed binary that will not start
   fails the leg); the test suite is CI's job (it runs on the PR and on `main`,
   including both macOS architectures), not the release's — re-running it here
   duplicated CI and turned platform flakes into release blockers. The 32-bit
   `embedded` artifacts have no native runner and are cross-checked in CI.
   **An archive carries only the binary, `LICENSE` and the two READMEs**, so
   both packaging steps (the build matrix and `.github/actions/macos-arm64/`)
   call `tools/release_readme.py` to rewrite the READMEs' relative links to the
   tag's absolute URLs (pages on the GitHub blob view, images on the raw view)
   before copying them in: the archive has no `docs/` or `assets/` beside it,
   and a dead link in a downloaded README is worse than a long one.
   **The arm64 macOS leg is its own job because GitHub's arm64 pool does not
   guarantee capacity**: a job whose runner never arrives is cancelled before it
   starts, so the workflow repeats that attempt once (`cancelled` only — an
   attempt that ran and failed fails the release). An `every artifact built` job
   waits on both and is what the publishing jobs depend on, so nothing is
   published from a partial build.
3. **GitHub Release**: published **directly** (no draft stage; the tag push
   itself is the human checkpoint), with notes extracted from `CHANGELOG.md`,
   all archives, and a `SHA256SUMS` — never edit the notes by hand. One
   archive per matrix leg is required: a missing one fails the job before the
   release is created, so a partial checksum list is never published.
   Users verify a download against that file (the command is in the README
   Quickstart): `grep <archive> SHA256SUMS | sha256sum -c -`, or
   `shasum -a 256 -c -` on macOS.
4. **GHCR**: publishes the multi-arch scratch image
   (`ghcr.io/niyueee/molehill:<tag>` and `:latest`) from the musl artifacts,
   then smoke-tests it. The image carries OCI labels (version and revision come
   from the workflow's build args) and a `--version` `HEALTHCHECK`, and the
   smoke test asserts both as well as `--help`. **Both tags ride one package
   version**, so removing a
   release's images removes `latest` with them, and the packages API cannot point
   a tag at an existing version — `latest` then waits for the next real release.
   Deleting a version needs a token with `read:packages` and `delete:packages`
   (`gh auth refresh -h github.com -s read:packages,delete:packages`); the web
   package settings page needs no token at all.
5. **crates.io**: publishes `molehill-rathole` using the `CRATES_IO_API_TOKEN`
   secret. It is **ordered behind both publish jobs** (`needs: [artifacts,
   release, docker]`): the asset-set and checksum validation runs in the
   `release` job, so publishing the crate beside it could leave a crate version
   for a tag whose archives were never proven (upstream #491's partial
   release). A crates.io failure still leaves the binaries and the image
   published, and the job is idempotent on a re-tag or a re-run.
   **A replaced token can be checked without publishing anything.** `crates.io`
   refuses `/api/v1/me` to anything but a browser, so the honest probe is an
   authorised call that cannot change state: yank a version that does not exist
   and read the answer.

   ```sh
   curl -sS -o /dev/null -w '%{http_code}\n' -A 'molehill-release-check' \
     -X DELETE -H "Authorization: $CRATES_IO_API_TOKEN" \
     https://crates.io/api/v1/crates/molehill-rathole/0.0.0/yank
   ```

   `404` (no such version) means the token authenticated **and** is allowed to
   act on this crate; `403` separates a recognised token without the scope from
   an invalid one; `401`/`403` with "invalid token" is a stale secret. Whether
   the token carries `publish-new`/`publish-update` is only proven by the first
   real publish, which is why a renewed secret wants a re-tag while the version
   is still unpublished rather than after it.

### Verifying a download, and why there is no signature yet

`SHA256SUMS` proves the archive you downloaded is the one the release page
lists. It does **not** prove who built it: the checksum is published by the same
workflow as the archives, so a compromised release credential could publish a
matching pair. The next step is GitHub artifact attestation
(`actions/attest-build-provenance`, with `id-token: write` and
`attestations: write` on the release job) and/or a detached signature with a key
held outside the repository. Both add a new pinned action and a key-rotation
procedure, so the recommendation is to do that as its own change after v1.2.0,
not inside the docs/release-hygiene work; until then the release page is the
trust anchor and `SHA256SUMS` is the integrity check.

## Withdrawing a published release

Withdrawing is a human decision, made once, and these are the steps in the order
that leaves nothing unrecoverable.

1. **Back up first.** A branch, a bundle and a refs snapshot, before any delete:
   `git branch backup/vX.Y.Z-released-YYYY-MM-DD`, `git bundle create
   <dir>/vX.Y.Z-all.bundle --all`, `git for-each-ref > <dir>/vX.Y.Z-refs.txt`.
2. **GitHub Release.** `gh release delete vX.Y.Z` — the release list falls back to
   the previous version on its own.
3. **The tag.** Delete it locally and on the remote. A tag *deletion* push is not
   a change set, but the hooks still take the full chain for a `v*` ref, so expect
   the heavy gates to run.
4. **GHCR.** Delete the package versions the release created, not the whole
   package: the versions from this tag are the ones whose creation time matches the
   run. This needs `read:packages` and `delete:packages`
   (`gh auth refresh -h github.com -s read:packages,delete:packages`); the web
   settings page needs no token. `:tag` and `:latest` ride one version, so this
   removes `latest` with them, and the packages API cannot re-point a tag — see
   "What the release workflow does" step 4.
5. **`main`.** Rewinding it is a separate act with its own gate: `githooks/pre-push`
   refuses a push that would put a known-vulnerable tree back on `main` (that is
   the audit gate working, not a hook to bypass). The choice is the human's, and
   the shapes are: keep `main` where it is, rewind *and* backport the dependency
   fixes, or rewind under an explicit waiver. A branch that is ahead of `main` by
   more than documentation needs the rewind question answered before the tag can
   be re-cut.
6. **crates.io cannot be un-published.** A published version can only be *yanked*
   there, which keeps it downloadable and marks it as not for new dependents; if a
   release reached crates.io, that is the whole of the withdrawal available, and
   the next version must carry the fix. A release that never reached it needs
   nothing, but the `CRATES_IO_API_TOKEN` secret has to be valid before the next
   attempt (`cargo publish` refuses a stale token with `403 authentication
   failed`).

## CD test builds: per-commit, per-platform artifacts

`.github/workflows/test-build.yml` builds **test artifacts** from any commit
without creating a release: dispatch it manually from the Actions tab, choose
a `ref` (commit SHA, branch, or tag) and `targets` (`linux`, `linux-arm64`,
`macos`, `macos-x64`, `windows`). Artifacts are ephemeral (7-day retention) and
are never release artifacts;
the usage rules and typical uses are in [AGENTS.md §6](../AGENTS.md).
