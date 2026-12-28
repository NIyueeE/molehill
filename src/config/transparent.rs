//! The transparent (L3) client's configuration model: `[transparent]`.
//!
//! An L3 client owns public addresses instead of forwarding to local ones, so
//! its block is not a `[client]` with different service types — it is a
//! different model, chosen by its own top-level table exactly as `[server]`
//! and `[client]` are. Every service it has is a **claim**, there is no
//! `protocol` key to switch a block's meaning, and the keys a forwarding
//! service would use (`local_addr`, `nodelay`, the UDP-only ones) have no home
//! in the schema at all rather than being refused one by one.
//!
//! What it does *not* do is fork the engine. [`TransparentClientConfig::lower`]
//! produces the very [`ClientConfig`] the forwarding path already runs on —
//! one service per claim, `ServiceType::Transparent`, the claimed address
//! standing in for `local_addr` — so the client, the data path and the wire
//! see one shape, and this module stays the only place that knows about a
//! second way to write a client down.

use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

use crate::common::constants::DEFAULT_CLAIM_LANES;
use crate::config::parsing::{
    CarrierPreference, ClientConfig, ClientControlConfig, ClientIdentityConfig, ClientNoiseConfig,
    ClientServiceConfig, ProfileNoiseConfig, ServerProfile, ServiceNoiseConfig, ServiceType,
    default_tun_name,
};

/// `[transparent]`: the whole configuration of an L3 client.
///
/// Its presence is what makes a run an L3 one, so the table carries the
/// client-wide half of the model (device, control and data defaults) and
/// [`Self::claims`] carries the per-address half.
#[derive(Debug, Serialize, Deserialize, Default, PartialEq, Eq, Clone)]
#[serde(deny_unknown_fields)]
pub struct TransparentClientConfig {
    /// The TUN device this client attaches to. On Linux the daemon creates a
    /// missing device and assigns each claimed address that is not already on
    /// it; an existing device is used as it is, so pre-create it to choose its
    /// MTU. The operator owns the policy rule and routes. On macOS the daemon
    /// creates the utun and assigns the claimed addresses, while the operator
    /// owns the pf rule and routes. `auto` (the macOS default) picks a free
    /// `utunN`.
    #[serde(default = "default_tun_name")]
    pub tun: String,
    #[serde(default)]
    pub control: ClientControlConfig,
    #[serde(default)]
    pub data: TransparentDataConfig,
    /// The KK key pair the control channel always uses, and the default for
    /// the lanes: `[transparent.noise].data_enable` defaults to `false`, so
    /// a lane carries the visitor's packets as they are unless asked otherwise.
    pub noise: ClientNoiseConfig,
    /// The optional read-only status API (`[transparent.status]`), the same
    /// shape as `[client.status]`: absent means off, present needs a bind
    /// address and a non-empty bearer token.
    #[serde(default)]
    pub status: Option<crate::config::parsing::StatusConfig>,
    /// The public addresses this client claims, one per named entry.
    pub claims: HashMap<String, TransparentClaimConfig>,
    /// The forwarding-shaped config this block lowers to, filled by
    /// [`crate::config::Config::from_str`] after it has been validated. A
    /// claim's runtime fields (`local_addr`, `transparent_tun`) are the
    /// lowering's work, so the validated form is what the client runs on.
    #[serde(skip)]
    pub(crate) lowered: Option<Box<ClientConfig>>,
}

/// One claimed public address (`[transparent.claims.<name>]`).
///
/// The same per-service overrides a forwarding service has, minus everything
/// that describes dialing a local application: there is nothing to dial.
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq, Clone, Default)]
#[serde(deny_unknown_fields)]
pub struct TransparentClaimConfig {
    /// The public address this client **claims**, e.g. `"10.99.0.1:8443"` or
    /// `"[2001:db8::1]:8443"`.
    /// Required. The server binds nothing for it; its port must still be
    /// covered by the server's `allow_ports`, because a claim is a
    /// registration like any other.
    pub remote_bind_addr: String,
    /// Override `[transparent.control].default_addr` for this claim
    /// only: the claim's control channel and data plane dial this server
    /// instead of the client-wide one. Without it, the data plane uses
    /// `[transparent.data].default_addr` when set, else the control endpoint.
    pub remote_addr: Option<String>,
    /// Override `[transparent.control].retry_backoff_max` for this claim.
    pub retry_backoff_max: Option<u64>,
    /// Per-claim Noise overrides: a claim may dial another server with its own
    /// key pair, or flip its lanes' encryption without touching its siblings.
    pub noise: Option<ServiceNoiseConfig>,
}

/// Data-plane knobs for a claim (`[transparent.data]`).
///
/// The data-plane defaults for every claim: a claim **never**
/// multiplexes, because its channels *are* its carrier connections — its
/// throughput is the sum of them, not of streams. A multiplexer over such a
/// channel would be framing for nothing: on the same host and workload, a claim
/// on its own connection moved 6 % fewer wire bytes, took 33 % less CPU per
/// packet and carried 65 % more round trips per second than the same claim as
/// one stream of a pool ([benchmarks.md](../../docs/benchmarks.md), "The
/// transparent-L3 wire question").
///
/// What is left for `tunnels` to mean is therefore a **lane budget**: the
/// carrier connections this client holds for all of its claims together, shared
/// out by [`TransparentClientConfig::claim_lanes`]. One lane is one connection,
/// and every claim always has at least one.
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq, Clone)]
#[serde(deny_unknown_fields)]
pub struct TransparentDataConfig {
    /// Data-plane endpoint; defaults to the claim's control endpoint. Applies
    /// to every claim that does not name its own `remote_addr`.
    pub default_addr: Option<String>,
    /// The **lane budget**: how many carrier connections this client's claims
    /// hold together, divided equally among them. Unset means
    /// [`DEFAULT_CLAIM_LANES`] per claim (two, the measured knee of the
    /// throughput curve — see that constant for the numbers and the cost); a
    /// value below the claim count is refused.
    ///
    /// The same key a forwarding client writes, because a lane is the same
    /// physical thing a pool's tunnel is — one carrier connection — and the
    /// carrier itself is chosen at runtime (mhd, falling back to TCP).
    pub tunnels: Option<u16>,
    /// Whether a claim's idle lanes may be lent to a sibling claim carrying more
    /// flows than lanes (`lend = false` keeps the equal split static).
    ///
    /// Default `true`: the mechanism only ever moves a lane that is carrying
    /// nothing, and the evidence says it is what makes a claim's throughput
    /// follow its *flows* rather than its share (HANDOFF.md, "Lending,
    /// measured"). It is a key because the trade is real — lending buys
    /// throughput with connections and CPU, and only where the carrier is the
    /// limit — and because a knob is what lets the model measure the mechanism
    /// as an arm instead of a scratch build.
    #[serde(default = "lend_by_default")]
    pub lend: bool,
}

/// The default of `[transparent.data].lend`, spelled out because `serde`'s
/// `Default` for a `bool` is `false` and this key's default is `true`.
const fn lend_by_default() -> bool {
    true
}

/// Written out rather than derived: `bool`'s own default is `false`, so a
/// derived one would turn lending *off* for every config that omits the table
/// — the opposite of the key's documented default, and invisible in the schema.
impl Default for TransparentDataConfig {
    fn default() -> Self {
        Self {
            default_addr: None,
            tunnels: None,
            lend: lend_by_default(),
        }
    }
}

impl TransparentClientConfig {
    /// How many claims share the lane budget.
    pub(crate) fn claims(&self) -> usize {
        self.claims.len()
    }

    /// The lane budget as the operator wrote it, or `None`.
    pub(crate) fn written_budget(&self) -> Option<usize> {
        self.data.tunnels.map(usize::from)
    }

    /// The lane budget: what the operator wrote, else
    /// [`DEFAULT_CLAIM_LANES`] per claim.
    ///
    /// The key is what spreads a busy claim's inner flows over more
    /// connections, and the default is the measured knee of that curve rather
    /// than the smallest value that starts ([`DEFAULT_CLAIM_LANES`] carries the
    /// numbers and the cost). A client that serves many claims and would rather
    /// not pay for lanes it cannot use writes `tunnels` and gets exactly the
    /// split it asks for.
    pub(crate) fn lane_budget(&self) -> usize {
        match self.written_budget() {
            Some(written) => written,
            None => self.claims().max(1) * usize::from(DEFAULT_CLAIM_LANES),
        }
    }

    /// One claim's lane count at start: an equal share of the lane budget,
    /// never below one.
    ///
    /// The equal share is the starting policy, and it is a function of the
    /// configuration alone, so the capacity a deployment offers does not
    /// depend on what it happened to be doing a minute ago. What moves after
    /// that is lending: with `[transparent.data].lend` on (the default) a lane
    /// an idle claim is not using may be lent to a sibling carrying more flows
    /// than lanes — never a claim's last one — and with it off the split stays
    /// static. The measurement behind the default is HANDOFF.md, "Lending,
    /// measured".
    pub(crate) fn claim_lanes(&self) -> usize {
        (self.lane_budget() / self.claims().max(1)).max(1)
    }
}

impl TransparentClientConfig {
    /// The forwarding-shaped config this block means.
    ///
    /// The mapping is the whole of the model difference: one service per
    /// claim, the claimed address standing in for `local_addr` (nothing is
    /// dialed — the local application binds the claimed address itself), and
    /// the device carried on every service so the data path knows what to
    /// attach to. The transport is `plain` with no keys, which is not a
    /// default but the only value this model has.
    #[must_use]
    pub fn lower(&self) -> ClientConfig {
        // Each claim becomes one explicit service, identity and server
        // profile. The L3 block's client-wide settings are copied into those
        // generated tables, so the runtime sees exactly the same profile
        // model a forwarding client writes by hand.
        let mut identities = HashMap::new();
        let mut servers = HashMap::new();
        let mut services = HashMap::new();
        for (name, claim) in &self.claims {
            let noise = claim.noise.as_ref();
            let private_key = noise
                .and_then(|noise| noise.private_key.clone())
                .unwrap_or_else(|| self.noise.keys.private_key.clone());
            let public_key = noise
                .and_then(|noise| noise.public_key.clone())
                .unwrap_or_else(|| self.noise.keys.public_key.clone());
            let data_enable = noise
                .and_then(|noise| noise.data_enable)
                .or(self.noise.data_enable)
                .unwrap_or(false);
            let control_addr = claim
                .remote_addr
                .clone()
                .unwrap_or_else(|| self.control.default_addr.clone());
            // A claim's control and data endpoints resolve together: its own
            // `remote_addr` first, then `[transparent.data].default_addr`, then
            // the client-wide control endpoint. Using one lowered data address
            // for every claim sent a claim that dials a second server back to
            // the first server's data plane.
            let data_addr = claim
                .remote_addr
                .clone()
                .or_else(|| self.data.default_addr.clone())
                .unwrap_or_else(|| self.control.default_addr.clone());

            identities.insert(name.clone(), ClientIdentityConfig { private_key });
            servers.insert(
                name.clone(),
                ServerProfile {
                    control_addr,
                    data_addr: Some(data_addr),
                    enabled: None,
                    identity: name.clone(),
                    #[cfg(feature = "multiplex")]
                    tunnels: None,
                    retry_backoff_max: claim.retry_backoff_max.or(self.control.retry_backoff_max),
                    heartbeat_timeout: self.control.default_heartbeat_timeout,
                    carrier: CarrierPreference::Auto,
                    noise: ProfileNoiseConfig {
                        public_key,
                        data_enable: Some(data_enable),
                    },
                },
            );

            let mut service = ClientServiceConfig::with_name(name);
            service.service_type = ServiceType::Transparent;
            service.server.clone_from(name);
            service.remote_bind_addr.clone_from(&claim.remote_bind_addr);
            service.local_addr.clone_from(&claim.remote_bind_addr);
            service.transparent_tun.clone_from(&self.tun);
            // The claim's lane count, resolved here so the engine has one
            // number to read: an equal share of the lane budget, never below
            // the one connection every claim has.
            service.transparent_lanes = u16::try_from(self.claim_lanes()).unwrap_or(u16::MAX);
            service.transparent_lend = self.data.lend;
            services.insert(name.clone(), service);
        }

        ClientConfig {
            services,
            // The L3 client runs the same status listener as a forwarding one:
            // the answer already carries its claims and lanes.
            status: self.status.clone(),
            identities,
            servers,
        }
    }

    /// The validated lowering, or an error naming what is missing.
    ///
    /// # Errors
    ///
    /// Fails when the block never went through
    /// [`crate::config::Config::from_str`], which is the only thing that
    /// validates a config and therefore the only thing that fills this in.
    pub fn client_config(&self) -> Result<&ClientConfig> {
        self.lowered.as_deref().ok_or_else(|| {
            anyhow::anyhow!("the `[transparent]` block was not validated before it was used")
        })
    }
}

#[cfg(all(test, mh_l3_client))]
mod tests {
    #![expect(
        clippy::unwrap_used,
        reason = "tests unwrap values they just constructed"
    )]
    use super::TransparentClientConfig;
    use crate::common::constants::DEFAULT_CLAIM_LANES;
    use crate::config::parsing::Config;
    use crate::config::parsing::{ServiceType, TEST_CLIENT_PRIVATE, TEST_SERVER_PUBLIC};

    /// The lowering is the whole of the model difference, so it is pinned key
    /// by key: a claim becomes a service whose *claimed* address stands in for
    /// `local_addr` (nothing is dialed), carrying the device the data path
    /// attaches to. The lowered client has no top-level defaults any more:
    /// each claim becomes an explicit identity and server profile, and the
    /// service names the profile after the claim. The control channel is Noise
    /// (its keys are the table's), the lanes are plain by default — the
    /// visitor's TLS is the end-to-end protection.
    #[test]
    fn a_claim_lowers_to_a_transparent_service() {
        let config = Config::from_str(
            r#"
config_version = 2

[transparent]
tun = "l3test0"

[transparent.control]
default_addr = "example.com:2333"

[transparent.noise]
public_key = "mEnUEACy9UrTBmwoCJb6fcKWBRdvfD9XzuBVsroOLFg="
private_key = "8JlJQXXN0lFqz5ghIjJRq3bfRiCDKJHuXxbfu5jIxWE="

[transparent.claims.web]
remote_bind_addr = "10.99.0.1:8443"
"#,
        )
        .unwrap();

        let client = config.into_l3_client().unwrap().client.unwrap();
        assert_eq!(client.services.len(), 1);
        let service = client.services.get("web").unwrap();
        assert_eq!(service.name, "web", "the table key names the claim");
        assert_eq!(service.service_type, ServiceType::Transparent);
        assert_eq!(service.remote_bind_addr, "10.99.0.1:8443");
        assert_eq!(
            service.local_addr, "10.99.0.1:8443",
            "the client owns the address it claims: that is what stands where a forwarding \
             service would name the application to dial"
        );
        assert_eq!(service.transparent_tun, "l3test0");
        assert_eq!(
            service.server, "web",
            "the service names the profile generated for its claim"
        );
        assert_eq!(
            service.transparent_lanes, DEFAULT_CLAIM_LANES,
            "a claim starts at the default lane count unless the budget is raised"
        );
        assert!(
            service.transparent_lend,
            "lending is on unless the client turns it off: `[transparent.data].lend` defaults \
             to true, so a config that never mentions it gets the mechanism"
        );
        // The control leg is KK, always: its keys are the table's, and the
        // session nonce it publishes is what every lane authenticates with.
        let profile = service.profile();
        assert_eq!(profile.name, "web");
        assert_eq!(profile.control_addr, "example.com:2333");
        assert_eq!(profile.noise.public_key, TEST_SERVER_PUBLIC);
        assert_eq!(&*profile.noise.private_key, TEST_CLIENT_PRIVATE);
        // The lanes default to plain: the visitor's packets go as they are.
        assert!(
            !profile.data_enable,
            "a transparent client's lanes are plain unless asked otherwise"
        );
        assert!(!service.data_enabled());
        assert_eq!(
            &*client.identities["web"].private_key, TEST_CLIENT_PRIVATE,
            "the claim's identity is the table's private key"
        );
    }

    /// A claim that names another server takes its data plane there too.
    /// Lowering all claims onto one client-wide data endpoint sent the lanes of
    /// a second-server claim back to the first server while its control session
    /// went to the second.
    #[test]
    fn a_claims_remote_addr_routes_its_data_plane_too() {
        let config = Config::from_str(
            r#"
config_version = 2

[transparent]
tun = "l3test0"

[transparent.control]
default_addr = "primary.example.com:2333"

[transparent.data]
default_addr = "primary-data.example.com:2343"

[transparent.noise]
public_key = "mEnUEACy9UrTBmwoCJb6fcKWBRdvfD9XzuBVsroOLFg="
private_key = "8JlJQXXN0lFqz5ghIjJRq3bfRiCDKJHuXxbfu5jIxWE="

[transparent.claims.ssh]
remote_addr = "other.example.com:2333"
remote_bind_addr = "10.99.0.1:2222"

[transparent.claims.web]
remote_bind_addr = "10.99.0.1:8443"
"#,
        )
        .unwrap();

        let client = config.into_l3_client().unwrap().client.unwrap();
        let ssh = client.services.get("ssh").unwrap().profile();
        assert_eq!(ssh.control_addr, "other.example.com:2333");
        assert_eq!(
            ssh.data_addr, "other.example.com:2333",
            "a claim with its own server must not send its lanes to the client-wide data default"
        );

        let web = client.services.get("web").unwrap().profile();
        assert_eq!(web.control_addr, "primary.example.com:2333");
        assert_eq!(
            web.data_addr, "primary-data.example.com:2343",
            "a claim without its own remote_addr inherits the data-plane default"
        );
    }

    /// `[transparent.noise].data_enable = true` on the lanes: the table's keys
    /// are the control channel's and the lanes' at once (one pair per host),
    /// and the generated profile carries the resolved switch to the engine.
    #[test]
    fn noise_lanes_inherit_the_table_keys() {
        let config = Config::from_str(
            r#"
config_version = 2

[transparent]
tun = "l3test0"

[transparent.control]
default_addr = "example.com:2333"

[transparent.noise]
data_enable = true
public_key = "mEnUEACy9UrTBmwoCJb6fcKWBRdvfD9XzuBVsroOLFg="
private_key = "8JlJQXXN0lFqz5ghIjJRq3bfRiCDKJHuXxbfu5jIxWE="

[transparent.claims.web]
remote_bind_addr = "10.99.0.1:8443"
"#,
        )
        .unwrap();

        let client = config.into_l3_client().unwrap().client.unwrap();
        let service = client.services.get("web").unwrap();
        let profile = service.profile();
        // Control: KK with the table's keys (the same pair the lanes use).
        assert_eq!(profile.noise.public_key, TEST_SERVER_PUBLIC);
        assert_eq!(&*profile.noise.private_key, TEST_CLIENT_PRIVATE);
        // Lanes: encryption is on for this client, inherited by the claim.
        assert!(
            profile.data_enable,
            "the table's data_enable reaches the claim's profile"
        );
        assert!(service.data_enabled());
    }

    /// A claim's lanes are an equal share of its lane budget: two each when
    /// the key is unwritten, and the written budget divided among the claims
    /// that draw on that carrier.
    #[test]
    fn a_claims_lanes_are_an_equal_share_of_the_carriers_budget() {
        let lanes = |budget: &str, claims: &str| {
            let config = Config::from_str(&format!(
                r#"
config_version = 2

[transparent]
tun = "l3test0"

[transparent.control]
default_addr = "example.com:2333"

[transparent.noise]
public_key = "mEnUEACy9UrTBmwoCJb6fcKWBRdvfD9XzuBVsroOLFg="
private_key = "8JlJQXXN0lFqz5ghIjJRq3bfRiCDKJHuXxbfu5jIxWE="

[transparent.data]
{budget}

{claims}
"#
            ))
            .unwrap()
            .into_l3_client()
            .unwrap()
            .client
            .unwrap()
            .services;
            (
                config["web"].transparent_lanes,
                config.get("ssh").map(|s| s.transparent_lanes),
            )
        };
        let web = "[transparent.claims.web]\nremote_bind_addr = \"10.99.0.1:8443\"\n";
        let two =
            format!("{web}\n[transparent.claims.ssh]\nremote_bind_addr = \"10.99.0.1:2222\"\n");

        assert_eq!(
            lanes("", web).0,
            DEFAULT_CLAIM_LANES,
            "an unwritten budget is the default per claim: the budget is claims x that"
        );
        assert_eq!(
            lanes("", &two).0,
            DEFAULT_CLAIM_LANES,
            "and an unwritten budget does not divide a client's spare lanes onto it: every \
             claim starts with the same share, whatever its siblings are doing"
        );
        assert_eq!(
            lanes("", &two).1,
            Some(DEFAULT_CLAIM_LANES),
            "the default share is per claim, not a pool divided among them"
        );
        assert_eq!(
            lanes("tunnels = 4", &two).0,
            2,
            "four lanes over two claims is two each"
        );
        assert_eq!(
            lanes("tunnels = 4", &two).1,
            Some(2),
            "the share is equal, not first-come"
        );
        assert_eq!(
            lanes("tunnels = 5", &two).0,
            2,
            "a budget that does not divide evenly still gives every claim one (integer share)"
        );
        assert_eq!(
            lanes("tunnels = 2", web).0,
            2,
            "a single claim takes the whole budget"
        );
    }

    /// Lending is on unless the client says otherwise, and the switch reaches
    /// the claim the runtime reads it from.
    #[test]
    fn lending_is_on_unless_the_client_turns_it_off() {
        let base = r#"
config_version = 2

[transparent]
tun = "l3test0"

[transparent.control]
default_addr = "example.com:2333"

[transparent.noise]
public_key = "mEnUEACy9UrTBmwoCJb6fcKWBRdvfD9XzuBVsroOLFg="
private_key = "8JlJQXXN0lFqz5ghIjJRq3bfRiCDKJHuXxbfu5jIxWE="

"#;
        let claim = "[transparent.claims.web]\nremote_bind_addr = \"10.99.0.1:8443\"\n";

        let on = Config::from_str(&format!("{base}{claim}")).unwrap();
        let service = on.into_l3_client().unwrap().client.unwrap().services["web"].clone();
        assert!(service.transparent_lend);

        let off = Config::from_str(&format!(
            "{base}[transparent.data]\nlend = false\n\n{claim}"
        ))
        .unwrap();
        let service = off.into_l3_client().unwrap().client.unwrap().services["web"].clone();
        assert!(
            !service.transparent_lend,
            "an operator who turns lending off gets the equal split held static"
        );
    }

    /// The cap is on the budget the client resolves, not only on the one the
    /// operator wrote: a claim count whose default (two lanes each) exceeds it
    /// is refused with the budget to write, not silently dialled. 512 claims
    /// default to exactly 1024 lanes and load.
    #[test]
    fn a_default_lane_budget_above_the_cap_is_refused() {
        let config_with = |claims: usize| {
            let entries: Vec<String> = (0..claims)
                .map(|i| {
                    format!(
                        "[transparent.claims.c{i}]\nremote_bind_addr = \"10.99.{}.{}:8443\"\n",
                        i / 250,
                        i % 250 + 1
                    )
                })
                .collect();
            let entries = entries.concat();
            format!(
                r#"
config_version = 2

[transparent]
tun = "l3test0"

[transparent.control]
default_addr = "example.com:2333"

[transparent.noise]
public_key = "mEnUEACy9UrTBmwoCJb6fcKWBRdvfD9XzuBVsroOLFg="
private_key = "8JlJQXXN0lFqz5ghIjJRq3bfRiCDKJHuXxbfu5jIxWE="

{entries}
"#
            )
        };

        let err = format!("{:#}", Config::from_str(&config_with(513)).unwrap_err());
        assert!(
            err.contains("[transparent.data].tunnels")
                && err.contains("1026")
                && err.contains("1024"),
            "the refusal must name the key, the default and the cap: {err}"
        );

        let at_cap = Config::from_str(&config_with(512)).unwrap();
        assert_eq!(
            at_cap.into_l3_client().unwrap().client.unwrap().services["c0"].transparent_lanes,
            DEFAULT_CLAIM_LANES,
            "at the cap every claim still gets the default share"
        );
    }

    /// The old client-wide address key has no home in schema 2: the strict
    /// parse refuses it, and the block it belongs to has no alias for it.
    #[test]
    fn a_renamed_transparent_address_key_is_refused() {
        let base = r#"
config_version = 2

[transparent]
tun = "l3test0"

[transparent.control]
default_addr = "example.com:2333"

[transparent.noise]
public_key = "mEnUEACy9UrTBmwoCJb6fcKWBRdvfD9XzuBVsroOLFg="
private_key = "8JlJQXXN0lFqz5ghIjJRq3bfRiCDKJHuXxbfu5jIxWE="

[transparent.claims.web]
remote_bind_addr = "10.99.0.1:8443"
"#;
        let control = base.replace(
            "default_addr = \"example.com:2333\"",
            "default_remote_addr = \"example.com:2333\"",
        );
        let err = format!("{:#}", Config::from_str(&control).unwrap_err());
        assert!(
            err.contains("unknown field") && err.contains("default_remote_addr"),
            "the old key must be refused as an unknown field: {err}"
        );

        let data =
            format!("{base}\n[transparent.data]\ndefault_data_addr = \"example.com:2343\"\n");
        let err = format!("{:#}", Config::from_str(&data).unwrap_err());
        assert!(
            err.contains("unknown field") && err.contains("default_data_addr"),
            "the old key must be refused as an unknown field: {err}"
        );
    }

    /// A budget below the claim count is refused with the number to write: a
    /// claim's lane is a connection of its own, so some claim would otherwise
    /// have no carrier at all.
    #[test]
    fn a_lane_budget_below_the_claim_count_is_refused() {
        let err = format!(
            "{:#}",
            Config::from_str(
                r#"
config_version = 2

[transparent]
tun = "l3test0"

[transparent.control]
default_addr = "example.com:2333"

[transparent.noise]
public_key = "mEnUEACy9UrTBmwoCJb6fcKWBRdvfD9XzuBVsroOLFg="
private_key = "8JlJQXXN0lFqz5ghIjJRq3bfRiCDKJHuXxbfu5jIxWE="

[transparent.data]
tunnels = 1

[transparent.claims.web]
remote_bind_addr = "10.99.0.1:8443"

[transparent.claims.ssh]
remote_bind_addr = "10.99.0.1:2222"
"#
            )
            .unwrap_err()
        );
        assert!(
            err.contains("`[transparent.data].tunnels = 1`")
                && err.contains("`[transparent.data].tunnels = 2`")
                && err.contains("2 claim(s)"),
            "the refusal must name the key, the count and the count to write: {err}"
        );
    }

    /// The `[transparent.control]` block is where the server is named, so a
    /// block without one is refused — and the message names the block the
    /// reader actually wrote.
    #[test]
    fn a_claim_needs_a_server_to_dial() {
        let err = Config::from_str(
            r#"
config_version = 2

[transparent]

[transparent.noise]
public_key = "mEnUEACy9UrTBmwoCJb6fcKWBRdvfD9XzuBVsroOLFg="
private_key = "8JlJQXXN0lFqz5ghIjJRq3bfRiCDKJHuXxbfu5jIxWE="

[transparent.claims.web]
remote_bind_addr = "10.99.0.1:8443"
"#,
        )
        .unwrap_err();

        let message = format!("{err:#}");
        assert!(
            message.contains("[transparent.control].default_addr"),
            "the refusal must name the block the reader wrote, got: {message}"
        );
    }

    /// An L3 client has claims and nothing else: a forwarding key has no home
    /// in the model, and the parse says so rather than ignoring it.
    #[test]
    fn a_claim_has_no_home_for_forwarding_keys() {
        let err = Config::from_str(
            r#"
config_version = 2

[transparent]

[transparent.control]
default_addr = "example.com:2333"

[transparent.noise]
public_key = "mEnUEACy9UrTBmwoCJb6fcKWBRdvfD9XzuBVsroOLFg="
private_key = "8JlJQXXN0lFqz5ghIjJRq3bfRiCDKJHuXxbfu5jIxWE="

[transparent.claims.web]
remote_bind_addr = "10.99.0.1:8443"
local_addr = "127.0.0.1:8080"
"#,
        )
        .unwrap_err();

        let message = format!("{err:#}");
        assert!(
            message.contains("unknown field `local_addr`"),
            "a key the model has no home for must be an unknown field, got: {message}"
        );
    }

    /// A claim never multiplexes: its data channels are carrier connections of
    /// its own, which is what `ClientServiceConfig::uses_pool` derives from the
    /// service type — the shape is a property of the model, not a key.
    /// A block that never went through `Config::from_str` has no lowering;
    /// the runtime reads `client_config()` and must get a named error rather
    /// than an empty client.
    #[test]
    fn an_unvalidated_block_has_no_lowered_client() {
        let block = TransparentClientConfig::default();
        let err = block.client_config().unwrap_err();
        assert!(format!("{err:#}").contains("not validated"), "{err:#}");
    }

    #[test]
    fn a_claim_never_multiplexes() {
        let config = Config::from_str(
            r#"
config_version = 2

[transparent]

[transparent.control]
default_addr = "example.com:2333"

[transparent.noise]
public_key = "mEnUEACy9UrTBmwoCJb6fcKWBRdvfD9XzuBVsroOLFg="
private_key = "8JlJQXXN0lFqz5ghIjJRq3bfRiCDKJHuXxbfu5jIxWE="

[transparent.claims.web]
remote_bind_addr = "10.99.0.1:8443"
"#,
        )
        .unwrap();
        let client = config.into_l3_client().unwrap().client.unwrap();
        assert!(!client.services["web"].uses_pool());
    }

    /// A claim never multiplexes: it has no pool to size, so its lanes are
    /// connections of its own and `tunnels` is a budget rather than a width.
    /// The carrier is not a key anywhere, which is what this pins: a claim over
    /// mhd is what the runtime chooses when the path carries it.
    #[test]
    fn a_mhd_carrier_is_not_a_key_a_claim_can_write() {
        let config = r#"
config_version = 2

[transparent]

[transparent.control]
default_addr = "example.com:2333"

[transparent.noise]
public_key = "mEnUEACy9UrTBmwoCJb6fcKWBRdvfD9XzuBVsroOLFg="
private_key = "8JlJQXXN0lFqz5ghIjJRq3bfRiCDKJHuXxbfu5jIxWE="

[transparent.data]
tunnels = 2

[transparent.claims.web]
remote_bind_addr = "10.99.0.1:8443"
"#;
        let client = Config::from_str(config)
            .unwrap()
            .into_l3_client()
            .unwrap()
            .client
            .unwrap();
        assert!(!client.services["web"].uses_pool());
        assert_eq!(
            client.services["web"].lanes(),
            2,
            "two lanes for one claim: the budget is its connection count"
        );

        // The carrier is not a key anywhere in schema 2: the strict parse
        // refuses the old selector by name.
        let with_carrier = config.replace(
            "[transparent.data]\ntunnels = 2",
            "[transparent.data]\ndefault_carrier = \"mhd\"",
        );
        let message = format!("{:#}", Config::from_str(&with_carrier).unwrap_err());
        assert!(
            message.contains("unknown field") && message.contains("default_carrier"),
            "the refusal must name the unknown key, got: {message}"
        );
    }

    /// A claim's lane count is its share of the client's budget, never its own
    /// key: the budget belongs to the carrier the claims share, so `tunnels`
    /// has no home on a claim and the strict parse refuses it by name.
    #[test]
    fn a_claim_cannot_size_its_own_lanes() {
        let err = format!(
            "{:#}",
            Config::from_str(
                r#"
config_version = 2

[transparent]

[transparent.control]
default_addr = "example.com:2333"

[transparent.noise]
public_key = "mEnUEACy9UrTBmwoCJb6fcKWBRdvfD9XzuBVsroOLFg="
private_key = "8JlJQXXN0lFqz5ghIjJRq3bfRiCDKJHuXxbfu5jIxWE="

[transparent.claims.web]
remote_bind_addr = "10.99.0.1:8443"
tunnels = 2
"#
            )
            .unwrap_err()
        );
        assert!(
            err.contains("unknown field") && err.contains("tunnels"),
            "a claim has no lane count of its own: {err}"
        );
    }

    /// Both old retry keys have no home in schema 2: the strict parse refuses
    /// them as unknown fields at both levels the L3 model has, and the key
    /// that remains is `retry_backoff_max`.
    #[test]
    fn retry_caps_are_named_for_what_they_do() {
        let err = format!(
            "{:#}",
            Config::from_str(
                r#"
config_version = 2

[transparent]

[transparent.control]
default_addr = "example.com:2333"
default_retry_interval = 3

[transparent.noise]
public_key = "mEnUEACy9UrTBmwoCJb6fcKWBRdvfD9XzuBVsroOLFg="
private_key = "8JlJQXXN0lFqz5ghIjJRq3bfRiCDKJHuXxbfu5jIxWE="

[transparent.claims.web]
remote_bind_addr = "10.99.0.1:8443"
retry_interval = 2
"#
            )
            .unwrap_err()
        );
        assert!(
            err.contains("unknown field")
                && (err.contains("default_retry_interval") || err.contains("retry_interval")),
            "the old retry key must be refused as an unknown field: {err}"
        );
    }

    /// The status API is part of the L3 model too: the same two keys under
    /// `[transparent.status]`, lowered onto the client the L3 run executes.
    #[test]
    fn a_transparent_client_can_serve_the_status_api() {
        let config = Config::from_str(
            r#"
config_version = 2

[transparent]

[transparent.control]
default_addr = "example.com:2333"

[transparent.noise]
public_key = "mEnUEACy9UrTBmwoCJb6fcKWBRdvfD9XzuBVsroOLFg="
private_key = "8JlJQXXN0lFqz5ghIjJRq3bfRiCDKJHuXxbfu5jIxWE="

[transparent.status]
bind_addr = "127.0.0.1:9091"
token = "status-token"

[transparent.claims.web]
remote_bind_addr = "10.99.0.1:8443"
"#,
        )
        .unwrap();
        let client = config.into_l3_client().unwrap().client.unwrap();
        let status = client.status.unwrap();
        assert_eq!(status.bind_addr, "127.0.0.1:9091");
        assert_eq!(&*status.token, "status-token");

        // Half a credential is refused, and the message names the block the
        // reader wrote.
        let err = format!(
            "{:#}",
            Config::from_str(
                r#"
config_version = 2

[transparent]

[transparent.control]
default_addr = "example.com:2333"

[transparent.noise]
public_key = "mEnUEACy9UrTBmwoCJb6fcKWBRdvfD9XzuBVsroOLFg="
private_key = "8JlJQXXN0lFqz5ghIjJRq3bfRiCDKJHuXxbfu5jIxWE="

[transparent.status]
bind_addr = "127.0.0.1:9091"
token = ""

[transparent.claims.web]
remote_bind_addr = "10.99.0.1:8443"
"#
            )
            .unwrap_err()
        );
        assert!(
            err.contains("[transparent].status.token"),
            "the refusal must name the block the reader wrote: {err}"
        );
    }
}
