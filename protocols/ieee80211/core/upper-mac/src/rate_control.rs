//! The choice of data rates to one peer, and what its exchanges teach it.
//!
//! Which rate a data frame is first sent at is decided above the lower-MAC
//! port, for every role alike. [`RateControl`] is the seam: a station keeps
//! one controller for its access point, an access point one per associated
//! station; each asks its controller for the plan of an MPDU sent alone and the rate of an
//! A-MPDU, and gives it every exchange's outcome. The controller is an
//! integrator's policy: the Espressif controller of
//! `oer-soc-espressif-family-radio-ieee80211-policy::rate_control` adapts as the vendor does.

use core::num::NonZeroU16;

use oer_portable_time_values::Instant;
use oer_protocols_ieee80211_contracts_lower_mac::{
    AckSnr, AggregateEnd, AggregateOutcome, BlockAckSnr, LinkMetric, RateSample, RateSupport,
    RetryPlan, SingleOutcome, Snr, SnrSample, TxOutcome, Width,
};
use {crate::phy_mode::PeerFormat, oer_protocols_ieee80211_wire::phy::PhyRate};

mod legacy;
pub use legacy::NegotiatedLegacyRates;

/// What a controller knows of the peer it sends to: its legacy rates, and what it
/// receives in the format of the link.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RatePeer {
    /// Every supported non-HT rate of the association, including non-basic
    /// rates and the Extended Supported Rates element. Control and retry
    /// fallback must remain within this nonempty set even on an HT/HE link.
    pub legacy_rates: NegotiatedLegacyRates,
    pub format: PeerFormat,
}

/// Whether the peer acknowledged an MPDU whose transmission count is known.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MpduOutcome {
    /// The expected ACK arrived.
    Acknowledged,
    /// The exchange ended without the expected ACK.
    Unacknowledged,
}

/// A BlockAck observation of at least one attempted MPDU.
///
/// Acknowledgements cannot exceed attempts. Only [`Self::new`] constructs
/// this proof, before a controller's rate or SNR state changes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BlockAckTally {
    attempted: NonZeroU16,
    acknowledged: u16,
}

/// A BlockAck count that exceeds the number of attempted MPDUs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ExcessAcknowledgements {
    /// The nonzero number of attempted MPDUs.
    pub attempted: NonZeroU16,
    /// The impossible number of acknowledgements.
    pub acknowledged: u16,
}

impl BlockAckTally {
    /// Validate the counts of one completed aggregate observation.
    pub const fn new(
        attempted: NonZeroU16,
        acknowledged: u16,
    ) -> Result<Self, ExcessAcknowledgements> {
        if acknowledged > attempted.get() {
            return Err(ExcessAcknowledgements {
                attempted,
                acknowledged,
            });
        }
        Ok(Self {
            attempted,
            acknowledged,
        })
    }

    /// How many MPDUs were attempted, including unacknowledged ones.
    pub const fn attempted(self) -> NonZeroU16 {
        self.attempted
    }

    /// How many of the attempted MPDUs were acknowledged.
    pub const fn acknowledged(self) -> u16 {
        self.acknowledged
    }
}

/// The profile that a peer's sounding reports go at.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SoundingReport {
    /// A good link: the lowest index of a high-throughput format.
    LowestIndex,
    /// A bad link to a peer that takes both: HE with DCM, in the extended-range
    /// format.
    DcmExtendedRange,
    /// A bad link otherwise: OFDM at 6 Mb/s.
    Ofdm6M,
}

/// The rates of the network's data to one linked peer: made with the link and ended
/// with it.
///
/// - **Being asked changes nothing.** A rate moves at the end of an exchange and
///   nowhere else.
/// - **It is asked with the width that may go now**, which is a fact of the moment
///   and none of the link: the channel and the network's rules may leave 20 MHz to a
///   link made at 40. The answer has the same MCS at either.
/// - **Every controller learns of aggregates**, that of a link without them too: such
///   a link's lessons never come, and nothing has to refuse them.
///
/// What an end teaches is read here once, for every policy ([`Self::alone_settled`],
/// [`Self::aggregate_settled`]).
///
/// A zero-count observation cannot reach a controller:
///
/// ```compile_fail,E0308
/// use oer_protocols_ieee80211_core_upper_mac::rate_control::{MpduOutcome, RateControl};
/// fn empty<C: RateControl>(
///     control: &mut C,
///     now: oer_portable_time_values::Instant,
/// ) {
///     control.alone_ended(now, 0, MpduOutcome::Acknowledged, None);
/// }
/// ```
///
/// A caller carries checked counts and an explicit outcome:
///
/// ```
/// use core::num::NonZeroU16;
/// use oer_protocols_ieee80211_contracts_lower_mac::Snr;
/// use oer_protocols_ieee80211_core_upper_mac::rate_control::{
///     BlockAckTally, MpduOutcome, RateControl,
/// };
/// fn observe<C: RateControl>(
///     control: &mut C,
///     now: oer_portable_time_values::Instant,
/// ) {
///     let snr = Some(Snr::new(30));
///     control.alone_ended(now, NonZeroU16::MIN, MpduOutcome::Acknowledged, snr);
///     let tally = BlockAckTally::new(NonZeroU16::MIN, 1).unwrap();
///     control.aggregate_ended(now, tally, snr);
/// }
/// ```
pub trait RateControl: Sized + 'static {
    /// What the integrator configures every peer's controller with.
    type Config: Copy;

    /// The controller of `peer`, over a port that sends `port`, whose signal over the noise floor
    /// was `link_metric` in the frame that made the link (the station's Association
    /// Response, or the access point's Association Request).
    ///
    /// It is a value: who holds the link has it as a part of that, and there is no place for it
    /// before the link is there.
    fn new(
        config: Self::Config,
        peer: &RatePeer,
        port: &RateSupport,
        link_metric: LinkMetric,
    ) -> Self;

    /// The plan of a data MPDU sent alone, `width` wide at the most.
    fn alone(&self, width: Width) -> RetryPlan<PhyRate>;

    /// The rate of an A-MPDU, `width` wide at the most.
    fn aggregate(&self, width: Width) -> PhyRate;

    /// The profile of the peer's sounding reports.
    fn report(&self) -> SoundingReport;

    /// A data MPDU's exchange ended at `now` after `attempts` transmissions, with
    /// `outcome` and the response's SNR where it was measured.
    fn alone_ended(
        &mut self,
        now: Instant,
        attempts: NonZeroU16,
        outcome: MpduOutcome,
        snr: Option<Snr>,
    );

    /// An A-MPDU's exchange ended at `now` with checked counts and its BlockAck's SNR
    /// where it was measured.
    fn aggregate_ended(&mut self, now: Instant, tally: BlockAckTally, snr: Option<Snr>);

    /// What the settled `outcome` of an MPDU sent alone teaches. One that never went on
    /// the air, or whose end is not known or says nothing of the channel, teaches nothing.
    fn alone_settled<A: AckSnr, D>(&mut self, now: Instant, outcome: &SingleOutcome<A, D>) {
        let (air, outcome, snr) = match outcome.rate_sample() {
            Some(RateSample::Acked { air, ack }) => {
                (air, MpduOutcome::Acknowledged, measured(ack.snr_sample()))
            }
            // A frame that solicited no response went out, which is all it asked for.
            Some(RateSample::Unsolicited(air)) => (air, MpduOutcome::Acknowledged, None),
            Some(RateSample::Unanswered(air)) => (air, MpduOutcome::Unacknowledged, None),
            None => return,
        };
        self.alone_ended(now, air.transmissions, outcome, snr);
    }

    /// What the settled `outcome` of an A-MPDU teaches, `tally` its MPDUs that went and
    /// those the BlockAck acknowledged, none without a BlockAck. One that never went on
    /// the air teaches nothing.
    fn aggregate_settled<B: BlockAckSnr, D>(
        &mut self,
        now: Instant,
        tally: BlockAckTally,
        outcome: &AggregateOutcome<B, D>,
    ) {
        let snr = match outcome {
            TxOutcome::Ended(AggregateEnd::Delivered { ack, .. }) => measured(ack.snr_sample()),
            TxOutcome::Ended(AggregateEnd::AckTimeout(_) | AggregateEnd::CtsTimeout(Some(_))) => {
                None
            }
            TxOutcome::Ended(_)
            | TxOutcome::Expired { .. }
            | TxOutcome::Withdrawn(_)
            | TxOutcome::Indeterminate(_) => return,
        };
        self.aggregate_ended(now, tally, snr);
    }
}

const fn measured(sample: SnrSample) -> Option<Snr> {
    match sample {
        SnrSample::Measured(snr) => Some(snr),
        SnrSample::Unmeasured => None,
    }
}

#[cfg(any(test, feature = "test-support"))]
use oer_protocols_ieee80211_contracts_lower_mac::{Protection, RetryStage};

/// The controller of a test that has no question about rates: everything goes at the rate it was
/// made with, once.
#[cfg(any(test, feature = "test-support"))]
#[derive(Clone, Copy, Debug)]
pub struct OneRate(PhyRate);

#[cfg(any(test, feature = "test-support"))]
impl OneRate {
    /// A peer without HT, of the rates 6 and 24 Mb/s: always one.
    pub fn peer() -> Option<RatePeer> {
        Some(RatePeer {
            legacy_rates: NegotiatedLegacyRates::from_rate_elements(&[12, 48], &[])?,
            format: PeerFormat::NonHt,
        })
    }
}

#[cfg(any(test, feature = "test-support"))]
impl RateControl for OneRate {
    type Config = PhyRate;

    fn new(rate: PhyRate, _: &RatePeer, _: &RateSupport, _: LinkMetric) -> Self {
        Self(rate)
    }

    fn alone(&self, _: Width) -> RetryPlan<PhyRate> {
        RetryPlan::new(RetryStage {
            rate: self.0,
            transmissions: core::num::NonZeroU8::MIN,
            protection: Protection::None,
        })
    }

    fn aggregate(&self, _: Width) -> PhyRate {
        self.0
    }

    fn report(&self) -> SoundingReport {
        SoundingReport::Ofdm6M
    }

    fn alone_ended(&mut self, _: Instant, _: NonZeroU16, _: MpduOutcome, _: Option<Snr>) {}

    fn aggregate_ended(&mut self, _: Instant, _: BlockAckTally, _: Option<Snr>) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn block_ack_counts_are_checked_before_the_controller_observes_them() {
        for attempts in [
            NonZeroU16::MIN,
            NonZeroU16::new(64).unwrap(),
            NonZeroU16::MAX,
        ] {
            for acknowledged in [0, attempts.get()] {
                let tally = BlockAckTally::new(attempts, acknowledged).unwrap();
                assert_eq!(tally.attempted(), attempts);
                assert_eq!(tally.acknowledged(), acknowledged);
            }
        }
        assert_eq!(
            BlockAckTally::new(NonZeroU16::MIN, 2),
            Err(ExcessAcknowledgements {
                attempted: NonZeroU16::MIN,
                acknowledged: 2
            })
        );
    }
}
