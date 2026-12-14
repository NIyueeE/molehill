pub mod constants;
pub mod helper;
/// The owned-write boundary, used by both transports that need to hand their
/// writer across a channel: `noise`'s record stream, and the multiplex
/// carrier stream (`mhd`'s is a mux tunnel over UDP, so `mhd` implies it).
/// The gate is exactly those two — the old `server` gate was a leftover from
/// where it was first introduced and broke `client,mhd`, and leaving
/// `multiplex` out broke every build that multiplexes without `noise`.
#[cfg(any(feature = "noise", feature = "multiplex"))]
pub mod owned_write;
