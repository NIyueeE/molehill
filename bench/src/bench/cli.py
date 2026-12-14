"""bench: the model that measures molehill's performance, one way.

This is the project's single entry point. The model it runs is declared in
`model.py` (metrics, arms, scenarios, profiles) and executed by `runner.py`;
the rules it enforces are in `analysis.py`; the tool adapters that start a
subject or a peer live in `targets/`, and the model's own checks in
`selfcheck.py`. Read `docs/benchmarks.md`, "The bench model", first.

    sudo -n just bench                  # the smoke profile, about a minute
    sudo -n just bench --profile dev    # the default for an optimization
    sudo -n just bench --arm id=l3,txqueuelen=10000
    sudo -n just bench --profile smoke --ab-arm l3 --binary-b /path/to/other
    just bench list
    just bench report ~/tmp/bench-*.json
    just bench compare a.json b.json
    just bench selfcheck                # the model's own checks, no root

Every run writes its results and its raw artifacts outside the tree (under
`~/tmp/` unless `--out`/`--work` say otherwise): a results file is evidence, and
evidence does not belong in the repository.
"""

from __future__ import annotations

import argparse
import json
import shutil
import subprocess
import sys
from pathlib import Path

from bench import (
    analysis,
    model,
    paths,
    runner,
    selfcheck,
    topology,
)
from bench import instruments as inst
from bench.harnesses import interop, observe, phases, udp_stress
from bench.targets import peer_version
from bench.targets.peers import PEERS
from bench.targets.peers import main as peers_main


def cmd_list(args) -> int:
    del args
    print("metrics (every one defined once, in model.METRICS):")
    print(f"  {'id':<26} {'unit':<8} {'direction':<26} definition")
    for metric in model.METRICS.values():
        print(
            f"  {metric.id:<26} {metric.unit:<8} {metric.better:<26} "
            f"{metric.definition}"
        )
    print("\nscenarios (each declares the claim it supports and its control):")
    for scenario in model.SCENARIOS.values():
        control = "control" if scenario.control else "DIAGNOSTIC (no verdict)"
        print(f"  {scenario.id:<12} {scenario.kind:<11} {control}")
        print(f"      claim: {scenario.claim}")
        print(f"      params: {json.dumps(scenario.params, default=str)}")
    print("\narms (the catalog; `--arm id=...` may state any of them):")
    for name, arm in model.ARM_CATALOG.items():
        print(
            f"  {name:<12} kind={arm.kind:<8} "
            f"carrier={arm.data_carrier or '-':<5} "
            f"pool_cap={arm.pool_cap or 'default':<8} txqueuelen={arm.txqueuelen}"
        )
    print("\ntimelines (a staged schedule is the run's coverage contract):")
    for name in model.TIMELINES:
        stages = model.timeline_for(name)
        print(
            f"  {name:<8} {len(stages)} stages, "
            f"{sum(hold for _, hold, _ in stages):.0f}s of holds, "
            f"legs: {', '.join(sorted({leg for _, _, leg in stages}))}"
        )
        print(
            "      "
            + " -> ".join(
                condition if leg == model.DEFAULT_LEG else f"{condition}@{leg}"
                for condition, _, leg in stages
            )
        )
    print("\nprofiles (a profile is a time budget with a method attached):")
    for name, profile in model.PROFILES.items():
        print(
            f"  {name:<8} {profile['rounds']} rounds "
            f"(+{profile['warmup_rounds']} warm-up), ~{profile['budget_s']:.0f}s "
            f"per run, A/A {'on' if profile.get('aa') else 'off'}"
        )
        print(f"      {profile['what']}")
        print(f"      scenarios: {', '.join(profile['scenarios'])}")
    return 0


def cmd_doctor(args) -> int:
    print(f"binary: {args.binary}")
    try:
        pre = runner.preflight(args.binary)
    except runner.PreflightError as exc:
        print(f"NOT READY\n{exc}")
        return 1
    print(f"root: euid {pre['euid']}")
    for tool, path in pre["tools"].items():
        print(f"tool: {tool:<8} {path or 'MISSING'}")
    print(f"tun:  {pre['tun']}")
    print(f"peer dir: {args.peer_dir}")
    for tool in sorted(PEERS):
        version = peer_version(tool, Path(args.peer_dir))
        print(f"peer: {tool:<8} {version or 'NOT INSTALLED'}")
    if pre["stale_namespaces"]:
        print(
            f"stale namespaces: {', '.join(pre['stale_namespaces'])} "
            "(a previous run died; `bench run` removes them itself)"
        )
    provenance = inst.binary_provenance(args.binary)
    print(
        f"build: {provenance['version']} sha256 {provenance['sha256']} "
        f"{provenance['bytes']} bytes stale={provenance['stale']}"
    )
    if provenance.get("stale"):
        print("WARNING: the binary is older than the sources it was built from")
    host = inst.host_provenance(with_calibration=not args.no_host_probes)
    identity = host["identity"]
    print(
        f"host: {identity.get('hostname')} id {identity.get('host_id')} "
        f"kernel {host['kernel']}"
    )
    for probe in ("calibration", "loopback"):
        read = host.get(probe) or {}
        if read.get("ok"):
            print(
                f"probe {probe}: {read.get('median')} {read.get('unit')} "
                f"(spread {read.get('spread_pct')} %)"
            )
        else:
            print(f"probe {probe}: UNAVAILABLE ({read.get('reason', 'not run')})")
    return 0


def cmd_run(args) -> int:
    return runner.run(args)


def _load_results(path: str) -> dict:
    """One results file, or a refusal that names it.

    `analysis.load` raises what the parser raised, so a mistyped or truncated
    path reached the user as a traceback with no instruction — and every one of
    `report`, `gate` and `compare` is a user typing a path by hand.
    """
    try:
        return analysis.load(path)
    except (OSError, ValueError) as exc:
        raise SystemExit(f"{path}: not a results file ({exc})") from exc


def cmd_report(args) -> int:
    results = _load_results(args.file)
    meta = results.get("meta", {})
    print(
        f"{meta.get('profile')} run, fingerprint {meta.get('fingerprint')}, "
        f"{len(results.get('samples', []))} samples, "
        f"{meta.get('elapsed_s')}s"
    )
    print()
    print(analysis.render(results, markdown=args.markdown))
    if not args.markdown:
        print()
        print(analysis.verdicts_text(results))
    return 0


def cmd_gate(args) -> int:
    """What a run must satisfy before its numbers are published."""
    results = _load_results(args.file)
    baseline = _load_results(args.baseline) if args.baseline else None
    lines, failures = analysis.gate(results, baseline)
    print("\n".join(lines))
    if failures:
        print(f"gate: {len(failures)} FAILURE(S)")
        for failure in failures:
            print(f"  - {failure}")
        return 1
    return 0


def cmd_compare(args) -> int:
    text, refused, _claims = analysis.compare_files(
        _load_results(args.a), _load_results(args.b)
    )
    print(text)
    return 2 if refused else 0


def cmd_plot(rest: list[str]) -> int:
    """Render charts/tables; the backend is bound by `plot.main` on first use."""
    # Local on purpose: `plot` is the output surface, not part of a run, so a
    # campaign never loads it — and it imports nothing from matplotlib until a
    # figure is asked for, which is what keeps the model free of the plot extra.
    from bench import plot  # noqa: PLC0415 - loaded only when a chart is wanted

    return plot.main(rest)


def cmd_peers(rest: list[str]) -> int:
    return peers_main(rest)


def cmd_interop(rest: list[str]) -> int:
    return interop.main(rest)


def cmd_udp_stress(rest: list[str]) -> int:
    return udp_stress.main(rest)


def cmd_l3(rest: list[str]) -> int:
    bash = shutil.which("bash")
    if bash is None:
        raise SystemExit("bash: not on PATH")
    return subprocess.run(
        [bash, str(paths.HARNESS_DIR / "l3" / "run.sh"), *rest], check=False
    ).returncode


def cmd_l3_census(rest: list[str]) -> int:
    return subprocess.run(
        [
            sys.executable,
            str(paths.HARNESS_DIR / "l3" / "tcp_tso_census.py"),
            *rest,
        ],
        check=False,
    ).returncode


def cmd_mux(rest: list[str]) -> int:
    bash = shutil.which("bash")
    if bash is None:
        raise SystemExit("bash: not on PATH")
    return subprocess.run(
        [bash, str(paths.HARNESS_DIR / "mux" / "gap_profile.sh"), *rest],
        check=False,
    ).returncode


def cmd_phases(rest: list[str]) -> int:
    return phases.main(rest)


def cmd_observe(rest: list[str]) -> int:
    return observe.main(rest)


#: Tools that keep their own command line. Dispatch happens before the model's
#: parser, so their `--help` is the tool's, not the dispatcher's.
UTILITY_COMMANDS = {
    "plot": cmd_plot,
    "peers": cmd_peers,
    "interop": cmd_interop,
    "udp-stress": cmd_udp_stress,
    "l3": cmd_l3,
    "l3-census": cmd_l3_census,
    "mux": cmd_mux,
    "phases": cmd_phases,
    "observe": cmd_observe,
}


# --- selfcheck --------------------------------------------------------------
def cmd_selfcheck(args) -> int:
    del args
    return selfcheck.run()


# --- command line -----------------------------------------------------------
def _add_model_parsers(sub: argparse._SubParsersAction) -> None:
    listing = sub.add_parser("list", help="metrics, scenarios, arms and profiles")
    listing.set_defaults(func=cmd_list)

    doctor = sub.add_parser("doctor", help="what this host can and cannot measure")
    doctor.add_argument("--binary", default=str(paths.DEFAULT_BINARY))
    doctor.add_argument("--peer-dir", default=str(paths.DEFAULT_PEER_DIR))
    doctor.add_argument("--no-host-probes", action="store_true")
    doctor.set_defaults(func=cmd_doctor)

    run = sub.add_parser("run", help="run a profile (the model's only entry)")
    run.add_argument("--profile", default=model.DEFAULT_PROFILE)
    run.add_argument(
        "--arms",
        default="",
        help="comma list from the catalog (default: the profile's own)",
    )
    run.add_argument(
        "--arm",
        action="append",
        default=[],
        help="an arm as data: id=l3,pool_cap=10,txqueuelen=10000 (repeatable)",
    )
    run.add_argument("--scenarios", default="", help="comma list of scenario ids")
    # `None`, not 0: an unset flag and an explicit `--rounds 0` are different
    # things, and the second one used to mean "take the profile's" — i.e. a
    # request that silently did nothing.
    run.add_argument("--rounds", type=int, default=None, help="measured rounds per arm")
    run.add_argument(
        "--scale",
        type=float,
        default=0.0,
        help="scale every staged timeline's holds (a full sweep in minutes)",
    )
    run.add_argument(
        "--series",
        default="",
        help=(
            "comma list of staged probe series to start "
            "(interactive,udp,churn; default: all three). A subset is a "
            "diagnostic: a run without `interactive` has no staged rtt_p99_ms "
            "and the gate will refuse it"
        ),
    )
    run.add_argument("--warmup-rounds", type=int, default=None)
    run.add_argument("--binary", default=str(paths.DEFAULT_BINARY))
    run.add_argument("--peer-dir", default=str(paths.DEFAULT_PEER_DIR))
    run.add_argument("--binary-b", default="", help="the second build of an A/B")
    run.add_argument("--ab-arm", default="", help="the arm id to duplicate for the A/B")
    run.add_argument(
        "--aa",
        action=argparse.BooleanOptionalAction,
        default=None,
        help="measure one arm twice as the run's own noise floor",
    )
    run.add_argument(
        "--condition",
        default="clean",
        choices=sorted(model.CONDITIONS),
        help="the path condition the whole campaign runs under",
    )
    run.add_argument(
        "--condition-leg", default="visitor", choices=sorted(topology.LEGS)
    )
    run.add_argument("--tun-mtu", type=int, default=1400)
    run.add_argument("--link-mtu", type=int, default=1500)
    run.add_argument(
        "--out", default="", help="results file (default ~/tmp/bench-*.json)"
    )
    run.add_argument("--work", default="", help="artifact directory")
    run.add_argument("--force", action="store_true", help="overwrite an existing --out")
    run.add_argument("--hypothesis", default="", help="what you expect, stated first")
    run.add_argument(
        "--primary",
        action="append",
        default=[],
        help=(
            "a pre-registered endpoint as data: "
            "metric=throughput_gbps,scenario=bulk-n[,arm=l4][,cell=P1] "
            "(repeatable; default: every scenario's headline metric)"
        ),
    )
    run.add_argument(
        "--normalize",
        default="",
        choices=("", "control"),
        help=(
            "divide each arm's per-round reading by the control's reading of "
            "the same round (host-bound cells only: it cancels the host's "
            "drift, and on a ceiling-bound cell it would cancel real signal)"
        ),
    )
    run.add_argument("--no-host-probes", action="store_true")
    run.set_defaults(func=cmd_run)


def _add_result_parsers(sub: argparse._SubParsersAction) -> None:
    report = sub.add_parser("report", help="render a stored results file")
    report.add_argument("file")
    report.add_argument("--markdown", action="store_true")
    report.set_defaults(func=cmd_report)

    gate = sub.add_parser(
        "gate", help="what a run must satisfy before its numbers are published"
    )
    gate.add_argument("file")
    gate.add_argument("--baseline", default="", help="a comparable earlier run")
    gate.set_defaults(func=cmd_gate)

    compare = sub.add_parser("compare", help="A/B two results files, or refuse")
    compare.add_argument("a")
    compare.add_argument("b")
    compare.set_defaults(func=cmd_compare)

    selfcheck = sub.add_parser("selfcheck", help="the model's own checks")
    selfcheck.set_defaults(func=cmd_selfcheck)


def build_parser() -> argparse.ArgumentParser:
    ap = argparse.ArgumentParser(
        prog="bench",
        description="the molehill performance model",
        epilog="utilities (each takes its own --help): " + ", ".join(UTILITY_COMMANDS),
    )
    sub = ap.add_subparsers(dest="command", required=True)
    _add_model_parsers(sub)
    _add_result_parsers(sub)
    return ap


def main(argv: list[str] | None = None) -> int:
    """Dispatch one command; no command (or a leading flag) means `run`."""
    args_list = list(sys.argv[1:] if argv is None else argv)
    if args_list and args_list[0] in UTILITY_COMMANDS:
        return UTILITY_COMMANDS[args_list[0]](args_list[1:])
    # **A bare `-h`/`--help` belongs to the dispatcher.** Rewriting every
    # leading flag to `run` printed `usage: bench run` for `bench --help`, so
    # the one list of the utility commands was unreachable from `--help`, and
    # `bench help` was an invalid choice.
    help_flag = args_list[0] in ("-h", "--help") if args_list else False
    if not args_list or (args_list[0].startswith("-") and not help_flag):
        args_list.insert(0, "run")
    args = build_parser().parse_args(args_list)
    return args.func(args)


if __name__ == "__main__":
    sys.exit(main())
