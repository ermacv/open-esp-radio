//! The clients of an access point's cases: whose their frames are, what its engine is told of each, and the network that it serves.

use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;
use core::mem::MaybeUninit;
use core::num::NonZeroU8;

use oer_portable_memory_placement::Occupied;
use oer_portable_time_values::Duration;
use oer_portable_values_bounded::bits::U8;
use oer_portable_values_power::Dbm;
use oer_protocols_ieee802_wire::{EtherType, Eui48};
use oer_protocols_ieee80211_contracts_lower_mac::{
    AccessPointReceive, LinkMetric, ReceiveRule, SupportedFilter,
};
use oer_protocols_ieee80211_core_datapath::AggregateRetry;
use oer_protocols_ieee80211_core_datapath::engine::{BssFacts, BssRoom, BssSays, GroupWindow};
use oer_protocols_ieee80211_core_datapath::plane::{
    BssData, ClientLink, HtLimits, LinkRates, PeerLink,
};
use oer_protocols_ieee80211_core_upper_mac::rate_control::OneRate;
use oer_protocols_ieee80211_wire::ampdu::PsduOctets;
use oer_protocols_ieee80211_wire::ap::profile::{Advertisement, ApChannel, LegacyRates};
use oer_protocols_ieee80211_wire::beacon::DtimPeriod;
use oer_protocols_ieee80211_wire::block_ack::frame::{
    AmsduSupport, BlockAckTimeout, BlockAckWindow, encode_addba_request,
};
use oer_protocols_ieee80211_wire::channel::{Band, Channel, ChannelWidth};
use oer_protocols_ieee80211_wire::country::BssCountry;
use oer_protocols_ieee80211_wire::data::{DataLinkEnds, PeerQos};
use oer_protocols_ieee80211_wire::extensions::wmm::{
    TxopLimit, Uapsd, WmmAcParameters, WmmParameterSet,
};
use oer_protocols_ieee80211_wire::frame::FrameProtection;
use oer_protocols_ieee80211_wire::ht::{
    HtAmpduParameters, HtCapabilityInfo, HtLocalCapabilities, MinimumMpduStartSpacing,
};
use oer_protocols_ieee80211_wire::management::{CapabilityInformation, DialogToken};
use oer_protocols_ieee80211_wire::phy::{
    HtGuardInterval, HtMcs, HtRate, LegacyRate, PpduBandwidth,
};
use oer_protocols_ieee80211_wire::qos::Tid;
use oer_protocols_ieee80211_wire::security::BssSecurityElements;
use oer_protocols_ieee80211_wire::sequence::SequenceNumber;
use oer_protocols_ieee80211_wire::ssid::Ssid;
use oer_protocols_ieee80211_wire::tsf::{BeaconInterval, TimeUnits};
use oer_protocols_network_core::{
    Age, Interface, Ipv4, LeaseTable, LeaseTime, Link, PrefixLength, Probe, Server, Servers,
    Serving, ServingMtu, Terms,
};
use oer_protocols_network_wire::address::Ipv4Address;
use oer_soc_espressif_esp32s31_ieee80211::WINDOW;

use crate::port::Caps;
use crate::role::ACCESS_POINT;
use crate::whole::{OUR_IP, Power, Whose, address};

/// A header of the client's to the access point, whose third address is `to`.
fn header(from: u8, control: [u8; 2], to: [u8; 6], number: u16) -> Vec<u8> {
    let mut frame = vec![control[0], control[1], 0, 0];
    for address in [ACCESS_POINT, client_address(from), to] {
        frame.extend(address);
    }
    frame.extend((number << 4).to_le_bytes());
    frame
}

const fn client_address(client: u8) -> [u8; 6] {
    [2, 0, 0, 0, 1, client]
}

/// The highest HT rate of 20 MHz.
pub(crate) const HT: HtRate = {
    let Some(mcs) = HtMcs::new(7) else {
        panic!("MCS 7");
    };
    match HtRate::new(mcs, PpduBandwidth::Mhz20, HtGuardInterval::Short) {
        Some(rate) => rate,
        None => panic!("HT has 20 MHz"),
    }
};

/// The access point's radio, with its clients.
pub(crate) struct OfAnAccessPoint;
impl Whose for OfAnAccessPoint {
    const OWN: [u8; 6] = ACCESS_POINT;
    fn station(of: u8) -> ([u8; 6], [u8; 4]) {
        (client_address(of), [192, 0, 2, 2 + of])
    }
    fn frame(from: u8, to: [u8; 6], sequence: u16, ether_type: EtherType, msdu: &[u8]) -> Vec<u8> {
        // QoS Data to the distribution system.
        let mut frame = header(from, [0x88, 0x01], to, sequence);
        frame.extend([0, 0]);
        frame.extend([0xaa, 0xaa, 3, 0, 0, 0]);
        frame.extend(ether_type.octets());
        frame.extend(msdu);
        frame
    }
    fn addba(from: u8) -> Vec<u8> {
        let mut frame = header(from, [0xd0, 0x00], ACCESS_POINT, 0);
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
    fn power(from: u8, power: Power, of: u16) -> Vec<u8> {
        // QoS Null to the distribution system, each of its own number.
        let (sleeps, last) = match power {
            Power::Sleeps => (0x10, 0),
            Power::Wakes => (0, 1),
        };
        let mut frame = header(from, [0xc8, 0x01 | sleeps], ACCESS_POINT, 2 * of + last);
        frame.extend([0, 0]);
        frame
    }
}

/// The link to `client`, at one rate and with aggregates.
pub(crate) fn to_client(client: u8) -> ClientLink {
    let Some(peer) = OneRate::peer() else {
        panic!("a rate");
    };
    ClientLink {
        link: PeerLink {
            ends: DataLinkEnds::to_client(
                address(client_address(client)),
                address(ACCESS_POINT),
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
        rates: LinkRates {
            peer,
            metric: LinkMetric::new(Dbm::new(-40), Dbm::new(-95)),
        },
    }
}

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

/// The network behind the access point, with the image's table of leases.
pub(crate) fn serves() -> Interface<Server<'static>> {
    let terms = Ipv4::new(
        Ipv4Address::new(OUR_IP),
        PrefixLength::constant::<24>(),
        None,
    )
    .ok()
    .zip(LeaseTime::from_secs(3_600))
    .and_then(|(own, lease)| {
        // The image's table, whose first address lies behind those of the cases.
        Terms::<16>::new(Serving {
            address: own,
            first: Ipv4Address::new([192, 0, 2, 100]),
            router: Some(Ipv4Address::new(OUR_IP)),
            servers: Servers::of([Ipv4Address::new(OUR_IP)]),
            lease,
            offer: Duration::from_secs(30),
            kept: Duration::from_secs(60),
            declined: Duration::from_secs(600),
            probe: Probe::Never,
            link: Link::WeAloneServe,
        })
        .ok()
    });
    let (Some(terms), Some(age)) = (terms, Age::new(Duration::from_secs(5))) else {
        panic!("the network's numbers fit");
    };
    let table = Box::leak(Box::new(LeaseTable::new(terms)));
    Interface::serving(
        Eui48::new(ACCESS_POINT),
        ServingMtu::ETHERNET,
        age,
        table.server(),
    )
}
