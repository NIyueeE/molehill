use clap::{ArgGroup, Parser};
use std::sync::LazyLock;

#[derive(clap::ValueEnum, Clone, Debug, Copy)]
pub enum KeypairType {
    X25519,
    X448,
}

static VERSION: LazyLock<&'static str> =
    LazyLock::new(|| option_env!("VERGEN_GIT_DESCRIBE").unwrap_or(env!("CARGO_PKG_VERSION")));
/// The long version, whose first line is the short version: `-V` and
/// `--version` then agree, and the line `--version` starts with is the build
/// identifier the benchmark records quote.
static LONG_VERSION: LazyLock<String> = LazyLock::new(|| {
    format!(
        "{}\n\
         Build Timestamp:     {}\n\
         Build Version:       {}\n\
         Commit SHA:          {}\n\
         Commit Date:         {}\n\
         cargo Target Triple: {}\n\
         cargo Features:      {}",
        *VERSION,
        option_env!("VERGEN_BUILD_TIMESTAMP").unwrap_or("unknown"),
        env!("CARGO_PKG_VERSION"),
        option_env!("VERGEN_GIT_SHA").unwrap_or("unknown"),
        option_env!("VERGEN_GIT_COMMIT_DATE").unwrap_or("unknown"),
        option_env!("VERGEN_CARGO_TARGET_TRIPLE").unwrap_or("unknown"),
        option_env!("VERGEN_CARGO_FEATURES").unwrap_or("unknown")
    )
});

/// Command-line arguments of the molehill binary.
#[derive(Parser, Debug, Default, Clone)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "clap derive models each independent command-line switch as its own bool; a \
              state-enum rewrite would fight the parser for no operational gain"
)]
#[command(
    name = "molehill",
    about = "Secure reverse proxy for NAT traversal",
    after_help = "Examples:\n  molehill server.toml\n  molehill --server server.toml\n  molehill --genkey\n  molehill --gen-token",
    version = *VERSION,
    long_version = LONG_VERSION.as_str(),
)]
#[command(group(
            ArgGroup::new("cmds")
                .required(true)
                .args(&["CONFIG", "genkey", "gen_token"]),
        ))]
pub struct Cli {
    /// The path to the configuration file
    ///
    /// Running as a client or a server is automatically determined
    /// according to the configuration file.
    #[arg(name = "CONFIG")]
    pub config_path: Option<std::path::PathBuf>,

    /// Run as a server
    #[arg(long, short, group = "mode")]
    pub server: bool,

    /// Run as a client
    #[arg(long, short, group = "mode")]
    pub client: bool,

    /// Run as a transparent (L3) client
    ///
    /// The `[transparent]` block is its own model: every service it has is a
    /// claim on a public address, and the client's kernel answers the visitor.
    /// A host that also forwards services runs a second process.
    #[arg(long, short, group = "mode")]
    pub transparent: bool,

    /// Generate an X25519 keypair for the Noise protocol
    ///
    /// x25519 is the curve this build can generate (the Noise resolver is
    /// ring); `x448` is accepted by the parser and refused with the reason,
    /// rather than silently producing a keypair for another curve.
    #[arg(long, value_enum, value_name = "CURVE")]
    pub genkey: Option<Option<KeypairType>>,

    /// Generate a random 256-bit status-API bearer token
    ///
    /// Prints one lowercase 64-character hex string for a status API's
    /// `token` (`[client.status]` or `[transparent.status]`). The control
    /// channel authenticates with Noise static keys and needs no token. The
    /// value is drawn from the system CSPRNG and contains no shell- or
    /// TOML-special characters.
    #[arg(long)]
    pub gen_token: bool,

    /// Validate the configuration and print its effective mapping
    #[arg(long, requires = "CONFIG")]
    pub check: bool,

    /// Print the effective configuration with secrets masked
    #[arg(long, requires = "CONFIG")]
    pub show_config: bool,
}
