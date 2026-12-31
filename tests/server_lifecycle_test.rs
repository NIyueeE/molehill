//! Server lifecycle at the process boundary: a configuration reload that
//! cannot bind keeps the serving instance, and `SIGTERM` shuts the process
//! down through the same graceful path as `SIGINT`.
//!
//! Both are contracts an operator meets rather than library calls: the first
//! is what a syntactically valid but unbindable config must not do (take the
//! running server down), the second is what systemd, Docker and Kubernetes
//! send when they stop a container. The scenarios therefore drive the real
//! binary, like `startup_failure_test` and `log_budget_test`.
//!
//! **Unix and native-target only**: the test signals a child process the way
//! a service manager does, and under `cross` a spawned child cannot execute
//! what was just built.
#![cfg(all(unix, native_target))]
#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "an integration test unwraps and asserts on values it just produced"
)]

mod common;

use std::{
    fs,
    net::{SocketAddr, TcpStream},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

/// The real binary, with the production formatter and level.
const BIN: &str = env!("CARGO_BIN_EXE_molehill");

/// How long the server may take to bind its first listener.
const STARTUP: Duration = Duration::from_secs(30);
/// How long a reload or a graceful stop may take on a loaded machine.
#[cfg(feature = "hot-reload")]
const RELOAD_BUDGET: Duration = Duration::from_secs(20);
const EXIT_DEADLINE: Duration = Duration::from_secs(20);

fn workdir(label: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("molehill-lifecycle-{label}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// A minimal server configuration on one control port. The allow-list is
/// empty: this test never registers a service, it only needs the control
/// listener that reload and shutdown act on.
fn server_config(control: u16) -> String {
    server_config_allowing(control, None)
}

/// The same configuration with one allowed port, so a later reload changes
/// `[server]` without moving the listener under test.
fn server_config_allowing(control: u16, allow: Option<u16>) -> String {
    let allow = allow.map_or_else(String::new, |port| format!("allow_ports = [\"{port}\"]\n"));
    format!(
        "config_version = 2\n\
         \n\
         [server]\n\
         {allow}\
         \n\
         [server.clients.default]\n\
         public_key = \"zDdpcSQP+7Y5Mr+7UdEZMkz3gO6NGbQ1hko8/yt5knE=\"\n\
         \n\
         [server.control]\n\
         bind_addr = \"127.0.0.1:{control}\"\n\
         \n\
         [server.noise]\n\
         private_key = \"kQiSRtS3bs8BoGCJYgFnl1FLrTG1lV53Dj8jSjmg8tE=\"\n"
    )
}

/// A server subprocess with its stdout and stderr in one file. Dropping it
/// kills a child a failed assertion would otherwise leave behind.
struct ServerProcess {
    child: Option<Child>,
    log: PathBuf,
}

impl ServerProcess {
    fn spawn(config: &Path, log: PathBuf) -> Self {
        let out = fs::File::create(&log).unwrap();
        let err = out.try_clone().unwrap();
        let child = Command::new(BIN)
            .args(["--server", config.to_str().unwrap()])
            .stdin(Stdio::null())
            .stdout(Stdio::from(out))
            .stderr(Stdio::from(err))
            .spawn()
            .unwrap_or_else(|e| panic!("failed to start molehill: {e}"));
        Self {
            child: Some(child),
            log,
        }
    }

    fn child(&mut self) -> &mut Child {
        self.child.as_mut().unwrap()
    }

    fn log_text(&self) -> String {
        fs::read_to_string(&self.log).unwrap_or_default()
    }

    #[cfg(feature = "hot-reload")]
    fn assert_running(&mut self) {
        assert!(
            self.child().try_wait().unwrap().is_none(),
            "the server exited when it should still be serving:\n{}",
            self.log_text()
        );
    }

    /// Send one signal and wait for the process to leave, returning its exit
    /// code and its whole log.
    fn signal_and_wait(mut self, signal: &str) -> (Option<i32>, String) {
        let pid = self.child().id().to_string();
        assert!(
            Command::new("kill")
                .args([signal, &pid])
                .status()
                .is_ok_and(|s| s.success()),
            "could not send {signal} to {pid}"
        );
        let deadline = Instant::now() + EXIT_DEADLINE;
        loop {
            if let Some(status) = self.child().try_wait().unwrap() {
                let log = self.log_text();
                self.child = None;
                return (status.code(), log);
            }
            if Instant::now() >= deadline {
                let log = self.log_text();
                let _ = self.child().kill();
                let _ = self.child().wait();
                self.child = None;
                panic!("the server did not exit within {EXIT_DEADLINE:?} after {signal}:\n{log}");
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for ServerProcess {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn loopback(port: u16) -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], port))
}

/// Wait until something accepts on `port`.
fn wait_for_listening(port: u16) {
    let addr = loopback(port);
    let deadline = Instant::now() + STARTUP;
    while Instant::now() < deadline {
        if TcpStream::connect_timeout(&addr, Duration::from_millis(200)).is_ok() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("nothing listened on {addr} within {STARTUP:?}");
}

/// Poll the server's log until it contains `needle`.
#[cfg(feature = "hot-reload")]
fn wait_for_log(server: &mut ServerProcess, needle: &str, what: &str) -> String {
    let deadline = Instant::now() + RELOAD_BUDGET;
    loop {
        let text = server.log_text();
        if text.contains(needle) {
            return text;
        }
        assert!(
            Instant::now() < deadline,
            "{what}: the log never contained {needle:?}:\n{text}"
        );
        server.assert_running();
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Poll the server's log until `needle` has appeared at least `count` times.
#[cfg(feature = "hot-reload")]
fn wait_for_log_count(
    server: &mut ServerProcess,
    needle: &str,
    count: usize,
    what: &str,
) -> String {
    let deadline = Instant::now() + RELOAD_BUDGET;
    loop {
        let text = server.log_text();
        if text.matches(needle).count() >= count {
            return text;
        }
        assert!(
            Instant::now() < deadline,
            "{what}: the log never contained {needle:?} {count} times:\n{text}"
        );
        server.assert_running();
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// `SIGTERM` is systemd's and every container runtime's stop signal. The
/// process must log the same graceful shutdown `SIGINT` produces, await the
/// instance's own teardown, and exit 0.
#[test]
fn sigterm_takes_the_graceful_shutdown_path() {
    let ([control], held) = common::ports::reserve::<1>();
    drop(held);

    let dir = workdir("sigterm");
    let cfg = dir.join("server.toml");
    fs::write(&cfg, server_config(control)).unwrap();
    let server = ServerProcess::spawn(&cfg, dir.join("server.log"));
    wait_for_listening(control);

    let (code, log) = server.signal_and_wait("-TERM");
    assert_eq!(
        code,
        Some(0),
        "a server stopped by SIGTERM must exit cleanly; log:\n{log}"
    );
    // Both lines are the awaited teardown: the first is the instance's own
    // shutdown entry, the second is `Server::run` finishing after it.
    assert!(
        log.contains("Shutting down gracefully"),
        "SIGTERM did not report a graceful shutdown; log:\n{log}"
    );
    assert!(
        log.contains("Shutdown"),
        "the process exited before the instance finished its teardown; log:\n{log}"
    );
}

/// P1-3: a valid configuration whose control address is occupied must not
/// take the running server down. The reload is rejected, the old instance
/// keeps serving, and a later valid change still applies.
#[cfg(feature = "hot-reload")]
#[test]
fn a_reload_that_cannot_bind_keeps_the_running_instance() {
    let ([old_port, taken_port], held) = common::ports::reserve::<2>();
    let mut held: Vec<Option<_>> = held.into_iter().map(Some).collect();
    held[0] = None;
    // The occupied port stays bound for the whole test: it is another process
    // holding it, which is what a reload to an unbindable address meets.
    let _occupied = held[1].take().unwrap();

    let dir = workdir("reload-bind");
    let cfg = dir.join("server.toml");
    fs::write(&cfg, server_config(old_port)).unwrap();
    let mut server = ServerProcess::spawn(&cfg, dir.join("server.log"));
    wait_for_listening(old_port);
    // The watcher is running once it says so; only then can an edit be
    // expected to produce a rescan.
    wait_for_log(&mut server, "Start watching the config", "server startup");

    // The reproduction: move the control channel onto the occupied port.
    fs::write(&cfg, server_config(taken_port)).unwrap();
    let rejected = wait_for_log(&mut server, "Configuration reload rejected", "bad reload");

    server.assert_running();
    assert!(
        TcpStream::connect_timeout(&loopback(old_port), Duration::from_secs(2)).is_ok(),
        "the old control port stopped listening after a rejected reload; log:\n{rejected}"
    );
    assert!(
        !rejected.contains("Shutting down gracefully"),
        "the rejected reload stopped the running instance; log:\n{rejected}"
    );

    // The watcher and the process are still usable: a later valid change
    // applies on the same control port (a second `Listening at` is the
    // restarted instance binding it).
    fs::write(&cfg, server_config_allowing(old_port, Some(old_port))).unwrap();
    let accepted = wait_for_log_count(
        &mut server,
        &format!("Listening at 127.0.0.1:{old_port}"),
        2,
        "valid reload",
    );
    assert!(
        accepted.contains("Configuration changed; restarting"),
        "the valid change did not restart the instance; log:\n{accepted}"
    );
    server.assert_running();
    assert!(
        TcpStream::connect_timeout(&loopback(old_port), Duration::from_secs(2)).is_ok(),
        "the restarted instance is not listening on its control port; log:\n{accepted}"
    );

    let (code, log) = server.signal_and_wait("-TERM");
    assert_eq!(
        code,
        Some(0),
        "the restored server did not exit cleanly; log:\n{log}"
    );
    assert!(
        log.contains("Shutting down gracefully"),
        "the final SIGTERM did not take the graceful path; log:\n{log}"
    );
}
