//! The channels of a test's instance.

use oer_portable_values_bounded::bits::U8;
use oer_protocols_ieee80211_contracts_lower_mac::{
    Band, BssChannel, Channel, Ieee80211Capabilities,
};
use oer_protocols_ieee80211_wire::ap::profile::{Advertisement, LegacyRates};
use oer_protocols_ieee80211_wire::extensions::wmm::{
    TxopLimit, Uapsd, WmmAcParameters, WmmParameterSet,
};
use oer_protocols_ieee80211_wire::ht::{HtAmpduParameters, HtCapabilityInfo, HtLocalCapabilities};
use oer_protocols_ieee80211_wire::management::CapabilityInformation;
use oer_protocols_ieee80211_wire::rates::{
    AdvertisedRate::{Basic, Other},
    SupportedRate,
};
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
    let ht = HtLocalCapabilities::new(
        HtCapabilityInfo::from_bytes([0, 0]),
        HtAmpduParameters::from_bytes([3]),
    );
    let wmm = WmmParameterSet::new(U8::constant::<4>(), Uapsd::NotSupported, [access; 4]);
    let said = CapabilityInformation::from_bytes([1, 0]);
    Advertisement::new(rates, ht, wmm, said)
}

/// `channel` of an instance with an access point, whose advertisement is one of its band; `None` where
/// `domain` or `K` has it not.
pub fn bss_channel<K: Ieee80211Capabilities>(
    domain: &RegulatoryDomain,
    channel: Channel,
) -> Option<BssChannel<K>> {
    const GHZ2_4: Option<Advertisement> = advertisement(LegacyRates::DSSS_BASIC);
    const GHZ5: Option<Advertisement> = advertisement(LegacyRates::new(
        [
            Basic(SupportedRate::Ofdm6M),
            Other(SupportedRate::Ofdm9M),
            Basic(SupportedRate::Ofdm12M),
            Other(SupportedRate::Ofdm18M),
            Basic(SupportedRate::Ofdm24M),
            Other(SupportedRate::Ofdm36M),
            Other(SupportedRate::Ofdm48M),
            Other(SupportedRate::Ofdm54M),
        ],
        [
            Basic(SupportedRate::Ofdm6M),
            Basic(SupportedRate::Ofdm12M),
            Basic(SupportedRate::Ofdm24M),
            Other(SupportedRate::Ofdm54M),
        ],
    ));
    let advertisement = match channel.band() {
        Band::Ghz2_4 => GHZ2_4,
        Band::Ghz5 => GHZ5,
    };
    let [channel] = BssChannel::all(domain, &advertisement?, [channel]).ok()?;
    Some(channel)
}
