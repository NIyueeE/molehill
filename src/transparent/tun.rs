//! The TUN device: creating or attaching to the interface, and reading/writing
//! whole frames.
//!
//! The daemon never creates routes. On Linux it creates a missing persistent
//! TUN and otherwise attaches to the operator's device; on macOS and Windows
//! the device is created by the daemon because those platforms have no
//! persistent operator-created equivalent. The operator owns the routes and
//! forwarding rules around it.
//!
//! The device layer is `tun-rs`, which gives one interface across Linux,
//! macOS and Windows and keeps the platform's unsafe syscalls in the
//! dependency rather than in this crate. The local frame shape is reported as
//! a [`FrameFormat`](crate::protocol::FrameFormat): a Linux device with
//! `IFF_VNET_HDR`/segmentation offload produces vnet frames (the 10-byte
//! virtio-net header plus packet or GSO super-frame); macOS, Windows and a
//! Linux device without offload produce bare IPv4 or IPv6 packets.
//!
//! The daemon never checksums, segments or routes anything at this layer: a
//! frame is read and written whole. The one exception is the wire-format
//! conversion in [`frame`](super::frame), which lives above this module.

use std::io;
#[cfg(mh_macos)]
use std::net::IpAddr;

use anyhow::{Context, Result, bail};
use tun_rs::{AsyncDevice, DeviceBuilder};

use crate::protocol::FrameFormat;

/// The largest frame a TUN read is willing to see: the virtio-net header plus
/// a GSO super-frame. The ceiling is the kernel's own ~64 KiB budget, with
/// slack for growth.
pub use crate::transparent::frame::MAX_FRAME as MAX_PACKET;

/// The most device frames one drain may visit before returning to the async
/// loop. A continuously busy device otherwise keeps `try_recv` spinning without
/// yielding the worker, and every interactive flow sharing the device waits
/// behind the bulk reader.
pub const DRAIN_BATCH: usize = 32;

/// One attached TUN interface.
pub struct Tun {
    device: AsyncDevice,
    format: FrameFormat,
    name: String,
}

impl Tun {
    /// Attach to (or, on macOS/Windows, create) the interface `name`.
    ///
    /// Linux expects the interface to exist: `net::prepare_device` creates a
    /// missing one before this constructor. macOS accepts `"auto"` (a free
    /// `utunN`) or an explicit `utunN`; Windows uses the adapter `name`.
    pub fn attach(name: &str) -> Result<Self> {
        let (device, format) = build(name)?;
        let actual = device
            .name()
            .with_context(|| format!("Failed to read the name of TUN device {name}"))?;
        Ok(Self {
            device,
            format,
            name: actual,
        })
    }

    /// The local frame shape this device produces and consumes.
    pub fn format(&self) -> FrameFormat {
        self.format
    }

    /// The actual interface name, which can differ from the configured one on
    /// macOS (`auto` resolves to a free `utunN`).
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Wait until at least one frame is ready, then hand **every** frame the
    /// device has to `visit`, up to [`DRAIN_BATCH`], and return once it runs dry
    /// or reaches that bound.
    ///
    /// This is the batching window. It ends the moment the device has nothing
    /// left to give, so a batch never waits on a timer and an idle path is
    /// handed over (and written) as promptly as a single-packet read would
    /// have been: what changes is how many packets share one hand-over, not
    /// when the first of them moves. The bound is what keeps a continuously
    /// busy device from holding the worker indefinitely.
    pub async fn drain(&self, buf: &mut [u8], visit: &mut impl FnMut(&[u8])) -> io::Result<()> {
        self.device.readable().await?;
        let mut frames = 0;
        loop {
            match self.device.try_recv(buf) {
                Ok(read) => {
                    visit(&buf[..read]);
                    frames += 1;
                    if frames >= DRAIN_BATCH {
                        return Ok(());
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(()),
                Err(e) => return Err(e),
            }
        }
    }

    /// Write one frame: the caller supplies the **whole** frame in this
    /// device's own [`format`](Self::format).
    ///
    /// A short write would split a frame, so it is an error rather than
    /// something to retry.
    pub async fn write_packet(&self, frame: &[u8]) -> io::Result<()> {
        loop {
            match self.device.send(frame).await {
                Ok(written) if written == frame.len() => return Ok(()),
                Ok(_) => {
                    return Err(io::Error::new(
                        io::ErrorKind::WriteZero,
                        format!(
                            "the TUN device accepted part of a {}-byte frame; a frame cannot \
                             be written in pieces",
                            frame.len()
                        ),
                    ));
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(e) => return Err(e),
            }
        }
    }

    /// Assign a claimed IPv4 or IPv6 address to the daemon-created device.
    ///
    /// Only macOS needs this: its utun exists only while the process holds it,
    /// so the address cannot be prepared before the device exists. The Linux
    /// client assigns a missing claim address in
    /// [`crate::transparent::net::claim_client`]; Windows servers route the
    /// claim rather than owning it. Re-adding an address already present is
    /// not an error, which makes a config reload idempotent.
    #[cfg(mh_macos)]
    pub fn ensure_claimed(&self, ip: IpAddr) -> Result<()> {
        let result = match ip {
            IpAddr::V4(ip) => self
                .device
                .add_address_v4(ip, 32)
                .map(|()| format!("{ip}/32")),
            IpAddr::V6(ip) => self
                .device
                .add_address_v6(ip, 128)
                .map(|()| format!("{ip}/128")),
        };
        match result {
            Ok(_) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(()),
            Err(e) => Err(e).with_context(|| format!("Failed to assign {ip} to {}", self.name)),
        }
    }
}

/// The device name this platform can create.
///
/// One rule for two callers: [`crate::config::Config::from_str`] runs it when
/// the configuration loads, so a name the host can never create is refused
/// with the key named, and [`build`] runs it again before touching the device,
/// so a name that arrived another way cannot reach the kernel. Keeping it one
/// function is what keeps the two answers the same.
pub(crate) fn validate_device_name(name: &str) -> Result<()> {
    #[cfg(mh_linux)]
    {
        if name.is_empty() || name.len() >= libc::IFNAMSIZ {
            bail!(
                "TUN interface name {name:?} must be 1 to {} bytes",
                libc::IFNAMSIZ - 1
            );
        }
        if name.as_bytes().contains(&0) {
            bail!("TUN interface name {name:?} contains a NUL byte");
        }
    }
    #[cfg(mh_macos)]
    {
        if !(name == "auto"
            || name.starts_with("utun") && name[4..].bytes().all(|b| b.is_ascii_digit()))
        {
            bail!(
                "TUN interface name {name:?} is not valid on macOS: use `tun = \"auto\"` or an \
                 explicit `utunN` (for example `utun7`); macOS creates the device when the daemon \
                 starts"
            );
        }
    }
    #[cfg(mh_windows)]
    {
        if name.is_empty() {
            bail!("TUN adapter name must not be empty");
        }
    }
    // A platform without a transparent data path has no name rule; the device
    // creation below refuses the run anyway.
    #[cfg(not(any(mh_linux, mh_macos, mh_windows)))]
    {
        let _ = name;
    }
    Ok(())
}

/// The host prerequisites a transparent path depends on, in one wording.
///
/// Shared by the device attach ([build]) and the daemon's device-creation step
/// ([`crate::transparent::net`]): both can be refused by the same missing
/// capability, and the operator should read the same sentence either way.
#[cfg(mh_linux)]
pub(crate) const TUN_PREREQUISITES: &str = "A transparent service needs the tun module (`modprobe tun`) and CAP_NET_ADMIN in the process's capability set";

/// Whether a host command's stderr is the privilege refusal rather than another
/// failure: `ip tuntap add` prints `ioctl(TUNSETIFF): Operation not permitted`,
/// and a TUN open reports `Permission denied`.
#[cfg(mh_linux)]
fn permission_denied_in(stderr: &str) -> bool {
    stderr.contains("Operation not permitted") || stderr.contains("Permission denied")
}

/// What a failed device step reports to the operator.
///
/// `ip`'s raw `ioctl(TUNSETIFF): Operation not permitted` names nothing the
/// operator can act on, so for a privilege refusal this returns the one hint
/// that does and keeps the raw step and stderr at `DEBUG`; every other failure
/// keeps its own details.
#[cfg(mh_linux)]
pub(crate) fn tun_step_failure(step: &str, stderr: &str) -> String {
    let detail = stderr.trim();
    if permission_denied_in(detail) {
        tracing::debug!(step, detail, "TUN host step refused");
        TUN_PREREQUISITES.to_owned()
    } else if detail.is_empty() {
        format!("Host step failed: {step}")
    } else {
        format!("Host step failed: {step}\n{detail}")
    }
}

#[cfg(mh_linux)]
fn build(name: &str) -> Result<(AsyncDevice, FrameFormat)> {
    validate_device_name(name)?;

    match DeviceBuilder::new().name(name).offload(true).build_async() {
        Ok(device) => Ok((device, FrameFormat::Vnet)),
        Err(offload_error) => {
            // A missing capability is not an offload question: both attempts fail
            // the same way, and the offload-unavailable INFO line would name the
            // wrong cause. Go straight to the prerequisite hint.
            if offload_error.kind() == std::io::ErrorKind::PermissionDenied {
                return Err(offload_error).with_context(|| {
                    format!("Failed to attach to TUN interface {name}. {TUN_PREREQUISITES}")
                });
            }
            // A kernel without TUNSETOFFLOAD support (or a TUN that refuses the
            // declaration) still carries packets; it just hands over MTU-sized
            // reads. Fall back to plain IP rather than making L3 unavailable.
            tracing::info!(
                tun = name,
                "TUN offload unavailable ({offload_error}); using plain IP frames"
            );
            let device = DeviceBuilder::new()
                .name(name)
                .offload(false)
                .build_async()
                .with_context(|| {
                    format!("Failed to attach to TUN interface {name}. {TUN_PREREQUISITES}")
                })?;
            Ok((device, FrameFormat::Ip))
        }
    }
}

#[cfg(mh_macos)]
fn build(name: &str) -> Result<(AsyncDevice, FrameFormat)> {
    validate_device_name(name)?;
    let candidates: Vec<String> = if name == "auto" {
        (0..16).map(|i| format!("utun{i}")).collect()
    } else {
        vec![name.to_owned()]
    };

    let mut last = None;
    for candidate in candidates {
        match DeviceBuilder::new()
            .name(&candidate)
            .associate_route(false)
            .build_async()
        {
            Ok(device) => return Ok((device, FrameFormat::Ip)),
            Err(e) => last = Some((candidate, e)),
        }
    }
    let (candidate, error) = last.expect("macOS candidate list is never empty");
    Err(error).with_context(|| {
        format!(
            "Failed to create a utun device (tried through {candidate}). macOS needs root \
             privileges for a utun device; choose another explicit `utunN` if the names are busy"
        )
    })
}

#[cfg(mh_windows)]
fn build(name: &str) -> Result<(AsyncDevice, FrameFormat)> {
    validate_device_name(name)?;
    let device = DeviceBuilder::new()
        .name(name)
        .build_async()
        .with_context(|| {
            format!(
                "Failed to create the Wintun adapter {name:?}. A transparent server on Windows \
                 needs Administrator privileges and `wintun.dll` next to the binary (or on PATH)"
            )
        })?;
    Ok((device, FrameFormat::Ip))
}

#[cfg(not(any(mh_linux, mh_macos, mh_windows)))]
fn build(_name: &str) -> Result<(AsyncDevice, FrameFormat)> {
    bail!("the transparent data path is not supported on this platform")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_vnet_ceiling_covers_the_kernel_budget() {
        const { assert!(MAX_PACKET >= crate::protocol::VNET_HDR_LEN + 65_550) };
    }

    /// Missing `CAP_NET_ADMIN` surfaces as a raw `ioctl(TUNSETIFF): Operation not
    /// permitted`; the operator gets the one hint that names what to add, and
    /// the raw detail stays at DEBUG. Any other step failure keeps its details.
    #[cfg(mh_linux)]
    #[test]
    fn a_permission_refusal_maps_to_the_capability_hint() {
        let message = tun_step_failure(
            "ip tuntap add dev molehill0 mode tun",
            "ioctl(TUNSETIFF): Operation not permitted\n",
        );
        assert_eq!(message, TUN_PREREQUISITES);
        assert!(message.contains("CAP_NET_ADMIN"), "{message}");
        assert!(message.contains("modprobe tun"), "{message}");

        let other = tun_step_failure(
            "ip tuntap add dev molehill0 mode tun",
            "RTNETLINK answers: File exists",
        );
        assert!(other.contains("Host step failed"), "{other}");
        assert!(other.contains("File exists"), "{other}");
    }
}
