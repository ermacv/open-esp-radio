//! The nonempty legacy-rate set carried from association into rate selection.

use oer_portable_values_bounded::{Member, Set};
use oer_protocols_ieee80211_wire::phy::LegacyRate;
use oer_protocols_ieee80211_wire::rates::{RateSelection, SupportedRate, of_rate_elements};

/// All legacy rates admitted by an association. Unlike
/// [`BasicRates`](crate::protection::BasicRates), this
/// includes rates without the basic bit. Construction requires at least one
/// recognized rate; an empty advertisement cannot imply OFDM support.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NegotiatedLegacyRates {
    set: Set<SupportedRate>,
    /// Always a member, so selection never needs an out-of-set fallback.
    first: LegacyRate,
    /// [`Self::constrain`] of each [`SupportedRate`], by its place;
    /// `None` where the rate is admitted and keeps its preamble. Rate plans
    /// constrain every retry stage, so this is read, not computed.
    constrained: [Option<LegacyRate>; <SupportedRate as Member>::ALL.len()],
}

impl NegotiatedLegacyRates {
    /// Read Supported Rates and Extended Supported Rates element bodies.
    /// The caller supplies the association's common rates. Entries naming
    /// membership selectors or unsupported encodings do not name legacy rates.
    pub fn from_rate_elements(supported: &[u8], extended: &[u8]) -> Option<Self> {
        let set = of_rate_elements(supported, extended, RateSelection::All);
        Self::of_set(set)
    }

    /// Those of them that are `carried`: sent by the port on its channel. `None` when none
    /// is, and there is no link at all.
    pub fn carried(self, carried: impl Fn(LegacyRate) -> bool) -> Option<Self> {
        let carried = self.set.members().filter(|rate| carried(rate.rate()));
        Self::of_set(Set::of_each(carried))
    }

    /// The rates of `set`; `None` of an empty one.
    pub fn of_set(set: Set<SupportedRate>) -> Option<Self> {
        let first = set.members().next()?.rate();
        let mut constrained = [None; <SupportedRate as Member>::ALL.len()];
        for (slot, rate) in constrained
            .iter_mut()
            .zip(<SupportedRate as Member>::ALL.iter().map(|row| row.rate()))
        {
            let chosen = constrain_in(set, first, rate);
            *slot = (chosen.data_rate() != rate.data_rate()).then_some(chosen);
        }
        Some(Self {
            set,
            first,
            constrained,
        })
    }

    /// Every admitted rate, with the long preamble for DSSS/CCK.
    pub fn rates(self) -> impl Iterator<Item = LegacyRate> {
        self.set.members().map(SupportedRate::rate)
    }

    /// Support is independent of the separately negotiated DSSS preamble.
    pub fn contains(self, rate: LegacyRate) -> bool {
        self.rates()
            .any(|candidate| candidate.data_rate() == rate.data_rate())
    }

    /// The slowest admitted rate: where every rate walk ends, as its last
    /// stage, DSSS 1 Mb/s, is constrained to this set. Supported non-basic
    /// rates count as the basic ones do, so a set of 6 Mb/s supported and
    /// 12 Mb/s basic ends at 6 Mb/s, and an OFDM-only set never at DSSS.
    pub fn slowest(self) -> LegacyRate {
        self.constrain(LegacyRate::Dsss1M)
    }

    /// Whether a legacy association can use an ERP-OFDM schedule.
    pub fn has_ofdm(self) -> bool {
        self.rates().any(LegacyRate::is_ofdm)
    }

    /// The fastest admitted rate no faster than `proposed`, or the slowest
    /// admitted rate if all exceed it. An already admitted rate keeps its
    /// selected preamble; another DSSS/CCK rate uses the long preamble.
    pub fn constrain(self, proposed: LegacyRate) -> LegacyRate {
        let speed = proposed.data_rate();
        <SupportedRate as Member>::ALL
            .iter()
            .position(|row| row.rate().data_rate() == speed)
            .and_then(|index| self.constrained.get(index).copied())
            .map_or_else(
                || constrain_in(self.set, self.first, proposed),
                |chosen| chosen.unwrap_or(proposed),
            )
    }
}

/// The fastest rate of `set` no faster than `proposed`, or its slowest if
/// all exceed it; `proposed` itself when admitted. One pass, each the first
/// of equals.
fn constrain_in(set: Set<SupportedRate>, first: LegacyRate, proposed: LegacyRate) -> LegacyRate {
    let wanted = proposed.data_rate();
    let mut slowest = first;
    let mut fastest_below: Option<LegacyRate> = None;
    for rate in set.members().map(SupportedRate::rate) {
        let speed = rate.data_rate();
        if speed == wanted {
            return proposed;
        }
        if speed < slowest.data_rate() {
            slowest = rate;
        }
        if speed < wanted && fastest_below.is_none_or(|best| speed > best.data_rate()) {
            fastest_below = Some(rate);
        }
    }
    fastest_below.unwrap_or(slowest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_protocols_ieee80211_wire::phy::DsssPreamble;

    /// The association's floor is its slowest data rate, non-basic rates
    /// included and the basic bit ignored.
    #[test]
    fn the_slowest_rate_counts_supported_non_basic_rates() {
        // 6 Mb/s supported, 12 Mb/s basic: 6.
        let rates = NegotiatedLegacyRates::from_rate_elements(&[0x0c, 0x98], &[]).unwrap();
        assert_eq!(rates.slowest(), LegacyRate::Ofdm6M);
        // An OFDM-only access point on 2.4 GHz: never DSSS.
        let ofdm =
            NegotiatedLegacyRates::from_rate_elements(&[0x8c, 0x12, 0x98, 0x24], &[0x30]).unwrap();
        assert_eq!(ofdm.slowest(), LegacyRate::Ofdm6M);
        let basic_dsss =
            NegotiatedLegacyRates::from_rate_elements(&[0x82, 0x84, 0x0b, 0x16], &[0x0c]).unwrap();
        assert_eq!(basic_dsss.slowest(), LegacyRate::Dsss1M);
        let from_two = NegotiatedLegacyRates::from_rate_elements(&[0x84, 0x0c], &[]).unwrap();
        assert_eq!(from_two.slowest(), LegacyRate::Dsss2M(DsssPreamble::Long));
    }

    /// What the channel does not carry is no rate of the link: its floor is the slowest that
    /// is left, and with none left there is no link.
    #[test]
    fn only_what_the_channel_carries_is_a_links_rate() {
        let rates = NegotiatedLegacyRates::from_rate_elements(&[0x82, 0x84, 0x98], &[]).unwrap();
        let ofdm = rates.carried(LegacyRate::is_ofdm).unwrap();
        assert!(ofdm.rates().eq([LegacyRate::Ofdm12M]));
        assert_eq!(ofdm.slowest(), LegacyRate::Ofdm12M);
        assert_eq!(
            ofdm.constrain(LegacyRate::Dsss2M(DsssPreamble::Long)),
            LegacyRate::Ofdm12M
        );
        assert_eq!(rates.carried(|_| true), Some(rates));
        let dsss = NegotiatedLegacyRates::from_rate_elements(&[0x82, 0x84], &[]).unwrap();
        assert_eq!(dsss.carried(LegacyRate::is_ofdm), None);
    }

    #[test]
    fn selection_keeps_supported_nonbasic_and_extended_rates() {
        let rates =
            NegotiatedLegacyRates::from_rate_elements(&[0x82, 0x84, 0x96], &[0x0c, 0x30]).unwrap();
        assert_eq!(rates.rates().count(), 5);
        assert!(rates.contains(LegacyRate::Ofdm6M));
        assert!(rates.contains(LegacyRate::Ofdm24M));
        assert_eq!(rates.constrain(LegacyRate::Ofdm54M), LegacyRate::Ofdm24M);
        assert_eq!(rates.constrain(LegacyRate::Ofdm9M), LegacyRate::Ofdm6M);
        assert_eq!(
            rates.constrain(LegacyRate::Cck11M(DsssPreamble::Short)),
            LegacyRate::Cck11M(DsssPreamble::Short)
        );
        let single = NegotiatedLegacyRates::from_rate_elements(&[0x98], &[]).unwrap();
        assert_eq!(single.constrain(LegacyRate::Dsss1M), LegacyRate::Ofdm12M);
        assert!(NegotiatedLegacyRates::from_rate_elements(&[], &[]).is_none());
        assert!(NegotiatedLegacyRates::from_rate_elements(&[0xff, 0], &[0xfe]).is_none());
    }

    /// The former three-pass definition, which the single pass keeps.
    fn constrained(rates: NegotiatedLegacyRates, proposed: LegacyRate) -> LegacyRate {
        if rates.contains(proposed) {
            return proposed;
        }
        let slowest = rates.rates().fold(rates.first, |a, b| {
            if b.data_rate() < a.data_rate() { b } else { a }
        });
        rates
            .rates()
            .filter(|rate| rate.data_rate() <= proposed.data_rate())
            .fold(
                slowest,
                |a, b| if b.data_rate() > a.data_rate() { b } else { a },
            )
    }

    #[test]
    fn the_single_pass_selects_as_the_definition_for_every_set_and_rate() {
        let rows = <SupportedRate as Member>::ALL;
        let proposals = rows.iter().map(|row| row.rate()).chain([
            LegacyRate::Dsss2M(DsssPreamble::Short),
            LegacyRate::Cck5M5(DsssPreamble::Short),
            LegacyRate::Cck11M(DsssPreamble::Short),
        ]);
        let proposals: std::vec::Vec<LegacyRate> = proposals.collect();
        for bits in 1_u16..(1 << rows.len()) {
            let set = Set::of_each(
                rows.iter()
                    .enumerate()
                    .filter(|(place, _)| bits & (1 << place) != 0)
                    .map(|(_, row)| *row),
            );
            let rates = NegotiatedLegacyRates::of_set(set).unwrap();
            for &proposed in &proposals {
                assert_eq!(
                    rates.constrain(proposed),
                    constrained(rates, proposed),
                    "{bits:#x} {proposed:?}"
                );
            }
        }
    }
}
