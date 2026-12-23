//! Data A-MPDU limits and the retry policy under the station's transmit
//! Block Ack agreements.
//!
//! [`PpduLimit`] bounds one A-MPDU in subframes and octets at its rate and
//! within its time on the air, so a frame joins by one addition and one
//! comparison. [`AggregateRetry`] is how often a frame a BlockAck missed is
//! retried.

use oer_portable_time_values::Duration;
use oer_protocols_ieee80211_contracts_lower_mac::PhyRate;

/// The most subframes one data aggregate holds: the width of the port's
/// frame sets ([`FrameSet`](oer_protocols_ieee80211_contracts_lower_mac::FrameSet)).
pub const MAX_AGGREGATE: usize = 64;

/// The most one aggregate takes: subframes, and octets with delimiters and
/// padding. The octets hold the length limits and the time limit at once,
/// computed as the aggregate is published, at the rate it goes at.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct PpduLimit {
    subframes: usize,
    octets: u32,
}

impl PpduLimit {
    /// At most `subframes` subframes (and [`MAX_AGGREGATE`]) and
    /// `max_length` octets (the recipient's Maximum A-MPDU Length and the
    /// port's at `rate`, the lower), its PPDU at `rate` lasting at most
    /// `air`; `None` bounds no time. A time in which no PPDU at the rate
    /// ends leaves no octet.
    pub(crate) fn new(
        subframes: usize,
        max_length: u32,
        rate: PhyRate,
        air: Option<Duration>,
    ) -> Self {
        let octets = match air {
            None => max_length,
            Some(air) => rate
                .max_psdu_within(air)
                .map_or(0, |octets| octets.min(max_length)),
        };
        Self {
            subframes: subframes.min(MAX_AGGREGATE),
            octets,
        }
    }

    /// The most subframes one aggregate takes, at most [`MAX_AGGREGATE`].
    pub(crate) const fn subframes(&self) -> usize {
        self.subframes
    }

    /// The longest aggregate in octets, delimiters and padding included.
    pub(crate) const fn octets(&self) -> u32 {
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
                MAX_AGGREGATE,
                length,
                mcs7(),
                air.map(Duration::from_micros),
            )
            .octets()
        };
        // 1 504 us less 42 us of preamble and signal extension: 365 symbols
        // of 260 bits, less SERVICE and tail.
        assert_eq!(limit(65_535, Some(1_504)), (365 * 260 - 22) / 8);
        assert_eq!(limit(4_095, Some(1_504)), 4_095);
        assert_eq!(limit(65_535, None), 65_535);
        assert_eq!(limit(65_535, Some(30)), 0);
    }

    #[test]
    fn the_subframe_bound_is_at_most_the_ports_mask_width() {
        let subframes = |count| PpduLimit::new(count, 65_535, mcs7(), None).subframes();
        assert_eq!(subframes(3), 3);
        assert_eq!(subframes(MAX_AGGREGATE + 1), MAX_AGGREGATE);
    }
}
