use anyhow::{Context, Result, bail};
use std::collections::HashMap;
use std::path::Path;

use crate::config::parsing::{
    CarrierPreference, ClientConfig, ClientServiceConfig, Config, MaskedString, ResolvedProfile,
};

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
        } else if !server.noise.public_key.is_empty() {
            out.push_str(
                "  client default: legacy [server.noise].public_key + [server].default_token\n",
            );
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
        if let Some(profile) = service.profile() {
            profiles.entry(profile.name.clone()).or_insert(profile);
        }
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
        let profile_name = profile.map_or("(unresolved)", |profile| profile.name.as_str());
        let session = service.control_endpoint(client);
        let data = service.data_endpoint(client);
        let transport = if service.data_enabled_with(client.noise.data_enable.unwrap_or(true)) {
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

/// Rewrite a version-1 config into the version-2 client-profile shape.
///
/// The transformation is deterministic and lossless for every accepted v1
/// config: services keep their definitions, per-service endpoint/token/Noise
/// overrides become named server profiles, one host identity is emitted under
/// `[client.identities.host]`, and a server's legacy single-client pair becomes
/// a `[server.clients.default]` entry. Comments and formatting are not
/// preserved; the output is a normalised config.
pub fn migrate(path: &Path) -> Result<String> {
    let source = std::fs::read_to_string(path)
        .with_context(|| format!("failed to read the config {}", path.display()))?;
    let parsed = Config::from_str(&source)
        .map_err(|e| e.context(format!("Failed to load {}", path.display())))?;
    let version = parsed.config_version.unwrap_or(1);
    if version >= 2 {
        bail!("{} is already config_version = {version}", path.display());
    }
    let mut doc: toml::Value =
        toml::from_str(&source).with_context(|| "Failed to parse the config")?;
    let Some(root) = doc.as_table_mut() else {
        bail!("the config root is not a table");
    };
    root.insert("config_version".to_owned(), toml::Value::Integer(2));

    if let (Some(parsed_client), Some(toml::Value::Table(client_table))) =
        (parsed.client.as_ref(), root.get_mut("client"))
    {
        migrate_client(parsed_client, client_table);
    }
    if let (Some(parsed_server), Some(toml::Value::Table(server_table))) =
        (parsed.server.as_ref(), root.get_mut("server"))
    {
        migrate_server(parsed_server, server_table);
    }
    toml::to_string(&doc).context("Failed to render the migrated config")
}

#[expect(
    clippy::too_many_lines,
    reason = "one migration pass: profiles, identities, services and legacy-key removal \
              belong to the same transformation"
)]
fn migrate_client(original: &ClientConfig, table: &mut toml::Table) {
    let mut identities: Vec<(String, String)> = Vec::new();
    let mut profile_keys: HashMap<String, String> = HashMap::new();
    let mut profiles = toml::map::Map::new();
    let mut assigned: HashMap<String, String> = HashMap::new();

    let mut service_names: Vec<&String> = original.services.keys().collect();
    service_names.sort();
    for name in service_names {
        let service = &original.services[name];
        let Some(profile) = service.profile() else {
            continue;
        };
        let key = format!(
            "{}\u{0}{}\u{0}{}\u{0}{}\u{0}{}",
            profile.control_addr,
            profile.data_addr,
            &*profile.token,
            &*profile.noise.private_key,
            profile.noise.public_key,
        );
        let profile_name = if let Some(existing) = profile_keys.get(&key) {
            existing.clone()
        } else {
            let profile_name = if profiles.is_empty() {
                "default".to_owned()
            } else {
                format!("server-{}", profiles.len() + 1)
            };
            profile_keys.insert(key, profile_name.clone());
            let identity_name = identity_for(&mut identities, &profile.noise.private_key);
            let mut p = toml::map::Map::new();
            p.insert(
                "control_addr".to_owned(),
                toml::Value::String(profile.control_addr.clone()),
            );
            p.insert(
                "data_addr".to_owned(),
                toml::Value::String(profile.data_addr.clone()),
            );
            p.insert(
                "token".to_owned(),
                toml::Value::String((*profile.token).to_owned()),
            );
            p.insert("identity".to_owned(), toml::Value::String(identity_name));
            #[cfg(feature = "multiplex")]
            p.insert(
                "tunnels".to_owned(),
                toml::Value::Integer(i64::try_from(profile.tunnels).unwrap_or(i64::MAX)),
            );
            if let Some(retry) = profile.retry_backoff_max {
                p.insert(
                    "retry_backoff_max".to_owned(),
                    toml::Value::Integer(i64::try_from(retry).unwrap_or(i64::MAX)),
                );
            }
            if let Some(heartbeat) = profile.heartbeat_timeout {
                p.insert(
                    "heartbeat_timeout".to_owned(),
                    toml::Value::Integer(i64::try_from(heartbeat).unwrap_or(i64::MAX)),
                );
            }
            if profile.carrier != CarrierPreference::Auto {
                p.insert(
                    "carrier".to_owned(),
                    toml::Value::String(
                        match profile.carrier {
                            CarrierPreference::Mhd => "mhd",
                            CarrierPreference::Tcp => "tcp",
                            CarrierPreference::Auto => "auto",
                        }
                        .to_owned(),
                    ),
                );
            }
            let mut noise = toml::map::Map::new();
            noise.insert(
                "public_key".to_owned(),
                toml::Value::String(profile.noise.public_key.clone()),
            );
            noise.insert(
                "data_enable".to_owned(),
                toml::Value::Boolean(profile.data_enable),
            );
            p.insert("noise".to_owned(), toml::Value::Table(noise));
            profiles.insert(profile_name.clone(), toml::Value::Table(p));
            profile_name
        };
        assigned.insert(name.clone(), profile_name);
    }

    // Every service now names its profile; the legacy per-service overrides
    // have been folded into it.
    if let Some(toml::Value::Table(services)) = table.get_mut("services") {
        for (name, value) in services.iter_mut() {
            if let Some(profile) = assigned.get(name)
                && let Some(service) = value.as_table_mut()
            {
                service.insert("server".to_owned(), toml::Value::String(profile.clone()));
                service.remove("remote_addr");
                service.remove("token");
                service.remove("retry_backoff_max");
                if let Some(toml::Value::Table(noise)) = service.get_mut("noise") {
                    noise.remove("public_key");
                    noise.remove("private_key");
                    if noise.is_empty() {
                        service.remove("noise");
                    }
                }
            }
        }
    }

    let mut identity_table = toml::map::Map::new();
    for (name, key) in identities {
        let mut entry = toml::map::Map::new();
        entry.insert("private_key".to_owned(), toml::Value::String(key));
        identity_table.insert(name, toml::Value::Table(entry));
    }
    if !identity_table.is_empty() {
        table.insert("identities".to_owned(), toml::Value::Table(identity_table));
    }
    table.insert("servers".to_owned(), toml::Value::Table(profiles));

    // The legacy default-server blocks are no longer read once every service
    // names a profile.
    table.remove("default_token");
    table.remove("control");
    table.remove("data");
    table.remove("noise");
}

fn identity_for(identities: &mut Vec<(String, String)>, private_key: &MaskedString) -> String {
    if let Some((name, _)) = identities
        .iter()
        .find(|(_, key)| key.as_str() == &**private_key)
    {
        return name.clone();
    }
    let name = if identities.is_empty() {
        "host".to_owned()
    } else {
        format!("host-{}", identities.len() + 1)
    };
    identities.push((name.clone(), (**private_key).to_owned()));
    name
}

fn migrate_server(original: &crate::config::ServerConfig, table: &mut toml::Table) {
    if original.noise.public_key.is_empty() && original.default_token.is_empty() {
        return;
    }
    let mut clients = table
        .get("clients")
        .and_then(toml::Value::as_table)
        .cloned()
        .unwrap_or_default();
    let name = if clients.contains_key("default") {
        "legacy".to_owned()
    } else {
        "default".to_owned()
    };
    let mut client = toml::map::Map::new();
    client.insert(
        "public_key".to_owned(),
        toml::Value::String(original.noise.public_key.clone()),
    );
    client.insert(
        "token".to_owned(),
        toml::Value::String((*original.default_token).to_owned()),
    );
    clients.insert(name, toml::Value::Table(client));
    table.insert("clients".to_owned(), toml::Value::Table(clients));
    table.remove("default_token");
    if let Some(toml::Value::Table(noise)) = table.get_mut("noise") {
        noise.remove("public_key");
    }
}
