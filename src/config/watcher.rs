use crate::Config;
#[cfg(feature = "hot-reload")]
use crate::config::{ClientConfig, ClientServiceConfig};
#[cfg(feature = "hot-reload")]
use anyhow::Context;
use anyhow::{Result, anyhow};
#[cfg(feature = "hot-reload")]
use std::collections::HashMap;
#[cfg(feature = "hot-reload")]
use std::env;
use std::path::{Path, PathBuf};
#[cfg(feature = "hot-reload")]
use std::time::Duration;
use tokio::sync::{broadcast, mpsc};
#[cfg(feature = "hot-reload")]
use tracing::{debug, error, info, instrument};

#[cfg(feature = "hot-reload")]
use notify::{EventKind, RecursiveMode, Watcher};

#[derive(Debug, PartialEq, Eq, Clone)]
pub enum ConfigChange {
    General(Box<Config>), // Trigger a full restart
    #[cfg(feature = "hot-reload")]
    ClientChange(Box<ClientServiceChange>),
}

#[cfg(feature = "hot-reload")]
#[derive(Debug, PartialEq, Eq, Clone)]
pub enum ClientServiceChange {
    Add(Box<ClientServiceConfig>),
    Delete(String),
}

#[cfg(feature = "hot-reload")]
trait InstanceConfig: Clone {
    type ServiceConfig: PartialEq + Eq + Clone;
    fn equal_without_service(&self, rhs: &Self) -> bool;
    fn service_delete_change(s: String) -> ConfigChange;
    fn service_add_change(cfg: Self::ServiceConfig) -> ConfigChange;
    fn get_services(&self) -> &HashMap<String, Self::ServiceConfig>;
}

#[cfg(feature = "hot-reload")]
impl InstanceConfig for ClientConfig {
    type ServiceConfig = ClientServiceConfig;
    fn equal_without_service(&self, rhs: &Self) -> bool {
        // A profile's `enabled` switch is the one session-level setting that
        // changes only whether its services run: it is applied by the service
        // diffs below, not by a process restart. Every other profile setting
        // still requires the restart a General change triggers.
        fn comparable(mut config: ClientConfig) -> ClientConfig {
            config.services.clear();
            for profile in config.servers.values_mut() {
                profile.enabled = None;
            }
            config
        }

        let left = comparable(self.clone());
        let right = comparable(rhs.clone());

        left == right
    }
    fn service_delete_change(s: String) -> ConfigChange {
        ConfigChange::ClientChange(Box::new(ClientServiceChange::Delete(s)))
    }
    fn service_add_change(cfg: Self::ServiceConfig) -> ConfigChange {
        ConfigChange::ClientChange(Box::new(ClientServiceChange::Add(Box::new(cfg))))
    }
    fn get_services(&self) -> &HashMap<String, Self::ServiceConfig> {
        &self.services
    }
}

pub struct ConfigWatcherHandle {
    pub event_rx: mpsc::UnboundedReceiver<ConfigChange>,
}

impl ConfigWatcherHandle {
    pub async fn new(path: &Path, shutdown_rx: broadcast::Receiver<bool>) -> Result<Self> {
        let (event_tx, event_rx) = mpsc::unbounded_channel();
        let origin_cfg = Config::from_file(path).await?;

        // Initial start
        event_tx
            .send(ConfigChange::General(Box::new(origin_cfg.clone())))
            .map_err(|e| anyhow!("Failed to send the initial config event: {e}"))?;

        tokio::spawn(config_watcher(
            path.to_owned(),
            shutdown_rx,
            event_tx,
            origin_cfg,
        ));

        Ok(ConfigWatcherHandle { event_rx })
    }
}

// Fake config watcher when compiling without `notify`
#[cfg(not(feature = "hot-reload"))]
async fn config_watcher(
    _path: PathBuf,
    mut shutdown_rx: broadcast::Receiver<bool>,
    _event_tx: mpsc::UnboundedSender<ConfigChange>,
    _old: Config,
) -> Result<()> {
    // Do nothing except waiting for ctrl-c
    let _ = shutdown_rx.recv().await;
    Ok(())
}

/// How long a config change must stay quiet before one rescan runs.
///
/// A single editor save emits several inotify events for the same file — a
/// write plus a metadata change, or the rename pair an atomic save uses — and
/// the loop used to rescan once per event: one save produced two "Rescan the
/// configuration" lines, three for an invalid file. Waiting for the burst to go
/// quiet makes one save one rescan and one parse, so an invalid edit is one
/// parse error rather than a stack of them.
#[cfg(feature = "hot-reload")]
const RESCAN_QUIET: Duration = Duration::from_millis(200);

/// Wait until one burst of watcher events has gone quiet, collecting the
/// event paths into `burst`.
///
/// Returns `false` when the watcher channel closed or shutdown was requested,
/// so the caller stops without rescanning; `true` means the burst is over and
/// the caller decides whether it touched the config. An event arriving inside
/// the window restarts it, which is what keeps an editor's multi-event save one
/// rescan.
#[cfg(feature = "hot-reload")]
async fn wait_for_quiet(
    fevent_rx: &mut mpsc::UnboundedReceiver<PathBuf>,
    shutdown_rx: &mut broadcast::Receiver<bool>,
    burst: &mut Vec<PathBuf>,
) -> bool {
    loop {
        tokio::select! {
            () = tokio::time::sleep(RESCAN_QUIET) => return true,
            _ = shutdown_rx.recv() => return false,
            more = fevent_rx.recv() => match more {
                // Another event in the same burst: the quiet window restarts.
                Some(path) => burst.push(path),
                // The notify callback (and its sender) is gone: nothing more
                // can arrive, so the caller's loop should end.
                None => return false,
            },
        }
    }
}

/// Whether one event path in a watched directory is about the config: the link
/// itself, the file it resolves to, or a file named like either. An atomic
/// save can name only the temporary file while the rename names the config; a
/// Kubernetes `ConfigMap` swap names the `..data` link instead, which the caller
/// catches by the resolved target changing.
#[cfg(feature = "hot-reload")]
fn event_touches_config(event: &Path, link: &Path, target: &Path) -> bool {
    event == link
        || event == target
        || event
            .file_name()
            .is_some_and(|name| Some(name) == link.file_name() || Some(name) == target.file_name())
}

/// Re-resolve the config's symlink target after a burst, moving the watch when
/// the target's directory moved (a `ConfigMap` swap points `..data` at a new
/// directory). Returns whether the target changed — which is itself a change
/// the burst caused, even when the event named only the link.
#[cfg(feature = "hot-reload")]
fn refresh_config_target<W: Watcher>(
    watcher: &mut W,
    link: &Path,
    link_parent: &Path,
    target: &mut PathBuf,
    target_parent: &mut Option<PathBuf>,
) -> bool {
    let new_target = std::fs::canonicalize(link).unwrap_or_else(|_| target.clone());
    if new_target == *target {
        return false;
    }
    let new_parent = new_target.parent().map(Path::to_path_buf);
    if new_parent != *target_parent {
        if let Some(old) = target_parent.as_deref()
            && old != link_parent
        {
            let _ = watcher.unwatch(old);
        }
        if let Some(new) = new_parent.as_deref()
            && new != link_parent
            && let Err(e) = watcher.watch(new, RecursiveMode::NonRecursive)
        {
            debug!(
                "could not watch the new config target directory {}: {e:#}",
                new.display()
            );
        }
    }
    *target_parent = new_parent;
    *target = new_target;
    true
}

#[cfg(feature = "hot-reload")]
#[instrument(skip(shutdown_rx, event_tx, old))]
async fn config_watcher(
    path: PathBuf,
    mut shutdown_rx: broadcast::Receiver<bool>,
    event_tx: mpsc::UnboundedSender<ConfigChange>,
    mut old: Config,
) -> Result<()> {
    let (fevent_tx, mut fevent_rx) = mpsc::unbounded_channel::<PathBuf>();
    let path = if path.is_absolute() {
        path
    } else {
        env::current_dir()?.join(path)
    };
    let parent_path = path
        .parent()
        .ok_or_else(|| anyhow!("Config file has no parent directory: {}", path.display()))?;
    let link_parent = parent_path.to_path_buf();
    // Resolve the config path through any symlinks and watch the directory the
    // real file lives in as well as the link's own: a Kubernetes ConfigMap
    // mounts `config.toml -> ..data/config.toml` and swaps `..data` to a new
    // timestamped directory, so an event arrives for a path the link's parent
    // never names. Re-resolved on every burst so the new target directory is
    // watched too, and an in-place edit of the target file is seen.
    let mut target = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
    let mut target_parent = target.parent().map(Path::to_path_buf);
    let mut watcher =
        notify::recommended_watcher(move |res: Result<notify::Event, _>| match res {
            Ok(e) => {
                // Symlink swaps arrive as a rename or create/remove pair, not
                // only as a data modification: take all three and let the
                // watcher loop decide whether the burst touched the config.
                if matches!(
                    e.kind,
                    EventKind::Modify(_) | EventKind::Create(_) | EventKind::Remove(_)
                ) {
                    for event_path in e.paths {
                        let _ = fevent_tx.send(event_path);
                    }
                }
            }
            Err(e) => error!("watch error: {:#}", e),
        })?;

    watcher.watch(&link_parent, RecursiveMode::NonRecursive)?;
    if let Some(parent) = target_parent.as_deref()
        && parent != link_parent
    {
        watcher.watch(parent, RecursiveMode::NonRecursive)?;
    }
    info!("Start watching the config");

    loop {
        tokio::select! {
          e = fevent_rx.recv() => {
            match e {
              Some(event_path) => {
                    // One save is a burst of notify events; coalesce it into
                    // one rescan before announcing it, collecting every path
                    // the burst touched so relevance is judged on all of them.
                    let mut burst = vec![event_path];
                    if !wait_for_quiet(&mut fevent_rx, &mut shutdown_rx, &mut burst).await {
                        break;
                    }
                    // Re-resolve: a symlinked config (a ConfigMap) moves its
                    // target the moment the link or `..data` is swapped.
                    let target_changed = refresh_config_target(
                        &mut watcher,
                        &path,
                        &link_parent,
                        &mut target,
                        &mut target_parent,
                    );
                    let touched = target_changed
                        || burst
                            .iter()
                            .any(|event| event_touches_config(event, &path, &target));
                    if !touched {
                        continue;
                    }
                    info!("Rescan the configuration");
                    let new = match Config::from_file(&path).await.with_context(|| "The changed configuration is invalid. Ignored") {
                      Ok(v) => v,
                      Err(e) => {
                        error!("{:#}", e);
                        // If the config is invalid, just ignore it
                        continue;
                      }
                    };

                    let events = calculate_events(&old, &new).into_iter().flatten();
                    for event in events {
                        event_tx.send(event)?;
                    }

                    old = new;
              },
              None => break
            }
          },
          _ = shutdown_rx.recv() => break
        }
    }

    info!("Config watcher exiting");

    Ok(())
}

#[cfg(feature = "hot-reload")]
fn calculate_events(old: &Config, new: &Config) -> Option<Vec<ConfigChange>> {
    if old == new {
        return None;
    }

    if (old.server.is_some() != new.server.is_some())
        || (old.client.is_some() != new.client.is_some())
        || (old.transparent.is_some() != new.transparent.is_some())
    {
        return Some(vec![ConfigChange::General(Box::new(new.clone()))]);
    }

    // The server's block is process-level, exactly like the L3 client's: the
    // server owns no per-service configuration, so there is nothing inside it
    // to diff into incremental events and an edit has to restart the instance.
    // Without this an edit to `[server]` would produce no event at all — the
    // running server would keep the old keys, whitelist and listeners while
    // the watcher moved on, which is the one outcome worse than a restart.
    if old.server != new.server {
        return Some(vec![ConfigChange::General(Box::new(new.clone()))]);
    }

    let mut ret = vec![];

    if old.client != new.client {
        match old.client.as_ref().zip(new.client.as_ref()) {
            Some((old_c, new_c)) => match calculate_instance_config_events(old_c, new_c) {
                Some(mut v) => ret.append(&mut v),
                None => return Some(vec![ConfigChange::General(Box::new(new.clone()))]),
            },
            None => return Some(vec![ConfigChange::General(Box::new(new.clone()))]),
        }
    }

    // An L3 client has no service-level events to compute: its block *is* the
    // process's configuration (the device, the control endpoint, every claim),
    // so any change to it restarts the instance. Without this an edit to
    // `[transparent]` would compare equal on the two fields above and be
    // silently ignored, which is the one outcome worse than a restart.
    if old.transparent != new.transparent {
        return Some(vec![ConfigChange::General(Box::new(new.clone()))]);
    }

    Some(ret)
}

#[cfg(feature = "hot-reload")]
// None indicates a General change needed
fn calculate_instance_config_events<T: InstanceConfig>(
    old: &T,
    new: &T,
) -> Option<Vec<ConfigChange>> {
    if !old.equal_without_service(new) {
        return None;
    }

    let old = old.get_services();
    let new = new.get_services();

    let deletions = old
        .keys()
        .filter(|&name| new.get(name).is_none())
        .map(|x| T::service_delete_change(x.to_owned()));

    let addition = new
        .iter()
        .filter(|(name, c)| old.get(*name) != Some(*c))
        .map(|(_, c)| T::service_add_change(c.clone()));

    Some(deletions.chain(addition).collect())
}

#[cfg(all(test, feature = "hot-reload"))]
mod test {
    #![expect(
        clippy::panic,
        clippy::expect_used,
        reason = "a failed assertion is this test's finding"
    )]
    use super::*;
    use crate::config::ServerConfig;
    use crate::config::parsing::ServerControlConfig;

    #[test]
    fn test_calculate_events() {
        // Server-block-only changes always trigger a full restart (the server
        // has no per-service config anymore); client service changes are
        // forwarded as incremental events.
        let old = Config {
            config_version: None,
            server: Some(ServerConfig::default()),
            client: None,
            transparent: None,
        };
        let new = Config {
            config_version: None,
            server: Some(ServerConfig::default()),
            client: Some(ClientConfig::default()),
            transparent: None,
        };
        assert_eq!(
            calculate_events(&old, &new),
            Some(vec![ConfigChange::General(Box::new(new.clone()))])
        );

        let server_a = Config {
            config_version: None,
            server: Some(ServerConfig::default()),
            client: None,
            transparent: None,
        };
        assert_eq!(calculate_events(&server_a, &server_a), None);
    }

    /// An edit *inside* `[server]` restarts the instance. The presence check
    /// above answers a block that appeared or disappeared; this one answers a
    /// key, a whitelist or a listener address that changed while the block
    /// stayed — the case that used to produce no event at all, leaving the
    /// running server on the old configuration with nothing in the log.
    #[test]
    fn a_server_block_edit_restarts_the_instance() {
        let with_control = |addr: &str| Config {
            config_version: None,
            server: Some(ServerConfig {
                control: ServerControlConfig {
                    bind_addr: addr.into(),
                    ..Default::default()
                },
                ..Default::default()
            }),
            client: None,
            transparent: None,
        };
        let old = with_control("127.0.0.1:2333");
        let new = with_control("127.0.0.1:2334");
        assert_eq!(
            calculate_events(&old, &new),
            Some(vec![ConfigChange::General(Box::new(new.clone()))]),
            "an edit inside the block must restart, not be ignored"
        );

        // Beside a client block the answer is the same: a server edit is not a
        // service-level event, whatever else the file carries.
        let mut old = old;
        old.client = Some(ClientConfig::default());
        let mut new = new;
        new.client = Some(ClientConfig::default());
        assert_eq!(
            calculate_events(&old, &new),
            Some(vec![ConfigChange::General(Box::new(new.clone()))]),
            "a server edit beside a client block restarts too"
        );
    }

    /// The L3 client's block is process-level, like `[server]`'s: an edit to it
    /// restarts the instance instead of being diffed into service events — and
    /// in particular it is never silently ignored, which is what a change that
    /// only touches `transparent` would be if the comparison looked at the
    /// other two blocks alone.
    #[test]
    fn test_l3_block_changes_restart_the_instance() {
        let without = Config {
            config_version: None,
            server: None,
            client: None,
            transparent: None,
        };
        let l3 = Config {
            config_version: None,
            server: None,
            client: None,
            transparent: Some(crate::config::transparent::TransparentClientConfig::default()),
        };
        assert_eq!(
            calculate_events(&without, &l3),
            Some(vec![ConfigChange::General(Box::new(l3.clone()))]),
            "adding the block is a mode change: restart"
        );
        assert_eq!(
            calculate_events(&l3, &without),
            Some(vec![ConfigChange::General(Box::new(without.clone()))]),
            "removing it is a mode change too"
        );

        let edited = Config {
            config_version: None,
            server: None,
            client: None,
            transparent: Some(crate::config::transparent::TransparentClientConfig {
                tun: "molehill1".to_string(),
                ..Default::default()
            }),
        };
        assert_eq!(
            calculate_events(&l3, &edited),
            Some(vec![ConfigChange::General(Box::new(edited.clone()))]),
            "an edit inside the block must not be ignored"
        );
    }

    /// A server profile's `enabled` switch is service state, not a process
    /// setting: toggling it must produce service updates so the affected
    /// services stop or start without restarting every other server's session.
    #[test]
    fn a_profile_enabled_switch_is_a_service_update_not_a_restart() {
        use crate::config::parsing::{TEST_CLIENT_PRIVATE, TEST_SERVER_PUBLIC};

        fn config(enabled: bool, control_addr: &str) -> Config {
            Config::from_str(&format!(
                r#"
config_version = 2

[client.identities.host]
private_key = "{TEST_CLIENT_PRIVATE}"

[client.servers.edge]
control_addr = "{control_addr}"
identity = "host"
enabled = {enabled}

noise.public_key = "{TEST_SERVER_PUBLIC}"

[client.services.echo]
server = "edge"
local_addr = "127.0.0.1:8080"
remote_bind_addr = "0.0.0.0:8080"
"#
            ))
            .expect("the profile-enabled test config is valid")
        }

        let on = config(true, "example.com:2333");
        let off = config(false, "example.com:2333");

        let events = calculate_events(&on, &off).expect("a profile toggle has an event");
        assert_eq!(events.len(), 1, "one service belongs to the profile");
        match &events[0] {
            ConfigChange::ClientChange(change) => match change.as_ref() {
                ClientServiceChange::Add(service) => {
                    assert_eq!(service.name, "echo");
                    assert!(
                        !service.is_enabled(),
                        "the disabled profile stops the service"
                    );
                }
                other @ ClientServiceChange::Delete(_) => {
                    panic!("expected a service Add, got {other:?}")
                }
            },
            other @ ConfigChange::General(_) => {
                panic!("a profile toggle must not restart the client: {other:?}")
            }
        }

        let events = calculate_events(&off, &on).expect("re-enabling has an event too");
        match &events[0] {
            ConfigChange::ClientChange(change) => match change.as_ref() {
                ClientServiceChange::Add(service) => {
                    assert!(
                        service.is_enabled(),
                        "the re-enabled profile starts the service"
                    );
                }
                other @ ClientServiceChange::Delete(_) => {
                    panic!("expected a service Add, got {other:?}")
                }
            },
            other @ ConfigChange::General(_) => {
                panic!("re-enabling must not restart the client: {other:?}")
            }
        }

        let moved = config(true, "other.example:2333");
        assert!(
            matches!(
                calculate_events(&on, &moved),
                Some(events)
                    if matches!(events.as_slice(), [ConfigChange::General(_)])
            ),
            "every other profile setting still restarts the client"
        );
    }

    /// One editor save is a burst of notify events; the debounce consumes the
    /// whole burst before the loop rescans, so one save is one rescan.
    #[tokio::test]
    async fn a_burst_of_watch_events_is_one_rescan() {
        let (fevent_tx, mut fevent_rx) = mpsc::unbounded_channel();
        let (_shutdown_tx, mut shutdown_rx) = broadcast::channel(1);
        for path in [
            "/etc/molehill/config.toml",
            "/etc/molehill/config.toml",
            "/etc/molehill/.config.tmp",
        ] {
            fevent_tx
                .send(PathBuf::from(path))
                .expect("the watch-event receiver is held by the test");
        }
        let mut burst = Vec::new();
        assert!(
            wait_for_quiet(&mut fevent_rx, &mut shutdown_rx, &mut burst).await,
            "a burst that goes quiet is ready to rescan"
        );
        assert_eq!(
            burst.len(),
            3,
            "the debounce collects every path in the burst for the relevance check"
        );
        assert!(
            fevent_rx.try_recv().is_err(),
            "the whole burst must be drained by the debounce, not replayed as rescans"
        );
    }

    /// Shutdown while a burst is being coalesced must stop the watcher rather
    /// than make it rescan on the way out.
    #[tokio::test]
    async fn shutdown_cancels_a_pending_rescan() {
        let (_fevent_tx, mut fevent_rx) = mpsc::unbounded_channel();
        let (shutdown_tx, mut shutdown_rx) = broadcast::channel(1);
        shutdown_tx
            .send(true)
            .expect("the watcher holds its own shutdown receiver");
        let mut burst = Vec::new();
        assert!(
            !wait_for_quiet(&mut fevent_rx, &mut shutdown_rx, &mut burst).await,
            "a shutdown request must cancel the rescan"
        );
    }

    /// A `ConfigMap`-style symlinked config: the event names `..data`, not
    /// `config.toml`, and only the resolved target changing makes it relevant.
    #[test]
    fn a_configmap_style_symlink_swap_touches_the_config() {
        let link = Path::new("/etc/molehill/config.toml");
        let target = Path::new("/etc/molehill/..2024_12_31/config.toml");
        assert!(
            !event_touches_config(Path::new("/etc/molehill/..data"), link, target),
            "the rename event names the link directory, not the config file"
        );
        assert!(
            event_touches_config(Path::new("/etc/molehill/config.toml"), link, target),
            "the config link itself is the config"
        );
        assert!(
            event_touches_config(
                Path::new("/etc/molehill/..2024_12_31/config.toml"),
                link,
                target
            ),
            "an edit of the file the link resolves to is the config"
        );
        assert!(
            !event_touches_config(Path::new("/etc/molehill/other.toml"), link, target),
            "a sibling config file is not this config"
        );
    }
}
