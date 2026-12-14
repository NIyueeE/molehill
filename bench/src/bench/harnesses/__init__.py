"""The operator harnesses that ship with the project.

Each one answers a question a campaign does not answer for itself — the previous
release's binary for the interop matrix, the load generator's own health, a
process set's memory curve, the carrier's phase budget, the cgroup's page cache,
the UDP worker queue's overflow, the L3 window — and each is driven by its own
command line or PEP 723 metadata, never by the engine.

They live in the package so there is one place a bench tool can live, and they
are outside the engine hash on purpose: editing a harness must not change what a
measurement means. Nothing the engine imports may live here — the one helper it
does call (the page-cache guard) sits one level up, in `bench.pressure`.
"""
