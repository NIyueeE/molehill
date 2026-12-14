# githooks/AGENTS.md — local rules for the gates

Adds to [../AGENTS.md](../AGENTS.md); where they disagree, the root file wins.
What each gate runs, and what to do when one blocks you, is
[docs/checks.md](../docs/checks.md).

What is here: the two gate layers (`pre-commit` fast, `pre-push` heavy), the
tag review (`pre-tag`), the change-set classifiers (`docs-only`,
`benches-only`), the secret scan and the docs↔code check — plus three tools
that are not hooks: `changelog-notes` (the one release-notes extractor),
`archive-index` (the archive's generated index) and `check-links` (every
relative markdown link resolves).

The rules that bite:

- **Never bypass, delete, comment out or relax a gate.** Fix the code; a waiver
  is code-level, narrowest scope, with a reason
  ([docs/lint-policy.md](../docs/lint-policy.md)). `--no-verify` is not a tool.
- **A classifier that disappears restores the full chain** — that is the safe
  direction, and the reason `docs-only`/`benches-only` are three-way
  contracts with the workflows: a disagreement lets a code change skip the Rust
  gates locally and then fail in CI, or vice versa.
- **`check-docs` is mechanical only.** It proves the greppable invariants; the
  semantic alignment (prose, examples, tone) is still the author's.
- A new gate is documented in `docs/checks.md` **in the same commit**; a new
  command line in a hook is picked up by `check-docs`' command scan, so an
  undocumented gate fails the chain.
- `githooks/archive-index --check` runs inside `check-docs`: a record edited by
  hand, or a citation that resolves to nothing, fails there.