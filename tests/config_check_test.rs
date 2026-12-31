//! The configuration and CLI boundary the daemon and the operator share.
//!
//! `--check` / `--show-config` promise to accept exactly what startup accepts, and to
//! print an effective view that is true. These tests drive the real binary,
//! because the contract is about its exit status and its two streams:
//!
//! - a mode flag whose block is absent is refused, with the runtime's message;
//! - an address without a usable port, a duplicate public endpoint and a
//!   status token policy violation are refused at load, not at first use;
//! - warnings (empty `allow_ports`, a short status token, a group/other-readable
//!   config) go to stderr and change neither the exit status nor the view;
//! - a malformed TOML line never echoes a secret, in `--check` or in the
//!   hot-reload watcher's ERROR log;
//! - an omitted or empty `[client.services]` table is a valid client;
//! - `-V` and `--version` agree on their first line and name `molehill`.
#![cfg(native_target)]
#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "an integration test unwraps and asserts on values it just produced"
)]

mod common;

use std::fs;
#[cfg(all(feature = "client", feature = "hot-reload"))]
use std::io::Read;
use std::path::{Path, PathBuf};
#[cfg(all(feature = "client", feature = "hot-reload"))]
use std::process::Child;
use std::process::{Command, Stdio};
#[cfg(all(feature = "client", feature = "hot-reload"))]
use std::sync::{Arc, Mutex};
#[cfg(all(feature = "client", feature = "hot-reload"))]
use std::thread::JoinHandle;
#[cfg(all(feature = "client", feature = "hot-reload"))]
use std::time::{Duration, Instant};

/// The real binary, with the production formatter and level.
const BIN: &str = env!("CARGO_BIN_EXE_molehill");

/// How long the watcher may take to report a change before the test fails.
#[cfg(all(feature = "client", feature = "hot-reload"))]
const WAIT_BUDGET: Duration = Duration::from_secs(10);

/// A directory of our own, so a failure leaves the config behind to be read.
fn workdir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "molehill-config-check-{label}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_config(dir: &Path, name: &str, body: &str) -> PathBuf {
    let path = dir.join(name);
    fs::write(&path, body).unwrap();
    path
}

fn run_cli(args: &[&str]) -> std::process::Output {
    Command::new(BIN)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .unwrap_or_else(|e| panic!("failed to start molehill: {e}"))
}

fn cli_text(out: &std::process::Output) -> String {
    format!(
        "exit={:?}\n--- stdout ---\n{}\n--- stderr ---\n{}",
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

/// A valid `[server]`; `allow_ports = None` writes no key at all.
fn server_config(control: &str, allow_ports: Option<&str>) -> String {
    let allow = allow_ports.map_or_else(String::new, |ports| format!("allow_ports = {ports}\n"));
    format!(
        "config_version = 2\n\
         \n\
         [server]\n\
         {allow}\n\
         [server.clients.laptop]\n\
         public_key = \"zDdpcSQP+7Y5Mr+7UdEZMkz3gO6NGbQ1hko8/yt5knE=\"\n\
         \n\
         [server.control]\n\
         bind_addr = \"{control}\"\n\
         \n\
         [server.noise]\n\
         private_key = \"kQiSRtS3bs8BoGCJYgFnl1FLrTG1lV53Dj8jSjmg8tE=\"\n"
    )
}

/// A client host (identity + one server profile) with no services yet.
const CLIENT_HOST: &str = "config_version = 2\n\
\n\
[client.identities.host]\n\
private_key = \"8JlJQXXN0lFqz5ghIjJRq3bfRiCDKJHuXxbfu5jIxWE=\"\n\
\n\
[client.servers.edge]\n\
control_addr = \"203.0.113.10:2333\"\n\
identity = \"host\"\n\
\n\
[client.servers.edge.noise]\n\
public_key = \"mEnUEACy9UrTBmwoCJb6fcKWBRdvfD9XzuBVsroOLFg=\"\n";

const SSH_SERVICE: &str = "[client.services.ssh]\n\
server = \"edge\"\n\
local_addr = \"127.0.0.1:22\"\n\
remote_bind_addr = \"0.0.0.0:5202\"\n";

fn client_config(extra: &str) -> String {
    format!("{CLIENT_HOST}\n{extra}\n")
}

/// A child whose two pipes are drained into one shared buffer, so a wait can
/// poll for a log line without losing what was already written.
#[cfg(all(feature = "client", feature = "hot-reload"))]
struct Running {
    child: Child,
    output: Arc<Mutex<String>>,
    readers: Vec<JoinHandle<()>>,
}

#[cfg(all(feature = "client", feature = "hot-reload"))]
impl Running {
    fn spawn(args: &[&str]) -> Self {
        let mut child = Command::new(BIN)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap_or_else(|e| panic!("failed to start molehill: {e}"));
        let output = Arc::new(Mutex::new(String::new()));
        let mut readers = Vec::new();
        let pipes: [Box<dyn Read + Send>; 2] = [
            Box::new(child.stdout.take().unwrap()),
            Box::new(child.stderr.take().unwrap()),
        ];
        for mut pipe in pipes {
            let output = Arc::clone(&output);
            readers.push(std::thread::spawn(move || {
                let mut buf = [0u8; 4096];
                loop {
                    match pipe.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            let mut guard = output.lock().unwrap();
                            guard.push_str(&String::from_utf8_lossy(&buf[..n]));
                        }
                    }
                }
            }));
        }
        Self {
            child,
            output,
            readers,
        }
    }

    fn wait_for(&self, needle: &str, budget: Duration) -> bool {
        let deadline = Instant::now() + budget;
        loop {
            if self.output.lock().unwrap().contains(needle) {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Stop the child, drain its pipes, and return everything it wrote.
    fn finish(mut self) -> String {
        let _ = self.child.kill();
        let _ = self.child.wait();
        for reader in self.readers {
            let _ = reader.join();
        }
        self.output.lock().unwrap().clone()
    }
}

/// P1-4: a mode flag picks the mode, so it must also demand that mode's block.
/// `--client --check server-only.toml` used to exit 0 while the daemon refused to
/// start with "configuration is missing the `[client]` block".
#[test]
fn a_mode_flag_without_its_block_is_refused_by_check() {
    let dir = workdir("mode");
    let server_only = write_config(
        &dir,
        "server.toml",
        &server_config("127.0.0.1:2333", Some("[\"5202\"]")),
    );
    let client_only = write_config(&dir, "client.toml", &client_config(SSH_SERVICE));
    let server_only = server_only.to_str().unwrap();
    let client_only = client_only.to_str().unwrap();

    for (args, expected) in [
        (
            ["--client", "--check", server_only],
            "Please add the `[client]` block",
        ),
        (
            ["--server", "--check", client_only],
            "Please add the `[server]` block",
        ),
        (
            ["--transparent", "--check", client_only],
            "Please add the `[transparent]` block",
        ),
        (
            ["--client", "--show-config", server_only],
            "Please add the `[client]` block",
        ),
    ] {
        let out = run_cli(&args);
        assert!(
            !out.status.success(),
            "the flag/config mismatch must not be a green check: {}",
            cli_text(&out)
        );
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            err.contains(expected),
            "the refusal must carry the runtime's message ({expected}): {}",
            cli_text(&out)
        );
    }

    // A flag with the matching block still passes, so the check does not
    // reject the ordinary `--client client.toml` spellings.
    for args in [
        ["--client", "--check", client_only],
        ["--server", "--check", server_only],
    ] {
        let out = run_cli(&args);
        assert!(out.status.success(), "{}", cli_text(&out));
    }
}

/// P1-4: `[server.control].bind_addr = "127.0.0.1"` used to pass `--check` and
/// fail when the listener was bound.
#[test]
fn a_listen_address_needs_a_usable_port() {
    let dir = workdir("addresses");
    for (addr, expected) in [
        ("127.0.0.1", "is missing the port"),
        ("127.0.0.1:", "has no usable port"),
        ("127.0.0.1:0", "port must not be 0"),
    ] {
        let cfg = write_config(
            &dir,
            "server.toml",
            &server_config(addr, Some("[\"5202\"]")),
        );
        let out = run_cli(&["--check", cfg.to_str().unwrap()]);
        assert!(!out.status.success(), "{}", cli_text(&out));
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            err.contains("[server.control].bind_addr") && err.contains(expected),
            "{addr}: {}",
            cli_text(&out)
        );
    }
}

/// P1-4 + P1-7: the status listener's empty port and the token policy.
#[test]
fn a_status_listener_and_token_are_validated() {
    let dir = workdir("status");
    let with_status = |bind: &str, token: &str| {
        client_config(&format!(
            "{SSH_SERVICE}\n[client.status]\nbind_addr = \"{bind}\"\ntoken = \"{token}\"\n"
        ))
    };

    let cfg = write_config(
        &dir,
        "bind.toml",
        &with_status("127.0.0.1:", "edge-secret-token"),
    );
    let out = run_cli(&["--check", cfg.to_str().unwrap()]);
    assert!(!out.status.success(), "{}", cli_text(&out));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("status.bind_addr") && err.contains("has no usable port"),
        "{}",
        cli_text(&out)
    );

    for (token, expected) in [
        ("x", "is too short"),
        ("1234567", "is too short"),
        ("   ", "must not be empty"),
        ("two words here", "must not contain whitespace"),
    ] {
        let cfg = write_config(&dir, "token.toml", &with_status("127.0.0.1:9090", token));
        let out = run_cli(&["--check", cfg.to_str().unwrap()]);
        assert!(
            !out.status.success(),
            "{token:?} must be refused: {}",
            cli_text(&out)
        );
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            err.contains("status.token") && err.contains(expected),
            "{}",
            cli_text(&out)
        );
    }

    let long = "a".repeat(64);
    let cfg = write_config(&dir, "good.toml", &with_status("127.0.0.1:9090", &long));
    let out = run_cli(&["--check", cfg.to_str().unwrap()]);
    assert!(out.status.success(), "{}", cli_text(&out));
}

/// P1-4: two services of one client on one server cannot share a public TCP
/// endpoint; a TCP and a UDP service on the same port are two sockets.
#[test]
fn two_services_cannot_share_one_public_endpoint() {
    let dir = workdir("endpoints");
    let two = |protocol_b: &str| {
        client_config(&format!(
            "[client.services.a]\nserver = \"edge\"\nlocal_addr = \"127.0.0.1:22\"\nremote_bind_addr = \"0.0.0.0:5202\"\n\n[client.services.b]\nserver = \"edge\"\nprotocol = \"{protocol_b}\"\nlocal_addr = \"127.0.0.1:23\"\nremote_bind_addr = \"0.0.0.0:5202\"\n"
        ))
    };

    let cfg = write_config(&dir, "dup.toml", &two("tcp"));
    let out = run_cli(&["--check", cfg.to_str().unwrap()]);
    assert!(!out.status.success(), "{}", cli_text(&out));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("both expose 0.0.0.0:5202 over tcp")
            && err.contains("service a")
            && err.contains("service b"),
        "the refusal must name both services and the endpoint: {}",
        cli_text(&out)
    );

    let cfg = write_config(&dir, "mixed.toml", &two("udp"));
    let out = run_cli(&["--check", cfg.to_str().unwrap()]);
    assert!(
        out.status.success(),
        "TCP and UDP on one port are two sockets: {}",
        cli_text(&out)
    );
}

/// P1-4: an empty `allow_ports` rejects every registration by policy, which the
/// effective view only showed as `(none)`. Check warns; the check still passes.
#[test]
fn an_empty_allow_ports_list_is_flagged() {
    let dir = workdir("allow-ports");
    let none = write_config(&dir, "none.toml", &server_config("127.0.0.1:2333", None));
    let out = run_cli(&["--check", none.to_str().unwrap()]);
    assert!(out.status.success(), "{}", cli_text(&out));
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("allow_ports: (none)"), "{text}");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("allow_ports` is empty") && err.contains("rejected by policy"),
        "{}",
        cli_text(&out)
    );

    let listed = write_config(
        &dir,
        "listed.toml",
        &server_config("127.0.0.1:2333", Some("[\"5202\"]")),
    );
    let out = run_cli(&["--check", listed.to_str().unwrap()]);
    assert!(out.status.success(), "{}", cli_text(&out));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        !err.contains("allow_ports` is empty"),
        "a listed allow_ports needs no warning: {}",
        cli_text(&out)
    );
}

/// P1-9: a client with no services is a valid configuration — an omitted table
/// or an empty one — so deleting the last service is expressible and hot
/// reloadable. `--check` and `--show-config` both accept it.
#[test]
fn a_client_with_no_services_is_accepted() {
    let dir = workdir("no-services");
    let omitted = write_config(&dir, "omitted.toml", CLIENT_HOST);
    let explicit = write_config(
        &dir,
        "explicit.toml",
        &format!("{CLIENT_HOST}\n[client.services]\n"),
    );
    for (path, flag) in [(&omitted, "--check"), (&explicit, "--show-config")] {
        let out = run_cli(&[flag, path.to_str().unwrap()]);
        assert!(out.status.success(), "{}", cli_text(&out));
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(text.contains("identity host:"), "{text}");
        assert!(
            !text.contains("  service "),
            "a client with no services has no service lines: {text}"
        );
    }

    // The bare block is the empty forwarding client too.
    let bare = write_config(&dir, "bare.toml", "config_version = 2\n\n[client]\n");
    let out = run_cli(&["--check", bare.to_str().unwrap()]);
    assert!(out.status.success(), "{}", cli_text(&out));
}

/// P1-6: a malformed TOML line keeps its line/column/kind and never echoes
/// the secret value it was parsing.
#[test]
fn a_malformed_toml_secret_never_reaches_check_output() {
    let dir = workdir("secret");
    let secret = "SUPERSECRETMALFORMEDVALUE"; // security-scan:allow test fixture value, not a credential
    let cases = [
        (
            "private.toml",
            format!("config_version = 2\n\n[client.identities.host]\nprivate_key = \"{secret}\n"),
        ),
        (
            "token.toml",
            format!(
                "config_version = 2\n\n[client.status]\nbind_addr = \"127.0.0.1:9090\"\ntoken = \"{secret}\n"
            ),
        ),
    ];
    for (name, body) in cases {
        let cfg = write_config(&dir, name, &body);
        let out = run_cli(&["--check", cfg.to_str().unwrap()]);
        assert!(!out.status.success(), "{name}: {}", cli_text(&out));
        let err = String::from_utf8_lossy(&out.stderr);
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            !err.contains(secret) && !stdout.contains(secret),
            "{name} leaked the secret: {}",
            cli_text(&out)
        );
        assert!(
            err.contains("TOML parse error at line") && err.contains("invalid basic string"),
            "{name} must keep the location and kind: {}",
            cli_text(&out)
        );
    }
}

/// P1-6: the hot-reload watcher logs the same parse error; it must be redacted
/// there too, not only in `--check`.
#[cfg(all(feature = "client", feature = "hot-reload"))]
#[test]
fn the_hot_reload_error_never_echoes_the_secret() {
    let dir = workdir("hot-reload-secret");
    let ([port], _held) = common::ports::reserve::<1>();
    let valid = format!(
        "config_version = 2\n\n[client.identities.host]\nprivate_key = \"8JlJQXXN0lFqz5ghIjJRq3bfRiCDKJHuXxbfu5jIxWE=\"\n\n[client.servers.edge]\ncontrol_addr = \"127.0.0.1:{port}\"\nidentity = \"host\"\n\n[client.servers.edge.noise]\npublic_key = \"mEnUEACy9UrTBmwoCJb6fcKWBRdvfD9XzuBVsroOLFg=\"\n"
    );
    let cfg = write_config(&dir, "client.toml", &valid);
    let running = Running::spawn(&["--client", cfg.to_str().unwrap()]);
    assert!(
        running.wait_for("Start watching the config", WAIT_BUDGET),
        "the watcher did not start: {}",
        running.finish()
    );

    let secret = "HOTRELOADSECRETVALUE"; // security-scan:allow test fixture value, not a credential
    fs::write(
        &cfg,
        format!("config_version = 2\n\n[client.identities.host]\nprivate_key = \"{secret}\n"),
    )
    .unwrap();
    let reported = running.wait_for("TOML parse error at line", WAIT_BUDGET);
    let output = running.finish();
    assert!(
        reported,
        "the watcher did not report the parse error: {output}"
    );
    assert!(output.contains("invalid basic string"), "{output}");
    assert!(
        !output.contains(secret),
        "the hot-reload log leaked the secret: {output}"
    );
}

/// P1-7: a config readable by group or other carries a private key and a
/// status token; check warns and points at the fix.
#[cfg(unix)]
#[test]
fn check_warns_when_the_config_is_group_or_other_readable() {
    use std::os::unix::fs::PermissionsExt;
    let dir = workdir("permissions");
    let cfg = write_config(&dir, "client.toml", &client_config(SSH_SERVICE));

    fs::set_permissions(&cfg, fs::Permissions::from_mode(0o644)).unwrap();
    let out = run_cli(&["--check", cfg.to_str().unwrap()]);
    assert!(out.status.success(), "{}", cli_text(&out));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("readable by group or other") && err.contains("chmod 600"),
        "{}",
        cli_text(&out)
    );

    fs::set_permissions(&cfg, fs::Permissions::from_mode(0o600)).unwrap();
    let out = run_cli(&["--check", cfg.to_str().unwrap()]);
    assert!(out.status.success(), "{}", cli_text(&out));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        !err.contains("readable by group or other"),
        "a 0600 config needs no permission warning: {}",
        cli_text(&out)
    );
}

/// P1-7: the generated token is 64 characters; a short one is accepted down to
/// the load floor but check warns that it is guessable.
#[test]
fn check_warns_on_a_short_status_token() {
    let dir = workdir("short-token");
    let with_status = |token: &str| {
        client_config(&format!(
            "{SSH_SERVICE}\n[client.status]\nbind_addr = \"127.0.0.1:9090\"\ntoken = \"{token}\"\n"
        ))
    };

    let short = write_config(&dir, "short.toml", &with_status("status-token"));
    let out = run_cli(&["--check", short.to_str().unwrap()]);
    assert!(out.status.success(), "{}", cli_text(&out));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("is 12 characters") && err.contains("short token is guessable"),
        "{}",
        cli_text(&out)
    );

    let long = "a".repeat(64);
    let good = write_config(&dir, "long.toml", &with_status(&long));
    let out = run_cli(&["--check", good.to_str().unwrap()]);
    assert!(out.status.success(), "{}", cli_text(&out));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        !err.contains("short token is guessable"),
        "a 64-character token needs no warning: {}",
        cli_text(&out)
    );
}

/// P2: `-V` and `--version` name the program `molehill` and agree on the first line,
/// which is the build identifier the benchmark records quote.
#[test]
fn short_and_long_version_agree_and_name_the_program() {
    let short = run_cli(&["-V"]);
    assert!(short.status.success());
    let long = run_cli(&["--version"]);
    assert!(long.status.success());

    let short_text = String::from_utf8_lossy(&short.stdout);
    let long_text = String::from_utf8_lossy(&long.stdout);
    let short_first = short_text.lines().next().unwrap_or("");
    let long_first = long_text.lines().next().unwrap_or("");

    assert_eq!(
        short_first, long_first,
        "-V and --version must agree on their first line: -V={short_text:?} --version={long_text:?}"
    );
    assert!(
        short_first.starts_with("molehill "),
        "the program is molehill: {short_text:?}"
    );
    assert!(
        short_first.split_whitespace().count() >= 2,
        "the short version must carry a version: {short_text:?}"
    );
    assert!(
        !short_text.contains("molehill-rathole") && !long_text.contains("molehill-rathole"),
        "the crate name is not the program name: {short_text:?} / {long_text:?}"
    );
    for line in [
        "Build Timestamp:",
        "Build Version:",
        "Commit SHA:",
        "Commit Date:",
        "cargo Target Triple:",
        "cargo Features:",
    ] {
        assert!(
            long_text
                .lines()
                .any(|candidate| candidate.starts_with(line)),
            "--version must carry the {line:?} line: {long_text:?}"
        );
    }
    assert!(
        !long_text.contains("Some("),
        "the build metadata is formatted, not a Debug Option: {long_text:?}"
    );
}
