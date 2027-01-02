//! Which carrier the data plane uses — and the fallback that decides it.
//!
//! The data plane's carrier is **not a key**. Which of the two ways to reach the
//! server works is a property of the network between the two ends, and an
//! operator cannot know it from a config file: UDP may be blocked, rate-limited,
//! mangled by a middlebox, or perfectly fine and about to change. So the client
//! tries **mhd** — the carrier that carries more on a lossy, long-haul or shaped
//! path, and the one the product's data plane is built around — and falls back
//! to **TCP**, which rides the control channel's own wire stack, when a session
//! cannot be established at all.
//!
//! The fallback is deliberately small and stateful in exactly one place:
//!
//! - an attempt is **bounded** ([`MHD_ATTEMPT_BUDGET`]): a blocked UDP path must
//!   cost a startup delay, not a hung service;
//! - a fallback is **remembered for the endpoint** ([`MHD_RETRY_COOLDOWN`]), so
//!   every later channel of that endpoint goes straight to TCP instead of paying
//!   the timeout again — and it is **re-probed** when the cooldown elapses,
//!   because a path that was blocked at 09:00 may not be at 09:05;
//! - it is **one line, once** (`INFO`, then `DEBUG`): a fallback is a fact about
//!   a network, worth telling the operator, and not worth repeating per channel.
//!
//! A build without the `mhd` feature has one carrier, TCP, and no attempt to
//! make: the same code path answers "no" to `try_mhd` and everything else is
//! unchanged, which is what keeps the feature gate from being a second data
//! plane.

use std::sync::atomic::{AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::logging::RepeatNotice;

/// The data-plane carrier: the physical way a tunnel or a lane reaches the peer.
///
/// Part of a pool's key: two carriers cannot share a physical tunnel, so a
/// `(session, carrier)` pool is really one pool per carrier of that session.
/// A lane names the same value in its slot, which is how the client's carrier
/// policy compares what a lane actually rides.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Carrier {
    /// A connection over the control transport's TCP stack.
    Tcp,
    /// An mhd-over-UDP session (`mhd` feature).
    Mhd,
}

impl Carrier {
    /// The carrier's name, as configuration and telemetry write it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Tcp => "tcp",
            Self::Mhd => "mhd",
        }
    }
}

/// How long one mhd session gets to come up before its path is judged unable to
/// carry the carrier.
///
/// A working path completes mhd's handshake in a couple of round trips, so this
/// is generous even for a satellite link; a path that has not answered in this
/// long is one where UDP is going nowhere, and the cost of being wrong is a
/// bounded delay on the endpoint's first channel rather than a stuck service.
#[cfg(feature = "multiplex")]
pub const MHD_ATTEMPT_BUDGET: Duration = Duration::from_secs(2);

/// How long a client stays on the fallback before offering mhd another chance.
///
/// Long enough that a blocked path is not re-timed-out on every channel, short
/// enough that a network which starts passing UDP again is picked up without a
/// restart. The re-probe costs one bounded attempt, on the first channel or
/// pool established after the cooldown.
#[cfg(feature = "multiplex")]
pub const MHD_RETRY_COOLDOWN: Duration = Duration::from_secs(60);

/// How long one carrier is held after a **deliberate** switch.
///
/// A switch is not a fallback: the carrier in use works, it just carries less.
/// Acting on that costs a drained lane (or a handed-over tunnel), a fresh
/// handshake and a reset of the transport's own estimates, so a decision made
/// twice in a row is worse than a stable one — the cooldown is what makes the
/// decision rate-limited rather than a reaction to one bad second.
pub const SWITCH_COOLDOWN: Duration = Duration::from_secs(120);

/// The last carrier decision for one endpoint: what was chosen, why, and when.
#[derive(Debug, Clone)]
struct Decision {
    /// The reason the last decision was taken: the initial choice, an mhd
    /// failure that fell back to TCP, the evidence behind a deliberate switch,
    /// or mhd coming back.
    reason: String,
    /// When it was taken, on the monotonic clock. The status answer reports the
    /// age rather than a wall-clock time, whose value could step.
    at: Instant,
}

/// One endpoint's carrier decision, as the status API states it.
#[derive(Debug, Clone)]
pub struct CarrierDecision {
    /// The data endpoint the decision is for.
    pub endpoint: String,
    /// The carrier chosen now.
    pub carrier: Carrier,
    /// The configured preference the choice was made under; `None` is `auto`.
    pub preference: Option<Carrier>,
    /// Why the last decision was taken.
    pub reason: String,
    /// How long ago the last decision was taken.
    pub since: Duration,
    /// Time left before this decision may change: the mhd re-probe after a
    /// fallback, or the end of a switch's hold.
    pub reconsider_in: Option<Duration>,
}

/// One data endpoint's carrier decision, shared by every channel that dials it.
///
/// The scope is the endpoint because the network path is: two services of one
/// client dialing the same address share the decision (and the one timeout it
/// costs), while a service with its own `remote_addr` — possibly a different
/// server behind a different middlebox — makes its own.
#[derive(Debug)]
pub struct CarrierChoice {
    /// The endpoint, for the one line a fallback prints.
    endpoint: String,
    /// `0` = mhd, `1` = TCP (see [`Carrier`]'s order).
    chosen: AtomicU8,
    /// When mhd may be tried again, in milliseconds since the Unix epoch;
    /// `0` means now.
    retry_at_ms: AtomicU64,
    /// When the *other* carrier may be deliberately preferred, in milliseconds
    /// since the Unix epoch; `0` means now. Separate from `retry_at_ms`: a
    /// fallback and a quality switch are different decisions about the same
    /// endpoint and must not spend each other's permission.
    switch_allowed_at_ms: AtomicU64,
    /// The endpoint's fallback notice: the first fallback at `INFO`, the rest at
    /// `DEBUG`.
    fallback_notice: RepeatNotice,
    /// The endpoint's switch notice: the first deliberate switch at `INFO`, the
    /// rest at `DEBUG`.
    ///
    /// Its own, not the fallback's: a fallback and a switch are different news
    /// about the same endpoint, and sharing one notice made whichever came
    /// second a `DEBUG` line — which is how a release run's `udp_blocked@tunnel`
    /// fallback went unrecorded after an earlier quality switch had used the
    /// notice up.
    switch_notice: RepeatNotice,
    /// How many times this endpoint's carrier has moved, by either path.
    ///
    /// A claim reads it to tell a **cold start** — nothing has moved yet, and a
    /// lane that fails to dial is racing a pool that is still being built — from a
    /// **recovery**, where the endpoint has already survived a move and a lane that
    /// fails to dial is a carrier that is not there (`HANDOFF.md` §4 I). History,
    /// not a clock: the recovery is measured within seconds of the block lifting.
    switches: AtomicU32,
    /// A server profile's carrier preference. `Some(Tcp)` keeps this endpoint
    /// off the datagram carrier for the session's life; `Some(Mhd)` starts
    /// there and still falls back; `None` is the measured `auto` policy.
    preference: Option<Carrier>,
    /// The last decision and its reason, for the status API. Written on every
    /// carrier decision — the initial choice, a fallback, a deliberate switch,
    /// or mhd coming back — so a reader gets the event that put the endpoint
    /// where it is.
    decision: Mutex<Decision>,
}

/// Milliseconds since the Unix epoch, saturating at `u64::MAX`.
///
/// A wall clock is the right source here and a monotonic one is not: the value
/// is compared against itself minutes later, and a clock step only moves the
/// retry, while a monotonic source would have to be anchored somewhere shared.
fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

impl CarrierChoice {
    /// A choice for one endpoint, starting at the first carrier to try.
    #[cfg(test)]
    #[must_use]
    pub fn new(endpoint: impl Into<String>) -> Arc<Self> {
        Self::with_preference(endpoint, crate::config::CarrierPreference::Auto)
    }

    /// A choice for one endpoint with a deployment preference.
    #[must_use]
    pub fn with_preference(
        endpoint: impl Into<String>,
        preference: crate::config::CarrierPreference,
    ) -> Arc<Self> {
        use crate::config::CarrierPreference;
        let preference = match preference {
            CarrierPreference::Auto => None,
            CarrierPreference::Mhd => Some(Carrier::Mhd),
            CarrierPreference::Tcp => Some(Carrier::Tcp),
        };
        let forced = forced_carrier();
        let chosen = if let Some(forced) = forced {
            forced
        } else if preference == Some(Carrier::Tcp) {
            Carrier::Tcp
        } else {
            first_carrier()
        };
        let reason = if let Some(forced) = forced {
            format!("MOLEHILL_DATA_CARRIER={}", forced.as_str())
        } else if let Some(pinned) = preference {
            format!("carrier preference: {}", pinned.as_str())
        } else if chosen == Carrier::Mhd {
            "auto: mhd first".to_owned()
        } else {
            "auto: tcp".to_owned()
        };
        Arc::new(Self {
            endpoint: endpoint.into(),
            chosen: AtomicU8::new(chosen as u8),
            retry_at_ms: AtomicU64::new(0),
            switch_allowed_at_ms: AtomicU64::new(0),
            fallback_notice: RepeatNotice::new(),
            switch_notice: RepeatNotice::new(),
            switches: AtomicU32::new(0),
            preference,
            decision: Mutex::new(Decision {
                reason,
                at: Instant::now(),
            }),
        })
    }

    /// Whether a channel dialing now should try mhd.
    ///
    /// `false` means "go straight to TCP": either this build has no mhd, or the
    /// endpoint has fallen back and its cooldown has not elapsed. An elapsed
    /// cooldown offers mhd again — that is the re-probe — while
    /// [`Self::carrier`] keeps reporting TCP until a session actually comes up.
    /// May a channel that dials now use the carrier this endpoint chose?
    ///
    /// One name for the question, so a caller outside the `multiplex` feature set can
    /// ask it too (`HANDOFF.md` §4 I).
    #[must_use]
    pub fn usable(&self) -> bool {
        #[cfg(feature = "multiplex")]
        {
            self.try_mhd()
        }
        #[cfg(not(feature = "multiplex"))]
        {
            true
        }
    }

    #[cfg(feature = "multiplex")]
    #[must_use]
    pub fn try_mhd(&self) -> bool {
        if let Some(forced) = forced_carrier() {
            return forced == Carrier::Mhd;
        }
        if self.preference == Some(Carrier::Tcp) {
            return false;
        }
        let now = now_ms();
        cfg!(feature = "mhd")
            && (self.chosen.load(Ordering::Relaxed) == Carrier::Mhd as u8
                || (now >= self.retry_at_ms.load(Ordering::Relaxed)
                    && now >= self.switch_allowed_at_ms.load(Ordering::Relaxed)))
    }

    /// Which carrier a pool repair or replacement tunnel should dial now.
    ///
    /// Unlike [`Self::carrier`] (what the endpoint is on now), this offers mhd
    /// once the fallback cooldown has elapsed — so a pool that fell back does
    /// not stay on TCP forever for want of a fresh pool or an L3 lane. A failed
    /// re-probe runs through the pool dialer's own `on_mhd_failure` and starts
    /// the cooldown again.
    #[cfg(feature = "multiplex")]
    #[must_use]
    pub fn dial_preference(&self) -> Carrier {
        if self.try_mhd() {
            Carrier::Mhd
        } else {
            Carrier::Tcp
        }
    }

    /// Whether this endpoint's profile permits the datagram carrier at all.
    ///
    /// `carrier = "tcp"` is an operator's answer for this server, not a
    /// starting point the class policy may override: `auto` and `mhd` both
    /// permit mhd, while a forced `MOLEHILL_DATA_CARRIER` still wins over
    /// what this says.
    #[must_use]
    pub fn permits_mhd(&self) -> bool {
        self.preference != Some(Carrier::Tcp)
    }

    /// The carrier in use right now, for keys and telemetry.
    #[must_use]
    pub fn carrier(&self) -> Carrier {
        if self.chosen.load(Ordering::Relaxed) == Carrier::Mhd as u8 {
            Carrier::Mhd
        } else {
            Carrier::Tcp
        }
    }

    /// How many times this endpoint's carrier has moved, by either path.
    ///
    /// Zero means "this endpoint has never had to move", which is what a claim
    /// reads to keep a cold start from being mistaken for a broken carrier.
    #[must_use]
    pub fn switches(&self) -> u32 {
        self.switches.load(Ordering::Relaxed)
    }

    /// The last carrier decision for this endpoint: the carrier chosen, the
    /// preference behind it, why and when the last decision was taken, and
    /// when the decision may next change.
    #[must_use]
    pub fn decision(&self) -> CarrierDecision {
        let (reason, at) = {
            let last = self
                .decision
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            (last.reason.clone(), last.at)
        };
        let now = now_ms();
        let reconsider_in = [
            self.retry_at_ms.load(Ordering::Relaxed),
            self.switch_allowed_at_ms.load(Ordering::Relaxed),
        ]
        .into_iter()
        .filter(|at| *at > now)
        .min()
        .map(|at| Duration::from_millis(at - now));
        CarrierDecision {
            endpoint: self.endpoint.clone(),
            carrier: self.carrier(),
            preference: self.preference,
            reason,
            since: Instant::now().saturating_duration_since(at),
            reconsider_in,
        }
    }

    /// Record a decision's reason and time for the status API.
    fn record_decision(&self, reason: &str) {
        let mut last = self
            .decision
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        reason.clone_into(&mut last.reason);
        last.at = Instant::now();
    }

    /// mhd could not be established. Answers whether the caller should fall
    /// back to TCP (and records the fallback when it should): a **forced** mhd
    /// carrier does not fall back, because the run asked for mhd and a failure
    /// is its answer.
    #[cfg(feature = "multiplex")]
    pub fn on_mhd_failure(&self, why: &str) -> bool {
        if forced_carrier() == Some(Carrier::Mhd) {
            return false;
        }
        self.fell_back(why);
        true
    }

    /// Use TCP for this endpoint until the cooldown elapses, and say so once.
    #[cfg(feature = "multiplex")]
    fn fell_back(&self, why: &str) {
        self.chosen.store(Carrier::Tcp as u8, Ordering::Relaxed);
        self.switches.fetch_add(1, Ordering::Relaxed);
        let until = now_ms()
            .saturating_add(u64::try_from(MHD_RETRY_COOLDOWN.as_millis()).unwrap_or(u64::MAX));
        self.retry_at_ms.store(until, Ordering::Relaxed);
        self.record_decision(why);
        let endpoint = &self.endpoint;
        self.fallback_notice.report(
            || {
                tracing::info!(
                    "mhd could not be established to {endpoint} ({why}); using TCP for it and \
                     retrying mhd in {MHD_RETRY_COOLDOWN:?}. Further fallbacks for this endpoint \
                     are logged at debug level."
                );
            },
            || {
                tracing::debug!("mhd fell back to TCP for {endpoint} ({why})");
            },
        );
    }

    /// Prefer the other carrier on **measured** evidence: the caller has seen
    /// the carrier in use carry materially less than the one it asks for.
    ///
    /// Answers whether the switch happened. It is refused while the cooldown
    /// from an earlier switch is running — the caller does not have to rate-limit
    /// itself, because a policy that flipped back and forth every tick would be
    /// worse than the carrier it was trying to leave — and refused when the
    /// endpoint is already on the requested carrier.
    ///
    /// The evidence is the caller's (`why`), printed once per switch at `INFO`
    /// and afterwards at `DEBUG`: a carrier change is a fact about a network
    /// worth one line, and a policy that oscillates is worth tracing rather than
    /// shouting about.
    pub fn prefer(&self, carrier: Carrier, why: &str) -> bool {
        self.prefer_inner(carrier, why, false)
    }

    /// Move this endpoint's carrier **now**, cooldown or not, for a claim that has
    /// no lane at all.
    ///
    /// The cooldown exists so *quality* decisions cannot flap: two switches inside
    /// a minute are two answers nobody can act on. A claim with no lane is not
    /// making a quality decision about the endpoint — it is trying to get its own
    /// data plane back, and the carrier in use is one it has just failed to open a
    /// lane on. Measured 2026-11-23: after a UDP block lifted, the claim's mhd lane
    /// took the datagram retransmit schedule's own thirty seconds to handshake, so
    /// a 150 s "recovered" stage was dead for its first third and the cell read
    /// 100 % error (`HANDOFF.md` §4 I). Waiting out a cooldown on top of that is a
    /// data plane that does not come back.
    #[cfg(feature = "multiplex")]
    pub fn prefer_for_lane(&self, carrier: Carrier, why: &str) -> bool {
        self.prefer_inner(carrier, why, true)
    }

    /// The one switch, with the cooldown as the caller's decision.
    fn prefer_inner(&self, carrier: Carrier, why: &str, ignore_cooldown: bool) -> bool {
        if forced_carrier().is_some() || !cfg!(feature = "mhd") {
            // A forced carrier is the run's answer (see `forced_carrier`), and a
            // build without mhd has only one carrier to be on.
            return false;
        }
        if carrier == Carrier::Mhd && !self.permits_mhd() {
            // The profile pinned this server to TCP; a policy or diagnostic
            // asking for mhd cannot reopen it.
            return false;
        }
        if self.carrier() == carrier {
            return false;
        }
        let now = now_ms();
        if !ignore_cooldown && now < self.switch_allowed_at_ms.load(Ordering::Relaxed) {
            return false;
        }
        self.chosen.store(carrier as u8, Ordering::Relaxed);
        self.switches.fetch_add(1, Ordering::Relaxed);
        // Moving to mhd is its own re-probe; moving to TCP has to hold mhd off
        // until the *quality* decision has been held, which is the longer of
        // the two: `MHD_RETRY_COOLDOWN` (60 s) is a reachability wait and
        // `SWITCH_COOLDOWN` (120 s) is how long this decision is to be kept.
        // Taking the shorter one let a re-probe that only proved "mhd came up"
        // switch the endpoint back inside the window the switch promised —
        // and `reached_mhd` then cleared the cooldown with it (see
        // [`Self::reached_mhd`], the other half of this rule).
        if carrier == Carrier::Mhd {
            self.retry_at_ms.store(0, Ordering::Relaxed);
        } else {
            let hold = u64::try_from(SWITCH_COOLDOWN.as_millis()).unwrap_or(u64::MAX);
            self.retry_at_ms
                .store(now.saturating_add(hold), Ordering::Relaxed);
        }
        self.switch_allowed_at_ms.store(
            now.saturating_add(u64::try_from(SWITCH_COOLDOWN.as_millis()).unwrap_or(u64::MAX)),
            Ordering::Relaxed,
        );
        self.record_decision(why);
        let endpoint = &self.endpoint;
        let from = match carrier {
            Carrier::Mhd => "tcp",
            Carrier::Tcp => "mhd",
        };
        let to = carrier.as_str();
        self.switch_notice.report(
            || {
                tracing::info!(
                    "Data carrier for {endpoint} switched from {from} to {to} ({why}); it will be                      held for {SWITCH_COOLDOWN:?} before another switch. Further switches for this                      endpoint are logged at debug level."
                );
            },
            || {
                tracing::debug!("Data carrier for {endpoint} switched from {from} to {to} ({why})");
            },
        );
        true
    }

    /// A mhd session came up after a fallback: the endpoint is back on the
    /// carrier, which is worth one line because it is the opposite news.
    ///
    /// This is a **reachability** event, and it must not spend a *quality*
    /// decision's permission: a session coming up says only that UDP now
    /// connects, not that mhd carries more than the carrier a measurement
    /// moved this endpoint to. So while a deliberate switch is being held
    /// ([`SWITCH_COOLDOWN`]) the choice stays where it is — the re-probe is
    /// still over (`retry_at_ms`), but only the quality policy can act on it.
    #[cfg(feature = "multiplex")]
    pub fn reached_mhd(&self) {
        if now_ms() < self.switch_allowed_at_ms.load(Ordering::Relaxed) {
            // A switch is being held: the news is that mhd connects, and that
            // is all it is. The preference stands until the policy re-decides.
            self.retry_at_ms.store(0, Ordering::Relaxed);
            tracing::debug!(
                "mhd is reachable again at {}, but a carrier switch is being held; keeping {}",
                self.endpoint,
                self.carrier().as_str()
            );
            return;
        }
        if self.chosen.swap(Carrier::Mhd as u8, Ordering::Relaxed) == Carrier::Tcp as u8 {
            self.retry_at_ms.store(0, Ordering::Relaxed);
            self.record_decision("mhd is reachable again");
            tracing::info!("mhd is reachable again at {}; using it", self.endpoint);
        }
    }
}

/// The diagnostic switch that **forces** a carrier: `MOLEHILL_DATA_CARRIER=tcp`
/// or `mhd`.
///
/// It exists for tests and measurement, not for deployment: the carrier is not a
/// configuration key because a network is not a preference, but a test that
/// needs the TCP path — or an A/B that needs the two paths apart — cannot ask
/// the network to misbehave on cue. Forcing a carrier also disables the
/// fallback: an operator who asked for mhd gets mhd's failure rather than a
/// silent downgrade (which is exactly what makes it usable as an arm).
///
/// Read once per process; a value that is neither `tcp` nor `mhd` is reported
/// and ignored rather than guessed at.
#[must_use]
pub fn forced_carrier() -> Option<Carrier> {
    #[cfg(test)]
    {
        // Unit tests describe the runtime *rule*, not a measurement arm. The
        // switch belongs to the integration path, which is a separate process and
        // is run under it on purpose — `just check` with the carrier forced is how
        // the whole suite is exercised through each one. Seven of these tests
        // assert what an *unforced* choice does and failed under it before this
        // block existed: a unit test reading the environment it inherited rather
        // than the rule it is named for.
        None
    }
    #[cfg(not(test))]
    {
        static FORCED: std::sync::OnceLock<Option<Carrier>> = std::sync::OnceLock::new();
        *FORCED.get_or_init(|| {
            let raw = std::env::var("MOLEHILL_DATA_CARRIER").ok()?;
            match raw.trim().to_ascii_lowercase().as_str() {
                "tcp" => Some(Carrier::Tcp),
                "mhd" => Some(Carrier::Mhd),
                other => {
                    tracing::warn!(
                        "MOLEHILL_DATA_CARRIER={other:?} is neither `tcp` nor `mhd`; ignoring it \
                         (the data plane chooses its carrier at runtime)"
                    );
                    None
                }
            }
        })
    }
}

/// The carrier a fresh choice starts with: the forced one when the diagnostic
/// switch names it, else mhd where the feature is built in and TCP where it is
/// not.
///
/// Public because the registration declares it: the server opens the listener
/// that carrier needs, and a channel arriving on the other one is still served.
#[must_use]
pub fn first_carrier() -> Carrier {
    if let Some(forced) = forced_carrier() {
        return forced;
    }
    if cfg!(feature = "mhd") {
        Carrier::Mhd
    } else {
        Carrier::Tcp
    }
}

/// The carrier a profile with `preference` puts in its first registration.
///
/// The registration is what makes the server open its mhd listener: it must
/// follow the profile's `carrier` choice, not just the build's default. A
/// forced carrier still wins, because the switch exists to pin an entire run.
#[cfg(feature = "multiplex")]
#[must_use]
pub fn initial_carrier(preference: crate::config::CarrierPreference) -> Carrier {
    use crate::config::CarrierPreference;

    if let Some(forced) = forced_carrier() {
        return forced;
    }
    match preference {
        CarrierPreference::Tcp => Carrier::Tcp,
        CarrierPreference::Auto | CarrierPreference::Mhd => first_carrier(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The first carrier is the feature's: mhd when it is built in, TCP when it
    /// is not (where there is nothing to fall back *from*).
    #[cfg(feature = "multiplex")]
    #[test]
    fn a_fresh_choice_starts_at_the_first_carrier() {
        let choice = CarrierChoice::new("data.example:2343");
        assert_eq!(choice.carrier(), first_carrier());
        assert_eq!(choice.try_mhd(), cfg!(feature = "mhd"));
    }

    #[cfg(feature = "multiplex")]
    #[test]
    fn a_tcp_profile_preference_never_tries_mhd() {
        let choice = CarrierChoice::with_preference(
            "data.example:2343",
            crate::config::CarrierPreference::Tcp,
        );
        assert_eq!(choice.carrier(), Carrier::Tcp);
        assert!(
            !choice.try_mhd(),
            "an explicit TCP preference is not a probe"
        );
        assert!(
            !choice.permits_mhd(),
            "a TCP profile stands the class policy down too"
        );
        assert!(
            !choice.prefer(Carrier::Mhd, "the class policy asks"),
            "no policy may move a TCP-pinned endpoint to mhd"
        );
    }

    /// A fallback is remembered and dated: the endpoint goes straight to TCP
    /// until the cooldown, and after it mhd is offered another chance.
    #[cfg(feature = "multiplex")]
    #[test]
    fn a_fallback_holds_until_the_cooldown_and_then_re_probes() {
        let choice = CarrierChoice::new("data.example:2343");
        assert!(
            choice.on_mhd_failure("test"),
            "an unforced failure falls back"
        );
        assert_eq!(choice.carrier(), Carrier::Tcp);
        assert!(!choice.try_mhd(), "the cooldown is not over");
        assert!(choice.retry_at_ms.load(Ordering::Relaxed) > now_ms());

        // The cooldown elapsing is what makes the next channel try mhd again.
        choice
            .retry_at_ms
            .store(now_ms().saturating_sub(1), Ordering::Relaxed);
        assert_eq!(
            choice.try_mhd(),
            cfg!(feature = "mhd"),
            "an elapsed cooldown offers mhd again where the feature exists"
        );
    }

    /// A deliberate switch moves the carrier, is rate-limited, and holds the
    /// new carrier against the re-probe.
    /// Needs both carriers: [`CarrierChoice::prefer`] is a no-op in a build
    /// without `mhd`, where there is only one carrier to be on.
    #[cfg(feature = "mhd")]
    #[test]
    fn a_deliberate_switch_is_rate_limited_and_moves_both_ways() {
        let choice = CarrierChoice::new("data.example:2343");
        let other = if first_carrier() == Carrier::Mhd {
            Carrier::Tcp
        } else {
            Carrier::Mhd
        };
        assert!(
            choice.prefer(other, "measured: 2x the delivered rate"),
            "the first switch is allowed"
        );
        assert_eq!(choice.carrier(), other);
        assert_eq!(
            choice.try_mhd(),
            other == Carrier::Mhd,
            "moving to TCP must hold mhd off, and moving to mhd must offer it"
        );

        // The cooldown refuses the way back, and the reason is the switch, not
        // the carrier: nothing else was refused.
        assert!(
            !choice.prefer(first_carrier(), "changed our mind"),
            "a second switch inside the cooldown is refused"
        );
        assert_eq!(choice.carrier(), other);

        // Elapsing it allows the way back.
        choice
            .switch_allowed_at_ms
            .store(now_ms().saturating_sub(1), Ordering::Relaxed);
        assert!(choice.prefer(first_carrier(), "measured again"));
        assert_eq!(choice.carrier(), first_carrier());
    }

    /// A switch to the carrier already in use is not a switch, and one the
    /// process cannot make (a forced carrier, or no mhd in the build) is
    /// refused rather than silently ignored.
    #[test]
    fn a_pointless_switch_is_refused() {
        let choice = CarrierChoice::new("data.example:2343");
        assert!(!choice.prefer(first_carrier(), "same carrier"));
        assert_eq!(choice.switch_allowed_at_ms.load(Ordering::Relaxed), 0);
    }

    /// Coming back is a state change, not a log line every time: a choice that
    /// already sits on mhd absorbs a success quietly.
    #[cfg(feature = "multiplex")]
    #[test]
    fn reaching_mhd_again_clears_the_cooldown() {
        let choice = CarrierChoice::new("data.example:2343");
        choice.on_mhd_failure("test");
        choice.reached_mhd();
        assert_eq!(choice.carrier(), Carrier::Mhd);
        assert_eq!(choice.retry_at_ms.load(Ordering::Relaxed), 0);
        choice.reached_mhd();
        assert_eq!(choice.carrier(), Carrier::Mhd);
    }

    /// **A re-probe must not spend a quality decision's permission.**
    ///
    /// The defect this pins: moving to TCP set the mhd re-probe to
    /// `MHD_RETRY_COOLDOWN` (60 s) while the switch promised to be held for
    /// `SWITCH_COOLDOWN` (120 s), so in between, a session that came up called
    /// `reached_mhd` — which stores mhd and clears the cooldown. A decision
    /// made on measured evidence was undone by an event that only ever said
    /// "UDP connects now".
    /// Needs both carriers: [`CarrierChoice::prefer`] is a no-op in a build
    /// without `mhd`, where there is only one carrier to be on.
    #[cfg(feature = "mhd")]
    #[test]
    fn a_reachable_mhd_does_not_undo_a_held_switch() {
        let choice = CarrierChoice::new("data.example:2343");
        // A quality decision moves the endpoint off mhd.
        assert!(choice.prefer(Carrier::Tcp, "measured: carries twice as much"));
        assert_eq!(choice.carrier(), Carrier::Tcp);

        // The re-probe is not allowed before the switch has been held: the
        // reachability wait alone (60 s) is shorter than the promise (120 s).
        // Compare the two deadlines the same `prefer` stored, not a fresh
        // wall-clock reading — sampling `now_ms()` here made the assertion
        // depend on the test reaching it inside the same millisecond.
        let switch_allowed = choice.switch_allowed_at_ms.load(Ordering::Relaxed);
        assert!(
            choice.retry_at_ms.load(Ordering::Relaxed) >= switch_allowed,
            "the re-probe must wait at least as long as the switch is held"
        );

        // And even if a session does come up, the choice stands.
        choice.reached_mhd();
        assert_eq!(
            choice.carrier(),
            Carrier::Tcp,
            "a reachability event is not a quality measurement"
        );

        // Once the hold is over, the same event is the news it was: mhd is
        // back, and the preference follows it.
        choice
            .switch_allowed_at_ms
            .store(now_ms().saturating_sub(1), Ordering::Relaxed);
        choice.reached_mhd();
        assert_eq!(choice.carrier(), Carrier::Mhd);
    }

    /// A quality switch's hold must survive a reachability event in `try_mhd` too.
    ///
    /// `reached_mhd`'s hold branch clears `retry_at_ms`, which used to make
    /// `try_mhd()` answer true during the 120 s quality hold it had just
    /// promised to keep TCP.
    #[cfg(feature = "mhd")]
    #[test]
    fn a_quality_switch_hold_keeps_try_mhd_false_after_reached_mhd() {
        let choice = CarrierChoice::new("data.example:2343");
        assert!(choice.prefer(Carrier::Tcp, "measured: carries twice as much"));
        assert_eq!(choice.carrier(), Carrier::Tcp);
        assert!(
            !choice.try_mhd(),
            "a quality hold is not over on its first tick"
        );

        // A reachability event during the hold must not unblock `try_mhd`.
        choice.reached_mhd();
        assert_eq!(choice.carrier(), Carrier::Tcp);
        assert!(
            !choice.try_mhd(),
            "reached_mhd during a quality hold must not reopen try_mhd"
        );
        assert_eq!(choice.dial_preference(), Carrier::Tcp);

        // Once the hold is over, mhd may be tried again.
        choice
            .switch_allowed_at_ms
            .store(now_ms().saturating_sub(1), Ordering::Relaxed);
        assert!(choice.try_mhd(), "an expired hold no longer blocks mhd");
    }

    /// A pool that fell back offers mhd again once the reachability cooldown
    /// elapses, and backs off again if the re-probe fails.
    #[cfg(feature = "mhd")]
    #[test]
    fn dial_preference_re_probes_mhd_after_a_fallback_cooldown() {
        let choice = CarrierChoice::new("data.example:2343");
        assert_eq!(choice.dial_preference(), Carrier::Mhd);

        choice.on_mhd_failure("udp timeout");
        assert_eq!(
            choice.dial_preference(),
            Carrier::Tcp,
            "during the fallback cooldown a repair stays on TCP"
        );

        choice
            .retry_at_ms
            .store(now_ms().saturating_sub(1), Ordering::Relaxed);
        assert_eq!(
            choice.dial_preference(),
            Carrier::Mhd,
            "after the cooldown a repair offers mhd again"
        );
        assert_eq!(
            choice.carrier(),
            Carrier::Tcp,
            "the choice itself still says TCP until a session actually comes up"
        );

        // A failed re-probe restarts the fallback cooldown.
        choice.on_mhd_failure("re-probe failed");
        assert_eq!(choice.dial_preference(), Carrier::Tcp);

        // A successful one moves the endpoint back to mhd.
        choice
            .retry_at_ms
            .store(now_ms().saturating_sub(1), Ordering::Relaxed);
        choice.reached_mhd();
        assert_eq!(choice.carrier(), Carrier::Mhd);
        assert_eq!(choice.dial_preference(), Carrier::Mhd);
    }

    /// The status snapshot states the endpoint, the carrier chosen, why and
    /// when, and the pending re-probe a fallback schedules.
    #[cfg(feature = "multiplex")]
    #[test]
    fn the_decision_names_the_initial_choice_and_a_fallback() {
        let choice = CarrierChoice::new("data.example:2343");
        let initial = choice.decision();
        assert_eq!(initial.endpoint, "data.example:2343");
        assert_eq!(initial.carrier, first_carrier());
        assert_eq!(initial.preference, None);
        assert!(
            initial.reason.starts_with("auto:"),
            "the initial decision says how the endpoint started: {}",
            initial.reason
        );
        assert!(
            initial.reconsider_in.is_none(),
            "a fresh choice has no re-decision pending"
        );

        assert!(
            choice.on_mhd_failure("mhd establishment timed out"),
            "an unforced failure falls back"
        );
        let fallback = choice.decision();
        assert_eq!(fallback.carrier, Carrier::Tcp);
        assert_eq!(fallback.reason, "mhd establishment timed out");
        let wait = fallback.reconsider_in.unwrap_or_default();
        assert!(
            wait > Duration::ZERO,
            "a fallback schedules the mhd re-probe"
        );
        assert!(wait <= MHD_RETRY_COOLDOWN);

        choice.reached_mhd();
        let reached = choice.decision();
        assert_eq!(reached.carrier, Carrier::Mhd);
        assert_eq!(reached.reason, "mhd is reachable again");
        assert!(reached.reconsider_in.is_none());
    }

    /// A deliberate switch puts its evidence in the snapshot and states the
    /// hold that is the next time the decision may change.
    #[cfg(feature = "mhd")]
    #[test]
    fn a_deliberate_switch_states_its_evidence_and_hold() {
        let choice = CarrierChoice::new("data.example:2343");
        let other = if first_carrier() == Carrier::Mhd {
            Carrier::Tcp
        } else {
            Carrier::Mhd
        };
        assert!(choice.prefer(other, "measured: twice the delivered rate"));
        let decision = choice.decision();
        assert_eq!(decision.carrier, other);
        assert_eq!(decision.reason, "measured: twice the delivered rate");
        let hold = decision.reconsider_in.unwrap_or_default();
        assert!(
            hold > Duration::ZERO,
            "a deliberate switch holds the next one"
        );
        assert!(hold <= SWITCH_COOLDOWN);
    }

    /// A profile pinned to TCP says so as the reason the choice was made, and
    /// schedules no probe: a pin is not a fallback.
    #[cfg(feature = "multiplex")]
    #[test]
    fn a_tcp_preference_states_its_pin_as_the_initial_reason() {
        let choice = CarrierChoice::with_preference(
            "data.example:2343",
            crate::config::CarrierPreference::Tcp,
        );
        let decision = choice.decision();
        assert_eq!(decision.carrier, Carrier::Tcp);
        assert_eq!(decision.preference, Some(Carrier::Tcp));
        assert_eq!(decision.reason, "carrier preference: tcp");
        assert!(decision.reconsider_in.is_none());
    }

    /// A fallback and a switch are different news about one endpoint, and each
    /// is reported once at `INFO` whatever the other did first.
    ///
    /// The defect this pins: both used one notice, so the first switch after a
    /// fallback — or the first fallback after a switch — was a `DEBUG` line. A
    /// release run's `udp_blocked@tunnel` fallback went unrecorded that way,
    /// after an earlier quality switch had used the notice up.
    #[cfg(feature = "mhd")]
    #[test]
    fn a_fallback_and_a_switch_each_report_once_at_info() {
        use std::sync::{Arc, Mutex};

        /// The subscriber's writer: every formatted line, kept for the assertions.
        #[derive(Clone, Default)]
        struct Sink(Arc<Mutex<Vec<u8>>>);

        impl std::io::Write for Sink {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.0
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .extend_from_slice(buf);
                Ok(buf.len())
            }

            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Sink {
            type Writer = Sink;

            fn make_writer(&'a self) -> Self::Writer {
                self.clone()
            }
        }

        let sink = Sink::default();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(sink.clone())
            .with_max_level(tracing::Level::INFO)
            .with_ansi(false)
            .finish();
        tracing::subscriber::with_default(subscriber, || {
            let choice = CarrierChoice::new("data.example:2343");
            assert!(
                choice.on_mhd_failure("first"),
                "an unforced failure falls back"
            );
            assert!(choice.on_mhd_failure("second"));
            // The endpoint is on TCP now, so the other carrier is mhd — and no
            // switch has been made yet, so no cooldown refuses it.
            assert!(
                choice.prefer(Carrier::Mhd, "measured"),
                "the first switch is allowed"
            );
        });
        let bytes = sink
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let text = String::from_utf8_lossy(&bytes);
        assert_eq!(
            text.matches("mhd could not be established").count(),
            1,
            "the first fallback is INFO and the second is not: {text}"
        );
        assert_eq!(
            text.matches("switched from").count(),
            1,
            "the first switch is INFO even after a fallback: {text}"
        );
    }
}
