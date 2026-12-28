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
                let tokens = 1 + usize::from(client.previous_token.is_some());
                out.push_str(&format!(
                    "  client {name}: allow_ports={allow} tokens={tokens}\n"
                ));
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
    let mut profiles: HashMap<String, &ResolvedProfile> = HashMap::new();
    for service in client.services.values() {
        let profile = service.profile();
        profiles.entry(profile.name.clone()).or_insert(profile);
    }
    let mut profile_names: Vec<&String> = profiles.keys().collect();
    profile_names.sort();
    for name in profile_names {
        let profile = profiles[name];
        out.push_str(&format!(
            "  server_profile {name}: control={} data={} token=MASKED carrier={:?}",
            profile.control_addr, profile.data_addr, profile.carrier
        ));
        #[cfg(feature = "multiplex")]
        out.push_str(&format!(" tunnels={}", profile.tunnels));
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
