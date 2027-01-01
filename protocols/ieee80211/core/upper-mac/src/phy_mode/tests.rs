use super::NegotiatedPhy;
use crate::seq;
use oer_portable_values_power::Dbm;
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_contracts_lower_mac::Width;
use oer_protocols_ieee80211_wire::{
    channel::Band,
    ht::{HtAmpduParameters, HtCapabilityInfo, HtLocalCapabilities},
    scan::{JoinRecord, ScanRecord},
    security::{AssociationAkm, Spp},
    station::*,
    tsf::{BeaconInterval, TimeUnits},
};
const LOCAL: [u8; 6] = [0x02, 0, 0, 0x12, 0x34, 0x56];
const BSSID: [u8; 6] = [0x30, 0x05, 0x5c, 0x11, 0x22, 0x33];
const SELECTED_RSN_IE_LEN: usize = 22;
// A synthetic profile keeps framing/admission tests independent of any chip.
// Neither test below emits a local HT/HE element.
const TEST_ASSOCIATION_CAPABILITIES: AssociationCapabilities = AssociationCapabilities {
    ht: LOCAL_HT,
    he: [0; 24],
    wmm: [0; 9],
};

/// The operating classes of a station on channel 6 alone.
fn operates() -> oer_protocols_ieee80211_wire::channel_switch::SupportedOperatingClasses {
    use oer_protocols_ieee80211_wire::channel::{Channel, ChannelWidth};
    let channel = Channel::ghz2_4(6, ChannelWidth::Mhz20).unwrap();
    oer_protocols_ieee80211_wire::channel_switch::SupportedOperatingClasses::new(channel, [channel])
}

/// The longest A-MPDU, and nothing asked between two of its MPDUs.
const LOCAL_HT: HtLocalCapabilities = HtLocalCapabilities::new(
    HtCapabilityInfo::from_bytes([0x6c, 0x10]),
    HtAmpduParameters::from_bytes([0x03]),
);

/// An access point that receives the one-stream HT MCS, whose A-MPDU Parameters are `ampdu`.
fn ht_peer(ampdu: u8) -> oer_protocols_ieee80211_wire::ht::HtPeerCapabilities {
    let mut element = [0; 28];
    element[..6].copy_from_slice(&[45, 26, 0, 0, ampdu, 0xff]);
    oer_protocols_ieee80211_wire::ht::ht_peer_capabilities(&element).unwrap()
}

/// An HT request says the width that it asks for, the shorter A-MPDU of the two stations and the longer
/// time between two of its MPDUs, and so does an HE one, at 20 MHz.
#[test]
fn a_request_says_its_width_and_what_both_take_of_an_ampdu() {
    let he = |peer| NegotiatedPhy::He {
        peer,
        he_ul_mu_power: HeUlMuPowerCapability::new([0; 10].map(Dbm::new)).unwrap(),
    };
    let ht = |width| move |peer| NegotiatedPhy::Ht { width, peer };
    let said = |phy: NegotiatedPhy| match phy.elements(&TEST_ASSOCIATION_CAPABILITIES, Band::Ghz2_4)
    {
        AssociationPhyElements::Ht { ht_capability }
        | AssociationPhyElements::He { ht_capability, .. } => ht_capability[2..6].to_vec(),
        AssociationPhyElements::NonHt => panic!("it is an HT station"),
    };
    // What the access point says, and what is said to it: 4 us of it stay, 8 191 octets of it bind.
    for (peer, both) in [(0x03, 0x03), (0x17, 0x17), (0x00, 0x00), (0x1d, 0x1d)] {
        let peer = ht_peer(peer);
        assert_eq!(said(ht(Width::Mhz20)(peer)), [0x2c, 0x10, both, 0xff]);
        assert_eq!(said(ht(Width::Mhz40)(peer)), [0x6e, 0x10, both, 0xff]);
        assert_eq!(said(he(peer)), [0x2c, 0x10, both, 0xff]);
    }
}

/// The selection a WPA2-Personal station makes for a PSK access point
/// without RSN capabilities.
fn wpa2_rsn() -> SelectedRsn {
    SelectedRsn::rsn(
        oer_protocols_ieee80211_wire::security::RsnAssociation {
            akm: AssociationAkm::Psk,
            spp: Spp::NotNegotiated,
            management: None,
            pmkid: None,
        },
        // SPP A-MSDU capable.
        oer_protocols_ieee80211_wire::security::rsn::RsnCapabilities::from_bytes(
            0x0400_u16.to_le_bytes(),
        ),
        None,
        oer_protocols_ieee80211_wire::station::GroupManagementSuite::Omitted,
    )
}

fn access_point_with_rsn(akms: &[[u8; 4]], capabilities: u16) -> ScanRecord {
    let mut record = ScanRecord::new(
        oer_protocols_ieee80211_wire::address::Bssid::new(
            oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new(BSSID)).unwrap(),
        )
        .unwrap(),
        BeaconInterval::new(TimeUnits::new(100)).unwrap(),
    );
    record.set_ssid(b"test").unwrap();
    record.bssid = oer_protocols_ieee80211_wire::address::Bssid::new(
        oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new(BSSID)).unwrap(),
    )
    .unwrap();
    record.ds_channel = Some(oer_protocols_ieee80211_wire::channel::Channel::ghz2_4(
        6,
        oer_protocols_ieee80211_wire::channel::ChannelWidth::Mhz20,
    ));
    record.capability_info = record.capability_info.with_privacy(true);
    record.rsn_ie_count = 1;
    record
        .set_supported_rates(&[0x82, 0x84, 0x8b, 0x96])
        .unwrap();
    let mut rsn_ie = [0; oer_protocols_ieee80211_wire::scan::RSN_IE_CAPACITY];
    let mut offset = 2;
    rsn_ie[offset..offset + 2].copy_from_slice(&1_u16.to_le_bytes());
    offset += 2;
    rsn_ie[offset..offset + 4].copy_from_slice(&[0, 0x0f, 0xac, 4]);
    offset += 4;
    rsn_ie[offset..offset + 2].copy_from_slice(&1_u16.to_le_bytes());
    offset += 2;
    rsn_ie[offset..offset + 4].copy_from_slice(&[0, 0x0f, 0xac, 4]);
    offset += 4;
    rsn_ie[offset..offset + 2].copy_from_slice(&(u16::try_from(akms.len()).unwrap()).to_le_bytes());
    offset += 2;
    for akm in akms {
        rsn_ie[offset..offset + 4].copy_from_slice(akm);
        offset += 4;
    }
    rsn_ie[offset..offset + 2].copy_from_slice(&capabilities.to_le_bytes());
    offset += 2;
    rsn_ie[0] = 48;
    rsn_ie[1] = u8::try_from(offset - 2).unwrap();
    record.set_rsn_ie(&rsn_ie[..offset]).unwrap();
    record
}
#[test]
fn association_request_contains_selected_rsn() {
    let record = access_point_with_rsn(&[[0, 0x0f, 0xac, 2]], 0);
    let mut output = [0; 96];
    let length = AssociationRequest {
        source: oer_protocols_ieee80211_wire::address::OwnAddress::new(
            oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new(LOCAL)).unwrap(),
        ),
        ssid: record.ssid_bytes(),
        access_point: &JoinRecord::of(&record),
        sequence_number: seq(2),
        listen_interval: oer_protocols_ieee80211_wire::management::ListenInterval::new(1),
        phy: NegotiatedPhy::NonHt.elements(&TEST_ASSOCIATION_CAPABILITIES, Band::Ghz2_4),
        power: StaPowerCapability::new(Dbm::new(-11), Dbm::new(20)).unwrap(),
        channels: oer_protocols_ieee80211_wire::spectrum::SupportedChannels::new(
            core::iter::empty(),
        ),
        operates: operates(),
        security: &wpa2_rsn(),
        selection: None,
    }
    .encode(&mut output, &TEST_ASSOCIATION_CAPABILITIES)
    .unwrap()
    .len();
    assert_eq!(&output[0..2], &[0, 0]);
    assert_eq!(&output[4..10], &BSSID);
    assert_eq!(&output[28..34], &[0, 4, b't', b'e', b's', b't']);
    // Behind it are the operating classes and the Extended Capabilities.
    let end = length - 7;
    assert_eq!(&output[end..length], &[59, 2, 81, 81, 127, 1, 0x04]);
    assert_eq!(
        &output[end - SELECTED_RSN_IE_LEN..end],
        &[
            48, 20, 1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 2, 0, 4,
        ]
    );
}

#[test]
fn association_encoder_uses_the_explicit_local_profile() {
    let mut record = access_point_with_rsn(&[[0, 0x0f, 0xac, 2]], 0);
    record.set_ht_capability_ie(Some(
        [0; oer_protocols_ieee80211_wire::ht::HT_CAPABILITY_IE_LEN],
    ));
    let mut capabilities = TEST_ASSOCIATION_CAPABILITIES;
    capabilities.wmm = [221, 7, 0, 0x50, 0xf2, 2, 0, 1, 0];
    let mut output = [0; 160];
    let length = AssociationRequest {
        source: oer_protocols_ieee80211_wire::address::OwnAddress::new(
            oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new(LOCAL)).unwrap(),
        ),
        ssid: record.ssid_bytes(),
        access_point: &JoinRecord::of(&record),
        sequence_number: seq(2),
        listen_interval: oer_protocols_ieee80211_wire::management::ListenInterval::new(1),
        phy: NegotiatedPhy::Ht {
            width: Width::Mhz20,
            peer: ht_peer(0x03),
        }
        .elements(&capabilities, Band::Ghz2_4),
        power: StaPowerCapability::new(Dbm::new(-11), Dbm::new(20)).unwrap(),
        channels: oer_protocols_ieee80211_wire::spectrum::SupportedChannels::new(
            core::iter::empty(),
        ),
        operates: operates(),
        security: &wpa2_rsn(),
        selection: None,
    }
    .encode(&mut output, &capabilities)
    .unwrap()
    .len();

    let elements = &output[length - 40..length];
    assert_eq!(&elements[..6], &[45, 26, 0x2c, 0x10, 0x03, 0xff]);
    assert_eq!(&elements[28..31], &[127, 1, 0x04]);
    assert_eq!(&elements[31..], &[221, 7, 0, 0x50, 0xf2, 2, 0, 1, 0]);
}
