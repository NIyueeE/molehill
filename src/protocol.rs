pub const HASH_WIDTH_IN_BYTES: usize = 32;

use anyhow::{Context, Result, bail};
use bytes::{BufMut, Bytes, BytesMut};
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;
use std::sync::LazyLock;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tracing::{debug, trace, warn};

use crate::config::ServiceType;

/// One wire dialect. The pair is the whole identity: there is no
/// compatibility across a change of either half, so `5.1` is as incompatible
/// with `5.0` as it is with `4.0`.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ProtocolVersion {
    pub major: u8,
    pub minor: u8,
}

impl ProtocolVersion {
    pub const fn new(major: u8, minor: u8) -> Self {
        Self { major, minor }
    }
}

impl std::fmt::Display for ProtocolVersion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}", self.major, self.minor)
    }
}

impl std::fmt::Debug for ProtocolVersion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "v{self}")
    }
}

/// v4: every connection starts with a one-byte transport selector (`0x00`
/// plain / `0x01` noise) so the server can accept both transports on one
/// listener without a config-side `type` agreement, and the registration
/// carries the service's data-plane carrier (client-declared, server
/// validates). Both ends must upgrade together.
///
/// v4: one authenticated control session per `(client, remote_addr)` carries N
/// service registrations (each with its own credential until v6.1 removed the
/// per-service token); commands carry a service id; the server declares its
/// heartbeat cadence in the session ack.
/// A v4 registration drops `pool_size` — the tunnel pool is a client-side,
/// per-carrier concern by then.
///
/// v4 also **names a stripe group on the control channel**: the server asks for
/// each of a striped visitor connection's channels with
/// [`ControlChannelCmd::CreateDataChannelForStripe`], carrying the group's
/// fixed 4-byte id and the stripe's index and count, so the client knows which
/// opens belong together and reserves one tunnel per stripe. Before this the K
/// requests were indistinguishable from K separate visitors, and the whole group
/// landed on one tunnel: the group still worked, but the spread D24 asks for
/// was gone.
/// The data plane (hellos, prologue, the striping frames) is unchanged.
///
/// v5.2 is the dynamic-striping revision.
///
/// It keeps v5.0's service type and data-channel command, and changes two
/// things:
///
/// - the protocol version is two bytes (`major.minor`), so the hello is one
///   byte wider and a v5.0 hello has a different shape. This is deliberate:
///   the two lines do not interoperate.
/// - a transparent registration may declare the frame format its device can
///   take, and the server answers `StartForwardTransparent` with the format
///   the channel will actually carry (`Ip` or `Vnet`). A Linux pair negotiates
///   `Vnet` and keeps the virtio-net header/GSO path; any pair with a plain-IP
///   device negotiates `Ip`, and the Linux side converts.
///
/// v6.0 is the carrier redesign: the data plane's own carrier (`mhd`) replaces
/// the KCP session, which is why the registration's carrier name changes with
/// it. Both ends upgrade together; a v5.x peer is refused on the connection it
/// happens on, with the version it actually sent.
///
/// v6.1 removes the control-plane shared token. The Noise static key pair is
/// the whole identity: the control handshake has no `Auth` message, the
/// session ack comes straight after the hello, and a service registration no
/// longer carries its own credential digest. The session nonce still
/// authenticates every data channel.
///
/// v6.2 decouples the mhd carrier's AEAD nonce from its packet number. The
/// nonce is a 64-bit salt that every numbered (stream) packet carries in its
/// header, fresh for each transmission; a retransmission re-uses the packet
/// number of the record it re-sends — so the receiver's cumulative frontier can
/// pass a hole — with a new salt. The header grows by eight bytes on stream
/// packets; the control channel and the registration are unchanged. A v6.1 peer
/// is refused on the connection it happens on, in both directions.
///
/// v5.0's number, kept for the refusal tests: a v5.0 peer must be turned away
/// with the version it actually sent.
#[cfg(test)]
pub const PROTO_V5_0_VERSION: ProtocolVersion = ProtocolVersion::new(5, 0);

/// The dialect this build *speaks*: the version it puts in the hellos it
/// originates. It is deliberately separate from [`SUPPORTED_PROTO_VERSIONS`],
/// because a server has to keep serving the dialects it no longer speaks.
pub const CURRENT_PROTO_VERSION: ProtocolVersion = ProtocolVersion::new(6, 2);

/// The dialect a *server* accepts, and the only one it speaks.
///
/// v5.0 stopped being served when v5.1 landed: this project is self-hosted,
/// both ends are the same binary, and a wire break is announced on the
/// connection it happens on (see [`read_hello`]). Anything else is refused
/// there, loudly, with the version the peer actually sent.
pub const SUPPORTED_PROTO_VERSIONS: [ProtocolVersion; 1] = [CURRENT_PROTO_VERSION];

/// The bytes before a hello's digest: one postcard variant tag and the
/// `major.minor` version. Read separately so a peer from another dialect is
/// refused before the reader waits for a digest that will never arrive.
const HELLO_PREFIX_LEN: usize = 3;

/// First byte of every byte stream between client and server (TCP
/// connections and mhd sessions alike): `PLAIN_SELECTOR` is followed by
/// the postcard hello, `NOISE_SELECTOR` by the Noise handshake. The
/// opt-in session-resume selector (`0x02`, `noise_resume.rs`) is a
/// third value on the same byte, and an old peer rejects it the same way
/// it rejects an unknown protocol version.
pub const PLAIN_SELECTOR: u8 = 0x00;
pub const NOISE_SELECTOR: u8 = 0x01;
/// Sealed with a key derived from the lane's handshake, not by a handshake of
/// its own.
///
/// The stream has no Noise session: its connection seals every packet with the
/// key `(lane root, direction, stream id)` derives, and the peer knows the same
/// root. This byte is the first *plaintext* of such a stream, and it is readable
/// because the frame's own sealed flag told the receiver to open the payload
/// first — which is why the flag lives in the header rather than being inferred
/// from lane state.
///
/// Gated on `mhd`: only that carrier can produce it, and a build without it has
/// no reader for the constant.
#[cfg(feature = "mhd")]
pub const DERIVED_SELECTOR: u8 = 0x02;

/// Plain **and** the lane is already registered, so no open acknowledgement follows.
///
/// A lane's first stream is what registers it: the server reserves its tunnel
/// slot against the session nonce and answers `Ack::Ok`, which the client waits
/// for. Every later stream on that lane carries the same nonce, names the same
/// service and is admitted the same way — the acknowledgement proves a fact the
/// previous stream already proved, and paying a round trip for it puts one
/// connection setup in front of every visitor.
///
/// So the client **states its belief on the wire** instead of both ends inferring
/// it from their own state. That matters: if the client believed "registered"
/// while the server did not, an inferred rule would have each end wait for the
/// other. With this byte the server can see the claim, and a claim it cannot
/// honour is refused as that one stream rather than as a stall (`mhd` only; a
/// build without the carrier has no reader for it).
#[cfg(feature = "mhd")]
pub const REGISTERED_SELECTOR: u8 = 0x03;

/// Sealed with the lane's root, **and** the lane is registered: no acknowledgement follows.
///
/// The same claim [`REGISTERED_SELECTOR`] makes, for a stream whose bytes are sealed
/// instead of plain. Both facts matter together: the lane's root proves the session,
/// and the registration was proved by the lane's first stream, so a later stream has
/// nothing new to hear back. Without this byte the sealed path had to wait for an
/// acknowledgement the plain path had already stopped waiting for — measured as **one
/// round trip inside every channel open** on a shaped path, 200 213 µs at p50 over 264
/// opens in a round (`HANDOFF-archive.md` §4.303), and paid again by every visitor's pairing.
///
/// The trade is the same one `REGISTERED_SELECTOR` takes: a claim the server cannot
/// honour refuses **that stream**, not the lane, and the pool rebuilds it.
#[cfg(feature = "mhd")]
pub const DERIVED_REGISTERED_SELECTOR: u8 = 0x04;

pub type Digest = [u8; HASH_WIDTH_IN_BYTES];

/// The data-plane carrier a service's tunnels will use, as declared by the
/// client in its registration. Wire contract: stays stable across versions.
#[derive(Deserialize, Serialize, Debug, Copy, Clone, PartialEq, Eq)]
pub enum Carrier {
    #[serde(rename = "tcp")]
    Tcp,
    #[serde(rename = "mhd")]
    Mhd,
}

impl Carrier {
    /// The wire value of the carrier the client will try first. Only exists
    /// with the `carrier` feature (the runtime carrier type is feature-gated);
    /// without it the data plane is always TCP.
    #[cfg(all(feature = "carrier", feature = "multiplex"))]
    pub fn from_data_carrier(c: crate::transport::carrier::Carrier) -> Carrier {
        match c {
            crate::transport::carrier::Carrier::Tcp => Carrier::Tcp,
            crate::transport::carrier::Carrier::Mhd => Carrier::Mhd,
        }
    }
}

/// The frame shape one transparent data channel carries.
///
/// `Ip` is one bare IP packet per frame, with no virtio-net header. `Vnet`
/// is the Linux device's whole frame: the 10-byte virtio-net header followed
/// by the packet or GSO super-frame it describes.
///
/// The server chooses one format for the whole claim and sends it in
/// [`DataChannelCmd::StartForwardTransparent`]. `Vnet` is chosen only when both
/// ends' devices are vnet-capable; otherwise the channel is `Ip`, and a Linux
/// endpoint converts at its device boundary.
///
/// The variant order is the wire contract: `Ip` is tag 0, `Vnet` tag 1.
#[derive(Deserialize, Serialize, Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameFormat {
    Ip,
    Vnet,
}

/// What a transparent client's device can do, declared in its registration so
/// the server can pick a [`FrameFormat`] the pair actually shares.
///
/// It is a capability, not a demand: a server whose own device is plain-IP
/// answers `Ip` even when the client offers `Vnet`.
#[derive(Deserialize, Serialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TransparentCapabilities {
    pub vnet_frames: bool,
}

/// The client-driven service registration sent inside a v5.1 session, after
/// its authentication succeeded.
///
/// The server owns no per-service configuration: everything needed to expose
/// a service (its name, type and public bind address) is declared by the
/// client and validated against the server-side policy (`allow_ports`).
///
/// It carries no channel count: the tunnel pool is the client's own,
/// per-carrier concern, sized there (D5), so a registration asks for the
/// service and nothing about how it will be carried.
#[derive(Deserialize, Serialize, Debug, Clone)]
pub struct ServiceRegistration {
    pub name: String,
    pub service_type: ServiceType,
    /// Public address the service is exposed at, chosen by the client.
    pub bind_addr: SocketAddr,
    /// The data-plane carrier this service's tunnels will use
    /// (`tcp`/`mhd`, client-declared). The server validates it against its
    /// own capabilities and lazily opens its listeners on first use.
    pub carrier: Carrier,
    /// Receive buffer size for UDP datagrams of this service. Ignored for
    /// TCP services. Wire-compatible up to `u16::MAX`.
    pub udp_buffer_size: u16,
    /// The ceiling on this UDP service's worker set (0 for a non-UDP service).
    /// The server uses it to stop asking for more workers past the client's
    /// own limit.
    pub max_udp_workers: u16,
    /// What the client's transparent device can do. `None` for every
    /// forwarding service; the server rejects a capability on one of those.
    pub transparent_capabilities: Option<TransparentCapabilities>,
}

/// Hard upper bound for the encoded size of a [`ServiceRegistration`] frame.
pub const MAX_REGISTRATION_LEN: usize = 1024;

/// A per-session service handle.
///
/// Four wire bytes, never a varint: every command that carries one has a
/// value-independent length, so a tag-dispatched reader knows exactly how many
/// bytes follow. The same rationale as the striped command's group id.
#[derive(Deserialize, Serialize, Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ServiceId(pub [u8; 4]);

impl ServiceId {
    /// Wrap a numeric id as its big-endian wire form.
    pub fn new(raw: u32) -> Self {
        ServiceId(raw.to_be_bytes())
    }

    /// The numeric form, for logs and for the client's own bookkeeping.
    pub fn get(self) -> u32 {
        u32::from_be_bytes(self.0)
    }
}

impl std::fmt::Display for ServiceId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.get())
    }
}

/// The identity of one **physical** data connection — a transparent lane, or
/// one tunnel of a pool.
///
/// Four wire bytes, never a varint, for the reason [`ServiceId`] states: every
/// command that carries one has a value-independent length, so a tag-dispatched
/// reader knows exactly how many bytes follow.
///
/// This exists because a carrier's quality can only be compared *per lane*, and
/// a lane is not its slot: a slot is a routing index one end reuses (a
/// replacement inherits its predecessor's), while a lane is the connection that
/// actually rode some carrier for some stretch of time. Two ends agree on a
/// lane because its dialer named it in the prologue, not because both counted
/// to the same index — which is what lets the *other* end say what it received
/// from a lane this end can no longer see (a retired one included).
///
/// Unique per control session, and meaningless across sessions: it is a
/// correlation key for the lifetime of one session, not a global name.
#[cfg_attr(
    not(any(feature = "client", mh_l3_server)),
    expect(
        dead_code,
        reason = "a lane id is named by a client and read by the transparent server path; \
                  a build with neither has no lane to name"
    )
)]
#[derive(Deserialize, Serialize, Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LaneId(pub [u8; 4]);

// `get` is reached through `Display`, which is never dead (a trait impl is
// reachable by construction); `new` is what a build that dials a lane uses, and
// a build that only carries the type in a signature has no lane to mint.
impl LaneId {
    /// Wrap a numeric id as its big-endian wire form.
    #[cfg_attr(
        not(any(mh_l3_client, mh_l3_server)),
        expect(
            dead_code,
            reason = "only a transparent build mints a lane id; the others carry the type"
        )
    )]
    #[must_use]
    pub fn new(raw: u32) -> Self {
        LaneId(raw.to_be_bytes())
    }

    /// The numeric form, for logs and for the client's own bookkeeping.
    #[must_use]
    pub fn get(self) -> u32 {
        u32::from_be_bytes(self.0)
    }
}

impl std::fmt::Display for LaneId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.get())
    }
}

/// The identity of one **multiplexed tunnel**, as the end that dialed it names
/// it.
///
/// Four raw bytes, never a varint, for the reason [`ServiceId`] states. A tunnel
/// is a physical connection the client's pool holds, and its id is what lets the
/// server attribute what it offered and what that tunnel's streams refused —
/// per *tunnel*, not per pool, because a pool's tunnels can end up on different
/// carriers (a repair rides the one the endpoint prefers now).
///
/// It rides in a stream's prologue rather than in the tunnel hello, which is
/// where it started: the hello has no length prefix and every variant is the
/// same size, so a field there would have to be added to all three, while the
/// prologue is one path that already exists on both ends.
#[cfg(feature = "multiplex")]
#[derive(Deserialize, Serialize, Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TunnelId(pub [u8; 4]);

#[cfg(feature = "multiplex")]
impl TunnelId {
    /// Wrap a numeric id as its big-endian wire form.
    #[must_use]
    pub fn new(raw: u32) -> Self {
        TunnelId(raw.to_be_bytes())
    }

    /// The numeric form, for logs and for the client's own bookkeeping.
    #[must_use]
    pub fn get(self) -> u32 {
        u32::from_be_bytes(self.0)
    }
}

#[cfg(feature = "multiplex")]
impl std::fmt::Display for TunnelId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.get())
    }
}

/// One service registration inside a v4 session: the registration the
/// Noise-authenticated session authorizes.
#[derive(Deserialize, Serialize, Debug, Clone)]
pub struct SessionRegistration {
    pub service_id: ServiceId,
    pub reg: ServiceRegistration,
}

/// What a client sends on its session after authentication.
///
/// `Register` and `Deregister` are also how hot reload adds and removes a
/// service without rebuilding the session.
#[derive(Deserialize, Serialize, Debug, Clone)]
pub enum SessionCmd {
    Register(SessionRegistration),
    Deregister(ServiceId),
    /// Ask the server to stop placing **new** flows in one of a claim's lanes,
    /// so the lane can be retired once both ends agree it is empty.
    ///
    /// A lane's flows are placed by each end for its own direction, and the
    /// end that dialed the lane cannot see the flows the peer placed on it. So
    /// a lane may only end when both ends have stopped placing new flows in it
    /// *and* have none left: the alternative — ending it on this end's word
    /// alone — is the retired-lane black hole (HANDOFF.md), where the peer kept
    /// writing into a connection nothing read. The lane id is the one the dialer
    /// named in the channel's prologue, so both ends are talking about the same
    /// connection rather than about an index either of them reuses.
    DrainLane(ServiceId, [u8; 4]),
    /// Put a lane back in service: the drain could not be completed (a flow
    /// outlived the budget, or the replacement never came up), and a claim with
    /// a lane nobody may use is worse than the carrier it was trying to leave.
    CancelDrain(ServiceId, [u8; 4]),
    /// One channel of a named group could not be opened, so that group can never
    /// complete and the pairing waiting for it should stop waiting.
    ///
    /// The server waits out `PAIR_WAIT_BUDGET` for every gather attempt because a
    /// channel that never arrives produces no event it can see. A refusal, unlike
    /// a silence, is knowable at once, and the difference is five seconds of a
    /// held visitor plus every channel of that group that did arrive
    /// (§4.460). The group is the one the server named in
    /// `CreateDataChannelForStripe`, so both ends mean the same gather.
    ChannelRefused(ServiceId, [u8; 4]),
    /// The client declined a `ControlChannelCmd::PrepareMove` offer for this
    /// group and kept its group running — the move counterpart of
    /// `ChannelRefused` (`(service, group)`). A refusal delivered at once beats
    /// silence: without it the server's mover stayed parked on `peer_done`
    /// with `hand_back = true` on a group that was not moving.
    ///
    /// Appended last while dialect 6.2 is in development (AGENTS.md §5 allows
    /// in-place command extension before the release tag), so no existing
    /// postcard variant index moves.
    MoveDeclined(ServiceId, [u8; 4]),
}

/// Upper bound for the encoded size of a [`SessionCmd`] frame: a registration
/// (bounded by [`MAX_REGISTRATION_LEN`]) plus the service id and the digest.
pub const MAX_SESSION_CMD_LEN: usize = MAX_REGISTRATION_LEN + 64;

/// Longest rejection reason a framed ack may carry.
///
/// A v4 session carries acks and commands on one stream, and the client tells
/// them apart from the first byte: a framed ack starts with its length's *high*
/// byte, which is `0` while the frame stays under 256 bytes, whereas every
/// command tag a session can receive is `1..=8` (the v3-only tag `0` is never
/// sent in a session). A longer reason would move that high byte into the
/// command-tag range and make the two frames indistinguishable, so the writer
/// shortens the reason instead: the ack frame is `2 + 1 (tag) + varint(len) +
/// len`, and with `len <= 250` the varint is at most two bytes, so the frame
/// cannot reach 256 whatever the reason was.
pub const MAX_REJECTION_REASON_LEN: usize = 250;

/// A rejection reason shortened to fit [`MAX_REJECTION_REASON_LEN`].
///
/// Truncation is on a character boundary and marked with an ellipsis, so a
/// shortened reason says so. The full text stays where it is produced: the
/// server logs every rejection itself, so nothing is lost to an operator.
pub fn fit_rejection_reason(reason: &str) -> String {
    if reason.len() <= MAX_REJECTION_REASON_LEN {
        return reason.to_owned();
    }
    let mut end = MAX_REJECTION_REASON_LEN - '…'.len_utf8();
    while !reason.is_char_boundary(end) {
        end -= 1;
    }
    let mut fitted = reason[..end].to_owned();
    fitted.push('…');
    fitted
}

/// Variant names mirror the wire contract and stay stable across versions.
#[expect(clippy::enum_variant_names, reason = "wire-contract variant names")]
#[derive(Deserialize, Serialize, Debug)]
pub enum Hello {
    /// The opening hello of a control channel. The digest is
    /// `sha256(service name)` in v3, where a control channel serves exactly one
    /// service, and 32 random bytes — the *session tag* — in v4 and later,
    /// where the session's identity must not be derivable from a service name.
    /// v5.1's two-byte version makes the hello 35 bytes; older dialects were
    /// 34.
    ControlChannelHello(ProtocolVersion, Digest),
    DataChannelHello(ProtocolVersion, Digest), // nonce provided by the session
    /// The opening half of a *multiplexed data tunnel*: after this hello the
    /// connection upgrades to yamux and every subsequent data channel is a
    /// stream inside it. See the `multiplex` feature.
    DataChannelTunnelHello(ProtocolVersion, Digest),
}

#[derive(Deserialize, Serialize, Debug)]
pub enum Ack {
    Ok,
    /// The client's service registration was rejected by the server policy
    /// (port not allowed, port already in use, ...). The payload is a
    /// human-readable reason for the client to log.
    RegisterRejected(String),
    /// v4: the session authenticated. The server declares the heartbeat cadence
    /// it will send, so the client derives its own timeout from it instead of
    /// guessing, and refuses a config that cannot survive that cadence (D11).
    /// Carries a payload, so it is exchanged through the framed helpers — never
    /// through the fixed-width [`read_ack`].
    SessionOk {
        heartbeat_interval_secs: u64,
    },
    /// v4: a data tunnel was refused because the operator's valve
    /// (`[server.data].max_tunnels`) is already reached for this
    /// client. A **unit** variant on purpose: a tunnel hello is answered on the
    /// fixed-width ack path, which carries exactly one byte, so the refusal
    /// cannot carry the cap with it — the server names the cap in its own log,
    /// and this variant is what keeps the answer typed instead of a silently
    /// closed connection. Nothing else about the session changes: the client
    /// keeps the tunnels it has (D14).
    TunnelRefused,
}

impl std::fmt::Display for Ack {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}",
            match self {
                Ack::Ok => "Ok",
                Ack::RegisterRejected(reason) => reason,
                Ack::SessionOk {
                    heartbeat_interval_secs,
                } => return write!(f, "session ok, heartbeat every {heartbeat_interval_secs}s"),
                Ack::TunnelRefused =>
                    "the server's `[server.data].max_tunnels` is reached, so this \
                     tunnel was refused; the session keeps running",
            }
        )
    }
}

#[derive(Deserialize, Serialize, Debug, PartialEq, Eq)]
pub enum ControlChannelCmd {
    /// The v3 command a server used to send; no v4 build constructs it, and
    /// the client refuses it if a peer in that dialect sends one.
    ///
    /// Its slot is load-bearing: postcard numbers variants by declaration
    /// order, and the session reader tells an ack frame from a command by the
    /// first byte — an ack's is its length's high byte, which is `0` as long
    /// as the frame stays under 256 bytes. Keeping a variant at tag 0 is what
    /// makes every command this build does speak sit at 1..=8, where that
    /// disambiguation holds.
    CreateDataChannel,
    HeartBeat,
    /// v4: one visitor arrived for that service of this session. A session
    /// carries several services, so the command names the one the channel is
    /// for. Tag-dispatched: the payload is a fixed 4-byte service id, so this
    /// command's length never depends on its value.
    CreateDataChannelFor(ServiceId),
    /// v4: the server lost that service's listener (the bind failed, or the
    /// port was taken over). The client is told so it can re-register, instead
    /// of believing a service is still exposed.
    ServiceDropped(ServiceId),
    /// One stripe of a striped visitor connection needs a data channel.
    /// The service the channel is for, the group's id (the same fixed 4-byte
    /// form [`DataChannelCmd::StartForwardStripedTcp`] carries, big-endian
    /// `u32`), the stripe's index and the group's stripe count.
    ///
    /// The point of the command is that the client learns *which opens belong
    /// together* before it places them, so it can reserve one tunnel per stripe
    /// instead of stacking the whole group on one tunnel (D24).
    /// A plain visitor's request keeps the 4-byte form: only a stripe group
    /// carries the group and its index.
    ///
    /// Fixed width on purpose, like every other session command: the group id
    /// is raw bytes rather than a `u32` (postcard varints integers) and the
    /// index and count are `u8`s, so the tag alone still decides that exactly
    /// 10 bytes follow.
    CreateDataChannelForStripe(ServiceId, [u8; 4], u8, u8),
    /// What the **server** offered one of a claim's lanes, and what that lane's
    /// queue refused — the half of the evidence the client cannot see.
    ///
    /// The client decides which carrier a lane should ride, and on a
    /// transparent claim the loss that matters happens where the packets are
    /// *offered*: the server reads the visitor's traffic off its own device and
    /// hands it to the lanes, so a lane whose queue refuses 44 % of what it is
    /// offered is a carrier that is not delivering — and the client's own
    /// counters (which only ever see what arrived) read zero for exactly that
    /// lane. Without this report the deciding end has no evidence of the only
    /// place the loss happens.
    ///
    /// Fixed width on purpose, like every other session command: four raw
    /// byte-array fields rather than `u32`s (postcard varints integers), so the
    /// tag alone decides that exactly 17 bytes follow — service, lane, offered,
    /// refused, and the sample's sequence.
    ///
    /// The counters are cumulative for the lane's life and saturate at
    /// `u32::MAX`; the sequence is what lets the receiver tell a fresh report
    /// from one that overtook it, and a *delta* is what a policy compares.
    CarrierReport(ServiceId, [u8; 4], [u8; 4], [u8; 4], u8),
    /// What became of a [`SessionCmd::DrainLane`] for one lane.
    ///
    /// The client asked the server to stop placing new flows in a lane; this is
    /// the server's answer, and it is the *other half* of the agreement a
    /// retirement needs. `state` is one of the `LANE_DRAIN_*` values: still
    /// draining (flows the server placed are still talking), ready (the server
    /// holds no flow in it), or unknown (the lane is not one this server holds —
    /// already gone, or never its business).
    ///
    /// Fixed width: four raw bytes of service id, four of lane id, one of state.
    LaneDrainAck(ServiceId, [u8; 4], u8),
    /// What the **server's** session for one tunnel has emitted and re-sent.
    ///
    /// The L4 half of [`Self::CarrierReport`], and for the same reason: the
    /// client dials the tunnels and decides their carrier, while on a path that
    /// polices UDP the loss happens where the traffic is *offered* — the
    /// server's sends into a policed carrier never arrive, so its ARQ re-sends
    /// them, and the client's own counters (which only see what arrived) read
    /// nothing. Measured on the policed condition: the server's sessions
    /// re-sent **22.9 %** of what they emitted while the client's own read
    /// 0.04 % — a separation the deciding end cannot see without this frame.
    ///
    /// Fixed width, like every other session command: four raw byte-array fields
    /// rather than `u32`s (postcard varints integers), so the tag alone decides
    /// that exactly 21 bytes follow — service, tunnel id, datagrams out,
    /// retransmits, **bytes handed to the tunnel** and the sample's sequence. The service is what the client
    /// routes by (a session's pools are per service, and a shared pool serves
    /// several), exactly as [`Self::CarrierReport`]'s is; the tunnel id is the
    /// same number that tunnel's stream prologue carries. The counters are
    /// cumulative for the tunnel connection's life and saturate; the sequence
    /// tells a fresh report from one that overtook it.
    ///
    /// The byte count is the field that makes a **delivery ratio** possible, and
    /// it is what the ARQ counters failed to be: a share of re-sent datagrams
    /// cannot tell a policed path from a merely lossy one — measured, the two
    /// classes overlap (healthy median 3.5 %, policed 28.7 %) and a rule on that
    /// signal fires on both (HANDOFF.md, round 6). What the deciding end can
    /// compare is what the peer *handed* this tunnel against what it *received*
    /// from it: policed ~10-20 %, healthy ~95-100 %.
    TunnelHealth(ServiceId, [u8; 4], [u8; 4], [u8; 4], [u8; 4], u8),
    /// The server gave up on a striped visitor's group before forwarding it:
    /// the service it belonged to and the group's id.
    ///
    /// The client parked the group's early stripes while it waited for the
    /// rest; this command is what tells it to drop them. Without it the parked
    /// channels would hold their tunnel slots until the registry's TTL, which
    /// is exactly the capacity a saturated pool needs back. A stripe that is
    /// still in flight when the release arrives is dropped rather than parked.
    ///
    /// Fixed width like every other session command: two raw four-byte fields
    /// rather than `u32`s (postcard varints integers), so the tag alone decides
    /// that exactly 8 bytes follow.
    ReleaseStripedGroup(ServiceId, [u8; 4]),
    /// The server is about to move this visitor's group to another carrier: the
    /// service it belongs to and the group's id.
    ///
    /// **The move needs both ends.** Closing the server's channels is the only
    /// other signal the client gets, and that is abrupt: its readers see EOF, its
    /// group ends, and its *send* direction is aborted mid-frame after the
    /// half-close grace — measured as a 8 192-byte tail missing from a 16 MB
    /// transfer that was otherwise lossless. This command is the client's cue to
    /// stop its own group at a frame boundary and drain, so both ends are empty
    /// when the socket is handed over.
    ///
    /// Fixed width like every other session command: two raw four-byte fields, so
    /// the tag alone decides that exactly 8 bytes follow.
    PrepareMove(ServiceId, [u8; 4]),
}

/// [`ControlChannelCmd::LaneDrainAck`] states: the server is draining the lane
/// and its own flows are still talking.
#[cfg_attr(
    not(mh_l3),
    expect(
        dead_code,
        reason = "only a build that can drain a lane has a use for the state"
    )
)]
pub const LANE_DRAIN_PENDING: u8 = 0;
/// The server holds no flow in the lane: its half of the agreement is met.
#[cfg_attr(
    not(mh_l3),
    expect(
        dead_code,
        reason = "only a build that can drain a lane has a use for the state"
    )
)]
pub const LANE_DRAIN_READY: u8 = 1;
/// The lane is not one this server holds (already ended, or never registered).
///
/// Every build answers with this one: a build that cannot drain anything says
/// so, which is what keeps the client's handling one shape.
pub const LANE_DRAIN_UNKNOWN: u8 = 2;
/// The drain was called off: the lane takes new flows again.
#[cfg_attr(
    not(mh_l3),
    expect(
        dead_code,
        reason = "only a build that can drain a lane has a use for the state"
    )
)]
pub const LANE_DRAIN_CANCELLED: u8 = 3;

/// Variant names mirror the wire contract and stay stable across versions.
#[expect(clippy::enum_variant_names, reason = "wire-contract variant names")]
#[derive(Deserialize, Serialize, Debug)]
pub enum DataChannelCmd {
    StartForwardUdp,
    /// Striped TCP forwarding: this data channel is stripe `index` of
    /// `count` of the group named by the fixed 4 bytes (big-endian `u32`).
    /// After this command the channel carries `[u64 seq][u16 len][payload]`
    /// frames instead of a raw byte stream, and the receiver reassembles
    /// them in `seq` order across the whole group (see the `stripe`
    /// module).
    ///
    /// The group id is a fixed-width byte array rather than a `u32` on
    /// purpose: postcard encodes integers as varints, so a `u32` would make
    /// this command's length depend on its value, while every other data
    /// command is fixed-size (the tag alone decides the length the reader
    /// must consume).
    ///
    /// Self-describing on purpose: the variant tag is read first and only
    /// the striped variant carries the 6-byte suffix, so plain channels keep
    /// their exact 1-byte command wire format and old peers keep parsing
    /// them unchanged. A peer that does not know this variant fails loudly
    /// on the unknown tag instead of silently reframing payload bytes.
    StartForwardStripedTcp([u8; 4], u8, u8),
    /// Transparent forwarding: this data channel carries IPv4 traffic for the
    /// service the stream's prologue named, framed `[u32 length][frame]` by
    /// [`IpTraffic`]. The client's host owns the claimed address, so the
    /// packets are injected on its side and its kernel answers the visitor;
    /// the server never pairs a visitor with this channel.
    ///
    /// The payload is the format the channel will carry for its whole life:
    /// `Ip` is one bare IPv4 packet per frame, `Vnet` is a Linux device frame
    /// (virtio-net header plus packet or GSO super-frame). The tag plus one
    /// byte is the whole command; the reader knows the width from the tag.
    StartForwardTransparent(FrameFormat),
}

type UdpPacketLen = u16; // `u16` should be enough for any practical UDP traffic on the Internet
#[derive(Deserialize, Serialize, Debug)]
struct UdpHeader {
    from: SocketAddr,
    len: UdpPacketLen,
}

/// Upper bound of the encoded size of a [`UdpHeader`]: an address tag plus at
/// most 16 bytes of IP, a port and a varint length always fit well below this.
pub const MAX_UDP_HEADER_LEN: usize = 32;

// The owned-payload variant is only used on the client side; the server reads
// through the zero-allocation `read_slice` path instead.
#[cfg_attr(
    not(feature = "client"),
    expect(dead_code, reason = "client-only owned UDP payload")
)]
#[derive(Debug)]
pub struct UdpTraffic {
    pub from: SocketAddr,
    pub data: Bytes,
}

/// Frame one datagram into `scratch` as `[hdr_len u8][header][payload]`.
///
/// The wire format is unchanged; the point is that the whole datagram is
/// emitted with a single buffer and therefore a single `write_all` (and a
/// single Noise record), with no per-packet heap allocation when callers
/// reuse the same scratch buffer.
fn encode_udp_frame(scratch: &mut BytesMut, from: SocketAddr, data: &[u8]) -> Result<()> {
    let len = u16::try_from(data.len()).with_context(|| {
        format!(
            "Datagram of {} bytes exceeds the wire format limit",
            data.len()
        )
    })?;
    let hdr = UdpHeader { from, len };

    scratch.clear();
    scratch.reserve(1 + MAX_UDP_HEADER_LEN + data.len());

    // Encode the header into a stack buffer, then assemble the whole frame
    // `[hdr_len u8][header][payload]` in the scratch buffer so the datagram
    // is emitted with a single `write_all` and no per-packet heap allocation.
    let prefix_pos = scratch.len();
    scratch.put_u8(0); // placeholder, fixed up below
    let mut hdr_buf = [0u8; MAX_UDP_HEADER_LEN];
    let encoded =
        postcard::to_slice(&hdr, &mut hdr_buf).with_context(|| "Failed to serialize UdpHeader")?;
    // `to_slice` cannot emit more than `MAX_UDP_HEADER_LEN` (32) bytes, which
    // also fits the `u8` length prefix.
    debug_assert!(encoded.len() <= MAX_UDP_HEADER_LEN);
    scratch.extend_from_slice(encoded);
    let hdr_len = u8::try_from(scratch.len() - prefix_pos - 1)
        .with_context(|| "UDP header length exceeds the u8 prefix")?;
    scratch[prefix_pos] = hdr_len;

    trace!("Write {:?} of length {}", hdr, hdr_len);
    scratch.extend_from_slice(data);
    Ok(())
}

async fn read_udp_header<T: AsyncRead + Unpin>(reader: &mut T, hdr_len: u8) -> Result<UdpHeader> {
    if hdr_len as usize > MAX_UDP_HEADER_LEN {
        bail!(
            "UDP header length {hdr_len} exceeds the maximum of {MAX_UDP_HEADER_LEN}, the stream is corrupt"
        );
    }
    let mut buf = [0u8; MAX_UDP_HEADER_LEN];
    reader
        .read_exact(&mut buf[..hdr_len as usize])
        .await
        .with_context(|| "Failed to read udp header")?;

    postcard::from_bytes(&buf[..hdr_len as usize])
        .with_context(|| "Failed to deserialize UdpHeader")
}

/// A peer sending more than the service's buffer holds is a condition that
/// repeats per datagram, so it is said once and then left at `debug`.
static OVERSIZED_UDP: crate::logging::RepeatNotice = crate::logging::RepeatNotice::new();

/// Drain the payload of an oversized datagram so that the stream framing stays
/// in sync, then report the packet as dropped.
async fn skip_oversized_payload<T: AsyncRead + Unpin>(
    reader: &mut T,
    len: u16,
    from: SocketAddr,
) -> Result<()> {
    OVERSIZED_UDP.report(
        || warn!("Dropping oversized UDP packet from {from}, {len} bytes"),
        || debug!("Dropping oversized UDP packet from {from}, {len} bytes"),
    );
    // Bounded by `u16::MAX`, so this cannot grow unreasonably.
    let mut sink = vec![0u8; len as usize];
    // Note: tokio's `read_exact` resolves to `io::Result<usize>` (bytes read)
    reader
        .read_exact(&mut sink)
        .await
        .with_context(|| "Failed to skip oversized udp payload")?;
    Ok(())
}

impl UdpTraffic {
    /// Frame one datagram and send it with a **single** `write_all`.
    ///
    /// Callers should reuse the same `scratch` buffer across packets to avoid
    /// per-packet allocations.
    #[cfg_attr(
        not(any(feature = "client", feature = "server")),
        expect(dead_code, reason = "used by both run modes")
    )]
    pub async fn write_frame<T: AsyncWrite + Unpin>(
        writer: &mut T,
        scratch: &mut BytesMut,
        from: SocketAddr,
        data: &[u8],
    ) -> Result<()> {
        encode_udp_frame(scratch, from, data)?;
        writer.write_all(scratch).await?;
        Ok(())
    }

    /// Read one framed datagram into an owned buffer.
    ///
    /// `max_len` is the receiver's configured UDP buffer size: datagrams
    /// larger than it cannot be handled and are dropped in-stream (payload is
    /// drained so the framing stays in sync) instead of tearing down the data
    /// channel.
    #[cfg_attr(
        not(feature = "client"),
        expect(dead_code, reason = "client-only UDP read path")
    )]
    pub async fn read<T: AsyncRead + Unpin>(
        reader: &mut T,
        hdr_len: u8,
        max_len: usize,
    ) -> Result<Option<UdpTraffic>> {
        let hdr = read_udp_header(reader, hdr_len).await?;

        // A UDP payload larger than the receive buffer cannot originate from
        // this implementation; drop it while keeping the stream usable.
        if hdr.len > u16::try_from(max_len).unwrap_or(UdpPacketLen::MAX) {
            skip_oversized_payload(reader, hdr.len, hdr.from).await?;
            return Ok(None);
        }

        let mut data = BytesMut::zeroed(hdr.len as usize);
        reader.read_exact(&mut data).await?;

        Ok(Some(UdpTraffic {
            from: hdr.from,
            data: data.freeze(),
        }))
    }

    /// Zero-allocation variant of [`UdpTraffic::read`] for consumers that use
    /// the payload immediately: on success the payload occupies
    /// `scratch[..len]`. The oversized-packet policy is identical.
    #[cfg_attr(
        not(feature = "server"),
        expect(dead_code, reason = "server-only zero-allocation read path")
    )]
    pub async fn read_slice<T: AsyncRead + Unpin>(
        reader: &mut T,
        hdr_len: u8,
        scratch: &mut BytesMut,
        max_len: usize,
    ) -> Result<Option<(SocketAddr, usize)>> {
        let hdr = read_udp_header(reader, hdr_len).await?;

        if hdr.len > u16::try_from(max_len).unwrap_or(UdpPacketLen::MAX) {
            skip_oversized_payload(reader, hdr.len, hdr.from).await?;
            return Ok(None);
        }

        scratch.resize(hdr.len as usize, 0);
        reader.read_exact(&mut scratch[..]).await?;
        Ok(Some((hdr.from, hdr.len as usize)))
    }
}

pub fn digest(data: &[u8]) -> Digest {
    use sha2::{Digest, Sha256};
    let d = Sha256::new().chain_update(data).finalize();
    d.into()
}

/// The framing of a transparent data channel: `[u32 length][frame]`, in both
/// directions. `frame` is one bare IPv4 or IPv6 packet in `FrameFormat::Ip` mode, or
/// the whole device unit (10-byte virtio-net header plus packet or GSO
/// super-frame) in `FrameFormat::Vnet` mode.
///
/// A namespace type rather than a painted buffer — the packet's destination
/// lives *inside* it, so unlike [`UdpTraffic`] there is no address tag to
/// carry, and callers read straight into their own scratch buffer.
///
/// In `Vnet` mode the frame is relayed **whole** — the reader hands it over
/// including the header, and the injection side writes it back with the
/// header — because a `NEEDS_CSUM` frame only checksums correctly when the
/// header travels with it, and a GSO super-frame only re-segments at the far
/// end when its `gso_size` arrives intact. In `Ip` mode the frame is the bare
/// packet; the Linux side converts at its device boundary.
///
/// The length prefix is `u32` (the old `u16` would have capped a frame below
/// what the device can hand over: a GSO super-frame reaches ~65 560 bytes,
/// past any 16-bit ceiling).
// Present where it is carried (the transparent data path) or exercised (this
// module's own framing tests): a build with neither would only know it as dead
// code, and the tests would not compile without it.
/// The 10-byte virtio-net header the transparent path relays in front of
/// every frame (`include/uapi/linux/virtio_net.h`).
///
/// Declared here, not on the TUN side, because the transparent framing
/// (`IpTraffic`) counts it — its length prefix is the frame's whole size,
/// header included — and the framing compiles in builds whose `transparent`
/// feature is off. The TUN side re-exports it as its own. Same gate as
/// [`IpTraffic`]: without the framing there is nothing to count it into, and
/// an unused constant is a dead one.
#[cfg(any(test, feature = "transparent"))]
pub const VNET_HDR_LEN: usize = 10;

/// The smallest IPv4 header, and the floor for an `Ip` frame's payload.
/// The parser names an IPv6 frame shorter than 40 bytes as malformed.
#[cfg(any(test, feature = "transparent"))]
const IPV4_MIN_HEADER: usize = 20;

#[cfg(any(test, feature = "transparent"))]
pub struct IpTraffic;

/// How much room a read makes for frames it has not parsed yet. One read of
/// this size carries a whole batch from the far side, so the per-frame cost is
/// a slice, not a syscall. Sized for the largest unit the transparent path
/// moves: a GSO super-frame (up to ~64 KiB) plus its virtio-net header.
#[cfg(any(test, feature = "transparent"))]
const IP_READ_CHUNK: usize = 68 * 1024;

/// Frames read from a transparent channel, with the reads batched.
///
/// The far side writes a run of frames per write, so one read can carry many
/// packets: parsing them out of a buffer costs one syscall per *run* instead of
/// two per frame, and the caller then walks a whole burst without awaiting
/// between packets. Both halves of the data path are batched for the same
/// reason — the measurement is in
/// [benchmarks.md](../docs/benchmarks.md#the-transparent-l3-wire-question-not-part-of-the-soak-model).
#[cfg(any(test, feature = "transparent"))]
pub struct IpFrames<R> {
    reader: R,
    /// The format this channel carries; fixed for the channel's life.
    format: FrameFormat,
    /// Bytes read ahead and not yet turned into frames.
    buf: BytesMut,
    /// Where the unconsumed part starts.
    start: usize,
}

#[cfg(any(test, feature = "transparent"))]
impl<R: AsyncRead + Unpin> IpFrames<R> {
    pub fn new(reader: R, format: FrameFormat) -> Self {
        Self {
            reader,
            format,
            buf: BytesMut::new(),
            start: 0,
        }
    }

    /// The next frame — one device unit in `Vnet` mode, or one bare IPv4/IPv6
    /// packet in `Ip` mode.
    ///
    /// The returned slice stays valid until the next call. The end of the
    /// stream is an error, not an empty frame: this channel exists only while
    /// its service does, and the caller answers a channel that ended by asking
    /// for another one.
    pub async fn next(&mut self) -> Result<&[u8]> {
        loop {
            if let Some(len) = IpTraffic::frame_at(&self.buf[self.start..], self.format)? {
                let start = self.start + 4;
                self.start = start + len;
                return Ok(&self.buf[start..start + len]);
            }
            self.read_more().await?;
        }
    }

    /// Read more from the tunnel, compacting what is left first so a part-read
    /// frame stays at the front.
    async fn read_more(&mut self) -> Result<()> {
        if self.start > 0 {
            // Inherent on `BytesMut`, and it drops exactly the consumed prefix.
            let _consumed = self.buf.split_to(self.start);
            self.start = 0;
        }
        self.buf.reserve(IP_READ_CHUNK);
        let read = self
            .reader
            .read_buf(&mut self.buf)
            .await
            .with_context(|| "Failed to read IP frames")?;
        if read == 0 {
            let leftover = self.buf.len();
            if leftover > 0 {
                bail!("Transparent channel ended mid-frame ({leftover} bytes left)");
            }
            bail!("Transparent channel ended");
        }
        Ok(())
    }
}

#[cfg(any(test, feature = "transparent"))]
impl IpTraffic {
    /// Append one **whole device frame** (virtio-net header already in front)
    /// to a batch as a `[u32 length][frame]` entry.
    ///
    /// Synchronous on purpose: a frame is framed where it is read, so a whole
    /// batch of frames can be handed over and written as one unit. Nothing is
    /// prepended here — the caller's frame is exactly the unit the device
    /// produced, and it is relayed byte for byte; the length prefix is the
    /// frame's own size, which is what [`Self::frame_at`] on the far side
    /// expects.
    pub fn encode_into(batch: &mut BytesMut, frame: &[u8]) -> Result<()> {
        let len = Self::frame_len(frame.len())?;
        batch.reserve(4 + frame.len());
        batch.put_u32(len);
        batch.extend_from_slice(frame);
        Ok(())
    }

    /// The `u32` length prefix a frame of `len` bytes would need.
    ///
    /// Kept separate from the allocation so the over-limit branch is testable
    /// without materialising a 4 GiB frame.
    fn frame_len(len: usize) -> Result<u32> {
        u32::try_from(len)
            .with_context(|| format!("device frame of {len} bytes exceeds the wire format limit"))
    }

    /// The length of the frame at the front of `available`, when all of it is
    /// there — the frame format's only reader, so the writer and the reader
    /// cannot drift apart.
    ///
    /// A frame shorter than the header its format requires cannot name a
    /// packet; a zero-length frame is a protocol error rather than an empty
    /// packet.
    pub fn frame_at(available: &[u8], format: FrameFormat) -> Result<Option<usize>> {
        let Some(header) = available.first_chunk::<4>() else {
            return Ok(None);
        };
        let len = u32::from_be_bytes(*header);
        if len == 0 {
            bail!("Empty IP frame: the stream is corrupt");
        }
        let len = len as usize;
        match format {
            FrameFormat::Vnet if len < VNET_HDR_LEN => {
                bail!("IP frame shorter than its virtio-net header ({len} bytes)");
            }
            FrameFormat::Ip => {
                let version = available.get(4).map_or(4, |byte| byte >> 4);
                let floor = if version == 6 { 40 } else { IPV4_MIN_HEADER };
                if len < floor {
                    bail!("IP frame shorter than its IP header ({len} bytes)");
                }
            }
            FrameFormat::Vnet => {}
        }
        if available.len() < 4 + len {
            return Ok(None);
        }
        Ok(Some(len))
    }
}

struct PacketLength {
    hello: usize,
    /// Read by [`read_ack`], which exists for a multiplexing client and for a
    /// server that carries mhd (see that function); the gate is repeated here
    /// and in `new` because a field, its initialiser and its reader have to
    /// agree.
    #[cfg(any(
        all(feature = "client", feature = "multiplex"),
        all(feature = "mhd", feature = "server")
    ))]
    ack: usize,
}

impl PacketLength {
    /// Encoded length of a protocol value, or 0 on the impossible
    /// serialization failure (a fixed-size value cannot fail to
    /// serialize; a 0 length would surface as a read/deserialize error
    /// at the use site rather than as a panic).
    fn encoded_len<T: serde::Serialize>(value: &T) -> usize {
        postcard::to_stdvec(value).map_or(0, |v| v.len())
    }

    pub fn new() -> PacketLength {
        let username = "default";
        let d = digest(username.as_bytes());
        let hello = Self::encoded_len(&Hello::ControlChannelHello(CURRENT_PROTO_VERSION, d));
        #[cfg(any(
            all(feature = "client", feature = "multiplex"),
            all(feature = "mhd", feature = "server")
        ))]
        let ack = Self::encoded_len(&Ack::Ok);

        PacketLength {
            hello,
            #[cfg(any(
                all(feature = "client", feature = "multiplex"),
                all(feature = "mhd", feature = "server")
            ))]
            ack,
        }
    }
}

static PACKET_LEN: LazyLock<PacketLength> = LazyLock::new(PacketLength::new);

/// Read one hello, returning the protocol version it declared beside it.
///
/// The version is *returned* so both ends can report the dialect they actually
/// saw. The accepted set is [`SUPPORTED_PROTO_VERSIONS`]; a peer outside it is
/// refused loudly, and — this is what an old server does to a newer client — by
/// closing without a reply, which that client turns into a typed "server is too
/// old" error instead of a retry loop.
pub async fn read_hello<T: AsyncRead + Unpin>(conn: &mut T) -> Result<(ProtocolVersion, Hello)> {
    // The version is read before the digest on purpose. A peer from another
    // dialect may send a hello of a *different* width (v5.0 is one byte
    // narrower), and a fixed-width read of the current hello would sit waiting
    // for a byte that peer will never send. The three-byte prefix is enough to
    // refuse it without consuming anything else.
    let mut prefix = [0u8; HELLO_PREFIX_LEN];
    conn.read_exact(&mut prefix)
        .await
        .with_context(|| "Failed to read hello")?;
    // `Hello` is an enum whose tag is one postcard byte and whose first field
    // is the version, in every variant. That is what makes this prefix stable.
    let version = ProtocolVersion::new(prefix[1], prefix[2]);
    if !SUPPORTED_PROTO_VERSIONS.contains(&version) {
        bail!(
            "Protocol version mismatched. Supported versions: {SUPPORTED_PROTO_VERSIONS:?}, got v{version}. Please update `molehill`."
        );
    }

    let mut buf = vec![0u8; PACKET_LEN.hello];
    buf[..HELLO_PREFIX_LEN].copy_from_slice(&prefix);
    conn.read_exact(&mut buf[HELLO_PREFIX_LEN..])
        .await
        .with_context(|| "Failed to read hello")?;
    let hello: Hello = postcard::from_bytes(&buf).with_context(|| "Failed to deserialize hello")?;

    Ok((version, hello))
}

/// The prologue a stream of a **multiplexed tunnel** opens with: the service it
/// serves, the tunnel carrying it, and the **stripe group** that asked for it.
///
/// Twelve raw bytes. The service and the tunnel are the same shape
/// [`write_lane_prologue`] uses for a claim's lane, and for the same reason: the
/// receiving end has to be able to talk about the *connection* a stream arrived
/// on, and a service id alone cannot say which one it was.
///
/// The group is what makes a channel belong to the request that asked for it.
/// Without it the server took whichever channel reached its queue first, so with
/// several opens in flight a visitor's own channel could be handed to another
/// visitor — measured as a pairing p99 of 20.1 ms beside a worst channel open of
/// 7.6 ms in the same second, and as a pairing *median* below the open's. Zero
/// means "no group": a plain visitor's channel, which the shared queue serves.
///
/// The group part of the prologue is a wire field: a peer that predates it is
/// refused by the dialect check rather than left to guess which channel the
/// server meant.
#[cfg(all(feature = "client", feature = "multiplex"))]
pub async fn write_tunnel_prologue<T: AsyncWrite + Unpin>(
    conn: &mut T,
    service_id: ServiceId,
    tunnel: TunnelId,
    group: u32,
) -> Result<()> {
    let mut buf = [0u8; 12];
    buf[..4].copy_from_slice(&service_id.0);
    buf[4..8].copy_from_slice(&tunnel.0);
    buf[8..].copy_from_slice(&group.to_be_bytes());
    conn.write_all(&buf)
        .await
        .with_context(|| "Failed to write the v5 tunnel prologue")?;
    conn.flush().await?;
    Ok(())
}

/// Read the prologue written by [`write_tunnel_prologue`].
#[cfg(all(feature = "server", feature = "multiplex"))]
pub async fn read_tunnel_prologue<T: AsyncRead + Unpin>(
    conn: &mut T,
) -> Result<(ServiceId, TunnelId, u32)> {
    let mut buf = [0u8; 12];
    conn.read_exact(&mut buf)
        .await
        .with_context(|| "Failed to read the v5 tunnel prologue")?;
    let mut service = [0u8; 4];
    let mut tunnel = [0u8; 4];
    service.copy_from_slice(&buf[..4]);
    tunnel.copy_from_slice(&buf[4..8]);
    let group = u32::from_be_bytes([buf[8], buf[9], buf[10], buf[11]]);
    Ok((ServiceId(service), TunnelId(tunnel), group))
}

/// Write the prologue that opens a direct data channel: the service it carries,
/// and the **stripe group** that asked for it.
///
/// A v4 session carries N services, so the server cannot infer the service from
/// the session nonce — the binding is explicit, and it is raw bytes, never a
/// varint, so a reader knows exactly how many to consume before any application
/// data can follow.
///
/// The group is four more bytes, and it is what makes a channel belong to the
/// request that asked for it. Without it the server hands a channel to whichever
/// visitor takes one from the shared queue first, and — because the queue wakes
/// *every* waiting pairing for every arrival — a visitor's wait is the number of
/// times it loses that draw. Measured at ten wakes per arrival: a median of five
/// losses and a hundredth losing about a hundred. Zero means "no group", which is
/// a visitor that did not arrive through a stripe request.
#[cfg(feature = "client")]
pub async fn write_stream_prologue<T: AsyncWrite + Unpin>(
    conn: &mut T,
    service_id: ServiceId,
    group: u32,
) -> Result<()> {
    let mut buf = [0u8; 8];
    buf[..4].copy_from_slice(&service_id.0);
    buf[4..].copy_from_slice(&group.to_be_bytes());
    conn.write_all(&buf)
        .await
        .with_context(|| "Failed to write the v4 service prologue")?;
    conn.flush().await?;
    Ok(())
}

/// Read the prologue written by [`write_stream_prologue`].
#[cfg(feature = "server")]
pub async fn read_stream_prologue<T: AsyncRead + Unpin>(conn: &mut T) -> Result<(ServiceId, u32)> {
    let mut buf = [0u8; 8];
    conn.read_exact(&mut buf)
        .await
        .with_context(|| "Failed to read the v4 service prologue")?;
    let mut service = [0u8; 4];
    service.copy_from_slice(&buf[..4]);
    let group = u32::from_be_bytes([buf[4], buf[5], buf[6], buf[7]]);
    Ok((ServiceId(service), group))
}

/// The prologue a **lane** opens with: the service it serves, and the identity
/// of the physical connection carrying it.
///
/// The lane id rides here rather than in a later frame because the two facts
/// are one opening act: a reader that knows the service but not the lane cannot
/// tell this connection from the one that replaced it, and the retired-lane
/// black hole (HANDOFF.md) is exactly a peer that kept writing into a
/// connection the other end had already let go. Naming the lane up front is
/// what lets the *other* end report what it received from a lane this end no
/// longer holds.
///
/// Eight raw bytes, never varints: the tag-dispatched reader of a data channel
/// consumes a fixed prologue, so its length must not depend on either value.
#[cfg(mh_l3_client)]
pub async fn write_lane_prologue<T: AsyncWrite + Unpin>(
    conn: &mut T,
    service_id: ServiceId,
    lane: LaneId,
) -> Result<()> {
    let mut buf = [0u8; 8];
    buf[..4].copy_from_slice(&service_id.0);
    buf[4..].copy_from_slice(&lane.0);
    conn.write_all(&buf)
        .await
        .with_context(|| "Failed to write the v4 lane prologue")?;
    conn.flush().await?;
    Ok(())
}

/// Read the whole lane prologue in one 8-byte read: the round-trip form, and
/// the only place the two halves' order is pinned.
///
/// The server's own path cannot use it: a direct channel's prologue is the
/// first bytes on the channel, so the server has to learn the *width* from the
/// registered service before it reads (`read_channel_prologue` reads the
/// service id, then the lane half). Both go through the same constants here,
/// so the two cannot drift apart.
#[cfg(all(test, mh_l3_client, mh_l3_server))]
pub async fn read_lane_prologue<T: AsyncRead + Unpin>(conn: &mut T) -> Result<(ServiceId, LaneId)> {
    let mut buf = [0u8; 8];
    conn.read_exact(&mut buf)
        .await
        .with_context(|| "Failed to read the v4 lane prologue")?;
    let mut service = [0u8; 4];
    let mut lane = [0u8; 4];
    service.copy_from_slice(&buf[..4]);
    lane.copy_from_slice(&buf[4..]);
    Ok((ServiceId(service), LaneId(lane)))
}

/// Fixed-size acks keep using `read_ack`; variable-size ones
/// (`RegisterRejected` carries a reason string) are exchanged through
/// u16-length-prefixed frames via the helpers below.
///
/// The mhd pump reads a stream open's acknowledgement on **both** sides — the
/// client's lane and the one the listener accepted — so a server that carries
/// mhd needs this as much as a client does.
#[cfg(any(
    all(feature = "client", feature = "multiplex"),
    all(feature = "mhd", feature = "server")
))]
pub async fn read_ack<T: AsyncRead + AsyncWrite + Unpin>(conn: &mut T) -> Result<Ack> {
    let mut bytes = vec![0u8; PACKET_LEN.ack];
    conn.read_exact(&mut bytes)
        .await
        .with_context(|| "Failed to read ack")?;
    postcard::from_bytes(&bytes).with_context(|| "Failed to deserialize ack")
}

/// Read the framed registration result ack sent by the server after a
/// `SessionCmd::Register`.
///
/// Read-only on purpose: it runs on one half of a split session connection
/// (see [`read_session_cmd`]).
#[cfg(feature = "client")]
pub async fn read_register_result<T: AsyncRead + Unpin>(conn: &mut T) -> Result<Ack> {
    let len = conn
        .read_u16()
        .await
        .with_context(|| "Failed to read register result length")?;
    anyhow::ensure!(
        usize::from(len) <= MAX_REGISTRATION_LEN,
        "Register result too large: {len} bytes"
    );
    let mut buf = vec![0u8; usize::from(len)];
    conn.read_exact(&mut buf)
        .await
        .with_context(|| "Failed to read register result")?;
    postcard::from_bytes(&buf).with_context(|| "Failed to deserialize register result")
}

/// Send the framed registration result ack.
///
/// A rejection reason is shortened to `MAX_REJECTION_REASON_LEN` first, which is
/// what keeps the frame's length high byte at `0`: a v4 session's reader tells
/// an ack from a command by that byte, so a longer reason would read as a
/// command. See `MAX_REJECTION_REASON_LEN`.
#[cfg(feature = "server")]
pub async fn write_register_result<T: AsyncWrite + Unpin>(conn: &mut T, ack: &Ack) -> Result<()> {
    let fitted;
    let ack = match ack {
        Ack::RegisterRejected(reason) => {
            fitted = Ack::RegisterRejected(fit_rejection_reason(reason));
            &fitted
        }
        other => other,
    };
    let payload = postcard::to_stdvec(ack).with_context(|| "Failed to serialize ack")?;
    anyhow::ensure!(
        payload.len() <= MAX_REGISTRATION_LEN,
        "Register result too large: {} bytes",
        payload.len()
    );
    let len = u16::try_from(payload.len())
        .with_context(|| "Register result length exceeds the u16 frame prefix")?;
    conn.write_u16(len)
        .await
        .with_context(|| "Failed to write register result length")?;
    conn.write_all(&payload)
        .await
        .with_context(|| "Failed to write register result")?;
    conn.flush().await?;
    Ok(())
}

/// The body width a control command's tag selects.
///
/// One table, read by the reader and by [`ControlFrame::complete`] alike, so a
/// frame cannot be considered whole by one and unfinished by the other. Every
/// width is fixed because the command's *shape* is fixed: a varint field would
/// move the frame's length with its value and the reader could not know how much
/// to wait for.
#[cfg(feature = "client")]
fn cmd_suffix(tag: u8) -> Result<usize> {
    Ok(match tag {
        // The two tag-only commands.
        0 | 1 => 0,
        // A service id.
        2 | 3 => 4,
        // The stripe request: service, group, index, count.
        4 => 10,
        // The lane report: service, lane, offered, refused, sequence.
        5 => 17,
        // The drain answer: service, lane, state.
        6 => 9,
        // The tunnel health report: service, tunnel, emitted, re-sent, handed,
        // sequence.
        7 => 21,
        // The group release: service and group.
        // The group release and the prepare-to-move notice: service and group.
        8 | 9 => 8,
        tag => bail!("Unknown control channel command tag {tag:#x}"),
    })
}

/// One control-channel command frame under construction.
///
/// A frame is a tag byte plus a body whose width the tag decides, so reading one
/// takes two reads — and a caller that drops the future between them loses a byte
/// the socket has already handed up, after which every later frame is read one
/// byte out of phase. A `tokio::select!` does exactly that whenever its other
/// branch wins, and the client's command loop is one.
///
/// So the bytes live in the caller's own state and a dropped future resumes the
/// same frame. Two details make that true: [`AsyncReadExt::read`] is used rather
/// than `read_exact` (a cancelled `read` leaves the socket untouched, a cancelled
/// `read_exact` has already consumed whatever it copied), and the tag's width is
/// resolved the moment the tag lands.
#[cfg(feature = "client")]
#[derive(Debug, Default)]
pub struct ControlFrame {
    /// A tag byte plus the widest body any command has.
    buf: [u8; 22],
    /// How many bytes of the frame in flight are already in `buf`.
    filled: usize,
    /// The frame's whole width, once its tag is in.
    width: Option<usize>,
}

#[cfg(feature = "client")]
impl ControlFrame {
    /// No frame in flight: the state before the first one, and after each
    /// delivery.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            buf: [0; 22],
            filled: 0,
            width: None,
        }
    }

    /// Read until the frame in flight is whole.
    async fn complete<T: AsyncRead + Unpin>(&mut self, conn: &mut T) -> Result<()> {
        loop {
            // The width is resolved on every pass, because a pass may have been
            // the one that landed the tag.
            if self.width.is_none() && self.filled >= 1 {
                self.width = Some(1 + cmd_suffix(self.buf[0])?);
            }
            let want = self.width.unwrap_or(1);
            if self.filled >= want {
                return Ok(());
            }
            let read = conn
                .read(&mut self.buf[self.filled..want])
                .await
                .with_context(|| "Failed to read cmd")?;
            if read == 0 {
                bail!("Failed to read cmd: the control channel ended mid-frame");
            }
            self.filled += read;
        }
    }

    /// Drop the frame just delivered, so the next read starts a fresh one.
    const fn reset(&mut self) {
        self.filled = 0;
        self.width = None;
    }
}

/// Read one control-channel command.
///
/// Tag-dispatched: the tag alone decides how many bytes follow, which is what
/// keeps every session command value-independent in length. Read-only for the
/// same reason as [`read_register_result`], and cancellation-safe through
/// [`ControlFrame`] — see its own note for why that matters.
#[cfg(feature = "client")]
pub async fn read_control_cmd<T: AsyncRead + Unpin>(
    conn: &mut T,
    frame: &mut ControlFrame,
) -> Result<ControlChannelCmd> {
    frame.complete(conn).await?;
    frame.reset();
    let buf = &frame.buf;
    let suffix = cmd_suffix(buf[0])?;
    let buf = &buf[..=suffix];
    Ok(match buf[0] {
        // The two tag-only commands never reach a body arm.
        0 => ControlChannelCmd::CreateDataChannel,
        1 => ControlChannelCmd::HeartBeat,
        2 | 3 => {
            let service_id: ServiceId = postcard::from_bytes(&buf[1..=suffix])
                .with_context(|| "Failed to deserialize cmd")?;
            if buf[0] == 2 {
                ControlChannelCmd::CreateDataChannelFor(service_id)
            } else {
                ControlChannelCmd::ServiceDropped(service_id)
            }
        }
        // The carrier report: raw fixed-width fields, decoded by hand because
        // postcard would varint the integers and move the frame's length with
        // their values (see the variant's own note).
        5 => {
            let mut service = [0u8; 4];
            let mut lane = [0u8; 4];
            let mut offered = [0u8; 4];
            let mut refused = [0u8; 4];
            service.copy_from_slice(&buf[1..5]);
            lane.copy_from_slice(&buf[5..9]);
            offered.copy_from_slice(&buf[9..13]);
            refused.copy_from_slice(&buf[13..17]);
            ControlChannelCmd::CarrierReport(ServiceId(service), lane, offered, refused, buf[17])
        }
        // The drain answer: service, lane, state — the same hand-decoded
        // fixed-width form as the report, and for the same reason.
        6 => {
            let mut service = [0u8; 4];
            let mut lane = [0u8; 4];
            service.copy_from_slice(&buf[1..5]);
            lane.copy_from_slice(&buf[5..9]);
            ControlChannelCmd::LaneDrainAck(ServiceId(service), lane, buf[9])
        }
        // The tunnel health report: tunnel, emitted, re-sent, sequence — the
        // same hand-decoded fixed-width form the lane report uses.
        7 => {
            let mut service = [0u8; 4];
            let mut tunnel = [0u8; 4];
            let mut out = [0u8; 4];
            let mut resent = [0u8; 4];
            let mut handed = [0u8; 4];
            service.copy_from_slice(&buf[1..5]);
            tunnel.copy_from_slice(&buf[5..9]);
            out.copy_from_slice(&buf[9..13]);
            resent.copy_from_slice(&buf[13..17]);
            handed.copy_from_slice(&buf[17..21]);
            ControlChannelCmd::TunnelHealth(
                ServiceId(service),
                tunnel,
                out,
                resent,
                handed,
                buf[21],
            )
        }
        // The group release: service and group, decoded like the reports above
        // so the frame's width never depends on the id's value.
        8 => {
            let mut service = [0u8; 4];
            let mut group = [0u8; 4];
            service.copy_from_slice(&buf[1..5]);
            group.copy_from_slice(&buf[5..9]);
            ControlChannelCmd::ReleaseStripedGroup(ServiceId(service), group)
        }
        // The prepare-to-move notice, decoded like the release above so the frame's
        // width never depends on the id's value.
        9 => {
            let mut service = [0u8; 4];
            let mut group = [0u8; 4];
            service.copy_from_slice(&buf[1..5]);
            group.copy_from_slice(&buf[5..9]);
            ControlChannelCmd::PrepareMove(ServiceId(service), group)
        }
        // The stripe request. Parsed with postcard as one tuple rather than
        // field by field, so the reader and the writer agree on the layout by
        // construction: a reordered or resized field fails here instead of
        // silently reading the next frame's bytes as an index.
        4 => {
            let (service_id, group, index, count): (ServiceId, [u8; 4], u8, u8) =
                postcard::from_bytes(&buf[1..11]).with_context(|| "Failed to deserialize cmd")?;
            ControlChannelCmd::CreateDataChannelForStripe(service_id, group, index, count)
        }
        // `cmd_suffix` above already refused every other tag.
        tag => bail!("Unknown control channel command tag {tag:#x}"),
    })
}

/// Send one [`SessionCmd`] as a u16-length-prefixed frame.
#[cfg(feature = "client")]
pub async fn write_session_cmd<T: AsyncWrite + Unpin>(
    conn: &mut T,
    cmd: &SessionCmd,
) -> Result<()> {
    let payload = postcard::to_stdvec(cmd).with_context(|| "Failed to serialize session cmd")?;
    anyhow::ensure!(
        payload.len() <= MAX_SESSION_CMD_LEN,
        "Session command too large: {} bytes",
        payload.len()
    );
    let len = u16::try_from(payload.len())
        .with_context(|| "Session command length exceeds the u16 frame prefix")?;
    conn.write_u16(len)
        .await
        .with_context(|| "Failed to write session cmd length")?;
    conn.write_all(&payload)
        .await
        .with_context(|| "Failed to write session cmd")?;
    conn.flush().await?;
    Ok(())
}

/// Read one framed [`SessionCmd`] sent by [`write_session_cmd`].
///
/// Read-only on purpose: the session reader is one half of a split
/// connection (`tokio::io::split`), which is a reader and nothing else.
#[cfg(feature = "server")]
pub async fn read_session_cmd<T: AsyncRead + Unpin>(conn: &mut T) -> Result<SessionCmd> {
    let len = conn
        .read_u16()
        .await
        .with_context(|| "Failed to read session cmd length")?;
    anyhow::ensure!(
        usize::from(len) <= MAX_SESSION_CMD_LEN,
        "Session command too large: {len} bytes"
    );
    let mut buf = vec![0u8; usize::from(len)];
    conn.read_exact(&mut buf)
        .await
        .with_context(|| "Failed to read session cmd")?;
    postcard::from_bytes(&buf).with_context(|| "Failed to deserialize session cmd")
}

/// Read one [`DataChannelCmd`].
///
/// The command is tag-dispatched instead of fixed-width: `StartForwardTcp`
/// and `StartForwardUdp` stay 1-byte commands, while the striped variant
/// carries a 6-byte suffix, so its tag is read first and the suffix only
/// when the tag says one follows. This keeps the plain wire format
/// byte-identical while letting the reader tell the commands apart without
/// out-of-band agreement.
#[cfg(feature = "client")]
pub async fn read_data_cmd<T: AsyncRead + AsyncWrite + Unpin>(
    conn: &mut T,
) -> Result<DataChannelCmd> {
    let mut buf = [0u8; 7]; // 1 tag byte + the largest suffix below
    let suffix = match read_cmd_tag(conn, &mut buf).await? {
        0 => {
            return Ok(DataChannelCmd::StartForwardUdp);
        }
        1 => 6, // StartForwardStripedTcp(group u32, index u8, count u8)
        2 => 1, // StartForwardTransparent(FrameFormat): one format byte

        tag => bail!("Unknown data channel command tag {tag:#x}"),
    };
    conn.read_exact(&mut buf[1..=suffix])
        .await
        .with_context(|| "Failed to read data cmd")?;
    postcard::from_bytes(&buf[..=suffix]).with_context(|| "Failed to deserialize data cmd")
}

/// Read the command's variant tag into `buf[0]`, returning it.
#[cfg(feature = "client")]
async fn read_cmd_tag<T: AsyncRead + Unpin>(conn: &mut T, buf: &mut [u8; 7]) -> Result<u8> {
    conn.read_exact(&mut buf[..1])
        .await
        .with_context(|| "Failed to read data cmd")?;
    Ok(buf[0])
}

#[cfg(all(test, feature = "client", feature = "server"))]
mod tests {
    #![expect(
        clippy::unwrap_used,
        clippy::panic,
        reason = "tests unwrap values they just constructed"
    )]
    use super::*;
    use std::net::{IpAddr, Ipv4Addr, SocketAddr};

    fn sample_digest(b: u8) -> Digest {
        let mut d = [0u8; HASH_WIDTH_IN_BYTES];
        d[0] = b;
        d
    }

    fn sample_addr() -> SocketAddr {
        SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 8080)
    }

    #[test]
    fn hello_roundtrip_control() {
        let d = sample_digest(42);
        let hello = Hello::ControlChannelHello(CURRENT_PROTO_VERSION, d);
        let bytes = postcard::to_stdvec(&hello).unwrap();
        let back: Hello = postcard::from_bytes(&bytes).unwrap();
        match back {
            Hello::ControlChannelHello(v, d2) => {
                assert_eq!(v, CURRENT_PROTO_VERSION);
                assert_eq!(d2, d);
            }
            _ => panic!("Expected ControlChannelHello"),
        }
    }

    #[test]
    fn hello_roundtrip_data() {
        let d = sample_digest(99);
        let hello = Hello::DataChannelHello(CURRENT_PROTO_VERSION, d);
        let bytes = postcard::to_stdvec(&hello).unwrap();
        let back: Hello = postcard::from_bytes(&bytes).unwrap();
        match back {
            Hello::DataChannelHello(v, d2) => {
                assert_eq!(v, CURRENT_PROTO_VERSION);
                assert_eq!(d2, d);
            }
            _ => panic!("Expected DataChannelHello"),
        }
    }

    #[test]
    fn ack_roundtrip_all_variants() {
        for ack in [
            Ack::Ok,
            Ack::RegisterRejected("port not allowed".to_string()),
            Ack::SessionOk {
                heartbeat_interval_secs: 30,
            },
        ] {
            let bytes = postcard::to_stdvec(&ack).unwrap();
            let back: Ack = postcard::from_bytes(&bytes).unwrap();
            match (&ack, &back) {
                (Ack::Ok, Ack::Ok) => {}
                (Ack::RegisterRejected(a), Ack::RegisterRejected(b)) => assert_eq!(a, b),
                (
                    Ack::SessionOk {
                        heartbeat_interval_secs: a,
                    },
                    Ack::SessionOk {
                        heartbeat_interval_secs: b,
                    },
                ) => assert_eq!(a, b),
                _ => panic!("Ack round-trip mismatch"),
            }
        }
    }

    /// The session ack is the one ack a v3 client must never receive: it
    /// carries a payload, so it is exchanged through the framed helpers, and the
    /// fixed-width `read_ack` (1 byte for `Ok`) would desync on it. Pin both
    /// facts so a later variant cannot quietly break the framed path.
    #[test]
    fn session_ok_is_not_a_fixed_width_ack() {
        let ok = postcard::to_stdvec(&Ack::Ok).unwrap();
        assert_eq!(ok.len(), 1);
        let session_ok = postcard::to_stdvec(&Ack::SessionOk {
            heartbeat_interval_secs: 30,
        })
        .unwrap();
        assert!(
            session_ok.len() > 1,
            "the session ack must not fit the fixed-width ack reader"
        );
        // Tag byte + the varint payload: 30 is below 128, so it is one byte.
        assert_eq!(session_ok.len(), 2, "tag + one-byte varint");
    }

    #[test]
    fn ack_display() {
        assert_eq!(Ack::Ok.to_string(), "Ok");
        assert_eq!(
            Ack::RegisterRejected("Port 80 is privileged".to_string()).to_string(),
            "Port 80 is privileged"
        );
        assert_eq!(
            Ack::SessionOk {
                heartbeat_interval_secs: 30
            }
            .to_string(),
            "session ok, heartbeat every 30s"
        );
    }

    /// The session's reader tells an ack from a command by the first byte: an
    /// ack's is its length's high byte (`0`), a command's is its tag (`1..=3`).
    /// A rejection reason long enough to push the frame past 255 bytes would
    /// break that, so the writer shortens it — this pins the bound for a reason
    /// far longer than any real one, and pins that the shortened copy still says
    /// what it is.
    #[test]
    fn a_long_rejection_reason_still_frames_below_the_command_tag_range() {
        let long = "x".repeat(4096);
        let fitted = fit_rejection_reason(&long);
        assert!(fitted.len() <= MAX_REJECTION_REASON_LEN);
        assert!(fitted.ends_with('…'), "a shortened reason must show it");

        let payload = postcard::to_stdvec(&Ack::RegisterRejected(fitted.clone())).unwrap();
        assert!(
            payload.len() < 256,
            "the frame's length high byte must stay 0, else it reads as a command tag"
        );
        // Every command a v4 session can receive is tagged 1..=3, so a leading
        // 0 is unambiguous (tag 0 is the reserved v3 command — see
        // `command_tags_stay_out_of_the_ack_frame_range`). Pin that, because it
        // is the other half of the rule.
        for cmd in [
            ControlChannelCmd::HeartBeat,
            ControlChannelCmd::CreateDataChannelFor(ServiceId::new(0)),
            ControlChannelCmd::ServiceDropped(ServiceId::new(0)),
        ] {
            let tag = postcard::to_stdvec(&cmd).unwrap()[0];
            assert!(
                (1..=3).contains(&tag),
                "command {cmd:?} has tag {tag}, which collides with an ack frame"
            );
        }

        // A reason that already fits is passed through untouched.
        assert_eq!(fit_rejection_reason("port in use"), "port in use");
        // Truncation is on a character boundary, never inside one.
        let wide = "é".repeat(400);
        let fitted = fit_rejection_reason(&wide);
        assert!(fitted.len() <= MAX_REJECTION_REASON_LEN);
        assert!(fitted.ends_with('…'));
    }

    /// A refused data tunnel is answered on the **fixed-width** ack path: the
    /// client's tunnel dial reads exactly the length of `Ack::Ok`, so a
    /// refusal that carried a payload (a `RegisterRejected`-style reason)
    /// would be read as a truncated ack and the client would report a
    /// deserialize error instead of a refusal. This pins the one-byte shape
    /// and the round trip.
    #[cfg(all(feature = "client", feature = "multiplex"))]
    #[tokio::test]
    async fn a_tunnel_refusal_fits_the_fixed_width_ack() {
        use tokio::io::{AsyncWriteExt, duplex};

        let payload = postcard::to_stdvec(&Ack::TunnelRefused).unwrap();
        assert_eq!(
            payload.len(),
            PACKET_LEN.ack,
            "the refusal must be exactly as wide as Ack::Ok, or read_ack misreads it"
        );

        let (mut tx, mut rx) = duplex(64);
        tx.write_all(&payload).await.unwrap();
        let ack = read_ack(&mut rx).await.unwrap();
        assert!(matches!(ack, Ack::TunnelRefused));
        let msg = ack.to_string();
        assert!(
            msg.contains("max_tunnels"),
            "the refusal must name the valve: {msg}"
        );
    }

    /// A fresh session's registration answer must fit the same bound through
    /// the framed writer, which is the path the server actually uses.
    #[cfg(feature = "server")]
    #[tokio::test]
    async fn write_register_result_shortens_an_oversized_reason() {
        use tokio::io::duplex;

        let (mut tx, mut rx) = duplex(8192);
        let reason = "bind failed: ".to_string() + &"y".repeat(4096);
        write_register_result(&mut tx, &Ack::RegisterRejected(reason.clone()))
            .await
            .unwrap();
        let len = rx.read_u16().await.unwrap();
        assert!(usize::from(len) < 256, "framed ack length {len}");
        let mut buf = vec![0u8; usize::from(len)];
        rx.read_exact(&mut buf).await.unwrap();
        match postcard::from_bytes::<Ack>(&buf).unwrap() {
            Ack::RegisterRejected(short) => {
                assert!(short.starts_with("bind failed: "));
                assert!(short.len() < reason.len());
                assert!(short.ends_with('…'));
            }
            other => panic!("expected a rejection, got {other:?}"),
        }
    }

    #[test]
    fn registration_roundtrip() {
        let reg = ServiceRegistration {
            name: "ssh".to_string(),
            service_type: crate::config::ServiceType::Tcp,
            bind_addr: sample_addr(),
            carrier: Carrier::Tcp,
            udp_buffer_size: 2048,
            max_udp_workers: 2,
            transparent_capabilities: Some(TransparentCapabilities { vnet_frames: true }),
        };
        let bytes = postcard::to_stdvec(&reg).unwrap();
        assert!(bytes.len() <= MAX_REGISTRATION_LEN);
        let back: ServiceRegistration = postcard::from_bytes(&bytes).unwrap();
        assert_eq!(back.name, "ssh");
        assert_eq!(back.bind_addr, sample_addr());
        assert_eq!(back.udp_buffer_size, 2048);
        assert_eq!(
            back.transparent_capabilities.map(|c| c.vnet_frames),
            Some(true)
        );
    }

    #[test]
    fn control_cmd_roundtrip() {
        // CreateDataChannel (the reserved tag, round-tripped like any other)
        let cmd = ControlChannelCmd::CreateDataChannel;
        let bytes = postcard::to_stdvec(&cmd).unwrap();
        let back: ControlChannelCmd = postcard::from_bytes(&bytes).unwrap();
        assert!(matches!(back, ControlChannelCmd::CreateDataChannel));

        // HeartBeat
        let cmd = ControlChannelCmd::HeartBeat;
        let bytes = postcard::to_stdvec(&cmd).unwrap();
        let back: ControlChannelCmd = postcard::from_bytes(&bytes).unwrap();
        assert!(matches!(back, ControlChannelCmd::HeartBeat));

        // The v4 service-scoped variants
        for cmd in [
            ControlChannelCmd::CreateDataChannelFor(ServiceId::new(0)),
            ControlChannelCmd::CreateDataChannelFor(ServiceId::new(0xdead_beef)),
            ControlChannelCmd::ServiceDropped(ServiceId::new(7)),
        ] {
            let bytes = postcard::to_stdvec(&cmd).unwrap();
            let back: ControlChannelCmd = postcard::from_bytes(&bytes).unwrap();
            assert_eq!(
                format!("{back:?}"),
                format!("{cmd:?}"),
                "control command changed on the wire"
            );
        }

        // The stripe request: the group id is raw bytes, the index and the
        // count are single bytes, and the round trip has to preserve all of
        // them in place — the client's placement keys on exactly these.
        let cmd = ControlChannelCmd::CreateDataChannelForStripe(
            ServiceId::new(0xdead_beef),
            0x0102_0304u32.to_be_bytes(),
            2,
            4,
        );
        let bytes = postcard::to_stdvec(&cmd).unwrap();
        let back: ControlChannelCmd = postcard::from_bytes(&bytes).unwrap();
        assert_eq!(
            format!("{back:?}"),
            format!("{cmd:?}"),
            "the stripe request changed on the wire"
        );
    }

    /// Every command's length is value-independent, and the two that carry a
    /// service id carry a fixed 4-byte one: a tag-dispatched reader stays in
    /// sync whatever the value is.
    #[test]
    fn control_cmd_widths_are_value_independent() {
        let reserved = postcard::to_stdvec(&ControlChannelCmd::CreateDataChannel).unwrap();
        let beat = postcard::to_stdvec(&ControlChannelCmd::HeartBeat).unwrap();
        assert_eq!(reserved.len(), 1);
        assert_eq!(beat.len(), 1);
        assert_ne!(reserved[0], beat[0]);

        for raw in [0u32, 1, 0x7f, 0x80, 0xdead_beef, u32::MAX] {
            let for_service = postcard::to_stdvec(&ControlChannelCmd::CreateDataChannelFor(
                ServiceId::new(raw),
            ))
            .unwrap();
            let dropped =
                postcard::to_stdvec(&ControlChannelCmd::ServiceDropped(ServiceId::new(raw)))
                    .unwrap();
            assert_eq!(for_service.len(), 5, "service {raw:#x} changed the length");
            assert_eq!(dropped.len(), 5, "service {raw:#x} changed the length");
            assert_ne!(for_service[0], reserved[0]);
            assert_ne!(for_service[0], beat[0]);
            assert_ne!(for_service[0], dropped[0]);
        }

        // The stripe request is the widest session command, and it stays at
        // tag + 4 + 4 + 1 + 1 bytes whatever the group, index and count are:
        // that is what lets `read_control_cmd` consume exactly its suffix.
        for raw in [0u32, 0x80, u32::MAX] {
            for index in [0u8, 1, 0xff] {
                for count in [1u8, 0x80, 0xff] {
                    let bytes =
                        postcard::to_stdvec(&ControlChannelCmd::CreateDataChannelForStripe(
                            ServiceId::new(raw),
                            raw.to_be_bytes(),
                            index,
                            count,
                        ))
                        .unwrap();
                    assert_eq!(
                        bytes.len(),
                        11,
                        "stripe request {raw:#x}/{index}/{count} changed the length"
                    );
                    assert_eq!(bytes[0], 4, "the stripe request's tag moved");
                }
            }
        }
    }

    /// The service id's wire form is 4 raw bytes, so every command that carries
    /// one is fixed-width and a tag-dispatched reader stays in sync.
    #[test]
    fn service_id_is_four_raw_bytes() {
        for raw in [0u32, 1, 0x7f, 0x80, 0xdead_beef, u32::MAX] {
            let id = ServiceId::new(raw);
            assert_eq!(id.get(), raw);
            assert_eq!(id.to_string(), raw.to_string());
            let bytes = postcard::to_stdvec(&id).unwrap();
            assert_eq!(bytes.len(), 4);
            assert_eq!(bytes, raw.to_be_bytes());
        }
    }

    #[test]
    fn session_cmd_roundtrip() {
        let cmd = SessionCmd::Register(SessionRegistration {
            service_id: ServiceId::new(3),
            reg: ServiceRegistration {
                name: "ssh".to_string(),
                service_type: crate::config::ServiceType::Tcp,
                bind_addr: sample_addr(),
                carrier: Carrier::Tcp,
                udp_buffer_size: 2048,
                max_udp_workers: 2,
                transparent_capabilities: None,
            },
        });
        let bytes = postcard::to_stdvec(&cmd).unwrap();
        assert!(bytes.len() <= MAX_SESSION_CMD_LEN);
        let SessionCmd::Register(back) = postcard::from_bytes::<SessionCmd>(&bytes).unwrap() else {
            panic!("expected a registration");
        };
        assert_eq!(back.service_id, ServiceId::new(3));
        assert_eq!(back.reg.name, "ssh");
        assert_eq!(back.reg.bind_addr, sample_addr());

        let cmd = SessionCmd::Deregister(ServiceId::new(0xdead_beef));
        let bytes = postcard::to_stdvec(&cmd).unwrap();
        assert!(matches!(
            postcard::from_bytes::<SessionCmd>(&bytes).unwrap(),
            SessionCmd::Deregister(id) if id == ServiceId::new(0xdead_beef)
        ));
    }

    /// Tag 0 belongs to a command no v4 build speaks, and that is what keeps
    /// the session's first-byte disambiguation working. Pin the tag range
    /// here rather than where the dispatch lives: the numbering is postcard's,
    /// so reordering the enum silently moves every command's tag.
    #[test]
    fn command_tags_stay_out_of_the_ack_frame_range() {
        let tag = |cmd: &ControlChannelCmd| postcard::to_stdvec(cmd).unwrap()[0];
        assert_eq!(tag(&ControlChannelCmd::CreateDataChannel), 0);
        assert_eq!(tag(&ControlChannelCmd::HeartBeat), 1);
        assert_eq!(
            tag(&ControlChannelCmd::CreateDataChannelFor(ServiceId::new(0))),
            2
        );
        assert_eq!(
            tag(&ControlChannelCmd::ServiceDropped(ServiceId::new(0))),
            3
        );
        assert_eq!(
            tag(&ControlChannelCmd::CreateDataChannelForStripe(
                ServiceId::new(0),
                [0; 4],
                0,
                1
            )),
            4,
            "the stripe request must keep tag 4: a new variant inserted before \
             it would move every later command's tag"
        );
        assert_eq!(
            tag(&ControlChannelCmd::ReleaseStripedGroup(
                ServiceId::new(0),
                [0; 4]
            )),
            8,
            "a new command is appended after every existing tag"
        );
    }

    /// A frame whose read is dropped between the tag and its body resumes the
    /// same frame instead of eating the tag.
    ///
    /// This is the defect `ControlFrame` exists for: the client's command loop
    /// reads inside a `tokio::select!`, so a read that has consumed the tag and
    /// then loses the race is dropped — and the next read, starting over, would
    /// take the body's first byte for a tag, after which every later frame is one
    /// byte out of phase. The test drives exactly that: the tag arrives, the read
    /// is cancelled, then the body arrives.
    #[cfg(feature = "client")]
    #[tokio::test]
    async fn a_control_command_survives_a_cancelled_read() {
        use tokio::io::AsyncWriteExt;
        let (mut tx, mut rx) = tokio::io::duplex(64);
        let service = ServiceId::new(7);
        let framed =
            postcard::to_stdvec(&ControlChannelCmd::CreateDataChannelFor(service)).unwrap();
        // The tag alone: enough to land the frame's width, not its body.
        tx.write_all(&framed[..1]).await.unwrap();

        let mut frame = ControlFrame::new();
        let cancelled = tokio::time::timeout(
            std::time::Duration::from_millis(20),
            read_control_cmd(&mut rx, &mut frame),
        )
        .await;
        assert!(cancelled.is_err(), "the body has not arrived yet");

        tx.write_all(&framed[1..]).await.unwrap();
        assert_eq!(
            read_control_cmd(&mut rx, &mut frame).await.unwrap(),
            ControlChannelCmd::CreateDataChannelFor(service),
            "the frame resumes: the tag read before the cancellation is not lost"
        );

        // And the stream is still in phase.
        let heartbeat = postcard::to_stdvec(&ControlChannelCmd::HeartBeat).unwrap();
        tx.write_all(&heartbeat).await.unwrap();
        assert_eq!(
            read_control_cmd(&mut rx, &mut frame).await.unwrap(),
            ControlChannelCmd::HeartBeat
        );
    }

    /// A peer that dribbles a frame out one byte at a time still produces it
    /// whole.
    #[cfg(feature = "client")]
    #[tokio::test]
    async fn a_control_command_arrives_one_byte_at_a_time() {
        use tokio::io::AsyncWriteExt;
        let (mut tx, mut rx) = tokio::io::duplex(64);
        let service = ServiceId::new(0x0102_0304);
        let framed = postcard::to_stdvec(&ControlChannelCmd::ServiceDropped(service)).unwrap();
        for byte in &framed {
            tx.write_all(std::slice::from_ref(byte)).await.unwrap();
        }
        let mut frame = ControlFrame::new();
        assert_eq!(
            read_control_cmd(&mut rx, &mut frame).await.unwrap(),
            ControlChannelCmd::ServiceDropped(service)
        );
    }

    #[cfg(feature = "client")]
    #[tokio::test]
    async fn read_control_cmd_dispatches_every_variant() {
        use tokio::io::duplex;

        for cmd in [
            ControlChannelCmd::CreateDataChannel,
            ControlChannelCmd::HeartBeat,
            ControlChannelCmd::CreateDataChannelFor(ServiceId::new(0xdead_beef)),
            ControlChannelCmd::ServiceDropped(ServiceId::new(0)),
            ControlChannelCmd::CreateDataChannelForStripe(
                ServiceId::new(0xdead_beef),
                [0xde, 0xad, 0xbe, 0xef],
                3,
                4,
            ),
            ControlChannelCmd::ReleaseStripedGroup(
                ServiceId::new(0xdead_beef),
                [0xde, 0xad, 0xbe, 0xef],
            ),
        ] {
            let (mut tx, mut rx) = duplex(64);
            tx.write_all(&postcard::to_stdvec(&cmd).unwrap())
                .await
                .unwrap();
            let back = read_control_cmd(&mut rx, &mut ControlFrame::new())
                .await
                .unwrap();
            assert_eq!(
                format!("{back:?}"),
                format!("{cmd:?}"),
                "read_control_cmd changed the command on the wire"
            );
        }
    }

    /// An unknown tag is a protocol error, not a silently reframed payload: a
    /// peer that does not know a v4 command must fail loudly.
    #[cfg(feature = "client")]
    #[tokio::test]
    async fn read_control_cmd_rejects_an_unknown_tag() {
        use tokio::io::duplex;

        let (mut tx, mut rx) = duplex(64);
        tx.write_all(&[0x7f]).await.unwrap();
        let err = read_control_cmd(&mut rx, &mut ControlFrame::new())
            .await
            .unwrap_err();
        assert!(format!("{err:#}").contains("Unknown control channel command tag"));
    }

    #[tokio::test]
    async fn read_hello_answers_with_the_version_it_read() {
        use tokio::io::duplex;

        for version in SUPPORTED_PROTO_VERSIONS {
            let (mut tx, mut rx) = duplex(64);
            let hello = Hello::ControlChannelHello(version, sample_digest(1));
            tx.write_all(&postcard::to_stdvec(&hello).unwrap())
                .await
                .unwrap();
            let (read, back) = read_hello(&mut rx).await.unwrap();
            assert_eq!(read, version);
            assert!(matches!(back, Hello::ControlChannelHello(v, _) if v == version));
        }
    }

    #[tokio::test]
    async fn read_hello_rejects_an_unsupported_version() {
        use tokio::io::duplex;

        for version in [
            ProtocolVersion::new(0, 0),
            PROTO_V5_0_VERSION,
            ProtocolVersion::new(5, 2),
            ProtocolVersion::new(99, 0),
        ] {
            let (mut tx, mut rx) = duplex(64);
            let hello = Hello::ControlChannelHello(version, sample_digest(1));
            tx.write_all(&postcard::to_stdvec(&hello).unwrap())
                .await
                .unwrap();
            let err = read_hello(&mut rx).await.unwrap_err();
            let msg = format!("{err:#}");
            assert!(
                msg.contains("Protocol version mismatched"),
                "unexpected error for version {version}: {msg}"
            );
        }
    }

    /// A tunnel's prologue is eight fixed bytes — the service, then the tunnel
    /// — and it round-trips as the pair the server attributes a stream by.
    ///
    /// The width is the contract: the server reads exactly this many bytes, and
    /// a field added here without a matching reader would reframe every
    /// following byte of the stream.
    #[cfg(all(feature = "client", feature = "server", feature = "multiplex"))]
    #[tokio::test]
    async fn a_tunnel_prologue_carries_the_service_and_the_tunnel() {
        use tokio::io::duplex;

        let (mut tx, mut rx) = duplex(64);
        let service = ServiceId::new(0x0BAD_F00D);
        let tunnel = TunnelId::new(0x0000_1234);
        write_tunnel_prologue(&mut tx, service, tunnel, u32::from_be_bytes([1, 2, 3, 4]))
            .await
            .unwrap();
        let (read_service, read_tunnel, group) = read_tunnel_prologue(&mut rx).await.unwrap();
        assert_eq!(read_service, service);
        assert_eq!(read_tunnel, tunnel);
        assert_eq!(read_tunnel.get(), 0x1234);
        assert_eq!(
            group,
            u32::from_be_bytes([1, 2, 3, 4]),
            "the group is what makes a channel belong to the request that asked for it"
        );
    }

    /// A lane's prologue is eight fixed bytes — the service, then the lane —
    /// and it round-trips as the pair the reader needs. The lane half is what
    /// lets two ends talk about one physical connection without agreeing on an
    /// index: a slot is one end's routing bookkeeping and is reused, a lane is
    /// the connection that actually rode a carrier.
    #[cfg(all(mh_l3_client, mh_l3_server))]
    #[tokio::test]
    async fn a_lane_prologue_carries_the_service_and_the_lane() {
        use tokio::io::duplex;

        let (mut tx, mut rx) = duplex(64);
        let service = ServiceId::new(0xDEAD_BEEF);
        let lane = LaneId::new(0x00C0_FFEE);
        write_lane_prologue(&mut tx, service, lane).await.unwrap();
        let (read_service, read_lane) = read_lane_prologue(&mut rx).await.unwrap();
        assert_eq!(read_service, service);
        assert_eq!(read_lane, lane);
        assert_eq!(read_lane.get(), 0x00C0_FFEE);
    }

    /// The prologue is exactly four raw bytes, written in big-endian order,
    /// and nothing else precedes a v4 stream's first byte.
    #[cfg(all(feature = "client", feature = "server"))]
    #[tokio::test]
    async fn stream_prologue_is_eight_raw_bytes() {
        use tokio::io::duplex;
        use tokio::time::{Duration, timeout};

        let (mut tx, mut rx) = duplex(64);
        let id = ServiceId::new(0xdead_beef);
        let group = 0x0102_0304;
        write_stream_prologue(&mut tx, id, group).await.unwrap();

        let mut raw = [0u8; 8];
        rx.read_exact(&mut raw).await.unwrap();
        assert_eq!(
            raw[..4],
            [0xde, 0xad, 0xbe, 0xef],
            "the id must be big-endian"
        );
        assert_eq!(
            raw[4..],
            [0x01, 0x02, 0x03, 0x04],
            "the group is what makes a channel belong to the request that asked for it"
        );

        // Exactly eight: a ninth byte would shift every payload that follows.
        let mut extra = [0u8; 1];
        assert!(
            timeout(Duration::from_millis(50), rx.read(&mut extra))
                .await
                .is_err(),
            "the prologue must be exactly eight bytes"
        );
    }

    /// A round trip preserves the id, which is all the data plane needs to
    /// route a stream to its service.
    #[cfg(all(feature = "client", feature = "server"))]
    #[tokio::test]
    async fn stream_prologue_round_trips() {
        use tokio::io::duplex;

        for raw in [0u32, 1, 0xdead_beef, u32::MAX] {
            let (mut tx, mut rx) = duplex(64);
            let id = ServiceId::new(raw);
            write_stream_prologue(&mut tx, id, 0).await.unwrap();
            assert_eq!(read_stream_prologue(&mut rx).await.unwrap(), (id, 0));
        }
    }

    /// The data-channel handshake: the hello is 35 bytes, and the four
    /// service bytes follow it — which is where the server reads them.
    #[cfg(all(feature = "client", feature = "server"))]
    #[tokio::test]
    async fn data_channel_carries_the_service_after_the_hello() {
        use tokio::io::duplex;

        let (mut tx, mut rx) = duplex(128);
        let nonce = sample_digest(9);
        let id = ServiceId::new(0x0102_0304);
        let hello =
            postcard::to_stdvec(&Hello::DataChannelHello(CURRENT_PROTO_VERSION, nonce)).unwrap();
        assert_eq!(hello.len(), PacketLength::new().hello);
        tx.write_all(&hello).await.unwrap();
        write_stream_prologue(&mut tx, id, 0).await.unwrap();

        let (version, back) = read_hello(&mut rx).await.unwrap();
        assert_eq!(version, CURRENT_PROTO_VERSION);
        assert!(matches!(back, Hello::DataChannelHello(_, n) if n == nonce));
        // Only now, and only after the hello, does the server read the
        // prologue: it is what names the service the channel carries.
        assert_eq!(read_stream_prologue(&mut rx).await.unwrap(), (id, 0));
    }

    /// The current hello is 35 bytes (tag, two-byte version, digest). The
    /// older dialects' one-byte version made theirs 34; the reader's three-byte
    /// prefix is what lets it refuse one without waiting for the missing byte.
    #[test]
    fn hello_width_is_fixed_for_the_current_dialect() {
        // The pre-5.1 dialects put a one-byte version in the hello. They are
        // raw bytes here because this build can no longer construct one.
        let old = [0u8, 4];
        assert_eq!(old.len() + 32, 34);
        let current = postcard::to_stdvec(&Hello::ControlChannelHello(
            CURRENT_PROTO_VERSION,
            sample_digest(2),
        ))
        .unwrap();
        assert_eq!(current.len(), 35);
        assert_eq!(PacketLength::new().hello, 35);
    }

    /// A v5.0 peer sends a 34-byte hello. The reader must refuse it after the
    /// three-byte prefix, not block waiting for the 35th byte.
    #[tokio::test]
    async fn read_hello_refuses_a_v5_0_hello_without_waiting_for_its_digest() {
        use tokio::io::duplex;

        let (mut tx, mut rx) = duplex(64);
        let mut hello = vec![0u8, 5]; // variant tag + v5.0's one-byte version
        hello.extend([0x42u8; 32]);
        tx.write_all(&hello).await.unwrap();
        let err = read_hello(&mut rx).await.unwrap_err();
        let msg = format!("{err:#}");
        assert!(
            msg.contains(&format!("Supported versions: [{CURRENT_PROTO_VERSION:?}]")),
            "{msg}"
        );
        assert!(msg.contains("got v5."), "{msg}");
    }

    #[test]
    fn data_cmd_roundtrip() {
        // StartForwardUdp
        let cmd = DataChannelCmd::StartForwardUdp;
        let bytes = postcard::to_stdvec(&cmd).unwrap();
        let back: DataChannelCmd = postcard::from_bytes(&bytes).unwrap();
        assert!(matches!(back, DataChannelCmd::StartForwardUdp));

        // StartForwardTransparent carries the frame format in one byte.
        for format in [FrameFormat::Ip, FrameFormat::Vnet] {
            let cmd = DataChannelCmd::StartForwardTransparent(format);
            let bytes = postcard::to_stdvec(&cmd).unwrap();
            assert_eq!(bytes, [2, u8::from(format == FrameFormat::Vnet)]);
            let back: DataChannelCmd = postcard::from_bytes(&bytes).unwrap();
            assert!(matches!(back, DataChannelCmd::StartForwardTransparent(f) if f == format));
        }
    }

    #[test]
    fn plain_data_cmds_keep_their_one_byte_wire_form() {
        // The plain commands' single-byte tag is the wire-compat guarantee
        // for peers that predate the striped variant: the reader dispatches
        // on the tag, so a plain command can never be mistaken for one that
        // carries a suffix.
        let udp = postcard::to_stdvec(&DataChannelCmd::StartForwardUdp).unwrap();
        assert_eq!(udp.len(), 1);
        assert_eq!(udp[0], 0);

        // The striped command is fixed 7 bytes for every group id: the
        // group id is 4 wire bytes, not a varint u32.
        for group in [0u32, 1, 0x7f, 0x80, 0xdead_beef, u32::MAX] {
            let bytes = postcard::to_stdvec(&DataChannelCmd::StartForwardStripedTcp(
                group.to_be_bytes(),
                3,
                4,
            ))
            .unwrap();
            assert_eq!(
                bytes.len(),
                7,
                "group {group:#x} changed the command length"
            );
        }
    }

    #[cfg(feature = "client")]
    #[tokio::test]
    async fn read_data_cmd_dispatches_every_variant() {
        use tokio::io::duplex;

        for cmd in [
            DataChannelCmd::StartForwardUdp,
            DataChannelCmd::StartForwardStripedTcp(0xdead_beefu32.to_be_bytes(), 3, 4),
        ] {
            let (mut tx, mut rx) = duplex(64);
            tx.write_all(&postcard::to_stdvec(&cmd).unwrap())
                .await
                .unwrap();
            let back = read_data_cmd(&mut rx).await.unwrap();
            let a = postcard::to_stdvec(&cmd).unwrap();
            let b = postcard::to_stdvec(&back).unwrap();
            assert_eq!(a, b, "read_data_cmd changed the command on the wire");
        }
    }

    #[test]
    fn udp_header_roundtrip() {
        let hdr = UdpHeader {
            from: sample_addr(),
            len: 42,
        };
        let bytes = postcard::to_stdvec(&hdr).unwrap();
        assert!(bytes.len() <= MAX_UDP_HEADER_LEN);
        let back: UdpHeader = postcard::from_bytes(&bytes).unwrap();
        assert_eq!(back.from, sample_addr());
        assert_eq!(back.len, 42);
    }

    #[tokio::test]
    async fn udp_frame_roundtrip() {
        use tokio::io::duplex;

        let (mut tx, mut rx) = duplex(64 * 1024);
        let mut scratch = BytesMut::new();

        UdpTraffic::write_frame(&mut tx, &mut scratch, sample_addr(), b"hello")
            .await
            .unwrap();

        // The whole datagram must be emitted as a single buffer: one length
        // prefix byte plus the encoded header plus the payload.
        let hdr_len = scratch[0] as usize;
        assert!(hdr_len > 0);
        assert_eq!(scratch.len(), 1 + hdr_len + b"hello".len());

        let hdr_len = rx.read_u8().await.unwrap();
        let packet = UdpTraffic::read(
            &mut rx,
            hdr_len,
            crate::common::constants::DEFAULT_UDP_BUFFER_SIZE,
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(packet.from, sample_addr());
        assert_eq!(&packet.data[..], b"hello");
    }

    #[tokio::test]
    async fn udp_oversized_packet_is_dropped_without_desync() {
        use tokio::io::duplex;

        let (mut tx, mut rx) = duplex(128 * 1024);
        let mut scratch = BytesMut::new();

        // A normal frame, then one claiming a payload above UDP_BUFFER_SIZE,
        // then another normal frame. The receiver must drop only the middle
        // one and stay in sync with the stream.
        UdpTraffic::write_frame(&mut tx, &mut scratch, sample_addr(), b"first")
            .await
            .unwrap();

        let oversized_len =
            u16::try_from(crate::common::constants::DEFAULT_UDP_BUFFER_SIZE).unwrap() + 1;
        let hdr = UdpHeader {
            from: sample_addr(),
            len: oversized_len,
        };
        let encoded = postcard::to_stdvec(&hdr).unwrap();
        tx.write_u8(u8::try_from(encoded.len()).unwrap())
            .await
            .unwrap();
        tx.write_all(&encoded).await.unwrap();
        tx.write_all(&vec![0u8; oversized_len as usize])
            .await
            .unwrap();

        UdpTraffic::write_frame(&mut tx, &mut scratch, sample_addr(), b"last")
            .await
            .unwrap();

        let hdr_len = rx.read_u8().await.unwrap();
        let first = UdpTraffic::read(
            &mut rx,
            hdr_len,
            crate::common::constants::DEFAULT_UDP_BUFFER_SIZE,
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(&first.data[..], b"first");

        let hdr_len = rx.read_u8().await.unwrap();
        assert!(
            UdpTraffic::read(
                &mut rx,
                hdr_len,
                crate::common::constants::DEFAULT_UDP_BUFFER_SIZE
            )
            .await
            .unwrap()
            .is_none()
        );

        let hdr_len = rx.read_u8().await.unwrap();
        let last = UdpTraffic::read(
            &mut rx,
            hdr_len,
            crate::common::constants::DEFAULT_UDP_BUFFER_SIZE,
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(&last.data[..], b"last");
    }

    #[tokio::test]
    async fn udp_read_slice_roundtrip_zero_alloc_path() {
        use tokio::io::duplex;

        let (mut tx, mut rx) = duplex(64 * 1024);
        let mut scratch = BytesMut::new();

        UdpTraffic::write_frame(&mut tx, &mut scratch, sample_addr(), &[7u8; 100])
            .await
            .unwrap();

        let hdr_len = rx.read_u8().await.unwrap();
        let mut payload = BytesMut::new();
        let (from, len) = UdpTraffic::read_slice(
            &mut rx,
            hdr_len,
            &mut payload,
            crate::common::constants::DEFAULT_UDP_BUFFER_SIZE,
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(from, sample_addr());
        assert_eq!(len, 100);
        assert_eq!(&payload[..len], &[7u8; 100]);
    }

    #[test]
    fn ip_frames_carry_a_bare_ipv4_packet() {
        let packet = [0x45u8; 20];
        let mut framed = 20u32.to_be_bytes().to_vec();
        framed.extend_from_slice(&packet);
        assert_eq!(
            IpTraffic::frame_at(&framed, FrameFormat::Ip).unwrap(),
            Some(20)
        );
        let mut short = 19u32.to_be_bytes().to_vec();
        short.extend_from_slice(&[0u8; 19]);
        assert!(IpTraffic::frame_at(&short, FrameFormat::Ip).is_err());
        // The vnet reader refuses a payload shorter than its header.
        let mut short_vnet = 9u32.to_be_bytes().to_vec();
        short_vnet.extend_from_slice(&[0u8; 9]);
        assert!(IpTraffic::frame_at(&short_vnet, FrameFormat::Vnet).is_err());
    }

    #[cfg(feature = "client")]
    #[tokio::test]
    async fn read_data_cmd_reads_the_transparent_format() {
        use tokio::io::duplex;

        for format in [FrameFormat::Ip, FrameFormat::Vnet] {
            let (mut tx, mut rx) = duplex(16);
            tx.write_all(
                &postcard::to_stdvec(&DataChannelCmd::StartForwardTransparent(format)).unwrap(),
            )
            .await
            .unwrap();
            let back = read_data_cmd(&mut rx).await.unwrap();
            assert!(matches!(
                back,
                DataChannelCmd::StartForwardTransparent(f) if f == format
            ));
        }
    }

    #[test]
    fn digest_is_32_bytes() {
        let d = digest(b"hello");
        assert_eq!(d.len(), HASH_WIDTH_IN_BYTES);
    }

    #[test]
    fn packet_lengths_are_stable() {
        let len = PacketLength::new();
        // The fixed-width frames, pinned to their real widths so a protocol
        // change cannot slip through as "still greater than zero". Anything
        // variable-length is tag-dispatched and must NOT appear here.
        assert_eq!(len.hello, 35);
        #[cfg(any(
            all(feature = "client", feature = "multiplex"),
            all(feature = "mhd", feature = "server")
        ))]
        assert_eq!(len.ack, 1);
    }

    /// The session command frame is the same u16-length-prefixed shape the
    /// registration uses, so an over-long command is refused before it is
    /// written rather than desynchronizing the session.
    #[cfg(all(feature = "client", feature = "server"))]
    #[tokio::test]
    async fn session_cmd_frame_roundtrip() {
        use tokio::io::duplex;

        let cmd = SessionCmd::Register(SessionRegistration {
            service_id: ServiceId::new(1),
            reg: ServiceRegistration {
                name: "a-service-with-a-long-enough-name".to_string(),
                service_type: crate::config::ServiceType::Tcp,
                bind_addr: sample_addr(),
                carrier: Carrier::Tcp,
                udp_buffer_size: 2048,
                max_udp_workers: 2,
                transparent_capabilities: None,
            },
        });
        let (mut tx, mut rx) = duplex(4096);
        write_session_cmd(&mut tx, &cmd).await.unwrap();
        let back = read_session_cmd(&mut rx).await.unwrap();
        assert_eq!(format!("{back:?}"), format!("{cmd:?}"));

        // A length prefix beyond the cap is refused without reading the body.
        let (mut tx, mut rx) = duplex(64);
        let over_cap = u16::try_from(MAX_SESSION_CMD_LEN).unwrap() + 1;
        tx.write_u16(over_cap).await.unwrap();
        let err = read_session_cmd(&mut rx).await.unwrap_err();
        assert!(format!("{err:#}").contains("too large"));
    }

    /// A lane-drain ask and its answer round-trip, and the answer is exactly
    /// the width the reader assumes.
    ///
    /// The width matters more than usual here: the client's reader decides how
    /// many bytes to consume from the tag alone, so a drain answer that grew a
    /// field would silently reframe the *next* command on the session.
    #[tokio::test]
    async fn a_lane_drain_ask_and_its_answer_roundtrip() {
        use tokio::io::duplex;

        let (mut tx, mut rx) = duplex(4096);
        write_session_cmd(
            &mut tx,
            &SessionCmd::DrainLane(ServiceId::new(7), [1, 2, 3, 4]),
        )
        .await
        .unwrap();
        let back = read_session_cmd(&mut rx).await.unwrap();
        assert!(matches!(
            back,
            SessionCmd::DrainLane(id, lane) if id == ServiceId::new(7) && lane == [1, 2, 3, 4]
        ));
        write_session_cmd(
            &mut tx,
            &SessionCmd::CancelDrain(ServiceId::new(7), [1, 2, 3, 4]),
        )
        .await
        .unwrap();
        let back = read_session_cmd(&mut rx).await.unwrap();
        assert!(matches!(back, SessionCmd::CancelDrain(..)));

        // A refused channel names the group the server asked for, so the pairing
        // waiting on it can fail that attempt at once (§4.460).
        write_session_cmd(
            &mut tx,
            &SessionCmd::ChannelRefused(ServiceId::new(9), [0xde, 0xad, 0xbe, 0xef]),
        )
        .await
        .unwrap();
        let back = read_session_cmd(&mut rx).await.unwrap();
        assert!(matches!(
            back,
            SessionCmd::ChannelRefused(id, group)
                if id == ServiceId::new(9) && group == [0xde, 0xad, 0xbe, 0xef]
        ));

        // A refused move is its own variant, appended after `ChannelRefused`
        // without shifting any earlier variant's postcard tag.
        let encoded =
            postcard::to_stdvec(&SessionCmd::MoveDeclined(ServiceId::new(1), [0; 4])).unwrap();
        assert_eq!(
            encoded[0], 5,
            "MoveDeclined sits after ChannelRefused (tag 4)"
        );
        write_session_cmd(
            &mut tx,
            &SessionCmd::MoveDeclined(ServiceId::new(11), [0xca, 0xfe, 0xba, 0xbe]),
        )
        .await
        .unwrap();
        let back = read_session_cmd(&mut rx).await.unwrap();
        assert!(matches!(
            back,
            SessionCmd::MoveDeclined(id, group)
                if id == ServiceId::new(11) && group == [0xca, 0xfe, 0xba, 0xbe]
        ));
        // The answer: tag 6, then service, lane and state — 9 bytes, whatever
        // the values are (the state is one byte, not a varint).
        let (mut tx, mut rx) = duplex(64);
        tx.write_all(&[
            6, 0, 0, 0, 7, // service 7
            1, 2, 3, 4, // lane
            1, // ready
        ])
        .await
        .unwrap();
        let back = read_control_cmd(&mut rx, &mut ControlFrame::new())
            .await
            .unwrap();
        assert!(matches!(
            back,
            ControlChannelCmd::LaneDrainAck(id, lane, state)
                if id == ServiceId::new(7) && lane == [1, 2, 3, 4] && state == 1
        ));

        // And a following command still lands on its own tag: the answer's
        // length is what makes that true.
        let (mut tx, mut rx) = duplex(64);
        tx.write_all(&[6, 0, 0, 0, 7, 1, 2, 3, 4, 0, 1])
            .await
            .unwrap();
        let first = read_control_cmd(&mut rx, &mut ControlFrame::new())
            .await
            .unwrap();
        assert!(matches!(first, ControlChannelCmd::LaneDrainAck(..)));
        let second = read_control_cmd(&mut rx, &mut ControlFrame::new())
            .await
            .unwrap();
        assert!(matches!(second, ControlChannelCmd::HeartBeat));
    }

    /// The transparent data channel's framing: `[u16 length][vnet frame]`, and
    /// the frame comes back byte for byte -- header included, which is the
    /// whole point of this service type.
    #[cfg(all(feature = "client", feature = "server"))]
    #[tokio::test]
    async fn ip_frame_roundtrip_preserves_the_packet() {
        use tokio::io::duplex;

        // A minimal but well-formed IPv4 header (20 bytes) plus payload.
        let mut packet = vec![
            0x45, 0x00, 0x00, 0x28, 0, 0, 0, 0, 64, 17, 0, 0, 10, 0, 0, 2,
        ];
        packet.extend_from_slice(&[10, 0, 0, 1]);
        packet.extend_from_slice(b"payload");
        // The frame is the whole device unit: virtio-net header first.
        let mut frame = vec![0u8; VNET_HDR_LEN];
        frame.extend_from_slice(&packet);

        let (mut tx, mut rx) = duplex(4096);
        // A batch of one here; the writer hands over whole batches.
        let mut batch = BytesMut::new();
        IpTraffic::encode_into(&mut batch, &frame).unwrap();
        tx.write_all(&batch).await.unwrap();

        let mut frames = IpFrames::new(&mut rx, FrameFormat::Vnet);
        let got = frames.next().await.unwrap();
        assert_eq!(got, &frame[..], "the frame must survive verbatim");
        // And the packet is still readable past the header.
        assert_eq!(&got[VNET_HDR_LEN..], &packet[..]);
    }

    /// A zero-length prefix is a corrupt stream, not an empty packet, and the
    /// reader names it; an over-limit frame is refused by the writer before
    /// anything reaches the channel. (The length ceiling itself is `u32` now —
    /// the device's ~66 KiB super-frames have to fit — so the oversized case
    /// is the writer's refusal, not the reader's.)
    #[cfg(all(feature = "client", feature = "server"))]
    #[tokio::test]
    async fn ip_frame_rejects_empty_and_oversized() {
        use tokio::io::duplex;

        let (mut tx, mut rx) = duplex(64);
        tx.write_u32(0).await.unwrap();
        let mut frames = IpFrames::new(&mut rx, FrameFormat::Vnet);
        let err = frames.next().await.unwrap_err();
        assert!(format!("{err:#}").contains("Empty IP frame"));

        // A frame the writer cannot name (past the u32 prefix) is refused by
        // the length guard before anything is allocated or reaches the
        // channel. The guard is exercised directly: constructing a 4 GiB
        // frame just to prove the comparison would make the test OOM-prone.
        #[cfg(target_pointer_width = "64")]
        {
            let err = IpTraffic::frame_len(u32::MAX as usize + 1).unwrap_err();
            assert!(format!("{err:#}").contains("exceeds the wire format limit"));
        }
    }

    /// A truncated frame (the writer died mid-packet) surfaces as an error, so
    /// the channel is torn down instead of injecting half a packet.
    #[cfg(all(feature = "client", feature = "server"))]
    #[tokio::test]
    async fn ip_frame_rejects_a_truncated_packet() {
        use tokio::io::duplex;

        let (mut tx, mut rx) = duplex(4096);
        tx.write_u16(20).await.unwrap();
        tx.write_all(&[0x45; 8]).await.unwrap();
        drop(tx);

        let mut frames = IpFrames::new(&mut rx, FrameFormat::Vnet);
        let err = frames.next().await.unwrap_err();
        assert!(
            format!("{err:#}").contains("ended mid-frame"),
            "a half frame must be named as one, got: {err:#}"
        );
    }

    /// A run of frames written together is read back as those frames, one at a
    /// time: batching changes how many syscalls move them, not the format.
    #[cfg(all(feature = "client", feature = "server"))]
    #[tokio::test]
    async fn a_run_of_frames_reads_back_frame_by_frame() {
        use tokio::io::AsyncWriteExt;

        // Frames as the device hands them over: vnet header first.
        let frames_in: Vec<Vec<u8>> = (0..3)
            .map(|i| {
                let mut f = vec![0u8; VNET_HDR_LEN];
                f.extend_from_slice(&vec![0x45; 20 + i * 100]);
                f
            })
            .collect();
        let mut batch = BytesMut::new();
        for frame in &frames_in {
            IpTraffic::encode_into(&mut batch, frame).unwrap();
        }

        let (mut tx, mut rx) = tokio::io::duplex(4096);
        tx.write_all(&batch).await.unwrap();
        drop(tx);

        let mut frames = IpFrames::new(&mut rx, FrameFormat::Vnet);
        for expected in &frames_in {
            assert_eq!(frames.next().await.unwrap(), &expected[..]);
        }
        assert!(
            frames.next().await.is_err(),
            "the run ended, so the next read is the end of the stream"
        );
    }
}
