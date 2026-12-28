#!/usr/bin/env python3
"""The bench model's one topology.

Every arm — L4, L3 and the control — is measured on this topology, because
"comparable" starts with "the same path". Three namespaces, two veth pairs and
two TUN devices:

    visitor ns ──v-vis/v-srv── server ns ──v-cli/v-srv2── client ns
     10.10.0.2                  10.10.0.254              10.30.0.2
                                TUN mhbsrv0              TUN mhbcli0
                                                          owns 10.99.0.1

The backend (an echoing TCP service, a datagram echo and one iperf3 server per
measurement) runs inside the *client* namespace, which is where a service behind
the NAT sits. The arms reach it differently, and that difference is the
architecture under measurement:

* **L4**: the server binds `10.10.0.254:<port>`; the client dials
  `127.0.0.1:<port>` in its own namespace. The visitor's TCP connection is
  terminated by the server and its bytes are re-sent over the tunnel.
* **L3**: the client owns `10.99.0.1` on its TUN; the visitor's packets are
  carried whole and delivered by the *client's* kernel to the same process.
* **control**: no tool; the visitor dials the client namespace's own address and
  the routed path does the work. It is the ceiling of this topology and backend.

Why namespaces at all, rather than host loopback: the counters that make a byte
ratio trustworthy (`/proc/net/dev` per interface, and the TCP MIB of the stack
that owns each flow) only exist where the paths are *separate* interfaces, and
per-arm isolation means two arms cannot share a port, a socket or a qdisc by
accident. It costs root, which `just bench doctor` checks and states.

Nothing here configures the daemons: they attach to the devices this creates,
exactly as an operator's would (`src/transparent/check.rs` verifies the parts
they depend on).
"""

from __future__ import annotations

import contextlib
import os
import signal
import subprocess
import sys
import time
from pathlib import Path

from bench import model

#: Namespaces and devices carry an `mhb` infix: the L3 acceptance harness's
#: (`l3vis`, …) and the retired comparison instrument's (`l3cmpvis`, …) must not
#: be disturbed by a bench run, and vice versa.
VIS_NS = "mhbvis"
SRV_NS = "mhbsrv"
CLI_NS = "mhbcli"
TUN_SRV = "mhbsrv0"
TUN_CLI = "mhbcli0"
NS_ALL = (VIS_NS, SRV_NS, CLI_NS)

#: Ports inside the topology. They are fixed, not ephemeral, because every one
#: of them is named in a config the run writes and in the evidence it keeps.
CONTROL_PORT = 2400
ECHO_PORT = 2401
IPERF_PORT = 2402
IPERF2_PORT = 2403
UDP_PORT = 2404
IPERF_UDP_PORT = 2405
SERVICE_PORTS = (ECHO_PORT, IPERF_PORT, IPERF2_PORT, UDP_PORT, IPERF_UDP_PORT)

#: The control channel's Noise key pair for every arm this topology writes.
#:
#: The control channel must use Noise (it publishes the session nonce the data
#: channels authenticate with, so a plain control leg would hand the data
#: plane's credential to the path), and the harness writes both ends' configs —
#: so a run cannot start without a pair. This one is a **measurement** pair,
#: published in this file on purpose: it guards nothing, the topology is three
#: throwaway namespaces, and a reader reproducing a run must get the same
#: config. A deployment generates its own with `molehill --genkey`.
NOISE_SERVER_PRIVATE = "kQiSRtS3bs8BoGCJYgFnl1FLrTG1lV53Dj8jSjmg8tE="
NOISE_SERVER_PUBLIC = "mEnUEACy9UrTBmwoCJb6fcKWBRdvfD9XzuBVsroOLFg="
NOISE_CLIENT_PRIVATE = "8JlJQXXN0lFqz5ghIjJRq3bfRiCDKJHuXxbfu5jIxWE="
NOISE_CLIENT_PUBLIC = "zDdpcSQP+7Y5Mr+7UdEZMkz3gO6NGbQ1hko8/yt5knE="

#: The schema version every generated config states first. The product's
#: loader accepts schema 2 only: there is no version-1 fallback to write for.
CONFIG_VERSION = 2

#: The server's credential block, common to every arm. The schema authorizes
#: every client by name under `[server.clients.<name>]` with its Noise public
#: key and token; `[server.noise]` carries only the server's own private key.
#: The bench's single client is `bench` on both ends.
NOISE_SERVER_BLOCK = f"""
[server.clients.bench]
public_key = "{NOISE_CLIENT_PUBLIC}"
token = "bench"

[server.noise]
private_key = "{NOISE_SERVER_PRIVATE}"
"""

#: The client half: one named host identity under `[client.identities.bench]`
#: and one server profile under `[client.servers.bench]` that names that
#: identity, the server's public key and the bench token. Services pick the
#: profile with `server = "bench"`.
#:
#: **`data_enable` is an arm parameter, not a constant** (`HANDOFF-archive.md` §4.105).
#: The product's default is `false` in some shapes — a plain data plane, one
#: Noise handshake per *control* session and none per data stream — and every
#: arm here used to write `true`, so the published numbers described a data
#: plane a default deployment does not run. It stays `true` for the arms that
#: always said so, because their numbers are already published against it;
#: `l4-plain` is the arm that runs what a default deployment runs.
NOISE_CLIENT_TEMPLATE = """
[client.identities.bench]
private_key = "{client_private}"

[client.servers.bench]
control_addr = "{control_addr}"
identity = "bench"
token = "bench"
data_addr = "{control_addr}"
{tunnels}
[client.servers.bench.noise]
public_key = "{server_public}"
data_enable = {data_enable}
"""


def noise_client_block(arm, control_addr: str) -> str:
    """The client's identity and server-profile tables for this arm."""
    tunnels = f"tunnels = {arm.pool_cap}\n" if arm.pool_cap else ""
    return NOISE_CLIENT_TEMPLATE.format(
        server_public=NOISE_SERVER_PUBLIC,
        client_private=NOISE_CLIENT_PRIVATE,
        control_addr=control_addr,
        tunnels=tunnels,
        data_enable="true" if arm.noise_data else "false",
    )


#: The `/proc/net/dev` fields per interface: name, then 16 counters.
DEV_COLUMNS = 16
#: `/proc/net/snmp`'s Tcp line: algorithm parameters, then the counters read.
TCP_MIB_COLUMNS = 13
#: Ticks per second of the CPU counters, the denominator of every cost figure.
CLK_TCK = os.sysconf("SC_CLK_TCK")

#: The legs a condition can land on, as `(namespace, device)` pairs whose egress
#: is shaped. Both ends of a leg are shaped because netem is egress-only: one
#: end alone would shape one direction.
#:
#: The condition *vocabulary* lives in `model.CONDITIONS` — it is method, and a
#: run's fingerprint must move when a condition's meaning moves. This module
#: only knows how to impose one.
LEGS: dict[str, tuple] = {
    "visitor": ((VIS_NS, "v-vis"), (SRV_NS, "v-srv")),
    "tunnel": ((SRV_NS, "v-srv2"), (CLI_NS, "v-cli")),
}
#: The interfaces the model reads its byte ratios from: the visitor's egress is
#: the offered load, the tunnel link is what the path cost.
VISITOR_IFACE = f"{VIS_NS}/v-vis"
TUNNEL_IFACE = f"{CLI_NS}/v-cli"

#: The comment that marks this module's UDP-policer rules, so the block
#: condition and the limit condition never delete each other's (their drop rules
#: are otherwise the same shape).
UDP_LIMIT_COMMENT = "molehill-udp-limit"

#: The kernel's default device queue length. Every arm states it explicitly,
#: because an L3 arm's is a measured lever and a leftover from a previous arm
#: would be a silent second variable.
DEFAULT_TXQUEUELEN = 1000
#: The deeper queue an arm may ask for: the same architecture with one operator
#: setting changed.
DEEP_TXQUEUELEN = 10000


#: How many consecutive quiet polls end a drain. Two, because one reading of a
#: path that is still draining is not a predicate.
DRAIN_QUIET_POLLS = 2
#: The queue never reaches zero (the probes leave ~1 KB in it permanently), so
#: "quiet" is a tolerance: one `lo` MTU worth of bytes.
DRAIN_TOLERANCE_B = 65536

#: `tc`'s backlog unit suffixes. A reading that assumed bytes would read "1Mb"
#: as one byte; the parser exists because the drain predicate is a reading.
BACKLOG_UNITS = {"b": 1, "Kb": 1000, "Mb": 1000**2, "Gb": 1000**3}


def _bytes_of(raw: str) -> int:
    """`"18432b"`/`"1Mb"` -> bytes, or 0 for a shape this parser does not know."""
    for suffix, factor in sorted(BACKLOG_UNITS.items(), key=lambda kv: -len(kv[0])):
        if raw.endswith(suffix):
            with contextlib.suppress(ValueError):
                return int(float(raw[: -len(suffix)]) * factor)
            return 0
    with contextlib.suppress(ValueError):
        return int(raw)
    return 0


def parse_qdisc(text: str) -> dict:
    """One `tc -s qdisc show` output as `{iface: {"dropped", "backlog_p"}}`.

    Pure, so the shape of `tc`'s output is pinned by a check rather than by
    hope. It is worth pinning: the first version of this parser read the drop
    count at a fixed token offset, was one token out, and answered "no drops"
    for a leg that was dropping 28 000 packets/s — the exact failure it exists
    to end, reproduced by the code written to end it.

    `dropped` sums an interface's whole qdisc tree (a drop anywhere in it is a
    drop by that interface's shaping) and `backlog_p` takes the deepest level
    (that is what is actually waiting).
    """
    out: dict = {}
    iface = ""
    for line in text.splitlines():
        fields = line.split()
        if line.startswith("qdisc "):
            iface = fields[fields.index("dev") + 1] if "dev" in fields else ""
            continue
        if not iface or not fields:
            continue
        entry = out.setdefault(iface, {"dropped": 0, "backlog_p": 0})
        if fields[0] == "Sent" and "(dropped" in fields:
            # ` Sent <bytes> bytes <packets> pkt (dropped <n>, overlimits ...)`
            at = fields.index("(dropped") + 1
            with contextlib.suppress(IndexError, ValueError):
                entry["dropped"] += int(fields[at].rstrip(",)"))
        elif fields[0] == "backlog":
            # ` backlog <bytes>b <packets>p requeues <n>`
            with contextlib.suppress(IndexError, ValueError):
                entry["backlog_p"] = max(entry["backlog_p"], int(fields[2].rstrip("p")))
    return out


def run(
    argv: list[str], timeout: float = 30.0, check: bool = True
) -> subprocess.CompletedProcess[str]:
    """One short host command; raises with its own stderr in the message."""
    r = subprocess.run(
        argv, capture_output=True, text=True, timeout=timeout, check=False
    )
    if check and r.returncode != 0:
        raise RuntimeError(
            f"{' '.join(argv)}: exit {r.returncode}: {r.stderr.strip()[:300]}"
        )
    return r


class TopologyError(RuntimeError):
    """The topology could not be built or torn down; the run must not continue."""


class Topology:
    """The three namespaces, their links and the two TUN devices."""

    def __init__(self, tun_mtu: int = 1400, link_mtu: int = 1500):
        self.tun_mtu = tun_mtu
        self.link_mtu = link_mtu
        #: (namespace, device) -> the MTU it had before this run changed it.
        self._mtu_saved: dict = {}

    # --- lifecycle ---------------------------------------------------------
    def up(self) -> None:
        self.down()
        for ns in NS_ALL:
            run(["ip", "netns", "add", ns])
        run(["ip", "link", "add", "v-vis", "type", "veth", "peer", "name", "v-srv"])
        run(["ip", "link", "set", "v-vis", "netns", VIS_NS])
        run(["ip", "link", "set", "v-srv", "netns", SRV_NS])
        run(["ip", "link", "add", "v-cli", "type", "veth", "peer", "name", "v-srv2"])
        run(["ip", "link", "set", "v-srv2", "netns", SRV_NS])
        run(["ip", "link", "set", "v-cli", "netns", CLI_NS])

        self._ip("addr", "add", f"{model.TOPO_VIS_IP}/24", "dev", "v-vis", ns=VIS_NS)
        self._ip("addr", "add", f"{model.TOPO_SRV_IP}/24", "dev", "v-srv", ns=SRV_NS)
        self._ip(
            "addr", "add", f"{model.TOPO_SRV_CLI_IP}/24", "dev", "v-srv2", ns=SRV_NS
        )
        self._ip("addr", "add", f"{model.TOPO_CLI_IP}/24", "dev", "v-cli", ns=CLI_NS)

        for ns in NS_ALL:
            self._ip("link", "set", "lo", "up", ns=ns)
        for ns, dev in (
            (VIS_NS, "v-vis"),
            (SRV_NS, "v-srv"),
            (SRV_NS, "v-srv2"),
            (CLI_NS, "v-cli"),
        ):
            self._ip("link", "set", dev, "up", "mtu", str(self.link_mtu), ns=ns)
        self._ip("route", "add", "default", "via", model.TOPO_SRV_IP, ns=VIS_NS)

        # The visitor is a **load generator**: the churn cells open a fresh
        # connection per request, ~2 900 of them a second, so the namespace
        # accumulates ~174 000 sockets in TIME_WAIT against a 28 231-port default
        # range and runs dry. That surfaced as `connect_errors=3773` of 6 400
        # attempts, the probe's 50 ms backoff for each, and a `rate_per_s` of 183
        # against the 2 900 the same code posts on a round that does not starve —
        # a 16x understatement read as a slow tool, on the A/A twin as readily as
        # on the arm under test.
        #
        # Both switches are the load generator's own hygiene and change nothing
        # about what is measured: `tcp_tw_reuse` only reuses a TIME_WAIT 4-tuple
        # for a *new outbound* connection whose timestamp is strictly newer (the
        # default 2 is loopback-only, and the visitor dials over the veth), and
        # the range is widened to the largest the kernel accepts.
        for key, value in (
            ("net.ipv4.tcp_tw_reuse", "1"),
            ("net.ipv4.ip_local_port_range", "1024 65535"),
        ):
            run(
                ["ip", "netns", "exec", VIS_NS, "sysctl", "-wq", f"{key}={value}"],
                check=False,
            )

        # The bench configs leave the device to the operator: the TUN devices
        # exist before the daemons start, so the daemons attach to them.
        self._ip("tuntap", "add", "dev", TUN_SRV, "mode", "tun", ns=SRV_NS)
        self._ip("link", "set", TUN_SRV, "up", "mtu", str(self.tun_mtu), ns=SRV_NS)
        self._ip(
            "route", "add", f"{model.TOPO_PUBLIC_IP}/32", "dev", TUN_SRV, ns=SRV_NS
        )

        self._ip("tuntap", "add", "dev", TUN_CLI, "mode", "tun", ns=CLI_NS)
        self._ip("link", "set", TUN_CLI, "up", "mtu", str(self.tun_mtu), ns=CLI_NS)
        self._ip("addr", "add", f"{model.TOPO_PUBLIC_IP}/32", "dev", TUN_CLI, ns=CLI_NS)
        # Source policy, not a destination route: every reply from the owned
        # address goes back into the tunnel, whatever it is addressed to. The
        # rule's default preference (32765) stays ahead of main's (32766), so
        # only the owned address is diverted.
        self._ip(
            "rule", "add", "from", model.TOPO_PUBLIC_IP, "lookup", "100", ns=CLI_NS
        )
        self._ip("route", "add", "default", "dev", TUN_CLI, "table", "100", ns=CLI_NS)
        self._ip("route", "add", "default", "via", model.TOPO_SRV_CLI_IP, ns=CLI_NS)

        # Forwarding, and no reverse-path filtering: the tunnel injects packets
        # whose source is the visitor's, which a strict rp_filter would drop.
        for ns in NS_ALL:
            self.ns_run(ns, ["sysctl", "-qw", "net.ipv4.ip_forward=1"])
            self.ns_run(ns, ["sysctl", "-qw", "net.ipv4.conf.all.rp_filter=0"])
            self.ns_run(ns, ["sysctl", "-qw", "net.ipv4.conf.default.rp_filter=0"])
        self.ns_run(SRV_NS, ["sysctl", "-qw", f"net.ipv4.conf.{TUN_SRV}.rp_filter=0"])
        self.ns_run(CLI_NS, ["sysctl", "-qw", f"net.ipv4.conf.{TUN_CLI}.rp_filter=0"])

    def down(self) -> None:
        """Remove every namespace, whatever else failed on the way down.

        **The MTU restore is not a precondition for the deletion.** A failed
        `ip link set ... mtu` used to raise here — before the pids were killed
        and the namespaces deleted — so one refused MTU left three namespaces,
        their veths and the TUN devices behind, for the next run to find as
        stale. Everything is attempted and the failures are reported together.
        """
        failures = self.restore_mtus()
        for ns in NS_ALL:
            pids = run(["ip", "netns", "pids", ns], check=False).stdout.split()
            for pid in pids:
                with contextlib.suppress(OSError, ValueError):
                    os.kill(int(pid), signal.SIGKILL)
            run(["ip", "netns", "del", ns], check=False)
        time.sleep(0.2)
        left = [ns for ns in NS_ALL if ns in self._list()]
        reasons: list = []
        if failures:
            reasons.append(f"MTUs not restored: {failures}")
        if left:
            reasons.append(f"namespaces survived: {left}")
        if reasons:
            raise TopologyError("teardown incomplete: " + "; ".join(reasons))

    @staticmethod
    def stale() -> list:
        """Namespaces from an interrupted run, so `doctor` can name them."""
        return [ns for ns in NS_ALL if ns in Topology._list()]

    @staticmethod
    def _list() -> set:
        return {
            line.split()[0]
            for line in run(["ip", "netns", "list"], check=False).stdout.splitlines()
            if line.strip()
        }

    # --- helpers -----------------------------------------------------------
    @staticmethod
    def ns_argv(ns: str, argv: list[str]) -> list[str]:
        return ["ip", "netns", "exec", ns, *argv]

    def ns_run(
        self, ns: str, argv: list[str], timeout: float = 30.0, check: bool = True
    ) -> subprocess.CompletedProcess[str]:
        return run(self.ns_argv(ns, argv), timeout=timeout, check=check)

    @staticmethod
    def _ip(*argv: str, ns: str | None = None) -> None:
        run(["ip", *(["-n", ns] if ns else []), *argv])

    @staticmethod
    def _tc(*argv: str, ns: str | None = None) -> None:
        run(["tc", *(["-n", ns] if ns else []), *argv])

    @staticmethod
    def _ip_check(*argv: str, ns: str | None = None):
        return run(["ip", *(["-n", ns] if ns else []), *argv], check=False)

    def set_condition(self, leg: str, condition) -> None:
        """Impose one condition on a leg, *in place*, both directions.

        In place is the point: a staged run changes the path while the tool
        keeps running, so what is measured is how the tool adapts rather than
        how it starts. `tc qdisc replace` swaps the discipline without touching
        the device, and `clean` removes it. A `block_udp` condition is imposed
        the same way, as a firewall rule that is added when the condition asks
        for it and deleted when it does not — the netns goes away with the run,
        so a rule can never outlive it.
        """
        for ns, dev in LEGS[leg]:
            if condition.netem:
                self.ns_run(
                    ns,
                    [
                        "tc",
                        "qdisc",
                        "replace",
                        "dev",
                        dev,
                        "root",
                        "netem",
                        *condition.netem,
                    ],
                )
            else:
                self.ns_run(ns, ["tc", "qdisc", "del", "dev", dev, "root"], check=False)
            self.set_udp_block(ns, dev, condition.block_udp)
            self.set_udp_limit(ns, dev, condition.udp_limit)
            if condition.mtu is not None:
                self.set_link_mtu(ns, dev, condition.mtu)

    def set_udp_block(self, ns: str, dev: str, blocked: bool) -> None:
        """Drop UDP leaving one device, or stop dropping it.

        The data plane tries mhd first, so a path that refuses UDP is what makes
        the product fall back to TCP — there is no key to write for that, which
        is exactly the point: the fallback is a path property. The rule is
        `OUTPUT -o <dev> -p udp -j DROP` and it is checked before it is changed,
        so applying the same condition twice is a no-op and `clean` removes what
        an earlier stage added.
        """
        rule = ["OUTPUT", "-o", dev, "-p", "udp", "-j", "DROP"]
        present = (
            self.ns_run(ns, ["iptables", "-C", *rule], check=False).returncode == 0
        )
        if blocked and not present:
            self.ns_run(ns, ["iptables", "-I", "OUTPUT", "1", *rule[1:]])
        elif not blocked and present:
            self.ns_run(ns, ["iptables", "-D", *rule])

    def set_udp_limit(self, ns: str, dev: str, limit: int | None) -> None:
        """Police UDP leaving one device to `limit` packets per second.

        `set_udp_block`'s soft sibling, and the only shape in which a carrier can
        be *losing* traffic while its own sender looks healthy: the packets the
        policer drops never reach the peer's acks, so a userspace ARQ sees the
        retransmissions but not the delivery the path refused. Imposed as the
        two-rule idiom — accept up to the rate, drop the rest — in that order,
        checked before changed and removed by the condition that follows, like
        every other rule here. `limit`'s rate ceiling is 10 000/s (its own
        grammar), which is what the conditions that use it stay under.
        """
        # The comment marker is not decoration: `set_udp_block`'s rule is
        # `-p udp -j DROP` and this policer's drop is the same shape, so without
        # a marker the two conditions delete each other's rules.
        marker = UDP_LIMIT_COMMENT
        # Removal goes through the *listing*, not through a spec rebuilt here:
        # the clean stage is called with `limit = None`, so a spec built from the
        # argument would read `--limit None/sec` and match nothing (measured —
        # the first version left both rules behind on every `clean`). `-S` prints
        # each rule in exactly the form `-D` accepts, which makes the deletion
        # independent of the rate the stage was imposed with.
        if limit is None:
            listed = self.ns_run(ns, ["iptables", "-S", "OUTPUT"], check=False).stdout
            for line in listed.splitlines():
                if marker not in line:
                    continue
                parts = line.split()
                # `-A OUTPUT <spec>` → `-D OUTPUT <spec>`.
                if parts[:1] == ["-A"]:
                    self.ns_run(ns, ["iptables", "-D", *parts[1:]], check=False)
            return
        accept = [
            "OUTPUT",
            "-o",
            dev,
            "-p",
            "udp",
            "-m",
            "comment",
            "--comment",
            marker,
            "-m",
            "limit",
            "--limit",
            f"{limit}/sec",
            "--limit-burst",
            str(limit),
            "-j",
            "ACCEPT",
        ]
        drop = [
            "OUTPUT",
            "-o",
            dev,
            "-p",
            "udp",
            "-m",
            "comment",
            "--comment",
            marker,
            "-j",
            "DROP",
        ]
        installed = (
            marker in self.ns_run(ns, ["iptables", "-S", "OUTPUT"], check=False).stdout
        )
        if not installed:
            self.ns_run(ns, ["iptables", "-I", "OUTPUT", "1", *accept[1:]])
            self.ns_run(ns, ["iptables", "-I", "OUTPUT", "2", *drop[1:]])

    def set_link_mtu(self, ns: str, dev: str, mtu: int) -> None:
        """Change one interface's MTU, remembering the original to restore it.

        An MTU class is an *interface* property, not a qdisc: it changes the
        path for every packet on that device during the stage. A leftover 1280
        would poison every later run on the host, so the original is recorded
        and `down()` puts it back.
        """
        if (ns, dev) not in self._mtu_saved:
            r = self.ns_run(ns, ["cat", f"/sys/class/net/{dev}/mtu"], check=False)
            with contextlib.suppress(ValueError):
                self._mtu_saved[(ns, dev)] = int(r.stdout.strip())
        self._ip("link", "set", dev, "mtu", str(mtu), ns=ns)

    def restore_mtus(self) -> list:
        """Put every MTU this run changed back, and report the failures."""
        failures = []
        for (ns, dev), mtu in self._mtu_saved.items():
            r = self._ip_check("link", "set", dev, "mtu", str(mtu), ns=ns)
            if r.returncode != 0:
                failures.append(f"{ns}/{dev}: {r.stderr.strip()[:120]}")
        self._mtu_saved.clear()
        return failures

    def backlog(self, leg: str) -> int:
        """Bytes queued in the leg's qdiscs, both ends — a reading, not a guess.

        `tc` renders the backlog with a unit suffix (`b`, `Kb`, `Mb`, `Gb`), so
        the suffix is parsed rather than assumed: a boundary that waits on a
        number it misread waits on nothing.
        """
        total = 0
        for ns, dev in LEGS[leg]:
            text = self.ns_run(
                ns, ["tc", "-s", "qdisc", "show", "dev", dev], check=False
            ).stdout
            for line in text.splitlines():
                fields = line.split()
                if "backlog" in fields:
                    total += _bytes_of(fields[fields.index("backlog") + 1])
        return total

    def drain(
        self, leg: str, budget_s: float = 60.0, tolerance_b: int = DRAIN_TOLERANCE_B
    ) -> dict:
        """Wait for a leg to go quiet before the next stage is imposed.

        A killed bulk client keeps delivering what its kernel still holds, and
        reshaping at that instant puts the old stage's drain into the new
        stage's queue — a SYN behind it costs the next stage its first seconds.
        The predicate is the queue below a tolerance *and* no socket that can
        still send, held for two consecutive polls; the budget is a safety net,
        and a wait that ends on it is recorded rather than absorbed.
        """
        started = time.time()
        quiet_polls = 0
        while time.time() - started < budget_s:
            busy = self.send_capable_sockets()
            queued = self.backlog(leg)
            if queued <= tolerance_b and not busy:
                quiet_polls += 1
                if quiet_polls >= DRAIN_QUIET_POLLS:
                    break
            else:
                quiet_polls = 0
            time.sleep(0.25)
        queued = self.backlog(leg)
        busy = self.send_capable_sockets()
        return {
            "drain_s": round(time.time() - started, 3),
            "drain_expired": bool(queued > tolerance_b or busy),
            "drain_final_backlog": queued,
            "drain_busy_sockets": busy,
        }

    def send_capable_sockets(self) -> int:
        """Sockets on a service port that can still send (the drain's other half).

        `FIN-WAIT-2`/`CLOSING` linger for minutes carrying nothing, while
        `ESTAB`/`FIN-WAIT-1`/`CLOSE-WAIT`/`SYN-SENT`/`SYN-RECV` are exactly the
        states that retransmit the tens of MB a killed client's kernel holds.
        """
        total = 0
        for ns in NS_ALL:
            for state in ("estab", "fin-wait-1", "close-wait", "syn-sent", "syn-recv"):
                r = self.ns_run(ns, ["ss", "-Htn", "state", state], check=False)
                total += len([ln for ln in r.stdout.splitlines() if ln.strip()])
        return total

    def set_txqueuelen(self, length: int) -> None:
        """Set both TUN devices' queue length — the arm's stated setting.

        The attribute alone is not the queue: a TUN device comes up with the
        host's default qdisc (`fq` on this host), and `fq` does not derive its
        `limit` from `txqueuelen`. Measured: `txqueuelen` 60/1000/10000 all
        left the qdisc at `limit 10000p`, so an arm's stated queue length never
        reached the queue it was supposed to describe. The qdisc is therefore
        rebuilt with the same number as its limit, which is what makes the
        stated length the measured one.
        """
        for ns, dev in ((SRV_NS, TUN_SRV), (CLI_NS, TUN_CLI)):
            self._ip("link", "set", dev, "txqueuelen", str(length), ns=ns)
            self._tc(
                "qdisc",
                "replace",
                "dev",
                dev,
                "root",
                "fq",
                "limit",
                str(length),
                ns=ns,
            )

    # --- observation -------------------------------------------------------
    def wait_target(self, host: str, port: int, timeout: float = 30.0) -> bool:
        """Can a *visitor* connect to `host:port`? The readiness verdict.

        Nothing on the host can answer this: the path under test starts inside
        the visitor's namespace, so the probe runs there — and that makes it the
        honest check, because the arm is ready when the workload's own first
        packet would succeed, not when a process is up.
        """
        code = (
            "import socket, sys;"
            "s = socket.create_connection((sys.argv[1], int(sys.argv[2])), 0.5);"
            "s.close()"
        )
        end = time.time() + timeout
        while time.time() < end:
            # **A probe that times out is "not ready yet", not a failed run.** The
            # probe starts an interpreter inside the namespace, so a cold page
            # cache makes the *first* attempt slower than the five-second bound —
            # measured 2026-12-11: the sweep died on the first arm with
            # `TimeoutExpired` from this very call, because the recipe had just
            # dropped the cache (`HANDOFF-archive.md` §4.551). The retry re-pages it.
            try:
                r = run(
                    self.ns_argv(VIS_NS, [sys.executable, "-c", code, host, str(port)]),
                    timeout=5,
                    check=False,
                )
            except subprocess.TimeoutExpired:
                time.sleep(0.2)
                continue
            if r.returncode == 0:
                return True
            time.sleep(0.2)
        return False

    def dev(self) -> dict:
        """`/proc/net/dev` of every namespace, keyed `ns/iface`.

        These counters are the run's wire evidence: the visitor's egress is what
        was offered, the server-to-client link is what the path cost, and the
        differences between arms are byte differences no instrument's own
        accounting can manufacture.
        """
        out: dict = {}
        for ns in NS_ALL:
            # **A read that failed is a failure, not an empty reading.** With
            # `check=False` a vanished namespace produced `{}`, and `delta` then
            # published `rx_dropped: 0` for every interface — the one number
            # this counter exists to make visible. `sockets()` below already
            # reports its failure; these three did not.
            text = run(self.ns_argv(ns, ["cat", "/proc/net/dev"])).stdout
            for line in text.splitlines():
                if ":" not in line:
                    continue
                name, rest = line.split(":", 1)
                f = rest.split()
                if len(f) < DEV_COLUMNS:
                    continue
                out[f"{ns}/{name.strip()}"] = {
                    "rx_bytes": int(f[0]),
                    "rx_packets": int(f[1]),
                    "rx_dropped": int(f[3]),
                    "tx_bytes": int(f[8]),
                    "tx_packets": int(f[9]),
                    "tx_dropped": int(f[11]),
                }
        return out

    def qdisc(self) -> dict:
        """Every namespace's qdisc counters, keyed `ns/iface`.

        The interfaces' own `/proc/net/dev` columns cannot see a **qdisc's**
        drops: netem drops at enqueue, before the packet reaches the device, so
        a shaped leg can shed most of what it is offered while every counter the
        model read stayed at zero (measured 2026-10-15: `mhbsrv/v-srv` dropped
        9 900 packets/s against 34 000 sent, with `tx_dropped` reading 0 the
        whole time). Loss that is invisible is loss that gets attributed to
        whatever else shares the path, which is how an L3 wedge was blamed on
        the carrier, the TUN queue and the reader in turn. The shaper's own
        counters are read here and reported beside the devices'.

        `dropped` is the sum over an interface's qdisc tree — a drop anywhere in
        it is a drop by that interface's shaping, and the tree's shape is not
        what the model is asking about. `backlog_p` is what is still queued: a
        standing backlog is a shaper that has become the binding constraint,
        which is a fact about the *method* and has to be visible as one.
        """
        out: dict = {}
        for ns in NS_ALL:
            text = self.ns_run(ns, ["tc", "-s", "qdisc", "show"]).stdout
            for iface, counters in parse_qdisc(text).items():
                out[f"{ns}/{iface}"] = counters
        return out

    def tcp_mib(self) -> dict:
        """The namespaces' own TCP counters, per namespace.

        Loss is its own evidence: a path can shed packets without the sender's
        protocol reporting it (measured on this topology: a visitor
        retransmitting ~98k segments while iperf3's `retransmits` read 0), so
        the retransmission counters are sampled beside the bytes, and the
        interfaces' dropped columns say *where* a packet went.
        """
        out: dict = {}
        for short, ns in (("visitor", VIS_NS), ("server", SRV_NS), ("client", CLI_NS)):
            text = run(self.ns_argv(ns, ["cat", "/proc/net/snmp"])).stdout
            for line in text.splitlines():
                if not line.startswith("Tcp: ") or line.startswith("Tcp: Rto"):
                    continue
                f = line.split()[1:]
                if len(f) >= TCP_MIB_COLUMNS:
                    out[short] = {
                        "in_segs": int(f[9]),
                        "out_segs": int(f[10]),
                        "retrans_segs": int(f[11]),
                        "in_errs": int(f[12]),
                    }
        return out

    def sockets(self, port: int, kind: str = "tcp") -> dict:
        """Sockets on a service port, per namespace — the state an arm keeps.

        This is the architectural contrast as a number: with L4 the server owns
        one accepted socket per visitor on the exposed port, with L3 it owns
        none (the client's namespace does), and the tunnel's own connections are
        excluded by the port filter, which is the point — they exist either way.
        """
        out: dict = {"server": 0, "client": 0, "error": ""}
        flag = "-Htn" if kind == "tcp" else "-Hun"
        state = ["state", "established"] if kind == "tcp" else []
        for short, ns in (("server", SRV_NS), ("client", CLI_NS)):
            r = run(
                self.ns_argv(ns, ["ss", flag, *state, f"sport = :{port}"]), check=False
            )
            if r.returncode != 0:
                # A filter `ss` cannot run prints nothing and says so on stderr;
                # reading the empty stdout as "no sockets" is how an instrument
                # reports a silent zero (this one did, for a whole campaign:
                # the flags were unpacked character by character).
                out["error"] = f"ss in {ns}: {r.stderr.strip()[:200]}"
                continue
            out[short] = len([ln for ln in r.stdout.splitlines() if ln.strip()])
        return out


def service_config(arm: model.Arm, work: Path) -> dict[str, Path]:
    """The server and client TOML for one arm, as an operator would write them.

    Both architectures share the port numbers and the backend address *inside
    the client namespace*: an L4 client forwards to `127.0.0.1:<port>` there, an
    L3 claim carries `10.99.0.1:<port>` to a kernel that delivers it locally.
    The only difference in the visitor's view is which address it dials — and
    that is the architecture.
    """
    d = work / f"arm-{arm.id}"
    d.mkdir(parents=True, exist_ok=True)
    ports = f'["{ECHO_PORT}-{IPERF_UDP_PORT}"]'
    header = f"config_version = {CONFIG_VERSION}\n"
    server_control = (
        f"{header}\n"
        "[server]\n"
        f"allow_ports = {ports}\n\n"
        "[server.control]\n"
        f'bind_addr = "{model.TOPO_SRV_IP}:{CONTROL_PORT}"\n'
    )
    if arm.kind == "l3":
        server = f"""{server_control}
[server.transparent]
tun = "{TUN_SRV}"
{NOISE_SERVER_BLOCK}"""
        claims = "\n".join(
            "\n".join(
                [
                    f"[transparent.claims.s{port}]",
                    f'remote_bind_addr = "{model.TOPO_PUBLIC_IP}:{port}"',
                ]
            )
            + "\n"
            for port in SERVICE_PORTS
        )
        # The data plane is stated once, on the block every claim inherits. The
        # key that is left out when an arm says nothing — the claim's lane
        # budget — keeps every arm that predates it on the exact config it
        # measured (and therefore on its method fingerprint): an unwritten budget
        # is one connection per claim. The *carrier* is not written here at all:
        # it is an override in the arm's environment (`MOLEHILL_DATA_CARRIER`),
        # because the product chooses it at runtime.
        # One table, one write: `lend` and `tunnels` live in the same block, and
        # a second `[transparent.data]` header would be a duplicate key the
        # loader refuses (which is how every `pool_cap` arm broke silently when
        # the per-carrier tables were merged — hence the parse check in
        # `just bench selfcheck`).
        cap = f"\ntunnels = {arm.pool_cap}" if arm.pool_cap else ""
        client = f"""{header}
[transparent]
default_token = "bench"
tun = "{TUN_CLI}"

[transparent.control]
default_addr = "{model.TOPO_SRV_IP}:{CONTROL_PORT}"

[transparent.noise]
public_key = "{NOISE_SERVER_PUBLIC}"
private_key = "{NOISE_CLIENT_PRIVATE}"
data_enable = false

[transparent.data]
lend = {str(arm.lend).lower()}{cap}

{claims}"""
    else:
        services = []
        for port in SERVICE_PORTS:
            block = [f"[client.services.s{port}]"]
            block.append('server = "bench"')
            if port in (UDP_PORT, IPERF_UDP_PORT):
                block.append('protocol = "udp"')
            block.append(f'local_addr = "127.0.0.1:{port}"')
            block.append(f'remote_bind_addr = "{model.TOPO_SRV_IP}:{port}"')
            if port in (UDP_PORT, IPERF_UDP_PORT):
                block.append("max_udp_workers = 2")
            services.append("\n".join(block) + "\n")
        # iperf3's UDP test still opens a TCP control connection to the same
        # port, so that port carries both protocols for an L4 arm. L3 needs no
        # such companion: a claim carries whatever the visitor sends.
        services.append(
            "\n".join(
                [
                    f"[client.services.s{IPERF_UDP_PORT}-ctrl]",
                    'server = "bench"',
                    'protocol = "tcp"',
                    f'local_addr = "127.0.0.1:{IPERF_UDP_PORT}"',
                    f'remote_bind_addr = "{model.TOPO_SRV_IP}:{IPERF_UDP_PORT}"',
                ]
            )
            + "\n"
        )
        server = f"{server_control}{NOISE_SERVER_BLOCK}"
        client = (
            f"{header}{noise_client_block(arm, f'{model.TOPO_SRV_IP}:{CONTROL_PORT}')}"
            f"\n{''.join(services)}"
        )
    (d / "server.toml").write_text(server)
    (d / "client.toml").write_text(client)
    return {"server": d / "server.toml", "client": d / "client.toml"}
