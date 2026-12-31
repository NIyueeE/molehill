//! Interoperability matrix: this build against the binary of a released peer.
//!
//! Every other test in this suite compiles *both* ends from today's tree, so
//! none of them can see a wire-format break: a change that makes this build
//! unable to talk to yesterday's peer passes all of them. This target closes
//! that hole — it runs a real server and a real client as subprocesses, one of
//! them the released asset (a binary built from today's tree cannot test
//! yesterday's protocol, which is the whole point).
//!
//! It is **skipped, loudly, unless `MOLEHILL_OLD_BIN` points at that binary**:
//! the fetch needs network access, so this is a local / pre-release step rather
//! than a CI gate. `just interop` does both halves:
//!
//! ```text
//! just bench interop                            # prints MOLEHILL_OLD_BIN=...
//! MOLEHILL_OLD_BIN=... cargo test --test interop_test -- --include-ignored
//! ```
//!
//! "Loudly" is why the cases below are `#[ignore]`d: libtest captures a passing
//! test's output, so a printed skip notice would be invisible in a plain
//! `cargo test` — but the summary line is not captured, and it still counts the
//! matrix cases as ignored. Anyone reading a green run sees that the matrix did
//! not run.
//!
//! The peer's release decides the expectation. The test reads the old binary's
//! own `Build Version:` line (`--version`) and looks that version up in the
//! schema and dialect tables below:
//!
//! - **Same dialect** (a release that shares this build's dialect, e.g. a
//!   patch release after a dialect landed) — compatibility. No wire format
//!   changed, so a rolling upgrade depends on the two versions forwarding for
//!   each other: old server with new client, and new server with old client,
//!   each carrying a real round trip.
//! - **Different dialect** (v1.1.0 speaks v6.1 and this build v6.2; `MOLEHILL_OLD_TAG`
//!   pins a release other than the previous one) — refusal. A release serves one
//!   dialect, so each side must refuse the other on the connection it happens
//!   on, in both directions, while the refusing process keeps serving a peer of
//!   its own version.
//!
//! Four cases, in the order a break would be caught:
//!
//! 1. old server with new client: same-dialect forwards; different-dialect the
//!    old server closes on the new client's hello, the new client reports *why*
//!    instead of retrying forever, and the same old server still forwards for a
//!    client of its own version (for a different-dialect peer that client is
//!    the released binary itself);
//! 2. new server with old client: same-dialect forwards; different-dialect the
//!    new server refuses a well-formed hello in the old dialect and keeps
//!    serving a client of its own version;
//! 3. an old server rejects an *unknown dialect* (v99.0) cleanly and keeps
//!    serving;
//! 4. a new server rejects an unknown dialect cleanly and keeps serving.
//!
//! Cases 3 and 4 run in both modes: no release speaks v99.0, and a refusal has
//! to stay local to its connection instead of hanging, crashing, or taking the
//! listener down with it.
//!
//! The version tables, not a probe of the handshake, decide which mode a case
//! is in: a binary prints its version but not its dialect, and inferring
//! "different dialect" from a failed handshake would turn a same-dialect
//! forwarding break into a passing refusal case — the exact failure this matrix
//! exists to catch. Add a row to `SCHEMAS` or `DIALECTS` when a release changes
//! a schema or the wire.
//!
//! The configs are written in each side's own schema, because a release may
//! move a table between two tags and a released-side config written with the
//! other side's key fails to start — which the test would then report as an
//! interop failure instead of the config error it is. This build requires
//! `config_version = 2`: the server needs `[server.clients.<name>]` and the
//! client needs a host identity and a server profile. A v1.0.x peer still reads
//! the version-1 schema, so both the server and client configs are written per
//! side (`server_config` / `client_config` take the schema). Collapsing the two
//! into one string is what would make the matrix fail to start the released
//! binary, which reads as an interop failure rather than the config error it
//! is.
#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "an integration test unwraps and asserts on values it just produced"
)]

use std::{
    fs,
    io::{Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

use molehill_rathole::CURRENT_PROTO_VERSION;

/// The freshly built binary of this tree. Cargo builds it for this target and
/// hands over its path, so the test can never run a stale `target/release`
/// leftover.
const NEW_BIN: &str = env!("CARGO_BIN_EXE_molehill");

/// The shared control token of the version-1 schema, written by both ends of a
/// v1.0.x pair; schema 2 carries none.
const TOKEN: &str = "interop_token";

/// Generous: this covers process start, control-channel auth, registration and
/// the first tunnel. The passing runs take well under a second.
const STARTUP: Duration = Duration::from_secs(30);

/// Payload of the forwarding check — long enough that a truncated read is
/// visible, short enough to stay inside one frame.
const PING: &[u8] = b"interop-ping\n";

/// The plain transport selector (`0x00`); see `protocol::PLAIN_SELECTOR`.
const PLAIN_SELECTOR: u8 = 0x00;

/// Length of the encoded `Hello::ControlChannelHello`: one variant tag, the
/// two-byte `major.minor` protocol version, and one 32-byte digest. The server
/// reads the prefix first, so a short write would make it wait rather than
/// reject.
const CONTROL_HELLO_LEN: usize = 1 + 2 + 32;

/// An old peer must reject a dialect it does not know. No release speaks
/// v99.0.
const UNKNOWN_VERSION: [u8; 2] = [99, 0];

/// A release version read from the old binary's `Build Version:` line.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
struct Version {
    major: u64,
    minor: u64,
    patch: u64,
}

impl Version {
    const fn new(major: u64, minor: u64, patch: u64) -> Self {
        Self {
            major,
            minor,
            patch,
        }
    }

    /// `1.2.0` — the shape `Build Version:` prints. A pre-release or build
    /// suffix is rejected rather than guessed at: the peer is a release asset.
    fn parse(text: &str) -> Option<Self> {
        let mut parts = text.split('.');
        let major = parts.next()?.parse().ok()?;
        let minor = parts.next()?.parse().ok()?;
        let patch = parts.next()?.parse().ok()?;
        parts.next().is_none().then_some(Self {
            major,
            minor,
            patch,
        })
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

/// Which config schema a release reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Schema {
    V1,
    V2,
}

impl Schema {
    const fn number(self) -> u8 {
        match self {
            Schema::V1 => 1,
            Schema::V2 => 2,
        }
    }
}

/// The config schema this build reads; a release that raises it updates this
/// constant and adds its row to `SCHEMAS`.
const CURRENT_SCHEMA: Schema = Schema::V2;

/// The config schema each release line reads: schema 2 arrived with v1.1.0, and
/// v1.0.x is the last line on schema 1. Sorted oldest first, and the newest row
/// at or below the peer's version wins; a peer older than every row is refused
/// loudly rather than given a guessed schema.
const SCHEMAS: &[(Version, Schema)] = &[
    (Version::new(1, 0, 0), Schema::V1),
    (Version::new(1, 1, 0), Schema::V2),
];

/// The wire dialect each release line speaks, read off each tag's
/// `CURRENT_PROTO_VERSION` (AGENTS.md §5). Sorted oldest first, newest row at
/// or below the peer's version; a release with no wire change shares its
/// predecessor's row, and a release that changes the wire adds one.
const DIALECTS: &[(Version, [u8; 2])] = &[
    (Version::new(1, 0, 0), [6, 0]),
    (Version::new(1, 1, 0), [6, 1]),
    (Version::new(1, 2, 0), [6, 2]),
];

/// This build's dialect as the two bytes a control hello carries.
fn current_dialect() -> [u8; 2] {
    let version = CURRENT_PROTO_VERSION;
    [version.major, version.minor]
}

/// The row whose release line is the newest at or below `version`.
fn at_or_below<T: Copy>(table: &[(Version, T)], version: Version) -> Option<T> {
    table
        .iter()
        .filter(|(since, _)| *since <= version)
        .max_by_key(|(since, _)| *since)
        .map(|(_, value)| *value)
}

/// The control channel's Noise keys, written per schema.
///
/// Both ends need their own private key and the peer's public key. The
/// version-1 schema writes the server's `local_private_key` and the client's
/// `remote_public_key`; schema 2 writes each side's `private_key` and the
/// peer's `public_key`. It is a test pair, published here on purpose:
/// it guards nothing, and a reader must be able to reproduce the matrix. A
/// deployment generates its own with `molehill --genkey`.
const NOISE_SERVER_PRIVATE: &str = "kQiSRtS3bs8BoGCJYgFnl1FLrTG1lV53Dj8jSjmg8tE=";
const NOISE_SERVER_PUBLIC: &str = "mEnUEACy9UrTBmwoCJb6fcKWBRdvfD9XzuBVsroOLFg=";
const NOISE_CLIENT_PRIVATE: &str = "8JlJQXXN0lFqz5ghIjJRq3bfRiCDKJHuXxbfu5jIxWE=";
const NOISE_CLIENT_PUBLIC: &str = "zDdpcSQP+7Y5Mr+7UdEZMkz3gO6NGbQ1hko8/yt5knE=";

/// The released peer as its own binary reports it, plus the schema and dialect
/// the tables assign to that release line.
struct OldPeer {
    bin: PathBuf,
    version: Version,
    schema: Schema,
    dialect: [u8; 2],
}

impl OldPeer {
    fn same_dialect(&self) -> bool {
        self.dialect == current_dialect()
    }

    /// The peer and the mode this run asserts, for a case's opening line.
    fn describe(&self) -> String {
        let mode = if self.same_dialect() {
            "same dialect, forwarding is the contract"
        } else {
            "different dialect, refusal is the contract"
        };
        format!(
            "peer {} reports v{} (schema {}, dialect v{}.{}); {mode}",
            self.bin.display(),
            self.version,
            self.schema.number(),
            self.dialect[0],
            self.dialect[1]
        )
    }
}

/// Read the peer's `Build Version:` line and map its version to the schema and
/// dialect the matrix expects from that release line.
///
/// The line is the labelled one `--version` prints; `-V` prints only the build
/// identifier. A peer that prints nothing readable, is older than every table
/// row, or is newer than this build fails loudly — the matrix was asked to test
/// a released peer and must not guess what it is.
///
/// The same-version check guards the table's one blind spot: a binary reporting
/// this tree's own version is this release line, so it has to speak this build's
/// dialect, and a mismatch means a wire change landed in place without a
/// `DIALECTS` row.
fn probe_old(bin: PathBuf) -> OldPeer {
    let output = Command::new(&bin)
        .arg("--version")
        .output()
        .unwrap_or_else(|e| panic!("cannot run {} --version: {e}", bin.display()));
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let raw = stdout
        .lines()
        .find_map(|line| line.strip_prefix("Build Version:"))
        .unwrap_or_else(|| {
            panic!(
                "{} --version printed no `Build Version:` line (exit {}):\n--- stdout ---\n{stdout}\n--- stderr ---\n{stderr}",
                bin.display(),
                output.status
            )
        })
        .trim();
    let version = Version::parse(raw).unwrap_or_else(|| {
        panic!(
            "{} --version printed an unreadable Build Version {raw:?}:\n--- stdout ---\n{stdout}",
            bin.display()
        )
    });

    let current = Version::parse(env!("CARGO_PKG_VERSION")).unwrap_or_else(|| {
        panic!(
            "this build's CARGO_PKG_VERSION {:?} is not X.Y.Z",
            env!("CARGO_PKG_VERSION")
        )
    });
    assert!(
        version <= current,
        "the interop matrix compares this build (v{current}) against an older release, \
         but {} reports v{version}: pass an older MOLEHILL_OLD_BIN",
        bin.display()
    );
    let schema = at_or_below(SCHEMAS, version).unwrap_or_else(|| {
        panic!(
            "{} reports v{version}, which has no row in SCHEMAS (this matrix knows v1.0.0 \
             and later); add the release's schema to tests/interop_test.rs",
            bin.display()
        )
    });
    let dialect = at_or_below(DIALECTS, version).unwrap_or_else(|| {
        panic!(
            "{} reports v{version}, which has no row in DIALECTS (this matrix knows v1.0.0 \
             and later); add the release's dialect to tests/interop_test.rs",
            bin.display()
        )
    });
    assert!(
        version != current || dialect == current_dialect(),
        "DIALECTS maps v{version} to v{}.{}, but this build reports v{version} and speaks \
         v{}.{}: update DIALECTS when a wire change lands in place",
        dialect[0],
        dialect[1],
        current_dialect()[0],
        current_dialect()[1]
    );
    OldPeer {
        bin,
        version,
        schema,
        dialect,
    }
}

/// The old peer, or a printed explanation of why nothing ran.
///
/// The `#[ignore]`s make a plain `cargo test` report the matrix cases as
/// ignored; this guard covers the other door — `--include-ignored` without the
/// variable — where a silent `return` would look exactly like a pass. A variable
/// that is set but points at no usable binary is a failure, not a skip.
fn skip(test: &str) -> Option<OldPeer> {
    match std::env::var("MOLEHILL_OLD_BIN") {
        Ok(raw) if !raw.trim().is_empty() => {
            let path = PathBuf::from(raw);
            assert!(
                path.is_file(),
                "MOLEHILL_OLD_BIN={} is not a file; run `just interop` or unset the variable",
                path.display()
            );
            Some(probe_old(path))
        }
        _ => {
            eprintln!(
                "\n\
             ============================================================\n\
             SKIPPED: {test}\n\
             MOLEHILL_OLD_BIN is unset, so there is no old peer to test\n\
             against. Run the matrix with:\n\
             \n    just interop\n\n\
             (it fetches the previous release and sets the variable).\n\
             ============================================================\n"
            );
            None
        }
    }
}

// The shared helpers, including the OS-reserved port set.
mod common;

/// A TCP echo backend: the far end of the forwarded path, in-process.
fn spawn_echo_backend(port: u16) {
    let listener = TcpListener::bind(("127.0.0.1", port)).unwrap();
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            let Ok(mut conn) = conn else { continue };
            std::thread::spawn(move || {
                let mut buf = [0u8; 1024];
                loop {
                    match conn.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            if conn.write_all(&buf[..n]).is_err() {
                                break;
                            }
                        }
                    }
                }
            });
        }
    });
}

/// The server's config, written for the side that reads it.
///
/// `schema` selects the released schema: v1.0.x writes a version-1 `[server]`
/// with `default_token` and the client's `public_key` inside `[server.noise]`;
/// schema 2 (v1.1.0 and this build) requires `config_version = 2` and
/// `[server.clients.<name>]`, with no shared token. A release that moves a
/// table rewrites this function, and a config error that reads as an interop
/// failure is the signal that it did.
fn server_config(control: u16, exposed: u16, schema: Schema) -> String {
    if schema == Schema::V1 {
        format!(
            "[server]\n\
             default_token = \"{TOKEN}\"\n\
             allow_ports = [\"{exposed}\"]\n\
             \n\
             [server.control]\n\
             bind_addr = \"127.0.0.1:{control}\"\n\
             \n\
             [server.noise]\n\
             private_key = \"{NOISE_SERVER_PRIVATE}\"\n\
             public_key = \"{NOISE_CLIENT_PUBLIC}\"\n"
        )
    } else {
        format!(
            "config_version = 2\n\
             \n\
             [server]\n\
             allow_ports = [\"{exposed}\"]\n\
             \n\
             [server.clients.default]\n\
             public_key = \"{NOISE_CLIENT_PUBLIC}\"\n\
             \n\
             [server.control]\n\
             bind_addr = \"127.0.0.1:{control}\"\n\
             \n\
             [server.noise]\n\
             private_key = \"{NOISE_SERVER_PRIVATE}\"\n"
        )
    }
}

/// The client's config, written for the side that reads it.
///
/// `schema` selects the released schema: v1.0.x's client is `[client]` with
/// `default_token`, `[client.control].default_addr` and `[client.noise]`;
/// schema 2 (v1.1.0 and this build) requires `config_version = 2`, a host
/// identity and a server profile, and the service names that profile. Neither
/// side of schema 2 carries a control token.
fn client_config(control: u16, exposed: u16, backend: u16, schema: Schema) -> String {
    if schema == Schema::V1 {
        format!(
            "[client]\n\
             default_token = \"{TOKEN}\"\n\
             \n\
             [client.control]\n\
             default_addr = \"127.0.0.1:{control}\"\n\
             \n\
             [client.noise]\n\
             public_key = \"{NOISE_SERVER_PUBLIC}\"\n\
             private_key = \"{NOISE_CLIENT_PRIVATE}\"\n\
             data_enable = true\n\
             \n\
             [client.services.echo]\n\
             local_addr = \"127.0.0.1:{backend}\"\n\
             remote_bind_addr = \"127.0.0.1:{exposed}\"\n"
        )
    } else {
        format!(
            "config_version = 2\n\
             \n\
             [client.identities.host]\n\
             private_key = \"{NOISE_CLIENT_PRIVATE}\"\n\
             \n\
             [client.servers.default]\n\
             control_addr = \"127.0.0.1:{control}\"\n\
             data_addr = \"127.0.0.1:{control}\"\n\
             identity = \"host\"\n\
             \n\
             [client.servers.default.noise]\n\
             data_enable = true\n\
             public_key = \"{NOISE_SERVER_PUBLIC}\"\n\
             \n\
             [client.services.echo]\n\
             server = \"default\"\n\
             local_addr = \"127.0.0.1:{backend}\"\n\
             remote_bind_addr = \"127.0.0.1:{exposed}\"\n"
        )
    }
}

/// One launched process, with its output on disk: a pipe nobody drains (or
/// drains only after a failure) can block the child once the buffer fills.
struct Proc {
    name: &'static str,
    child: Child,
    log: PathBuf,
}

impl Proc {
    fn spawn(name: &'static str, bin: &Path, mode: &str, config: &Path, log: PathBuf) -> Proc {
        let out = fs::File::create(&log).unwrap();
        let err = out.try_clone().unwrap();
        let child = Command::new(bin)
            .arg(mode)
            .arg(config)
            .stdin(Stdio::null())
            .stdout(Stdio::from(out))
            .stderr(Stdio::from(err))
            .spawn()
            .unwrap_or_else(|e| panic!("failed to start {} ({}): {e}", bin.display(), name));
        Proc { name, child, log }
    }

    /// The tail of the child's output, for a failure message.
    fn tail(&self) -> String {
        let text = fs::read_to_string(&self.log).unwrap_or_default();
        let lines: Vec<&str> = text.lines().collect();
        let start = lines.len().saturating_sub(20);
        lines[start..].join("\n")
    }

    /// The whole log. A case that asserts on a line (rather than on a round
    /// trip) cannot use `tail`: the line it wants may be older than the last
    /// twenty by the time the wait ends.
    fn log_text(&self) -> String {
        fs::read_to_string(&self.log).unwrap_or_default()
    }

    /// Non-empty only when the process died on its own: a clean shutdown at the
    /// end of a case is not an error.
    fn died(&mut self) -> Option<String> {
        match self.child.try_wait() {
            Ok(Some(status)) => Some(format!(
                "{} exited early with {status}\n--- {name} log (tail) ---\n{tail}",
                self.name,
                name = self.name,
                tail = self.tail()
            )),
            _ => None,
        }
    }
}

impl Drop for Proc {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A running matrix case: the temp directory and the processes, all torn down
/// when the case ends.
struct Case {
    dir: PathBuf,
    procs: Vec<Proc>,
    exposed: u16,
}

impl Case {
    fn new(label: &str) -> Case {
        let dir =
            std::env::temp_dir().join(format!("molehill-interop-{label}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Case {
            dir,
            procs: Vec::new(),
            exposed: 0,
        }
    }

    fn log_path(&self, name: &str) -> PathBuf {
        self.dir.join(format!("{name}.log"))
    }

    fn write(&self, name: &str, body: &str) -> PathBuf {
        let path = self.dir.join(name);
        fs::write(&path, body).unwrap();
        path
    }

    fn spawn(&mut self, name: &'static str, bin: &Path, mode: &str, config: &Path) {
        let log = self.log_path(name);
        self.procs.push(Proc::spawn(name, bin, mode, config, log));
    }

    /// Neither end may die while the case runs.
    fn assert_alive(&mut self) {
        let mut dead = None;
        for proc in &mut self.procs {
            if let Some(msg) = proc.died() {
                dead = Some(msg);
                break;
            }
        }
        if let Some(msg) = dead {
            self.fail(&msg);
        }
    }

    /// The temp directory is left behind on purpose: the logs inside it are the
    /// only evidence of *why* a case failed.
    fn fail(&self, msg: &str) -> ! {
        panic!(
            "{msg}\n(temp directory kept for inspection: {})",
            self.dir.display()
        );
    }

    fn cleanup(self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// One forwarding round trip through the exposed port.
fn roundtrip(exposed: u16) -> std::io::Result<()> {
    let addr = SocketAddr::from(([127, 0, 0, 1], exposed));
    let mut conn = TcpStream::connect_timeout(&addr, Duration::from_secs(2))?;
    conn.set_read_timeout(Some(Duration::from_secs(2)))?;
    conn.set_write_timeout(Some(Duration::from_secs(2)))?;
    conn.write_all(PING)?;
    let mut buf = vec![0u8; PING.len()];
    conn.read_exact(&mut buf)?;
    if buf != PING {
        return Err(std::io::Error::other(format!(
            "echo came back changed: {buf:?}"
        )));
    }
    Ok(())
}

/// Wait until a visitor's bytes reach the backend and come back. The exposed
/// port only exists after the registration landed, so a successful round trip
/// is the strongest possible "both ends are up and forwarding".
fn wait_for_forwarding(case: &mut Case) -> std::io::Result<()> {
    let deadline = Instant::now() + STARTUP;
    let mut last = String::from("never attempted");
    while Instant::now() < deadline {
        case.assert_alive();
        match roundtrip(case.exposed) {
            Ok(()) => return Ok(()),
            Err(e) => last = e.to_string(),
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Err(std::io::Error::other(format!(
        "no forwarding through 127.0.0.1:{} within {STARTUP:?} (last: {last})",
        case.exposed
    )))
}

/// Wait until the process at `case.procs[index]` has written `needle`.
///
/// A log line is the observable when the thing being asserted *is* a message:
/// case 1 exists because a client meeting a server that cannot serve its
/// dialect must say what happened ("this server is older than me") rather than
/// retry into the void, and the client's own output is the only place that
/// statement exists.
fn wait_for_log(case: &mut Case, index: usize, needle: &str) -> Result<(), String> {
    let deadline = Instant::now() + STARTUP;
    while Instant::now() < deadline {
        if case.procs[index].log_text().contains(needle) {
            return Ok(());
        }
        case.assert_alive();
        std::thread::sleep(Duration::from_millis(100));
    }
    Err(format!(
        "no line containing {needle:?} within {STARTUP:?}\n--- {} log ---\n{}",
        case.procs[index].name,
        case.procs[index].log_text()
    ))
}

/// Send a well-formed control hello in `dialect` and assert the server refuses
/// it by closing the connection with no answer.
///
/// `what` names the input in failure messages. A refusal is EOF or a reset: a
/// peer that answers with a command, or waits for more bytes, has not refused
/// anything.
fn assert_refused(case: &mut Case, conn: &mut TcpStream, dialect: [u8; 2], what: &str) {
    let mut hello = Vec::with_capacity(1 + CONTROL_HELLO_LEN);
    hello.push(PLAIN_SELECTOR);
    hello.push(0); // variant tag: ControlChannelHello
    hello.extend(dialect);
    hello.extend([0x42u8; 32]); // the digest that dialect would authenticate
    assert_eq!(hello.len(), 1 + CONTROL_HELLO_LEN, "the hello layout moved");
    conn.write_all(&hello).unwrap();
    conn.set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();

    let mut buf = [0u8; 64];
    match conn.read(&mut buf) {
        Ok(0) => {}
        Ok(n) => case.fail(&format!(
            "the server answered {what} with {n} bytes: {:?}",
            &buf[..n]
        )),
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::BrokenPipe
            ) => {}
        Err(e) => case.fail(&format!(
            "the server left {what} hanging ({e:?}) instead of refusing it"
        )),
    }
}

/// Wait for a server's control listener and return a connection to it.
///
/// `label` names the server in the failure message; the server is process 0.
fn connect_control(case: &mut Case, control: u16, label: &str) -> TcpStream {
    let addr = SocketAddr::from(([127, 0, 0, 1], control));
    let deadline = Instant::now() + STARTUP;
    loop {
        if let Ok(conn) = TcpStream::connect_timeout(&addr, Duration::from_secs(2)) {
            return conn;
        }
        case.assert_alive();
        if Instant::now() >= deadline {
            let msg = format!(
                "{label} never listened on {addr}\n--- server log (tail) ---\n{}",
                case.procs[0].tail()
            );
            case.fail(&msg);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Wait for forwarding and, on failure, print the named processes' logs.
///
/// A timeout message alone does not say which end failed to start or register;
/// `log_indices` names the processes worth reading.
fn require_forwarding(case: &mut Case, context: &str, log_indices: &[usize]) {
    let Err(e) = wait_for_forwarding(case) else {
        return;
    };
    let mut msg = vec![format!("{context}: {e}")];
    for &index in log_indices {
        msg.push(format!(
            "\n--- {} log (tail) ---\n{}",
            case.procs[index].name,
            case.procs[index].tail()
        ));
    }
    case.fail(&msg.join(""));
}

/// Announce the peer and the mode the case is about to assert.
fn announce(role: &str, old: &OldPeer) {
    println!("matrix: {role}; {}", old.describe());
}

/// 1. An old server with a new client.
///
/// Same dialect: this release changed no wire format, so the old server must
/// forward for the new client — a rolling upgrade depends on it. Different
/// dialect: the old server cannot serve the new client's dialect, so it closes
/// without a reply, and the new client must report the mismatch instead of
/// retrying into the void.
///
/// Local either way: the same old server process then forwards for a client of
/// its own version. With different dialects that witness is the released binary
/// itself; with one dialect it is the new client that just failed, so a
/// same-dialect failure fails here rather than being excused.
#[test]
#[ignore = "interop: needs MOLEHILL_OLD_BIN (run: just interop)"]
fn old_server_meets_new_client() {
    let Some(old) = skip("old_server_meets_new_client") else {
        return;
    };
    announce("old server + new client", &old);
    let ([control, exposed, backend], held) = common::ports::reserve::<3>();
    let mut case = Case::new("old-server-new-client");
    case.exposed = exposed;

    let server_cfg = case.write(
        "server-old.toml",
        &server_config(control, case.exposed, old.schema),
    );
    let old_client_cfg = case.write(
        "client-old.toml",
        &client_config(control, case.exposed, backend, old.schema),
    );
    let new_client_cfg = case.write(
        "client-new.toml",
        &client_config(control, case.exposed, backend, CURRENT_SCHEMA),
    );
    // Release the reservations only after every config is written: the echo
    // backend and the two children bind these ports.
    drop(held);
    spawn_echo_backend(backend);
    case.spawn("server", &old.bin, "--server", &server_cfg);
    case.spawn("client", Path::new(NEW_BIN), "--client", &new_client_cfg);

    if old.same_dialect() {
        require_forwarding(
            &mut case,
            "the two versions speak the same dialect and must forward, but the new client \
             got nothing through the old server",
            &[0, 1],
        );
        case.assert_alive();
    } else {
        // The client is process 1. It must not need the exposed port to exist:
        // the registration never happens, so this waits on the message alone.
        // The client names *its own* dialect, which moves with the wire version;
        // pinning a number here would fail on every bump for no reason.
        let speaks = format!("protocol v{CURRENT_PROTO_VERSION}");
        if let Err(e) = wait_for_log(&mut case, 1, &speaks) {
            let msg = format!(
                "the new client never reported the protocol mismatch: {e}\n\
                 --- server log (tail) ---\n{}",
                case.procs[0].tail()
            );
            case.fail(&msg);
        }
        case.assert_alive();

        // Local to that connection: the same old server still forwards for a
        // client of the version it knows. The old binary is both ends here,
        // which is why this half needs no new-client cooperation at all.
        case.spawn("old-client", &old.bin, "--client", &old_client_cfg);
        require_forwarding(
            &mut case,
            "one refused dialect took the old server's service down",
            &[0, 2],
        );
    }
    case.cleanup();
}

/// 2. A new server with an old client.
///
/// Same dialect: the old client must be able to register its service with the
/// new server and forward through it. Different dialect: the new server refuses
/// a well-formed control hello in the old dialect — a release serves one
/// dialect, so there is nothing on the other side to serve it — and the same
/// process still forwards for a client of its own version.
#[test]
#[ignore = "interop: needs MOLEHILL_OLD_BIN (run: just interop)"]
fn new_server_meets_old_client() {
    let Some(old) = skip("new_server_meets_old_client") else {
        return;
    };
    announce("new server + old client", &old);
    let ([control, exposed, backend], held) = common::ports::reserve::<3>();
    let mut case = Case::new("new-server-old-client");
    case.exposed = exposed;

    let server_cfg = case.write(
        "server-new.toml",
        &server_config(control, case.exposed, CURRENT_SCHEMA),
    );
    let old_client_cfg = case.write(
        "client-old.toml",
        &client_config(control, case.exposed, backend, old.schema),
    );
    let new_client_cfg = case.write(
        "client-new.toml",
        &client_config(control, case.exposed, backend, CURRENT_SCHEMA),
    );
    drop(held);
    spawn_echo_backend(backend);
    case.spawn("server", Path::new(NEW_BIN), "--server", &server_cfg);

    if old.same_dialect() {
        case.spawn("old-client", &old.bin, "--client", &old_client_cfg);
        require_forwarding(
            &mut case,
            "the two versions speak the same dialect, so a new server must serve an old \
             client, but the round trip failed",
            &[0, 1],
        );
        case.assert_alive();
    } else {
        let mut conn = connect_control(&mut case, control, "the new server");
        assert_refused(
            &mut case,
            &mut conn,
            old.dialect,
            "a well-formed hello in the old dialect",
        );
        drop(conn);

        // The refusal was local: a client of the server's own version forwards
        // through the same process.
        case.assert_alive();
        case.spawn(
            "new-client",
            Path::new(NEW_BIN),
            "--client",
            &new_client_cfg,
        );
        require_forwarding(
            &mut case,
            "one refused dialect took the new server's service down",
            &[0, 1],
        );
    }
    case.cleanup();
}

/// 3. An old server rejects an unknown dialect cleanly and keeps serving.
///
/// No release speaks v99.0. A peer that does not understand the version in a
/// hello must close that connection instead of hanging on a partial read, dying,
/// or dropping its listener. The same process then forwards for a client of its
/// own version.
#[test]
#[ignore = "interop: needs MOLEHILL_OLD_BIN (run: just interop)"]
fn old_server_rejects_unknown_dialect_and_survives() {
    let Some(old) = skip("old_server_rejects_unknown_dialect_and_survives") else {
        return;
    };
    announce("old server + unknown dialect", &old);
    let ([control, exposed, backend], held) = common::ports::reserve::<3>();
    let mut case = Case::new("old-server-unknown-dialect");
    case.exposed = exposed;

    let server_cfg = case.write(
        "server-old.toml",
        &server_config(control, case.exposed, old.schema),
    );
    let client_cfg = case.write(
        "client-old.toml",
        &client_config(control, case.exposed, backend, old.schema),
    );
    drop(held);
    spawn_echo_backend(backend);
    case.spawn("server", &old.bin, "--server", &server_cfg);

    let mut conn = connect_control(&mut case, control, "the old server");
    assert_refused(&mut case, &mut conn, UNKNOWN_VERSION, "an unknown dialect");
    drop(conn);

    // The refusal must be local to that connection: the same process still has
    // to serve a client that speaks the dialect it knows.
    case.assert_alive();
    case.spawn("old-client", &old.bin, "--client", &client_cfg);
    require_forwarding(
        &mut case,
        "one unknown dialect took the old server's service down",
        &[0, 1],
    );
    case.cleanup();
}

/// 4. A new server rejects an unknown dialect cleanly and keeps serving.
///
/// The same assertion on today's listener: a peer whose version this build does
/// not serve gets a closed connection, not a hang or a crash, and the same
/// process still forwards for a client of its own dialect.
#[test]
#[ignore = "interop: needs MOLEHILL_OLD_BIN (run: just interop)"]
fn new_server_rejects_unknown_dialect_and_survives() {
    let Some(old) = skip("new_server_rejects_unknown_dialect_and_survives") else {
        return;
    };
    announce("new server + unknown dialect", &old);
    let ([control, exposed, backend], held) = common::ports::reserve::<3>();
    let mut case = Case::new("new-server-unknown-dialect");
    case.exposed = exposed;

    let server_cfg = case.write(
        "server-new.toml",
        &server_config(control, case.exposed, CURRENT_SCHEMA),
    );
    let client_cfg = case.write(
        "client-new.toml",
        &client_config(control, case.exposed, backend, CURRENT_SCHEMA),
    );
    drop(held);
    spawn_echo_backend(backend);
    case.spawn("server", Path::new(NEW_BIN), "--server", &server_cfg);

    let mut conn = connect_control(&mut case, control, "the new server");
    assert_refused(&mut case, &mut conn, UNKNOWN_VERSION, "an unknown dialect");
    drop(conn);

    // The refusal must be local to that connection: the same process still has
    // to serve a client that speaks the dialect it knows.
    case.assert_alive();
    case.spawn("new-client", Path::new(NEW_BIN), "--client", &client_cfg);
    require_forwarding(
        &mut case,
        "one unknown dialect took the new server's service down",
        &[0, 1],
    );
    case.cleanup();
}

/// The version→schema/dialect mapping without a peer binary: a wrong row would
/// make a same-dialect break read as an expected refusal, so pin the lines the
/// matrix relies on and the loud refusal of a version below them.
#[test]
fn release_table_maps_known_lines() {
    let v = |text: &str| Version::parse(text).unwrap();
    assert_eq!(at_or_below(SCHEMAS, v("1.0.0")), Some(Schema::V1));
    assert_eq!(at_or_below(SCHEMAS, v("1.0.9")), Some(Schema::V1));
    assert_eq!(at_or_below(SCHEMAS, v("1.1.0")), Some(Schema::V2));
    assert_eq!(at_or_below(SCHEMAS, v("1.2.0")), Some(Schema::V2));
    assert_eq!(at_or_below(DIALECTS, v("1.0.0")), Some([6, 0]));
    assert_eq!(at_or_below(DIALECTS, v("1.1.0")), Some([6, 1]));
    assert_eq!(at_or_below(DIALECTS, v("1.2.0")), Some([6, 2]));
    assert_eq!(at_or_below(DIALECTS, v("0.11.2")), None);
    assert_eq!(Version::parse("1.1"), None);
    assert_eq!(Version::parse("1.1.0-rc1"), None);
}
