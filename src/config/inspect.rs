use std::collections::HashMap;
use std::path::Path;

use crate::config::parsing::{ClientConfig, ClientServiceConfig, Config, ResolvedProfile};

/// A masked, human-readable description of the effective configuration.
///
/// This is what `molehill --check` and `--show-config` print: the runtime's own
/// resolution path (the validated [`Config`] and each service's
/// [`ResolvedProfile`]) is the source, so the view cannot disagree with what
/// the daemon would run. Secrets are always masked.
#[expect(
    clippy::format_push_string,
    reason = "the effective view is assembled once per CLI invocation; write! macros would \
              obscure the literal line layout for no operational gain"
)]
pub fn describe(path: &Path, config: &Config, mode: &str) -> String {
    let mut out = String::new();
    out.push_str(&format!("config: {}\n", path.display()));
    if mode == "server"
        && let Some(server) = &config.server
    {
        out.push_str("mode: server\n");
        out.push_str(&format!("  control: {}\n", server.control.bind_addr));
        #[cfg(feature = "multiplex")]
        out.push_str(&format!("  data: {}\n", server.data_bind_addr()));
        out.push_str(&format!(
            "  allow_ports: {}\n",
            if server.allow_ports.is_empty() {
                "(none)".to_owned()
            } else {
                server
                    .allow_ports
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(",")
            }
        ));
        if !server.clients.is_empty() {
            let mut names: Vec<&String> = server.clients.keys().collect();
            names.sort();
            for name in names {
                let client = &server.clients[name];
                let allow = client.allow_ports.as_ref().map_or_else(
                    || "inherited".to_owned(),
                    |ports| {
                        ports
                            .iter()
                            .map(ToString::to_string)
                            .collect::<Vec<_>>()
                            .join(",")
                    },
                );
                out.push_str(&format!("  client {name}: allow_ports={allow}\n"));
            }
        }
        if server.transparent.is_some() {
            out.push_str("  transparent: enabled\n");
        }
    }
    if mode == "client"
        && let Some(client) = &config.client
    {
        describe_client(&mut out, client);
    }
    if mode == "transparent"
        && let Some(transparent) = &config.transparent
    {
        out.push_str("mode: transparent client\n");
        if let Some(lowered) = &transparent.lowered {
            describe_client(&mut out, lowered);
        } else {
            let mut names: Vec<&String> = transparent.claims.keys().collect();
            names.sort();
            for name in names {
                let claim = &transparent.claims[name];
                out.push_str(&format!(
                    "  claim {name}: public={} enabled=true\n",
                    claim.remote_bind_addr
                ));
            }
        }
    }
    out
}

#[expect(
    clippy::format_push_string,
    reason = "as in describe: one human-readable report per invocation, not a hot path"
)]
fn describe_client(out: &mut String, client: &ClientConfig) {
    let mut identities: Vec<&String> = client.identities.keys().collect();
    identities.sort();
    for name in identities {
        out.push_str(&format!("  identity {name}: private_key=MASKED\n"));
    }
    let mut profiles: HashMap<String, (&ResolvedProfile, Option<usize>)> = HashMap::new();
    for service in client.services.values() {
        let profile = service.profile();
        // A transparent claim's profile carries a lane count, not a pool
        // width: its channels are the carrier connections themselves, resolved
        // by the L3 lowering from the lane budget. Printing the forwarding
        // default (`tunnels=4`) for a claim that actually runs two lanes (or
        // an operator's `[transparent.data] tunnels`) was the wrong number.
        let lanes = (service.service_type == crate::config::ServiceType::Transparent)
            .then(|| service.lanes());
        profiles
            .entry(profile.name.clone())
            .or_insert((profile, lanes));
    }
    let mut profile_names: Vec<&String> = profiles.keys().collect();
    profile_names.sort();
    for name in profile_names {
        let (profile, lanes) = profiles[name];
        out.push_str(&format!(
            "  server_profile {name}: enabled={} control={} data={} carrier={:?}",
            profile.enabled, profile.control_addr, profile.data_addr, profile.carrier
        ));
        if let Some(lanes) = lanes {
            out.push_str(&format!(" lanes={lanes}"));
        } else {
            #[cfg(feature = "multiplex")]
            out.push_str(&format!(" tunnels={}", profile.tunnels));
        }
        if let Some(retry) = profile.retry_backoff_max {
            out.push_str(&format!(" retry_backoff_max={retry}"));
        }
        if let Some(heartbeat) = profile.heartbeat_timeout {
            out.push_str(&format!(" heartbeat_timeout={heartbeat}"));
        }
        out.push('\n');
    }
    let mut services: Vec<&ClientServiceConfig> = client.services.values().collect();
    services.sort_by(|a, b| a.name.cmp(&b.name));
    for service in services {
        let profile = service.profile();
        let profile_name = profile.name.as_str();
        let session = service.control_endpoint();
        let data = service.data_endpoint();
        let transport = if service.data_enabled() {
            "noise"
        } else {
            "plain"
        };
        out.push_str(&format!(
            "  service {}: profile={profile_name} session={session} data={data} data_transport={transport} protocol={} local={} public={} enabled={}\n",
            service.name,
            match service.service_type {
                crate::config::ServiceType::Tcp => "tcp",
                crate::config::ServiceType::Udp => "udp",
                crate::config::ServiceType::Transparent => "transparent",
            },
            if service.service_type == crate::config::ServiceType::Transparent {
                "(claimed)"
            } else {
                service.local_addr.as_str()
            },
            service.remote_bind_addr,
            service.is_enabled(),
        ));
    }
    if let Some(status) = &client.status {
        out.push_str(&format!(
            "  status: http://{}/status token=MASKED\n",
            status.bind_addr
        ));
    }
}

/// The token length below which `--check` warns that a status token is short.
///
/// The generated token is 64 hex characters (256 bits) and the docs tell an
/// operator to keep it long and random; 32 characters is a plain floor for
/// that advice. Load still accepts a shorter token down to
/// `MIN_STATUS_TOKEN_LEN`; this warning is advice, not a refusal.
const SHORT_STATUS_TOKEN: usize = 32;

/// What `--check` / `--show-config` flag without refusing the configuration.
///
/// These are states that load and run but surprise the operator: a server
/// whose empty `allow_ports` rejects every registration, a short status token,
/// and a config file another local user can read (it can carry a Noise private
/// key and the status token). Warnings go to stderr and change neither the
/// exit status nor the effective view on stdout.
///
/// Only the CLI check path calls this: a `WARN` line from the daemon would
/// break the log budget (`tests/log_budget_test.rs`), and a healthy run emits
/// none.
#[must_use]
pub fn warnings(path: &Path, config: &Config, mode: &str) -> Vec<String> {
    let mut out = Vec::new();
    if mode == "server"
        && let Some(server) = &config.server
        && server.allow_ports.is_empty()
    {
        out.push(
            "`[server].allow_ports` is empty, so every registration is rejected by policy. \
             List the ports or ranges clients may expose, for example \
             `allow_ports = [\"5202-5299\"]`."
                .to_owned(),
        );
    }
    let (block, status) = match mode {
        "client" => (
            "[client.status]",
            config
                .client
                .as_ref()
                .and_then(|client| client.status.as_ref()),
        ),
        "transparent" => (
            "[transparent.status]",
            config
                .transparent
                .as_ref()
                .and_then(|transparent| transparent.status.as_ref()),
        ),
        _ => ("", None),
    };
    if let Some(status) = status {
        let length = status.token.chars().count();
        if length < SHORT_STATUS_TOKEN {
            out.push(format!(
                "`{block}.token` is {length} characters; `molehill --gen-token` makes a \
                 64-character one, and a short token is guessable. Generate a long random one \
                 with `molehill --gen-token` for anything reachable beyond this host."
            ));
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(metadata) = std::fs::metadata(path) {
            let bits = metadata.permissions().mode() & 0o777;
            if bits & 0o077 != 0 {
                out.push(format!(
                    "{} has mode {bits:04o}: it is readable by group or other, and a config can \
                     carry a Noise private key and a status token. Restrict it with `chmod 600 \
                     {}`.",
                    path.display(),
                    path.display()
                ));
            }
        }
    }
    #[cfg(not(unix))]
    let _ = path;
    out
}

#[cfg(all(test, feature = "client", feature = "transparent", mh_l3_client))]
mod tests {
    #![expect(
        clippy::unwrap_used,
        reason = "tests unwrap values they just constructed"
    )]
    use super::*;
    use crate::config::parsing::{TEST_CLIENT_PRIVATE, TEST_SERVER_PUBLIC};

    fn transparent(data: &str) -> Config {
        let source = format!(
            r#"
config_version = 2

[transparent]
tun = "l3test0"

[transparent.control]
default_addr = "example.com:2333"

[transparent.noise]
public_key = "{TEST_SERVER_PUBLIC}"
private_key = "{TEST_CLIENT_PRIVATE}"

{data}

[transparent.claims.web]
remote_bind_addr = "10.99.0.1:8443"
"#
        );
        Config::from_str(&source).unwrap()
    }

    /// The claim's width is its lane count, never the forwarding pool's
    /// default tunnel count: a single claim defaults to two lanes, and the
    /// effective view used to print `tunnels=4`.
    #[test]
    fn a_claim_reports_its_lanes_not_the_forwarding_pool_width() {
        let config = transparent("");
        let view = describe(Path::new("client.toml"), &config, "transparent");
        assert!(view.contains("server_profile web:"), "{view}");
        assert!(
            view.contains("lanes=2"),
            "the claim's default is two lanes:\n{view}"
        );
        assert!(
            !view.contains("tunnels=4"),
            "the forwarding default is not the claim's width:\n{view}"
        );
    }

    /// A written lane budget reaches the view: `tunnels = 6` on one claim.
    #[test]
    fn a_claim_reports_the_configured_lane_budget() {
        let config = transparent("[transparent.data]\ntunnels = 6");
        let view = describe(Path::new("client.toml"), &config, "transparent");
        assert!(
            view.contains("lanes=6"),
            "the written budget is the claim's lane count:\n{view}"
        );
    }
}
