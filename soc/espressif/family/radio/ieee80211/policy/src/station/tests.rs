use super::*;

use oer_portable_values_bounded::Set;
use oer_protocols_ieee80211_contracts_lower_mac::{LowerMacCapabilities, Support};
use oer_protocols_ieee80211_testing_model::ModelCaps;
use oer_protocols_ieee80211_wire::{
    channel::{Channel, ChannelWidth},
    ht::{ht_capability_ie, ht_capability_ie_for_peer, ht_peer_capabilities},
};

/// A port without DSSS and CCK, without HE, and with the short guard interval at 20 MHz alone.
struct OfdmAlone;

impl Ieee80211Capabilities for OfdmAlone {
    const CAPS: LowerMacCapabilities = {
        let mut caps = ModelCaps::CAPS;
        caps.formats.he = Set::EMPTY;
        caps.rates.he_max_mcs = None;
        caps.rates.dsss_cck = Support::Unsupported;
        caps.rates.ht_short_guard = Width::Mhz20.set();
        caps
    };
}

/// The model's port without HE's dual carrier modulation, of which the set names no constellation.
struct WithoutDcm;

impl Ieee80211Capabilities for WithoutDcm {
    const CAPS: LowerMacCapabilities = {
        let mut caps = ModelCaps::CAPS;
        caps.rates.he_dcm = Support::Unsupported;
        caps
    };
}

/// It says its own zero to who asks nothing, and the access point's 4 us to one that asks for them.
#[test]
fn a_station_says_the_spacing_that_its_access_point_asks_for() {
    const HT: HtLocalCapabilities = ht_capabilities::<ModelCaps, 56, 4_928>();
    let channel = Channel::ghz2_4(6, ChannelWidth::Mhz20).unwrap();
    let alone = ht_capability_ie(HT, channel);
    assert_eq!(alone[2..6], [0x2c, 0x10, 0x03, 0xff]);
    let mut access_point = alone;
    access_point[4] = 0x17;
    let access_point = ht_peer_capabilities(&access_point);
    assert!(access_point.is_some());
    assert_eq!(
        ht_capability_ie_for_peer(HT, channel, access_point)[4],
        0x17
    );
}

#[test]
fn what_the_port_has_not_is_not_said() {
    const CAPABILITIES: AssociationCapabilities = association::<OfdmAlone, 56, 4_928>();
    let wide = Channel::ghz2_4(6, ChannelWidth::Mhz40Above).unwrap();
    assert_eq!(ht_capability_ie(CAPABILITIES.ht, wide)[2..4], [0x2e, 0x00]);
}

/// Five full frames, ten, 21 and 42: a receive side of fewer buffers says the shorter A-MPDU.
#[test]
fn a_station_announces_no_more_than_it_has_buffers_for() {
    fn octets(ht: HtLocalCapabilities) -> u8 {
        ht_capability_ie(ht, Channel::ghz2_4(6, ChannelWidth::Mhz20).unwrap())[4] & 0b11
    }
    assert_eq!(octets(ht_capabilities::<ModelCaps, 5, 4_928>()), 0);
    assert_eq!(octets(ht_capabilities::<ModelCaps, 9, 4_928>()), 0);
    assert_eq!(octets(ht_capabilities::<ModelCaps, 10, 4_928>()), 1);
    assert_eq!(octets(ht_capabilities::<ModelCaps, 21, 4_928>()), 2);
    assert_eq!(octets(ht_capabilities::<ModelCaps, 41, 4_928>()), 2);
    assert_eq!(octets(ht_capabilities::<ModelCaps, 42, 4_928>()), 3);
    assert_eq!(octets(ht_capabilities::<ModelCaps, 56, 4_928>()), 3);
}

/// Octet by octet what a station of one stream with HE-MCS 0 to 9 says, and a port without HE says no
/// stream.
#[test]
fn a_station_says_of_he_what_its_port_does_and_what_each_station_owes() {
    use oer_protocols_ieee80211_wire::he::{HeMcsNssSupport, parse_he_capabilities};
    const HE: AssociationCapabilities = association::<WithoutDcm, 56, 4_928>();
    let ldpc = u8::from(WithoutDcm::CAPS.rates.he_ldpc.is_supported()) << 5;
    assert_eq!(
        HE.he,
        [
            255, 22, 35, // HE Capabilities
            0, 0x08, 0, 0, 0, 0, // 16 us behind a Trigger
            0, ldpc, 0, 0, 0x0d, 0, 0, 0, 0, 0x80, 0, // a beamformee of four streams, 16 us
            0xfd, 0xff, 0xfd, 0xff, // one stream, HE-MCS 0 to 9
        ]
    );
    const NONE: AssociationCapabilities = association::<OfdmAlone, 56, 4_928>();
    let none = parse_he_capabilities(&NONE.he).unwrap();
    assert_eq!(none.receive_nss1(), HeMcsNssSupport::NotSupported);
    assert_eq!(none.transmit_nss1(), HeMcsNssSupport::NotSupported);
}
