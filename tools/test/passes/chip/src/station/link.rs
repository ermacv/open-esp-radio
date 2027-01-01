//! The link of a station's cases: whose its frames are, and what its engine is told of the access point.

use alloc::vec;
use alloc::vec::Vec;

use oer_portable_time_values::Duration;
use oer_portable_values_power::Dbm;
use oer_protocols_ieee802_wire::{EtherType, Eui48};
use oer_protocols_ieee80211_contracts_lower_mac::LinkMetric;
use oer_protocols_ieee80211_core_datapath::AggregateRetry;
use oer_protocols_ieee80211_core_datapath::engine::{NewLink, StationLink};
use oer_protocols_ieee80211_core_datapath::plane::{BssData, HtLimits, LinkRates, PeerLink};
use oer_protocols_ieee80211_core_upper_mac::rate_control::OneRate;
use oer_protocols_ieee80211_wire::address::{Bssid, OwnAddress};
use oer_protocols_ieee80211_wire::ampdu::PsduOctets;
use oer_protocols_ieee80211_wire::block_ack::frame::{
    AmsduSupport, BlockAckTimeout, BlockAckWindow, encode_addba_request,
};
use oer_protocols_ieee80211_wire::data::{DataLinkEnds, PeerQos};
use oer_protocols_ieee80211_wire::frame::FrameProtection;
use oer_protocols_ieee80211_wire::ht::MinimumMpduStartSpacing;
use oer_protocols_ieee80211_wire::management::DialogToken;
use oer_protocols_ieee80211_wire::phy::{HtGuardInterval, HtMcs, HtRate};
use oer_protocols_ieee80211_wire::qos::Tid;
use oer_protocols_ieee80211_wire::sequence::SequenceNumber;
use oer_protocols_network_core::{Age, Interface, Ipv4, Mtu, PrefixLength};
use oer_protocols_network_wire::address::Ipv4Address;
use oer_soc_espressif_esp32s31_ieee80211::WINDOW;

use crate::port::Caps;
use crate::role::{ROUTER, STATION};
use crate::whole::{OUR_IP, Power, Whose, address};

/// A frame of the access point's, numbered `sequence` of TID 0, with `msdu` of `ether_type`.
fn from_access_point(sequence: u16, ether_type: EtherType, msdu: &[u8]) -> Vec<u8> {
    // QoS Data from the distribution system.
    let mut frame = vec![0x88, 0x02, 0, 0];
    for address in [STATION, ROUTER, ROUTER] {
        frame.extend(address);
    }
    frame.extend((sequence << 4).to_le_bytes());
    frame.extend([0, 0]);
    frame.extend([0xaa, 0xaa, 3, 0, 0, 0]);
    frame.extend(ether_type.octets());
    frame.extend(msdu);
    frame
}

/// Its request for an agreement of TID 0 from the number 1 on.
fn addba() -> Vec<u8> {
    let mut frame = vec![0xd0, 0x00, 0, 0];
    for address in [STATION, ROUTER, ROUTER] {
        frame.extend(address);
    }
    frame.extend([0, 0]);
    let Some(first) = SequenceNumber::new(1) else {
        panic!("a sequence number");
    };
    frame.extend(encode_addba_request(
        DialogToken::new(5),
        Tid::constant::<0>(),
        BlockAckWindow::constant::<{ WINDOW as u16 }>(),
        BlockAckTimeout::NEVER,
        AmsduSupport::NotSupported,
        first,
    ));
    frame
}

/// The highest HT rate of the program's width: at 40 MHz a whole chain of whole frames lasts 3 ms.
pub(crate) const HT: HtRate = {
    let Some(mcs) = HtMcs::new(7) else {
        panic!("MCS 7");
    };
    match HtRate::new(mcs, crate::role::BANDWIDTH, HtGuardInterval::Short) {
        Some(rate) => rate,
        None => panic!("HT has the width"),
    }
};

/// The station's radio, whose one station is the access point.
pub(crate) struct OfAStation;
impl Whose for OfAStation {
    const OWN: [u8; 6] = STATION;
    fn station(_: u8) -> ([u8; 6], [u8; 4]) {
        (ROUTER, [192, 0, 2, 2])
    }
    fn frame(_: u8, _: [u8; 6], sequence: u16, ether_type: EtherType, msdu: &[u8]) -> Vec<u8> {
        from_access_point(sequence, ether_type, msdu)
    }
    fn addba(_: u8) -> Vec<u8> {
        addba()
    }
    fn power(_: u8, _: Power, _: u16) -> Vec<u8> {
        panic!("an access point does not sleep")
    }
}

/// The link to the access point, at one rate and with aggregates.
pub(crate) fn to_the_router() -> StationLink<Caps> {
    let Some(bssid) = Bssid::new(address(ROUTER)) else {
        panic!("the access point has an address");
    };
    let Some(peer) = OneRate::peer() else {
        panic!("a rate");
    };
    StationLink {
        bss: BssData::unknown(),
        rates: LinkRates {
            peer,
            metric: LinkMetric::new(Dbm::new(-40), Dbm::new(-95)),
        },
        link: NewLink {
            data: PeerLink {
                ends: DataLinkEnds::to_access_point(
                    OwnAddress::new(address(STATION)),
                    bssid,
                    PeerQos::Qos,
                ),
                retry: Some(AggregateRetry { attempts: 2 }),
                ht: Some(HtLimits {
                    spacing: MinimumMpduStartSpacing::NoRestriction,
                    max_length: PsduOctets::new(65_535),
                }),
                windows: [None; 8],
                management: FrameProtection::Unprotected,
                sleeps: Duration::ZERO,
            },
            first: SequenceNumber::ZERO,
        },
    }
}

/// The network behind the station, which asks for its address.
pub(crate) fn asks() -> Interface {
    let Some(age) = Age::new(Duration::from_secs(5)) else {
        panic!("it is a time");
    };
    Interface::dhcp(Eui48::new(STATION), Mtu::ETHERNET, age, 1)
}

/// The network behind the station, at an address of its own.
pub(crate) fn joins() -> Interface {
    let (Ok(ipv4), Some(age)) = (
        Ipv4::new(
            Ipv4Address::new(OUR_IP),
            PrefixLength::constant::<24>(),
            None,
        ),
        Age::new(Duration::from_secs(5)),
    ) else {
        panic!("the network's numbers fit");
    };
    Interface::new(Eui48::new(STATION), ipv4, Mtu::ETHERNET, age)
}
