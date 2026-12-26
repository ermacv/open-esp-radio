//! The values of a transmission and of its completion.
//!
//! A single MPDU's publication is one transmission at one stage
//! ([`TxStage`]): its rate and its protection. Its retries are the
//! engine's, by its plan ([`RetryPlan`]), which never crosses the port; its
//! one [`TxOutcome`] reports how the transmission ended and at which rate
//! it went. The header the caller encodes lives in a transmit buffer of the
//! port; the body, such as a network frame's payload, travels by
//! ownership as a [`TxBody`]. Whether the backend sends the body from its
//! owner's memory or copies it into its own is the backend's choice, not
//! the contract's.

use crate::FrameSet;
use core::num::NonZeroU16;
use oer_portable_time_values::Duration;
use oer_protocols_ieee80211_wire::sequence::SequenceNumber;

/// The response the attempt solicits, which the hardware waits for.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum TxResponse {
    /// Nothing answers the frame: a group-addressed frame, or an
    /// individually addressed one sent without acknowledgement where the
    /// backend's
    /// [`individual_no_ack`](crate::LowerMacCapabilities::individual_no_ack)
    /// covers the rate.
    None,
    /// An individually addressed frame answered by an ACK.
    Ack,
    /// A BlockAckReq answered by a BlockAck, whose starting sequence and
    /// bitmap the completion reports.
    BlockAck,
}

/// The end of an MPDU that an attempt carries by ownership: a network
/// frame's payload, which the caller does not copy.
///
/// The backend holds the body from the attempt's admission until the
/// [`crate::LowerMacTerminal::TxCompleted`] carries it back. A `Sent` MPDU
/// retains its body inside the returned buffer for retransmission;
/// [`crate::TxBufferPool::renew`] returns both memory and body. A fresh
/// returned MPDU gives its body back beside its memory, and each subframe of
/// an aggregate holds its own. Dropping a body is how
/// its owner learns it is no longer needed: a consumer that drops the
/// completion event drops its bodies, and a backend that discards an
/// attempt, as an uninstall does, drops them with it.
pub trait TxBody {
    /// The octets the MPDU ends with.
    fn bytes(&self) -> &[u8];
}

/// No body: the body type of a backend part that takes attempts whose
/// bodies its owner already placed, such as a driver behind a backend that
/// copies them.
impl TxBody for core::convert::Infallible {
    fn bytes(&self) -> &[u8] {
        match *self {}
    }
}

/// Medium protection sent ahead of the PPDU in the same attempt.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Protection {
    /// No RTS/CTS or CTS-to-self exchange before the PPDU.
    None,
    /// RTS/CTS exchange with the receiver.
    RtsCts {
        /// Legacy rate selected by the caller for RTS and CTS.
        rate: oer_protocols_ieee80211_wire::phy::LegacyRate,
    },
    /// CTS addressed to the transmitter itself.
    CtsToSelf {
        /// Legacy rate selected by the caller for CTS-to-self.
        rate: oer_protocols_ieee80211_wire::phy::LegacyRate,
    },
}

impl Protection {
    /// The legacy rate of the protection frame, if the attempt has one.
    pub const fn control_rate(self) -> Option<oer_protocols_ieee80211_wire::phy::LegacyRate> {
        match self {
            Self::None => None,
            Self::RtsCts { rate } | Self::CtsToSelf { rate } => Some(rate),
        }
    }
}

/// Transmit power of one attempt.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum TxPower {
    /// The backend's calibrated target power for the rate.
    Calibrated,
    /// At most this many dBm: the backend sends the calibrated target when
    /// that is lower. Accepted down to
    /// [`tx_power_ceiling_min_dbm`](crate::LowerMacCapabilities::tx_power_ceiling_min_dbm).
    MaxDbm(oer_protocols_ieee80211_wire::power::Dbm),
}

/// One hardware publication observed by a retry planner. This is not a
/// terminal of a port attempt: the backend carries its plan through to
/// [`TxOutcome`].
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum TxStatus {
    /// The PPDU went out and the solicited response, if any, arrived.
    Success,
    /// No ACK or BlockAck arrived.
    AckTimeout,
    /// The protection exchange drew no CTS.
    CtsTimeout,
    /// The attempt lost contention or collided before a response.
    Collision,
    /// Hardware timed out without a completion; the publication outcome
    /// is unknown. This ends the attempt as Indeterminate, never a retry.
    TimedOut,
    /// Hardware refused the attempt's key; whether anything went out is
    /// unknown. This ends the attempt as Indeterminate, never a retry.
    KeyRefused,
}

/// The BlockAck the recipient answered an A-MPDU or BlockAckReq with.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct BlockAckReport {
    /// The sequence number represented by bit zero of `bitmap`.
    pub start_sequence: SequenceNumber,
    /// Bit `n` acknowledges `start_sequence + n`.
    pub bitmap: u64,
}

impl BlockAckReport {
    /// Construct the observed compressed bitmap and its sequence origin.
    pub const fn new(start_sequence: SequenceNumber, bitmap: u64) -> Self {
        Self {
            start_sequence,
            bitmap,
        }
    }

    /// Positions of the 64-bit bitmap.
    pub const BITMAP_BITS: u16 = 64;
}

/// Why an admitted attempt was returned without publishing it again.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WithdrawCause {
    /// The transmit gate closed.
    GateClosed,
    /// The attempt's key is being removed.
    KeyRemoved,
    /// The port is being disabled.
    Disabled,
    /// The port refused the submission: a token of it was issued by an
    /// earlier installation ([`SubmitRefusal::StalePermission`](crate::SubmitRefusal::StalePermission)).
    StalePermission,
    /// The port could not publish the accepted attempt: a value of it (its
    /// length, rate, power, header) does not fit the backend's transmit
    /// path, so every later publication would refuse it too. Nothing of
    /// it reached the hardware; final for this attempt.
    Unpublishable,
}

/// Why a published MPDU's outcome cannot be established.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IndeterminateCause {
    /// Hardware timed out and no completion arrived before detachment.
    HardwareTimeout,
    /// Hardware refused the attempt's key.
    KeyRefused,
    /// The radio's stop ended the chain on the air: whether its frames
    /// went is not known.
    Aborted,
}

/// What transmissions cost by a backend's declared model, as air time:
/// for every publication that reached the air, its modelled PPDU duration,
/// one SIFS and its solicited response (an ACK or a BlockAck) at the
/// backend's declared response rate. It is an estimate of that model only:
/// AIFS, backoff, CCA waits and publications that never reached the air are
/// not in it, and it is neither a measured medium occupancy nor a frame's
/// service time. A transmission the hardware repeats inside one publication,
/// unseen by the backend, is not in it either: that the backend's
/// publications are its only transmissions is an unverified assumption.
///
/// [`Self::Unknown`] names a publication the model cannot describe; it is
/// never zero.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TxEstimate {
    /// The model's sum, a span of air time.
    Estimated(Duration),
    /// A publication outside the model, or a sum past the range of a
    /// [`Duration`].
    Unknown,
}

impl TxEstimate {
    /// Nothing reached the air.
    pub const NONE: Self = Self::Estimated(Duration::ZERO);

    /// Both: unknown when either is, or when the sum leaves the range of a
    /// [`Duration`].
    #[must_use]
    pub const fn add(self, other: Self) -> Self {
        match (self, other) {
            (Self::Estimated(a), Self::Estimated(b)) => match a.checked_add(b) {
                Some(sum) => Self::Estimated(sum),
                None => Self::Unknown,
            },
            _ => Self::Unknown,
        }
    }
}

/// The MPDU transmissions an attempt made, the first included, and the rate
/// of the last of them. It exists only when at least one went out.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Air {
    /// Exact MPDU transmission count; this is not a publication count.
    pub transmissions: NonZeroU16,
    /// The rate the last transmission went at.
    pub rate: crate::PhyRate,
}

/// The SNR sample of a backend's ACK evidence, which its hardware may not
/// report for every accepted response: a property of the backend, as
/// [`SignalMetadata`](crate::SignalMetadata) is of its receive metadata. A
/// policy that needs it requires this trait of
/// [`PortTypes::AckEvidence`](crate::PortTypes::AckEvidence), and a backend
/// without it does not build with that policy.
pub trait AckSnr {
    /// The response's SNR sample.
    fn snr_sample(&self) -> SnrSample;
}

/// The SNR sample of a backend's BlockAck evidence for an aggregate, which
/// its hardware may not report for every accepted BlockAck: the evidence
/// type ([`PortTypes::BlockAckEvidence`](crate::PortTypes::BlockAckEvidence))
/// names why, and this trait splits it into a sample or none, with no
/// default value.
pub trait BlockAckSnr {
    /// The BlockAck's SNR sample.
    fn snr_sample(&self) -> SnrSample;
}

/// The signal of a response over the noise, in dB, as a signed octet holds it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(transparent)]
pub struct Snr(i8);

impl Snr {
    /// `db` dB.
    pub const fn new(db: i8) -> Self {
        Self(db)
    }

    /// The dB.
    pub const fn db(self) -> i8 {
        self.0
    }
}

/// Whether a response carried an SNR measurement.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SnrSample {
    /// The backend measured the response's SNR.
    Measured(Snr),
    /// The backend has no measurement of this response.
    Unmeasured,
}

/// The solicited response of a delivered single MPDU, with the backend's
/// evidence `A` of it. A frame that solicits no response has no evidence.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SingleResponse<A> {
    /// The frame solicited no response: a group-addressed frame, or an
    /// individual one sent without acknowledgement.
    Unsolicited,
    /// An ACK answered the frame.
    Ack(A),
    /// A BlockAck answered a BlockAckReq.
    BlockAck {
        /// The BlockAck's sequence window.
        report: BlockAckReport,
        /// The backend's evidence of the response.
        ack: A,
    },
}

/// The known end of a single MPDU's one transmission, with the backend's
/// response evidence `A` and lost-air evidence `D`.
///
/// A delivery without a transmission is not representable. The response
/// variant is the one the backend observed; which response the frame
/// solicited is the frame's kind, which this outcome does not carry.
///
/// ```compile_fail,E0063
/// use oer_protocols_ieee80211_contracts_lower_mac::{SingleEnd, SingleResponse};
/// fn delivered() -> SingleEnd<(), ()> {
///     SingleEnd::Delivered { response: SingleResponse::Unsolicited }
/// }
/// ```
///
/// ```
/// use core::num::NonZeroU16;
/// use oer_protocols_ieee80211_contracts_lower_mac::{Air, PhyRate, SingleEnd, SingleResponse};
/// fn delivered(rate: PhyRate) -> SingleEnd<i8, ()> {
///     let air = Air { transmissions: NonZeroU16::MIN, rate };
///     SingleEnd::Delivered { air, response: SingleResponse::Ack(20) }
/// }
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SingleEnd<A, D> {
    /// The solicited response arrived, or the frame solicited none.
    Delivered {
        /// The transmissions it took.
        air: Air,
        /// The response that ended it.
        response: SingleResponse<A>,
    },
    /// The transmission drew no ACK or BlockAck.
    AckTimeout(Air),
    /// The protection exchange drew no CTS; `None` when the MPDU did not
    /// reach the air.
    CtsTimeout(Option<Air>),
    /// Internal contention exhausted the backend's budget. No rate sample.
    ContentionLimit(Option<Air>),
    /// Coexistence denied the air, which the backend `D` tells apart. No
    /// rate sample.
    AirDenied {
        /// The backend's evidence of the denial.
        denial: D,
        /// The transmissions made before it.
        air: Option<Air>,
    },
}

/// The known end of an aggregate's plan, with the backend's BlockAck
/// evidence `B` and lost-air evidence `D`. A delivered aggregate always
/// carries its BlockAck: an aggregate solicits one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AggregateEnd<B, D> {
    /// A BlockAck answered the aggregate.
    Delivered {
        /// The transmissions it took.
        air: Air,
        /// The BlockAck's sequence window.
        report: BlockAckReport,
        /// The backend's evidence of the BlockAck.
        ack: B,
    },
    /// The plan exhausted its BlockAck response budget.
    AckTimeout(Air),
    /// The plan exhausted its protection response budget; `None` when no
    /// MPDU of the attempt reached air.
    CtsTimeout(Option<Air>),
    /// Internal contention exhausted the backend's budget. No rate sample.
    ContentionLimit(Option<Air>),
    /// Coexistence denied the air. No rate sample.
    AirDenied {
        /// The backend's evidence of the denial.
        denial: D,
        /// The transmissions made before it.
        air: Option<Air>,
    },
}

/// One rate observation of an ended single MPDU.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RateSample<'a, A> {
    /// An ACK or a BlockAck answered the frame.
    Acked {
        /// The transmissions it took.
        air: Air,
        /// The backend's evidence of the response.
        ack: &'a A,
    },
    /// The frame solicited no response and went out.
    Unsolicited(Air),
    /// The plan ended without its response.
    Unanswered(Air),
}

impl<A, D> SingleEnd<A, D> {
    /// The end's radio-rate observation: none for contention exhaustion,
    /// lost air or a protection failure before any MPDU went out.
    pub const fn rate_sample(&self) -> Option<RateSample<'_, A>> {
        match self {
            Self::Delivered {
                air,
                response: SingleResponse::Unsolicited,
            } => Some(RateSample::Unsolicited(*air)),
            Self::Delivered {
                air,
                response: SingleResponse::Ack(ack) | SingleResponse::BlockAck { ack, .. },
            } => Some(RateSample::Acked { air: *air, ack }),
            Self::AckTimeout(air) | Self::CtsTimeout(Some(air)) => {
                Some(RateSample::Unanswered(*air))
            }
            Self::CtsTimeout(None) | Self::ContentionLimit(_) | Self::AirDenied { .. } => None,
        }
    }
}

/// The sole terminal of an admitted operation, beside its owned resources;
/// `E` is a single MPDU's [`SingleEnd`] or an aggregate's [`AggregateEnd`].
///
/// A hardware timeout is final: the backend does not republish the MPDU.
/// A completion already observed takes priority over the timeout. Only
/// `Ended` claims an exact transmission count; rate selection ignores
/// withdrawals, indeterminate outcomes, contention exhaustion and lost air.
/// The next operation in the queue may proceed after every terminal.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TxOutcome<E> {
    /// MSDUs aged before publication or retry.
    /// All owners return, including live subframes for re-formation.
    /// No attempt owned by hardware is aborted and no rate sample is made.
    Expired {
        /// Positions of expired MSDUs in the returned payload.
        msdus: FrameSet,
    },
    /// Lifecycle stopped the attempt before its plan ended; no transmission
    /// delivered it. ReturnedMpdu is Fresh if never published, otherwise Sent,
    /// retaining the original SN, PN and body. No rate sample.
    Withdrawn(WithdrawCause),
    /// The plan has a known result. Returned MPDUs are `Sent`.
    Ended(E),
    /// Final unknown outcome. Returned MPDUs are `Sent`; Data retires them.
    Indeterminate(IndeterminateCause),
}

/// A single MPDU's terminal outcome.
pub type SingleOutcome<A, D> = TxOutcome<SingleEnd<A, D>>;
/// An aggregate's terminal outcome.
pub type AggregateOutcome<B, D> = TxOutcome<AggregateEnd<B, D>>;

impl<A, D> SingleOutcome<A, D> {
    /// The outcome's radio-rate observation, when it ended with one.
    pub const fn rate_sample(&self) -> Option<RateSample<'_, A>> {
        match self {
            Self::Ended(end) => end.rate_sample(),
            Self::Expired { .. } | Self::Withdrawn(_) | Self::Indeterminate(_) => None,
        }
    }

    /// Whether the frame was delivered.
    pub const fn is_delivered(&self) -> bool {
        matches!(self, Self::Ended(SingleEnd::Delivered { .. }))
    }
}

/// The stages a retry plan holds at most.
pub const RETRY_STAGES: usize = 4;

/// One transmission's rate and protection: what a single MPDU's publication
/// is sent at. The port sends it once; a count of transmissions and the
/// stages after it are the engine's plan's ([`RetryPlan`]) and do not cross
/// the port.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TxStage<R> {
    /// The transmission's rate.
    pub rate: R,
    /// The control exchange that protects it.
    pub protection: Protection,
    /// The response the transmission solicits, as the engine knows it from
    /// the frame's receiver: the port reads no header.
    pub response: TxResponse,
}

impl<'t, K> TxStage<crate::PortRate<'t, K>> {
    /// The stage as a single is published at it, in a BSS of `color`.
    pub fn in_bss(
        self,
        color: oer_protocols_ieee80211_wire::he::BssColor,
    ) -> crate::SinglePpdu<'t, K> {
        TxStage {
            rate: self.rate.in_bss(color),
            protection: self.protection,
            response: self.response,
        }
    }
}

impl<K> crate::SinglePpdu<'_, K> {
    /// The single as it went, which the port keeps with its chain and tells at its end. It is no
    /// publication, and nothing makes one of it.
    pub const fn went(&self) -> crate::SingleWent {
        TxStage {
            rate: self.rate.get(),
            protection: self.protection,
            response: self.response,
        }
    }
}

/// One stage of a retry plan: a rate, the transmissions at it and their
/// protection.
#[derive(Debug)]
pub struct RetryStage<R> {
    /// The rate of the stage's transmissions.
    pub rate: R,
    /// The transmissions at the rate.
    pub transmissions: core::num::NonZeroU8,
    /// The control exchange that protects each of them.
    pub protection: Protection,
}

/// The retry plan of an individual frame: its stages in order, as the
/// rate table mac80211 hands its drivers. The plan is the engine's: it
/// sends the frame once a publication, at the stage its earlier
/// transmissions reach ([`Self::stage_at`]), keeps the frame's sequence
/// number and its place at the head of its queue between them, and gives
/// it up when the plan's transmissions ran out. The port sends once what it
/// is given ([`TxStage`]). A transmission without its ACK sets the Retry
/// bit, which stays; a CTS timeout before the MPDU went, or a collision,
/// sets nothing.
#[derive(Debug)]
pub struct RetryPlan<R> {
    /// The first stage: a plan always has one.
    first: RetryStage<R>,
    /// The stages after the first, in order. The occupied cells form a
    /// prefix, which every operation keeps; the array's length is the bound.
    rest: [Option<RetryStage<R>>; RETRY_STAGES - 1],
}

impl<R: Copy> Clone for RetryStage<R> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<R: Copy> Copy for RetryStage<R> {}
impl<R: Copy> Clone for RetryPlan<R> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<R: Copy> Copy for RetryPlan<R> {}

impl<R> RetryPlan<R> {
    /// The plan of `first` alone.
    pub fn new(first: RetryStage<R>) -> Self {
        Self {
            first,
            rest: core::array::from_fn(|_| None),
        }
    }

    /// The plan of `first` and those of `rest` that there are, in order: as many
    /// as a plan holds, so there is no refusal.
    pub fn of(first: RetryStage<R>, rest: [Option<RetryStage<R>>; RETRY_STAGES - 1]) -> Self {
        let mut stages = rest.into_iter().flatten();
        Self {
            first,
            rest: core::array::from_fn(|_| stages.next()),
        }
    }

    /// The plan with `stage` after its last.
    ///
    /// # Errors
    ///
    /// The plan and the stage, when the plan holds [`RETRY_STAGES`].
    pub fn then(mut self, stage: RetryStage<R>) -> Result<Self, (Self, RetryStage<R>)> {
        let unplaced = match self.rest.iter_mut().find(|cell| cell.is_none()) {
            Some(cell) => {
                *cell = Some(stage);
                None
            }
            None => Some(stage),
        };
        match unplaced {
            None => Ok(self),
            Some(stage) => Err((self, stage)),
        }
    }

    /// The stage of the transmission after `sent` transmissions, soliciting
    /// `response`: the stage whose run holds it, its rate and protection;
    /// `None` when the plan's transmissions ran out.
    ///
    /// ```
    /// # use core::num::NonZeroU8;
    /// # use oer_protocols_ieee80211_contracts_lower_mac::{Protection, RetryPlan, RetryStage, TxResponse};
    /// let stage = |rate, transmissions| RetryStage {
    ///     rate,
    ///     transmissions: NonZeroU8::new(transmissions).unwrap(),
    ///     protection: Protection::None,
    /// };
    /// let plan = RetryPlan::new(stage('a', 2)).then(stage('b', 1)).ok().unwrap();
    /// let rates: Vec<_> = (0..4).map(|sent| plan.stage_at(sent, TxResponse::Ack).map(|s| s.rate)).collect();
    /// assert_eq!(rates, [Some('a'), Some('a'), Some('b'), None]);
    /// ```
    pub fn stage_at(&self, sent: u8, response: TxResponse) -> Option<TxStage<R>>
    where
        R: Copy,
    {
        let mut left = u16::from(sent);
        for stage in self.stages() {
            let run = u16::from(stage.transmissions.get());
            if left < run {
                return Some(TxStage {
                    rate: stage.rate,
                    protection: stage.protection,
                    response,
                });
            }
            left = left.saturating_sub(run);
        }
        None
    }

    /// The first stage.
    pub const fn first(&self) -> &RetryStage<R> {
        &self.first
    }

    /// The plan past its first stage; `None` when that stage was its last.
    pub fn after_first(self) -> Option<Self> {
        let [second, third, fourth] = self.rest;
        Some(Self {
            first: second?,
            rest: [third, fourth, None],
        })
    }

    /// The first stage, by value: a frame of one rate takes it.
    pub fn into_first(self) -> RetryStage<R> {
        self.first
    }

    /// The stages in order.
    pub fn stages(&self) -> impl Iterator<Item = &RetryStage<R>> {
        core::iter::once(&self.first).chain(self.rest.iter().flatten())
    }

    /// The transmissions the plan makes at most.
    pub fn transmissions(&self) -> u16 {
        // Four stages of at most 255: no sum of them saturates.
        self.stages().fold(0_u16, |total, stage| {
            total.saturating_add(u16::from(stage.transmissions.get()))
        })
    }

    /// The plan's first `transmissions` transmissions: its stages in order,
    /// the last one cut and the ones after it dropped.
    ///
    /// ```
    /// # use core::num::NonZeroU8;
    /// # use oer_protocols_ieee80211_contracts_lower_mac::{Protection, RetryPlan, RetryStage, TxResponse};
    /// let stage = |rate, transmissions| RetryStage {
    ///     rate,
    ///     transmissions: NonZeroU8::new(transmissions).unwrap(),
    ///     protection: Protection::None,
    /// };
    /// let plan = RetryPlan::new(stage('a', 2)).then(stage('b', 3)).ok().unwrap();
    /// let plan = plan.then(stage('c', 25)).ok().unwrap();
    /// let cut = plan.limit(NonZeroU8::new(4).unwrap());
    /// let left: Vec<_> = cut.stages().map(|s| (s.rate, s.transmissions.get())).collect();
    /// assert_eq!(left, [('a', 2), ('b', 2)]);
    /// assert_eq!(cut.transmissions(), 4);
    /// // Each stage's rate turns; a refused one stops the plan.
    /// let numbers = cut.try_map(|rate| Ok::<_, char>(rate as u8)).unwrap();
    /// assert_eq!(numbers.stages().next().unwrap().rate, b'a');
    /// let refused = numbers.try_map(|rate| if rate == b'b' { Err(rate) } else { Ok(rate) });
    /// assert_eq!(refused.err(), Some(b'b'));
    /// ```
    pub fn limit(mut self, transmissions: core::num::NonZeroU8) -> Self {
        let first = self.first.transmissions.min(transmissions);
        // The budget left after the first stage; it only shrinks, so once a
        // stage is dropped every later one is too: the occupied cells stay a
        // prefix.
        // `first` is at most `transmissions`, so this is their difference.
        let mut left = transmissions.get().abs_diff(first.get());
        self.first.transmissions = first;
        for cell in &mut self.rest {
            let taken = cell
                .as_ref()
                .map_or(0, |stage| stage.transmissions.get().min(left));
            // `taken` is at most `left`.
            left = left.abs_diff(taken);
            match (cell.as_mut(), core::num::NonZeroU8::new(taken)) {
                (Some(stage), Some(taken)) => stage.transmissions = taken,
                (_, None) => *cell = None,
                (None, Some(_)) => {}
            }
        }
        self
    }

    /// Map each rate without changing the nonempty plan or its budget.
    pub fn map<S>(&self, mut rate: impl FnMut(&R) -> S) -> RetryPlan<S> {
        let mut stage = |stage: &RetryStage<R>| RetryStage {
            rate: rate(&stage.rate),
            transmissions: stage.transmissions,
            protection: stage.protection,
        };
        RetryPlan {
            first: stage(&self.first),
            rest: self
                .rest
                .each_ref()
                .map(|cell| cell.as_ref().map(&mut stage)),
        }
    }

    /// The plan with each stage protected by the exchange `protection`
    /// names for its rate; rates, counts and order unchanged.
    pub fn with_protection(self, mut protection: impl FnMut(&R) -> Protection) -> Self {
        let mut stage = |stage: RetryStage<R>| RetryStage {
            protection: protection(&stage.rate),
            ..stage
        };
        Self {
            first: stage(self.first),
            rest: self.rest.map(|cell| cell.map(&mut stage)),
        }
    }

    /// Keep the stages whose rates `rate` accepts, in their original order.
    /// Each retained stage keeps its exact transmission count and protection;
    /// `None` means every stage was refused.
    pub fn filter_map<S>(self, mut rate: impl FnMut(R) -> Option<S>) -> Option<RetryPlan<S>> {
        let mut accepted = core::iter::once(self.first)
            .chain(self.rest.into_iter().flatten())
            .filter_map(|stage| {
                Some(RetryStage {
                    rate: rate(stage.rate)?,
                    transmissions: stage.transmissions,
                    protection: stage.protection,
                })
            });
        let first = accepted.next()?;
        // Taking the first accepted stage leaves at most RETRY_STAGES - 1 of
        // the input's stages, one per cell: the zip places every one.
        let mut rest: [Option<RetryStage<S>>; RETRY_STAGES - 1] = core::array::from_fn(|_| None);
        for (cell, stage) in rest.iter_mut().zip(accepted) {
            *cell = Some(stage);
        }
        Some(RetryPlan { first, rest })
    }

    /// The plan with each stage's rate turned by `rate`, the stages and
    /// their transmissions kept.
    ///
    /// # Errors
    ///
    /// The first error `rate` returned.
    pub fn try_map<S, E>(self, mut rate: impl FnMut(R) -> Result<S, E>) -> Result<RetryPlan<S>, E> {
        let mut turn = |stage: RetryStage<R>| {
            Ok(RetryStage {
                rate: rate(stage.rate)?,
                transmissions: stage.transmissions,
                protection: stage.protection,
            })
        };
        let first = turn(self.first)?;
        let mut rest: [Option<RetryStage<S>>; RETRY_STAGES - 1] = core::array::from_fn(|_| None);
        for (cell, stage) in rest.iter_mut().zip(self.rest) {
            if let Some(stage) = stage {
                *cell = Some(turn(stage)?);
            }
        }
        Ok(RetryPlan { first, rest })
    }
}

#[cfg(test)]
mod tests;
