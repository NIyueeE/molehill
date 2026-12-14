"""The container's memory limit, and the page cache that eats it.

A sweep writes tens of gigabytes of raw artifacts under its work directory, and
the kernel counts those pages as *this* cgroup's memory: measured 2026-12-11,
`memory.current` reached 13.18 GB of a 13.96 GB `memory.max` with 12.0 GB of it
`file`. The kernel reclaims cache before it kills anything, but an
anonymous-memory spike on top of a full cache (a sample's `iperf3` buffers, four
streams) makes the largest process in the group the one that dies — and the
victim is always the instrument, never the path under test (`HANDOFF.md`
§4.551).

So the hygiene lives here, once, and both callers use it: the runner drops the
cache before an arm and the staged workload before a stage. It is **not a
measurement knob** — the topology, the tool and the schedule are untouched, and
the drop is a no-op wherever it cannot run (a non-root bench).

It is part of the fingerprint anyway. A guard that runs *inside* a campaign can
move a sample, and the engine hash's safe direction is to over-invalidate: this
module sat in `utils/`, declared outside the method as a diagnostic, and that
stopped being true the moment the engine called it — so it sits beside its
callers now, where the hash sees it.

Under `/sys/fs/cgroup` directly because the container's own group is the one
that matters; a cgroup v2 mount that is not at the root is read from
`/proc/self/cgroup` when the direct paths are missing.
"""

from __future__ import annotations

import contextlib
import shutil
import subprocess
from pathlib import Path

#: The cgroup's own accounting, as the container exposes it.
CURRENT = Path("/sys/fs/cgroup/memory.current")
LIMIT = Path("/sys/fs/cgroup/memory.max")
EVENTS = Path("/sys/fs/cgroup/memory.events")

#: The share of `memory.max` at which the cache is worth releasing. Above it the
#: next anonymous spike can meet a full cache; below it every process start that
#: follows pays for cold pages, and the arms are timed. The runner uses the
#: looser 0.7 (an arm is one drop and roughly an hour of writing); a stage
#: boundary is a cheaper moment to drop, so it takes the tighter 0.5.
ARM_THRESHOLD = 0.7
STAGE_THRESHOLD = 0.5

_MIB = 1 << 20


def _read_int(path: Path) -> int | None:
    """One integer from a cgroup file, `None` when it is not there or not one."""
    try:
        raw = path.read_text().strip()
    except OSError:
        return None
    return int(raw) if raw.isdigit() else None


def memory() -> tuple[int | None, int | None]:
    """`(current, max)` in bytes; either is `None` where the group cannot say."""
    return _read_int(CURRENT), _read_int(LIMIT)


def events() -> dict[str, int]:
    """The group's cumulative event counters (`oom_kill` is the one that names a
    killer; `max` counts how often a charge met the limit and had to reclaim)."""
    try:
        body = EVENTS.read_text()
    except OSError:
        return {}
    out: dict[str, int] = {}
    for line in body.splitlines():
        key, _, value = line.partition(" ")
        if value.strip().isdigit():
            out[key] = int(value.strip())
    return out


def snapshot() -> dict:
    """What the container's memory looked like at one instant, for evidence.

    Written into a sample's artifact only when something *died*, so the record
    answers "was this the cgroup?" without a second run.
    """
    current, limit = memory()
    return {
        "current_mib": current // _MIB if current is not None else None,
        "limit_mib": limit // _MIB if limit is not None else None,
        "events": events(),
    }


def release(*, threshold: float = ARM_THRESHOLD, why: str = "") -> dict | None:
    """Sync and drop the page cache when the group is near its limit.

    Returns what it freed (`{"before_mib", "after_mib", "limit_mib"}`), or `None`
    when nothing was needed or nothing could be done — a bench that is not root
    simply does not drop anything, and the retry path in `workloads` covers the
    spike that happens inside an arm.
    """
    current, limit = memory()
    if current is None or limit is None or not limit:
        return None
    if current < int(limit * threshold):
        return None
    sync = shutil.which("sync")
    if sync:
        with contextlib.suppress(OSError, subprocess.SubprocessError):
            subprocess.run([sync], check=False, timeout=30)
    with contextlib.suppress(OSError):
        Path("/proc/sys/vm/drop_caches").write_text("3\n")
    after, _ = memory()
    freed = {
        "before_mib": current // _MIB,
        "after_mib": after // _MIB if after is not None else None,
        "limit_mib": limit // _MIB,
    }
    where = f" ({why})" if why else ""
    print(
        f"bench: page cache released{where} "
        f"(cgroup memory {freed['before_mib']} MiB -> {freed['after_mib']} MiB "
        f"of {freed['limit_mib']} MiB)",
        flush=True,
    )
    return freed
