//! Startup prerequisites: what the operator must have prepared, checked here
//! so a misconfiguration is one precise message instead of silent packet loss.
//!
//! The daemon verifies what it depends on and says exactly what to run. The
//! only host state it creates itself is the TUN device (and, on the client, the
//! claimed addresses): Linux creates a missing one, and macOS and Windows create
//! theirs. Routes, policy rules and forwarding are the operator's on every
//! platform.

#[cfg(mh_linux)]
use std::net::IpAddr;
#[cfg(mh_linux)]
use std::path::Path;
#[cfg(mh_linux)]
use std::process::Command;

#[cfg(not(mh_linux))]
use anyhow::Result;
#[cfg(mh_linux)]
use anyhow::{Context, Result, bail};
#[cfg(not(mh_linux))]
use std::net::IpAddr;

#[cfg(mh_linux)]
use crate::logging::RepeatNotice;
#[cfg(mh_linux)]
use tracing::{debug, warn};

/// A missing route is reported once loudly and then only at `DEBUG`: it can
/// recur on every re-registration, and a repeat is not new information.
#[cfg(mh_linux)]
static MISSING_SERVER_ROUTE: RepeatNotice = RepeatNotice::new();
/// The client's missing policy rule, reported the same way.
#[cfg(mh_linux)]
static MISSING_CLIENT_RULE: RepeatNotice = RepeatNotice::new();

/// The TUN interface must exist by the time the caller checks: the Linux
/// daemon creates a missing one first, and an existing one is the operator's.
///
/// Read from `/proc/net/dev`, not `/sys/class/net`: sysfs is mounted once and
/// is not filtered by network namespace, so a daemon in its own namespace (or
/// a container with its own netns and the host's `/sys`) would see the host's
/// devices and miss its own. `/proc/self/net` is the reading process's
/// namespace by definition.
#[cfg(mh_linux)]
pub fn require_interface(name: &str) -> Result<()> {
    let interfaces = match std::fs::read_to_string("/proc/net/dev") {
        Ok(dev) => parse_proc_net_dev(&dev),
        // No readable `/proc` (an unusual sandbox): the attach itself is the
        // real check, and it reports a precise error.
        Err(_) => return Ok(()),
    };
    require_interface_in(&interfaces, name)
}

/// The name-taking half of [`require_interface`], pure so the parsing and the
/// message are testable without touching the host's interfaces.
#[cfg(mh_linux)]
fn require_interface_in(interfaces: &[String], name: &str) -> Result<()> {
    if !interfaces.iter().any(|seen| seen == name) {
        bail!(
            "Interface {name} does not exist. Prepare it first (docs/deployment.md, \
             \"Transparent services\"):\n  \
             sudo ip tuntap add dev {name} mode tun\n  \
             sudo ip link set {name} up mtu 1400"
        );
    }
    Ok(())
}

/// The interface names of one `/proc/net/dev`: two header lines, then
/// `name: counters` per interface, the name left-padded to the first colon.
#[cfg(mh_linux)]
fn parse_proc_net_dev(contents: &str) -> Vec<String> {
    contents
        .lines()
        .skip(2)
        .filter_map(|line| line.split_once(':').map(|(name, _)| name.trim().to_owned()))
        .filter(|name| !name.is_empty())
        .collect()
}

/// Whether one interface exists in this network namespace.
#[cfg(mh_linux)]
pub(crate) fn interface_exists(name: &str) -> bool {
    std::fs::read_to_string("/proc/net/dev")
        .is_ok_and(|dev| parse_proc_net_dev(&dev).iter().any(|seen| seen == name))
}

/// The server's contract for serving claims: it must be willing to *forward*.
///
/// The visitor's packets reach this host addressed to the claimed address and
/// are routed into the TUN device — that is forwarding, and the kernel does it
/// only when the family's `forwarding` sysctl is on. With it off, every packet
/// for every claim is dropped by the kernel before this process reads a byte:
/// the daemon sees a healthy TUN and a silent device, which is exactly the
/// "one precise message instead of silent packet loss" failure this module
/// exists to prevent. Checked at the first transparent registration, where
/// the interface check already runs.
#[cfg(mh_linux)]
pub fn check_server(claimed: IpAddr, tun: &str) -> Result<()> {
    let (path, key, sysctl) = match claimed {
        IpAddr::V4(_) => (
            "/proc/sys/net/ipv4/ip_forward",
            "net.ipv4.ip_forward",
            "net.ipv4.ip_forward=1",
        ),
        IpAddr::V6(_) => (
            "/proc/sys/net/ipv6/conf/all/forwarding",
            "net.ipv6.conf.all.forwarding",
            "net.ipv6.conf.all.forwarding=1",
        ),
    };
    check_forwarding(Path::new(path), key, sysctl)?;
    // A claim with no route into the device is a silent blackhole: the visitor
    // gets "network unreachable" or a timeout and no log anywhere explains it.
    // The route itself stays the operator's; the check only says it is missing.
    warn_missing_server_route(claimed, tun);
    Ok(())
}

/// How one `ip route get` lookup ended.
#[cfg(mh_linux)]
#[derive(Debug, PartialEq, Eq)]
enum RouteLookup {
    /// The host has no usable `ip` (or it could not run): no conclusion to draw.
    Unavailable,
    /// The lookup ran and named no device (for example "Network is unreachable").
    NoDevice,
    /// The lookup ran and named this device.
    Device(String),
}

/// The device one `ip route get` answer names (`dev <name>`), if any.
#[cfg(mh_linux)]
fn route_device(answer: &str) -> Option<String> {
    let mut words = answer.split_whitespace();
    while let Some(word) = words.next() {
        if word == "dev" {
            return words.next().map(str::to_owned);
        }
    }
    None
}

/// Ask the kernel which device a packet for `claimed` leaves by, with and
/// without the recipe's mark.
#[cfg(mh_linux)]
fn ip_route_get(claimed: IpAddr, mark: Option<&str>) -> RouteLookup {
    let mut command = Command::new("ip");
    if claimed.is_ipv6() {
        command.arg("-6");
    }
    command.arg("route").arg("get").arg(claimed.to_string());
    if let Some(mark) = mark {
        command.arg("mark").arg(mark);
    }
    let Ok(output) = command.output() else {
        return RouteLookup::Unavailable;
    };
    if !output.status.success() {
        return RouteLookup::NoDevice;
    }
    let answer = String::from_utf8_lossy(&output.stdout);
    route_device(&answer).map_or(RouteLookup::NoDevice, RouteLookup::Device)
}

/// Whether a route for `claimed` reaches `tun`, asking the plain lookup and
/// then the recipe-B mark lookup. `None` when the host cannot be asked.
///
/// Pure over the two lookups so the decision is testable without a network
/// namespace; [`ip_route_get`] is the kernel half.
#[cfg(mh_linux)]
fn route_names_tun(tun: &str, mut lookup: impl FnMut(Option<&str>) -> RouteLookup) -> Option<bool> {
    let mut asked = false;
    for mark in [None, Some("0x1")] {
        match lookup(mark) {
            RouteLookup::Unavailable => return None,
            RouteLookup::NoDevice => asked = true,
            RouteLookup::Device(device) => {
                asked = true;
                if device == tun {
                    return Some(true);
                }
            }
        }
    }
    asked.then_some(false)
}

/// Warn once when no route sends the claimed address into the TUN device.
#[cfg(mh_linux)]
fn warn_missing_server_route(claimed: IpAddr, tun: &str) {
    let names_tun = route_names_tun(tun, |mark| ip_route_get(claimed, mark));
    if names_tun != Some(false) {
        return;
    }
    let (ip_cmd, prefix) = if claimed.is_ipv6() {
        ("ip -6", 128)
    } else {
        ("ip", 32)
    };
    MISSING_SERVER_ROUTE.report(
        || {
            warn!(
                claimed = %claimed,
                tun,
                "No route sends the claimed address into the TUN device: packets for it would \
                 leave by another interface. Add `sudo {ip_cmd} route add {claimed}/{prefix} dev \
                 {tun}` (or the mark rule in docs/deployment.md, \"Transparent services\")"
            );
        },
        || {
            debug!(
                claimed = %claimed,
                tun,
                "A claimed address still has no route into its TUN device"
            );
        },
    );
}

/// Read one forwarding sysctl. A missing path is not a failure: the check is
/// only meaningful where `/proc` is readable, and the interface check remains
/// the hard prerequisite.
#[cfg(mh_linux)]
fn check_forwarding(path: &Path, key: &str, sysctl: &str) -> Result<()> {
    let Ok(value) = std::fs::read_to_string(path) else {
        return Ok(());
    };
    if value.trim() != "1" {
        bail!(
            "IP forwarding is off ({key} = {}), so the kernel drops every packet addressed \
             to a claim before it reaches the TUN device. Turn it on:\n  sudo sysctl -w {sysctl}",
            value.trim()
        );
    }
    Ok(())
}

/// The client's contract: it owns the claimed addresses, and the kernel is
/// willing to accept packets whose source is not on the local network.
#[cfg(mh_linux)]
pub fn check_client(tun: &str, claimed: &[IpAddr]) -> Result<()> {
    // IPv4 reverse-path filtering drops the injected packets; IPv6 has no
    // rp_filter knob, so only a v4 claim makes this check meaningful.
    if claimed.iter().any(IpAddr::is_ipv4) {
        check_rp_filter(tun)?;
    }
    let local = local_addresses()?;
    check_claimed_addresses(tun, claimed, &local)?;
    // The address being on the device is not enough: without a source rule its
    // replies take the default route and the visitor never hears back. The
    // rule stays the operator's; the check only says it is missing.
    for ip in claimed {
        warn_missing_client_rule(*ip, tun);
    }
    Ok(())
}

/// Whether one `ip rule show` listing carries a rule sourced from `ip`.
///
/// The documented recipes write `ip rule add from <public-ip> lookup 100`; a
/// prefix entry covering the claim counts too.
#[cfg(mh_linux)]
fn rules_cover(rules: &str, ip: IpAddr) -> bool {
    let wanted = ip.to_string();
    rules.lines().any(|line| {
        let Some((_, rest)) = line.split_once("from ") else {
            return false;
        };
        let Some(source) = rest.split_whitespace().next() else {
            return false;
        };
        source == wanted
            || source
                .strip_prefix(&wanted)
                .is_some_and(|suffix| suffix.starts_with('/'))
    })
}

/// Ask `ip rule show` whether a source rule for `ip` exists.
/// `None` when the host has no usable `ip` and the question cannot be asked.
#[cfg(mh_linux)]
fn client_rule_exists(ip: IpAddr) -> Option<bool> {
    let mut command = Command::new("ip");
    if ip.is_ipv6() {
        command.arg("-6");
    }
    command.arg("rule").arg("show");
    let output = command.output().ok()?;
    if !output.status.success() {
        return None;
    }
    Some(rules_cover(&String::from_utf8_lossy(&output.stdout), ip))
}

/// Warn once when a claim has no policy rule routing its local replies back
/// into the tunnel.
#[cfg(mh_linux)]
fn warn_missing_client_rule(ip: IpAddr, tun: &str) {
    if client_rule_exists(ip) != Some(false) {
        return;
    }
    let ip_cmd = if ip.is_ipv6() { "ip -6" } else { "ip" };
    MISSING_CLIENT_RULE.report(
        || {
            warn!(
                claimed = %ip,
                tun,
                "No policy rule routes replies from the claimed address into the tunnel: local \
                 replies would leave by the default route. Add `sudo {ip_cmd} rule add from {ip} \
                 lookup 100` and `sudo {ip_cmd} route add default dev {tun} table 100` \
                 (docs/deployment.md, \"Transparent services\")"
            );
        },
        || {
            debug!(
                claimed = %ip,
                tun,
                "A claimed address still has no source policy rule"
            );
        },
    );
}

/// Compare the claims against the addresses the host actually carries. Pure
/// apart from the error message, so both address families and the exact
/// commands can be tested without touching the host's interfaces.
#[cfg(mh_linux)]
fn check_claimed_addresses(tun: &str, claimed: &[IpAddr], local: &[IpAddr]) -> Result<()> {
    for ip in claimed {
        if local.contains(ip) {
            continue;
        }
        let ip_cmd = if ip.is_ipv6() { "ip -6" } else { "ip" };
        let prefix = if ip.is_ipv6() { 128 } else { 32 };
        bail!(
            "Transparent service claims {ip}, but no local interface carries it. The client \
             must own the address it claims — assign it to the tunnel:\n  \
             sudo {ip_cmd} addr add {ip}/{prefix} dev {tun}\n  \
             sudo {ip_cmd} rule add from {ip} lookup 100\n  \
             sudo {ip_cmd} route add default dev {tun} table 100"
        );
    }
    Ok(())
}

/// Reverse-path filtering drops exactly the packets this feature injects: ones
/// whose source address has no route back out of the interface they arrived
/// on (the visitor's address, arriving on the tunnel).
#[cfg(mh_linux)]
fn check_rp_filter(tun: &str) -> Result<()> {
    for path in [
        format!("/proc/sys/net/ipv4/conf/{tun}/rp_filter"),
        "/proc/sys/net/ipv4/conf/all/rp_filter".to_string(),
    ] {
        let key = path.trim_start_matches("/proc/sys/").replace('/', ".");
        check_rp_filter_at(Path::new(&path), &key)?;
    }
    Ok(())
}

/// Read one `rp_filter` knob by path. Missing is fine; `1` is the failure
/// this check exists to catch.
#[cfg(mh_linux)]
fn check_rp_filter_at(path: &Path, key: &str) -> Result<()> {
    let Ok(value) = std::fs::read_to_string(path) else {
        return Ok(());
    };
    if value.trim() != "0" {
        bail!(
            "Reverse-path filtering is on ({key} = {}), so injected packets would be \
             dropped. Turn it off:\n  sudo sysctl -w {key}=0",
            value.trim()
        );
    }
    Ok(())
}

#[cfg(mh_linux)]
pub(crate) fn local_addresses() -> Result<Vec<IpAddr>> {
    let addrs = nix::ifaddrs::getifaddrs().with_context(|| "Failed to list local addresses")?;
    Ok(addrs
        .filter_map(|interface| interface.address)
        .filter_map(socket_ip)
        .collect())
}

/// Whether one interface already carries an address. The daemon's device step
/// asks before it assigns one: a second claim on the same IP, or a restart over
/// a persistent device, finds it there, and replacing it would bounce the
/// address while an earlier claim's lanes are carrying traffic.
#[cfg(mh_linux)]
pub(crate) fn interface_has_address(tun: &str, ip: IpAddr) -> Result<bool> {
    let mut addrs = nix::ifaddrs::getifaddrs().with_context(|| "Failed to list local addresses")?;
    Ok(addrs.any(|interface| {
        interface.interface_name == tun && interface.address.and_then(socket_ip) == Some(ip)
    }))
}

/// The IP one interface address carries, for either family.
#[cfg(mh_linux)]
fn socket_ip(address: nix::sys::socket::SockaddrStorage) -> Option<IpAddr> {
    if let Some(v4) = address.as_sockaddr_in() {
        Some(IpAddr::V4(v4.ip()))
    } else {
        address.as_sockaddr_in6().map(|v6| IpAddr::V6(v6.ip()))
    }
}

/// macOS and Windows create the device themselves; there is no pre-existing
/// interface for the daemon to require.
#[cfg(not(mh_linux))]
pub fn require_interface(_name: &str) -> Result<()> {
    Ok(())
}

/// macOS and Windows own forwarding at the operator level (a system sysctl or
/// Windows routing/firewall configuration), and neither exposes a safe
/// in-process equivalent of the Linux `/proc` check. The deployment page owns
/// those recipes.
#[cfg(not(mh_linux))]
pub fn check_server(_claimed: IpAddr, _tun: &str) -> Result<()> {
    Ok(())
}

#[cfg(all(test, mh_linux))]
mod tests {
    #![expect(
        clippy::unwrap_used,
        reason = "tests unwrap values they just constructed"
    )]
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    /// A private scratch directory per test (the suite is serial, but unique
    /// names keep a rerun from reusing a stale file).
    fn scratch(name: &str) -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("molehill-check-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn an_interface_must_exist_and_the_message_names_the_recipe() {
        let err = require_interface_in(&[], "l3test0").unwrap_err();
        let message = format!("{err:#}");
        assert!(message.contains("does not exist"), "{message}");
        assert!(message.contains("ip tuntap add dev l3test0"), "{message}");

        require_interface_in(&["lo".to_owned(), "l3test0".to_owned()], "l3test0").unwrap();
    }

    /// The namespace-correct source: two header lines, then a `name:` column
    /// per interface.
    #[test]
    fn proc_net_dev_names_every_interface_in_the_namespace() {
        let sample = "Inter-|   Receive |  Transmit
 face |bytes    packets |bytes    packets
    lo: 1234 12 0 0 0 0 0 0 1234 12 0 0 0 0 0 0
mhsrv0: 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0
";
        assert_eq!(parse_proc_net_dev(sample), ["lo", "mhsrv0"]);
    }

    #[test]
    fn an_interface_is_found_by_its_namespace_name() {
        assert!(interface_exists("lo"));
        assert!(
            !interface_exists("l3test0-does-not-exist"),
            "a missing device must not match"
        );
    }

    #[test]
    fn forwarding_must_be_on_and_a_missing_proc_file_is_tolerated() {
        let dir = scratch("forwarding");
        let path = dir.join("ip_forward");

        // The practical answer on a host without /proc: not this check's
        // failure.
        check_forwarding(&path, "net.ipv4.ip_forward", "net.ipv4.ip_forward=1").unwrap();

        fs::write(&path, b"1\n").unwrap();
        check_forwarding(&path, "net.ipv4.ip_forward", "net.ipv4.ip_forward=1").unwrap();

        fs::write(&path, b"0\n").unwrap();
        let err =
            check_forwarding(&path, "net.ipv4.ip_forward", "net.ipv4.ip_forward=1").unwrap_err();
        let message = format!("{err:#}");
        assert!(message.contains("net.ipv4.ip_forward = 0"), "{message}");
        assert!(
            message.contains("sudo sysctl -w net.ipv4.ip_forward=1"),
            "{message}"
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn rp_filter_must_be_zero_and_a_missing_key_is_tolerated() {
        let dir = scratch("rp_filter");
        let path = dir.join("rp_filter");
        let key = "net.ipv4.conf.l3test0.rp_filter";

        check_rp_filter_at(&path, key).unwrap();
        fs::write(&path, b"0\n").unwrap();
        check_rp_filter_at(&path, key).unwrap();

        fs::write(&path, b"1\n").unwrap();
        let err = check_rp_filter_at(&path, key).unwrap_err();
        let message = format!("{err:#}");
        assert!(message.contains(key), "{message}");
        assert!(
            message.contains(&format!("sudo sysctl -w {key}=0")),
            "{message}"
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_claim_must_be_an_address_the_host_carries() {
        let v4: IpAddr = "10.99.0.1".parse().unwrap();
        let v6: IpAddr = "2001:db8::1".parse().unwrap();

        check_claimed_addresses("l3test0", &[v4, v6], &[v4, v6]).unwrap();

        let err = check_claimed_addresses("l3test0", &[v4], &[]).unwrap_err();
        let message = format!("{err:#}");
        assert!(
            message.contains("sudo ip addr add 10.99.0.1/32 dev l3test0"),
            "{message}"
        );
        assert!(
            message.contains("sudo ip rule add from 10.99.0.1 lookup 100"),
            "{message}"
        );
        assert!(
            message.contains("sudo ip route add default dev l3test0 table 100"),
            "{message}"
        );

        let err = check_claimed_addresses("l3test0", &[v6], &[]).unwrap_err();
        let message = format!("{err:#}");
        assert!(
            message.contains("sudo ip -6 addr add 2001:db8::1/128 dev l3test0"),
            "{message}"
        );
        assert!(
            message.contains("sudo ip -6 rule add from 2001:db8::1 lookup 100"),
            "{message}"
        );
    }

    /// One `ip route get` answer names the device in a `dev <name>` pair.
    #[test]
    fn a_route_answer_names_its_device() {
        assert_eq!(
            route_device("10.99.0.1 via 192.0.2.1 dev eth0 src 192.0.2.2 uid 1000"),
            Some("eth0".to_owned())
        );
        assert_eq!(
            route_device(
                "local 10.99.0.1 dev lo table local proto kernel scope host src 10.99.0.1"
            ),
            Some("lo".to_owned())
        );
        assert_eq!(
            route_device("RTNETLINK answers: Network is unreachable"),
            None
        );
    }

    /// The server's route check accepts the plain lookup (recipe A) and the
    /// mark lookup (recipe B), and only warns when neither names the TUN.
    #[test]
    fn the_route_check_accepts_either_recipe_and_warns_only_on_a_miss() {
        // Recipe A: the plain lookup lands on the TUN.
        assert_eq!(
            route_names_tun("molehill0", |mark| {
                assert!(mark.is_none(), "the plain lookup answers first");
                RouteLookup::Device("molehill0".to_owned())
            }),
            Some(true)
        );
        // Recipe B: plain says lo (the address is local), the marked lookup
        // reaches the TUN.
        let mut lookups = 0;
        let mut saw_mark = false;
        assert_eq!(
            route_names_tun("molehill0", |mark| {
                lookups += 1;
                if mark == Some("0x1") {
                    saw_mark = true;
                    RouteLookup::Device("molehill0".to_owned())
                } else {
                    RouteLookup::Device("lo".to_owned())
                }
            }),
            Some(true)
        );
        assert_eq!(lookups, 2);
        assert!(
            saw_mark,
            "the marked lookup must be the one that reaches the TUN"
        );
        // Neither lookup reaches the TUN: warn.
        assert_eq!(
            route_names_tun("molehill0", |_| RouteLookup::Device("eth0".to_owned())),
            Some(false)
        );
        // No route and no `ip` tool: the former warns, the latter stays silent.
        assert_eq!(
            route_names_tun("molehill0", |_| RouteLookup::NoDevice),
            Some(false)
        );
        assert_eq!(
            route_names_tun("molehill0", |_| RouteLookup::Unavailable),
            None
        );
    }

    /// A source rule for the claimed address is what makes its replies enter
    /// the tunnel; the listing's `from` column is what this reads.
    #[test]
    fn a_client_rule_is_found_by_its_source() {
        let v4: IpAddr = "10.99.0.1".parse().unwrap();
        let v6: IpAddr = "2001:db8::1".parse().unwrap();
        assert!(rules_cover(
            "0:\tfrom all lookup local\n100:\tfrom 10.99.0.1 lookup 100\n32766:\tfrom all lookup main\n",
            v4
        ));
        assert!(rules_cover("100:\tfrom 10.99.0.1/32 lookup 100\n", v4));
        assert!(!rules_cover(
            "0:\tfrom all lookup local\n32766:\tfrom all lookup main\n",
            v4
        ));
        assert!(!rules_cover("100:\tfrom 10.99.0.2 lookup 100\n", v4));
        assert!(rules_cover("100:\tfrom 2001:db8::1 lookup 100\n", v6));
    }

    /// The device step asks before assigning, so a second claim (or a restart)
    /// does not replace an address under live lanes.
    #[test]
    fn an_interface_address_is_matched_by_device_and_family() {
        let loopback: IpAddr = "127.0.0.1".parse().unwrap();
        assert!(interface_has_address("lo", loopback).unwrap());
        assert!(
            !interface_has_address("lo", "10.99.0.9".parse().unwrap()).unwrap(),
            "an address on another interface must not match"
        );
        assert!(
            !interface_has_address("l3test0-does-not-exist", loopback).unwrap(),
            "a missing device must not match"
        );
    }
}
