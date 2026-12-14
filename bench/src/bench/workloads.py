#!/usr/bin/env python3
"""The model's workloads: what is offered, and what it is offered to.

One function per workload kind, each returning **cells** — a scenario may
measure more than one thing (a UDP ladder measures one cell per offered rate),
and a cell is what the analysis aggregates and the verdict compares.

The discipline every kind keeps, in the same shape:

* **the counters bracket the payload.** `measured()` snapshots the system
  before and after exactly the process that carried the workload, so a byte
  ratio's numerator and denominator cover the same seconds.
* **the rate's denominator is the instrument's own window, and it is stated.**
  A bulk rate is the receiver's post-warm-up window (iperf3's), a round-trip
  rate is the probe's own measured window (not the interpreter's start), and a
  datagram rate is the probe's receive window (which for a blast includes the
  drain). Counter-derived ratios use the counters' window. Two conventions
  never share a denominator silently.
* **a failure is typed and an absence is typed.** A cell that could not be
  measured carries `ok=False` and the instrument's own reason; a metric the
  instrument cannot produce is listed in `unavailable` with a reason, never
  written as zero.
"""

from __future__ import annotations

import contextlib
import itertools
import json
import statistics
import subprocess
import sys
import threading
import time
from collections.abc import Callable
from dataclasses import dataclass, field
from pathlib import Path

from bench import instruments as inst
from bench import iperf, model, paths, topology
from bench.utils import pressure

HERE = Path(__file__).resolve().parent
RR_PROBE = HERE / "probes" / "rr.py"
SERIES_PROBE = HERE / "probes" / "series.py"
UDP_PROBE = HERE / "probes" / "udp.py"

#: The backend inside the client namespace. It announces every accepted peer
#: (the transparency evidence: on L3 the backend must see the *visitor*), and
#: echoes both protocols so one process serves every arm and every workload —
#: the same backend, by three addresses, is what makes the arms comparable.
#:
#: **One thread alternating `recv`/`sendall` deadlocks on a full-duplex bulk
#: echo**, and it did: both directions' socket buffers fill, so the peer stops
#: reading because it is writing and this loop stops reading because it is
#: writing, and the transfer stops a few megabytes in with every instrument on
#: the carrier reading clean — because the source of the bytes had simply
#: stopped delivering. A reader thread and a writer thread joined by a bounded
#: queue cannot do that: the queue is the backpressure, each direction has its
#: own thread, and a stall in one cannot park the other. The end of the stream
#: travels through the same queue, so the writer cannot finish ahead of the
#: bytes that preceded it.
ECHO_SRC = """
import queue, socket, sys, threading, time
from contextlib import suppress

port = int(sys.argv[1])
udp_port = int(sys.argv[2])

#: How much the writer may fall behind the reader before the reader parks. Deep
#: enough to keep a bulk echo streaming, shallow enough that a stalled writer
#: cannot let this process hold tens of megabytes per connection.
QUEUE_DEPTH = 64

#: A connection that carried more than this has its totals announced, so a
#: stalled transfer can be attributed to the backend rather than guessed at.
#: Small connections stay silent: at four thousand arrivals a second a line per
#: connection would make the log the load.
ANNOUNCE_OVER = 64 << 10

EOF = object()

#: A probe names itself in its first four bytes, so one backend can serve the
#: echo and this without a second port or a second service in every arm's
#: config: `HC01` is a visitor that will half-close its own direction. The peek
#: is non-destructive, so a plain visitor's bytes are untouched and the echo path
#: is the one every other scenario already measured.
HALF_CLOSE = b"HC01"
#: How much the backend still owes a visitor after that visitor said it is done
#: sending. A tool that treats a half-close as a close delivers zero.
TAIL_BYTES = 65536


def peek_mode(conn):
    # The probe's magic if one is coming, else None, without consuming bytes.
    # A plain visitor may legitimately say nothing for a while (nothing in this
    # model does, but a backend must not depend on that), so the wait is bounded
    # and a timeout means "the echo".
    end = time.time() + 1.0
    head = b""
    while len(head) < 4:
        left = end - time.time()
        if left <= 0:
            return None
        conn.settimeout(left)
        try:
            more = conn.recv(4 - len(head), socket.MSG_PEEK)
        except (OSError, socket.timeout):
            return None
        if not more:
            return None
        head += more
    conn.settimeout(None)
    return head


def take(conn, count):
    # Consume exactly `count` bytes; the peek above promised they are there.
    got = 0
    while got < count:
        more = conn.recv(count - got)
        if not more:
            return False
        got += len(more)
    return True


def serve_half_close(conn):
    # Read until the visitor half-closes, *then* answer. That is the whole
    # cell: the answer is only owed after the visitor has said it will send
    # nothing more, so a tool that forwards a half-close as a close loses it and
    # one that half-closes the pair delivers it.
    while True:
        data = conn.recv(65536)
        if not data:
            break
    pattern = bytes(range(256)) * (TAIL_BYTES // 256)
    try:
        conn.sendall(pattern)
    except OSError:
        sys.stdout.write(f"HALFCLOSE WROTE 0\\n")
        sys.stdout.flush()
        return
    sys.stdout.write(f"HALFCLOSE WROTE {len(pattern)}\\n")
    sys.stdout.flush()


def udp_echo():
    srv = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    srv.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    # The sink must not be the loss: a blast's drops have to be the path's.
    srv.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 4 << 20)
    srv.setsockopt(socket.SOL_SOCKET, socket.SO_SNDBUF, 4 << 20)
    srv.bind(("0.0.0.0", udp_port))
    while True:
        data, addr = srv.recvfrom(65535)
        srv.sendto(data, addr)


threading.Thread(target=udp_echo, daemon=True).start()


def serve(conn, addr):
    sys.stdout.write(f"PEER {addr[0]}:{addr[1]}\\n")
    sys.stdout.flush()
    mode = peek_mode(conn)
    if mode == HALF_CLOSE and take(conn, 4):
        serve_half_close(conn)
        with suppress(OSError):
            conn.close()
        return
    q = queue.Queue(maxsize=QUEUE_DEPTH)
    done = threading.Event()
    taken = [0]
    given = [0]

    def read_direction():
        try:
            while True:
                data = conn.recv(65536)
                if not data:
                    return
                taken[0] += len(data)
                while not done.is_set():
                    try:
                        q.put(data, timeout=0.2)
                        break
                    except queue.Full:
                        continue
                if done.is_set():
                    return
        except OSError:
            pass
        finally:
            # The end rides the queue, so it cannot overtake the data.
            while not done.is_set():
                try:
                    q.put(EOF, timeout=0.2)
                    return
                except queue.Full:
                    continue

    def write_direction():
        while True:
            item = q.get()
            if item is EOF:
                return
            try:
                conn.sendall(item)
                given[0] += len(item)
            except OSError:
                done.set()
                # Unblock the reader: it may be parked in recv on a peer that
                # is already gone, and a leaked thread per dead visitor would
                # eventually be the load this process cannot carry.
                with suppress(OSError):
                    conn.shutdown(socket.SHUT_RD)
                return

    reader = threading.Thread(target=read_direction, daemon=True)
    writer = threading.Thread(target=write_direction, daemon=True)
    reader.start()
    writer.start()
    reader.join()
    writer.join()
    done.set()
    with suppress(OSError):
        conn.close()
    if taken[0] > ANNOUNCE_OVER or given[0] > ANNOUNCE_OVER:
        # Never starts with `PEER `: that prefix is the transparency evidence
        # and nothing else may be mistaken for it.
        sys.stdout.write(f"ECHO DONE read={taken[0]} wrote={given[0]}\\n")
        sys.stdout.flush()


srv = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
srv.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
# 0.0.0.0 because the three arms reach this one process by three addresses.
srv.bind(("0.0.0.0", port))
srv.listen(128)
print(f"ECHO READY {port}", flush=True)
while True:
    conn, addr = srv.accept()
    threading.Thread(target=serve, args=(conn, addr), daemon=True).start()
"""


#: The visitor-side probe the half-close cell drives. It runs inside the visitor
#: namespace, so its traffic crosses the same shaped path every other cell's
#: does, and it prints one JSON line: the runner owns the verdict, the probe owns
#: only what the sockets did.
PROBE_SRC = """
import json, socket, sys, time

mode, host, port = sys.argv[1], sys.argv[2], int(sys.argv[3])


def dial(timeout):
    sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    sock.settimeout(timeout)
    sock.connect((host, port))
    return sock


def close_quietly(sock):
    try:
        sock.close()
    except OSError:
        pass


def half_close(reps, send_bytes, tail_bytes):
    out = []
    for _ in range(reps):
        started = time.time()
        row = {"got": 0, "ms": 0.0, "err": ""}
        try:
            sock = dial(10.0)
            sock.sendall(b"HC01")
            sock.sendall(b"x" * send_bytes)
            sock.shutdown(socket.SHUT_WR)
            got = 0
            while got < tail_bytes:
                more = sock.recv(65536)
                if not more:
                    break
                got += len(more)
            close_quietly(sock)
            row["got"] = got
        except OSError as exc:
            row["err"] = str(exc)
        row["ms"] = round((time.time() - started) * 1000.0, 2)
        out.append(row)
    return out


rows = half_close(int(sys.argv[4]), int(sys.argv[5]), int(sys.argv[6]))
print(json.dumps({"mode": mode, "reps": rows}))
"""


#: The iperf3 client's own bound: the soak model's formula, so a shared
#: instrument cannot time out on one model and not the other.
def iperf_timeout(secs: float) -> float:
    return max(secs * 2.0 + 6.0, secs + 20.0)


@dataclass
class Cell:
    """One measured thing: its metrics, its evidence, and what is missing."""

    cell: str
    ok: bool
    metrics: dict = field(default_factory=dict)
    #: metric id -> {"reason": ...}: a typed absence, never a zero.
    unavailable: dict = field(default_factory=dict)
    evidence: dict = field(default_factory=dict)
    reason: str = ""

    def absent(self, metric: str, reason: str) -> None:
        """Record that this metric could not be measured, and why."""
        self.unavailable[metric] = {"reason": reason}


@dataclass
class Spot:
    """Where one cell was measured: its context, its counter window, its cell."""

    ctx: Ctx
    window: dict
    cell: str


@dataclass(frozen=True)
class Span:
    """The seconds a stage was measured over, and what it was asked to offer.

    Its own value rather than four parameters: the window's start, its length
    and the cadences the probes were told to keep travel together, and a stage
    metric that is computed from a window without knowing which window it was
    is the mistake that made a ninety-second median look like a property of the
    carrier.
    """

    since: float
    seconds: float
    params: dict
    #: The daemons' own logs for this stage, when a metric is read out of them rather
    #: than out of a probe: the per-lane window lines are the only place a carrier's
    #: duplicate share exists, and a window is what makes a line belong to this stage.
    lane_logs: tuple = ()


#: The running arm's pid map, supplied by the runner.
PidsOf = Callable[[], dict[str, int]]
#: The backend's peers announced since the previous cell, or no reader.
PeersOf = Callable[[], list[str]] | None
#: Stop and restart the arm, returning (seconds to answer, failure reason).
RestartArm = Callable[[], tuple[float | None, str]] | None


@dataclass
class Ctx:
    """Everything a workload needs, so no workload takes a long argument list."""

    topo: topology.Topology
    pids_of: PidsOf
    work: Path
    arm: model.Arm
    probe_startup_s: float = 0.0
    #: The backend's announced peers, read after each cell: on an L3 arm the
    #: backend must see the *visitor*, and on L4 the client. It is the
    #: transparency evidence, recorded beside the numbers rather than assumed.
    peers_of: PeersOf = None
    #: The campaign's condition and the leg it is imposed on: a staged scenario
    #: changes conditions *within* a run and must put this one back.
    leg: str = "visitor"
    condition: model.Condition | None = None
    #: Restart the arm's daemons and return the seconds until the service
    #: answers — the reconnect scenario's instrument (the runner owns the
    #: processes, the workload owns the measurement).
    restart_arm: RestartArm = None


class Backend:
    """The one echoing backend, inside the client namespace."""

    def __init__(self, topo: topology.Topology, work: Path):
        self.topo, self.work = topo, work
        self.log = work / "backend.log"
        self.proc: subprocess.Popen | None = None

    def start(self) -> None:
        argv = self.topo.ns_argv(
            topology.CLI_NS,
            [
                sys.executable,
                "-c",
                ECHO_SRC,
                str(topology.ECHO_PORT),
                str(topology.UDP_PORT),
            ],
        )
        with self.log.open("ab") as fh:
            self.proc = subprocess.Popen(argv, stdout=fh, stderr=fh)

    def wait_ready(self, timeout: float = 20.0) -> bool:
        end = time.time() + timeout
        while time.time() < end:
            with contextlib.suppress(OSError):
                if "ECHO READY" in self.log.read_text(errors="replace"):
                    return True
            if self.proc is not None and self.proc.poll() is not None:
                return False
            time.sleep(0.1)
        return False

    def peers(self) -> list:
        """Every `PEER ip:port` the backend announced so far."""
        with contextlib.suppress(OSError):
            return [
                ln.split(" ", 1)[1].strip()
                for ln in self.log.read_text(errors="replace").splitlines()
                if ln.startswith("PEER ")
            ]
        return []

    def stop(self) -> None:
        if self.proc is None:
            return
        with contextlib.suppress(OSError):
            self.proc.kill()
        with contextlib.suppress(Exception):
            self.proc.wait(timeout=5)


@contextlib.contextmanager
def iperf_sink(ctx: Ctx, tag: str, port: int):
    """A one-off iperf3 server inside the client namespace.

    It serves its whole lifetime rather than one test, because a readiness probe
    has to be able to reach the tool's port without consuming the sample: with
    `-1` a single probe connection made every iperf3 client fail with `control
    socket has closed unexpectedly` (measured: 0 of 14 samples). The sink is
    killed after every sample either way, so a wedged one cannot outlive it. The
    bind is the arm's `backend_bind`, which is not cosmetic — an iperf3 UDP server
    left on the wildcard learns the visitor as its peer, `connect()`s outbound
    and then answers nothing addressed to the owned address (measured: the run
    ends on an ICMP port-unreachable with `OutDatagrams 1 / NoPorts 1`).
    """
    log = ctx.work / f"iperf3-server-{ctx.arm.id}-{tag}.log"
    with log.open("ab") as fh:
        proc = subprocess.Popen(
            ctx.topo.ns_argv(
                topology.CLI_NS,
                [
                    # Line-buffered, or its banner and its errors stay in a
                    # block buffer and the log is empty exactly when a failure
                    # is being diagnosed.
                    "stdbuf",
                    "-oL",
                    "iperf3",
                    "-s",
                    "-B",
                    ctx.arm.backend_bind,
                    "-p",
                    str(port),
                ],
            ),
            stdout=fh,
            stderr=fh,
        )
    try:
        yield Sink(proc, log, port)
    finally:
        with contextlib.suppress(OSError):
            proc.kill()
        with contextlib.suppress(Exception):
            proc.wait(timeout=5)
        time.sleep(0.2)


#: What the boundary probe prints: an outcome and a duration.
PROBE_FIELDS = 2


def echo_round_trip(ctx: Ctx, timeout_s: float = 3.0) -> dict:
    """One visitor's whole life through the tool, asked at a stage boundary.

    A stage's carrier counters can read clean while its bulk transfer carries nothing,
    so "was the tool serving anyone now" has to be asked from outside it: connect to
    the **echo** service, send a byte, read it back, close. Cheap, harmless, and it
    separates "the tool stopped forwarding" from "this stage's iperf client never got
    going" — two failures a summary cannot tell apart.
    """
    host, port = ctx.arm.dial_host, topology.ECHO_PORT
    script = (
        "import socket,time\n"
        "t=time.time()\n"
        "try:\n"
        f"    s=socket.create_connection(('{host}', {port}), {timeout_s})\n"
        "    s.sendall(b'x')\n"
        "    print('ok' if s.recv(1) else 'eof', round((time.time()-t)*1000, 2))\n"
        "except Exception as e:\n"
        "    print('fail', type(e).__name__, round((time.time()-t)*1000, 2))\n"
    )
    done = ctx.topo.ns_run(
        topology.VIS_NS, ["python3", "-c", script], timeout=timeout_s + 5, check=False
    )
    parts = (done.stdout or "").split()
    # The probe prints exactly `<outcome> <milliseconds>`; anything else is no answer.
    if len(parts) == PROBE_FIELDS:
        return {"outcome": parts[0], "ms": float(parts[-1])}
    return {"outcome": "no-answer", "ms": None}


def reap_iperf(ctx: Ctx) -> None:
    """Kill anything still running `iperf3` on either side of the path.

    Both the sink's namespace and the client's: a leftover from the previous stage
    either holds the port or reconnects into the fresh sink, and either way this
    stage's measurements are lost to a process nobody is measuring.
    """
    for ns in (topology.CLI_NS, topology.VIS_NS):
        ctx.topo.ns_run(ns, ["pkill", "-9", "-x", "iperf3"], check=False)


def wait_dial_port(ctx: Ctx, port: int, timeout: float = 30.0) -> bool:
    """Is the port this workload is about to dial actually open yet?

    The run's readiness step probes the arm's declared endpoint, which is the
    **echo** port — and an arm exposes several services, registered one after
    another, so the echo port can be up while the iperf one is still joining. A
    sample that dials the later port then gets a reset in twenty milliseconds
    from a tool that is a hair from ready (measured: one sample of fourteen, with
    the backend listening and never accepting).

    The model's own rule is that an arm is ready when the workload's first packet
    would succeed, so the probe belongs on the port the workload dials — which is
    only safe because the sink now serves more than one connection.
    """
    return ctx.topo.wait_target(ctx.arm.dial_host, port, timeout=timeout)


@dataclass
class Sink:
    """One iperf3 server the harness started, and its own account of itself."""

    proc: subprocess.Popen
    log: Path
    port: int

    def ready(self, timeout: float = 15.0) -> bool:
        """Is this sink both alive and listening?

        `wait_listener` alone asks the kernel whether *something* listens on the
        port; a sink that exited at startup leaves it free, and a sample taken
        against it reports `Connection refused` from the visitor, which reads as
        a failure of the tool under test. Asking whether our own process is
        still running closes that hole.

        The sink's *log* is deliberately not part of this: iperf3's stdout is
        block-buffered when it is a file, so a healthy sink writes nothing until
        enough output accumulates, and a zero-byte log says nothing about
        whether it started. That misreading cost a whole A/B run — every sample
        reported "never started" while the sinks were fine. The sink is started
        under `stdbuf -oL` so its log *is* readable when a run is being diagnosed.
        """
        end = time.time() + timeout
        while time.time() < end:
            if self.proc.poll() is not None:
                return False
            if wait_listener(self.port, timeout=0.2):
                return True
            time.sleep(0.02)
        return False


def wait_listener(port: int, timeout: float = 15.0) -> bool:
    """Is the backend listening inside the client namespace?

    Always the *TCP* listener, even for a UDP test: iperf3's server opens its
    TCP control socket at startup and the datagram socket only when a test
    begins, so waiting on a UDP socket waits for something that does not exist
    yet - measured, as a ladder that reported "the UDP sink never listened" on
    every arm while the sink was there.
    """
    end = time.time() + timeout
    while time.time() < end:
        r = topology.run(
            topology.Topology.ns_argv(
                topology.CLI_NS, ["ss", "-Htln", f"sport = :{port}"]
            ),
            check=False,
        )
        if r.stdout.strip():
            return True
        time.sleep(0.1)
    return False


@contextlib.contextmanager
def measured(ctx: Ctx, port: int, kind: str = "tcp"):
    """Counters around exactly one workload: the window every ratio is over."""
    before = inst.snapshot(ctx.topo, ctx.pids_of())
    with (
        inst.ProcWatch(ctx.pids_of) as proc,
        inst.SocketWatch(ctx.topo, port, kind) as sock,
    ):
        window: dict = {"started": time.time()}
        try:
            yield window
        finally:
            after = inst.snapshot(ctx.topo, ctx.pids_of())
            window["sample"] = inst.delta(before, after)
            window["peaks"] = dict(proc.peak)
            window["sockets"] = dict(sock.peak)
            window["socket_polls"] = sock.polls
            window["socket_error"] = sock.error


def _evidence(ctx: Ctx, window: dict, extra: dict | None = None) -> dict:
    """The counters and commands a reader needs to audit one cell."""
    sample = window.get("sample", {})
    wire = sample.get("wire", {})
    peaks = window.get("peaks", {})
    sockets = window.get("sockets", {})
    out = {
        "dial_host": ctx.arm.dial_host,
        "backend_bind": ctx.arm.backend_bind,
        "arm_kind": ctx.arm.kind,
        "arm_data_carrier": ctx.arm.data_carrier,
        "window_s": sample.get("elapsed_s"),
        "cpu_s": sample.get("cpu_s"),
        "cpu_s_total": sample.get("cpu_s_total"),
        # The split, because the sum cannot say what to fix: kernel time is
        # syscalls and boundary copies, user time is copies and locks.
        "cpu_user_s": sample.get("cpu_user_s"),
        "cpu_sys_s": sample.get("cpu_sys_s"),
        "syscalls": sample.get("syscalls"),
        "wire": {
            key: wire.get(key)
            for key in (
                topology.VISITOR_IFACE,
                f"{topology.SRV_NS}/v-srv",
                topology.TUNNEL_IFACE,
            )
        },
        "drops": sample.get("drops"),
        # The shaper's own reading, kept beside the devices' drops rather than
        # folded into them: `drops` says *how much* an interface shed, this says
        # whether the queue it shed from was the binding constraint (a standing
        # backlog at the limit) or merely passing a burst.
        "qdisc": sample.get("qdisc"),
        "tcp": sample.get("tcp"),
        "peaks": peaks,
        "sockets": sockets,
        "socket_polls": window.get("socket_polls"),
        "socket_error": window.get("socket_error") or None,
        "probe_startup_s": ctx.probe_startup_s,
    }
    if extra:
        out |= extra
    peers_of = ctx.peers_of
    if peers_of is not None:
        out["backend_peers"] = sorted(set(peers_of()))
    return out


#: The metrics that describe the *tool's* processes. The control arm has none,
#: so they are recorded as unavailable with a reason rather than as zero - a
#: zero would read as "free", which is the one thing the control cannot be.
TOOL_ONLY_METRICS = (
    "cpu_s_per_gbit",
    "cpu_cores",
    "bytes_per_syscall",
    "syscalls_per_s",
    "rss_peak_mib",
    "fds_peak",
    "threads_peak",
    "service_sockets_peak",
)

#: The metrics that describe **device** I/O — the L3 path's shape. Only an arm
#: that moves its payload through a character device can produce them:
#: `/proc/<pid>/io` accounts file and pipe traffic, not socket payload
#: (measured: 200 MB through a socketpair moves `rchar` by 105 KB, the same
#: bytes through a pipe by 209 MB), so for a forwarding arm the reading would
#: describe the runtime's plumbing rather than the path. Reported as a typed
#: absence instead, never as a number.
DEVICE_IO_METRICS = ("bytes_per_syscall", "syscalls_per_s")


def _counter_cell(spot: Spot, metrics: dict, extra: dict | None = None) -> Cell:
    merged = dict(metrics)
    window = spot.window
    merged |= inst.counter_metrics(
        window["sample"], window.get("peaks", {}), device_io=spot.ctx.arm.uses_device_io
    )
    if window.get("sockets"):
        merged["service_sockets_peak"] = window["sockets"].get("server")
    unavailable: dict = {}
    if not spot.ctx.arm.is_tool:
        reason = "the control arm runs no tool processes"
        for metric in TOOL_ONLY_METRICS:
            merged.pop(metric, None)
            unavailable[metric] = {"reason": reason}
    elif not spot.ctx.arm.uses_device_io:
        reason = (
            "this arm's payload never crosses a device, and `/proc/<pid>/io` "
            "does not account socket payload"
        )
        for metric in DEVICE_IO_METRICS:
            merged.pop(metric, None)
            unavailable[metric] = {"reason": reason}
    return Cell(
        cell=spot.cell,
        ok=True,
        metrics=merged,
        unavailable=unavailable,
        evidence=_evidence(spot.ctx, window, extra),
    )


def _dial(ctx: Ctx, params: dict) -> iperf.IperfDial:
    return iperf.IperfDial(
        params["port"],
        host=ctx.arm.dial_host,
        argv_prefix=("ip", "netns", "exec", topology.VIS_NS),
        omit=params.get("omit", 2),
        udp=params.get("udp", False),
        bitrate=params.get("bitrate", ""),
        length=params.get("size", 0) if params.get("udp") else 0,
    )


def _iperf_cell(
    spot: Spot, result: dict, metrics: dict, lenient: bool = False, streams: int = 0
) -> Cell:
    """One bulk measurement's cell.

    `lenient` is for a **staged** cell, where the bulk spine is one of several
    measurements the same stage carried. A dead `iperf3` there must not delete
    the arrivals that were measured beside it: the failure becomes a typed
    absence on `throughput_gbps`, the stage stays readable, and the runner
    retries the stage for the number it lost. A standalone bulk scenario keeps
    the strict shape, because there the bulk measurement *is* the cell.
    """
    if result.get("ok") is False:
        reason = result.get("reason", "unknown iperf3 failure")
        if not lenient:
            extra = {"cmd": result.get("artifact"), "exit": result.get("exit")}
            return Cell(
                cell=spot.cell,
                ok=False,
                reason=reason,
                evidence=_evidence(spot.ctx, spot.window, extra),
            )
        built = _counter_cell(
            spot,
            metrics,
            {"artifact": result.get("artifact"), "exit": result.get("exit")},
        )
        built.evidence["iperf_failure"] = reason[:200]
        return built
    if not result:
        # No bulk spine at all (`streams: 0`): the throughput metric is a typed
        # absence rather than a zero, because a run that carried nothing must
        # not read as one that carried nothing *well*.
        return Cell(
            cell=spot.cell,
            ok=True,
            metrics=metrics,
            unavailable={"throughput_gbps": {"reason": "no bulk spine: streams = 0"}},
            evidence=_evidence(spot.ctx, spot.window, {}),
        )
    if result.get("bytes_sent") == 0:
        # A standalone bulk run that dialed a stream and moved no byte is a
        # **failure**, not a zero — the same rule `_reject_empty_stage` applies to
        # a staged cell, and for the same reason: a reader cannot tell "0 Gbit/s"
        # from "this path was never measured". Measured 2026-11-11: two arms of
        # one round both reported zero bytes sent *and* zero received, the sink's
        # own log agreeing, while the same binary carried 0.06 to 0.09 Gbit/s in the
        # neighbouring rounds. Averaged in as zeros, that round read as a carrier
        # stall; classified, it reads as what it is (`HANDOFF-archive.md` §4.287).
        reason = "the client sent no bytes: the sample measured an idle path"
        if not lenient:
            return Cell(
                cell=spot.cell,
                ok=False,
                reason=reason,
                evidence=_evidence(
                    spot.ctx,
                    spot.window,
                    {"artifact": result.get("artifact"), "exit": result.get("exit")},
                ),
            )
        built = _counter_cell(spot, metrics, {"artifact": result.get("artifact")})
        built.evidence["iperf_failure"] = reason
        return built
    extra = {
        "bytes_sent": result.get("bytes_sent"),
        "bytes_received": result.get("bytes_received"),
        "sender_accounting_degenerate": result.get("sender_accounting_degenerate"),
        "receiver_window_s": result.get("receiver_window_s"),
        "retransmits_iperf": result.get("retransmits"),
        "per_stream_gbps": result.get("per_stream_gbps"),
        "udp": result.get("udp"),
        "artifact": result.get("artifact"),
    }
    built = _counter_cell(spot, metrics, extra)
    built.evidence["iperf_wall_s"] = result.get("wall_s")
    # **A stage that asked for bulk and carried none is a failure, not a fast
    # stage** (see `_reject_empty_stage`). Here rather than at the call site so the
    # cell that knows how many streams were dialed is the cell that fails.
    _reject_empty_stage(built, streams, metrics)
    return built


def run_bulk(ctx: Ctx, params: dict) -> list:
    """`-P streams` iperf3 TCP through the arm, one cell."""
    port = topology.IPERF_PORT
    tag = f"P{params['streams']}"
    with (
        measured(ctx, topology.ECHO_PORT) as window,
        iperf_sink(ctx, tag, port) as sink,
    ):
        if not sink.ready():
            return [Cell("", False, reason="the iperf3 sink never started")]
        if not wait_dial_port(ctx, port):
            return [Cell("", False, reason="the tool never listened on the iperf port")]
        result = iperf.iperf_result(
            _dial(ctx, {**params, "port": port}),
            params["streams"],
            params["secs"],
            iperf_timeout(params["secs"]),
            ctx.work / "iperf-raw" / f"{ctx.arm.id}-{tag}",
        )
    metrics = {"throughput_gbps": result.get("gbps_received_own_window")}
    return [_iperf_cell(Spot(ctx, window, tag), result, metrics)]


def run_two_wave(ctx: Ctx, params: dict) -> list:
    """Two bulk waves in one session: a warm one, a settle, then the measured one.

    The carrier policy reads a service's class from what its channels carried, and a
    running stream is never moved. So its effect is **only** on streams that open after
    the class is known — and every other bulk scenario opens its streams in the first
    second, which is why `cost` shows the pool converging onto tunnels that stay empty
    (`HANDOFF.md` §4 E). This scenario makes the effect measurable: one warm stream
    teaches the class, `settle_secs` gives the pool its maintenance ticks to dial and
    trim, and the second wave's streams are the ones the policy can place.

    Both waves are cells, so the report shows the warm one beside the measured one and a
    reader can see whether the second wave is faster *because* of the decision rather
    than because of a warm cache somewhere else.
    """
    port = topology.IPERF_PORT
    cells = []
    waves = (
        ("warm", params["warm_streams"], params["warm_secs"]),
        ("measured", params["streams"], params["secs"]),
    )
    with iperf_sink(ctx, f"two-wave-{params['streams']}", port) as sink:
        if not sink.ready():
            return [Cell("", False, reason="the iperf3 sink never started")]
        if not wait_dial_port(ctx, port):
            return [Cell("", False, reason="the tool never listened on the iperf port")]
        for index, (name, streams, secs) in enumerate(waves):
            if index:
                time.sleep(float(params["settle_secs"]))
            with measured(ctx, topology.ECHO_PORT) as window:
                result = iperf.iperf_result(
                    _dial(ctx, {**params, "port": port}),
                    streams,
                    secs,
                    iperf_timeout(secs),
                    ctx.work / "iperf-raw" / f"{ctx.arm.id}-{name}",
                )
            metrics = {"throughput_gbps": result.get("gbps_received_own_window")}
            cells.append(
                _iperf_cell(Spot(ctx, window, name), result, metrics, streams=streams)
            )
    return cells


def _run_probe(ctx: Ctx, args: list, timeout: float) -> dict:
    """Run the visitor-side probe inside the visitor namespace, read its line."""
    argv = ctx.topo.ns_argv(
        topology.VIS_NS, [sys.executable, "-c", PROBE_SRC, *[str(a) for a in args]]
    )
    done = subprocess.run(
        argv, capture_output=True, text=True, timeout=timeout, check=False
    )
    lines = (done.stdout or "").strip().splitlines()
    if not lines:
        detail = (done.stderr or "").strip().splitlines()
        tail = detail[-1] if detail else f"exit {done.returncode} with no output"
        raise RuntimeError(tail[:200])
    try:
        return json.loads(lines[-1])
    except ValueError as exc:
        raise RuntimeError(
            f"the probe's last line was not JSON: {lines[-1][:120]}"
        ) from exc


def run_half_close(ctx: Ctx, params: dict) -> list:
    """Does the answer a visitor is owed *after* it half-closed still arrive?

    A visitor may send its request, shut its own direction and still expect the
    rest of the answer: `curl --data-binary @-` against a streaming endpoint, a
    shell pipeline into the service, any client that cannot know how much it is
    owed. That is a shape no latency or throughput cell can fail — the transfer
    is never slow, it is *cut* — and a proxy that forwards a half-close as a
    close returns a truncated response with no error anywhere.

    The backend owes the visitor `tail_bytes` only after its read direction ends
    (`HALF_CLOSE` in `ECHO_SRC`), so the metric is exactly the bytes a tool let
    through a half-closed pair. The control arm has no tool in the path and
    therefore states what the cell can read.
    """
    port = topology.ECHO_PORT
    if not wait_dial_port(ctx, port):
        return [Cell("", False, reason="the tool never listened on the echo port")]
    reps = int(params["reps"])
    send_bytes = int(params["send_bytes"])
    tail_bytes = int(params["tail_bytes"])
    with measured(ctx, port) as window:
        try:
            out = _run_probe(
                ctx,
                ["half-close", ctx.arm.dial_host, port, reps, send_bytes, tail_bytes],
                timeout=20.0 + 15.0 * reps,
            )
        except (OSError, subprocess.SubprocessError, RuntimeError) as exc:
            return [Cell("", False, reason=f"the probe could not run: {exc}")]
    rows = out.get("reps") or []
    if not rows:
        return [Cell("", False, reason="the probe produced no rep")]
    got = [int(row.get("got", 0)) for row in rows]
    if all(row.get("err") for row in rows):
        # **Every rep failed to run, so there is no half-close reading.** A dial
        # that timed out leaves `got: 0` — the exact value a *truncating tool*
        # produces, in the one cell that exists to detect truncation. The
        # per-rep `err` was copied into evidence and otherwise ignored, so a
        # harness failure read as "the tool delivered nothing".
        return [
            Cell(
                "",
                False,
                reason=(
                    f"no rep completed ({len(rows)} tried): "
                    f"{next(row['err'] for row in rows)[:120]}"
                ),
            )
        ]
    return [
        Cell(
            "",
            ok=True,
            metrics={"half_close_bytes": int(statistics.median(got))},
            evidence=_evidence(
                ctx,
                window,
                {
                    "reps": rows,
                    "send_bytes": send_bytes,
                    "tail_bytes": tail_bytes,
                    "delivered_reps": sum(1 for value in got if value > 0),
                },
            ),
        )
    ]


def run_bulk_pair(ctx: Ctx, params: dict) -> list:
    """Two single-stream bulk runs at once, one per service (or L3 claim).

    This separates "the architecture costs this much per packet" from "one
    forwarding unit carries this much": if two services together carry twice
    what one carries, the ceiling is per unit and parallelism is the lever; if
    they do not, it is the host's per-packet cost and no shape of the
    configuration moves it.
    """
    ports = (topology.IPERF_PORT, topology.IPERF2_PORT)
    results: list = [None, None]
    with measured(ctx, topology.ECHO_PORT) as window:
        sinks = [iperf_sink(ctx, f"pair-{p}", p) for p in ports]
        try:
            started = [m.__enter__() for m in sinks]
            if not all(sink.ready() for sink in started):
                return [Cell("", False, reason="an iperf3 sink never started")]
            if not all(wait_dial_port(ctx, p) for p in ports):
                return [
                    Cell("", False, reason="the tool never listened on a pair port")
                ]

            def worker(index: int, port: int) -> None:
                results[index] = iperf.iperf_result(
                    _dial(ctx, {**params, "port": port}),
                    params["streams"],
                    params["secs"],
                    iperf_timeout(params["secs"]),
                    ctx.work / "iperf-raw" / f"{ctx.arm.id}-pair-{port}",
                )

            threads = [
                threading.Thread(target=worker, args=(i, p))
                for i, p in enumerate(ports)
            ]
            for t in threads:
                t.start()
            for t in threads:
                t.join()
        finally:
            for m in sinks:
                m.__exit__(None, None, None)
    ok = all(r and r.get("ok") for r in results)
    per_run = [
        {
            "port": port,
            "gbps": (r or {}).get("gbps_received_own_window"),
            "ok": bool(r and r.get("ok")),
            "reason": (r or {}).get("reason"),
        }
        for port, r in zip(ports, results, strict=True)
    ]
    total = sum(r["gbps"] or 0 for r in per_run)
    cell = _counter_cell(
        Spot(ctx, window, "pair"),
        {"throughput_gbps": round(total, 4) if ok else None},
        {"runs": per_run},
    )
    cell.ok = ok
    if not ok:
        cell.reason = "; ".join(
            f"port {r['port']}: {r['reason']}" for r in per_run if not r["ok"]
        )
    return [cell]


def _probe_cell(spot: Spot, result: dict, metrics: dict, log: Path) -> Cell:
    built = _counter_cell(spot, metrics, {"probe_log": str(log)})
    raw = ("latencies_us", "rtt_us", "gaps_us")
    built.evidence["probe"] = {k: v for k, v in result.items() if k not in raw}
    return built


def run_rr(ctx: Ctx, params: dict) -> list:
    """Strict request/response round trips from the visitor namespace."""
    scale = params["connections"] * params["requests"]
    log = ctx.work / f"rr-{ctx.arm.id}-c{params['connections']}.log"
    argv = ctx.topo.ns_argv(
        topology.VIS_NS,
        [
            sys.executable,
            str(RR_PROBE),
            "--target",
            f"{ctx.arm.dial_host}:{topology.ECHO_PORT}",
            "--connections",
            str(params["connections"]),
            "--requests",
            str(params["requests"]),
            "--size",
            str(params["size"]),
            "--max-s",
            str(params.get("max_s", 0)),
            *(["--fresh"] if params.get("fresh") else []),
        ],
    )
    with measured(ctx, topology.ECHO_PORT) as window:
        result, rc, wall = _spawn_probe(argv, log, timeout=300)
    cell = f"c{params['connections']}"
    if not result:
        return [Cell(cell, False, reason=f"the probe produced no result (exit {rc})")]
    # A round that ran out of visitor ports is not a reading of the tool: the
    # probe backs off 50 ms per refused connect, so `wall_s` grows by the wait
    # and `rate_per_s` falls by however much of the round starved. It happened on
    # the A/A twin as readily as on the arm under test, which is what made it look
    # like an intermittent 16x collapse instead of an instrument limit. The
    # namespace's own settings now prevent it (`Topology.up` sets
    # `tcp_tw_reuse` and widens the port range); this guard is what stops a
    # starved round being read as a slow tool if it ever happens again.
    connect_errors = result.get("connect_errors", 0)
    attempts = result.get("ok", 0) + result.get("failed", 0) + connect_errors
    if attempts and connect_errors * 20 > attempts:
        return [
            Cell(
                cell,
                False,
                reason=(
                    f"the visitor ran out of ephemeral ports: {connect_errors} of "
                    f"{attempts} connects were refused, so this round measured the "
                    "probe's backoff rather than the tool"
                ),
            )
        ]
    ok = result.get("ok", 0)
    if not ok:
        # **Zero round trips is not a rate.** The probe exits 2 with "RR FAILED:
        # the path carried no round trip at all", and the sample used to flow on
        # as `rate_per_s: 0.0, rtt_*: null, ok=True` — a fabricated reading, and
        # one that hid the probe's own verdict from the retry path. The staged
        # path already guards this (`_stage_absences`).
        return [
            Cell(
                cell,
                False,
                reason=f"the probe carried no round trip at all (exit {rc})",
            )
        ]
    metrics = {
        "rate_per_s": round(ok / result["wall_s"], 1) if result.get("wall_s") else None,
        "rtt_samples": len(result.get("latencies_us", [])),
        "rtt_p50_ms": _ms(inst.pct(result.get("latencies_us", []), 0.50)),
        "rtt_p99_ms": _ms(inst.pct(result.get("latencies_us", []), 0.99)),
        "rtt_max_ms": (
            _ms(max(result["latencies_us"])) if result.get("latencies_us") else None
        ),
        "setup_p50_ms": _ms(inst.pct(result.get("setup_us", []), 0.50)),
    }
    built = _probe_cell(Spot(ctx, window, cell), result, metrics, log)
    built.evidence["probe_wall_s"] = round(wall, 4)
    if result.get("stopped_early"):
        # Not a failure: the reading is over the window the probe did measure,
        # and the sample count says how much of the workload it covers.
        built.evidence["probe_stopped_early"] = True
    if result.get("mismatched"):
        built.ok = False
        built.reason = (
            f"{result['mismatched']} of {ok} replies did not match what was sent"
        )
    elif ok < scale:
        # A partial run is a reading, not a failure: the loss is in `failed`.
        built.evidence["expected_round_trips"] = scale
    return [built]


def run_udp(ctx: Ctx, params: dict) -> list:
    """One paced or blast datagram arm from the visitor namespace."""
    rate = params.get("datagrams_per_s", 0.0)
    log = ctx.work / f"udp-{ctx.arm.id}-{params['datagrams']}.log"
    argv = ctx.topo.ns_argv(
        topology.VIS_NS,
        [
            sys.executable,
            str(UDP_PROBE),
            "--target",
            f"{ctx.arm.dial_host}:{topology.UDP_PORT}",
            "--datagrams",
            str(params["datagrams"]),
            "--size",
            str(params["size"]),
            "--rate",
            str(rate),
            "--max-s",
            str(params.get("max_s", 0)),
        ],
    )
    with measured(ctx, topology.UDP_PORT, kind="udp") as window:
        result, rc, wall = _spawn_probe(argv, log, timeout=300)
    cell = "blast" if not rate else f"{rate:g}/s"
    if not result:
        return [Cell(cell, False, reason=f"the probe produced no result (exit {rc})")]
    sent, received = result.get("sent", 0), result.get("received", 0)
    if result.get("error"):
        # **The probe's own failure is not a datagram reading.** It prints
        # `{"error": ...}` and exits 1 when its sockets cannot work at all, and
        # the sample used to be built from that dict: `sent` absent, so
        # `udp_loss_pct` was absent but `udp_recv_mbit` was `0.0` and `ok` was
        # true — an unreachable probe published as a path that received nothing.
        return [
            Cell(
                cell,
                False,
                reason=f"the probe failed (exit {rc}): {result['error'][:140]}",
            )
        ]
    window_s = max(result.get("wall_s", 0.0), 1e-9)
    metrics = {
        "udp_loss_pct": (round(100.0 * (sent - received) / sent, 4) if sent else None),
        "udp_recv_mbit": round(received * params["size"] * 8 / window_s / 1e6, 2),
        "udp_gap_p99_ms": _ms(inst.pct(result.get("gaps_us", []), 0.99)),
        "udp_rtt_p99_ms": _ms(inst.pct(result.get("rtt_us", []), 0.99)),
        "rtt_samples": len(result.get("rtt_us", [])),
    }
    built = _probe_cell(Spot(ctx, window, cell), result, metrics, log)
    built.evidence["probe_wall_s"] = round(wall, 4)
    if result.get("stopped_early"):
        built.evidence["probe_stopped_early"] = True
    if result.get("mismatched"):
        built.ok = False
        built.reason = f"{result['mismatched']} replies did not match what was sent"
    return [built]


def run_udp_ladder(ctx: Ctx, params: dict) -> list:
    """One iperf3 UDP cell per offered rate: where a datagram path sheds.

    The sink has to be one that can absorb a gigabit — the python echo is not
    (it drops half of a 200k datagram/s blast on the control arm too, so its
    loss would be the probe's, not the path's) — and iperf3's datagram mode is
    that sink. Its accounting is the receiver's own, which is the side this
    model quotes rates from anyway.
    """
    cells: list = []
    for rate_mbit in params["rates_mbit"]:
        cell = f"{rate_mbit:g}M"
        with (
            measured(ctx, topology.IPERF_UDP_PORT, kind="udp") as window,
            iperf_sink(ctx, f"udp{rate_mbit:g}", topology.IPERF_UDP_PORT) as sink,
        ):
            if not sink.ready():
                # **The rates already measured are kept.** Returning here threw
                # away the cells this ladder had just measured, and the coverage
                # gate then reported rates that *were* measured as never
                # measured — a harness failure turned into missing evidence.
                cells.append(Cell(cell, False, reason="the UDP sink never started"))
                break
            result = iperf.iperf_result(
                iperf.IperfDial(
                    topology.IPERF_UDP_PORT,
                    host=ctx.arm.dial_host,
                    argv_prefix=("ip", "netns", "exec", topology.VIS_NS),
                    omit=params.get("omit", 0),
                    udp=True,
                    bitrate=f"{rate_mbit:g}M",
                    length=params["size"],
                ),
                1,
                params["secs"],
                iperf_timeout(params["secs"]),
                ctx.work / "iperf-raw" / f"{ctx.arm.id}-udp-{rate_mbit:g}M",
            )
        udp = (result or {}).get("udp") or {}
        metrics = {
            "udp_recv_mbit": (
                round((result.get("gbps_received_own_window") or 0) * 1000, 2)
                if result.get("ok")
                else None
            ),
            "udp_loss_pct": udp.get("lost_percent"),
        }
        built = _iperf_cell(Spot(ctx, window, cell), result, metrics)
        if built.ok:
            built.absent(
                "udp_gap_p99_ms",
                "the iperf3 sink reports jitter, not arrival gaps; the paced "
                "probe measures gaps",
            )
            built.absent(
                "udp_rtt_p99_ms",
                "the iperf3 sink echoes nothing, so the ladder has no round trip",
            )
        cells.append(built)
    return cells


def _ms(microseconds):
    return round(microseconds / 1000.0, 3) if microseconds is not None else None


def _distribution(values: list) -> dict | None:
    """A series' own shape — count, p50, p90, p99 and max — or `None`.

    **Evidence, not a metric.** The registry (`model.METRICS`) owns what a number
    means and what the gate judges; this is the distribution *behind* a declared
    metric, so a reader can see whether `churn_per_s` came with a tail instead of
    inferring one. It is `None` when the series produced nothing, never a zero
    dict: a stage that started no churn probe has no churn distribution at all.
    """
    if not values:
        return None
    return {
        "n": len(values),
        "p50": inst.pct(values, 0.50),
        "p90": inst.pct(values, 0.90),
        "p99": inst.pct(values, 0.99),
        "max": max(values),
    }


def _spawn_probe(argv: list, log: Path, timeout: float) -> tuple:
    """Run one probe process; return its JSON line, exit status and wall time."""
    t0 = time.perf_counter()
    with log.open("wb") as fh:
        proc = subprocess.Popen(argv, stdout=fh, stderr=fh)
        try:
            rc = proc.wait(timeout=timeout)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()
            rc = None
    wall = time.perf_counter() - t0
    result: dict = {}
    with contextlib.suppress(OSError, ValueError):
        for line in reversed(log.read_text(errors="replace").splitlines()):
            if line.startswith("{"):
                result = json.loads(line)
                break
    return result, rc, wall


# --- the staged sweep -------------------------------------------------------
@dataclass(frozen=True)
class SeriesSpec:
    """What to start: the mode, who it dials, for how long, and where it writes."""

    mode: str
    target: str
    seconds: float
    log: Path | None = None


#: Which port each series dials: the interactive and churn probes dial the
#: forwarded TCP service, the datagram probe the UDP one.
STAGED_TARGETS: dict = {
    "interactive": topology.ECHO_PORT,
    "udp": topology.UDP_PORT,
    "churn": topology.ECHO_PORT,
}


def staged_series(params: dict) -> tuple:
    """The probe series this staged run starts, validated before anything does.

    Refused rather than defaulted: a typo would otherwise start a run that
    measured two of three series while the run's own record said three. **An
    empty list is refused too**, and not because it is harmless — a run with no
    series measures nothing, while the method record would say so and the stages
    would report every metric absent. The default (the key absent) is every
    series, which is what a gateable run needs (see `model.STAGED_SERIES`).
    """
    if "series" not in params:
        return tuple(model.STAGED_SERIES)
    names = tuple(params["series"] or ())
    unknown = [name for name in names if name not in STAGED_TARGETS]
    if unknown:
        raise SystemExit(
            f"unknown staged series {unknown}; known: {', '.join(model.STAGED_SERIES)}"
        )
    if not names:
        raise SystemExit("a staged run needs at least one probe series to measure")
    return names


#: The probe's own default payload (`probes/series.py`'s `PING_BYTES`): 64 B,
#: one cache line, the SLO's own size.
SERIES_PING_BYTES = 64


def _series_argv(mode: str, target: str, seconds: float, params: dict) -> list:
    """One series probe's command line: its cadence and size, from the method.

    The interactive and datagram series keep the ping's 64 B — they are the
    SLO's instruments and their size is part of what the SLO means. The churn
    series takes `churn_size`, because a profile that needs conversational
    *volume* has to say so (the pool's carrier rule judges a tunnel on the bytes
    handed to it), and a default that quietly measured 64 B would describe a run
    that never happened.
    """
    return [
        sys.executable,
        str(SERIES_PROBE),
        "--mode",
        mode,
        "--target",
        target,
        "--duration-s",
        str(round(seconds, 2)),
        "--interval-ms",
        str(
            params.get("ping_interval_ms", 50)
            if mode != "udp"
            else params.get("udp_interval_ms", 20)
        ),
        "--rate",
        str(params.get("churn_per_s", 16)),
        "--size",
        str(
            params.get("churn_size", SERIES_PING_BYTES)
            if mode == "churn"
            else SERIES_PING_BYTES
        ),
    ]


def _series_probe(ctx: Ctx, spec: SeriesSpec, params: dict):
    """Start one series probe; return `(process, log path)`.

    The caller may name the log (a capacity ramp starts one probe per level and
    must read each level's own file); when it does not, the mode names it.
    """
    mode = spec.mode
    log = spec.log or ctx.work / f"series-{ctx.arm.id}-{mode}.ndjson"
    argv = ctx.topo.ns_argv(
        topology.VIS_NS, _series_argv(mode, spec.target, spec.seconds, params)
    )
    fh = log.open("wb")
    proc = subprocess.Popen(argv, stdout=fh, stderr=subprocess.STDOUT)
    fh.close()
    return proc, log


def read_series(log: Path, since: float, until: float) -> list:
    """The samples of one series log inside a window `[since, until]`."""
    points: list = []
    with contextlib.suppress(OSError):
        for line in log.read_text(errors="replace").splitlines():
            if not line.startswith("{"):
                continue
            with contextlib.suppress(ValueError):
                row = json.loads(line)
                if since <= row.get("t", 0.0) <= until:
                    points.append(row)
    return points


def _series_points(logs: dict, mode: str, since: float, until: float) -> list:
    """One series' samples in the window, or nothing when it was not started.

    A run may name a subset of the series (`--series`), so "no log" and "an empty
    log" are both normal. Reading a missing log as an empty one keeps the stage's
    arithmetic total without inventing a zero: the metric stays absent and
    `_stage_absences` says the series was not started.
    """
    log = logs.get(mode)
    return read_series(log, since, until) if log else []


#: The two reasons that come from the *series* rather than from the tool: a run
#: that never started it (a diagnostic), and one that ran and produced nothing
#: (a probe that died, a namespace that lost its route, or a bug here).
_NOT_STARTED = "the series was not started in this run"
_NO_SAMPLE = "the series produced no sample in this window"


def _missing_series(
    series: tuple, interaction: list, datagrams: list, churn: list
) -> dict:
    """Every metric a series cannot answer for, with the series' own reason."""
    unavailable: dict = {}
    groups = {
        "interactive": (
            (
                "rtt_p50_ms",
                "rtt_p99_ms",
                "rtt_max_ms",
                "rtt_worst_1s_ms",
                "rtt_error_rate_pct",
            ),
            interaction,
        ),
        "udp": (("udp_rtt_p99_ms", "udp_loss_pct", "udp_gap_p99_ms"), datagrams),
        "churn": (("churn_per_s",), churn),
    }
    for mode, (metrics, samples) in groups.items():
        if mode not in series:
            reason = _NOT_STARTED
        elif not samples:
            reason = _NO_SAMPLE
        else:
            continue
        for metric in metrics:
            unavailable[metric] = {"reason": f"{mode}: {reason}"}
    return unavailable


def _stage_absences(
    metrics: dict, interaction: list, datagrams: list, churn: list, series: tuple
) -> dict:
    """Why a stage's numbers are missing, typed.

    Three reasons produce an absent metric and they are not interchangeable: the
    series was never started (a diagnostic run), it started and produced nothing
    (the instrument), or every attempt in it failed (the tool). Only the last is
    a reading about the tool, so each is written down rather than left as an
    absent key.
    """
    unavailable = _missing_series(series, interaction, datagrams, churn)
    failed = [p for p in interaction if p["metric"] == "error"]
    if failed and metrics.get("rtt_p99_ms") is None:
        reason = f"all {len(failed)} interactive attempts failed in this stage"
        for metric in ("rtt_p50_ms", "rtt_p99_ms", "rtt_max_ms", "rtt_worst_1s_ms"):
            if metrics.get(metric) is None:
                unavailable[metric] = {"reason": reason}
    losses = [p for p in datagrams if p["metric"] in ("loss", "error")]
    if losses and metrics.get("udp_rtt_p99_ms") is None:
        unavailable["udp_rtt_p99_ms"] = {
            "reason": f"no datagram came back: {len(losses)} attempt(s) lost"
        }
    return unavailable


def _stage_metrics(
    interaction: list,
    datagrams: list,
    churn: list,
    span: Span,
    series: tuple,
) -> tuple:
    """One stage's interactive/datagram/churn numbers, from its own samples."""
    window_s = span.seconds
    rtts = [p["v"] for p in interaction if p["metric"] == "rtt_ms"]
    errors = [p for p in interaction if p["metric"] == "error"]
    churn_setup = [p["v"] for p in churn if p["metric"] == "setup_ms"]
    datagram_rtts = [p["v"] for p in datagrams if p["metric"] == "rtt_ms"]
    losses = [p for p in datagrams if p["metric"] == "loss"]
    losses += [p for p in datagrams if p["metric"] == "error"]
    attempts = len(datagram_rtts) + len(losses)
    metrics = {
        "rtt_samples": len(rtts) or None,
        "rtt_p50_ms": inst.pct(rtts, 0.50),
        "rtt_p99_ms": inst.pct(rtts, 0.99),
        "rtt_max_ms": max(rtts) if rtts else None,
        "rtt_worst_1s_ms": _worst_second(interaction),
        "rtt_error_rate_pct": (
            round(100.0 * len(errors) / (len(rtts) + len(errors)), 4)
            if (rtts or errors)
            else None
        ),
        # Only when the churn series ran: a stage that never started it has no
        # rate, and `0.0` would be a fabricated reading of the tool.
        "churn_per_s": (
            round(len(churn_setup) / window_s, 2)
            if "churn" in series and window_s > 0
            else None
        ),
        "udp_rtt_p99_ms": inst.pct(datagram_rtts, 0.99),
        "udp_loss_pct": (
            round(100.0 * len(losses) / attempts, 4) if attempts else None
        ),
        "udp_gap_p99_ms": _gap_p99(datagrams),
    }
    evidence = {
        "series": {
            "interactive": len(interaction),
            "datagram": len(datagrams),
            "churn": len(churn),
        },
        # Which series this stage actually ran, beside how many samples each
        # produced: a zero is then "started and produced nothing" and a missing
        # key in `enabled` is "never started", which are different findings.
        "series_enabled": list(series),
        # The churn series' own shape. `churn_per_s` is a throughput and says
        # nothing about the tail of what a visitor pays to arrive, while the
        # probe already states all three numbers per attempt: the whole attempt
        # (`setup_ms`) and its two halves (`connect_ms` to the request leaving,
        # `echo_ms` for the reply). Evidence, never a declared metric — a staged
        # cell's declared numbers are the ones the gate judges.
        "churn_setup": _distribution(
            [p["v"] for p in churn if p["metric"] == "setup_ms"]
        ),
        "churn_connect": _distribution(
            [
                p["connect_ms"]
                for p in churn
                if p["metric"] == "setup_ms" and "connect_ms" in p
            ]
        ),
        "churn_echo": _distribution(
            [
                p["echo_ms"]
                for p in churn
                if p["metric"] == "setup_ms" and "echo_ms" in p
            ]
        ),
        "churn_errors": (
            len([p for p in churn if p["metric"] == "error"])
            if "churn" in series
            else None
        ),
        # The probe's own log paths are the caller's to add: this function is
        # handed the *points*, not the files, and a list of the points rendered
        # as text (which is what stood here) is not a log — it doubled every
        # staged results file and named nothing.
        # The stage's shape, not only its summary: a median over ninety seconds
        # is the same number for a stage that was flat and for one that began
        # fast and slowed, and the difference between those two is the whole
        # first-stage question.
        "interactive_per_s": _per_second(interaction, span.since),
        "interactive_cadence": _probe_cadence(
            interaction, span.params.get("ping_interval_ms", 50.0) / 1000.0
        ),
        # The offered rate beside the achieved one (`churn_per_s` is measured):
        # a churn probe that fell behind offers less than the timeline asked
        # for, and its cells are then a statement about the probe. Absent, not
        # defaulted, when no churn probe ran at all.
        "churn_offered_per_s": (
            span.params.get("churn_per_s", 16.0) if "churn" in series else None
        ),
    }
    # The recovery path's own number, when the daemons logged it. Absent — typed, with
    # a reason — otherwise: a run without the switch has no view of this at all, and a
    # zero would read as a clean carrier.
    share, lane = inst.worst_lane_duplicate_pct(
        list(span.lane_logs), span.since, span.since + span.seconds
    )
    evidence["lane_duplicates"] = lane
    # Which carrier carried the stage, and what the client decided about it
    # inside the window: the arm's mode says `auto`, and the fallback, the
    # re-probe and the lane policy are the difference between two cells that
    # otherwise read the same.
    evidence["carrier"] = inst.carrier_events(
        list(span.lane_logs), span.since, span.since + span.seconds
    )
    absent = _stage_absences(metrics, interaction, datagrams, churn, series)
    if share is None:
        absent["mhd_lane_dup_pct"] = inst.unavailable(
            "no per-lane window lines in the measured window "
            "(needs MOLEHILL_MHD_STATS=1 and RUST_LOG=molehill=debug)"
        )
    else:
        metrics["mhd_lane_dup_pct"] = share
    return metrics, evidence, absent


def _per_second(points: list, since: float) -> list:
    """The interactive stream's own second-by-second shape inside one stage.

    Each row is one second that produced attempts. A second with **none is
    absent**, which is what keeps "the probe stopped" from reading as "the
    stream was fast": a probe that dies leaves no row, and one that is merely
    slow leaves a row with a large gap to the next (see `_probe_cadence`).
    """
    buckets: dict = {}
    for point in points:
        kind = point["metric"]
        if kind not in ("rtt_ms", "error"):
            continue
        second = int(point["t"] - since)
        row = buckets.setdefault(second, {"rtt": [], "errors": 0})
        if kind == "rtt_ms":
            row["rtt"].append(point["v"])
        else:
            row["errors"] += 1
    return [
        {
            "s": second,
            "n": len(row["rtt"]),
            "errors": row["errors"],
            "p50": inst.pct(row["rtt"], 0.50),
            "p99": inst.pct(row["rtt"], 0.99),
            "max": max(row["rtt"]) if row["rtt"] else None,
        }
        for second, row in sorted(buckets.items())
    ]


def _probe_cadence(points: list, interval_s: float) -> dict:
    """Whether the probe kept its own cadence: the instrument's health.

    A probe slower than its interval reports the *probe's* load as the path's.
    The gap between attempts is the part of the measurement no carrier can
    influence, so it is recorded beside the number it decided, and `overruns`
    counts the intervals the probe missed by more than a factor of two.
    """
    times = [p["t"] for p in points if p["metric"] in ("rtt_ms", "error")]
    if len(times) < inst.MIN_WEDGE_POINTS:
        return {"samples": len(times)}
    gaps = [(b - a) * 1000.0 for a, b in itertools.pairwise(times)]
    limit_ms = 2.0 * interval_s * 1000.0
    return {
        "samples": len(times),
        "interval_ms": round(interval_s * 1000.0, 3),
        "gap_p50_ms": inst.pct(gaps, 0.50),
        "gap_p99_ms": inst.pct(gaps, 0.99),
        "overruns": sum(1 for gap in gaps if gap > limit_ms),
    }


def _worst_second(points: list):
    """The worst one-second mean of the interactive stream's round trips."""
    rtts = [(p["t"], p["v"]) for p in points if p["metric"] == "rtt_ms"]
    if len(rtts) < inst.MIN_WEDGE_POINTS:
        return None
    worst = None
    start = 0
    for end, (t, _) in enumerate(rtts):
        while t - rtts[start][0] > 1.0:
            start += 1
        window = [v for _, v in rtts[start : end + 1]]
        mean = sum(window) / len(window)
        worst = mean if worst is None else max(worst, mean)
    return round(worst, 4) if worst is not None else None


def _gap_p99(points: list):
    """The 99th percentile of the gaps between arriving datagram replies.

    **Replies only.** A `loss` point is emitted *after* the probe's five-second
    attempt timeout, so including it turned "one datagram was lost" into a ~5000
    ms arrival gap — on exactly the lossy stages this metric exists to describe,
    where the published reading was the probe's own clock rather than the path's
    spacing. The definition is "the gaps between replies the probe received"
    (`model.py`), and a reply that never arrived is not a reply.
    """
    times = [p["t"] for p in points if p["metric"] == "rtt_ms"]
    if len(times) < inst.MIN_WEDGE_POINTS:
        return None
    gaps = [(b - a) * 1000.0 for a, b in itertools.pairwise(times)]
    return inst.pct(gaps, 0.99)


def _stages_of(params: dict) -> list:
    """The run's stages, with the label rule owned by the model.

    The naming has one home (`model.stages_of`) because the gate checks the cell
    list `expected_cells` builds from the same function: a stage measured under
    one name and claimed under another is the class of error that check exists
    for, not one it should have to catch.
    """
    return list(model.stages_of(params))


def run_staged(ctx: Ctx, params: dict) -> list:
    """The scripted schedule: the tool runs while the path changes underneath.

    The tool's processes start once and the condition changes in place, so what
    is measured is how the tool *adapts* rather than how it starts. The three
    series probes run for the whole timeline and are sliced per stage, which is
    what makes a per-stage number and a whole-run drift slope come from the same
    samples; the bulk spine is re-dialed per stage after the leg has gone quiet,
    because a killed client keeps delivering what its kernel still holds.
    """
    stages = _stages_of(params)
    cells: list = []
    series = staged_series(params)
    # 0 = run until this workload kills them: a stage's drain cost is not
    # known before the run, so a precomputed duration can end before the
    # last stage begins. Only the series this run named start at all.
    probes = [
        _series_probe(
            ctx,
            SeriesSpec(mode, f"{ctx.arm.dial_host}:{STAGED_TARGETS[mode]}", 0.0),
            params,
        )
        for mode in series
    ]
    logs = {mode: probe[1] for mode, probe in zip(series, probes, strict=True)}
    drift_points: list = []
    try:
        with inst.DriftSampler(ctx.pids_of, interval=inst.DRIFT_POLL_S) as drift:
            cells.extend(_one_stage(ctx, stage, params, logs) for stage in stages)
            _attach_step_recovery(cells, logs)
            drift_points = list(drift.points)
    finally:
        for proc, _ in probes:
            with contextlib.suppress(OSError):
                proc.kill()
            with contextlib.suppress(Exception):
                proc.wait(timeout=5)
        _settle_legs(ctx)
    cells.append(_run_cell(drift_points, logs, series, cells))
    return cells


#: The three stages a `step` timeline has: baseline, the step, the recovery.
_STEP_STAGES = 3


def _attach_step_recovery(cells: list, logs: dict) -> None:
    """How long the interactive stream took to come back after the step.

    The one number the sweep cannot produce. A sweep changes the condition
    *between* stages and re-dials the bulk spine, so every stage it measures is
    of a tool that has already settled; this workload keeps one interactive
    stream running across both boundaries, and the recovery is read off it.

    Defined as: the first instant, at least one second into the recovery stage,
    from which a whole second of interactive round trips stays within twice the
    first stage's median. A stream that never comes back reports the metric's
    absence with the reason, not a large number.
    """
    # A step needs a baseline, the step itself and a recovery to read.
    if len(cells) < _STEP_STAGES:
        return
    baseline = cells[0].metrics.get("rtt_p50_ms")
    recovery = cells[-1]
    since = recovery.evidence.get("window_start")
    until = recovery.evidence.get("window_end")
    if baseline is None or since is None or until is None:
        return
    points = [
        (row["t"], row["v"])
        for row in read_series(logs["interactive"], since, until)
        if row.get("metric") == "rtt_ms"
    ]
    if not points:
        recovery.absent("step_recovery_ms", "the interactive stream had no sample")
        return
    limit = 2.0 * float(baseline)
    recovered = None
    for index, (start, _) in enumerate(points):
        # A whole second, and it must exist: the last half second of a stage is
        # not evidence of a recovery, it is evidence of the run ending.
        if start + 1.0 > until:
            break
        window = [value for when, value in points[index:] if when <= start + 1.0]
        if window and max(window) <= limit:
            recovered = start
            break
    if recovered is None:
        recovery.absent(
            "step_recovery_ms",
            f"no second of the recovery stage stayed within {limit:.1f} ms",
        )
        return
    recovery.metrics["step_recovery_ms"] = round((recovered - since) * 1000.0)
    recovery.evidence["step_recovery_baseline_ms"] = round(baseline, 3)


def _settle_legs(ctx: Ctx) -> None:
    """Put **every** leg back to the run's own path, whichever stage ran last.

    A stage imposes its condition on one leg and the schedule then moves to the
    other, so restoring only the leg the stage used leaves that stage's rule
    standing: the release schedule ends on a *visitor*-leg stage while stage 17
    put a UDP-refusing firewall rule on the *tunnel* one, and the guard that
    "puts the leg back to clean however the stage ends" was looking at the wrong
    leg. Two legs, two answers: the run's own condition on its leg, `clean` on the
    others. A pass that ends with a rule standing is a pass whose next measurement
    is of a network nobody asked for (`HANDOFF.md` §4 I).
    """
    for leg in model.LEG_NAMES:
        wanted = ctx.condition if leg == ctx.leg else None
        with contextlib.suppress(Exception):
            ctx.topo.set_condition(leg, wanted or model.CONDITIONS["clean"])


class _RestoresCondition:
    """Put the leg back to clean however the stage ends.

    `_one_stage` imposes a condition and, until this guard existed, never took it
    off: `run_staged`'s own `finally` restores `ctx.condition`, which is `None` for
    a staged run, so it restored nothing. The last stage of the timeline is
    `clean#2` and therefore benign — but a stage that *dies* early used to leave
    whatever it had installed in place, and every stage and every arm after it ran
    on that path.

    Measured, and it cost a whole five-arm sweep: one arm lost `loss5`, four of its
    stages followed, the next arm lost two of its own plus all eight capacity
    levels, and the two arms after that carried nothing at all — the gate reported
    69 failures and the reference tools were the ones with zero streams. **One bad
    stage must not cost every measurement after it**, which is AGENTS §10's rule
    about a failure poisoning the next sample, applied to a condition instead of a
    process.
    """

    def __init__(self, ctx: Ctx, leg: str) -> None:
        self.ctx, self.leg = ctx, leg

    def __enter__(self) -> None:
        return None

    def __exit__(self, *_: object) -> None:
        _settle_legs(self.ctx)


#: Failure reasons that belong to the instrument rather than to the arm.
#:
#: `iperf3`'s client exits with this line when its own control socket closes, and
#: its sink then reports the streams established with zero bytes for the whole
#: stage — indistinguishable, in a summary, from a carrier that forwards a
#: connection and drops its payload. Measured on the release sweep: the sender's
#: window grew to 13.5 MB with the flight at zero through the stages that lost
#: their cells, so the carrier was idle rather than broken.
INSTRUMENT_FAILURES = (
    "control socket has closed unexpectedly",
    "the server is busy running",
    "exit -9: no output",
    # **The client's own result channel dying.** iperf3 exits 1 with
    # `"error": "unable to receive results: "` when the connection carrying its
    # *results* is gone, whatever the data path did; the v1.0.0 record's
    # `l3 / loss5@tunnel` cell is exactly that, and its raw stdout shows the
    # transfer's own intervals ending at `bytes: 0` (`HANDOFF.md`, "the l3
    # stall").
    "unable to receive results",
    # **The harness clock, not the path.** The bound is twice the hold plus a
    # margin, so a run that reaches it was still transferring when the client was
    # killed — the v1.0.0 record's other `l3` cell
    # (`client timed out after 286s (harness bound, …)`). A genuine stall fails
    # both attempts and still stands as a failure: `retried_after` keeps the
    # first reason on the cell.
    "harness bound",
    # **The sink this harness starts, not the arm.** `_stage_bulk_with_sink`
    # names this reason itself when iperf3's server never announced itself, and
    # a stage that lost its bulk to it was recorded as a hole with no restart —
    # the rule in AGENTS.md §10 is that a failed sample is retried once and the
    # external tool is restarted, and this was the one harness-side reason that
    # matched no marker.
    "the iperf3 sink never started",
)


def _instrument_failure(reason: str | None) -> bool:
    """Whether a stage's failure is the instrument's own."""
    return bool(reason) and any(marker in reason for marker in INSTRUMENT_FAILURES)


#: How long a failed sample may have run and still be retried as an *instrument*
#: failure. A sample that carried nothing for a minute and then died is a
#: statement about the path; one that dies fast with a control-channel reason
#: never got as far as measuring anything.
INSTRUMENT_FAILURE_WALL_S = 60.0

#: The reasons that name the instrument rather than the arm: iperf3's control
#: channel could not be established or was closed under it, or the sink answered
#: nothing. A sample with one of these measured no bytes.
INSTRUMENT_FAILURE_REASONS = (
    "control message",
    "control socket",
    "unable to connect to server",
    "Connection refused",
    "connection refused",
    "port may not be available",
    "unable to receive cookie",
    # A sample the kernel killed (SIGKILL) carried nothing: `exit -9` is the
    # container's memory limit or a supervisor, never the arm (`HANDOFF.md`
    # §4.551). The runner drops page cache before each arm so it should not
    # happen at all; this covers the spike inside an arm.
    "exit -9",
)


def _is_instrument_failure(result: dict) -> bool:
    """Whether a failed sample failed in the instrument rather than on the path.

    Measured 2026-12-11 on the release sweep: five of a hundred and eight staged
    cells died this way — `control socket has closed unexpectedly`, `unable to
    receive control message`, `unable to connect to server` after 135 s — and the
    per-stage sink's own log names the cause: a server that had just been replaced
    still held the port (`unable to receive cookie at server: Bad file
    descriptor`). The remedy is the one the rules already prescribe for a failed
    sample (`AGENTS.md` §10): a fresh tool, and one retry.
    """
    if result.get("ok") is not False:
        return False
    if float(result.get("wall_s") or 0.0) > INSTRUMENT_FAILURE_WALL_S:
        return False
    reason = str(result.get("reason") or "")
    return any(marker in reason for marker in INSTRUMENT_FAILURE_REASONS)


def _one_stage(ctx: Ctx, stage: tuple, params: dict, logs: dict) -> Cell:
    """One stage: impose the condition, let the leg go quiet, then measure.

    A stage whose `iperf3` client died for the instrument's own reason is measured
    a second time, in place, so the schedule keeps its shape and one dead client
    does not leave a hole in the coverage the gate checks. The second attempt is
    what the sample carries; the first one's reason travels in its evidence.
    """
    _label, condition, _secs, leg = stage
    # **A long single-arm run accumulates its artifacts inside one arm**, so the
    # arm boundary is not the only place the container's page cache can reach the
    # group's limit: the 18-stage release timeline writes for fifty minutes on one
    # arm, and the sample that dies is the instrument, not the path
    # (`HANDOFF-archive.md` §4.551). The stage boundary is the cheap moment to drop it —
    # the leg is about to be re-shaped and re-dialled anyway.
    released = pressure.release(
        threshold=pressure.STAGE_THRESHOLD, why=f"before stage {_label}"
    )
    # The stage's own leg: a schedule that shapes the visitor for one stage and
    # the tunnel for the next is two experiments in one run, and imposing both on
    # the run's leg would silently measure the second as a repeat of the first.
    ctx.topo.set_condition(leg, model.CONDITIONS[condition])
    with _RestoresCondition(ctx, leg):
        cell = _measure_stage(ctx, stage, params, logs)
        if released is not None:
            cell.evidence["page_cache_released"] = released
        # What the instrument said, whether it took the whole cell down with it or
        # only `throughput_gbps`: a stage measured leniently still deserves the
        # number it lost, and the reason to retry is the instrument's, not the
        # cell's shape.
        failed = cell.evidence.get("iperf_failure") or cell.reason
        if not _instrument_failure(failed):
            return cell
        first = failed
        # **What the path looks like at the moment it failed**, before the retry
        # changes it: whether the tool still answers on the port it just failed to
        # carry on. A stage that fails and is still reachable is a carrier that
        # stopped forwarding; one that is unreachable is a tool that died or a
        # listener that went away, and the two want different investigations.
        cell.evidence["reachable_after_failure"] = wait_dial_port(
            ctx, topology.IPERF_PORT, 5.0
        )
        ctx.topo.drain(leg)
        again = _measure_stage(ctx, stage, params, logs)
        again.evidence["retried_after"] = (first or "")[:200]
        # The first attempt's own evidence is the one that describes the failure;
        # the retried cell replaces it, so carry the facts across or they are lost
        # with the cell they were recorded on.
        if "reachable_after_failure" in cell.evidence:
            again.evidence["reachable_after_failure"] = cell.evidence[
                "reachable_after_failure"
            ]
        if "page_cache_released" in cell.evidence:
            again.evidence["page_cache_released"] = cell.evidence["page_cache_released"]
        return again


def _tun_state(ctx: Ctx) -> str:
    """The client's transparent device as the kernel sees it, for the bench log.

    A claim that stops carrying has two possible owners: the tool, or the path the
    visitor's packets take to reach it. `no answer` from the boundary probe and zero
    forwarded frames cannot tell them apart, and the device's own state can: an
    address or a link that disappeared is the path, and both present is the tool
    (`HANDOFF.md` §4 I).
    """
    try:
        link = ctx.topo.ns_run(
            topology.CLI_NS, ["ip", "-o", "link", "show", "mhbcli0"], check=False
        )
        addr = ctx.topo.ns_run(
            topology.CLI_NS, ["ip", "-o", "-4", "addr", "show", "mhbcli0"], check=False
        )
    except Exception:  # noqa: BLE001 - a diagnostic never fails a stage
        return "unavailable"
    up = "UP" in (link.stdout or "")
    has = "inet " in (addr.stdout or "")
    # Where a packet for the claimed address would go, from both namespaces that
    # have to agree for a visitor to reach it: the client's kernel forwards into the
    # device, the visitor's sends toward the client. A device that is up and
    # addressed with no route into it is a path broken by something recreating the
    # device — which is a different owner from a tool that will not forward.
    # The device's own counters: RX climbing while the visitor dials means the
    # kernel is receiving frames the tool is not taking; RX flat means nothing
    # arrives and the path is somebody else's (`HANDOFF.md` §4 I).
    counters = {}
    for side, ns, dev in (
        ("cli", topology.CLI_NS, "mhbcli0"),
        ("srv", topology.SRV_NS, "mhbsrv0"),
    ):
        try:
            stats = ctx.topo.ns_run(
                ns, ["ip", "-s", "-o", "link", "show", dev], check=False
            )
            words = (stats.stdout or "").split()
            # The two counters that matter: what the kernel handed the device
            # (userspace reads it) and what it took from it.
            counters[side] = " ".join(words[-6:-4]) if words else "?"
        except Exception:  # noqa: BLE001 - a diagnostic never fails a stage
            counters[side] = "err"
    routes = []
    for ns in (topology.CLI_NS, topology.VIS_NS):
        try:
            got = ctx.topo.ns_run(
                ns, ["ip", "-o", "-4", "route", "get", "10.99.0.1"], check=False
            )
        except Exception:  # noqa: BLE001 - a diagnostic never fails a stage
            routes.append("?")
            continue
        out = got.stdout or ""
        routes.append("mhbcli0" if "mhbcli0" in out else ("other" if out else "none"))
    # Both ends' devices: an L3 claim is one path through two kernels, and the one
    # that stopped carrying is the one whose counters stopped moving.
    both = " ".join(f"{side}={counters[side]}" for side in ("cli", "srv"))
    return f"up={up} addr={has} routes={routes} {both}"


def _record_boundary(ctx: Ctx, cell: Cell, boundary: dict) -> None:
    """What a visitor could do at this stage's boundary, and what the device it
    reaches looked like doing it.

    The two together separate the tool from the path: a boundary that cannot answer
    while the client's TUN is up and addressed is the tool's fault, and one that
    cannot answer while the device is gone is nobody's product (`HANDOFF.md` §4 I).
    """
    cell.evidence["echo_probe"] = boundary
    cell.evidence["client_tun"] = _tun_state(ctx)


def _stage_bulk_with_sink(
    ctx: Ctx, port: int, streams: int, secs: float, label: str
) -> tuple:
    """One stage's bulk spine, through a sink of its own, retried once.

    The sink is created **per attempt**: a retry that reused the previous
    sample's server would retry into the very socket that failed. Returns
    `(result, failure, t0, t1)`; `result` is `{}` when the spine never started and
    `failure` then says why.
    """
    dial = iperf.IperfDial(
        port,
        host=ctx.arm.dial_host,
        argv_prefix=("ip", "netns", "exec", topology.VIS_NS),
        omit=min(2, max(0, int(secs) // 4)),
    )
    artifact = ctx.work / "iperf-raw" / f"{ctx.arm.id}-stage-{label}"
    result: dict = {}
    failure = ""
    t0 = t1 = 0.0
    for attempt in range(2):
        with iperf_sink(ctx, f"stage-{label}", port) as sink:
            if not sink.ready():
                failure = "the iperf3 sink never started"
                break
            if not wait_dial_port(ctx, port):
                failure = "the tool never listened on the iperf port"
                break
            t0 = time.time()
            result = iperf.iperf_result(
                dial,
                streams,
                secs,
                iperf_timeout(secs + 20),
                artifact if attempt == 0 else artifact / "retry",
            )
            t1 = time.time()
        if attempt == 0 and _is_instrument_failure(result):
            result["retried_after"] = result.get("reason")
            continue
        break
    return result, failure, t0, t1


def _measure_stage(ctx: Ctx, stage: tuple, params: dict, logs: dict) -> Cell:
    """The body of one stage, with its condition already imposed."""
    label, condition, secs, leg = stage
    drain = ctx.topo.drain(leg)
    # Asked before the condition and before this stage's own traffic: was the tool
    # serving anyone at this boundary at all?
    boundary = echo_round_trip(ctx)
    port = topology.IPERF_PORT
    # A stage must not inherit the previous one's traffic crew. `iperf3` leaves a
    # client behind when it is killed, and one that reconnects makes the fresh sink
    # answer `the server is busy running` to every client of *this* stage — a
    # failure attributed to the arm that is entirely the instrument's (measured
    # 2026-11-03: two stages lost that way, and one run died outright).
    reap_iperf(ctx)
    # `streams: 0` is the bulk spine switched off: the staged timeline still
    # measures its interactive, datagram and churn series for every stage, and
    # the throughput cell reads as a typed absence rather than as zero. A tool
    # cannot be asked to carry nothing and then be judged on what it carried, so
    # the run says so instead of dialling iperf3 with `-P 0`.
    streams = int(params.get("streams", 4))
    result: dict = {}
    # A bulk instrument that fails must not delete the stage. The arrivals were
    # measured whether or not `iperf3` survived, and returning a failed cell here
    # is how four stages of a 2026-11-04 release run lost the very number the SLO
    # is stated on — including the last clean stage, whose p99 nobody could quote
    # afterwards. So the failure becomes a typed absence on one metric, the stage
    # still runs for its own hold, and the runner still retries it (see
    # `instrument_failed`).
    bulk_failure = ""
    # Bound up front so every path below is total: each branch overwrites them,
    # and a reader can see that the window is one value rather than four.
    t0 = t1 = 0.0
    if streams > 0:
        with measured(ctx, topology.ECHO_PORT) as window:
            result, bulk_failure, t0, t1 = _stage_bulk_with_sink(
                ctx, port, streams, secs, label
            )
    else:
        with measured(ctx, topology.ECHO_PORT) as window:
            t0 = time.time()
            time.sleep(max(0.0, secs))
            t1 = time.time()
    if bulk_failure:
        # The spine could not even be dialed: hold the stage for the length the
        # schedule asked for, so its arrivals are measured over that window
        # rather than over an empty one, and take a fresh counter window.
        with measured(ctx, topology.ECHO_PORT) as again:
            t0 = time.time()
            time.sleep(max(0.0, secs))
            t1 = time.time()
        window = again
    interaction = _series_points(logs, "interactive", t0, t1)
    datagrams = _series_points(logs, "udp", t0, t1)
    churn = _series_points(logs, "churn", t0, t1)
    series = staged_series(params)
    window_s = max(t1 - t0, 1e-9)
    stage_metrics, evidence, unavailable = _stage_metrics(
        interaction,
        datagrams,
        churn,
        Span(
            since=t0,
            seconds=window_s,
            params=params,
            lane_logs=(ctx.work / "server.log", ctx.work / "client.log"),
        ),
        series,
    )
    stage_metrics |= {"slo_broken": _breaks_slo(stage_metrics)}
    # Only the interactive metrics carry the stage's verdict; throughput is the
    # bulk spine's and a run without one records its absence, not a zero.
    if result:
        stage_metrics["throughput_gbps"] = result.get("gbps_received_own_window")
    # `lenient`: a failed bulk instrument leaves one metric absent instead of
    # discarding the stage (see the note where `bulk_failure` is set).
    built = _iperf_cell(
        Spot(ctx, window, label), result, stage_metrics, lenient=True, streams=streams
    )
    built.unavailable |= unavailable
    if bulk_failure:
        built.absent("throughput_gbps", bulk_failure)
        built.evidence["iperf_failure"] = bulk_failure

    # Everything the stage's own samples said about themselves — the counts, the
    # within-window shape (`interactive_per_s`), the probe's own cadence, and the
    # rate the churn probe was asked for beside the one it achieved. A stage is
    # one number per metric, and the first-stage question is about a stage that
    # changes *inside* itself, so the shape is evidence and not a chart.
    built.evidence |= evidence
    # The three logs this stage was read out of, by path: the numbers above are
    # slices of them, and a reader who wants the shape at another resolution
    # needs the file rather than a second summary.
    built.evidence["series_logs"] = [str(logs[mode]) for mode in series if mode in logs]
    # The boundary's own answer, on every stage: a visitor's whole life through the
    # tool, asked before this stage's traffic started.
    _record_boundary(ctx, built, boundary)
    built.evidence |= {
        "condition": condition,
        "hold_s": secs,
        "series_window_s": round(window_s, 3),
        # The window's own edges in unix time, so a reader can line these rows up
        # with the host's load average and the tool's counters instead of
        # re-deriving the window from a duration.
        "window_start": round(t0, 3),
        "window_end": round(t1, 3),
    }
    built.evidence |= drain
    return built


def _carried_nothing(streams: int, metrics: dict) -> bool:
    """Whether a stage asked for bulk and moved no byte at all.

    `0.0` exactly, never a threshold: a **rate-shaped** stage legitimately reads
    small, and `rate20` carrying 19 Mbit/s against its 20 Mbit/s shaper must not be
    mistaken for a failure — the smallest honest value here is the shaper's own
    rate, which is orders of magnitude above zero. A missing metric is not this
    case either: that is a typed absence, and the stage already carries its reason.
    """
    carried = metrics.get("throughput_gbps")
    return streams > 0 and carried is not None and carried <= 0.0


def _reject_empty_stage(built, streams: int, metrics: dict) -> None:
    """Fail a stage that dialed bulk and moved no byte.

    Its latency is a measurement of an idle path, and a stage that passes while
    carrying nothing scores the best number of the run — measured five times in six,
    with iperf3 reporting `max_snd_wnd: 0` and zero bytes (HANDOFF §4.49). Its own
    function because `_measure_stage` is at the statement budget.
    """
    if not _carried_nothing(streams, metrics):
        return
    built.ok = False
    built.reason = (
        f"the bulk spine carried no bytes in this stage: {streams} stream(s) were "
        "dialed and the sender reported zero, so this stage's latency is an idle "
        "path's"
    )


def _breaks_slo(metrics: dict) -> int | None:
    """1 when a level or stage broke the SLO, 0 when it met it, None if unmeasured."""
    p99 = metrics.get("rtt_p99_ms")
    errors = metrics.get("rtt_error_rate_pct")
    if p99 is None and errors is None:
        return None
    broken = (p99 is not None and p99 > model.SLO_RTT_P99_MS) or (
        errors is not None and errors > model.SLO_ERROR_RATE_PCT
    )
    return int(broken)


def _run_cell(drift_points: list, logs: dict, series: tuple, stages: list) -> Cell:
    """The whole run: the drift axis and the wedge axis, from its own series.

    The wedge axis is one number for the arm and its silences are placed: each one
    is attributed to the stage window it began in, or to the boundary between two
    stages when it began in the stretch the run does not measure. That distinction
    is the difference between a tool that failed on a path it was measured on and a
    tool that took a long time to adapt to one the harness had just imposed
    (`HANDOFF.md` §4 I.2).
    """
    interaction = _series_points(logs, "interactive", 0.0, time.time() + 1)
    wedged = inst.wedges(interaction)
    metrics = {
        "drift_rss_mib_per_min": _per_min(inst.slope_per_min(drift_points, "rss_kib")),
        "drift_fds_per_min": inst.slope_per_min(drift_points, "fds"),
        "drift_threads_per_min": inst.slope_per_min(drift_points, "threads"),
        "wedge_count": wedged["count"],
        "wedge_max_s": wedged["max_s"],
        # The failures a wedge no longer counts: one timed-out request is a slow
        # answer and belongs beside the silence rather than inside it
        # (`HANDOFF-archive.md` §4.316).
        "rtt_timeout_count": wedged["timeouts"],
        "rtt_samples": len([p for p in interaction if p["metric"] == "rtt_ms"]) or None,
    }
    return Cell(
        "run",
        ok=True,
        metrics=metrics,
        unavailable={},
        evidence={
            "drift_points": len(drift_points),
            "drift_series": _thinned(drift_points),
            "series": {"interactive": len(interaction)},
            "series_enabled": list(series),
            "series_logs": [str(p) for p in logs.values()],
            "wedge_silence_s": inst.WEDGE_SILENCE_S,
            "wedge_spans": _place_silences(wedged.get("spans") or [], stages),
        },
    )


def _place_silences(spans: list, stages: list) -> list:
    """Name the window each silence began in.

    A stage window is `[window_start, window_end)`; anything else is the stretch
    between two stages, where the harness is changing the path and no sample of the
    run describes the tool. Both are worth recording, and only one of them is the
    tool's verdict on a stage.
    """
    windows = [
        (cell.cell, cell.evidence.get("window_start"), cell.evidence.get("window_end"))
        for cell in stages
        if cell.evidence.get("window_start") is not None
    ]
    placed = []
    for span in spans:
        start = span["start"]
        where = None
        for name, since, until in windows:
            if since is not None and until is not None and since <= start <= until:
                where = f"inside {name}"
                break
        if where is None:
            before = None
            after = None
            for name, since, _ in sorted(
                (w for w in windows if w[1] is not None), key=lambda w: w[1]
            ):
                if since is not None and since > start:
                    after = name
                    break
                before = name
            where = f"between {before or 'the start'} and {after or 'the end'}"
        placed.append(
            {**span, "where": where, "length_s": round(span["end"] - start, 3)}
        )
    return placed


def _per_min(slope):
    """KiB/min -> MiB/min, or `None` when the series could not be fitted."""
    return None if slope is None else round(slope / 1024.0, 4)


def _thinned(points: list, every: int = 5) -> list:
    """Every n-th drift sample, for the results file: the fit uses them all."""
    return points[::every]


def _settle_for_retry(ctx: Ctx, params: dict) -> None:
    """Wait out the recovery a first, timed-out ramp was measuring.

    The port first (a rebuilt claim answers on it before it can carry a bulk stream),
    then the ramp's own settle window, so the retry starts from the state the first
    attempt reached rather than from the one that made it time out.
    """
    ready_by = time.monotonic() + CAPACITY_READY_BUDGET
    while (
        not wait_dial_port(ctx, topology.IPERF_PORT, 2.0)
        and time.monotonic() < ready_by
    ):
        time.sleep(1.0)
    time.sleep(float(params["settle_s"]))


#: How long the ramp waits for the arm's workload port before it starts.
#:
#: Long enough for a claim that has to rebuild its data plane (its deregistration, the
#: peer's teardown, the registration and the first lane: a few seconds), and short
#: enough that a tool which is not coming back is reported as such rather than waited
#: out. The seconds a scenario *does* spend here are recorded in the run's evidence like
#: any other instrument parameter.
CAPACITY_READY_BUDGET = 60.0


def run_capacity(ctx: Ctx, params: dict) -> list:
    """Ramp the bulk load until the interactive stream breaks the SLO.

    The user's question is "how much can it carry and still be usable", and the
    instrument is a fresh interactive connection per ping *during* the load:
    the slow visitor's own rate is not the number, the arriving visitor's tail
    latency is.
    """
    ctx.topo.set_condition(ctx.leg, model.CONDITIONS[params["condition"]])
    # **The ramp asks for capacity, not for recovery.** A scenario that starts while
    # the previous one's damage is still settling measures the transition — measured
    # 2026-11-25: after a stage that policed the carrier's datagrams for a minute, the
    # first level timed out with the backend never having accepted a connection, while
    # the same ramp on its own sustained every level (`HANDOFF.md` §4 I). The gate is
    # the workload's own port, with a budget long enough for a claim to rebuild.
    ready_by = time.monotonic() + CAPACITY_READY_BUDGET
    while (
        not wait_dial_port(ctx, topology.IPERF_PORT, 2.0)
        and time.monotonic() < ready_by
    ):
        time.sleep(1.0)
    settle = params["settle_s"]
    cells: list = []
    sustainable = 0
    level = 0
    for level in range(1, params["streams_max"] + 1):
        cell = _capacity_level(ctx, level, settle, params)
        cells.append(cell)
        if not cell.ok or cell.metrics.get("slo_broken"):
            break
        sustainable = level
    # **One retry when the first level ran out of the harness's clock.** The ramp asks
    # for capacity, and a level that times out on the *harness bound* is the instrument
    # saying the tool was still recovering from whatever the run did before it — the
    # same rule the stages already follow ("one failure must not poison the next
    # sample"). The retry is a fresh ramp after a settle, it happens at most once, and
    # the first attempt's reason travels in the retried cells' evidence so a reader can
    # see that this scenario cost two attempts (`HANDOFF.md` §4 I.1).
    first_level = cells[0] if cells else None
    if (
        first_level is not None
        and not first_level.ok
        and "timed out" in (first_level.reason or "")
        and sustainable == 0
    ):
        first = (first_level.reason or "")[:200]
        _settle_for_retry(ctx, params)
        again: list = []
        sustainable = 0
        for level in range(1, params["streams_max"] + 1):
            cell = _capacity_level(ctx, level, settle, params)
            cell.evidence["retried_after"] = first
            again.append(cell)
            if not cell.ok or cell.metrics.get("slo_broken"):
                break
            sustainable = level
        cells = again
    # **A ramp that stopped on the instrument has no capacity to report.** The
    # loop breaks on any `not cell.ok` and the ramp cell was written as
    # `ok=True, capacity_streams=level-1` whatever the reason — so a level that
    # died to "the iperf3 sink never started" was published as "the tool
    # sustained N-1 streams", which the analysis reads as a capacity regression.
    # A failure of the *arm* is an answer (the tool could not take the stream);
    # a failure of the instrument is an absence, and it says so.
    stopped = cells[-1] if cells else None
    stopped_reason = (stopped.reason or "") if stopped is not None else ""
    instrument = (
        stopped is not None
        and not stopped.ok
        and not stopped.metrics.get("slo_broken")
        and _instrument_failure(stopped_reason)
    )
    if instrument:
        cells.append(
            Cell(
                "ramp",
                False,
                reason=(
                    f"L{level} failed on the instrument, so no capacity figure is "
                    f"published: {stopped_reason[:120]}"
                ),
            )
        )
    else:
        cells.append(
            Cell(
                "ramp",
                ok=True,
                metrics={
                    "capacity_streams": sustainable,
                    "capacity_headroom_pct": round(
                        100.0 * (1 - sustainable / params["streams_max"]), 2
                    ),
                },
                evidence={
                    "streams_max": params["streams_max"],
                    "levels_run": level,
                    "condition": params["condition"],
                    "slo": {
                        "rtt_p99_ms": model.SLO_RTT_P99_MS,
                        "error_rate_pct": model.SLO_ERROR_RATE_PCT,
                    },
                },
            )
        )
    return cells


def _capacity_level(ctx: Ctx, level: int, settle: float, params: dict) -> Cell:
    """One ramp level: N bulk streams, with a fresh-connection ping beside them."""
    port = topology.IPERF_PORT
    log = ctx.work / f"series-{ctx.arm.id}-ramp{level}.ndjson"
    target = f"{ctx.arm.dial_host}:{topology.ECHO_PORT}"
    probe, log = _series_probe(ctx, SeriesSpec("interactive", target, 0.0, log), params)
    try:
        with (
            measured(ctx, topology.ECHO_PORT) as window,
            iperf_sink(ctx, f"ramp-{level}", port) as sink,
        ):
            if not sink.ready():
                return Cell(f"L{level}", False, reason="the iperf3 sink never started")
            t0 = time.time()
            result = iperf.iperf_result(
                iperf.IperfDial(
                    port,
                    host=ctx.arm.dial_host,
                    argv_prefix=("ip", "netns", "exec", topology.VIS_NS),
                    omit=1,
                ),
                level,
                settle,
                iperf_timeout(settle),
                ctx.work / "iperf-raw" / f"{ctx.arm.id}-ramp-{level}",
            )
            t1 = time.time()
    finally:
        with contextlib.suppress(OSError):
            probe.kill()
        with contextlib.suppress(Exception):
            probe.wait(timeout=5)
    interaction = read_series(log, t0, t1)
    rtts = [p["v"] for p in interaction if p["metric"] == "rtt_ms"]
    errors = [p for p in interaction if p["metric"] == "error"]
    metrics = {
        "throughput_gbps": result.get("gbps_received_own_window"),
        "rtt_samples": len(rtts) or None,
        "rtt_p99_ms": inst.pct(rtts, 0.99),
        "rtt_p50_ms": inst.pct(rtts, 0.50),
        "rtt_error_rate_pct": (
            round(100.0 * len(errors) / (len(rtts) + len(errors)), 4)
            if (rtts or errors)
            else None
        ),
    }
    metrics["slo_broken"] = _breaks_slo(metrics)
    built = _iperf_cell(Spot(ctx, window, f"L{level}"), result, metrics)
    built.evidence["series_log"] = str(log)
    built.evidence["streams"] = level
    built.evidence["carrier"] = inst.carrier_events(
        [ctx.work / "server.log", ctx.work / "client.log"], t0, t1
    )
    return built


def run_reconnect(ctx: Ctx, params: dict) -> list:
    """Cold start: how long after a restart a visitor's first connection works.

    The runner owns the processes (it is the thing that can restart an arm), so
    the workload asks it to: five restarts, each timed from spawn to the first
    answered connection, which is what a visitor actually waits for.
    """
    restart_arm = ctx.restart_arm
    if restart_arm is None:
        return [Cell("", False, reason="this arm cannot be restarted")]
    starts: list = []
    failures: list = []
    for _ in range(max(1, params["reps"])):
        seconds, why = restart_arm()
        if seconds is None:
            failures.append(why)
        else:
            starts.append(seconds)
    if not starts:
        return [Cell("", False, reason=f"no cold start succeeded: {failures[:2]}")]
    return [
        Cell(
            "cold",
            ok=True,
            metrics={
                "startup_s": round(statistics.median(starts), 4),
                "startup_max_s": round(max(starts), 4),
            },
            evidence={
                "starts_s": starts,
                "failures": failures[:5],
                "reps": params["reps"],
            },
        )
    ]


#: The protocol-level harness's binary: built by the workspace, run inside the
#: namespaces by the `transport` workload. A cell that needs it builds it, because
#: a harness two commits behind the tree measures code that no longer exists.
TRANSPORT_HARNESS = "target/release/transport-harness"
#: Its own port, so a raw carrier never collides with the tool's own listener.
TRANSPORT_PORT = 2406


def _transport_argv(mode: str, role: str, addr: str, extra: list) -> list:
    return [
        str(paths.REPO_ROOT / TRANSPORT_HARNESS),
        "--mode",
        mode,
        "--role",
        role,
        "--addr",
        addr,
        *extra,
    ]


def _transport_cell(rows: list, mode: str, streams: str) -> Cell:
    """One cell from the harness's own attempts: the four protocol numbers."""
    ok = [r for r in rows if r.get("ok")]
    failed = len(rows) - len(ok)
    total = len(rows)
    first = [r["first_us"] for r in ok]
    recovery = [max(0, r["complete_us"] - r["first_us"]) for r in ok]
    opens = [r["open_us"] if mode == "mhd" else r["connect_us"] for r in ok]
    metrics = {
        "transport_first_byte_p99_us": inst.pct(first, 0.99),
        "transport_recovery_p99_us": inst.pct(recovery, 0.99),
        "transport_stream_error_rate_pct": (
            round(100.0 * failed / total, 4) if total else None
        ),
    }
    unavailable: dict = {}
    # A reuse cell has no open to measure: one stream can only be opened once, and
    # reporting the reuse's zero would be a latency nobody paid.
    if streams == "fresh":
        metrics["transport_open_p99_us"] = inst.pct(opens, 0.99)
    else:
        unavailable["transport_open_p99_us"] = {
            "reason": (
                "a reuse cell opens one stream for the whole cell, so it has no "
                "open distribution"
            )
        }
    cell = Cell(streams, bool(rows), metrics=metrics, unavailable=unavailable)
    cell.evidence |= {
        "mode": mode,
        "attempts": total,
        "failed": failed,
        "harness": TRANSPORT_HARNESS,
    }
    if not rows:
        cell.reason = (
            "the harness produced no attempt (its stderr is in the round's directory)"
        )
    return cell


def run_transport(ctx: Ctx, params: dict) -> list:
    """L1 against L2 on the same shaped path: raw TCP socket versus an mhd stream.

    The control arm runs `--mode tcp` — that *is* L1, the tool-free baseline — and
    a tool arm runs `--mode mhd`. Both ends sit across the leg the condition is
    imposed on (listener in the server namespace, dialer in the visitor's), so the
    path measured is the path the condition describes rather than loopback.
    """
    mode = "tcp" if ctx.arm.kind == "control" else "mhd"
    if ctx.arm.kind not in ("control", "l4"):
        return [
            Cell(
                "reuse",
                True,
                unavailable={
                    m: {"reason": f"a {ctx.arm.kind} arm does not cross a socket"}
                    for m in (
                        "transport_open_p99_us",
                        "transport_first_byte_p99_us",
                        "transport_recovery_p99_us",
                        "transport_stream_error_rate_pct",
                    )
                },
                evidence={"mode": mode},
            )
        ]
    addr = f"{model.TOPO_SRV_IP}:{TRANSPORT_PORT}"
    server_log = ctx.work / f"transport-server-{ctx.arm.id}.log"
    cells: list = []
    server = subprocess.Popen(
        ctx.topo.ns_argv(
            topology.SRV_NS,
            _transport_argv(mode, "server", addr, ["--size", str(params["size"])]),
        ),
        stdout=server_log.open("wb"),
        stderr=subprocess.STDOUT,
    )
    try:
        _transport_wait(server_log)
        for streams in ("reuse", "fresh"):
            log = ctx.work / f"transport-{ctx.arm.id}-{streams}.ndjson"
            argv = ctx.topo.ns_argv(
                topology.VIS_NS,
                _transport_argv(
                    mode,
                    "client",
                    addr,
                    [
                        "--size",
                        str(params["size"]),
                        "--requests",
                        str(params["requests"]),
                        "--stream-mode",
                        streams,
                    ],
                ),
            )
            result, rc, _wall = _spawn_probe(argv, log, timeout=params["max_s"])
            rows = []
            with contextlib.suppress(OSError):
                for line in log.read_text(errors="replace").splitlines():
                    if line.startswith("{"):
                        with contextlib.suppress(ValueError):
                            row = json.loads(line)
                            if row.get("kind") == "attempt":
                                rows.append(row)
            cell = _transport_cell(rows, mode, streams)
            if not result and cell.ok:
                cell.ok = False
                cell.reason = f"the harness exited {rc}"
            cells.append(cell)
    finally:
        with contextlib.suppress(OSError):
            server.kill()
        with contextlib.suppress(Exception):
            server.wait(timeout=5)
    return cells


def run_transport_loss(ctx: Ctx, params: dict) -> list:
    """The shallow-flight cell: three packets in flight, the middle one dropped.

    Three processes, because the drop has to happen **on the leg the condition is
    imposed on**: the server accepts a lane in its own namespace, the drop box listens
    in the visitor's and forwards across the leg, and the client dials the box. A
    single-process cell cannot do that — both its lanes are loopback by construction
    (`HANDOFF-archive.md` §4.192).

    The box drops the second stream datagram, timestamps the next one through (later
    evidence that the range is missing) and timestamps the first datagram that carries
    that range again. The difference is `transport_loss_detect_us`, and it is the number
    a delivery-time loss detector would shrink.
    """
    if ctx.arm.kind != "l4":
        return [
            Cell(
                "loss",
                True,
                unavailable={
                    "transport_loss_detect_us": {
                        "reason": (
                            f"a {ctx.arm.kind} arm has no carrier to lose packets in"
                        )
                    }
                },
                evidence={"mode": ctx.arm.kind},
            )
        ]
    size = int(params["size"])
    server_addr = f"{model.TOPO_SRV_IP}:{TRANSPORT_PORT}"
    box_addr = f"{model.TOPO_VIS_IP}:{TRANSPORT_PORT + 10}"
    server_log = ctx.work / f"loss-server-{ctx.arm.id}.log"
    box_log = ctx.work / f"loss-box-{ctx.arm.id}.ndjson"
    client_log = ctx.work / f"loss-client-{ctx.arm.id}.ndjson"
    server = subprocess.Popen(
        ctx.topo.ns_argv(
            topology.SRV_NS,
            _transport_argv("mhd", "server", server_addr, ["--size", str(size)]),
        ),
        stdout=server_log.open("wb"),
        stderr=subprocess.STDOUT,
    )
    box = None
    try:
        _transport_wait(server_log)
        box = subprocess.Popen(
            ctx.topo.ns_argv(
                topology.VIS_NS,
                [
                    str(paths.REPO_ROOT / TRANSPORT_HARNESS),
                    "--mode",
                    "mhd",
                    "--role",
                    "relay",
                    "--listen",
                    box_addr,
                    "--addr",
                    server_addr,
                    # The warm-up is the first stream, so the measured one is the
                    # second: counting streams keeps that true however many packets the
                    # warm-up produces.
                    "--drop-stream",
                    "2",
                ],
            ),
            stdout=box_log.open("wb"),
            stderr=subprocess.STDOUT,
        )
        _transport_wait(box_log)
        result, rc, _wall = _spawn_probe(
            ctx.topo.ns_argv(
                topology.VIS_NS,
                _transport_argv(
                    "mhd",
                    "client",
                    box_addr,
                    [
                        "--size",
                        str(size),
                        "--requests",
                        "1",
                        "--stream-mode",
                        "fresh",
                        # Seed the lane's round trip first: without it `loss_delay` sits
                        # at its millisecond floor and the path never enters the reading
                        # (`HANDOFF-archive.md` §4.193).
                        "--warmup-ms",
                        "400",
                    ],
                ),
            ),
            client_log,
            timeout=params["max_s"],
        )
        # The box prints its answer the instant the range comes back and keeps
        # forwarding until the leg is quiet, so wait for that line rather than for the
        # process to exit: a keepalive can keep it alive longer than the measurement.
        summary = _wait_for_line(box_log, "summary", timeout=10.0)
        rc_box = box.poll()
        detect = summary.get("detect_after_later_us")
        evidence = {
            "size": size,
            "client_rc": rc,
            "box_rc": rc_box,
            "dropped": summary.get("dropped"),
            "later_seen": summary.get("later_seen"),
            "repair_seen": summary.get("repair_seen"),
            "client_first_us": result.get("first_us"),
            "endpoints": {"box": box_addr, "server": server_addr},
        }
        # The client exits non-zero when a request failed, so its status *is* the
        # request's verdict; `result` is its summary line, which carries no `ok`.
        ok = rc == 0 and detect is not None
        reason = ""
        if not ok:
            reason = (
                "the drop box never saw the range come back "
                f"(dropped={summary.get('dropped')}, "
                f"later={summary.get('later_seen')}, "
                f"repair={summary.get('repair_seen')})"
            )
        return [
            Cell(
                "loss",
                ok,
                reason=reason,
                metrics={"transport_loss_detect_us": detect if ok else None},
                evidence=evidence,
            )
        ]
    finally:
        for proc in (box, server):
            if proc is None:
                continue
            with contextlib.suppress(OSError):
                proc.kill()
            with contextlib.suppress(Exception):
                proc.wait(timeout=5)


def _wait_for_line(path: Path, kind: str, timeout: float = 10.0) -> dict:
    """The first NDJSON line of this kind, waiting up to `timeout` for it.

    A box that keeps forwarding prints its answer before it exits, so a reader that
    waited for the process would wait for a keepalive to stop arriving.
    """
    end = time.time() + timeout
    while time.time() < end:
        with contextlib.suppress(OSError, ValueError):
            for line in path.read_text(errors="replace").splitlines():
                if not line.startswith("{"):
                    continue
                row = json.loads(line)
                if row.get("kind") == kind:
                    return row
        time.sleep(0.05)
    return {}


def _transport_wait(log: Path, timeout: float = 20.0) -> None:
    """Wait until the harness's listener has announced its address."""
    end = time.time() + timeout
    while time.time() < end:
        with contextlib.suppress(OSError):
            if "listening" in log.read_text(errors="replace"):
                return
        time.sleep(0.1)


RUNNERS = {
    model.Kind.BULK: run_bulk,
    model.Kind.BULK_PAIR: run_bulk_pair,
    model.Kind.TWO_WAVE: run_two_wave,
    model.Kind.HALF_CLOSE: run_half_close,
    model.Kind.RR: run_rr,
    model.Kind.UDP: run_udp,
    model.Kind.UDP_LADDER: run_udp_ladder,
    model.Kind.STAGED: run_staged,
    model.Kind.CAPACITY: run_capacity,
    model.Kind.RECONNECT: run_reconnect,
    model.Kind.TRANSPORT: run_transport,
    model.Kind.TRANSPORT_LOSS: run_transport_loss,
}


def run(kind: str, ctx: Ctx, params: dict) -> list:
    return RUNNERS[kind](ctx, params)
