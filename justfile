# Task runner for the molehill repo: the one entry point for building, testing,
# gating, releasing, measuring and finding things. `just` with no arguments
# lists the recipes by layer, in this order:
#
#   environment  what a clone needs once
#   build        the product and its image
#   quality      formatting, linting, typing
#   test         the suites and the acceptance harnesses
#   gate         the chain the hooks and CI run
#   release      the tag ritual
#   docs         the record, the pages and the way into them
#   bench        the performance model, whose own CLI is passed through
#
# A recipe belongs to the layer whose artifacts it produces or verifies, and
# calls only that layer or the ones above it. The detail a one-line entry cannot
# carry lives on the page that owns it — docs/checks.md for the gates,
# docs/release.md for the tag, docs/benchmarks.md for the model — and the routing
# table for all of them is docs/structure.md, "Documentation responsibilities".
#
# Recipes run with the working directory set to this file's directory (just's
# own behaviour), so none of them repeats a `cd`.
#
# `bench_env`: a run under sudo must not create a root-owned .venv in the
# checkout, so the three recipes that execute the bench console script point uv
# at the invoking user's cache. The python gates keep using bench/.venv, which
# is the environment pyproject.toml's pyright section names.
bench_env := env_var_or_default("UV_PROJECT_ENVIRONMENT", home_directory() / ".cache" / "molehill-bench" / "venv")

[private]
default:
    @just --list

# --- environment ------------------------------------------------------------

# One-time setup per clone: the git hooks, then the check chain's tools.
[group('environment')]
setup:
    #!/usr/bin/env bash
    set -euo pipefail
    git config core.hooksPath githooks
    echo "hooksPath -> githooks"
    for tool in cargo-machete cargo-audit cargo-outdated cargo-deny; do
        if command -v "$tool" >/dev/null 2>&1; then
            echo "ok:      $tool"
        else
            echo "install: $tool"
            cargo install "$tool" --locked
        fi
    done
    if command -v uv >/dev/null 2>&1; then
        echo "ok:      uv"
    else
        echo "install: uv   (the python bench gates; run:"
        echo "          curl -LsSf https://astral.sh/uv/install.sh | sh)"
    fi
    if command -v cargo-hack >/dev/null 2>&1; then
        echo "ok:      cargo-hack"
    else
        echo "missing: cargo-hack (needed by 'just powerset'; install: cargo install cargo-hack --locked)"
    fi
    echo "setup complete"

# Install the benchmark's system prerequisites: iperf3, tc/netem, iproute2.
[group('environment')]
bench-deps:
    sudo apt-get install -y iperf3 iproute2

# --- build ------------------------------------------------------------------

# The debug profile is the working loop. The release profile is the binary that
# ships — and the one `just bench` measures unless `--binary` says otherwise.

# Build the product: the crate, every default feature, the debug profile.
[group('build')]
build:
    cargo build

# Build the release profile: lto, strip, panic=abort.
[group('build')]
build-release:
    cargo build --release

# Build the scratch container image from a release musl binary (Containerfile).
[group('build')]
container:
    #!/usr/bin/env bash
    set -euo pipefail
    if command -v rustup >/dev/null 2>&1; then
        installed=" $(rustup target list --installed | tr '\n' ' ') "
        case "$installed" in
            *" x86_64-unknown-linux-musl "*) ;;
            *) echo "container: install the musl target first: rustup target add x86_64-unknown-linux-musl" >&2; exit 1 ;;
        esac
    fi
    cargo build --release --target x86_64-unknown-linux-musl --no-default-features --features server,client,noise,hot-reload,multiplex,mhd,transparent
    mkdir -p img/bin/amd64
    cp target/x86_64-unknown-linux-musl/release/molehill img/bin/amd64/
    "${DOCKER:-docker}" build -f Containerfile -t molehill img/

# --- quality ----------------------------------------------------------------

# The fast gates' own commands, runnable alone: `just check` runs them in the
# chain, and CI runs the same chain.

# Auto-fix Rust formatting across the workspace.
[group('quality')]
fmt:
    cargo fmt --all

# Auto-fix the bench project's formatting (ruff format).
[group('quality')]
py-fmt:
    uv run --project bench --locked --group lint ruff format bench

# Lint and format-check the bench project (ruff, from its locked lint group).
[group('quality')]
py-lint:
    uv run --project bench --locked --group lint ruff check bench tools
    uv run --project bench --locked --group lint ruff format --check bench tools

# Typecheck the bench project: pyright standard, with the adapter layer strict.
[group('quality')]
py-typecheck:
    cd bench && uv run --locked --extra plot --group typecheck pyright
    uv run --project bench --locked --group typecheck pyright tools

# --- test -------------------------------------------------------------------

# The suites. `just test` is the whole thing; `just test-fast` is the loop to
# work in. The acceptance harnesses need root, so they stay outside the check
# chain and skip loudly (exit 77) without it; the interop matrix fetches the
# previous release's binary into ~/tmp/interop.

# Run the whole suite, serial by design: the integration tests bind fixed ports.
[group('test')]
test:
    cargo test -- --test-threads=1

# The short loop: lib tests plus the core integration subset (~1 min).
[group('test')]
test-fast:
    cargo test --lib --quiet
    cargo test --test integration_test -- --test-threads=1 tcp udp per_service_data_modes mixed_transports per_service_transport

# Price the data path's primitives in release: a table, not an assertion.
[group('test')]
primitives:
    cargo test --release --test primitives_test -- --ignored --nocapture

# The ignored mhd loopback cost diagnostic: a direction alarm in seconds, no root.
[group('test')]
mhd-cost:
    cargo test --lib transport::mhd::pump::lane_tests::a_bulk_stream_costs_what_the_bench_measures -- --ignored --nocapture

# The ignored netns test: the mhd path-MTU clamp on a 1 280-byte v6 loopback.
[group('test')]
test-netns:
    #!/usr/bin/env bash
    set -euo pipefail
    unshare -n bash -c '
        set -euo pipefail
        ip link set lo up
        ip link set lo mtu 1280
        ip -6 addr replace ::1/128 dev lo
        cargo test --lib transport::mhd::pump::tests::ipv6_path_mtu_clamps_on_a_shrunk_loopback -- --ignored --nocapture
    '

# Check every feature combination — the CI `features` job; needs cargo-hack.
[group('test')]
powerset:
    cargo hack check --feature-powerset --no-dev-deps --keep-going
    # The powerset checks the library, not test targets: this is the step that
    # keeps a transparent-without-multiplex *test* build from rotting.
    cargo check --tests --no-default-features --features server,client,transparent

# Interop matrix: this build against the previous release's binary, both ways.
[group('test')]
interop:
    #!/usr/bin/env bash
    set -euo pipefail
    export UV_PROJECT_ENVIRONMENT="{{bench_env}}"
    # MOLEHILL_OLD_TAG=vX.Y.Z pins the peer to a release other than the previous one.
    export MOLEHILL_OLD_BIN="$(
        uv run --project bench --locked bench interop | sed -n 's/^MOLEHILL_OLD_BIN=//p'
    )"
    test -x "$MOLEHILL_OLD_BIN" || { echo "fetch did not yield a binary" >&2; exit 1; }
    # The cases are #[ignore]d so a plain `cargo test` reports them as not run
    # (libtest captures a passing test's output); this is the run that does them.
    cargo test --test interop_test -- --test-threads=1 --include-ignored

# Transparent-L3 acceptance, root-only: the client owns the public ip:port.
[group('test')]
l3-accept *ARGS:
    just bench l3 {{ARGS}}

# The IPv6 companion to `l3-accept`: a focused, root-only acceptance run.
[group('test')]
l3-accept-ipv6 *ARGS:
    bash bench/src/bench/harnesses/l3/run_ipv6.sh {{ARGS}}

# --- gate -------------------------------------------------------------------

# The full chain. docs/checks.md says what each gate covers and what to do when
# one blocks you.

# Run the full chain: pre-commit, then pre-push — as CI's `full check chain` job.
[group('gate')]
check:
    #!/usr/bin/env bash
    set -euo pipefail
    githooks/pre-commit
    githooks/pre-push

# --- release ----------------------------------------------------------------

# The tag ritual. A release is a deliberate human act (AGENTS.md §5); pushing the
# tag is the act itself: `git push origin v<version>`. docs/release.md owns the
# steps, including the benchmark ritual that has to precede them.

# Run only the release review (githooks/pre-tag), without creating a tag.
[group('release')]
tag-check:
    githooks/pre-tag

# Run the review, then create the local annotated v* tag for Cargo.toml's version.
[group('release')]
tag:
    #!/usr/bin/env bash
    set -euo pipefail
    version=$(sed -n 's/^version = "\([^"]*\)"/\1/p' Cargo.toml | head -1)
    githooks/pre-tag --tag "v${version}"
    git tag -a "v${version}" -m "molehill v${version}"
    echo "tagged v${version} — push it deliberately: git push origin v${version}"

# --- docs -------------------------------------------------------------------

# Where a fact lives: the record's index and search, and the pages themselves.
# Routing is docs/structure.md, "Documentation responsibilities".

# Search the pages for the words given; with no words, list the pages.
[group('docs')]
doc *ARGS:
    #!/usr/bin/env bash
    set -euo pipefail
    set -- {{ARGS}}
    if [ $# -eq 0 ]; then
        echo "pages (this list is not the map: docs/structure.md owns the routing):"
        for page in docs/*.md README.md README.zh.md AGENTS.md HANDOFF.md; do
            title=$(sed -n 's/^# \{1,\}//p' "$page" | head -1)
            printf '  %-30s %s\n' "$page" "${title:-}"
        done || true   # a reader that closes the pipe (| head) is not a failure
        exit 0
    fi
    words="$*"
    if hits=$(grep -rn --include='*.md' -i -- "$words" docs README.md README.zh.md AGENTS.md HANDOFF.md); then
        printf '%s\n' "$hits" | head -40 || true
        exit 0
    else
        echo "no page mentions: $words" >&2
        exit 1
    fi

# Regenerate the archive's index from its parts; `just check` verifies it instead.
[group('docs')]
archive-index:
    githooks/archive-index --write

# Build the record's search index (derived, uncommitted, under ~/tmp).
[group('docs')]
mem-index:
    python3 tools/mem_index.py build

# Rank the decision record for the words given: `just mem-query wire version`.
[group('docs')]
mem-query *ARGS:
    #!/usr/bin/env bash
    set -euo pipefail
    set -- {{ARGS}}
    exec python3 tools/mem_index.py query "$@"

# --- bench ------------------------------------------------------------------

# The performance model. Its own CLI is passed through, so everything it does is
# one `just bench` away:
#
#   sudo -n just bench                      # the smoke profile, about a minute
#   sudo -n just bench --profile dev --aa   # the default for an optimization
#   sudo -n just bench --arm id=l3,txqueuelen=10000
#   sudo -n just bench --ab-arm l3 --binary-b /path/to/other/build
#   just bench list | report FILE | gate FILE | compare A B | doctor
#   just bench peers fetch                  # the reference-tool binaries
#   just bench interop | udp-stress | l3 | l3-census | mux | phases | observe
#   just bench plot ~/tmp/bench-*.json   # PNGs land in ./bench-charts/<run>/
#
# Root-only (three network namespaces) and outside the check chain; results land
# outside the tree. `just bench-selfcheck` is the part that *is* in the chain.
# Method: docs/benchmarks.md, "The bench model".

# The model's CLI: `plot` gets the optional matplotlib environment automatically.
[group('bench')]
bench *ARGS:
    #!/usr/bin/env bash
    set -euo pipefail
    export UV_PROJECT_ENVIRONMENT="{{bench_env}}"
    set -- {{ARGS}}
    extra=()
    if [ "${1:-}" = "plot" ]; then
        extra=(--extra plot)
    fi
    exec uv run --project bench --locked "${extra[@]}" bench "$@"

# The model's own checks: registry, verdicts, comparability, the hash's cover.
[group('bench')]
bench-selfcheck:
    #!/usr/bin/env bash
    set -euo pipefail
    export UV_PROJECT_ENVIRONMENT="{{bench_env}}"
    exec uv run --project bench --locked bench selfcheck
