//! Data A-MPDU limits and the retry policy under the station's transmit
//! Block Ack agreements.
//!
//! [`PpduLimit`] bounds one A-MPDU in subframes and octets at its rate and
//! within its time on the air, so a frame joins by one addition and one
//! comparison. [`AggregateRetry`] is how often a frame a BlockAck missed is
//! retried.

use oer_portable_time_values::Duration;
use oer_protocols_ieee80211_contracts_lower_mac::{ChainLength, PhyRate};
use oer_protocols_ieee80211_wire::ampdu::PsduOctets;

/// MEASURE (`tasks/750`, W): the bound at the rate's own width.
pub static MEASURE_OWN_WIDTH: core::sync::atomic::AtomicBool =
    core::sync::atomic::AtomicBool::new(false);

/// The most one aggregate takes: subframes, and octets with delimiters and
/// padding. The octets hold the length limits and the time limit at once,
/// computed as the aggregate is published, at the rate it goes at.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct PpduLimit {
    subframes: ChainLength,
    octets: PsduOctets,
}

impl PpduLimit {
    /// At most `subframes` subframes and
    /// `max_length` (the recipient's Maximum A-MPDU Length and the
    /// port's at `rate`, the lower), its PPDU lasting at most `air`; `None`
    /// bounds no time. A time in which no PPDU at the rate ends leaves no octet.
    ///
    /// The time is that of the PPDU at 20 MHz ([`PhyRate::at_20_mhz`]), whatever width `rate`
    /// names: the MAC may send it so, where the second channel is busy, and the aggregate is
    /// made before anybody knows. At its own width it is shorter then.
    pub(crate) fn new(
        subframes: ChainLength,
        max_length: PsduOctets,
        rate: PhyRate,
        air: Option<Duration>,
    ) -> Self {
        let octets = match air {
            None => max_length,
            Some(air) => match MEASURE_OWN_WIDTH.load(core::sync::atomic::Ordering::Relaxed) {
                true => rate,
                false => rate.at_20_mhz(),
            }
            .max_psdu_within(air)
            .map_or(PsduOctets::ZERO, |octets| octets.min(max_length)),
        };
        Self { subframes, octets }
    }

    /// The most subframes one aggregate takes.
    pub(crate) const fn subframes(&self) -> usize {
        self.subframes.get()
    }

    /// The longest aggregate in octets, delimiters and padding included.
    pub(crate) const fn octets(&self) -> PsduOctets {
        self.octets
    }
}

/// How often a missing member is retried: the composition's policy. How
/// long is its access category's MSDU lifetime, of the link's EDCA set.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AggregateRetry {
    /// Aggregates on the air a member may miss before it is dropped.
    pub attempts: u8,
}

#[cfg(test)]
mod tests {
    use super::*;

    use oer_protocols_ieee80211_wire::phy::{HtGuardInterval, HtMcs, HtRate, PpduBandwidth};

    fn mcs7() -> PhyRate {
        PhyRate::Ht(
            HtRate::new(
                HtMcs::new(7).unwrap(),
                PpduBandwidth::Mhz20,
                HtGuardInterval::Normal,
            )
            .unwrap(),
        )
    }

    /// The octets are the lower of the length and what the time holds at the
    /// rate; no time bounds by the length alone, and a time shorter than the
    /// rate's preamble leaves none.
    #[test]
    fn the_octets_are_the_lower_of_the_length_and_the_time() {
        let limit = |length, air: Option<u64>| {
            PpduLimit::new(
                ChainLength::constant::<64>(),
                PsduOctets::new(length),
                mcs7(),
                air.map(Duration::from_micros),
            )
            .octets()
            .get()
        };
        // 1 504 us less 42 us of preamble and signal extension: 365 symbols
        // of 260 bits, less SERVICE and tail.
        assert_eq!(limit(65_535, Some(1_504)), (365 * 260 - 22) / 8);
        assert_eq!(limit(4_095, Some(1_504)), 4_095);
        assert_eq!(limit(65_535, None), 65_535);
        assert_eq!(limit(65_535, Some(30)), 0);
    }

    /// An aggregate at 40 MHz takes what the same rate sends in the time at 20 MHz.
    #[test]
    fn the_time_bounds_a_wide_aggregate_as_the_narrow_one() {
        let wide = PhyRate::Ht(
            HtRate::new(
                HtMcs::new(7).unwrap(),
                PpduBandwidth::Mhz40,
                HtGuardInterval::Normal,
            )
            .unwrap(),
        );
        for air in [1_504, 5_484].map(Duration::from_micros) {
            let limit = |rate| {
                PpduLimit::new(
                    ChainLength::constant::<64>(),
                    PsduOctets::new(65_535),
                    rate,
                    Some(air),
                )
            };
            assert_eq!(limit(wide), limit(mcs7()));
            assert!(limit(wide).octets() < wide.max_psdu_within(air).unwrap());
        }
    }
}
