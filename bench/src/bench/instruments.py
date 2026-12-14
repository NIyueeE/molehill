#!/usr/bin/env python3
"""The model's instruments: what is observed, and from where.

Everything here reads the system the way an operator could — `/proc`, `ss`,
`ip`, and the tool's own version string. No arm's internal counters ever enter a
comparison, which is what lets the same instrument describe a shared library, a
peer binary or a control arm that has no internals at all.

Two rules the code enforces rather than documents:

* **A counter window must cover exactly what it is a ratio of.** Every sample is
  a before/after pair around one workload process, so the payload bytes and the
  wire bytes describe the same seconds.
* **A missing reading is typed, never zero.** `Unavailable` carries a reason
  with every metric the instruments could not produce; a consumer that reads
  `0` where nothing was measured is a consumer that reports a stall as a
  property of the path.
"""

from __future__ import annotations

import contextlib
import os
import platform
import re
import subprocess
import threading
import time
from datetime import datetime
from pathlib import Path

from bench import hostinfo, model, topology

#: The `/proc/<pid>/io` fields this model reads. `rchar`/`wchar` count bytes at
#: the syscall boundary, so their ratio to `syscr`/`syscw` is the I/O *shape* —
#: how much each read and write carried. That is the number that separates "this
#: arm costs more userspace framing" (same syscalls, more CPU) from "this arm
#: has a different I/O shape" (more syscalls per byte).
IO_FIELDS = ("rchar", "wchar", "syscr", "syscw")
#: How often the peak samplers poll while a workload runs. Short against every
#: workload here, and recorded in the results meta because it decides what a
#: "peak" means.
SOCKET_POLL_S = 0.15
PROC_POLL_S = 0.20
#: The drift sampler's cadence, and the two floors below which a series cannot
#: show a slope at all (fewer points, or a span shorter than this).
DRIFT_POLL_S = 2.0
MIN_SLOPE_POINTS = 5
MIN_SLOPE_SPAN_S = 60.0
#: An interactive silence longer than this is a wedge, not a slow answer.
#:
#: It is stated against the probe's own patience and it **has** to exceed it: at
#: or below `series.ATTEMPT_TIMEOUT_S`, a single unanswered attempt — a lost SYN
#: on a 5 %-loss path, whose retransmission ladder is 1 s and then 3 s, which
#: every tool pays — is a "silence" by construction, and a gate that fails a
#: subject arm on any wedge becomes a coin flip. Measured 2026-10-15: the same
#: L4 arm read 0 wedges in one release sweep and 2 in the next, both of them
#: single 5.1-5.5 s *successful* answers in `loss5`. Two budgets is the smallest
#: value that means "the probe asked more than once and heard nothing", which is
#: what a wedge is; the selfcheck asserts the ordering so the two cannot drift
#: back into each other.
WEDGE_SILENCE_S = 10.0
#: The fewest attempts a run needs before its silences mean anything.
MIN_WEDGE_POINTS = 2
#: The kernel's page size, for `statm`.
PAGE_KIB = os.sysconf("SC_PAGE_SIZE") // 1024


def pct(values: list, q: float):
    """Nearest-rank percentile: the model's one definition.

    Nearest-rank, not interpolated: with the sample counts these workloads
    produce (thousands), interpolation would imply a resolution the measurement
    does not have, and a p99 that no request actually experienced.
    """
    if not values:
        return None
    ordered = sorted(values)
    return ordered[min(len(ordered) - 1, int(q * len(ordered)))]


def mean(values: list):
    return sum(values) / len(values) if values else None


def cpu_ticks(pids: dict) -> dict:
    """CPU ticks (user+sys) per role, from `/proc/<pid>/stat`."""
    out: dict = {}
    for role, pid in pids.items():
        with contextlib.suppress(OSError, ValueError, IndexError):
            fields = Path(f"/proc/{pid}/stat").read_text().split(") ", 1)[1].split()
            out[role] = int(fields[11]) + int(fields[12])
    return out


def cpu_split_ticks(pids: dict) -> dict:
    """User and system ticks per role, from `/proc/<pid>/stat`.

    Recorded beside the sum because the sum cannot say what to fix: work in the
    kernel is syscalls and copies across the boundary, work in user space is the
    copies and the locks. Two carriers with the same `cpu_s_per_gbit` can need
    opposite fixes, and this is the one counter that tells them apart without a
    profiler — the container has no `perf` and no `CAP_NET_RAW`, which is why it
    is here.
    """
    out: dict = {}
    for role, pid in pids.items():
        with contextlib.suppress(OSError, ValueError, IndexError):
            fields = Path(f"/proc/{pid}/stat").read_text().split(") ", 1)[1].split()
            out[role] = {"user": int(fields[11]), "sys": int(fields[12])}
    return out


def proc_io(pids: dict) -> dict:
    out: dict = {}
    for role, pid in pids.items():
        with contextlib.suppress(OSError, ValueError):
            fields = dict(
                line.split(": ", 1)
                for line in Path(f"/proc/{pid}/io").read_text().splitlines()
                if ": " in line
            )
            out[role] = {k: int(fields[k]) for k in IO_FIELDS if k in fields}
    return out


def proc_mem(pids: dict) -> dict:
    """RSS, open descriptors and threads per role — the footprint of the arm."""
    out: dict = {}
    for role, pid in pids.items():
        row: dict = {}
        with contextlib.suppress(OSError, ValueError, IndexError):
            row["rss_kib"] = int(Path(f"/proc/{pid}/statm").read_text().split()[1])
            row["rss_kib"] *= PAGE_KIB
        with contextlib.suppress(OSError):
            row["fds"] = len(list(Path(f"/proc/{pid}/fd").iterdir()))
        with contextlib.suppress(OSError, ValueError, IndexError):
            fields = Path(f"/proc/{pid}/stat").read_text().split(") ", 1)[1].split()
            row["threads"] = int(fields[17])
        out[role] = row
    return out


def snapshot(topo: topology.Topology, pids: dict) -> dict:
    """One instant of every counter the model reads."""
    return {
        "t": time.time(),
        "cpu": cpu_ticks(pids),
        "cpu_split": cpu_split_ticks(pids),
        "io": proc_io(pids),
        "dev": topo.dev(),
        "qdisc": topo.qdisc(),
        "tcp": topo.tcp_mib(),
    }


def delta(before: dict, after: dict) -> dict:
    """The counters' difference over one window, in the units they are read in."""
    # **A role absent from the after-read is absent from the window, not zero.**
    # A daemon that died mid-stage leaves `ArmTurn.pids()` without its role, so
    # `0 - ticks` published a *negative* CPU time — and `cpu_s_per_gbit` derived
    # from it was negative too, in a record whose reader has no way to tell that
    # from a real measurement. The split path below already guards the same
    # thing; this one did not.
    cpu = {
        role: round((after["cpu"][role] - ticks) / topology.CLK_TCK, 4)
        for role, ticks in before["cpu"].items()
        if role in after["cpu"]
    }
    split: dict = {"user": {}, "sys": {}}
    for role, was in before.get("cpu_split", {}).items():
        now = after.get("cpu_split", {}).get(role, {})
        for part in ("user", "sys"):
            if part in was and part in now:
                split[part][role] = round((now[part] - was[part]) / topology.CLK_TCK, 4)
    wire: dict = {}
    for key, a in after["dev"].items():
        b = before["dev"].get(key)
        if not b:
            continue
        wire[key] = {k: a[k] - b[k] for k in a}
    tcp = {
        ns: {k: v - before["tcp"].get(ns, {}).get(k, 0) for k, v in counters.items()}
        for ns, counters in after["tcp"].items()
    }
    io = {
        role: {k: v - before["io"].get(role, {}).get(k, 0) for k, v in counters.items()}
        for role, counters in after["io"].items()
    }
    qdisc = {
        key: {
            "dropped": a["dropped"]
            - before.get("qdisc", {}).get(key, {}).get("dropped", 0),
            "backlog_p": a["backlog_p"],
        }
        for key, a in after.get("qdisc", {}).items()
    }
    drops = {
        key: entry
        for key, entry in (
            (
                key,
                {
                    "rx_dropped": wire.get(key, {}).get("rx_dropped", 0)
                    - before.get("dev", {}).get(key, {}).get("rx_dropped", 0),
                    "tx_dropped": wire.get(key, {}).get("tx_dropped", 0)
                    - before.get("dev", {}).get(key, {}).get("tx_dropped", 0),
                    "qdisc_dropped": qdisc.get(key, {}).get("dropped", 0),
                },
            )
            for key in sorted(set(wire) | set(qdisc))
        )
        if entry["rx_dropped"] or entry["tx_dropped"] or entry["qdisc_dropped"]
    }
    return {
        "elapsed_s": round(after["t"] - before["t"], 4),
        "cpu_s": cpu,
        "cpu_s_total": round(sum(cpu.values()), 4),
        "cpu_user_s": split["user"],
        "cpu_sys_s": split["sys"],
        "io": io,
        "syscalls": sum(c["syscr"] + c["syscw"] for c in io.values()),
        "wire": wire,
        "drops": drops,
        "qdisc": qdisc,
        "tcp": tcp,
    }


class SocketWatch:
    """Peak sockets on a service port, polled *during* a workload.

    Sampling once at the end would read zero on every arm — a round-trip arm
    closes its connections before it returns — which would hide exactly the
    contrast this model exists to price: the server owning one accepted socket
    per visitor on L4 and none on L3. The peak is what the arm held while it was
    loaded.
    """

    def __init__(
        self,
        topo: topology.Topology,
        port: int,
        kind: str = "tcp",
        interval: float = SOCKET_POLL_S,
    ):
        self.topo, self.port, self.kind, self.interval = topo, port, kind, interval
        self.peak = {"server": 0, "client": 0}
        self.polls = 0
        self.error = ""
        self._stop = threading.Event()
        self._thread = threading.Thread(target=self._run, daemon=True)

    def _run(self) -> None:
        """Poll until stopped, and *say so* if a poll fails.

        A watcher that dies on its first exception would report a silent zero —
        the exact failure mode this model forbids. The failure is recorded with
        how many polls succeeded, so a zero peak is distinguishable from no
        measurement at all.
        """
        while not self._stop.is_set():
            try:
                counts = self.topo.sockets(self.port, self.kind)
            except Exception as exc:  # noqa: BLE001 - recorded, never silent
                self.error = f"{type(exc).__name__}: {exc}"[:200]
                return
            if counts.get("error"):
                self.error = str(counts["error"])
            for role in self.peak:
                self.peak[role] = max(self.peak[role], counts.get(role, 0))
            self.polls += 1
            self._stop.wait(self.interval)

    def __enter__(self):
        self._thread.start()
        return self

    def __exit__(self, *exc) -> None:
        self._stop.set()
        self._thread.join(timeout=3)


class ProcWatch:
    """Peak RSS / fds / threads of the arm's daemons, polled during a workload.

    A level, not a series: the drift question ("is it leaking?") needs a long
    run and belongs to the soak model, while "what does this architecture cost
    in memory and descriptors at this operating point" is a level, and a peak
    because the interesting number is what it needed, not what it happened to
    hold when the workload ended.
    """

    def __init__(self, pids_of, interval: float = PROC_POLL_S):
        self.pids_of, self.interval = pids_of, interval
        self.peak = {"rss_kib": 0, "fds": 0, "threads": 0}
        self._stop = threading.Event()
        self._thread = threading.Thread(target=self._run, daemon=True)

    def _run(self) -> None:
        while not self._stop.is_set():
            mem = proc_mem(self.pids_of())
            for key in self.peak:
                total = sum(r.get(key, 0) for r in mem.values())
                self.peak[key] = max(self.peak[key], total)
            self._stop.wait(self.interval)

    def __enter__(self):
        self._thread.start()
        return self

    def __exit__(self, *exc) -> None:
        self._stop.set()
        self._thread.join(timeout=3)


def wire_of(sample: dict, iface: str = topology.TUNNEL_IFACE) -> int:
    """One link's bytes in both directions over the sampled window.

    The server-to-client link is the path every arm's traffic crosses: the
    tunnel for L4 and L3, and the routed path for the control. Its two
    directions are summed because a wire costs what it carries, acknowledgements
    included.
    """
    w = sample.get("wire", {}).get(iface, {})
    return w.get("rx_bytes", 0) + w.get("tx_bytes", 0)


def packets_of(sample: dict, iface: str = topology.TUNNEL_IFACE) -> int:
    w = sample.get("wire", {}).get(iface, {})
    return w.get("rx_packets", 0) + w.get("tx_packets", 0)


def visitor_bytes(sample: dict) -> int:
    """What the visitor offered: the denominator every cost ratio is over."""
    return sample.get("wire", {}).get(topology.VISITOR_IFACE, {}).get("tx_bytes", 0)


def counter_metrics(sample: dict, peaks: dict, device_io: bool = True) -> dict:
    """Every metric that needs only counters, over the sample's own window.

    `device_io` says whether this arm's payload crosses a character device: the
    two syscall metrics describe device I/O and are not computable for an arm
    whose bytes move through sockets (see `workloads.DEVICE_IO_METRICS`).
    """
    window = max(sample.get("elapsed_s", 0.0), 1e-9)
    offered = visitor_bytes(sample)
    carried = offered * 8 / window / 1e9
    # A ratio over a stalled cell describes the stall. `offered_gbps` stays a
    # reading either way: it is what the visitor actually offered, which is the
    # fact a reader needs when the two ratios go absent (`model.MIN_RATIO_GBPS`).
    ratios = carried >= model.MIN_RATIO_GBPS
    link = wire_of(sample)
    packets = packets_of(sample)
    calls = sample.get("syscalls", 0)
    moved = sum(c["rchar"] + c["wchar"] for c in sample.get("io", {}).values())
    retrans = sum(c.get("retrans_segs", 0) for c in sample.get("tcp", {}).values())
    dropped = sum(
        d["rx_dropped"] + d["tx_dropped"] + d.get("qdisc_dropped", 0)
        for d in sample.get("drops", {}).values()
    )
    return {
        "offered_gbps": round(carried, 4) if offered else None,
        "cpu_s_per_gbit": (
            round(sample["cpu_s_total"] / (offered * 8 / 1e9), 4) if ratios else None
        ),
        "cpu_cores": round(sample["cpu_s_total"] / window, 3),
        "bytes_per_syscall": (round(moved / calls, 1) if calls and device_io else None),
        "syscalls_per_s": round(calls / window, 1) if calls and device_io else None,
        "wire_per_visitor_byte": round(link / offered, 4) if ratios else None,
        "mean_carried_packet_b": round(link / packets, 1) if packets else None,
        "rss_peak_mib": (
            round(peaks["rss_kib"] / 1024, 1) if peaks.get("rss_kib") else None
        ),
        "fds_peak": peaks.get("fds"),
        "threads_peak": peaks.get("threads"),
        "retrans_segments": retrans,
        "dropped_packets": dropped,
    }


class DriftSampler:
    """A slow series of the arm's footprint, for the drift axis.

    A leak is a *slope over time*, not a level: an RSS line that is high but
    flat is not a leak, and one that climbs slowly is. The sampler keeps the
    series rather than a peak (that is `ProcWatch`'s job) so the analysis can
    fit it, and it samples slowly because the question is minutes long.
    """

    def __init__(self, pids_of, interval: float = 2.0):
        self.pids_of, self.interval = pids_of, interval
        self.points: list = []
        self._stop = threading.Event()
        self._thread = threading.Thread(target=self._run, daemon=True)

    def _run(self) -> None:
        while not self._stop.is_set():
            mem = proc_mem(self.pids_of())
            if mem:
                self.points.append(
                    {
                        "t": round(time.time(), 3),
                        "rss_kib": sum(r.get("rss_kib", 0) for r in mem.values()),
                        "fds": sum(r.get("fds", 0) for r in mem.values()),
                        "threads": sum(r.get("threads", 0) for r in mem.values()),
                    }
                )
            self._stop.wait(self.interval)

    def __enter__(self):
        self._thread.start()
        return self

    def __exit__(self, *exc) -> None:
        self._stop.set()
        self._thread.join(timeout=3)


def slope_per_min(points: list, key: str):
    """Least-squares slope of one sampled key, per minute.

    `None` (not zero) when there is too little to fit: a flat line and no line
    are different findings, and a zero slope from two points would read as
    "measured, no leak".
    """
    if len(points) < MIN_SLOPE_POINTS:
        return None
    xs = [p["t"] for p in points]
    ys = [p.get(key, 0) for p in points]
    span = max(xs) - min(xs)
    if span < MIN_SLOPE_SPAN_S:
        return None
    mean_x = sum(xs) / len(xs)
    mean_y = sum(ys) / len(ys)
    denom = sum((x - mean_x) ** 2 for x in xs)
    if not denom:
        return None
    slope = sum((x - mean_x) * (y - mean_y) for x, y in zip(xs, ys, strict=True))
    return round(slope / denom * 60.0, 4)


def wedges(points: list, silence_s: float = WEDGE_SILENCE_S) -> dict:
    """Interactive silences longer than `silence_s`: a wedge, with its length.

    A silence is a stretch in which the probe **asked and heard nothing**: a run
    of consecutive failed attempts, measured from the first one's start to the
    last one's end. An average cannot show a tool that stops answering, and a
    wedge is the failure mode the SLO is stated for, so it is its own metric.

    It is deliberately **not** a gap between samples, which is what this used to
    measure. The interactive probe is serial, so the gap between two samples is
    the *next attempt's duration* rather than any silence of the tool's — and a
    single slow-but-successful answer therefore counted as one. That is how two
    5.1-5.5 s answers in a 5 %-loss stage became "L4 went silent twice": every
    tool pays them, because a fresh TCP connection's SYN ladder on a lossy path
    is 1 s and then 3 s.

    `None` (not zero) when there are fewer than [`MIN_WEDGE_POINTS`] attempts to
    judge; `max_s` is the longest silence, so a run with no failed attempt reads
    0.0 rather than the longest gap (which is the slowest answer, and that is
    [`rtt_max_ms`]'s to report).
    """
    # **Ordered by when each attempt began, not by where it landed in the file.**
    # The probe appends a failure when it gives up, which is up to its own timeout
    # after a success that began later; reading the file's order made a run of
    # failures that were interleaved with successes in real time look like one
    # continuous silence — measured as 175 s on an arm whose successful round trips
    # never gapped more than 3.1 s (`HANDOFF-archive.md` §4.321).
    attempts = sorted(
        (p for p in points if p.get("started_at") is not None),
        key=lambda p: p["started_at"],
    )
    if len(attempts) < MIN_WEDGE_POINTS:
        # Every key the measured shape carries: a caller that reads `timeouts`
        # or `spans` beside the count is reading one shape, not two.
        return {"count": None, "max_s": None, "timeouts": None, "spans": []}
    spans: list = []
    run_start = None
    last_end = 0.0
    failures = 0
    run_failures = 0
    for point in attempts:
        if point.get("metric") == "error":
            failures += 1
            run_failures += 1
            run_start = point["started_at"] if run_start is None else run_start
            last_end = point["t"]
        elif run_start is not None:
            spans.append((run_start, last_end, run_failures))
            run_start = None
            run_failures = 0
    if run_start is not None:
        spans.append((run_start, last_end, run_failures))
    # **A single failed attempt is a slow request, not a silence.** The probe is
    # serial and gives up after its own timeout, so one timed-out request spans
    # exactly that timeout — measured at 10.01 s in three separate soaks, a length
    # that cannot vary with the path (`HANDOFF-archive.md` §4.316). A wedge is a
    # stretch in which the tool answered *nothing*, which takes at least two
    # consecutive
    # failures; `rtt_timeout_count` carries the ones this no longer calls wedges.
    silent = [
        (start, end, tries)
        for start, end, tries in spans
        if tries > 1 and end - start > silence_s
    ]
    return {
        "count": len(silent),
        "max_s": round(max((end - start for start, end, _ in silent), default=0.0), 3),
        "timeouts": failures,
        # **Where each silence was.** A count and a length say a tool stopped
        # answering; they cannot say *when*, and on a staged run the answer is the
        # whole finding: a silence between two stages is the tool adapting to a path
        # the harness had just changed, and one inside a stage is the tool failing on
        # a path it was being measured on. Reading the two as one number sent an
        # investigation to the wrong stage three sweeps in a row (`HANDOFF.md` §4 I.2).
        "spans": [
            {"start": round(start, 3), "end": round(end, 3), "tries": tries}
            for start, end, tries in silent
        ],
    }


def binary_provenance(binary: str) -> dict:
    """The build under test: path, hash, size, mtime and its own version line.

    A run must correspond to a revision and a freshly built binary; a number
    from a binary that was replaced underneath it describes code that no longer
    exists. The version string comes from the binary itself, not from
    `Cargo.toml`.
    """
    info = hostinfo.binary_fingerprint(binary)
    version = ""
    with contextlib.suppress(OSError, subprocess.SubprocessError):
        r = subprocess.run(
            [binary, "--version"],
            capture_output=True,
            text=True,
            timeout=10,
            check=False,
        )
        version = (r.stdout or r.stderr).strip().splitlines()[0][:200]
    return {
        "path": binary,
        "sha256": info.get("sha256"),
        "bytes": info.get("bytes"),
        "mtime": info.get("mtime"),
        "stale": info.get("stale"),
        "version": version,
    }


def host_provenance(with_calibration: bool = True) -> dict:
    """The machine: identity, kernel, and the two tool-free probes.

    The probes are why a comparison across days can be *checked* rather than
    assumed: a CPU workload and the loopback path are measured the same way in
    every run, and two runs whose probes disagree are refused (see
    `analysis.comparability`).
    """
    info = {
        "identity": hostinfo.host_identity(),
        "kernel": platform.release(),
        # The load the run started under: the one number that says whether this
        # machine was in a state to be measured at all.
        "loadavg": hostinfo.host_load(),
    }
    if with_calibration:
        info["calibration"] = hostinfo.host_calibration()
        info["loopback"] = hostinfo.host_loopback()
    return info


def unavailable(reason: str) -> dict:
    """One typed absence, in the shape the results file stores."""
    return {"reason": reason}


#: One per-lane window line: the ledger's send/repair counts and the lane's identity.
#:
#: `sent` is stream bytes handed to packets and `rep` the part that was a range already
#: sent once, so their ratio is the duplicate share; the lane and its role name the
#: series, because four to eight of them report per connection and an average over them
#: hides exactly the state this number exists to show.
LANE_WINDOW = re.compile(
    r"mhd window .*?lane=(?P<lane>\d+) role=\"(?P<role>[a-z]+)\".*?"
    r"ledger=sent=(?P<sent>\d+) rep=(?P<rep>\d+)\("
)

#: How much of the busiest lane's traffic a lane must carry to be counted.
#:
#: A fraction rather than a byte count, because the count is workload-dependent and a
#: hardcoded one is the kind of constant that silently describes the wrong lanes. The
#: first version used 1 MiB and read **98.6 %** on every arm and round: it had selected
#: the tunnels' control connections, which post a few megabytes and re-send almost all
#: of them. A tenth of the busiest lane separates a lane that carries bulk from one that
#: carries a greeting, on any cell.
LANE_SHARE_OF_BUSIEST = 0.10


def worst_lane_duplicate_pct(
    paths: list[Path],
    since: float,
    until: float,
    share_of_busiest: float = LANE_SHARE_OF_BUSIEST,
):
    """The busiest lane's share of posted bytes that were a re-send, and its evidence.

    Reads the daemons' own per-lane window lines (`MOLEHILL_MHD_STATS=1` with
    `RUST_LOG=molehill=debug`), keeps the ones inside the measured window, sums each
    lane's `sent` and `rep`, and answers the **largest** `rep / sent` among the lanes
    that posted at least `floor` bytes.

    The largest, not the mean: a carrier whose recovery path re-sends what the peer
    already holds does it to *one or two* lanes while the rest look healthy, and that is
    the state this metric names. A mean over lanes dilutes it by however many lanes the
    run happened to have (`HANDOFF-archive.md` §4.186).

    `None` when no lane cleared the floor, or when the logs carry no window lines at
    all — the second is what a run without the switch looks like, and it must read as an
    absence rather than as a clean zero.
    """
    lanes: dict = {}
    lines = 0
    for path in paths:
        with contextlib.suppress(OSError), path.open(errors="replace") as handle:
            for line in handle:
                if "mhd window" not in line:
                    continue
                match = LANE_WINDOW.search(line)
                if match is None:
                    continue
                stamp = _epoch(line[:26])
                if stamp is None or not (since <= stamp <= until):
                    continue
                lines += 1
                key = (match.group("role"), match.group("lane"))
                entry = lanes.setdefault(key, {"sent": 0, "rep": 0})
                entry["sent"] += int(match.group("sent"))
                entry["rep"] += int(match.group("rep"))
    busiest = max((value["sent"] for value in lanes.values()), default=0)
    counted = {
        key: value
        for key, value in lanes.items()
        if value["sent"] >= share_of_busiest * busiest
    }
    evidence = {
        "window_s": round(until - since, 2),
        "lines": lines,
        "lanes": len(lanes),
        "lanes_counted": len(counted),
        "share_of_busiest": share_of_busiest,
        "busiest_lane_bytes": busiest,
        "worst": None,
    }
    if not counted:
        return None, evidence
    (role, lane), worst = max(
        counted.items(), key=lambda item: item[1]["rep"] / max(item[1]["sent"], 1)
    )
    share = 100.0 * worst["rep"] / max(worst["sent"], 1)
    evidence["worst"] = {
        "role": role,
        "lane": lane,
        "sent": worst["sent"],
        "rep": worst["rep"],
    }
    return round(share, 2), evidence


#: The daemon lines that name a carrier decision, by the kind of decision. The
#: product chooses its data plane's carrier at runtime — mhd first, TCP when a
#: session cannot be established, a re-probe when the cooldown elapses, and (for
#: a claim) a lane moved on measured evidence — so "which carrier carried this
#: cell" is not a setting the harness can read back. It is what the client
#: logged, and these are those lines.
CARRIER_EVENTS: tuple = (
    (
        "fallback",
        re.compile(
            r"mhd (?:could not be established to|fell back to TCP for) "
            r"(?P<endpoint>\S+) \((?P<why>[^)]*)\)"
        ),
    ),
    (
        "switch",
        re.compile(
            r"Data carrier for (?P<endpoint>\S+) switched from (?P<from>\w+) "
            r"to (?P<to>\w+) \((?P<why>[^)]*)\)"
        ),
    ),
    ("reachable", re.compile(r"mhd is reachable again at (?P<endpoint>\S+); using it")),
    (
        "reachable_held",
        re.compile(
            r"mhd is reachable again at (?P<endpoint>\S+), but a carrier "
            r"switch is being held"
        ),
    ),
    (
        "lane_handover",
        re.compile(
            r"Data carrier for claim (?P<endpoint>\S+): lane (?P<lane>\d+) "
            r"refused its share"
        ),
    ),
    (
        "drain_timeout",
        re.compile(
            r"Lane (?P<lane>\d+) of service (?P<service>\d+): no drain answer within"
        ),
    ),
    (
        "rebuild",
        re.compile(
            r"Claim (?P<endpoint>\S+): (?:every lane is fed and silent|its lanes have "
            r"refused the device's frames|its lanes deliver far below)"
        ),
    ),
    (
        "rule_probe",
        re.compile(r"carrier rule: suspicion confirmed; probing the other carrier"),
    ),
    (
        "rule_move",
        re.compile(r"carrier rule: the probe's carrier carries materially more"),
    ),
    (
        "rule_revert",
        re.compile(r"carrier rule: the probe's carrier carries materially less"),
    ),
    (
        "rule_inconclusive",
        re.compile(r"carrier rule: probe inconclusive for its whole budget"),
    ),
    (
        "rule_handover",
        re.compile(
            r"carrier rule: (?:tunnel re-sent its share of the window|the convicted "
            r"tunnel cannot drain right now)"
        ),
    ),
    (
        "class_changed",
        re.compile(
            r"pool-stats: a service's traffic class changed .* from=\"(?P<from>\w+)\" "
            r"to=\"(?P<to>\w+)\""
        ),
    ),
    (
        "pool_add",
        re.compile(
            r"pool-stats: this session carries both kinds of service; adding one "
            r"tunnel on the short carrier"
        ),
    ),
    (
        "pool_give_back",
        re.compile(r"pool-stats: the mix converged; giving the spare tunnel back"),
    ),
    (
        "handover_timeout",
        re.compile(r"carrier handover timed out; pool resumes its ordinary repair"),
    ),
    ("mhd_handshake", re.compile(r"mhd lane handshake completed")),
)

#: The two pool lines that state a pool's size on one carrier: its establishment
#: and every later resize (a repair up, a reap down). Replayed in order they give
#: the pool's size per carrier at any instant, which is the only place an L4
#: arm's actual carrier mix exists.
POOL_ESTABLISHED = re.compile(
    r"pool-stats: tunnel pool established pool=(?P<pool>\S+) "
    r"carrier=\"(?P<carrier>\w+)\" tunnels=(?P<tunnels>\d+)"
)
#: The pool's once-a-second line, and the part of it that is an **end-to-end
#: outcome per carrier**: `returned` streams ended inside that second and
#: `held_mean_ms` / `held_max_ms` is how long they were held — a connection's own
#: lifetime, measured by the product on the tunnel that carried it.
#:
#: This is the only quality signal that is comparable across the two carriers.
#: mhd's re-sent share and delivery ratio come from its own ARQ, a TCP tunnel
#: keeps its retransmits in the kernel, and carried bytes are equalised by the
#: least-loaded placement — so "is the carrier good enough" can only be asked of
#: what the streams themselves experienced.
POOL_TIMELINE = re.compile(
    r"pool-stats: tunnel pool timeline pool=(?P<pool>\S+) "
    r"carrier=\"(?P<carrier>\w+)\".*? "
    # The two millisecond fields arrive quoted: the daemon builds them with
    # `format!("{:.1}", ..)`, and a `String` field is rendered as a quoted value.
    r'returned=(?P<returned>\d+) held_mean_ms="?(?P<mean>[\d.]+)"? '
    r'held_max_ms="?(?P<max>[\d.]+)"?'
)
POOL_RESIZED = re.compile(
    r"pool-stats: tunnel pool (?:repaired|reaped dead tunnels) pool=(?P<pool>\S+) "
    r"carrier=\"(?P<carrier>\w+)\" .*? from=(?P<from>\d+) to=(?P<to>\d+)"
)


#: How many of the window's own decision lines the evidence keeps verbatim. The
#: counts are complete; the lines are a sample, so a reader can see what a
#: counted event looked like without the evidence growing a log per cell.
CARRIER_LOG_LINES = 8


def _carrier_line(line: str) -> tuple:
    """What one daemon line says about the carrier, as `(kind, after, pool, size)`.

    `kind` names the decision (`None` for a pool line), `after` is the carrier
    the endpoint is on once the line has been applied (`None` when the line does
    not move it), and `(pool, size)` is a pool's size on one carrier. All four
    are empty for a line that says nothing about the carrier.
    """
    for name, pattern in CARRIER_EVENTS:
        match = pattern.search(line)
        if match is None:
            continue
        after = {"fallback": "tcp", "reachable": "mhd"}.get(name)
        if name == "switch":
            after = match.group("to")
        return (name, after, None, 0)
    established = POOL_ESTABLISHED.search(line)
    if established is not None:
        pool = (established.group("pool"), established.group("carrier"))
        return (None, None, pool, int(established.group("tunnels")))
    resized = POOL_RESIZED.search(line)
    if resized is not None:
        pool = (resized.group("pool"), resized.group("carrier"))
        return (None, None, pool, int(resized.group("to")))
    return (None, None, None, 0)


def _apply(state: dict, after, pool, size: int) -> None:
    """Move the replayed state one line forward (see [`_carrier_line`])."""
    if after is not None:
        state["carrier"] = after
    if pool is not None:
        state["pools"][pool] = size


def _outcome(
    streams: dict, name: str, returned: int, mean_ms: float, max_ms: float
) -> None:
    """Add one second's stream outcomes to a carrier's total.

    `returned` streams ended in that second; the product reports their *mean*
    hold, so the total is `returned x mean` and the mean over the window is
    derived from the two sums rather than from the per-second means.
    """
    slot = streams.setdefault(name, {"done": 0, "ms": 0.0, "max_ms": 0.0})
    slot["done"] += returned
    slot["ms"] += returned * mean_ms
    slot["max_ms"] = max(slot["max_ms"], max_ms)


def _count(counts: dict, log: list, kind: str, line: str) -> None:
    """Count one decision inside the window, and keep its line while there is room."""
    counts[kind] = counts.get(kind, 0) + 1
    if kind != "mhd_handshake" and len(log) < CARRIER_LOG_LINES:
        log.append(line.strip()[:200])


def _replay(paths: list[Path], since: float, until: float, first: str) -> tuple:
    """`(start, end, counts, lines, log)`: the decision replayed over the logs.

    `start` is the state the window begins in (every line before it, applied in
    order), `end` the state it leaves, and the rest is what happened inside it.
    """
    state: dict = {"carrier": first, "pools": {}}
    start: dict = {"carrier": first, "pools": {}}
    streams: dict = {}
    counts: dict = {}
    log: list = []
    lines = 0
    for path in paths:
        with contextlib.suppress(OSError), path.open(errors="replace") as handle:
            for line in handle:
                stamp = _epoch(line[:26])
                if stamp is None or stamp > until:
                    continue
                kind, after, pool, size = _carrier_line(line)
                timeline = POOL_TIMELINE.search(line)
                if kind is None and pool is None and timeline is None:
                    continue
                _apply(state, after, pool, size)
                if stamp < since:
                    start = {"carrier": state["carrier"], "pools": dict(state["pools"])}
                    continue
                lines += 1
                if kind is not None:
                    _count(counts, log, kind, line)
                if timeline is not None:
                    _outcome(
                        streams,
                        timeline.group("carrier"),
                        int(timeline.group("returned")),
                        float(timeline.group("mean")),
                        float(timeline.group("max")),
                    )
    return start, state, counts, lines, log, streams


def carrier_events(paths: list[Path], since: float, until: float) -> dict:
    """What the client decided about the data plane's carrier, and what it logged.

    A results file that records only an arm's *mode* (`arm_data_carrier: auto`)
    cannot say which carrier carried a cell, so a reader cannot tell a cell that
    rode the fallback from one that rode the first choice — which is the whole
    subject of `udp_blocked@tunnel`, and of any A/B of the carrier policy. This
    reads it out of the daemons' own logs.

    The endpoint's decision is replayed as the state machine it is (a fallback
    goes to TCP, a switch goes to its target, a reachability event goes back to
    mhd) from the start of the log, and sampled at the window's two edges; the
    events inside the window are counted by kind. The L4 pool's size per carrier
    is replayed the same way from the pool's own lines, so a cell that ran on
    both carriers says so.

    Evidence, never a verdict: an empty event count is a cell where the product
    made no move, which is not the same as a cell nobody read.
    """
    window_s = round(until - since, 2)
    forced = os.environ.get("MOLEHILL_DATA_CARRIER", "").strip().lower()
    first = "tcp" if forced == "tcp" else "mhd"
    start, state, counts, lines, log, streams = _replay(paths, since, until, first)
    pools: dict = {}
    for (pool, name), end in sorted(state["pools"].items()):
        pools.setdefault(pool, {})[name] = {
            "start": start["pools"].get((pool, name), 0),
            "end": end,
        }
    return {
        "window_s": window_s,
        "lines": lines,
        "first_carrier": first,
        # Per carrier, what the streams that rode it experienced: how many ended
        # and how long they were held. The mean is over the whole window, so two
        # carriers in one stage can be read side by side.
        "stream_ms": {
            name: {
                "done": slot["done"],
                # **The rate is the measurement; the hold time is not.** Measured
                # on `chatty-shaped` with the carrier forced: mhd's streams per
                # second fell 234.7 -> 176.0 under the policer while its mean
                # hold time went 0.872 -> 0.819 ms, and TCP's rate did not move
                # at all (234.8 -> 235.0). A datagram the policer drops is
                # re-sent, so one connection does not get slower — fewer of them
                # finish. Kept beside it because the harsher `udp_starved`
                # policer *does* move the hold time (0.914 -> 2.039 ms, a 5.35 s
                # worst case), so the two answer different questions
                # (HANDOFF.md, "the stream outcome instrument").
                "rate_s": (
                    round(slot["done"] / window_s, 1)
                    if slot["done"] and window_s > 0.0
                    else None
                ),
                "mean_ms": (
                    round(slot["ms"] / slot["done"], 3) if slot["done"] else None
                ),
                "max_ms": round(slot["max_ms"], 3),
            }
            for name, slot in sorted(streams.items())
        }
        or None,
        "endpoint_carrier": {"start": start["carrier"], "end": state["carrier"]},
        "pools": pools or None,
        "events": dict(sorted(counts.items())),
        "log": log,
    }


def _epoch(stamp: str):
    """A log line's ISO-8601 UTC instant as a POSIX timestamp, or `None`.

    The daemons write `2026-11-09T06:31:50.645933Z`, and the stage window it is
    compared against is `time.time()`. `fromisoformat` reads the trailing `Z` as UTC, so
    the subtraction is instant-to-instant; a naive stamp would be read as local time and
    select the wrong seconds on the one host that ran it.
    """
    try:
        return datetime.fromisoformat(stamp).timestamp()
    except ValueError:
        return None
