//! What the access point's network says of itself, where a scenario has its beacons.

use alloc::boxed::Box;
use core::mem::MaybeUninit;
use core::num::NonZeroU8;

use oer_portable_memory_placement::Occupied;
use oer_portable_time_values::Duration;
use oer_portable_values_bounded::bits::U8;
use oer_portable_values_power::Dbm;
use oer_protocols_ieee80211_contracts_lower_mac::{
    AccessPointReceive, ReceiveRule, SupportedFilter,
};
use oer_protocols_ieee80211_core_datapath::engine::{BssFacts, BssRoom, BssSays, GroupWindow};
use oer_protocols_ieee80211_core_datapath::plane::BssData;
use oer_protocols_ieee80211_wire::ap::profile::{Advertisement, ApChannel, LegacyRates};
use oer_protocols_ieee80211_wire::beacon::DtimPeriod;
use oer_protocols_ieee80211_wire::channel::{Band, Channel, ChannelWidth};
use oer_protocols_ieee80211_wire::country::BssCountry;
use oer_protocols_ieee80211_wire::extensions::wmm::{
    TxopLimit, Uapsd, WmmAcParameters, WmmParameterSet,
};
use oer_protocols_ieee80211_wire::ht::{HtAmpduParameters, HtCapabilityInfo, HtLocalCapabilities};
use oer_protocols_ieee80211_wire::management::CapabilityInformation;
use oer_protocols_ieee80211_wire::phy::LegacyRate;
use oer_protocols_ieee80211_wire::security::BssSecurityElements;
use oer_protocols_ieee80211_wire::ssid::Ssid;
use oer_protocols_ieee80211_wire::tsf::{BeaconInterval, TimeUnits};

use crate::port::Caps;

/// What the BSS says of itself: an HT network of 20 MHz on channel 6, of which every `dtim`th beacon is a DTIM's.
const ADVERTISEMENT: Advertisement = {
    let access = WmmAcParameters {
        admission_control_mandatory: false,
        aifsn: U8::constant::<3>(),
        ecw_min: U8::constant::<4>(),
        ecw_max: U8::constant::<10>(),
        txop_limit: TxopLimit::new(0),
    };
    let wmm = WmmParameterSet::new(U8::constant::<4>(), Uapsd::NotSupported, [access; 4]);
    let ht = HtLocalCapabilities::new(
        HtCapabilityInfo::from_bytes([0x6c, 0x10]),
        HtAmpduParameters::from_bytes([3]),
    );
    let said = CapabilityInformation::from_bytes([0x21, 0x04]);
    match Advertisement::new(LegacyRates::DSSS_BASIC, ht, wmm, said) {
        Some(advertisement) => advertisement,
        None => panic!("privacy is not the hardware's"),
    }
};
const CHANNEL: Channel = match Channel::ghz2_4(6, ChannelWidth::Mhz20) {
    Ok(channel) => channel,
    Err(_) => panic!("a channel"),
};
static COUNTRY: BssCountry = {
    let mut ceilings = [None; Channel::COUNT];
    *CHANNEL.select_mut(&mut ceilings) = Some(Dbm::new(20));
    BssCountry::new(*b"XY", Band::Ghz2_4, &ceilings)
};

/// What the BSS is made of, with a beacon each hundred time units.
pub(crate) fn says(dtim: u32) -> BssRoom<Caps> {
    let (Some(filter), Some(window), Some(ssid), Some(channel), Some(interval), Some(dtim)) = (
        SupportedFilter::new(ReceiveRule::BSS_MEMBER),
        NonZeroU8::new(4),
        Ssid::new(b"passes").ok(),
        ApChannel::new(CHANNEL, &ADVERTISEMENT),
        BeaconInterval::new(TimeUnits::new(100)),
        u8::try_from(dtim).ok().and_then(DtimPeriod::new),
    ) else {
        panic!("a network has these");
    };
    let facts = BssFacts {
        bss: BssData::unknown(),
        rule: AccessPointReceive { filter },
        group_rate: LegacyRate::Ofdm6M,
        window: GroupWindow::new(window),
        says: BssSays {
            advertisement: &ADVERTISEMENT,
            he: None,
            ssid,
            channel,
            country: &COUNTRY,
            interval,
            dtim,
            security: BssSecurityElements::OPEN,
            answers: Duration::from_millis(20),
        },
    };
    Occupied::fill(Box::leak(Box::new(MaybeUninit::uninit())), facts)
}
