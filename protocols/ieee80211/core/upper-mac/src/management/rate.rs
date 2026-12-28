//! The rate of the frames that are not the network's data: management, EAPOL and
//! group frames go by the standard's rule over the basic rates, for every policy of
//! data rates alike.

use oer_protocols_ieee80211_contracts_lower_mac::Band;
use oer_protocols_ieee80211_wire::phy::LegacyRate;

use crate::protection::BasicRates;

/// Lowest management/group rate admitted by the band and BSS basic set.
///
/// Before a BSS is known, 2.4 GHz uses DSSS 1 Mb/s and 5 GHz uses OFDM
/// 6 Mb/s. A known set is authoritative: an empty or band-incompatible
/// set refuses transmission rather than introducing an unadvertised rate.
/// DSSS/CCK rates use the long preamble supplied by [`BasicRates`].
pub fn management_rate(band: Band, basic_rates: Option<&BasicRates>) -> Option<LegacyRate> {
    match basic_rates {
        None => Some(match band {
            Band::Ghz2_4 => LegacyRate::Dsss1M,
            Band::Ghz5 => LegacyRate::Ofdm6M,
        }),
        Some(rates) => rates
            .rates()
            .filter(|rate| band == Band::Ghz2_4 || rate.is_ofdm())
            .min_by_key(|rate| rate.data_rate()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_protocols_ieee80211_wire::phy::DsssPreamble;

    #[test]
    fn unknown_bss_uses_the_bands_lowest_rate() {
        assert_eq!(
            management_rate(Band::Ghz2_4, None),
            Some(LegacyRate::Dsss1M)
        );
        assert_eq!(management_rate(Band::Ghz5, None), Some(LegacyRate::Ofdm6M));
    }

    #[test]
    fn known_bss_uses_only_basic_rates_from_both_elements() {
        let basic = BasicRates::from_rate_elements(&[2, 0x84, 0x8b], &[0x8c, 0x98, 0xb0]);
        assert_eq!(
            management_rate(Band::Ghz2_4, Some(&basic)),
            Some(LegacyRate::Dsss2M(DsssPreamble::Long))
        );
        assert_eq!(
            management_rate(Band::Ghz5, Some(&basic)),
            Some(LegacyRate::Ofdm6M)
        );
    }

    #[test]
    fn ofdm_only_bss_never_introduces_one_megabit() {
        let basic = BasicRates::from_rate_elements(&[0x8c, 0x98, 0xb0], &[]);
        for band in [Band::Ghz2_4, Band::Ghz5] {
            assert_eq!(
                management_rate(band, Some(&basic)),
                Some(LegacyRate::Ofdm6M)
            );
        }
        let basic = BasicRates::from_rate_elements(&[0x98, 0xb0], &[]);
        assert_eq!(
            management_rate(Band::Ghz2_4, Some(&basic)),
            Some(LegacyRate::Ofdm12M)
        );
    }

    #[test]
    fn minimum_is_numeric_across_cck_and_ofdm() {
        let basic = BasicRates::from_rate_elements(&[0x96, 0x8c], &[]);
        assert_eq!(
            management_rate(Band::Ghz2_4, Some(&basic)),
            Some(LegacyRate::Ofdm6M)
        );
    }

    #[test]
    fn unusable_known_set_does_not_fall_back() {
        assert_eq!(
            management_rate(Band::Ghz2_4, Some(&BasicRates::EMPTY)),
            None
        );
        let dsss = BasicRates::from_rate_elements(&[0x82, 0x84], &[]);
        assert_eq!(management_rate(Band::Ghz5, Some(&dsss)), None);
    }
}
