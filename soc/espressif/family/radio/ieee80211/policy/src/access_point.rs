//! The Espressif access point's local advertisement: the capabilities,
//! rates and WMM parameters its beacons, probe responses and association
//! responses announce.
//!
//! SOURCE(esp32s31): the archive access point's reviewed profile
//! (`open-esp-radio-rs` da26f64c3,
//! `crates/roles/esp32s31/ieee80211/ap/src/profile.rs`), on which WPA2
//! stations associated on hardware: the legacy rates 1, 2, 5.5 and 11 Mbit/s basic with the OFDM set; the
//! vendor's WMM access-category parameters; ESS, Short Preamble and Short
//! Slot Time capability information.

use oer_portable_values_bounded::bits::U8;
use oer_protocols_ieee80211_contracts_lower_mac::Ieee80211Capabilities;
use oer_protocols_ieee80211_wire::{
    ap::profile::{Advertisement, LegacyRates},
    extensions::wmm::{TxopLimit, WmmAcParameters, WmmParameterSet},
};

use crate::station::ht_capabilities;

/// One access category's parameters.
const fn ac(
    aifsn: U8<4>,
    ecw_min: U8<4>,
    ecw_max: U8<4>,
    txop_limit: TxopLimit,
) -> WmmAcParameters {
    WmmAcParameters {
        admission_control_mandatory: false,
        aifsn,
        ecw_min,
        ecw_max,
        txop_limit,
    }
}

/// What an access point over a port of `K` announces, whose receive side has `BUFFERS` of a frame each and receives a
/// frame of `LONGEST` octets at the most: its HT capabilities are made of what the port does, as a
/// [station's](crate::station::ht_capabilities) are, so it says nothing that the port has not.
pub const fn advertisement<K: Ieee80211Capabilities, const BUFFERS: usize, const LONGEST: usize>()
-> Advertisement {
    const {
        let wmm = WmmParameterSet::new(
            U8::constant::<4>(),
            oer_protocols_ieee80211_wire::extensions::wmm::Uapsd::NotSupported,
            [
                ac(
                    U8::constant::<3>(),
                    U8::constant::<4>(),
                    U8::constant::<10>(),
                    TxopLimit::new(0),
                ),
                ac(
                    U8::constant::<7>(),
                    U8::constant::<4>(),
                    U8::constant::<10>(),
                    TxopLimit::new(0),
                ),
                ac(
                    U8::constant::<2>(),
                    U8::constant::<3>(),
                    U8::constant::<4>(),
                    TxopLimit::new(94),
                ),
                ac(
                    U8::constant::<2>(),
                    U8::constant::<2>(),
                    U8::constant::<3>(),
                    TxopLimit::new(47),
                ),
            ],
        );
        let Some(advertisement) = Advertisement::new(
            LegacyRates::DSSS_BASIC,
            ht_capabilities::<K, BUFFERS, LONGEST>(),
            wmm,
            // ESS, Short Preamble and Short Slot Time. Privacy follows the
            // access point's security.
            oer_protocols_ieee80211_wire::management::CapabilityInformation::from_bytes([
                0x21, 0x04,
            ]),
        ) else {
            panic!("the advertisement leaves Privacy to the security mode");
        };
        advertisement
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_portable_values_bounded::Set;
    use oer_protocols_ieee80211_contracts_lower_mac::{LowerMacCapabilities, RateSupport};
    use oer_protocols_ieee80211_testing_model::ModelCaps;
    use oer_protocols_ieee80211_wire::ht::{
        HtAmpduParameters, HtCapabilityInfo, HtLocalCapabilities,
    };

    /// A port of long guard intervals alone.
    struct Long;
    impl Ieee80211Capabilities for Long {
        const CAPS: LowerMacCapabilities = LowerMacCapabilities {
            rates: RateSupport {
                ht_short_guard: Set::EMPTY,
                ..ModelCaps::CAPS.rates
            },
            ..ModelCaps::CAPS
        };
    }

    /// An access point announces what its port and its buffers bear, by the vendor's own octets where they bear all of
    /// it: SM power save disabled, DSSS and CCK at 40 MHz, both short guard intervals, and an A-MPDU of 65 535 octets.
    #[test]
    fn an_access_point_says_what_its_port_does() {
        let says = |info, ampdu| {
            HtLocalCapabilities::new(
                HtCapabilityInfo::from_bytes(info),
                HtAmpduParameters::from_bytes([ampdu]),
            )
        };
        let whole = advertisement::<ModelCaps, 56, 4_928>();
        assert_eq!(whole.ht, says([0x6c, 0x10], 3));
        let less = advertisement::<Long, 6, 4_928>();
        assert_eq!(less.ht, says([0x0c, 0x10], 0));
    }
}
