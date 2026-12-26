//! The values of a transmission and of its completion.
//!
//! A single MPDU's publication is one transmission by what answers it
//! ([`Single`]): its rate. Its retries are the
//! engine's, by its plan ([`RetryPlan`]), which never crosses the port; its
//! one [`TxOutcome`] reports how the transmission ended. At which rate
//! it went its chain says ([`SingleWent`](crate::SingleWent),
//! [`AggregateWent`](crate::AggregateWent)).

use oer_portable_time_values::Duration;
use oer_protocols_ieee80211_wire::{phy::PhyRate, power::Snr, sequence::SequenceNumber};

/// The response that a transmission solicits, which the hardware waits for. A single's variant
/// says it ([`Single::response`]).
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum TxResponse {
    /// Nothing answers the frame.
    None,
    /// An individually addressed frame answered by an ACK.
    Ack,
    /// A BlockAckReq answered by a BlockAck, whose starting sequence and
    /// bitmap the completion reports.
    BlockAck,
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

/// Why a published MPDU's outcome cannot be established.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IndeterminateCause {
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

/// The SNR sample of a backend's ACK evidence, which its hardware may not
/// report for every accepted response: a property of the backend, as
/// [`SignalMetadata`](crate::SignalMetadata) is of its receive metadata. A
/// policy that needs it requires this trait of
/// [`TxTypes::Ack`](crate::TxTypes::Ack), and a backend
/// without it does not build with that policy.
pub trait AckSnr {
    /// The response's SNR sample.
    fn snr_sample(&self) -> SnrSample;
}

/// The SNR sample of a backend's BlockAck evidence for an aggregate, which
/// its hardware may not report for every accepted BlockAck: the evidence
/// type ([`TxTypes::BlockAck`](crate::TxTypes::BlockAck))
/// names why, and this trait splits it into a sample or none, with no
/// default value.
pub trait BlockAckSnr {
    /// The BlockAck's SNR sample.
    fn snr_sample(&self) -> SnrSample;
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
/// The response variant is the one the backend observed; which response the frame
/// solicited is the frame's kind, which this outcome does not carry. Each end says of itself whether
/// the MPDU was on the air: a delivery and an ACK timeout, once; the others, not.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SingleEnd<A, D> {
    /// It went, and the solicited response arrived, or the frame solicited none: that response.
    Delivered(SingleResponse<A>),
    /// It went and drew no ACK or BlockAck.
    AckTimeout,
    /// Its protection exchange drew no CTS: the MPDU did not go. No rate sample.
    CtsTimeout,
    /// Another queue of the port had its slot, or its protection exchange failed: the MPDU did not
    /// go. No rate sample.
    ContentionLimit,
    /// Coexistence denied the air, which the backend `D` tells apart: the MPDU did not go. No
    /// rate sample.
    AirDenied(D),
}

/// The known end of an aggregate's one transmission, with the backend's BlockAck
/// evidence `B` and lost-air evidence `D`. A delivered aggregate always
/// carries its BlockAck: an aggregate solicits one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AggregateEnd<B, D> {
    /// A BlockAck answered the aggregate.
    Delivered {
        /// The BlockAck's sequence window.
        report: BlockAckReport,
        /// The backend's evidence of the BlockAck.
        ack: B,
    },
    /// It went and drew no BlockAck.
    AckTimeout,
    /// Its protection exchange drew no CTS: no MPDU of it went.
    CtsTimeout,
    /// Another queue of the port had its slot, or its protection exchange failed: no MPDU of it
    /// went. No rate sample.
    ContentionLimit,
    /// Coexistence denied the air: no MPDU of it went. No rate sample.
    AirDenied(D),
}

/// The sole terminal of an admitted operation, beside its owned resources;
/// `E` is a single MPDU's [`SingleEnd`] or an aggregate's [`AggregateEnd`].
///
/// Rate selection ignores what was withdrawn, what is indeterminate and every end of an MPDU that did
/// not go. The next operation in the queue may proceed after every terminal.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TxOutcome<E> {
    /// The port took it back as it waited for the air: its lifetime ended, or the gate closes. Nothing
    /// of it went, so it is no attempt and no collision: its frames stay with their numbers, and
    /// the contention window is where it was.
    Withdrawn,
    /// The transmission has a known end.
    Ended(E),
    /// Whether it went is not known, and never will be: the engine retires its frames.
    Indeterminate(IndeterminateCause),
}

/// A single MPDU's terminal outcome.
pub type SingleOutcome<A, D> = TxOutcome<SingleEnd<A, D>>;
/// An aggregate's terminal outcome.
pub type AggregateOutcome<B, D> = TxOutcome<AggregateEnd<B, D>>;

impl<A, D> SingleOutcome<A, D> {
    /// Whether the frame was delivered.
    pub const fn is_delivered(&self) -> bool {
        matches!(self, Self::Ended(SingleEnd::Delivered(_)))
    }
}

/// The stages a retry plan holds at most.
pub const RETRY_STAGES: usize = 4;

/// A frame alone, by what answers it, which says at which rates it goes: `L` where nothing but a
/// non-HT rate may, `A` where any rate of the port may.
///
/// It is the one place that says what is solicited: the port reads no header, and nothing keeps
/// the answer beside the rate. A count of transmissions and the stages after this one are the
/// engine's plan's ([`RetryPlan`]) and do not cross the port.
///
/// A rate of any format goes with an ACK, and with nothing else:
///
/// ```compile_fail,E0308
/// # use oer_protocols_ieee80211_contracts_lower_mac::{PortRate, SingleAt};
/// fn alone<'t, K>(rate: PortRate<'t, K>) -> SingleAt<'t, K> { SingleAt::Unanswered(rate) }
/// ```
///
/// ```
/// # use oer_protocols_ieee80211_contracts_lower_mac::{LegacyPortRate, PortRate, SingleAt};
/// fn alone<'t, K>(rate: LegacyPortRate<'t, K>) -> SingleAt<'t, K> { SingleAt::Unanswered(rate) }
/// fn to_one<'t, K>(rate: PortRate<'t, K>) -> SingleAt<'t, K> { SingleAt::Acked(rate) }
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Single<L, A> {
    /// Nothing answers it: a frame to a group, or one that its sender awaits no ACK of. The MAC sends a non-HT
    /// frame so and waits for nothing. Whether an HT or an HE PPDU of one frame may go so was tried on no
    /// hardware: a sender that needs one (ESP-NOW's, a monitor's) runs it on a board first.
    Unanswered(L),
    /// An ACK answers it.
    Acked(A),
    /// A BlockAckReq: a BlockAck answers it, whose starting sequence and bitmap the completion
    /// reports.
    BlockAckReq(L),
}

/// A single at a rate that a port's channel carries, in the call `'t`.
pub type SingleAt<'t, K> = Single<crate::LegacyPortRate<'t, K>, crate::PortRate<'t, K>>;

impl<L, A> Single<L, A> {
    /// What it solicits.
    pub const fn response(&self) -> TxResponse {
        match self {
            Self::Unanswered(_) => TxResponse::None,
            Self::Acked(_) => TxResponse::Ack,
            Self::BlockAckReq(_) => TxResponse::BlockAck,
        }
    }

    /// The same with each rate as `legacy` or `any` makes it.
    pub fn map<M, B>(self, legacy: impl FnOnce(L) -> M, any: impl FnOnce(A) -> B) -> Single<M, B> {
        match self {
            Self::Unanswered(rate) => Single::Unanswered(legacy(rate)),
            Self::Acked(rate) => Single::Acked(any(rate)),
            Self::BlockAckReq(rate) => Single::BlockAckReq(legacy(rate)),
        }
    }
}

impl<T> Single<T, T> {
    /// What it holds, whatever answers it.
    pub fn held(self) -> T {
        match self {
            Self::Unanswered(held) | Self::Acked(held) | Self::BlockAckReq(held) => held,
        }
    }
}

impl Single<oer_protocols_ieee80211_wire::phy::LegacyRate, PhyRate> {
    /// The rate.
    pub fn rate(self) -> PhyRate {
        self.map(PhyRate::Legacy, |rate| rate).held()
    }
}

impl<'t, K> SingleAt<'t, K> {
    /// As it is published, in a BSS of `color`.
    pub fn in_bss(
        self,
        color: oer_protocols_ieee80211_wire::he::BssColor,
    ) -> crate::SinglePpdu<'t, K> {
        self.map(|rate| rate, |rate| rate.in_bss(color))
    }

    /// Its rate, plain.
    pub fn plain(self) -> Single<oer_protocols_ieee80211_wire::phy::LegacyRate, PhyRate> {
        self.map(|rate| rate.get(), |rate| rate.get())
    }
}

impl<K> crate::SinglePpdu<'_, K> {
    /// The single as it went behind `protection`, which the port keeps with its chain and tells at its end. It is no
    /// publication, and nothing makes one of it.
    pub fn went(&self, protection: Protection) -> crate::SingleWent {
        crate::SingleWent {
            single: self.map(|rate| rate.get(), |rate| rate.get()),
            protection,
        }
    }
}

/// One stage of a retry plan: a rate and the transmissions at it.
#[derive(Debug)]
pub struct RetryStage<R> {
    /// The rate of the stage's transmissions.
    pub rate: R,
    /// The transmissions at the rate.
    pub transmissions: core::num::NonZeroU8,
}

/// The retry plan of an individual frame: its stages in order, as the
/// rate table mac80211 hands its drivers. The plan is the engine's: it
/// sends the frame once a publication, at the stage its earlier
/// transmissions reach ([`Self::rate_at`]), keeps the frame's sequence
/// number and its place at the head of its queue between them, and gives
/// it up when the plan's transmissions ran out. The port sends once what it
/// is given ([`Single`]). A transmission without its ACK sets the Retry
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

    /// The rate of the transmission after `sent` transmissions, that of the stage whose run holds it;
    /// `None` when the plan's transmissions ran out.
    ///
    /// ```
    /// # use core::num::NonZeroU8;
    /// # use oer_protocols_ieee80211_contracts_lower_mac::{RetryPlan, RetryStage};
    /// let stage = |rate, transmissions| RetryStage {
    ///     rate,
    ///     transmissions: NonZeroU8::new(transmissions).unwrap(),
    /// };
    /// let plan = RetryPlan::new(stage('a', 2)).then(stage('b', 1)).ok().unwrap();
    /// let rates: Vec<_> = (0..4).map(|sent| plan.rate_at(sent)).collect();
    /// assert_eq!(rates, [Some('a'), Some('a'), Some('b'), None]);
    /// ```
    pub fn rate_at(&self, sent: u8) -> Option<R>
    where
        R: Copy,
    {
        let mut left = u16::from(sent);
        for stage in self.stages() {
            let run = u16::from(stage.transmissions.get());
            if left < run {
                return Some(stage.rate);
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
    /// # use oer_protocols_ieee80211_contracts_lower_mac::{RetryPlan, RetryStage};
    /// let stage = |rate, transmissions| RetryStage {
    ///     rate,
    ///     transmissions: NonZeroU8::new(transmissions).unwrap(),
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
        };
        RetryPlan {
            first: stage(&self.first),
            rest: self
                .rest
                .each_ref()
                .map(|cell| cell.as_ref().map(&mut stage)),
        }
    }

    /// Keep the stages whose rates `rate` accepts, in their original order.
    /// Each retained stage keeps its exact transmission count;
    /// `None` means every stage was refused.
    pub fn filter_map<S>(self, mut rate: impl FnMut(R) -> Option<S>) -> Option<RetryPlan<S>> {
        let mut accepted = core::iter::once(self.first)
            .chain(self.rest.into_iter().flatten())
            .filter_map(|stage| {
                Some(RetryStage {
                    rate: rate(stage.rate)?,
                    transmissions: stage.transmissions,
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
