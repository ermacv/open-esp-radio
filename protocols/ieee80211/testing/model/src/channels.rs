//! The channels of a test's instance.

use oer_portable_values_bounded::bits::U8;
use oer_protocols_ieee80211_contracts_lower_mac::{
    Band, BssChannel, Channel, Ieee80211Capabilities,
};
use oer_protocols_ieee80211_wire::ap::profile::{Advertisement, LegacyRates, WmmParameters};
use oer_protocols_ieee80211_wire::extensions::wmm::{TxopLimit, Uapsd, WmmAcParameters};
use oer_protocols_ieee80211_wire::ht::{HtCapabilityInfo, HtLocalCapabilities};
use oer_protocols_ieee80211_wire::management::CapabilityInformation;
use oer_protocols_radio_regulatory::RegulatoryDomain;

/// An access point's advertisement of these rates.
const fn advertisement(rates: LegacyRates) -> Option<Advertisement> {
    let access = WmmAcParameters {
        admission_control_mandatory: false,
        aifsn: U8::constant::<3>(),
        ecw_min: U8::constant::<4>(),
        ecw_max: U8::constant::<10>(),
        txop_limit: TxopLimit::new(0),
    };
    let ht = HtLocalCapabilities::new(HtCapabilityInfo::from_bytes([0, 0]), 3, 0xff, 1);
    match WmmParameters::new(4, Uapsd::NotSupported, [access; 4]) {
        Some(wmm) => {
            let said = CapabilityInformation::from_bytes([1, 0]);
            Advertisement::new(rates, ht, wmm, said)
        }
        None => None,
    }
}

/// `channel` of an instance with an access point, whose advertisement is one of its band; `None` where
/// `domain` or `K` has it not.
pub fn bss_channel<K: Ieee80211Capabilities>(
    domain: &RegulatoryDomain,
    channel: Channel,
) -> Option<BssChannel<K>> {
    const GHZ2_4: Option<Advertisement> = advertisement(LegacyRates::new(
        [0x8b, 0x96, 0x82, 0x84, 0x0c, 0x18, 0x30, 0x60],
        [0x6c, 0x12, 0x24, 0x48],
    ));
    const GHZ5: Option<Advertisement> = advertisement(LegacyRates::new(
        [0x8c, 0x12, 0x98, 0x24, 0xb0, 0x48, 0x60, 0x6c],
        [0x8c, 0x98, 0xb0, 0x6c],
    ));
    let advertisement = match channel.band() {
        Band::Ghz2_4 => GHZ2_4,
        Band::Ghz5 => GHZ5,
    };
    let [channel] = BssChannel::all(domain, &advertisement?, [channel]).ok()?;
    Some(channel)
}
