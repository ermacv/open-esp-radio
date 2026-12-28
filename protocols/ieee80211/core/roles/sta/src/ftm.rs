//! One fine timing measurement session of the station with a peer that answers, of a single burst
//! that begins as soon as possible.
//!
//! The owner performs no I/O and reads no clock. A backend proves that it takes the times of a frame's
//! arrival and of its Ack's departure at the antenna before it lets the first request be asked for.
//!
//! **The session lies in a room and stays there**: its samples are read where they were written. What
//! goes out is one value that nobody can copy ([`FtmTransmission`]). The session is busy until it
//! comes back, which is never refused: one that is cancelled meanwhile ends with it. The value borrows
//! the room, so another requester is made there only when it is gone. A value given to another
//! requester changes nothing there. The peer's first frame may be read before the request comes back:
//! the session measures from then on, and its end is read when the request is back.
//!
//! **Each difference is of one clock.** t4 − t1 is of the answering station's, t3 − t2 of ours, and
//! the types keep them apart. They meet in one place, [`as_if_ours`], which says what it assumes.

use core::marker::PhantomData;
use core::mem::MaybeUninit;
use core::num::NonZeroU8;

use heapless::Vec;
use oer_portable_memory_placement::Occupied;
use oer_portable_time_values::{Instant, NonZeroDuration};
use oer_protocols_ieee802_wire::IndividualAddress;
use oer_protocols_ieee80211_core_upper_mac::rate_control::MpduOutcome;
use oer_protocols_ieee80211_wire::ftm::{
    BurstPeriod, FTM_INITIAL_REQUEST_BODY_LEN, FtmAllocation, FtmAsap, FtmAsapCapability,
    FtmBurstDuration, FtmDialogToken, FtmFollowUp, FtmFormatAndBandwidth, FtmInitiatorClock,
    FtmInstant, FtmMeasurement, FtmRequestParameters, FtmResponderClock, FtmResponse, FtmSpan,
    FtmTimeBase, FtmsPerBurst, MinDeltaFtm, RequestedBursts, RetryAfter, encode_initial_request,
};

/// The formats that this requester measures in.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FtmRequestFormat {
    /// Either of the two: the peer chooses.
    Any,
    NonHt20Mhz,
    HtMixed20Mhz,
}

impl FtmRequestFormat {
    const fn field(self) -> Option<FtmFormatAndBandwidth> {
        match self {
            Self::Any => None,
            Self::NonHt20Mhz => Some(FtmFormatAndBandwidth::NonHt20Mhz),
            Self::HtMixed20Mhz => Some(FtmFormatAndBandwidth::HtMixed20Mhz),
        }
    }

    const fn admits(self, format: FtmFormatAndBandwidth) -> bool {
        matches!(
            (self, format),
            (
                Self::Any | Self::NonHt20Mhz,
                FtmFormatAndBandwidth::NonHt20Mhz
            ) | (
                Self::Any | Self::HtMixed20Mhz,
                FtmFormatAndBandwidth::HtMixed20Mhz
            )
        )
    }
}

/// What a session asks for and how long it waits, before the check of [`FtmPolicy::new`]: the
/// application's policy. `None` is no preference.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FtmPolicyValues {
    pub burst_duration: Option<FtmBurstDuration>,
    pub min_delta: Option<MinDeltaFtm>,
    pub ftms_per_burst: FtmsPerBurst,
    pub format: FtmRequestFormat,
    /// From a delivered request to the peer's first frame.
    pub response_timeout: NonZeroDuration,
    /// From an attempt that failed to the next.
    pub retry_interval: NonZeroDuration,
    /// From a delivered request to the session's last frame.
    pub session_timeout: NonZeroDuration,
    pub request_attempts: NonZeroU8,
}

/// Why values are no policy.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FtmPolicyError {
    /// The session would be over before its first answer is.
    SessionShorterThanResponse,
    /// A burst has more exchanges than there is room for.
    NoRoom { exchanges: u8 },
}

/// A policy whose sessions have room for all `SAMPLES` exchanges that they ask for.
///
/// Values of a constant that are no policy do not build:
///
/// ```compile_fail,E0080
/// use core::num::NonZeroU8;
/// use oer_portable_time_values::NonZeroDuration;
/// use oer_protocols_ieee80211_core_roles_sta::ftm::{FtmPolicy, FtmPolicyValues, FtmRequestFormat};
/// use oer_protocols_ieee80211_wire::ftm::FtmsPerBurst;
/// const POLICY: FtmPolicy<2> = match FtmPolicy::new(FtmPolicyValues {
///     burst_duration: None,
///     min_delta: None,
///     ftms_per_burst: FtmsPerBurst::constant::<4>(),
///     format: FtmRequestFormat::Any,
///     response_timeout: NonZeroDuration::constant::<1_000>(),
///     retry_interval: NonZeroDuration::constant::<1_000>(),
///     session_timeout: NonZeroDuration::constant::<1_000>(),
///     request_attempts: NonZeroU8::MIN,
/// }) {
///     Ok(policy) => policy,
///     Err(_) => panic!("three exchanges have no room in two places"),
/// };
/// let _ = POLICY;
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FtmPolicy<const SAMPLES: usize>(FtmPolicyValues);

impl<const SAMPLES: usize> FtmPolicy<SAMPLES> {
    /// The policy of `values`.
    ///
    /// # Errors
    ///
    /// Why they are none.
    pub const fn new(values: FtmPolicyValues) -> Result<Self, FtmPolicyError> {
        let exchanges = values.ftms_per_burst.exchanges();
        if exchanges as usize > SAMPLES {
            return Err(FtmPolicyError::NoRoom { exchanges });
        }
        if values
            .session_timeout
            .get()
            .is_shorter_than(values.response_timeout.get())
        {
            return Err(FtmPolicyError::SessionShorterThanResponse);
        }
        Ok(Self(values))
    }

    /// The request.
    const fn parameters(&self) -> FtmRequestParameters {
        let values = &self.0;
        FtmRequestParameters {
            bursts: Some(RequestedBursts::SINGLE),
            burst_duration: values.burst_duration,
            min_delta: values.min_delta,
            first_burst: None,
            asap: FtmAsap::AsSoonAsPossible,
            ftms_per_burst: Some(values.ftms_per_burst),
            format_and_bandwidth: values.format.field(),
            burst_period: BurstPeriod::NONE,
        }
    }

    /// Whether `granted` is a session that was asked for.
    ///
    /// SOURCE: IEEE Std 802.11-2024, 11.21.6.3 (the answering station's Min Delta FTM is no shorter
    /// than the one that was asked for, and one burst stays one). What it did not name is longer than
    /// nothing, and shorter than what was named.
    fn admits(&self, granted: &FtmAllocation) -> bool {
        let values = &self.0;
        let longer = |asked: FtmBurstDuration| {
            asked
                .span::<()>()
                .is_shorter_than(granted.burst_duration.span())
        };
        granted.bursts.is_single()
            && granted.asap == FtmAsap::AsSoonAsPossible
            && granted.asap_capable == FtmAsapCapability::Capable
            && granted.ftms_per_burst <= values.ftms_per_burst
            && granted.min_delta >= values.min_delta
            && !values.burst_duration.is_some_and(longer)
            && values.format.admits(granted.format_and_bandwidth)
    }
}

/// When a frame of the peer came and its Ack left, at our antenna.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FtmLocalTimes {
    /// t2.
    pub arrival: FtmInstant<FtmInitiatorClock>,
    /// t3.
    pub ack_departure: FtmInstant<FtmInitiatorClock>,
}

/// One exchange with its four times, as each side took them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FtmExchange {
    /// The peer's times, and how wrong they may be.
    pub peer: FtmFollowUp,
    pub local: FtmLocalTimes,
}

/// Why an exchange says nothing of the way between the two.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FtmNoRoundTrip {
    /// The peer did not measure when the Ack came.
    AckNotMeasured,
    /// The peer's clock was not one between its times.
    PeerClockBroke,
    /// The Ack came to the peer before the frame left, or later than its counter can say.
    PeerTimesAreNoSpan,
    /// The same of ours.
    LocalTimesAreNoSpan,
    /// We held the frame for longer than the peer waited for the Ack.
    Negative,
}

/// The times of an exchange, each of its own clock, and what they differ by.
///
/// The difference is no distance: it has the delays of both antennas in it, which a chip's calibration
/// takes out.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FtmRoundTrip {
    /// t4 − t1: from the frame's departure to its Ack's arrival.
    pub peer: FtmSpan<FtmResponderClock>,
    /// t3 − t2: from the frame's arrival to its Ack's departure.
    pub local: FtmSpan<FtmInitiatorClock>,
    /// The way there and back.
    pub flight: FtmSpan<FtmInitiatorClock>,
}

impl FtmExchange {
    /// The time that the exchange was on its way.
    ///
    /// SOURCE: IEEE Std 802.11-2024, 11.21.6.4.2.1, Equation (11-5).
    ///
    /// # Errors
    ///
    /// Why its times say none.
    pub const fn round_trip(&self) -> Result<FtmRoundTrip, FtmNoRoundTrip> {
        let Some(ack_arrival) = self.peer.ack_arrival else {
            return Err(FtmNoRoundTrip::AckNotMeasured);
        };
        if matches!(self.peer.time_base, FtmTimeBase::Broken) {
            return Err(FtmNoRoundTrip::PeerClockBroke);
        }
        let Some(peer) = ack_arrival.since(self.peer.departure) else {
            return Err(FtmNoRoundTrip::PeerTimesAreNoSpan);
        };
        let Some(local) = self.local.ack_departure.since(self.local.arrival) else {
            return Err(FtmNoRoundTrip::LocalTimesAreNoSpan);
        };
        match as_if_ours(peer).checked_sub(local) {
            Some(flight) => Ok(FtmRoundTrip {
                peer,
                local,
                flight,
            }),
            None => Err(FtmNoRoundTrip::Negative),
        }
    }
}

/// A span of the peer's clock taken for one of ours: the only passage between the two.
///
/// It assumes that both clocks run at one rate. They do not quite: a span is wrong by the share that
/// one is faster by. Of a turnaround of some microseconds a part in a million is some picoseconds; the
/// standard leaves the correction to whoever measures (IEEE Std 802.11-2024, 11.21.6.4.2.1), and here
/// there is none.
const fn as_if_ours(peer: FtmSpan<FtmResponderClock>) -> FtmSpan<FtmInitiatorClock> {
    FtmSpan::from_picoseconds(peer.picoseconds())
}

/// What a session came to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FtmEnd {
    /// The peer sent its last frame.
    Complete(FtmAllocation),
    Cancelled,
    Failed(FtmFailure),
}

/// Why a session measured no more.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FtmFailure {
    /// The hardware did not take the request.
    HardwareRefused,
    /// No attempt of the request was delivered.
    RequestNotDelivered,
    /// The peer did not answer the last one.
    NoResponse,
    /// It did not end the session in its time.
    TimedOut,
    /// It answered that it cannot, and is not to be asked the same again.
    PeerIncapable,
    /// It answered that it does not now, and is not to be asked for so long.
    PeerFailed(RetryAfter),
    /// What it sent is of no session that was asked for.
    Violation(FtmViolation),
}

/// What of the peer's frames is against its session.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FtmViolation {
    /// The first frame has no answer to the request.
    NoResponse,
    /// It grants what was not asked for.
    OtherSession,
    /// The first frame came again with something else.
    OtherResponse,
    /// More frames than it granted.
    TooManyFrames,
    /// A frame's token is not the one after the last.
    TokenOutOfSequence {
        expected: FtmDialogToken,
        actual: FtmDialogToken,
    },
}

/// What a frame of the peer was.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FtmHeard {
    /// Of another station.
    Foreign,
    /// Of no session that runs, or of an exchange that is over.
    Stale,
    /// The last one again.
    Duplicate,
    /// The peer grants the session, or grants it again, having missed our Ack.
    Granted,
    /// It gave the times of one more exchange.
    Exchange,
    /// It gave the last times again, having missed our Ack.
    Repeated,
    /// The session ended with it: it is read ([`FtmPlace::Ended`]) once its request is back.
    Ended,
}

/// What came of the request, or of a wait.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FtmEvent {
    RequestPublished {
        response_deadline: Instant,
        session_deadline: Instant,
    },
    RequestRetryScheduled {
        retry_at: Instant,
    },
    /// The peer's first frame was read before the request came back: the session measures, until this
    /// moment at the latest.
    Measures {
        session_deadline: Instant,
    },
    /// The session ended ([`FtmPlace::Ended`]).
    Ended,
}

/// What the requester owes now.
#[derive(Debug)]
pub enum FtmService<'r> {
    /// Nothing, until [`FtmRequester::next_deadline`] or an input.
    Idle,
    Transmit(FtmTransmission<'r>),
    Event(FtmEvent),
}

/// A session's request, to be sent. It is given back with what came of it
/// ([`FtmRequester::complete`]), or unsent ([`FtmRequester::not_sent`]).
#[must_use = "its session is busy until it is given back"]
#[derive(Debug)]
pub struct FtmTransmission<'r> {
    body: [u8; FTM_INITIAL_REQUEST_BODY_LEN],
    /// It borrows the requester's room as long.
    of: PhantomData<fn(&'r ()) -> &'r ()>,
}

impl FtmTransmission<'_> {
    /// The Action body.
    pub const fn body(&self) -> &[u8; FTM_INITIAL_REQUEST_BODY_LEN] {
        &self.body
    }
}

/// Where the session's [`FtmTransmission`] is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Request {
    /// It is out: the session is busy, and nothing of it is read or told.
    Out,
    Back,
}

/// The last frame that was taken and has a token: its times wait for those of the peer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Pending {
    token: FtmDialogToken,
    local: FtmLocalTimes,
    /// What that frame said of the one before; `None` of the first.
    follow_up: Option<FtmFollowUp>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Session {
    Idle,
    /// The request goes at this time, one of so many.
    Queued(IndividualAddress, NonZeroU8, Instant),
    /// Its [`FtmTransmission`] is out, and so many attempts are left.
    Sent(IndividualAddress, u8),
    /// It was delivered. The peer's first frame comes until `response`, or the request goes again
    /// while attempts are left.
    Awaits {
        peer: IndividualAddress,
        left: u8,
        response: Instant,
        session: Instant,
    },
    Measures {
        peer: IndividualAddress,
        granted: FtmAllocation,
        until: Instant,
        pending: Pending,
        request: Request,
    },
    Ended(IndividualAddress, FtmEnd, Request),
}

/// What a requester is, in its room.
struct Ftm<const SAMPLES: usize> {
    policy: FtmPolicy<SAMPLES>,
    session: Session,
    /// The exchanges of the session that runs or ended; none while there is no session.
    samples: Vec<FtmExchange, SAMPLES>,
}

/// The place of an [`FtmRequester`].
pub struct FtmRoom<const SAMPLES: usize>(MaybeUninit<Ftm<SAMPLES>>);

impl<const SAMPLES: usize> FtmRoom<SAMPLES> {
    /// Nothing lies in it.
    pub const EMPTY: Self = Self(MaybeUninit::uninit());
}

/// The station's one session at a time.
pub struct FtmRequester<'r, const SAMPLES: usize> {
    room: Occupied<'r, Ftm<SAMPLES>>,
}

/// What may be asked of the requester now.
pub enum FtmPlace<'a, const SAMPLES: usize> {
    /// No session, and none whose end was not read.
    Idle(FtmIdle<'a, SAMPLES>),
    /// One runs, or ended and has its request out.
    Runs(FtmRunning<'a, SAMPLES>),
    Ended(FtmEnded<'a, SAMPLES>),
}

/// A requester that is free. Its loan is consumed by the one start.
pub struct FtmIdle<'a, const SAMPLES: usize>(&'a mut Ftm<SAMPLES>);

impl<const SAMPLES: usize> FtmIdle<'_, SAMPLES> {
    /// Ask `peer` for a session, from `now` on.
    pub fn start(self, peer: IndividualAddress, now: Instant) {
        self.0.session = Session::Queued(peer, self.0.policy.0.request_attempts, now);
    }
}

/// A session that runs.
pub struct FtmRunning<'a, const SAMPLES: usize>(&'a mut Ftm<SAMPLES>);

impl<const SAMPLES: usize> FtmRunning<'_, SAMPLES> {
    /// End it, with the exchanges that it has. One whose request is out ends as that comes back.
    pub fn cancel(self) {
        let session = &mut self.0.session;
        *session = match *session {
            Session::Sent(peer, _) => Session::Ended(peer, FtmEnd::Cancelled, Request::Out),
            Session::Queued(peer, ..) | Session::Awaits { peer, .. } => {
                Session::Ended(peer, FtmEnd::Cancelled, Request::Back)
            }
            Session::Measures { peer, request, .. } => {
                Session::Ended(peer, FtmEnd::Cancelled, request)
            }
            other @ (Session::Idle | Session::Ended(..)) => other,
        };
    }
}

/// A session that ended, until its end is read.
pub struct FtmEnded<'a, const SAMPLES: usize> {
    peer: IndividualAddress,
    end: FtmEnd,
    of: &'a mut Ftm<SAMPLES>,
}

impl<const SAMPLES: usize> FtmEnded<'_, SAMPLES> {
    pub const fn peer(&self) -> IndividualAddress {
        self.peer
    }

    pub const fn end(&self) -> FtmEnd {
        self.end
    }

    /// Its exchanges, in their order: also of a session that did not complete.
    pub fn exchanges(&self) -> &[FtmExchange] {
        &self.of.samples
    }

    /// The end was read: another session may be started, and the exchanges are gone.
    pub fn read(self) {
        self.of.samples.clear();
        self.of.session = Session::Idle;
    }
}

impl<'r, const SAMPLES: usize> FtmRequester<'r, SAMPLES> {
    /// A requester without a session, made in `room`.
    pub fn new(FtmRoom(room): &'r mut FtmRoom<SAMPLES>, policy: FtmPolicy<SAMPLES>) -> Self {
        let ftm = Ftm {
            policy,
            session: Session::Idle,
            samples: Vec::new(),
        };
        Self {
            room: Occupied::fill(room, ftm),
        }
    }

    /// What may be asked of it now.
    pub fn place(&mut self) -> FtmPlace<'_, SAMPLES> {
        let of = &mut *self.room;
        match of.session {
            Session::Idle => FtmPlace::Idle(FtmIdle(of)),
            Session::Ended(peer, end, Request::Back) => FtmPlace::Ended(FtmEnded { peer, end, of }),
            Session::Queued(..)
            | Session::Sent(..)
            | Session::Awaits { .. }
            | Session::Measures { .. }
            | Session::Ended(_, _, Request::Out) => FtmPlace::Runs(FtmRunning(of)),
        }
    }

    /// What is owed at `now`: a request that is due, or the end of a wait.
    pub fn service(&mut self, now: Instant) -> FtmService<'r> {
        let Ftm {
            policy, session, ..
        } = &mut *self.room;
        match *session {
            Session::Queued(peer, attempts, at) if at <= now => {
                *session = Session::Sent(peer, attempts.get().saturating_sub(1));
                FtmService::Transmit(FtmTransmission {
                    body: encode_initial_request(policy.parameters()),
                    of: PhantomData,
                })
            }
            Session::Awaits {
                peer,
                left,
                response,
                ..
            } if response <= now => {
                FtmService::Event(self.again(peer, left, now, FtmFailure::NoResponse))
            }
            Session::Measures {
                peer,
                until,
                request: Request::Back,
                ..
            } if until <= now => {
                let end = FtmEnd::Failed(FtmFailure::TimedOut);
                *session = Session::Ended(peer, end, Request::Back);
                FtmService::Event(FtmEvent::Ended)
            }
            Session::Idle
            | Session::Queued(..)
            | Session::Sent(..)
            | Session::Awaits { .. }
            | Session::Measures { .. }
            | Session::Ended(..) => FtmService::Idle,
        }
    }

    /// The request goes again after `now`, or was the last and `failed`.
    fn again(
        &mut self,
        peer: IndividualAddress,
        left: u8,
        now: Instant,
        failed: FtmFailure,
    ) -> FtmEvent {
        let retry_at = now.saturating_add(self.room.policy.0.retry_interval.get());
        let (session, event) = match NonZeroU8::new(left) {
            Some(left) => (
                Session::Queued(peer, left, retry_at),
                FtmEvent::RequestRetryScheduled { retry_at },
            ),
            None => (
                Session::Ended(peer, FtmEnd::Failed(failed), Request::Back),
                FtmEvent::Ended,
            ),
        };
        self.room.session = session;
        event
    }

    /// The request `sent` came to `outcome` at `now`. `None`: it is another requester's.
    pub fn complete(
        &mut self,
        sent: FtmTransmission<'r>,
        outcome: MpduOutcome,
        now: Instant,
    ) -> Option<FtmEvent> {
        let FtmTransmission { .. } = sent;
        let Session::Sent(peer, left) = self.room.session else {
            return self.back();
        };
        if outcome != MpduOutcome::Acknowledged {
            return Some(self.again(peer, left, now, FtmFailure::RequestNotDelivered));
        }
        let policy = &self.room.policy.0;
        let response = now.saturating_add(policy.response_timeout.get());
        let session = now.saturating_add(policy.session_timeout.get());
        self.room.session = Session::Awaits {
            peer,
            left,
            response,
            session,
        };
        Some(FtmEvent::RequestPublished {
            response_deadline: response,
            session_deadline: session,
        })
    }

    /// The request `unsent` never went, and does not: the hardware takes none, and the session ended.
    /// One that was answered did go, and goes on. `None`: it is another requester's.
    pub fn not_sent(&mut self, unsent: FtmTransmission<'r>) -> Option<FtmEvent> {
        let FtmTransmission { .. } = unsent;
        if let Session::Sent(peer, _) = self.room.session {
            let end = FtmEnd::Failed(FtmFailure::HardwareRefused);
            self.room.session = Session::Ended(peer, end, Request::Out);
        }
        self.back()
    }

    /// The request of a session that the peer answered, or that ended, is back.
    fn back(&mut self) -> Option<FtmEvent> {
        match &mut self.room.session {
            Session::Measures { request, until, .. } if *request == Request::Out => {
                *request = Request::Back;
                Some(FtmEvent::Measures {
                    session_deadline: *until,
                })
            }
            Session::Ended(_, _, request) if *request == Request::Out => {
                *request = Request::Back;
                Some(FtmEvent::Ended)
            }
            Session::Idle
            | Session::Queued(..)
            | Session::Sent(..)
            | Session::Awaits { .. }
            | Session::Measures { .. }
            | Session::Ended(..) => None,
        }
    }

    /// When [`Self::service`] is due by the clock.
    pub fn next_deadline(&self) -> Option<Instant> {
        match self.room.session {
            Session::Queued(_, _, at) => Some(at),
            Session::Awaits { response, .. } => Some(response),
            Session::Measures {
                until,
                request: Request::Back,
                ..
            } => Some(until),
            Session::Idle | Session::Sent(..) | Session::Measures { .. } | Session::Ended(..) => {
                None
            }
        }
    }

    /// The frame `measurement` of `from` came at `now`, and our antenna took its times `local`.
    pub fn on_measurement(
        &mut self,
        from: IndividualAddress,
        measurement: &FtmMeasurement<'_>,
        local: FtmLocalTimes,
        now: Instant,
    ) -> FtmHeard {
        let Ftm {
            policy,
            session,
            samples,
        } = &mut *self.room;
        let (peer, until, request) = match session {
            Session::Awaits { peer, session, .. } => (*peer, *session, Request::Back),
            Session::Measures {
                peer,
                until,
                request,
                ..
            } => (*peer, *until, *request),
            // It is an answer, so the request was delivered, however late that is told.
            Session::Sent(peer, _) if measurement.response.is_some() => {
                let until = now.saturating_add(policy.0.session_timeout.get());
                (*peer, until, Request::Out)
            }
            Session::Idle | Session::Queued(..) | Session::Sent(..) | Session::Ended(..) => {
                return FtmHeard::Stale;
            }
        };
        if from != peer {
            return FtmHeard::Foreign;
        }
        let heard = match session {
            _ if until <= now => Err(FtmEnd::Failed(FtmFailure::TimedOut)),
            Session::Measures {
                granted, pending, ..
            } => follows(measurement, granted, pending, samples, local),
            _ => match begins(measurement, policy) {
                Ok(Some((granted, token))) => {
                    *session = Session::Measures {
                        peer,
                        granted,
                        until,
                        pending: Pending {
                            token,
                            local,
                            follow_up: None,
                        },
                        request,
                    };
                    Ok(FtmHeard::Granted)
                }
                Ok(None) => Ok(FtmHeard::Stale),
                Err(end) => Err(end),
            },
        };
        heard.unwrap_or_else(|end| {
            *session = Session::Ended(peer, end, request);
            FtmHeard::Ended
        })
    }
}

const fn violation(violation: FtmViolation) -> FtmEnd {
    FtmEnd::Failed(FtmFailure::Violation(violation))
}

/// The first frame of a session under `policy`: what the peer grants and the frame's token. `None`: it
/// follows another, so it is of no session that waits.
///
/// # Errors
///
/// How the session ends with it.
fn begins<const SAMPLES: usize>(
    measurement: &FtmMeasurement<'_>,
    policy: &FtmPolicy<SAMPLES>,
) -> Result<Option<(FtmAllocation, FtmDialogToken)>, FtmEnd> {
    if measurement.follow_up.is_some() {
        return Ok(None);
    }
    let granted = match measurement.response {
        Some(FtmResponse::Granted(granted)) => granted,
        Some(FtmResponse::Incapable) => return Err(FtmEnd::Failed(FtmFailure::PeerIncapable)),
        Some(FtmResponse::Failed(after)) => {
            return Err(FtmEnd::Failed(FtmFailure::PeerFailed(after)));
        }
        None => return Err(violation(FtmViolation::NoResponse)),
    };
    if !policy.admits(&granted) {
        return Err(violation(FtmViolation::OtherSession));
    }
    match measurement.dialog_token {
        None => Err(FtmEnd::Complete(granted)),
        Some(_) if granted.ftms_per_burst.exchanges() == 0 => {
            Err(violation(FtmViolation::TooManyFrames))
        }
        Some(token) => Ok(Some((granted, token))),
    }
}

/// A frame behind the first of a session that was `granted`, the last with a token `pending`.
///
/// # Errors
///
/// How the session ends with it.
fn follows<const SAMPLES: usize>(
    measurement: &FtmMeasurement<'_>,
    granted: &FtmAllocation,
    pending: &mut Pending,
    samples: &mut Vec<FtmExchange, SAMPLES>,
    local: FtmLocalTimes,
) -> Result<FtmHeard, FtmEnd> {
    let FtmMeasurement {
        dialog_token,
        follow_up,
        response,
        ..
    } = *measurement;
    // The first frame again: it alone says what is granted, and follows none.
    let first_again = pending.follow_up.is_none()
        && follow_up.is_none()
        && dialog_token.is_some()
        && response == Some(FtmResponse::Granted(*granted));
    if response.is_some() && !first_again {
        return Err(violation(FtmViolation::OtherResponse));
    }
    if dialog_token == Some(pending.token) && follow_up == pending.follow_up {
        return Ok(FtmHeard::Duplicate);
    }
    let exchange = follow_up.filter(|peer| peer.token == pending.token);
    let heard = match (follow_up, dialog_token) {
        // The last frame of a session names no token; with no follow-up either it says that alone.
        (None, None) => return Err(FtmEnd::Complete(*granted)),
        (None, Some(_)) if first_again => FtmHeard::Granted,
        (Some(_), _) if exchange.is_some() => FtmHeard::Exchange,
        // The peer sends a frame again as it was but for its token.
        (Some(_), Some(_)) if follow_up == pending.follow_up => FtmHeard::Repeated,
        (None | Some(_), _) => return Ok(FtmHeard::Stale),
    };
    if let Some(token) = dialog_token {
        in_sequence(pending.token, token)?;
    }
    if let Some(peer) = exchange {
        // The last exchange has its times in the last frame, which has no token.
        let most = usize::from(granted.ftms_per_burst.exchanges())
            .saturating_sub(usize::from(dialog_token.is_some()));
        let exchange = FtmExchange {
            peer,
            local: pending.local,
        };
        if samples.len() >= most || samples.push(exchange).is_err() {
            return Err(violation(FtmViolation::TooManyFrames));
        }
    }
    let Some(token) = dialog_token else {
        return Err(FtmEnd::Complete(*granted));
    };
    *pending = Pending {
        token,
        local,
        follow_up,
    };
    Ok(heard)
}

/// The tokens of a session's frames go up by one (IEEE Std 802.11-2024, 11.21.6.4.2.1).
fn in_sequence(last: FtmDialogToken, actual: FtmDialogToken) -> Result<(), FtmEnd> {
    let expected = last.next();
    if actual == expected {
        return Ok(());
    }
    Err(violation(FtmViolation::TokenOutOfSequence {
        expected,
        actual,
    }))
}

#[cfg(test)]
mod tests;
