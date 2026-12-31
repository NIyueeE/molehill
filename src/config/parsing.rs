use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt::{Debug, Formatter};
use std::net::SocketAddr;
use std::ops::Deref;
use std::path::Path;
use tokio::fs;

#[cfg(feature = "carrier")]
use crate::common::constants::{DEFAULT_CLAIM_LANES, MAX_TRANSPARENT_LANES};
use crate::common::constants::{
    DEFAULT_MAX_UDP_WORKERS, DEFAULT_UDP_BUFFER_SIZE, MAX_UDP_WORKERS_CAP,
};
#[cfg(feature = "multiplex")]
use crate::common::constants::{DEFAULT_MUX_TUNNELS, MAX_MUX_TUNNELS_CAP};
use crate::config::transparent::TransparentClientConfig;

/// String with Debug implementation that emits "MASKED"
/// Used to mask sensitive strings when logging
#[derive(Serialize, Deserialize, Default, PartialEq, Eq, Clone)]
pub struct MaskedString(String);

impl Debug for MaskedString {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::result::Result<(), std::fmt::Error> {
        f.write_str("MASKED")
    }
}

impl Deref for MaskedString {
    type Target = str;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl From<&str> for MaskedString {
    fn from(s: &str) -> MaskedString {
        MaskedString(String::from(s))
    }
}

/// Resolve a secret written as `env:NAME` or `file:PATH`.
///
/// A literal value is returned unchanged. Relative `file:` paths are relative
/// to the process working directory; a trailing newline from the file is
/// stripped, as editors and secret mounts normally add one.
fn resolve_secret(value: &mut MaskedString, what: &str) -> Result<()> {
    let raw = value.0.clone();
    if let Some(name) = raw.strip_prefix("env:") {
        if name.is_empty() {
            bail!("{what}: `env:` needs a variable name");
        }
        let resolved = std::env::var(name)
            .with_context(|| format!("{what}: environment variable `{name}` is not set"))?;
        value.0 = resolved;
    } else if let Some(path) = raw.strip_prefix("file:") {
        if path.is_empty() {
            bail!("{what}: `file:` needs a path");
        }
        let resolved = std::fs::read_to_string(path)
            .with_context(|| format!("{what}: cannot read secret file `{path}`"))?;
        resolved
            .trim_end_matches(['\r', '\n'])
            .clone_into(&mut value.0);
    }
    Ok(())
}

fn resolve_secret_option(value: &mut Option<MaskedString>, what: &str) -> Result<()> {
    if let Some(value) = value {
        resolve_secret(value, what)?;
    }
    Ok(())
}

fn resolve_secret_sources(config: &mut Config) -> Result<()> {
    if let Some(server) = config.server.as_mut() {
        resolve_secret(&mut server.noise.private_key, "[server.noise].private_key")?;
    }
    if let Some(client) = config.client.as_mut() {
        for (name, identity) in &mut client.identities {
            resolve_secret(
                &mut identity.private_key,
                &format!("[client.identities.{name}].private_key"),
            )?;
        }
        if let Some(status) = &mut client.status {
            resolve_secret(&mut status.token, "[client.status].token")?;
        }
    }
    if let Some(transparent) = config.transparent.as_mut() {
        resolve_secret(
            &mut transparent.noise.keys.private_key,
            "[transparent.noise].private_key",
        )?;
        for (name, claim) in &mut transparent.claims {
            if let Some(noise) = &mut claim.noise {
                resolve_secret_option(
                    &mut noise.private_key,
                    &format!("[transparent.claims.{name}.noise].private_key"),
                )?;
            }
        }
        if let Some(status) = &mut transparent.status {
            resolve_secret(&mut status.token, "[transparent.status].token")?;
        }
    }
    Ok(())
}

/// A client's preference for the data plane's carrier to one server.
///
/// `Auto` keeps the measured policy (mhd first, TCP fallback and quality
/// switching); `Tcp` is the answer for a path known to block UDP; `Mhd` starts
/// on the datagram carrier and still falls back when the path cannot carry it.
#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum CarrierPreference {
    #[default]
    Auto,
    Mhd,
    Tcp,
}

/// One named client host Noise identity (`[client.identities.<name>]`).
///
/// A server profile names one of these identities for its Noise handshake.
#[derive(Debug, Serialize, Deserialize, Default, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ClientIdentityConfig {
    /// This host's Noise private key, base64 32 bytes.
    pub private_key: MaskedString,
}

/// Noise settings of one server profile (`[client.servers.<name>.noise]`).
#[derive(Debug, Serialize, Deserialize, Default, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ProfileNoiseConfig {
    /// The server's Noise public key, base64 32 bytes.
    pub public_key: String,
    /// Default data-channel encryption for the services of this profile.
    pub data_enable: Option<bool>,
}

/// One server a client may dial (`[client.servers.<name>]`).
///
/// The profile owns everything a session shares: where its control and data
/// planes connect, its Noise peer identity, its pool width, reconnect cap,
/// heartbeat policy and carrier preference. A service names the profile with
/// `server = "<name>"`.
#[derive(Debug, Serialize, Deserialize, Default, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ServerProfile {
    pub control_addr: String,
    /// Data endpoint; defaults to the profile's control address.
    pub data_addr: Option<String>,
    /// `false` keeps every service on this profile declared without starting
    /// it or its sessions. Unset means enabled.
    #[serde(default)]
    pub enabled: Option<bool>,
    /// The named host identity (`[client.identities.<name>]`) this server
    /// profile dials with.
    pub identity: String,
    #[cfg(feature = "multiplex")]
    pub tunnels: Option<u16>,
    pub retry_backoff_max: Option<u64>,
    pub heartbeat_timeout: Option<u64>,
    #[serde(default)]
    pub carrier: CarrierPreference,
    pub noise: ProfileNoiseConfig,
}

/// The effective session profile after validation. Runtime code reads this,
/// never the raw table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ResolvedProfile {
    pub(crate) name: String,
    pub(crate) control_addr: String,
    pub(crate) data_addr: String,
    pub(crate) enabled: bool,
    #[cfg(feature = "multiplex")]
    pub(crate) tunnels: usize,
    pub(crate) retry_backoff_max: Option<u64>,
    pub(crate) heartbeat_timeout: Option<u64>,
    pub(crate) carrier: CarrierPreference,
    pub(crate) noise: NoiseConfig,
    pub(crate) data_enable: bool,
}

/// Wire stack of the control channel: plain bytes or Noise.
///
/// Only the control channel, which is always TCP. The data plane's own carrier
/// is chosen at runtime (mhd, falling back to TCP) and is not a key.
#[derive(Debug, Serialize, Deserialize, Copy, Clone, PartialEq, Eq, Default)]
#[doc(hidden)]
pub enum TransportType {
    #[default]
    #[serde(rename = "plain")]
    Plain,
    #[serde(rename = "noise")]
    Noise,
}

/// Per-claim Noise overrides (`[transparent.claims.<name>.noise]`).
///
/// The same three keys as `[transparent.noise]`, each optional: an unset key
/// inherits the transparent client's value. A claim's lowered server profile
/// carries them, so a claim can dial another server with its own pair while
/// its siblings keep the client-wide one.
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq, Default)]
#[serde(deny_unknown_fields)]
pub struct ServiceNoiseConfig {
    /// The peer's public key, base64 32 bytes. Unset inherits
    /// `[transparent.noise]`.
    pub public_key: Option<String>,
    /// This host's private key, base64 32 bytes. Unset inherits
    /// `[transparent.noise]`.
    pub private_key: Option<MaskedString>,
    /// Whether this claim's lanes are encrypted. Unset inherits
    /// `[transparent.noise].data_enable`.
    pub data_enable: Option<bool>,
}

/// Per service config (client side).
///
/// The client is authoritative: each service declares the public address it
/// wants to be exposed at (`remote_bind_addr`) and the server validates the
/// request against its policy.
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq, Default)]
#[serde(deny_unknown_fields)]
pub struct ClientServiceConfig {
    #[serde(rename = "protocol", default = "default_service_type")]
    pub service_type: ServiceType,
    #[serde(skip)]
    pub name: String,
    /// The server profile this service belongs to
    /// (`[client.servers.<name>]`).
    #[serde(default)]
    pub server: String,
    /// `false` keeps the service declared without starting it. Unset is true.
    pub enabled: Option<bool>,
    /// The local service's address, e.g. `"127.0.0.1:6022"`. Required by
    /// `tcp`/`udp`, and refused by `transparent` — there the local service
    /// binds the claimed public address itself, and nothing dials anything.
    #[serde(default)]
    pub local_addr: String,
    /// The public address (e.g. `"0.0.0.0:6022"`) this service is exposed at
    /// on the server. Required.
    pub remote_bind_addr: String,
    /// The ceiling on this UDP service's worker set: the client starts one
    /// data channel and opens another only when the server asks for one.
    /// Default: 2; clamped to 1..=64. UDP services only — a TCP service opens
    /// one data channel per visitor, on demand, so the key is an error there.
    pub max_udp_workers: Option<u16>,
    /// Receive buffer size for UDP datagrams in bytes. Default: 2048,
    /// maximum 65535 (bounded by the wire format's `u16` length).
    pub udp_buffer_size: Option<u16>,
    /// The TUN device this service attaches to, filled for a claim by
    /// [`crate::config::transparent::TransparentClientConfig::lower`]. Empty
    /// for every forwarding service: only a claim touches a device.
    #[serde(skip)]
    pub transparent_tun: String,
    /// How many carrier connections this claim holds — its **lanes** — filled
    /// by the L3 model's lowering from the carrier's budget
    /// (`[transparent.data].tunnels`, divided equally among the claims
    /// that draw on it). `0` for every forwarding service, which never reads it.
    #[serde(skip)]
    pub transparent_lanes: u16,
    /// Whether this claim's lanes may be lent to a sibling claim carrying more
    /// flows than lanes (`[transparent.data].lend`). Derived, never configured
    /// per service: the key is the client's, and every claim of a client states
    /// the same value.
    #[serde(skip)]
    pub transparent_lend: bool,
    /// The validated, effective server profile. Filled by
    /// [`Config::from_str`] so every runtime reader uses one resolved answer.
    #[serde(skip)]
    pub(crate) resolved_server: Option<Box<ResolvedProfile>>,
}

impl ClientServiceConfig {
    pub fn with_name(name: &str) -> ClientServiceConfig {
        ClientServiceConfig {
            name: name.to_string(),
            ..Default::default()
        }
    }

    /// Whether this service should be started: its own switch is on *and* its
    /// server profile is enabled. Unset means enabled.
    #[must_use]
    pub fn is_enabled(&self) -> bool {
        self.enabled.unwrap_or(true)
            && self
                .resolved_server
                .as_deref()
                .is_none_or(|profile| profile.enabled)
    }

    /// The effective server profile.
    ///
    /// Only a validated config reaches runtime code, and validation resolves
    /// every service; a missing profile here is a programming error in the
    /// loader, not input the operator can produce.
    #[expect(
        clippy::expect_used,
        reason = "the config loader resolves every service before runtime sees it"
    )]
    #[must_use]
    pub(crate) fn profile(&self) -> &ResolvedProfile {
        self.resolved_server
            .as_deref()
            .expect("validated service has a resolved server profile")
    }

    /// The control endpoint this service's session dials.
    pub(crate) fn control_endpoint(&self) -> &str {
        &self.profile().control_addr
    }

    /// The data endpoint this service's pool dials.
    #[cfg(feature = "multiplex")]
    pub(crate) fn data_endpoint(&self) -> &str {
        &self.profile().data_addr
    }

    /// Without a pool the data plane follows the control endpoint.
    #[cfg(not(feature = "multiplex"))]
    pub(crate) fn data_endpoint(&self) -> &str {
        self.control_endpoint()
    }

    /// The pool width this service's session asks for.
    #[cfg(feature = "multiplex")]
    pub(crate) fn effective_tunnels(&self) -> usize {
        self.profile().tunnels
    }

    /// The reconnect cap this service's session is started with.
    pub(crate) fn effective_retry_backoff_max(&self) -> Option<u64> {
        self.profile().retry_backoff_max
    }

    /// The heartbeat timeout this service's session starts with.
    pub(crate) fn effective_heartbeat_timeout(&self) -> Option<u64> {
        self.profile().heartbeat_timeout
    }

    /// The carrier preference of this service's server profile.
    pub(crate) fn effective_carrier(&self) -> CarrierPreference {
        self.profile().carrier
    }

    /// Whether this service's data channels are encrypted.
    pub(crate) fn data_enabled(&self) -> bool {
        self.profile().data_enable
    }

    /// The lane count of a claim's data plane, at least one: a claim always has
    /// one carrier connection, whatever the budget division rounds to.
    ///
    /// Only a claim's value is ever read; a forwarding service answers 1.
    pub fn lanes(&self) -> usize {
        usize::from(self.transparent_lanes.max(1))
    }

    /// Whether this service's data channels ride the multiplexed pool.
    ///
    /// Derived, never configured. A forwarding service multiplexes: its channels
    /// are per-visitor and unbounded, so a bounded pool of connections is what
    /// keeps the client's FD and NAT footprint flat. A transparent claim never
    /// does: its channels *are* its carrier connections, and its throughput is
    /// the sum of connections rather than of streams, so a multiplexer over them
    /// would be framing for nothing (measured: 28 % of the bulk throughput and
    /// 68 % more CPU per byte; see HANDOFF.md, "The data plane is derived").
    /// Without the `multiplex` feature no pool exists and every channel is a
    /// connection of its own — the same answer.
    pub fn uses_pool(&self) -> bool {
        cfg!(feature = "multiplex") && self.service_type != ServiceType::Transparent
    }
}

#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Default)]
pub enum ServiceType {
    #[serde(rename = "tcp")]
    #[default]
    Tcp,
    #[serde(rename = "udp")]
    Udp,
    /// The client *owns* the public `ip:port` instead of the server binding it:
    /// the client's host carries the address on its own TUN device and its
    /// kernel answers the visitor, so the backend sees the visitor's real
    /// address and the server holds no connection state. Linux and macOS run
    /// both ends; Windows can serve but not claim. The privilege is
    /// `CAP_NET_ADMIN` (Linux), root (macOS), or Administrator + `wintun.dll`
    /// (Windows server); see `docs/configuration.md`.
    #[serde(rename = "transparent")]
    Transparent,
}

fn default_service_type() -> ServiceType {
    ServiceType::default()
}

/// A closed port range parsed from a config string, either `"8080"` or
/// `"6000-6999"`. Used by `[server].allow_ports`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PortRange {
    pub start: u16,
    pub end: u16,
}

impl PortRange {
    fn parse(s: &str) -> Result<PortRange> {
        let s = s.trim();
        if s.is_empty() {
            bail!("Empty port range");
        }
        match s.split_once('-') {
            None => {
                let start = s
                    .parse::<u16>()
                    .with_context(|| format!("Invalid port: {s}"))?;
                Ok(PortRange { start, end: start })
            }
            Some((a, b)) => {
                let start = a
                    .trim()
                    .parse::<u16>()
                    .with_context(|| format!("Invalid port: {a}"))?;
                let end = b
                    .trim()
                    .parse::<u16>()
                    .with_context(|| format!("Invalid port: {b}"))?;
                if start > end {
                    bail!("Port range start {start} is greater than end {end}");
                }
                Ok(PortRange { start, end })
            }
        }
    }

    pub fn contains(self, port: u16) -> bool {
        self.start <= port && port <= self.end
    }
}

impl std::fmt::Display for PortRange {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.start == self.end {
            write!(f, "{}", self.start)
        } else {
            write!(f, "{}-{}", self.start, self.end)
        }
    }
}

impl<'de> Deserialize<'de> for PortRange {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        PortRange::parse(&s).map_err(serde::de::Error::custom)
    }
}

impl Serialize for PortRange {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_string())
    }
}

/// Noise key material: the fixed KK handshake's two static keys.
///
/// Both keys are required and base64-encoded 32-byte Curve25519 values. The
/// pattern is not configurable: every session is
/// `Noise_KK_25519_ChaChaPoly_BLAKE2s`, so both ends already know each
/// other's static key and no anonymous suite can be selected by a config.
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct NoiseConfig {
    /// The peer's public key, base64 32 bytes.
    #[serde(default)]
    pub public_key: String,
    /// This host's private key, base64 32 bytes.
    #[serde(default)]
    pub private_key: MaskedString,
}

impl Default for NoiseConfig {
    /// An empty pair: only a default-constructed value that never reaches a
    /// handshake. Validation refuses it before a config can start.
    fn default() -> Self {
        Self {
            public_key: String::new(),
            private_key: MaskedString::default(),
        }
    }
}

/// The transparent client's Noise settings (`[transparent.noise]`).
///
/// The control channel always speaks KK with these keys. `data_enable` decides
/// whether the claim lanes are wrapped in the same session's record stream; a
/// lane defaults to plain because it carries the visitor's own packets.
#[derive(Debug, Serialize, Deserialize, Default, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ClientNoiseConfig {
    #[serde(flatten)]
    pub keys: NoiseConfig,
    /// Whether data channels are encrypted. Default: `true` for a forwarding
    /// client, `false` for a transparent one (computed by its lowering).
    pub data_enable: Option<bool>,
}

/// An internal wire-stack selection, built by the runtime from the client
/// settings. It is deliberately **not** a configuration table: the control
/// channel is always Noise and `data_enable` is the only switch, so this
/// type exists to keep one call shape in `transport.rs`.
#[derive(Debug, PartialEq, Eq, Clone, Default)]
#[doc(hidden)]
pub struct TransportConfig {
    pub transport_type: TransportType,
    pub noise: Option<NoiseConfig>,
}

/// The optional status API (`[client.status]`).
///
/// A read-only HTTP endpoint that answers "what is this client carrying":
/// its services, their tunnel pools with per-tunnel bytes and ARQ health,
/// and the transparent claims. One GET path, one bearer token, no frontend —
/// the panel is someone else's program. Absent means the whole feature is
/// off: no listener, no port, nothing to probe.
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq, Clone)]
#[serde(deny_unknown_fields)]
pub struct StatusConfig {
    /// Address the status API listens on as `host:port`, e.g.
    /// `"127.0.0.1:9090"`. The sensible default is the loopback: this endpoint
    /// states the machine's own topology, and binding it beyond the host is
    /// the operator's explicit decision, not the daemon's.
    pub bind_addr: String,
    /// The bearer token every request must present
    /// (`Authorization: Bearer <token>`). Required, one non-whitespace run of
    /// characters, and at least eight characters long: an
    /// unauthenticated or trivially guessed topology view on the machine that
    /// is itself how the traffic gets in would hand an attacker the map of what
    /// to attack. `molehill --gen-token` makes the 64-character value
    /// `--check` recommends.
    pub token: MaskedString,
}

/// Control-channel defaults (`[transparent.control]`).
///
/// A claim lowers into its own server profile and carries the claim-level
/// overrides there; the L3 block keeps one set of defaults for all claims.
#[derive(Debug, Serialize, Deserialize, Default, PartialEq, Eq, Clone)]
#[serde(deny_unknown_fields)]
pub struct ClientControlConfig {
    /// Server address of the control channel, e.g. `"example.com:2333"`.
    /// Required.
    #[serde(default)]
    pub default_addr: String,
    /// Application-layer heartbeat timeout in seconds. Unset means *derive*
    /// it from the cadence the server declares in the session ack
    /// (`max(10 s, 2 × interval + 5 s)`); `0` disables the check. A value
    /// below the derived floor is refused, because it would time out a
    /// healthy server.
    #[serde(default)]
    pub default_heartbeat_timeout: Option<u64>,
    /// Cap on the control-channel reconnect backoff, in seconds. Unset means
    /// the adaptive default of [`crate::common::constants::backoff_cap`],
    /// computed from the number of consecutive failures.
    #[serde(default)]
    pub retry_backoff_max: Option<u64>,
}

/// The TUN device a transparent (L3) service attaches to.
///
/// This table names the device. It installs no route, rule or firewall rule
/// ([deployment.md](../../docs/deployment.md) owns the recipes). Linux creates
/// a missing persistent device and attaches to an existing one untouched;
/// macOS and Windows create the ephemeral utun/Wintun adapter, and macOS also
/// assigns the claimed `/32`s. Both ends need a device — the server routes the
/// claimed address into its own, the client carries the address on its own.
///
/// On the **server** the table carries a second meaning: it is the operator's
/// own switch for the feature, because serving L3 is what asks this process for
/// a device and the platform privilege. `[server]` therefore holds this as an
/// `Option`, and a server without the table refuses every transparent
/// registration by policy instead of being steered into a device by a client.
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq, Clone)]
#[serde(deny_unknown_fields)]
pub struct TransparentConfig {
    /// Interface name. On Linux the daemon creates a missing device and uses
    /// an existing one as it is; on macOS `auto` chooses a free `utunN`; on
    /// Windows it names the Wintun adapter. Default: `molehill0` (Linux and
    /// Windows), `auto` (macOS).
    #[serde(default = "default_tun_name")]
    pub tun: String,
}

pub(crate) fn default_tun_name() -> String {
    if cfg!(mh_macos) {
        // macOS utun devices are created on demand and their unit number is
        // only known after creation; `auto` lets the daemon choose a free one.
        "auto".to_owned()
    } else {
        "molehill0".to_owned()
    }
}

/// Whether this build and platform can run a transparent **client**.
///
/// Windows is deliberately absent: it has no source-address policy routing,
/// so the client's replies would not return to the TUN. It can still serve as
/// a transparent server.
pub(crate) const fn transparent_client_supported() -> bool {
    cfg!(mh_l3_client)
}

/// Whether this build and platform can run a transparent **server**.
pub(crate) const fn transparent_server_supported() -> bool {
    cfg!(mh_l3_server)
}

/// The platform-specific half of a transparent refusal message.
fn transparent_platform_reason(client: bool) -> &'static str {
    if !cfg!(feature = "transparent") {
        "this build was compiled without the `transparent` feature"
    } else if !cfg!(feature = "carrier") {
        "this build was compiled without the `carrier` feature (transparent requires it)"
    } else if client && !cfg!(feature = "client") {
        "this build was compiled without the `client` feature"
    } else if !client && !cfg!(feature = "server") {
        "this build was compiled without the `server` feature"
    } else if client && cfg!(mh_windows) {
        "Windows has no source-address policy routing; run the transparent client under WSL2 \
         (Linux), or on Linux/macOS"
    } else {
        "this platform is not supported"
    }
}

impl Default for TransparentConfig {
    fn default() -> Self {
        Self {
            tun: default_tun_name(),
        }
    }
}

#[derive(Debug, Serialize, Deserialize, Default, PartialEq, Eq, Clone)]
#[serde(deny_unknown_fields)]
pub struct ClientConfig {
    /// The services this client forwards. Optional: a file with none is a
    /// valid client that registers nothing, so deleting the last service is a
    /// state the operator can express — and hot reload can apply.
    #[serde(default)]
    pub services: HashMap<String, ClientServiceConfig>,
    /// The optional read-only status API (`[client.status]`). Absent = off.
    #[serde(default)]
    pub status: Option<StatusConfig>,
    /// The client host's named Noise identities
    /// (`[client.identities.<name>]`), peer-level with server profiles.
    #[serde(default)]
    pub identities: HashMap<String, ClientIdentityConfig>,
    /// Named server profiles (`[client.servers.<name>]`).
    #[serde(default)]
    pub servers: HashMap<String, ServerProfile>,
}

/// Control-channel listener (`[server.control]`).
#[derive(Debug, Serialize, Deserialize, Default, PartialEq, Eq, Clone)]
#[serde(deny_unknown_fields)]
pub struct ServerControlConfig {
    /// Address the control channel listens on, as `host:port`. Required.
    pub bind_addr: String,
    /// Application-layer heartbeat interval in seconds; `0` disables it.
    /// Unset means the adaptive tier of
    /// [`crate::common::constants::heartbeat_interval_for`], chosen from the
    /// session count when a session is authenticated.
    pub heartbeat_interval: Option<u64>,
}

/// Data-plane listener (`[server.data]`).
///
/// Client-first: the server declares no carriers — the client's
/// registration carries the carrier it will use, and the server opens the
/// corresponding listener on first use.
#[cfg(feature = "multiplex")]
#[derive(Debug, Serialize, Deserialize, Default, PartialEq, Eq, Clone)]
#[serde(deny_unknown_fields)]
pub struct ServerDataConfig {
    /// Data-plane listener; defaults to `[server.control].bind_addr`.
    pub bind_addr: Option<String>,
    /// The server's **global** valve on live carrier connections: every
    /// multiplexed tunnel and every transparent lane of every client counts
    /// against it. `0` is unlimited; unset derives the cap from the process's
    /// open-file limit (`[crate::common::constants::max_tunnels_for]`). A
    /// connection over the cap is refused with a typed answer and a `debug!`
    /// line naming the cap; the session itself is never touched (D14).
    pub max_tunnels: Option<u32>,
}

/// The server's fixed KK private key (`[server.noise]`).
#[derive(Debug, Serialize, Deserialize, Default, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ServerNoiseConfig {
    /// This server's private key, base64 32 bytes.
    pub private_key: MaskedString,
}

/// One authorized client identity (`[server.clients.<name>]`).
///
/// The name is for the operator; the handshake and the session policy use the
/// public key and this entry's port whitelist. There is no shared secret: the
/// Noise static key is the client's whole identity.
#[derive(Debug, Serialize, Deserialize, Default, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ServerClientConfig {
    /// This client's Noise public key, base64 32 bytes.
    #[serde(default)]
    pub public_key: String,
    /// This client's port whitelist; unset inherits `[server].allow_ports`.
    pub allow_ports: Option<Vec<PortRange>>,
}

/// The server owns no per-service configuration. Services are registered at
/// runtime by clients and validated against the policy below.
#[derive(Debug, Serialize, Deserialize, Default, PartialEq, Eq, Clone)]
#[serde(deny_unknown_fields)]
pub struct ServerConfig {
    /// Port ranges a client may claim for its services, e.g.
    /// `["6000-6999", "8080"]`. This is the master switch for dynamic
    /// registration: when empty or missing, **all** registrations are
    /// rejected. An entry admits every port it contains, privileged ports
    /// (<1024) included — binding one still needs the server's own OS
    /// privilege, so list those literally when the server has it.
    #[serde(default)]
    pub allow_ports: Vec<PortRange>,
    #[serde(default)]
    pub control: ServerControlConfig,
    #[cfg(feature = "multiplex")]
    #[serde(default)]
    pub data: ServerDataConfig,
    /// The server's fixed KK private key. Required: the control channel is
    /// never plain.
    #[serde(default)]
    pub noise: ServerNoiseConfig,
    /// `[server.transparent]`: **the presence of this table is the switch**
    /// that lets this server serve transparent (L3) services. Without it a
    /// registration of that type is refused by policy before any device is
    /// looked at, so this process never touches `/dev/net/tun` on a
    /// client's say-so (see [`TransparentConfig`]).
    pub transparent: Option<TransparentConfig>,
    /// Per-client identities (`[server.clients.<name>]`).
    #[serde(default)]
    pub clients: HashMap<String, ServerClientConfig>,
}

impl ServerConfig {
    /// The control-channel heartbeat cadence to declare, in seconds.
    ///
    /// The operator's value when written (including `0`, which disables it),
    /// else the adaptive tier of the current session count.
    pub fn heartbeat_interval(&self, sessions: usize) -> u64 {
        self.control
            .heartbeat_interval
            .unwrap_or_else(|| crate::common::constants::heartbeat_interval_for(sessions))
    }

    /// Data-plane listener address: `[server.data].bind_addr`, or the
    /// control channel's `bind_addr` when unset.
    #[cfg(feature = "multiplex")]
    pub fn data_bind_addr(&self) -> &str {
        self.data
            .bind_addr
            .as_deref()
            .unwrap_or(self.control.bind_addr.as_str())
    }

    /// The global tunnel cap, resolved once at server start: the written
    /// value, or the adaptive default derived from the process's open-file
    /// limit. `0` is unlimited.
    #[cfg(feature = "multiplex")]
    pub fn max_tunnels(&self) -> usize {
        match self.data.max_tunnels {
            Some(written) => usize::try_from(written).unwrap_or(usize::MAX),
            None => {
                crate::common::constants::max_tunnels_for(crate::common::constants::soft_nofile())
            }
        }
    }

    /// Without the `multiplex` feature there is no `[server.data]` table and
    /// no tunnel pool to bound, so the v3 clamp this feeds is a no-op; the
    /// method keeps one signature across the two builds.
    #[cfg(not(feature = "multiplex"))]
    pub fn max_tunnels(&self) -> usize {
        let _ = self;
        0
    }

    /// Without the multiplex feature the data plane follows the control
    /// channel.
    #[cfg(not(feature = "multiplex"))]
    pub fn data_bind_addr(&self) -> &str {
        &self.control.bind_addr
    }
}

/// The full molehill configuration file: at least one of `[server]` /
/// `[client]` / `[transparent]` must be present.
///
/// The three blocks are three **run modes**, so a file normally carries
/// exactly one: a host that is both a forwarding client and an L3 one is two
/// processes, with their own capabilities and their own restarts.
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq, Clone)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// The configuration schema version. `2` is required; the version-1
    /// schema was removed in v1.1.0.
    #[serde(default)]
    pub config_version: Option<u8>,
    /// `[server]` block; `None` when absent.
    pub server: Option<ServerConfig>,
    /// `[client]` block; `None` when absent.
    pub client: Option<ClientConfig>,
    /// `[transparent]` block: the L3 client's own model; `None` when absent.
    pub transparent: Option<TransparentClientConfig>,
}

/// Which configuration model a client block was written in.
///
/// The two models share one validator because they share everything the
/// validator checks — addresses, identities, retries, data-plane defaults. What
/// they do not share is which service types are *legal*: a `[client]` service
/// forwards and may never be transparent, while every service of an L3 block
/// is a claim. Naming the model keeps that difference in one argument instead
/// of forking the rules.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ClientModel {
    /// `[client]`: services forward to a `local_addr`.
    Forwarding,
    /// `[transparent]`: services own their public address.
    Claiming,
}

/// One resolved session's identity and session-scoped settings, for the
/// duplicate-identity consistency check.
type SessionIdentitySeen = (
    String,
    String,
    Option<u64>,
    Option<u64>,
    CarrierPreference,
    usize,
);

impl ClientModel {
    /// What this model calls one entry, for messages about it. An L3 client
    /// writes `[transparent.claims.<name>]`, so calling its entries "services"
    /// would send a reader looking for a table they never wrote.
    const fn entry(self) -> &'static str {
        match self {
            Self::Forwarding => "service",
            Self::Claiming => "claim",
        }
    }

    /// The block this model's client-wide keys live in.
    const fn block(self) -> &'static str {
        match self {
            Self::Forwarding => "[client]",
            Self::Claiming => "[transparent]",
        }
    }
}

/// The minimum length of a status token accepted at load.
///
/// The generated token is 64 hex characters (256 bits); below this floor a
/// value is short enough to guess outright, and a status token is the whole
/// credential the read-only API asks for.
pub(crate) const MIN_STATUS_TOKEN_LEN: usize = 8;

/// Split a `host:port` endpoint into its host and port.
///
/// Bracketed IPv6 is `[addr]:port`; a bare IPv6 literal has no unambiguous
/// port separator and is refused like an address without a port.
fn split_host_port(addr: &str) -> Option<(&str, &str)> {
    if let Some(rest) = addr.strip_prefix('[') {
        let (host, tail) = rest.split_once(']')?;
        let port = tail.strip_prefix(':')?;
        return Some((host, port));
    }
    let (host, port) = addr.rsplit_once(':')?;
    if host.contains(':') {
        return None;
    }
    Some((host, port))
}

/// Check a `host:port` the runtime will dial or bind, before it is used.
///
/// The address may be a hostname, an IPv4 literal or a bracketed IPv6 literal;
/// what it cannot be is a value without a usable port. `what` names the key
/// the reader wrote, so the refusal points at the line they must edit. This is
/// the same parse the runtime asks of the address, so `--check` rejects what
/// startup would, and accepts the hostnames startup resolves.
fn validate_host_port(what: &str, addr: &str) -> Result<()> {
    let Some((host, port)) = split_host_port(addr) else {
        bail!("{what} is missing the port: {addr}");
    };
    if host.is_empty() {
        bail!("{what} is missing the host: {addr}");
    }
    match port.parse::<u16>() {
        Ok(0) => bail!("{what} port must not be 0"),
        Ok(_) => Ok(()),
        Err(_) => bail!("{what} has no usable port: {addr}"),
    }
}

/// How a TOML syntax error is shown: where it is and what kind it is, never
/// the source text around it.
///
/// `toml`'s own `Display` echoes the offending line, so a missing closing
/// quote in `private_key = "…` printed the secret — into `--check`'s
/// stderr and the hot-reload watcher's ERROR log. The location and kind are
/// what the reader needs; the line is what they already have open.
fn toml_syntax_diagnostic(input: &str, error: &toml::de::Error) -> String {
    match error.span() {
        Some(span) => {
            let (line, column) = line_and_column(input, span.start);
            format!(
                "TOML parse error at line {line}, column {column}: {}",
                error.message()
            )
        }
        None => format!("TOML parse error: {}", error.message()),
    }
}

/// The 1-based line and column of one byte offset in the source.
fn line_and_column(input: &str, offset: usize) -> (usize, usize) {
    let mut end = offset.min(input.len());
    while end > 0 && !input.is_char_boundary(end) {
        end -= 1;
    }
    let before = &input[..end];
    let line = before.bytes().filter(|byte| *byte == b'\n').count() + 1;
    let column = before.rsplit('\n').next().unwrap_or("").chars().count() + 1;
    (line, column)
}

/// A schema error message with every double-quoted value masked.
///
/// Schema errors are built on the parsed document, so they name the key path
/// but an `invalid type` message can quote the value it found. A secret
/// written in the wrong place must not come back out through the diagnostic.
fn mask_quoted_values(message: &str) -> String {
    let mut out = String::with_capacity(message.len());
    let mut chars = message.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '"' {
            out.push(c);
            continue;
        }
        out.push('"');
        out.push_str("MASKED");
        // Consume to the closing quote; a missing one masks the rest.
        let mut escaped = false;
        for next in chars.by_ref() {
            if escaped {
                escaped = false;
            } else if next == '\\' {
                escaped = true;
            } else if next == '"' {
                out.push('"');
                break;
            }
        }
    }
    out
}

impl Config {
    /// Parse and validate a config document. Crate-visible because the model
    /// modules' own tests go through it: it is the only thing that validates.
    pub(crate) fn from_str(s: &str) -> Result<Config> {
        // Read the schema marker before the strict typed parse so a version-1
        // file is told that its schema was removed instead of meeting a bare
        // unknown-field error first.
        // Parse diagnostics are built here instead of through `toml`'s own
        // `Display`: that one echoes the offending source line, and a
        // malformed `private_key` or `token` line would print the secret.
        let doc: toml::Value = toml::from_str(s)
            .map_err(|e| anyhow!("{}", toml_syntax_diagnostic(s, &e)))
            .with_context(|| "Failed to parse the config")?;
        match doc.get("config_version").and_then(toml::Value::as_integer) {
            Some(2) => {}
            Some(version) => {
                bail!("unsupported `config_version = {version}`; this build uses config schema 2")
            }
            None => bail!(
                "`config_version = 2` is required; the version-1 configuration schema was \
                 removed in v1.1.0"
            ),
        }
        let mut config: Config = Config::deserialize(doc)
            .map_err(|e| anyhow!("{}", mask_quoted_values(&e.to_string())))
            .with_context(|| "Failed to parse the config")?;
        resolve_secret_sources(&mut config)?;

        // The control channel's transport rule belongs to loading, not to
        // running: a file that cannot serve is not a loaded configuration, and
        // putting the check here is what makes every consumer of `from_str`
        // agree with the daemon — the fixtures, the doc examples, and a future
        // reader that parses a config to describe it.
        #[cfg(feature = "noise")]
        Config::validate_noise_material(&config)?;

        if config.transparent.is_some() && !transparent_client_supported() {
            bail!(
                "`[transparent]` carries whole IP packets through a TUN device, and {}",
                transparent_platform_reason(true)
            );
        }
        if let Some(server) = config.server.as_ref()
            && server.transparent.is_some()
            && !transparent_server_supported()
        {
            bail!(
                "`[server.transparent]` carries whole IP packets through a TUN device, and {}",
                transparent_platform_reason(false)
            );
        }

        // A device name this host can never create is a configuration that
        // cannot serve, so it is refused here with the key named instead of
        // at the first packet ("interface does not exist" would name the
        // wrong cause). Linux-only on purpose: the deployment page shows
        // every platform's device names, and the doc-example test parses all
        // of them on the running platform, so a macOS `utunN` rule enforced
        // at load would refuse the Linux recipes for a macOS reader.
        // macOS and Windows keep the rule at device creation.
        #[cfg(all(mh_l3, mh_linux))]
        {
            if let Some(transparent) = &config.transparent {
                crate::transparent::tun::validate_device_name(&transparent.tun)
                    .with_context(|| "`[transparent].tun`")?;
            }
            if let Some(transparent) = config.server.as_ref().and_then(|s| s.transparent.as_ref()) {
                crate::transparent::tun::validate_device_name(&transparent.tun)
                    .with_context(|| "`[server.transparent].tun`")?;
            }
        }

        if let Some(server) = config.server.as_mut() {
            Config::validate_server_config(server)?;
        }

        if let Some(client) = config.client.as_mut() {
            Config::validate_client_config(client, ClientModel::Forwarding)?;
        }

        // An L3 block is validated in its *lowered* shape, so both models go
        // through one set of rules about addresses, identities, retries and data
        // defaults; what differs between them is which service types are
        // legal, and that is the model argument.
        if let Some(transparent) = config.transparent.as_mut() {
            #[cfg(feature = "carrier")]
            Config::validate_claim_lanes(transparent)?;
            let mut lowered = transparent.lower();
            Config::validate_client_config(&mut lowered, ClientModel::Claiming)?;
            transparent.lowered = Some(Box::new(lowered));
        }

        if config.server.is_none() && config.client.is_none() && config.transparent.is_none() {
            Err(anyhow!(
                "Neither of `[server]`, `[client]` or `[transparent]` is defined"
            ))
        } else {
            Ok(config)
        }
    }

    /// The client block an L3 run executes on.
    ///
    /// The transparent block has no runtime of its own: it becomes the same
    /// `ClientConfig` a forwarding client uses (see
    /// [`TransparentClientConfig::lower`]), so this is the seam between "which
    /// model was written" and "which engine runs it".
    ///
    /// # Errors
    ///
    /// Fails when the config carries no `[transparent]` block, or when it was
    /// never validated — neither can happen through
    /// [`Config::from_str`], which fills the lowering in.
    pub fn into_l3_client(self) -> Result<Config> {
        let config_version = self.config_version;
        let Some(transparent) = self.transparent else {
            return Err(anyhow!(
                "Try to run as a transparent (L3) client, but the configuration is missing. \
                 Please add the `[transparent]` block"
            ));
        };
        let client = transparent.lowered.ok_or_else(|| {
            anyhow!("the `[transparent]` block was not validated before it was used")
        })?;
        Ok(Config {
            config_version,
            server: None,
            client: Some(*client),
            transparent: None,
        })
    }

    #[cfg(feature = "noise")]
    /// Validate every Noise key the configuration carries.
    ///
    /// The handshake is fixed KK, so each side needs its own private key and
    /// the peer's public key, both base64 32-byte Curve25519 values. Checking
    /// here — rather than at the first handshake — is what turns a typo into a
    /// start-up refusal that names the block; the control channel is always
    /// encrypted, so a file without usable keys could never serve anyway.
    pub(crate) fn validate_noise_material(config: &Config) -> Result<()> {
        if let Some(server) = &config.server {
            if !server.noise.private_key.is_empty() {
                Self::validate_noise_key(
                    "[server.noise]",
                    "private_key",
                    &server.noise.private_key,
                )?;
            }
            for (name, client) in &server.clients {
                if !client.public_key.is_empty() {
                    Self::validate_noise_key(
                        &format!("[server.clients.{name}]"),
                        "public_key",
                        &client.public_key,
                    )?;
                }
            }
        }
        if let Some(client) = &config.client {
            for (name, identity) in &client.identities {
                if !identity.private_key.is_empty() {
                    Self::validate_noise_key(
                        &format!("[client.identities.{name}]"),
                        "private_key",
                        &identity.private_key,
                    )?;
                }
            }
            for (name, profile) in &client.servers {
                let block = format!("[client.servers.{name}.noise]");
                if !profile.noise.public_key.is_empty() {
                    Self::validate_noise_key(&block, "public_key", &profile.noise.public_key)?;
                }
            }
        }
        if let Some(transparent) = &config.transparent {
            Self::validate_noise_block("[transparent.noise]", &transparent.noise.keys)?;
            for (name, claim) in &transparent.claims {
                if let Some(noise) = &claim.noise {
                    Self::validate_noise_overrides(
                        &format!("[transparent.claims.{name}.noise]"),
                        noise,
                    )?;
                }
            }
        }
        Ok(())
    }

    #[cfg(feature = "noise")]
    fn validate_noise_block(block: &str, keys: &NoiseConfig) -> Result<()> {
        Self::validate_noise_key(block, "public_key", &keys.public_key)?;
        Self::validate_noise_key(block, "private_key", &keys.private_key)
    }

    #[cfg(feature = "noise")]
    fn validate_noise_overrides(block: &str, noise: &ServiceNoiseConfig) -> Result<()> {
        if let Some(public_key) = noise.public_key.as_deref() {
            Self::validate_noise_key(block, "public_key", public_key)?;
        }
        if let Some(private_key) = &noise.private_key {
            Self::validate_noise_key(block, "private_key", private_key)?;
        }
        Ok(())
    }

    #[cfg(feature = "noise")]
    fn validate_noise_key(block: &str, key: &str, encoded: &str) -> Result<()> {
        #[cfg(feature = "noise")]
        {
            use base64::Engine;
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(encoded)
                .with_context(|| format!("{block}: {key} is not valid base64"))?;
            anyhow::ensure!(
                bytes.len() == 32,
                "{block}: {key} must decode to a 32-byte Curve25519 key, got {} bytes",
                bytes.len()
            );
        }
        #[cfg(not(feature = "noise"))]
        {
            let _ = (block, key, encoded);
        }
        Ok(())
    }

    fn validate_server_config(server: &mut ServerConfig) -> Result<()> {
        if server.noise.private_key.is_empty() {
            bail!("`[server.noise].private_key` must not be empty");
        }
        if server.clients.is_empty() {
            bail!(
                "the server has no client identities: add `[server.clients.<name>]` entries with \
                 a `public_key`"
            );
        }
        let mut seen: HashMap<String, String> = HashMap::new();
        for (name, client) in &server.clients {
            if client.public_key.is_empty() {
                bail!("`[server.clients.{name}].public_key` must not be empty");
            }
            if let Some(other) = seen.insert(client.public_key.clone(), name.clone()) {
                bail!(
                    "`[server.clients.{name}]` repeats the public key already used by \
                     `{other}`; a Noise identity must name one client"
                );
            }
        }

        if server.control.bind_addr.is_empty() {
            bail!("`[server.control].bind_addr` is required");
        }
        validate_host_port("`[server.control].bind_addr`", &server.control.bind_addr)?;

        #[cfg(feature = "multiplex")]
        if let Some(addr) = server.data.bind_addr.as_deref() {
            validate_host_port("`[server.data].bind_addr`", addr)?;
        }

        Ok(())
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one validation pass over every client identity, profile and service; \
                  splitting it would scatter the refusal order the messages depend on"
    )]
    fn validate_client_config(client: &mut ClientConfig, model: ClientModel) -> Result<()> {
        for (name, identity) in &client.identities {
            if identity.private_key.is_empty() {
                bail!("`[client.identities.{name}].private_key` must not be empty");
            }
        }
        for (name, profile) in &client.servers {
            if profile.identity.is_empty() {
                bail!(
                    "`[client.servers.{name}].identity` must name a `[client.identities.<name>]` \
                     entry"
                );
            }
            if !client.identities.contains_key(&profile.identity) {
                bail!(
                    "`[client.servers.{name}].identity` names `{}`, which is not defined under \
                     `[client.identities]`",
                    profile.identity
                );
            }
            if profile.control_addr.is_empty() {
                bail!("`[client.servers.{name}].control_addr` is required");
            }
            validate_host_port(
                &format!("`[client.servers.{name}].control_addr`"),
                &profile.control_addr,
            )?;
            if let Some(addr) = profile.data_addr.as_deref() {
                validate_host_port(&format!("`[client.servers.{name}].data_addr`"), addr)?;
            }
            #[cfg(feature = "multiplex")]
            if profile.tunnels == Some(0) {
                bail!("`[client.servers.{name}].tunnels` must be at least 1");
            }
            if profile.noise.public_key.is_empty() {
                bail!("`[client.servers.{name}.noise].public_key` must not be empty");
            }
        }

        // The status API is off unless asked for; asked for, it is a
        // credential-bearing listener, and half a credential is worse than
        // none. A status token is a bearer credential: it travels in one HTTP
        // header, so it must be one non-whitespace run of characters, and it
        // must not be short enough to guess outright.
        if let Some(status) = &client.status {
            let block = model.block();
            validate_host_port(&format!("`{block}.status.bind_addr`"), &status.bind_addr)?;
            if status.token.trim().is_empty() {
                bail!(
                    "`{block}.status.token` must not be empty: the status API answers without \
                     one for nobody"
                );
            }
            if status.token.chars().any(char::is_whitespace) {
                bail!(
                    "`{block}.status.token` must not contain whitespace: the status API reads \
                     it from an `Authorization: Bearer` header"
                );
            }
            let length = status.token.chars().count();
            if length < MIN_STATUS_TOKEN_LEN {
                bail!(
                    "`{block}.status.token` is too short: {length} character(s), and a status \
                     token must be at least {MIN_STATUS_TOKEN_LEN}; `molehill --gen-token` makes \
                     a 64-character one"
                );
            }
        }

        let entry = model.entry();
        for (name, service) in &client.services {
            if service.server.is_empty() {
                bail!(
                    "{entry} {name}: `server` is required: name a `[client.servers.<name>]` profile"
                );
            }
            if !client.servers.contains_key(&service.server) {
                bail!(
                    "{entry} {name}: unknown server profile `{}`; define \
                     `[client.servers.{}]` first",
                    service.server,
                    service.server
                );
            }
        }

        // Validate the entries: services in a `[client]` block, claims in a
        // `[transparent]` one. The word follows the model, because that is the
        // table the reader has in front of them.
        for (name, s) in &mut client.services {
            s.name.clone_from(name);

            // The public endpoint is client-declared and required.
            let bind: SocketAddr = s.remote_bind_addr.parse().with_context(|| {
                format!(
                    "{entry} {}: invalid `remote_bind_addr`: {:?}. It must be a socket address like \"0.0.0.0:6022\"",
                    name, s.remote_bind_addr
                )
            })?;
            if bind.port() == 0 {
                bail!("{entry} {name}: `remote_bind_addr` port must not be 0");
            }

            Config::validate_service_protocol(name, s, model)?;

            // Fill in runtime defaults.
            if matches!(s.service_type, ServiceType::Udp) {
                match s.max_udp_workers {
                    None => s.max_udp_workers = Some(DEFAULT_MAX_UDP_WORKERS),
                    Some(0) => bail!("{entry} {name}: max_udp_workers must be at least 1"),
                    Some(n) => {
                        s.max_udp_workers = Some(n.clamp(1, MAX_UDP_WORKERS_CAP));
                    }
                }
            }
            if s.udp_buffer_size.is_none() {
                s.udp_buffer_size =
                    Some(u16::try_from(DEFAULT_UDP_BUFFER_SIZE).unwrap_or(u16::MAX));
            } else if s.udp_buffer_size == Some(0) {
                bail!("{entry} {name}: udp_buffer_size must be greater than 0");
            }
        }

        Config::resolve_client_profiles(client, model)?;
        Config::validate_unique_endpoints(client, model)?;
        Ok(())
    }

    /// Refuse two enabled services of one client that would claim the same
    /// public endpoint on the same server.
    ///
    /// The server binds one listener per endpoint and rejects the loser when
    /// it registers, long after the file loaded. Checking here is what makes
    /// `--check` and startup agree with the runtime instead of discovering the
    /// conflict on a live session. The key is the server the profile dials
    /// (`control_addr`) plus the transport: the same endpoint on two different
    /// servers is not a conflict, and a TCP and a UDP service on one port are
    /// two sockets, not one. A disabled service is skipped because it never
    /// registers — the runtime would not reject it either.
    fn validate_unique_endpoints(client: &ClientConfig, model: ClientModel) -> Result<()> {
        let entry = model.entry();
        let mut services: Vec<&ClientServiceConfig> = client.services.values().collect();
        services.sort_by(|a, b| a.name.cmp(&b.name));
        let mut seen: HashMap<(String, String, SocketAddr), String> = HashMap::new();
        for service in services {
            if !service.is_enabled() {
                continue;
            }
            let profile = service.profile();
            let bind: SocketAddr = service.remote_bind_addr.parse().map_err(|_| {
                anyhow!(
                    "{entry} {}: invalid `remote_bind_addr`: {:?}",
                    service.name,
                    service.remote_bind_addr
                )
            })?;
            let transport = match service.service_type {
                ServiceType::Tcp => "tcp",
                ServiceType::Udp => "udp",
                ServiceType::Transparent => "transparent",
            };
            let key = (profile.control_addr.clone(), transport.to_owned(), bind);
            if let Some(other) = seen.get(&key) {
                if service.service_type == ServiceType::Transparent {
                    bail!(
                        "{entry} {} and {entry} {other} both claim {bind} on the server at {}; \
                         one address can name only one {entry}",
                        service.name,
                        profile.control_addr
                    );
                }
                bail!(
                    "{entry} {} and {entry} {other} both expose {bind} over {transport} on the \
                     server at {}; one public endpoint can belong to only one {entry}. Give \
                     them different `remote_bind_addr` values, or send them to different servers",
                    service.name,
                    profile.control_addr
                );
            }
            seen.insert(key, service.name.clone());
        }
        Ok(())
    }

    /// Turn the raw config into the effective profile every service runs on.
    ///
    /// Every service names a server profile; that profile names a host
    /// identity. Runtime code reads only the resolved form.
    fn resolve_client_profiles(client: &mut ClientConfig, model: ClientModel) -> Result<()> {
        let names: Vec<String> = client.services.keys().cloned().collect();
        let entry = model.entry();
        for name in names {
            let Some(service) = client.services.get(&name).cloned() else {
                continue;
            };
            let profile_name = service.server.clone();
            let raw = client.servers.get(&profile_name).ok_or_else(|| {
                anyhow!(
                    "{entry} {name}: unknown server profile `{profile_name}`; define \
                     `[client.servers.{profile_name}]` first"
                )
            })?;
            let private_key = client
                .identities
                .get(&raw.identity)
                .map(|identity| identity.private_key.clone())
                .filter(|key| !key.is_empty())
                .ok_or_else(|| {
                    anyhow!(
                        "{entry} {name}: server profile `{profile_name}` names identity `{}`, \
                         which has no `private_key`",
                        raw.identity
                    )
                })?;
            let control = raw.control_addr.clone();
            let data = raw
                .data_addr
                .clone()
                .filter(|addr| !addr.is_empty())
                .unwrap_or_else(|| control.clone());
            #[cfg(feature = "multiplex")]
            let tunnels = usize::from(raw.tunnels.unwrap_or(DEFAULT_MUX_TUNNELS))
                .clamp(1, usize::from(MAX_MUX_TUNNELS_CAP));
            let profile = ResolvedProfile {
                name: profile_name,
                control_addr: control,
                data_addr: data,
                enabled: raw.enabled.unwrap_or(true),
                #[cfg(feature = "multiplex")]
                tunnels,
                retry_backoff_max: raw.retry_backoff_max,
                heartbeat_timeout: raw.heartbeat_timeout,
                carrier: raw.carrier,
                noise: NoiseConfig {
                    public_key: raw.noise.public_key.clone(),
                    private_key,
                },
                data_enable: raw.noise.data_enable.unwrap_or(true),
            };
            if let Some(service) = client.services.get_mut(&name) {
                service.resolved_server = Some(Box::new(profile));
            }
        }
        let mut seen: HashMap<String, SessionIdentitySeen> = HashMap::new();
        for (name, service) in &client.services {
            let profile = service.profile();
            let identity = format!(
                "{}\u{0}{}\u{0}{}",
                profile.control_addr, profile.noise.public_key, &*profile.noise.private_key
            );
            #[cfg(feature = "multiplex")]
            let tunnels = profile.tunnels;
            #[cfg(not(feature = "multiplex"))]
            let tunnels = 0usize;
            let settings = (
                profile.retry_backoff_max,
                profile.heartbeat_timeout,
                profile.carrier,
                tunnels,
            );
            if let Some((other_name, other_service, retry, heartbeat, carrier, other_tunnels)) =
                seen.get(&identity)
            {
                if (*retry, *heartbeat, *carrier, *other_tunnels) != settings {
                    bail!(
                        "service {name} (profile `{}`) and service {other_service} (profile \
                         `{other_name}`) share one control session but disagree on \
                         session-scoped settings; put both on one profile",
                        profile.name
                    );
                }
            } else {
                seen.insert(
                    identity,
                    (
                        profile.name.clone(),
                        name.clone(),
                        profile.retry_backoff_max,
                        profile.heartbeat_timeout,
                        profile.carrier,
                        tunnels,
                    ),
                );
            }
        }
        Ok(())
    }

    /// Per-protocol service keys: what each protocol requires, and what it
    /// refuses because nothing would read it.
    ///
    /// The refusals are deliberate rather than lenient — a key that is
    /// accepted and ignored lets its writer believe a buffer or a worker count
    /// is in effect when nothing reads it.
    fn validate_service_protocol(
        name: &str,
        s: &mut ClientServiceConfig,
        model: ClientModel,
    ) -> Result<()> {
        let entry = model.entry();
        // Which service types a model may express is the whole of the
        // difference between them, and it is structural rather than a list of
        // refusals: a forwarding service may never own its public address (an
        // L3 client is a different run mode, with a different device and a
        // different table), and a claim has nothing to forward to.
        match (model, s.service_type) {
            (ClientModel::Forwarding, ServiceType::Transparent) => bail!(
                "{entry} {name}: `protocol = \"transparent\"` is not a forwarding protocol. An \
                 L3 client is its own run mode: move this service to a \
                 `[transparent.claims.{name}]` entry, and start the process with \
                 `molehill <config> --transparent`"
            ),
            (ClientModel::Claiming, ServiceType::Tcp | ServiceType::Udp) => bail!(
                "{entry} {name}: a `[transparent]` client claims public addresses; it has no \
                 forwarding services. Move this one to a `[client]` block in a config of its \
                 own, started as a client"
            ),
            (ClientModel::Claiming, ServiceType::Transparent) => {
                if !transparent_client_supported() {
                    bail!(
                        "{entry} {name}: `[transparent]` carries whole IP packets through a \
                         TUN device, and {}",
                        transparent_platform_reason(true)
                    );
                }
            }
            (ClientModel::Forwarding, ServiceType::Tcp | ServiceType::Udp) => {
                if s.local_addr.is_empty() {
                    let protocol = if s.service_type == ServiceType::Tcp {
                        "tcp"
                    } else {
                        "udp"
                    };
                    bail!("{entry} {name}: `local_addr` is required for a {protocol} service");
                }
                // `local_addr` is dialed, so it has to be a `host:port` the
                // client can use. A value without a usable port used to load,
                // register, and fail at the first visitor — a configuration
                // that cannot serve is not a loaded configuration, the same
                // rule the other addresses already follow.
                let Some((host, port)) = s.local_addr.rsplit_once(':') else {
                    bail!(
                        "{entry} {name}: `local_addr` is missing the port: {}. It must be a \
                         socket address like \"127.0.0.1:8080\"",
                        s.local_addr
                    );
                };
                if host.is_empty() {
                    bail!(
                        "{entry} {name}: `local_addr` is missing the host: {}",
                        s.local_addr
                    );
                }
                match port.parse::<u16>() {
                    Ok(0) => bail!("{entry} {name}: `local_addr` port must not be 0"),
                    Ok(_) => {}
                    Err(_) => bail!(
                        "{entry} {name}: `local_addr` has no usable port: {}",
                        s.local_addr
                    ),
                }
            }
        }

        // UDP-only keys on a TCP service are refused, not ignored: they
        // used to be accepted and silently dropped, which let a config's
        // owner believe a buffer or a worker count was in effect when
        // nothing read it. The message names the key and the protocol.
        if matches!(s.service_type, ServiceType::Tcp) {
            for (key, written) in [
                ("max_udp_workers", s.max_udp_workers.is_some()),
                ("udp_buffer_size", s.udp_buffer_size.is_some()),
            ] {
                if written {
                    bail!(
                        "{entry} {name}: `{key}` is only valid for a UDP service \
                         (`protocol = \"udp\"`), but this service is TCP. Remove the \
                         key, or declare the service as UDP"
                    );
                }
            }
        }

        Ok(())
    }

    /// Refuse a lane budget a transparent client cannot hold: one that cannot
    /// give every claim a connection of its own, or one above the cap.
    ///
    /// A claim's lane **is** a carrier connection — a transparent client never
    /// multiplexes — so a budget below the number of claims drawing on that
    /// carrier cannot be honoured: some claim would have no carrier at all. One
    /// lane per claim is therefore the floor, and the message names the count
    /// to write instead. The upper bound is a resource guard, not a pool
    /// ceiling: `tunnels` here is [`MAX_TRANSPARENT_LANES`], not
    /// [`MAX_MUX_TUNNELS_CAP`], and it applies to the budget the client
    /// resolves — the written one, or the default of [`DEFAULT_CLAIM_LANES`]
    /// per claim — so a claim count whose default exceeds it is refused with
    /// the same advice rather than silently dialled.
    ///
    /// Run on the L3 model's own block, before it is lowered: the key the
    /// message names is the one the reader wrote.
    #[cfg(feature = "carrier")]
    fn validate_claim_lanes(transparent: &TransparentClientConfig) -> Result<()> {
        if transparent.control.default_addr.is_empty() {
            bail!("`[transparent.control].default_addr` is required");
        }
        validate_host_port(
            "`[transparent.control].default_addr`",
            &transparent.control.default_addr,
        )?;
        if let Some(addr) = transparent.data.default_addr.as_deref() {
            validate_host_port("`[transparent.data].default_addr`", addr)?;
        }
        {
            let claims = transparent.claims();
            if claims == 0 {
                return Ok(());
            }
            let block = "[transparent.data]";
            let cap = usize::from(MAX_TRANSPARENT_LANES);
            let Some(written) = transparent.written_budget() else {
                let default = transparent.lane_budget();
                if default > cap {
                    let advice = if claims > cap {
                        format!(
                            "split the claims across clients: {claims} claims need one lane \
                             each, which is already above {cap}"
                        )
                    } else {
                        format!(
                            "write `{block}.tunnels = {cap}`, or split the claims across clients"
                        )
                    };
                    bail!(
                        "`{block}.tunnels` is not configured, and this client's {claims} claims \
                         default to {default} carrier connections ({claims} × \
                         {DEFAULT_CLAIM_LANES}), above the {cap} a transparent client may hold \
                         on one carrier; {advice}"
                    );
                }
                return Ok(());
            };
            if written > cap {
                bail!(
                    "`{block}.tunnels = {written}` is above the {cap} carrier connections a \
                     transparent client may hold on one carrier; lower it, or split the claims \
                     across clients"
                );
            }
            if written < claims {
                bail!(
                    "`{block}.tunnels = {written}` is below what this client's claims need: \
                     {claims} claim(s) draw on it, and a claim's lane is a connection of its own. \
                     Write `{block}.tunnels = {claims}` or more"
                );
            }
        }
        Ok(())
    }

    /// Load and validate the configuration from `path`.
    ///
    /// # Errors
    ///
    /// Fails when the file cannot be read, or when the parsed TOML violates
    /// validation rules (missing keys, invalid addresses, ...). The error
    /// message names the offending part of the file: the context line below
    /// points at the docs, and the cause is what the reader has to act on —
    /// which is why it is not replaced by a generic "invalid configuration".
    pub async fn from_file(path: &Path) -> Result<Config> {
        let s: String = fs::read_to_string(path)
            .await
            .with_context(|| format!("Failed to read the config {}", path.display()))?;
        Config::from_str(&s).map_err(|e| e.context(format!("Failed to load {}", path.display())))
    }
}

/// The KK key pairs the configs these tests build use.
///
/// The control channel is always KK, so a config a test builds by hand needs
/// both sides' keys: each host's private key and the peer's public key. These
/// are test keys, generated once and published here because a test has to be
/// reproducible; a deployment generates its own with molehill --genkey.
/// The client pair was generated with openssl genpkey -algorithm X25519.
#[cfg(test)]
pub(crate) const TEST_SERVER_PRIVATE: &str = "kQiSRtS3bs8BoGCJYgFnl1FLrTG1lV53Dj8jSjmg8tE=";
#[cfg(test)]
pub(crate) const TEST_SERVER_PUBLIC: &str = "mEnUEACy9UrTBmwoCJb6fcKWBRdvfD9XzuBVsroOLFg=";
#[cfg(test)]
pub(crate) const TEST_CLIENT_PRIVATE: &str = "8JlJQXXN0lFqz5ghIjJRq3bfRiCDKJHuXxbfu5jIxWE=";
#[cfg(test)]
pub(crate) const TEST_CLIENT_PUBLIC: &str = "zDdpcSQP+7Y5Mr+7UdEZMkz3gO6NGbQ1hko8/yt5knE=";

/// config with the KK blocks appended.
///
/// Which block is added follows the config's own shape: `[server.noise]` when
/// it carries a `[server]`, and `[transparent.noise]` for the L3 table. A
/// forwarding `[client]` has no client-wide Noise table any more: its keys
/// live on an identity and a server profile, so a fixture writes them itself
/// (see [`client_config`], which builds the whole new-model skeleton). A test
/// that asserts on the key rules itself does not call this.
#[cfg(test)]
pub(crate) fn with_noise(config: impl AsRef<str>) -> String {
    let config = config.as_ref();
    let mut out = config.trim_end().to_owned();
    if config.contains("[server]") && !config.contains("[server.noise]") {
        out.push_str("\n\n[server.noise]\nprivate_key = \"");
        out.push_str(TEST_SERVER_PRIVATE);
        out.push_str("\"\n");
    }
    if config.contains("[transparent]") && !config.contains("[transparent.noise]") {
        out.push_str("\n\n[transparent.noise]\npublic_key = \"");
        out.push_str(TEST_SERVER_PUBLIC);
        out.push_str("\"\nprivate_key = \"");
        out.push_str(TEST_CLIENT_PRIVATE);
        out.push_str("\"\n");
    }
    out
}

/// A schema-2 forwarding client around `services` (the
/// `[client.services.<name>]` blocks, already carrying `server = "edge"`):
/// the host identity, the server profile it dials and the required
/// `config_version = 2` are all supplied here, so a test body states only the
/// part it is about.
#[cfg(test)]
pub(crate) fn client_config(services: &str) -> String {
    format!(
        r#"
config_version = 2

[client.identities.host]
private_key = "{TEST_CLIENT_PRIVATE}"

[client.servers.edge]
control_addr = "example.com:2333"
identity = "host"

[client.servers.edge.noise]
public_key = "{TEST_SERVER_PUBLIC}"

{services}
"#
    )
}

/// The `[server.clients.<name>]` entry that authorizes [`TEST_CLIENT_PUBLIC`],
/// matching `client_config`/`with_noise` fixtures.
#[cfg(test)]
pub(crate) const TEST_SERVER_CLIENT: &str = r#"
[server.clients.laptop]
public_key = "zDdpcSQP+7Y5Mr+7UdEZMkz3gO6NGbQ1hko8/yt5knE="
"#;

#[cfg(test)]
mod tests {
    #![expect(
        clippy::unwrap_used,
        clippy::expect_used,
        reason = "tests unwrap values they just constructed, and expect on the \
                  construction's result"
    )]
    // A fixture that names a feature the directive does not know is a typo,
    // and retiring a fixture silently is the failure mode the directive exists
    // to prevent — the test's failure path is a panic (AGENTS.md §2).
    #![expect(
        clippy::panic,
        reason = "a malformed `# requires:` directive must fail the test"
    )]
    use super::*;
    // Only the defaults-pinning test needs these (and the tunnels/streams
    // group exists only with the multiplex feature); at file scope the
    // feature-minimal build warns about unused imports.
    #[cfg(feature = "multiplex")]
    use crate::common::constants::DEFAULT_MUX_MAX_STREAMS;
    use crate::transport::{DEFAULT_KEEPALIVE_INTERVAL, DEFAULT_KEEPALIVE_SECS};
    use std::{fs, path::PathBuf};

    use anyhow::Result;

    /// Whether a fixture's declared feature is compiled in.
    ///
    /// A fixture exercises the schema of the build it is run in, and parts of
    /// that schema are feature-gated: a server profile's `tunnels` and the
    /// `[server.data]` block need `multiplex`, so a fixture carrying them is
    /// meaningless — and parses as *unknown field* — in the
    /// `--no-default-features --features server,client` leg CI runs
    /// (AGENTS.md §11). Such a fixture says so on a leading comment line, the
    /// way an invalid fixture declares `# expect:`:
    ///
    /// ```toml
    /// # requires: multiplex
    /// ```
    ///
    /// The skip is reported rather than silent, and an unknown feature name is
    /// a hard failure: a typo in the directive must not quietly retire a
    /// fixture.
    fn fixture_is_available(text: &str, name: &str) -> bool {
        let Some(required) = text
            .lines()
            .take_while(|l| l.starts_with('#'))
            .find_map(|l| l.strip_prefix("# requires: "))
        else {
            return true;
        };
        match required.trim() {
            "multiplex" => {
                let available = cfg!(feature = "multiplex");
                if !available {
                    println!("  skip {name}: needs the `multiplex` feature");
                }
                available
            }
            "transparent" => {
                let available = cfg!(feature = "transparent");
                if !available {
                    println!("  skip {name}: needs the `transparent` feature");
                }
                available
            }
            "transparent-client" => {
                let available = transparent_client_supported();
                if !available {
                    println!(
                        "  skip {name}: needs a Linux/macOS build with the `transparent` feature"
                    );
                }
                available
            }
            "transparent-server" => {
                let available = transparent_server_supported();
                if !available {
                    println!(
                        "  skip {name}: needs a Linux/macOS/Windows build with the `transparent` feature"
                    );
                }
                available
            }
            other => panic!("{name}: unknown feature {other:?} in `# requires:`"),
        }
    }

    fn list_config_files<T: AsRef<Path>>(root: T) -> Result<Vec<PathBuf>> {
        let mut files = Vec::new();
        for entry in fs::read_dir(root)? {
            let entry = entry?;
            let path = entry.path();
            if path.is_file() {
                files.push(path);
            } else if path.is_dir() {
                files.append(&mut list_config_files(path)?);
            }
        }
        Ok(files)
    }

    /// Extract every fenced `toml` code block from a markdown file: the
    /// configuration examples live as code blocks in the docs and the
    /// READMEs since the examples/ directory was folded into the
    /// documentation, and the test keeps validating that every shipped
    /// example parses.
    /// Stand in for the `<…>` placeholders a prose example uses for an
    /// address the reader has to supply.
    ///
    /// Deployment's L3 recipe writes `<public-ip>` and `<server-address>`,
    /// which is right for a reader and unparsable for the loader. A block is
    /// only an example if the reader's own values work, so the check fills
    /// them in rather than skipping the block — a config that stopped
    /// *parsing* is exactly the drift this test exists to catch, and a
    /// placeholder is the one part of it that is not.
    #[cfg(feature = "multiplex")]
    fn doc_placeholders(block: &str) -> String {
        block
            .replace("<server-address>", "203.0.113.5")
            .replace("<public-ip>", "198.51.100.7")
    }

    /// Only used by the `multiplex`-gated doc-example test, so it shares
    /// that gate (a cfg-gated consumer must not leave it as dead code).
    #[cfg(feature = "multiplex")]
    fn doc_toml_blocks(path: &str) -> Result<Vec<String>> {
        let s = fs::read_to_string(path)?;
        let mut blocks = Vec::new();
        let mut in_block = false;
        let mut cur = String::new();
        for line in s.lines() {
            if line.trim_start().starts_with("```toml") {
                in_block = true;
                cur.clear();
            } else if in_block && line.trim_start().starts_with("```") {
                in_block = false;
                if !cur.trim().is_empty() {
                    blocks.push(doc_placeholders(&cur));
                }
            } else if in_block {
                cur.push_str(line);
                cur.push('\n');
            }
        }
        Ok(blocks)
    }

    // The documented examples target the default build: a server profile's
    // `tunnels` and the `[server.data]` block exist only behind the `multiplex`
    // feature, so this gate runs in the default and multiplex legs and is
    // skipped in feature-minimal legs.
    //
    // Every markdown file that ships a config example is checked — the
    // two READMEs and both configuration pages. Covering only the English
    // page let the Chinese mirror and the quick-start examples drift
    // silently (a renamed key would ship unparsed); the zh mirrors are
    // translated copies, so the same parse contract applies to them.
    #[test]
    #[cfg(feature = "multiplex")]
    fn test_doc_example_config() -> Result<()> {
        const DOC_FILES: [&str; 6] = [
            "docs/configuration.md",
            "docs/configuration.zh.md",
            "docs/deployment.md",
            "docs/deployment.zh.md",
            "README.md",
            "README.zh.md",
        ];
        let mut total = 0;
        for path in DOC_FILES {
            let blocks = doc_toml_blocks(path)?;
            assert!(!blocks.is_empty(), "no toml code blocks found in {path}");
            for b in &blocks {
                // An L3 client example can only be validated where the
                // client is supported. Elsewhere the refusal is the contract,
                // so the block is skipped rather than read as drift — every
                // other block on the page is still checked.
                if (!transparent_client_supported() && b.contains("[transparent]"))
                    || (!transparent_server_supported() && b.contains("[server.transparent]"))
                {
                    continue;
                }
                Config::from_str(b).map_err(|e| anyhow::anyhow!("{path}: {e:#}"))?;
                total += 1;
            }
        }
        assert!(total >= DOC_FILES.len(), "expected several examples");
        Ok(())
    }

    #[test]
    fn test_valid_config() -> Result<()> {
        let paths = list_config_files("tests/config_test/valid_config")?;
        for p in paths {
            let name = p.display().to_string();
            let s = fs::read_to_string(&p)?;
            if !fixture_is_available(&s, &name) {
                continue;
            }
            Config::from_str(&s)
                .with_context(|| format!("{name} is a valid fixture but was rejected"))?;
        }
        Ok(())
    }

    /// Every fixture under `tests/config_test/invalid_config` must fail for
    /// the reason it names. A fixture that only asserts `is_err()` passes for
    /// the wrong reason the moment one of its fields becomes required — two
    /// of them did exactly that (both failed on a missing `remote_bind_addr`
    /// instead of the proxy/host-port defect they document). The fixture
    /// declares its expectation on its first line as `# expect: <substring>`,
    /// and the error has to contain it.
    /// The documented defaults are part of the user-facing contract: a change
    /// to one of these constants silently changes what every existing config
    /// means, so each is pinned here against the value the documentation
    /// states. If a default has to move, this test moves with it and the
    /// configuration pages change in the same commit (AGENTS.md §3).
    #[test]
    // A literal `assert_eq!(CONST, 30)` is folded to a constant and
    // `assertions_on_constants` rightly flags it. Pinning the *documented*
    // number is the point here, so the constant is passed through
    // `black_box`: the assertion still compares the real value at run time,
    // it is simply no longer a compile-time tautology.
    fn test_documented_defaults_are_pinned() {
        assert_eq!(
            crate::common::constants::heartbeat_interval_for(0),
            30,
            "server heartbeats"
        );
        assert_eq!(
            std::hint::black_box(DEFAULT_MAX_UDP_WORKERS),
            2,
            "max_udp_workers"
        );
        assert_eq!(
            std::hint::black_box(MAX_UDP_WORKERS_CAP),
            64,
            "the max_udp_workers clamp"
        );
        assert_eq!(
            std::hint::black_box(DEFAULT_UDP_BUFFER_SIZE),
            2048,
            "udp_buffer_size"
        );
        assert_eq!(
            std::hint::black_box(crate::common::constants::UDP_QUEUE_SIZE),
            1024,
            "the UDP queue depth"
        );
        assert_eq!(
            crate::common::constants::udp_lifetime(std::time::Duration::ZERO),
            std::time::Duration::from_secs(30),
            "the UDP mapping lifetime floor"
        );
        assert_eq!(
            std::hint::black_box(DEFAULT_KEEPALIVE_SECS),
            20,
            "tcp keepalive"
        );
        assert_eq!(
            std::hint::black_box(DEFAULT_KEEPALIVE_INTERVAL),
            8,
            "tcp keepalive interval"
        );
        #[cfg(feature = "multiplex")]
        {
            assert_eq!(
                std::hint::black_box(DEFAULT_MUX_MAX_STREAMS),
                64,
                "streams per tunnel"
            );
            assert_eq!(
                std::hint::black_box(DEFAULT_MUX_TUNNELS),
                4,
                "the carrier's tunnel count"
            );
            assert_eq!(
                std::hint::black_box(MAX_MUX_TUNNELS_CAP),
                64,
                "the tunnel count clamp"
            );
        }
    }

    /// The operator's valve defaults to "no cap": `0` and an absent key mean
    /// the same thing, and neither refuses a tunnel.
    #[cfg(feature = "multiplex")]
    #[test]
    fn test_max_tunnels_defaults_to_the_fd_derived_cap() {
        let config = format!(
            r#"
config_version = 2

[server]
allow_ports = ["5202"]

[server.control]
bind_addr = "0.0.0.0:2333"
{TEST_SERVER_CLIENT}
"#
        );
        let cfg = Config::from_str(&with_noise(config)).unwrap();
        assert_eq!(
            cfg.server.unwrap().max_tunnels(),
            crate::common::constants::max_tunnels_for(crate::common::constants::soft_nofile()),
            "an unwritten valve follows the open-file limit"
        );

        for (written, expected) in [("0", 0usize), ("6", 6usize)] {
            let config = format!(
                r#"
config_version = 2

[server]
allow_ports = ["5202"]

[server.control]
bind_addr = "0.0.0.0:2333"

[server.data]
max_tunnels = {written}
{TEST_SERVER_CLIENT}
"#
            );
            let cfg = Config::from_str(&with_noise(config)).unwrap();
            assert_eq!(
                cfg.server.unwrap().max_tunnels(),
                expected,
                "a written valve is the cap, including 0 = unlimited"
            );
        }
    }

    /// `[server.transparent]` is opt-in, and the *table's presence* is the
    /// switch: a server that never mentions it parses to `None` rather than to
    /// a default device it would then be willing to attach. Inside the table
    /// the device name keeps its default, because writing the table already is
    /// the operator's decision.
    #[cfg(feature = "transparent")]
    #[test]
    fn test_server_transparent_is_opt_in() {
        let without = format!(
            r#"
config_version = 2

[server]

[server.control]
bind_addr = "0.0.0.0:2333"
{TEST_SERVER_CLIENT}
"#
        );
        let cfg = Config::from_str(&with_noise(without)).unwrap();
        assert!(
            cfg.server.unwrap().transparent.is_none(),
            "a server that does not mention transparent must not be armed for it"
        );

        let with = format!(
            r#"
config_version = 2

[server]

[server.control]
bind_addr = "0.0.0.0:2333"
{TEST_SERVER_CLIENT}
[server.transparent]
"#
        );
        let cfg = Config::from_str(&with_noise(with)).unwrap();
        assert_eq!(
            cfg.server.unwrap().transparent.map(|t| t.tun).as_deref(),
            Some(default_tun_name().as_str()),
            "writing the table is the decision; the device name still defaults"
        );
    }

    /// Windows can serve transparent clients but cannot be one: the client's
    /// replies need source-address policy routing, which Windows does not
    /// expose. The refusal names the supported alternative rather than saying
    /// "unsupported platform".
    #[cfg(mh_windows)]
    #[test]
    fn a_windows_transparent_client_is_refused_with_the_wsl2_path() {
        let config = r#"
config_version = 2

[transparent]
tun = "utun0"

[transparent.control]
default_addr = "example.com:2333"

[transparent.claims.web]
remote_bind_addr = "10.99.0.1:8443"
"#;
        let err = Config::from_str(&with_noise(config)).unwrap_err();
        let msg = format!("{err:#}");
        assert!(msg.contains("WSL2"), "{msg}");
        assert!(msg.contains("source-address policy routing"), "{msg}");
    }

    #[cfg(mh_windows)]
    #[test]
    fn a_windows_server_can_serve_transparent_clients() {
        let config = format!(
            r#"
config_version = 2

[server]

[server.control]
bind_addr = "0.0.0.0:2333"
{TEST_SERVER_CLIENT}
[server.transparent]
tun = "molehill0"
"#
        );
        let cfg = Config::from_str(&with_noise(config)).unwrap();
        assert_eq!(
            cfg.server.unwrap().transparent.map(|t| t.tun).as_deref(),
            Some("molehill0")
        );
    }

    #[test]
    fn test_invalid_config() -> Result<()> {
        let paths = list_config_files("tests/config_test/invalid_config")?;
        assert!(!paths.is_empty(), "no invalid-config fixtures found");
        for p in paths {
            let name = p.display();
            let s = fs::read_to_string(&p)?;
            if !fixture_is_available(&s, &name.to_string()) {
                continue;
            }
            let expected = s.lines().find_map(|l| l.strip_prefix("# expect: "));
            let Err(err) = Config::from_str(&s) else {
                anyhow::bail!("{name} parsed, but it is an invalid fixture");
            };
            if let Some(needle) = expected {
                let msg = format!("{err:#}");
                assert!(
                    msg.contains(needle),
                    "{name}: expected an error containing {needle:?}, got: {msg}"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn test_validate_server_config() {
        // No client identities: every server needs at least one
        // `[server.clients.<name>]` entry, the only way a client authenticates.
        let mut cfg = ServerConfig {
            control: ServerControlConfig {
                bind_addr: "0.0.0.0:2333".into(),
                ..Default::default()
            },
            noise: ServerNoiseConfig {
                private_key: TEST_SERVER_PRIVATE.into(),
            },
            ..Default::default()
        };
        let err = format!(
            "{:#}",
            Config::validate_server_config(&mut cfg).unwrap_err()
        );
        assert!(err.contains("no client identities"), "{err}");

        // A client entry with an empty public key is refused.
        let entry = |public_key: &str| ServerClientConfig {
            public_key: public_key.into(),
            ..Default::default()
        };
        let mut cfg = ServerConfig {
            control: ServerControlConfig {
                bind_addr: "0.0.0.0:2333".into(),
                ..Default::default()
            },
            noise: ServerNoiseConfig {
                private_key: TEST_SERVER_PRIVATE.into(),
            },
            clients: HashMap::from([("laptop".into(), entry(TEST_CLIENT_PUBLIC))]),
            ..Default::default()
        };
        assert!(Config::validate_server_config(&mut cfg).is_ok());

        cfg.clients.insert("laptop".into(), entry(""));
        let err = format!(
            "{:#}",
            Config::validate_server_config(&mut cfg).unwrap_err()
        );
        assert!(err.contains("public_key"), "{err}");

        // The private key is required: the control channel is never plain.
        cfg.clients
            .insert("laptop".into(), entry(TEST_CLIENT_PUBLIC));
        cfg.noise.private_key = "".into();
        let err = format!(
            "{:#}",
            Config::validate_server_config(&mut cfg).unwrap_err()
        );
        assert!(err.contains("[server.noise].private_key"), "{err}");
    }

    #[test]
    fn test_port_range() {
        assert!(PortRange::parse("8080").is_ok_and(|r| r.contains(8080) && !r.contains(8081)));
        let r = PortRange::parse("6000 - 6999").unwrap();
        assert!(r.contains(6000) && r.contains(6999) && !r.contains(5999) && !r.contains(7000));
        assert!(PortRange::parse("").is_err());
        assert!(PortRange::parse("6999-6000").is_err());
        assert!(PortRange::parse("a-b").is_err());
        assert_eq!(PortRange { start: 80, end: 80 }.to_string(), "80");
        assert_eq!(
            PortRange {
                start: 6000,
                end: 6999
            }
            .to_string(),
            "6000-6999"
        );
    }

    #[test]
    fn test_validate_client_config() -> Result<()> {
        let mut cfg = ClientConfig {
            identities: HashMap::from([(
                "host".into(),
                ClientIdentityConfig {
                    private_key: TEST_CLIENT_PRIVATE.into(),
                },
            )]),
            servers: HashMap::from([(
                "edge".into(),
                ServerProfile {
                    control_addr: "example.com:2333".into(),
                    identity: "host".into(),
                    noise: ProfileNoiseConfig {
                        public_key: TEST_SERVER_PUBLIC.into(),
                        data_enable: None,
                    },
                    ..Default::default()
                },
            )]),
            ..Default::default()
        };

        let svc = |remote_bind_addr: &str| ClientServiceConfig {
            service_type: ServiceType::Udp,
            name: "foo1".into(),
            server: "edge".into(),
            local_addr: "127.0.0.1:80".into(),
            remote_bind_addr: remote_bind_addr.to_string(),
            ..Default::default()
        };

        // Missing remote_bind_addr (empty string does not parse)
        cfg.services.insert("foo1".into(), svc(""));
        assert!(Config::validate_client_config(&mut cfg, ClientModel::Forwarding).is_err());

        // Invalid remote_bind_addr (missing port)
        cfg.services.insert("foo1".into(), svc("0.0.0.0"));
        assert!(Config::validate_client_config(&mut cfg, ClientModel::Forwarding).is_err());

        // Port 0 is rejected
        cfg.services.insert("foo1".into(), svc("0.0.0.0:0"));
        assert!(Config::validate_client_config(&mut cfg, ClientModel::Forwarding).is_err());

        // A valid config passes and gets its runtime defaults filled in
        cfg.services.insert("foo1".into(), svc("0.0.0.0:6081"));
        Config::validate_client_config(&mut cfg, ClientModel::Forwarding)?;
        let s = cfg.services.get("foo1").unwrap();
        assert_eq!(s.max_udp_workers, Some(DEFAULT_MAX_UDP_WORKERS));
        assert_eq!(
            s.udp_buffer_size,
            Some(u16::try_from(DEFAULT_UDP_BUFFER_SIZE).unwrap())
        );
        assert_eq!(
            s.profile().control_addr,
            "example.com:2333",
            "the service resolves its server profile to a session"
        );

        Ok(())
    }

    #[test]
    fn test_v2_server_profiles_resolve_session_settings() -> Result<()> {
        // `tunnels` is a multiplex-only field, so the fixture writes it only
        // where the feature exists; everything else is schema-independent.
        let tunnels = if cfg!(feature = "multiplex") {
            "tunnels = 6"
        } else {
            ""
        };
        let config = format!(
            r#"
config_version = 2

[client.identities.host]
private_key = "{TEST_CLIENT_PRIVATE}"

[client.servers.edge]
control_addr = "203.0.113.10:2333"
data_addr = "203.0.113.10:2343"
identity = "host"
{tunnels}
retry_backoff_max = 12
heartbeat_timeout = 45
carrier = "tcp"

[client.servers.edge.noise]
public_key = "{TEST_SERVER_PUBLIC}"
data_enable = false

[client.services.ssh]
server = "edge"
protocol = "tcp"
local_addr = "127.0.0.1:22"
remote_bind_addr = "0.0.0.0:5202"
"#
        );
        let parsed = Config::from_str(&config)?;
        let client = parsed.client.as_ref().expect("a client block");
        let service = client.services.get("ssh").expect("the ssh service");
        let profile = service.profile();
        assert_eq!(profile.name, "edge");
        assert_eq!(profile.control_addr, "203.0.113.10:2333");
        assert_eq!(profile.data_addr, "203.0.113.10:2343");
        #[cfg(feature = "multiplex")]
        assert_eq!(profile.tunnels, 6);
        assert_eq!(profile.retry_backoff_max, Some(12));
        assert_eq!(profile.heartbeat_timeout, Some(45));
        assert_eq!(profile.carrier, CarrierPreference::Tcp);
        assert!(!profile.data_enable);
        assert_eq!(&*profile.noise.private_key, TEST_CLIENT_PRIVATE);
        assert_eq!(profile.noise.public_key, TEST_SERVER_PUBLIC);
        assert!(service.is_enabled());
        Ok(())
    }

    #[test]
    fn test_v2_profile_defaults_data_addr_to_control_and_enabled_service() -> Result<()> {
        let config = format!(
            r#"
config_version = 2

[client.identities.host]
private_key = "{TEST_CLIENT_PRIVATE}"

[client.servers.edge]
control_addr = "203.0.113.10:2333"
identity = "host"

[client.servers.edge.noise]
public_key = "{TEST_SERVER_PUBLIC}"

[client.services.ssh]
server = "edge"
enabled = false
local_addr = "127.0.0.1:22"
remote_bind_addr = "0.0.0.0:5202"
"#
        );
        let parsed = Config::from_str(&config)?;
        let service = parsed
            .client
            .as_ref()
            .and_then(|client| client.services.get("ssh"))
            .expect("the ssh service");
        assert!(!service.is_enabled());
        let profile = service.profile();
        assert_eq!(profile.data_addr, "203.0.113.10:2333");
        assert!(profile.data_enable, "data encryption defaults to on");
        Ok(())
    }

    #[test]
    fn a_disabled_profile_disables_its_services() -> Result<()> {
        let config = format!(
            r#"
config_version = 2

[client.identities.host]
private_key = "{TEST_CLIENT_PRIVATE}"

[client.servers.edge]
control_addr = "203.0.113.10:2333"
identity = "host"
enabled = false

[client.servers.edge.noise]
public_key = "{TEST_SERVER_PUBLIC}"

[client.services.ssh]
server = "edge"
local_addr = "127.0.0.1:22"
remote_bind_addr = "0.0.0.0:5202"
"#
        );
        let parsed = Config::from_str(&config)?;
        let service = parsed
            .client
            .as_ref()
            .and_then(|client| client.services.get("ssh"))
            .expect("the ssh service");
        assert!(
            !service.is_enabled(),
            "a disabled profile keeps its services declared but not started"
        );
        Ok(())
    }

    #[test]
    fn test_config_version_2_is_required() {
        // The v1 client shape (client-wide control/noise, a profile without an
        // identity) is refused for the missing version first: there is no
        // compatibility path left to test the old fields against.
        let config = format!(
            r#"
[client]

[client.control]
default_addr = "127.0.0.1:2333"

[client.noise]
public_key = "{TEST_SERVER_PUBLIC}"
private_key = "{TEST_CLIENT_PRIVATE}"

[client.servers.edge]
control_addr = "127.0.0.1:2334"

[client.servers.edge.noise]
public_key = "{TEST_SERVER_PUBLIC}"

[client.services.ssh]
server = "edge"
local_addr = "127.0.0.1:22"
remote_bind_addr = "0.0.0.0:5202"
"#
        );
        let error = format!("{:#}", Config::from_str(&config).unwrap_err());
        assert!(
            error.contains("config_version = 2"),
            "the version must be named: {error}"
        );

        // A v2 file whose fields were dropped entirely (no top-level
        // defaults, no profile fields) is still refused by name once the
        // version is present.
        let v2 = format!("config_version = 2\n{config}");
        let error = format!("{:#}", Config::from_str(&v2).unwrap_err());
        assert!(
            error.contains("unknown field") || error.contains("identity"),
            "the old fields have no home in schema 2: {error}"
        );

        // Any version other than 2 is refused too, not read as some other
        // schema.
        let versioned = format!(
            r#"
config_version = 3

[client.identities.host]
private_key = "{TEST_CLIENT_PRIVATE}"

[client.servers.edge]
control_addr = "203.0.113.10:2333"
identity = "host"

[client.servers.edge.noise]
public_key = "{TEST_SERVER_PUBLIC}"

[client.services.ssh]
server = "edge"
local_addr = "127.0.0.1:22"
remote_bind_addr = "0.0.0.0:5202"
"#
        );
        let error = format!("{:#}", Config::from_str(&versioned).unwrap_err());
        assert!(
            error.contains("unsupported `config_version = 3`"),
            "an unknown version is refused by number: {error}"
        );
    }

    #[test]
    fn a_service_cannot_override_its_server_profiles_session_keys() {
        // A service names one server profile and nothing else: the keys a
        // session shares (`remote_addr`, `retry_backoff_max`) live on the
        // profile, so a service that writes them is refused as an unknown
        // field rather than silently overridden.
        for (key, value) in [
            ("remote_addr", "203.0.113.11:2333"),
            ("retry_backoff_max", "5"),
        ] {
            let config = format!(
                r#"
config_version = 2

[client.identities.host]
private_key = "{TEST_CLIENT_PRIVATE}"

[client.servers.edge]
control_addr = "203.0.113.10:2333"
identity = "host"

[client.servers.edge.noise]
public_key = "{TEST_SERVER_PUBLIC}"

[client.services.ssh]
server = "edge"
local_addr = "127.0.0.1:22"
remote_bind_addr = "0.0.0.0:5202"
{key} = "{value}"
"#
            );
            let error = format!("{:#}", Config::from_str(&config).unwrap_err());
            assert!(
                error.contains("unknown field") && error.contains(key),
                "`{key}` has no home on a service: {error}"
            );
        }

        let nested = format!(
            r#"
config_version = 2

[client.identities.host]
private_key = "{TEST_CLIENT_PRIVATE}"

[client.servers.edge]
control_addr = "203.0.113.10:2333"
identity = "host"

[client.servers.edge.noise]
public_key = "{TEST_SERVER_PUBLIC}"

[client.services.ssh]
server = "edge"
local_addr = "127.0.0.1:22"
remote_bind_addr = "0.0.0.0:5202"

[client.services.ssh.noise]
data_enable = false
"#
        );
        let error = format!("{:#}", Config::from_str(&nested).unwrap_err());
        assert!(
            error.contains("unknown field") && error.contains("noise"),
            "a service has no noise table of its own: {error}"
        );
    }

    #[test]
    fn test_v2_server_clients_authorize_by_public_key() -> Result<()> {
        let config = format!(
            r#"
config_version = 2

[server]
allow_ports = ["5202"]

[server.control]
bind_addr = "0.0.0.0:2333"

[server.noise]
private_key = "{TEST_SERVER_PRIVATE}"

[server.clients.laptop]
public_key = "{TEST_CLIENT_PUBLIC}"
allow_ports = ["5202"]
"#
        );
        let parsed = Config::from_str(&config)?;
        let server = parsed.server.as_ref().expect("a server block");
        assert_eq!(server.clients.len(), 1);
        let laptop = server.clients.get("laptop").expect("the laptop client");
        assert_eq!(laptop.public_key, TEST_CLIENT_PUBLIC);
        assert!(
            laptop
                .allow_ports
                .as_ref()
                .is_some_and(|ports| ports.iter().any(|range| range.contains(5202))),
            "the matched client entry carries the port whitelist"
        );
        Ok(())
    }

    #[test]
    fn test_v2_server_clients_reject_duplicate_keys_and_absence() {
        let config = format!(
            r#"
config_version = 2

[server.control]
bind_addr = "0.0.0.0:2333"

[server.noise]
private_key = "{TEST_SERVER_PRIVATE}"

[server.clients.one]
public_key = "{TEST_CLIENT_PUBLIC}"

[server.clients.two]
public_key = "{TEST_CLIENT_PUBLIC}"
"#
        );
        let error = format!("{:#}", Config::from_str(&config).unwrap_err());
        assert!(error.contains("repeats the public key"), "{error}");

        // The v1 server-wide credential is gone: without any client entry
        // the server has nobody to authenticate.
        let no_clients = format!(
            r#"
config_version = 2

[server]
allow_ports = ["5202"]

[server.control]
bind_addr = "0.0.0.0:2333"

[server.noise]
private_key = "{TEST_SERVER_PRIVATE}"
"#
        );
        let error = format!("{:#}", Config::from_str(&no_clients).unwrap_err());
        assert!(error.contains("no client identities"), "{error}");

        // The v1 server shape (a server-wide public_key) is refused for the
        // missing version, and still has no home at v2.
        let v1 = format!(
            r#"
[server]

[server.control]
bind_addr = "0.0.0.0:2333"

[server.noise]
private_key = "{TEST_SERVER_PRIVATE}"
public_key = "{TEST_CLIENT_PUBLIC}"

[server.clients.one]
public_key = "{TEST_CLIENT_PUBLIC}"
"#
        );
        let error = format!("{:#}", Config::from_str(&v1).unwrap_err());
        assert!(error.contains("config_version = 2"), "{error}");
        let error = format!(
            "{:#}",
            Config::from_str(&format!("config_version = 2\n{v1}")).unwrap_err()
        );
        assert!(error.contains("unknown field"), "{error}");
    }

    #[test]
    fn test_secret_sources_resolve_env_and_file() -> Result<()> {
        let path =
            std::env::temp_dir().join(format!("molehill-secret-{}-token", std::process::id()));
        std::fs::write(&path, "token-from-file\n")?;
        let config = |token: &str| {
            // A TOML basic string reads `\` as an escape, and an absolute
            // Windows path is full of them: escape the token here so the test
            // measures the secret source, not TOML's quoting rules.
            let token = token.replace('\\', "\\\\").replace('"', "\\\"");
            format!(
                r#"
config_version = 2

[client.identities.host]
private_key = "{TEST_CLIENT_PRIVATE}"

[client.servers.edge]
control_addr = "example.com:2333"
identity = "host"

[client.servers.edge.noise]
public_key = "{TEST_SERVER_PUBLIC}"

[client.status]
bind_addr = "127.0.0.1:9090"
token = "{token}"

[client.services.echo]
server = "edge"
local_addr = "127.0.0.1:8080"
remote_bind_addr = "0.0.0.0:2334"
"#
            )
        };
        let parsed = Config::from_str(&config(&format!("file:{}", path.display())))?;
        assert_eq!(
            &*parsed.client.expect("client").status.expect("status").token,
            "token-from-file"
        );
        // A token from the environment: the host decides what its variables
        // hold, and the token policy refuses whitespace (a Windows `PATH` carries
        // spaces in `Program Files`), so pick one this process actually sets with
        // a value the policy accepts. No variable is set here: `set_var` is
        // unsafe in edition 2024 and the crate denies unsafe.
        let (name, value) = std::env::vars()
            .find(|(name, value)| {
                name.len() >= 2
                    && value.len() >= MIN_STATUS_TOKEN_LEN
                    && value.chars().all(|c| c.is_ascii_graphic())
            })
            .expect("the test process carries a whitespace-free environment value");
        let parsed = Config::from_str(&config(&format!("env:{name}")))?;
        assert_eq!(
            &*parsed.client.expect("client").status.expect("status").token,
            value
        );
        let _ = std::fs::remove_file(path);
        Ok(())
    }

    #[test]
    fn test_client_service_explicit_udp_options() {
        let config = |workers: &str, buffer: &str| {
            client_config(&format!(
                r#"
[client.services.test]
server = "edge"
protocol = "udp"
local_addr = "127.0.0.1:53"
remote_bind_addr = "0.0.0.0:6053"
max_udp_workers = {workers}
udp_buffer_size = {buffer}
"#
            ))
        };
        let cfg = Config::from_str(&config("4", "65535")).unwrap();
        let s = &cfg.client.unwrap().services["test"];
        assert_eq!(s.max_udp_workers, Some(4));
        assert_eq!(s.udp_buffer_size, Some(65535));

        // Zero values are rejected
        assert!(Config::from_str(&config("4", "0")).is_err());

        // So is a ceiling of zero, and one above the cap is clamped.
        assert!(Config::from_str(&config("0", "65535")).is_err());
        let cfg = Config::from_str(&config("1000", "65535")).unwrap();
        assert_eq!(
            cfg.client.unwrap().services["test"].max_udp_workers,
            Some(MAX_UDP_WORKERS_CAP)
        );
    }

    /// A forwarding service's `local_addr` is dialed, so a value without a
    /// usable port is a configuration that cannot serve: it is refused when
    /// the file loads, not when the first visitor arrives.
    #[test]
    fn a_local_addr_without_a_usable_port_is_refused_at_load() {
        let config = |addr: &str| {
            client_config(&format!(
                r#"
[client.services.web]
server = "edge"
protocol = "tcp"
local_addr = "{addr}"
remote_bind_addr = "0.0.0.0:8080"
"#
            ))
        };

        for (addr, expected) in [
            ("127.0.0.1", "`local_addr` is missing the port"),
            ("127.0.0.1:", "`local_addr` has no usable port"),
            ("127.0.0.1:http", "`local_addr` has no usable port"),
            ("127.0.0.1:0", "`local_addr` port must not be 0"),
            (":8080", "`local_addr` is missing the host"),
        ] {
            let err = format!("{:#}", Config::from_str(&config(addr)).unwrap_err());
            assert!(err.contains(expected), "{addr}: {err}");
        }

        // A literal address and a hostname both load.
        Config::from_str(&config("127.0.0.1:8080")).unwrap();
        Config::from_str(&config("backend.internal:8080")).unwrap();
    }

    /// On Linux the TUN device name is a load-time rule: a name the host can
    /// never create is refused with the key named, instead of loading and
    /// failing at the first packet with "interface does not exist".
    #[test]
    #[cfg(all(mh_l3, mh_linux))]
    fn a_device_name_the_host_cannot_create_is_refused_at_load() {
        let config = |tun: &str| {
            format!(
                r#"
config_version = 2

[transparent]
tun = "{tun}"

[transparent.control]
default_addr = "example.com:2333"

[transparent.claims.web]
remote_bind_addr = "10.0.0.1:8443"
"#
            )
        };

        for tun in ["", "a-very-long-device-name"] {
            let err = format!(
                "{:#}",
                Config::from_str(&with_noise(config(tun))).unwrap_err()
            );
            assert!(err.contains("`[transparent].tun`"), "{tun:?}: {err}");
        }

        // The server side carries the same rule through its own key.
        let server = format!(
            r#"
config_version = 2

[server]

[server.control]
bind_addr = "0.0.0.0:2333"
{TEST_SERVER_CLIENT}
[server.transparent]
tun = ""
"#
        );
        let err = format!("{:#}", Config::from_str(&with_noise(server)).unwrap_err());
        assert!(err.contains("`[server.transparent].tun`"), "{err}");

        Config::from_str(&with_noise(config("l3test0"))).unwrap();
    }

    /// The UDP-only keys are refused on a TCP service instead of being
    /// silently ignored (the defect M6 closes); the empty-value case matters
    /// too, because `udp_forwarder_ipv6 = false` is a key a reader wrote
    /// believing it configured something.
    #[test]
    fn test_udp_only_keys_are_refused_on_a_tcp_service() {
        let config = |key: &str, local: &str, protocol: &str| {
            client_config(&format!(
                r#"
[client.services.test]
server = "edge"
protocol = "{protocol}"
local_addr = "{local}"
remote_bind_addr = "0.0.0.0:6080"
{key}
"#
            ))
        };
        for key in ["max_udp_workers = 4", "udp_buffer_size = 2048"] {
            let bad = config(key, "127.0.0.1:80", "tcp");
            let err = Config::from_str(&bad).unwrap_err();
            let msg = format!("{err:#}");
            let name = key.split(' ').next().unwrap();
            assert!(
                msg.contains(name) && msg.contains("UDP"),
                "{key} must be refused by name and protocol, got: {msg}"
            );
        }

        // The same keys on a UDP service stay valid.
        let ok = config("max_udp_workers = 4", "127.0.0.1:53", "udp");
        if let Err(e) = Config::from_str(&ok) {
            panic!("the UDP equivalents must parse: {e:#}");
        }
    }

    #[test]
    fn test_server_allow_ports_parsing() {
        let config = format!(
            r#"
config_version = 2

[server]
allow_ports = ["6000-6999", "8080"]

[server.control]
bind_addr = "0.0.0.0:2333"
{TEST_SERVER_CLIENT}
"#
        );
        let cfg = Config::from_str(&with_noise(config)).unwrap();
        let server = cfg.server.unwrap();
        assert_eq!(
            server.allow_ports,
            vec![
                PortRange {
                    start: 6000,
                    end: 6999
                },
                PortRange {
                    start: 8080,
                    end: 8080
                },
            ]
        );

        // allow_ports defaults to empty (= dynamic registration disabled)
        let config = format!(
            r#"
config_version = 2

[server]

[server.control]
bind_addr = "0.0.0.0:2333"
{TEST_SERVER_CLIENT}
"#
        );
        let cfg = Config::from_str(&with_noise(config)).unwrap();
        assert!(
            cfg.server.unwrap().allow_ports.is_empty(),
            "a config that declares no allow_ports must parse with an empty whitelist"
        );

        // Malformed ranges fail validation
        let bad = format!(
            r#"
config_version = 2

[server]
allow_ports = ["9999-1000"]

[server.control]
bind_addr = "0.0.0.0:2333"
{TEST_SERVER_CLIENT}
"#
        );
        assert!(Config::from_str(&with_noise(bad)).is_err());
    }

    #[test]
    fn test_masked_string_debug() {
        let s = MaskedString::from("secret-token");
        assert_eq!(format!("{s:?}"), "MASKED");
        assert_eq!(&*s, "secret-token");
    }

    #[test]
    fn test_the_noise_pattern_is_fixed() {
        // The handshake is fixed KK now: pattern, psk and resume have no home
        // in the noise table, and the strict parse says so by name.
        let config = format!(
            r#"
config_version = 2

[client.identities.host]
private_key = "{TEST_CLIENT_PRIVATE}"
pattern = "Noise_KKpsk0_25519_ChaChaPoly_BLAKE2s"

[client.servers.edge]
control_addr = "example.com:2333"
identity = "host"

[client.servers.edge.noise]
public_key = "{TEST_SERVER_PUBLIC}"

[client.services.test]
server = "edge"
local_addr = "127.0.0.1:80"
remote_bind_addr = "0.0.0.0:6080"
"#
        );
        let err = format!("{:#}", Config::from_str(&config).unwrap_err());
        assert!(
            err.contains("unknown field") && err.contains("pattern"),
            "the refusal must name the key that has no home: {err}"
        );
    }

    #[cfg(feature = "noise")]
    #[test]
    fn test_noise_keys_must_be_32_bytes() {
        // The host's private key...
        let config = format!(
            r#"
config_version = 2

[client.identities.host]
private_key = "dG9vLXNob3J0"

[client.servers.edge]
control_addr = "example.com:2333"
identity = "host"

[client.servers.edge.noise]
public_key = "{TEST_SERVER_PUBLIC}"

[client.services.test]
server = "edge"
local_addr = "127.0.0.1:80"
remote_bind_addr = "0.0.0.0:6080"
"#
        );
        let err = format!("{:#}", Config::from_str(&config).unwrap_err());
        assert!(
            err.contains("[client.identities.host]")
                && err.contains("private_key")
                && err.contains("32-byte"),
            "the refusal must name the block, the key and the length: {err}"
        );

        // ...and the server's public key on its profile.
        let config = format!(
            r#"
config_version = 2

[client.identities.host]
private_key = "{TEST_CLIENT_PRIVATE}"

[client.servers.edge]
control_addr = "example.com:2333"
identity = "host"

[client.servers.edge.noise]
public_key = "dG9vLXNob3J0"

[client.services.test]
server = "edge"
local_addr = "127.0.0.1:80"
remote_bind_addr = "0.0.0.0:6080"
"#
        );
        let err = format!("{:#}", Config::from_str(&config).unwrap_err());
        assert!(
            err.contains("[client.servers.edge.noise]")
                && err.contains("public_key")
                && err.contains("32-byte"),
            "the refusal must name the block, the key and the length: {err}"
        );
    }

    #[test]
    fn test_client_noise_is_required() {
        // A host identity needs its private key...
        let config = format!(
            r#"
config_version = 2

[client.identities.host]

[client.servers.edge]
control_addr = "example.com:2333"
identity = "host"

[client.servers.edge.noise]
public_key = "{TEST_SERVER_PUBLIC}"

[client.services.test]
server = "edge"
local_addr = "127.0.0.1:80"
remote_bind_addr = "0.0.0.0:6080"
"#
        );
        let err = format!("{:#}", Config::from_str(&config).unwrap_err());
        assert!(
            err.contains("private_key"),
            "an identity without a key cannot serve: {err}"
        );

        // ...and a server profile needs the peer's public key.
        let config = format!(
            r#"
config_version = 2

[client.identities.host]
private_key = "{TEST_CLIENT_PRIVATE}"

[client.servers.edge]
control_addr = "example.com:2333"
identity = "host"

[client.servers.edge.noise]

[client.services.test]
server = "edge"
local_addr = "127.0.0.1:80"
remote_bind_addr = "0.0.0.0:6080"
"#
        );
        let err = format!("{:#}", Config::from_str(&config).unwrap_err());
        assert!(
            err.contains("public_key"),
            "a profile without the peer key cannot serve: {err}"
        );
    }

    /// One control session holds one tunnel pool per data transport: the
    /// session's width is the profile's `tunnels`, there is no per-service
    /// width, and `shared_pool` is gone because the session and the data
    /// transport are the only pool key components.
    #[cfg(feature = "multiplex")]
    #[test]
    fn test_data_tunnels_is_one_session_pool() {
        let config = |tunnels: &str| {
            format!(
                r#"
config_version = 2

[client.identities.host]
private_key = "{TEST_CLIENT_PRIVATE}"

[client.servers.edge]
control_addr = "example.com:2333"
identity = "host"
{tunnels}

[client.servers.edge.noise]
public_key = "{TEST_SERVER_PUBLIC}"

[client.services.a]
server = "edge"
local_addr = "127.0.0.1:80"
remote_bind_addr = "0.0.0.0:6080"

[client.services.b]
server = "edge"
local_addr = "127.0.0.1:81"
remote_bind_addr = "0.0.0.0:6081"
"#
            )
        };
        let cfg = Config::from_str(&config("tunnels = 6"))
            .unwrap()
            .client
            .unwrap();
        assert_eq!(
            cfg.services["a"].profile().tunnels,
            6,
            "the written profile width is the session's pool"
        );
        assert_eq!(cfg.services.len(), 2, "both services draw on that one pool");

        // Unwritten, the pool is the documented four.
        let cfg = Config::from_str(&config("")).unwrap().client.unwrap();
        assert_eq!(cfg.services["a"].profile().tunnels, 4);

        // A per-service width has no home in schema 2: a service names its
        // profile, and the profile owns the pool width.
        let per_service = config("tunnels = 6").replace(
            "[client.services.b]\nserver = \"edge\"",
            "[client.services.b]\nserver = \"edge\"\ntunnels = 2",
        );
        let err = format!("{:#}", Config::from_str(&per_service).unwrap_err());
        assert!(
            err.contains("unknown field") && err.contains("tunnels"),
            "a service has no pool width of its own: {err}"
        );

        // `shared_pool` is gone the same way: the profile owns the pool.
        let shared = config("tunnels = 6").replace(
            "[client.servers.edge.noise]\npublic_key",
            "[client.servers.edge.noise]\nshared_pool = true\npublic_key",
        );
        let err = format!("{:#}", Config::from_str(&shared).unwrap_err());
        assert!(
            err.contains("unknown field") && err.contains("shared_pool"),
            "a profile has no shared_pool key: {err}"
        );
    }

    /// Data encryption is a property of the server profile now: a service
    /// takes the profile's `data_enable` and its key pair, and a service that
    /// writes its own is refused.
    #[test]
    fn test_per_profile_data_enable_and_keys() {
        let config = format!(
            r#"
config_version = 2

[client.identities.host]
private_key = "{TEST_CLIENT_PRIVATE}"

[client.servers.plain]
control_addr = "example.com:2333"
identity = "host"

[client.servers.plain.noise]
public_key = "{TEST_SERVER_PUBLIC}"
data_enable = false

[client.servers.enc]
control_addr = "example.com:2444"
identity = "host"

[client.servers.enc.noise]
public_key = "aoRns7OwLrdZUTd8A7dKG/g257V6tp7U7yD8GBSwHhM="

[client.services.ssh]
server = "enc"
local_addr = "127.0.0.1:80"
remote_bind_addr = "0.0.0.0:6080"

[client.services.bulk]
server = "plain"
local_addr = "127.0.0.1:81"
remote_bind_addr = "0.0.0.0:6081"
"#
        );
        let cfg = Config::from_str(&config).unwrap();
        let client = cfg.client.unwrap();
        assert!(
            client.services["ssh"].data_enabled(),
            "an unset profile switch defaults to encrypted data channels"
        );
        assert!(
            !client.services["bulk"].data_enabled(),
            "a profile may make its data channels plain"
        );
        assert_eq!(
            client.services["ssh"].profile().noise,
            NoiseConfig {
                public_key: "aoRns7OwLrdZUTd8A7dKG/g257V6tp7U7yD8GBSwHhM=".into(),
                private_key: TEST_CLIENT_PRIVATE.into(),
            },
            "the service's keys are its profile's pair: the identity's private key and the \
             profile's public key"
        );
        assert_eq!(
            client.services["bulk"].profile().noise.public_key,
            TEST_SERVER_PUBLIC
        );

        // A per-service noise table has no home in schema 2.
        let per_service = config.replace(
            "remote_bind_addr = \"0.0.0.0:6080\"",
            "remote_bind_addr = \"0.0.0.0:6080\"\n[client.services.ssh.noise]\ndata_enable = false",
        );
        let err = format!("{:#}", Config::from_str(&per_service).unwrap_err());
        assert!(
            err.contains("unknown field") && err.contains("noise"),
            "a service has no noise table: {err}"
        );
    }

    #[cfg(feature = "noise")]
    #[test]
    fn test_per_profile_noise_key_is_validated() {
        let bad = format!(
            r#"
config_version = 2

[client.identities.host]
private_key = "{TEST_CLIENT_PRIVATE}"

[client.servers.enc]
control_addr = "example.com:2333"
identity = "host"

[client.servers.enc.noise]
public_key = "not-base64"

[client.services.enc]
server = "enc"
local_addr = "127.0.0.1:80"
remote_bind_addr = "0.0.0.0:6080"
"#
        );
        let err = format!("{:#}", Config::from_str(&bad).unwrap_err());
        assert!(
            err.contains("[client.servers.enc.noise]") && err.contains("public_key"),
            "the refusal must name the block and the key: {err}"
        );
    }

    /// A service names one server profile: two services on different profiles
    /// dial different servers, each with the profile's own settings. A
    /// service's address is no longer overridable in place.
    #[test]
    fn test_per_profile_server_address() {
        let config = format!(
            r#"
config_version = 2

[client.identities.host]
private_key = "{TEST_CLIENT_PRIVATE}"

[client.servers.local]
control_addr = "example.com:2333"
identity = "host"

[client.servers.local.noise]
public_key = "{TEST_SERVER_PUBLIC}"

[client.servers.remote]
control_addr = "other.example.com:2444"
identity = "host"

[client.servers.remote.noise]
public_key = "{TEST_SERVER_PUBLIC}"

[client.services.local]
server = "local"
local_addr = "127.0.0.1:80"
remote_bind_addr = "0.0.0.0:6080"

[client.services.remote]
server = "remote"
local_addr = "127.0.0.1:81"
remote_bind_addr = "0.0.0.0:6081"
"#
        );
        let cfg = Config::from_str(&config).unwrap();
        let services = &cfg.client.unwrap().services;
        assert_eq!(services["local"].profile().control_addr, "example.com:2333");
        assert_eq!(
            services["remote"].profile().control_addr,
            "other.example.com:2444"
        );

        // A profile address without a port is rejected, like the old global key.
        let bad = config.replace(
            "control_addr = \"other.example.com:2444\"",
            "control_addr = \"other.example.com\"",
        );
        assert!(Config::from_str(&bad).is_err());

        // A service naming a profile that is not defined is refused by name.
        let unknown = config.replace("server = \"remote\"", "server = \"elsewhere\"");
        let err = format!("{:#}", Config::from_str(&unknown).unwrap_err());
        assert!(
            err.contains("unknown server profile `elsewhere`"),
            "the refusal must name the missing profile: {err}"
        );

        // A service with no `server` at all is refused too: every service
        // belongs to a profile.
        let missing = config.replace("server = \"local\"\n", "");
        let err = format!("{:#}", Config::from_str(&missing).unwrap_err());
        assert!(err.contains("`server` is required"), "{err}");
    }

    /// `0` is refused with the key's block named, and a value above the pool
    /// cap is clamped rather than obeyed.
    #[cfg(feature = "multiplex")]
    #[test]
    fn test_data_tunnels_is_validated_and_clamped() {
        let config = |tunnels: u16| {
            format!(
                r#"
config_version = 2

[client.identities.host]
private_key = "{TEST_CLIENT_PRIVATE}"

[client.servers.edge]
control_addr = "example.com:2333"
identity = "host"
tunnels = {tunnels}

[client.servers.edge.noise]
public_key = "{TEST_SERVER_PUBLIC}"

[client.services.test]
server = "edge"
local_addr = "127.0.0.1:80"
remote_bind_addr = "0.0.0.0:6080"
"#
            )
        };

        let err = format!("{:#}", Config::from_str(&config(0)).unwrap_err());
        assert!(
            err.contains("`[client.servers.edge].tunnels`") && err.contains("at least 1"),
            "the refusal must name the key: {err}"
        );

        let cfg = Config::from_str(&config(u16::MAX)).unwrap();
        assert_eq!(
            cfg.client.unwrap().services["test"].profile().tunnels,
            usize::from(MAX_MUX_TUNNELS_CAP),
            "a width above the cap is clamped to it, never dialed"
        );
    }

    /// A lane budget is a count like any other: above the resource guard it is
    /// refused with the bound named, never clamped. Clamping is the *pool*
    /// ceiling's behaviour, and a claim's lanes are connections rather than
    /// streams, so the two are deliberately different keys with different
    /// bounds.
    #[cfg(all(feature = "carrier", feature = "transparent", not(mh_windows)))]
    #[test]
    fn test_a_lane_budget_above_the_guard_is_refused() {
        let config = |tunnels: u16| {
            format!(
                r#"
config_version = 2

[transparent]
tun = "l3test0"

[transparent.control]
default_addr = "example.com:2333"

[transparent.data]
tunnels = {tunnels}

[transparent.claims.web]
remote_bind_addr = "10.99.0.1:8443"
"#
            )
        };

        let over = format!(
            "{:#}",
            Config::from_str(&with_noise(config(MAX_TRANSPARENT_LANES + 1))).unwrap_err()
        );
        assert!(
            over.contains("[transparent.data].tunnels")
                && over.contains(&MAX_TRANSPARENT_LANES.to_string()),
            "the refusal must name the key and the bound: {over}"
        );

        // The guard itself is a budget this client may hold.
        assert!(Config::from_str(&with_noise(config(MAX_TRANSPARENT_LANES))).is_ok());
    }

    /// P1-9: a client may declare zero services. Deleting the last service (or
    /// never writing the table) is a valid configuration — hot reload has to
    /// be able to apply it, so the loader must accept it.
    #[test]
    fn a_client_with_no_services_is_valid() {
        let implicit = client_config("");
        let config = Config::from_str(&implicit).unwrap();
        assert!(
            config.client.expect("client").services.is_empty(),
            "an omitted services table is an empty service map"
        );

        let explicit = format!("{implicit}\n[client.services]\n");
        let config = Config::from_str(&explicit).unwrap();
        assert!(config.client.expect("client").services.is_empty());

        // The block alone is a client too: no identities, no profiles, no
        // services is the empty forwarding client.
        let bare = "config_version = 2\n\n[client]\n";
        let config = Config::from_str(bare).unwrap();
        assert!(config.client.expect("client").services.is_empty());
    }

    /// P1-6: a malformed TOML line must not echo the value it failed on. The
    /// diagnostic keeps the line, column and kind — which is what the reader
    /// needs to fix the file — and drops the source line.
    #[test]
    fn a_toml_syntax_error_never_echoes_the_secret() {
        let secret = "SUPERSECRETVALUE"; // security-scan:allow test fixture value, not a credential
        let cases = [
            (
                format!(
                    "config_version = 2\n\n[client.identities.host]\nprivate_key = \"{secret}\n"
                ),
                4usize,
                "invalid basic string",
            ),
            (
                format!(
                    "config_version = 2\n\n[client.status]\nbind_addr = \"127.0.0.1:9090\"\ntoken = \"{secret}\n"
                ),
                5usize,
                "invalid basic string",
            ),
        ];
        for (source, line, kind) in cases {
            let err = format!("{:#}", Config::from_str(&source).unwrap_err());
            assert!(
                !err.contains(secret),
                "the parse error leaked the secret: {err}"
            );
            assert!(
                err.contains(&format!("TOML parse error at line {line}, column ")),
                "the diagnostic must keep the location: {err}"
            );
            assert!(
                err.contains(kind),
                "the diagnostic must keep the kind: {err}"
            );
        }
    }

    /// P1-6 for the schema half: a secret placed where a table belongs is
    /// quoted in serde's `invalid type` message, so the diagnostic masks it.
    #[test]
    fn a_schema_error_masks_the_value_it_quotes() {
        let secret = "SUPERSECRETSTATUSVALUE"; // security-scan:allow test fixture value, not a credential
        let source = format!("config_version = 2\n\n[client]\nstatus = \"{secret}\"\n");
        let err = format!("{:#}", Config::from_str(&source).unwrap_err());
        assert!(
            !err.contains(secret),
            "the schema error leaked the value: {err}"
        );
        assert!(
            err.contains("MASKED"),
            "the quoted value must be masked: {err}"
        );
    }

    /// P1-4: an address the daemon cannot listen on or dial is refused at
    /// load, so `--check` and startup agree. `[server.control].bind_addr` used
    /// to be checked only for emptiness: `"127.0.0.1"` loaded and failed when
    /// the listener was bound.
    #[test]
    fn a_listen_address_needs_a_usable_port() {
        let server = |addr: &str| {
            with_noise(format!(
                "config_version = 2\n\n[server]\n\n[server.control]\nbind_addr = \"{addr}\"\n{TEST_SERVER_CLIENT}"
            ))
        };
        for (addr, expected) in [
            (
                "127.0.0.1",
                "`[server.control].bind_addr` is missing the port",
            ),
            (
                "127.0.0.1:",
                "`[server.control].bind_addr` has no usable port",
            ),
            (
                "127.0.0.1:0",
                "`[server.control].bind_addr` port must not be 0",
            ),
            (":2333", "`[server.control].bind_addr` is missing the host"),
        ] {
            let err = format!("{:#}", Config::from_str(&server(addr)).unwrap_err());
            assert!(err.contains(expected), "{addr}: {err}");
        }
        // A hostname and a bracketed IPv6 literal both load, as at runtime.
        Config::from_str(&server("localhost:2333")).unwrap();
        Config::from_str(&server("[::1]:2333")).unwrap();
    }

    #[test]
    fn a_status_listener_and_token_are_checked_at_load() {
        let config = |bind: &str, token: &str| {
            client_config(&format!(
                "[client.services.ssh]\nserver = \"edge\"\nlocal_addr = \"127.0.0.1:22\"\nremote_bind_addr = \"0.0.0.0:5202\"\n\n[client.status]\nbind_addr = \"{bind}\"\ntoken = \"{token}\"\n"
            ))
        };
        // An empty port on the status listener is a config that cannot serve.
        for (bind, expected) in [
            ("127.0.0.1", "status.bind_addr` is missing the port"),
            ("127.0.0.1:", "status.bind_addr` has no usable port"),
            ("127.0.0.1:0", "status.bind_addr` port must not be 0"),
        ] {
            let err = format!(
                "{:#}",
                Config::from_str(&config(bind, "long-enough-status-token")).unwrap_err()
            );
            assert!(err.contains(expected), "{bind}: {err}");
        }
        // A bearer token is one header value of non-whitespace characters, and
        // a one-character token is not a credential.
        for (token, expected) in [
            ("", "status.token` must not be empty"),
            ("        ", "status.token` must not be empty"),
            (
                "long enough with space",
                "status.token` must not contain whitespace",
            ),
            ("x", "status.token` is too short"),
            ("1234567", "status.token` is too short"),
        ] {
            let err = format!(
                "{:#}",
                Config::from_str(&config("127.0.0.1:9090", token)).unwrap_err()
            );
            assert!(err.contains(expected), "{token:?}: {err}");
        }
        Config::from_str(&config("127.0.0.1:9090", "12345678")).unwrap();
    }

    /// P1-4: two services of one client on one server cannot share a public
    /// endpoint. The server binds one listener per endpoint and rejected the
    /// loser only when it registered; `--check` passed both.
    #[test]
    fn two_services_cannot_share_one_public_endpoint() {
        let two = |protocol_b: &str, addr_a: &str, addr_b: &str| {
            client_config(&format!(
                "[client.services.a]\nserver = \"edge\"\nlocal_addr = \"127.0.0.1:22\"\nremote_bind_addr = \"{addr_a}\"\n\n[client.services.b]\nserver = \"edge\"\nprotocol = \"{protocol_b}\"\nlocal_addr = \"127.0.0.1:23\"\nremote_bind_addr = \"{addr_b}\"\n"
            ))
        };

        let err = format!(
            "{:#}",
            Config::from_str(&two("tcp", "0.0.0.0:5202", "0.0.0.0:5202")).unwrap_err()
        );
        assert!(
            err.contains("both expose 0.0.0.0:5202 over tcp")
                && err.contains("service a")
                && err.contains("service b"),
            "the refusal must name both services and the endpoint: {err}"
        );

        // TCP and UDP on one port are two sockets, and two different ports on
        // one server are not a conflict either.
        Config::from_str(&two("udp", "0.0.0.0:5202", "0.0.0.0:5202")).unwrap();
        Config::from_str(&two("tcp", "0.0.0.0:5202", "0.0.0.0:5203")).unwrap();

        // A disabled service never registers, so the runtime accepts a
        // deliberate overlap while it is off; the check does too.
        let disabled = two("tcp", "0.0.0.0:5202", "0.0.0.0:5202").replace(
            "[client.services.b]\nserver = \"edge\"",
            "[client.services.b]\nserver = \"edge\"\nenabled = false",
        );
        Config::from_str(&disabled).unwrap();
    }

    /// The same endpoint on two different servers is not a conflict: each
    /// server binds its own address.
    #[test]
    fn the_same_endpoint_on_two_servers_is_not_a_conflict() {
        let config = format!(
            r#"
config_version = 2

[client.identities.host]
private_key = "{TEST_CLIENT_PRIVATE}"

[client.servers.one]
control_addr = "one.example:2333"
identity = "host"

[client.servers.one.noise]
public_key = "{TEST_SERVER_PUBLIC}"

[client.servers.two]
control_addr = "two.example:2333"
identity = "host"

[client.servers.two.noise]
public_key = "{TEST_SERVER_PUBLIC}"

[client.services.a]
server = "one"
local_addr = "127.0.0.1:22"
remote_bind_addr = "0.0.0.0:5202"

[client.services.b]
server = "two"
local_addr = "127.0.0.1:23"
remote_bind_addr = "0.0.0.0:5202"
"#
        );
        Config::from_str(&config).unwrap();
    }
}
