//! The station's interface: its one peer is its access point.

use core::num::NonZeroU8;

use oer_hil_services_wifi_port::{Body, Forge, Hears, Key, PowerMode, Reserves, Traffic};
use oer_portable_memory_placement::Occupied;
use oer_portable_time_values::Duration;
use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};
use oer_protocols_ieee80211_contracts_lower_mac::{
    ManagementTxPlan, ReceiveRule as AdmissionRule, Station, StationReceive, SupportedFilter,
    TxPort as _,
};
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
use oer_protocols_ieee80211_core_datapath::{
    engine::{
        Carrying, FlowingData, FrameClass, FrameEnd, FrameGoes, FrameKeys, FrameOrder, FreePeer,
        GivenFrame, GroupWord, STATION_COMMANDS, SaysHow, StationCommand, StationCommanded as _,
        StationEnd, StationIs, StationLink, StationTickets,
    },
    names::PeerOf,
    plane::BssData,
    plane::NewLink,
};
use oer_protocols_ieee80211_core_upper_mac::protection::{BssProtection, TxopRtsThreshold};
use oer_protocols_ieee80211_wire::{
    address::{Bssid, OwnAddress},
    ccmp::{CcmpPacketNumber, GroupKeyId},
    channel::Channel,
    channel_switch::SupportedOperatingClasses,
    data::DataLinkEnds,
    frame::FrameProtection,
    he::{BssColor, HeTxopDurationRtsThreshold},
    management::ProbeRequest,
    multiple_bssid::NamedBss,
    phy::LegacyRate,
    rates::{AdvertisedRate, SupportedRate},
};

use super::{Engine, InterfaceNow, PlaceOf, WINDOW, link_rates, new_link};
use crate::ends::{Crossing, Crossings, Lent, Steadily};
use crate::memory::{Caps, ProbePort, STAGING};

pub(super) const GROUPS: usize = 1;
pub(super) const AGREEMENTS: usize = 1;
/// The peers of the interface.
const COUNT: usize = 1;
pub(crate) type Part<'r, 'e, 'p, 'id> = oer_protocols_ieee80211_core_datapath::engine::Part<
    'r,
    'id,
    ProbePort<'e, 'p, 'id>,
    Station,
    Steadily,
    1,
    GROUPS,
    AGREEMENTS,
    STAGING,
    WINDOW,
>;
type Flowing<'a, 'r, 'e, 'p, 'id> = FlowingData<'a, Engine<'r, 'e, 'p, 'id>, Part<'r, 'e, 'p, 'id>>;
type Name = PeerOf<Station, 1>;

/// The place of the peer.
fn peer<'a, 'r, 'e, 'p, 'id>(
    data: &'a mut Flowing<'_, 'r, 'e, 'p, 'id>,
    _name: Name,
) -> PlaceOf<'a, 'r, 'e, 'p, 'id, Part<'r, 'e, 'p, 'id>> {
    data.access_point()
}

/// What is received: the BSS of `peer`.
fn rule(peer: IndividualAddress) -> Option<StationReceive<Caps>> {
    let filter = SupportedFilter::new(AdmissionRule::BSS_MEMBER)?;
    let network = NamedBss::alone(peer)?;
    Some(StationReceive::Bss { network, filter })
}

/// Link the peer.
fn link<'r, 'e, 'p, 'id>(
    free: FreePeer<'_, Engine<'r, 'e, 'p, 'id>, Part<'r, 'e, 'p, 'id>>,
    (own, peer): (IndividualAddress, IndividualAddress),
    join: &Join,
    turn: &mut Lent<'_, 'e, 'p, 'id>,
) -> Option<oer_protocols_ieee80211_core_datapath::engine::Rest> {
    let (own, bssid, qos) = (
        OwnAddress::new(own),
        Bssid::new(peer)?,
        super::qos(join.traffic),
    );
    let ends = match join.traffic {
        Traffic::Plain | Traffic::Qos => DataLinkEnds::to_access_point(own, bssid, qos),
        Traffic::QosOfUnknownQueue => DataLinkEnds::to_he_access_point(own, bssid, qos),
    };
    let link = StationLink {
        bss: BssData {
            color: COLOR,
            protection: BssProtection {
                he_txop_rts_threshold: match join.reserves {
                    Reserves::Nothing => TxopRtsThreshold::Off,
                    Reserves::ByRts => TxopRtsThreshold::At(LEAST),
                },
                ..BssProtection::UNPROTECTED
            },
            ..BssData::unknown()
        },
        link: NewLink {
            data: new_link(ends),
            first: SequenceNumber::ZERO,
        },
        rates: link_rates()?,
    };
    Some(free.link(link, Carrying::Carrying, turn))
}

/// The least TXOP Duration RTS Threshold of a network: 32 us, less than any PPDU lasts.
const LEAST: HeTxopDurationRtsThreshold = match HeTxopDurationRtsThreshold::new(1) {
    Some(least) => least,
    None => panic!("a threshold is one of 1 to 1022"),
};

/// The color of the network of its access point.
const COLOR: BssColor = match BssColor::new(oer_hil_services_wifi_port::COLOR) {
    Some(color) => color,
    None => panic!("a color is one of 0 to 63"),
};

/// The station receives by the rule `to` from now on, its data open.
pub(crate) fn listens(on: On<'_, '_, '_, '_, '_>, to: Hears) -> Result<(), Refusal> {
    let network = || {
        let peer = super::numbered(0)?;
        let address = on.ends.net.address(peer).ok_or(Refusal::NotLinked)?;
        super::individual(address).ok_or(Refusal::Address)
    };
    let rule = match to {
        Hears::Others => StationReceive::OtherBssManagement,
        Hears::Network => rule(network()?).ok_or(Refusal::StepFailed)?,
        Hears::Both => StationReceive::Bss {
            network: NamedBss::alone(network()?).ok_or(Refusal::Address)?,
            filter: SupportedFilter::new(
                AdmissionRule::BSS_MEMBER.union(AdmissionRule::OtherBssManagement.set()),
            )
            .ok_or(Refusal::StepFailed)?,
        },
    };
    let mut data = flowing(on.engine).ok_or(Refusal::NotUp)?;
    match data.rule() {
        ReceiveRule::Off(off) => off.set(&rule, InterfaceProtection::Open, on.port),
        ReceiveRule::Set(mut set) => set.change(&rule, InterfaceProtection::Open, on.port),
    }
    Ok(())
}

/// The rates that a Probe Request names, none of them marked as basic.
const RATES: [AdvertisedRate; 3] = [
    AdvertisedRate::Other(SupportedRate::Ofdm6M),
    AdvertisedRate::Other(SupportedRate::Ofdm12M),
    AdvertisedRate::Other(SupportedRate::Ofdm24M),
];
/// How long a Probe Request may wait for the air.
const PATIENCE: Duration = Duration::from_millis(100);

/// Give the engine a Probe Request of the station at `own` to everybody, behind the group key `key`
/// when there is one.
pub(crate) fn probe(
    on: On<'_, '_, '_, '_, '_>,
    own: [u8; 6],
    key: Option<Key>,
) -> Result<Rest, Refusal> {
    let until = on.now.checked_add(PATIENCE).ok_or(Refusal::StepFailed)?;
    let mut data = flowing(on.engine).ok_or(Refusal::NotUp)?;
    if key.is_none()
        && let ReceiveRule::Off(off) = data.rule()
    {
        // Outside a BSS: what answers it is received.
        let rule = StationReceive::OtherBssManagement;
        off.set(&rule, InterfaceProtection::Open, on.port);
    }
    let key_id =
        GroupKeyId::new(oer_hil_services_wifi_port::GROUP_KEY_ID).ok_or(Refusal::StepFailed)?;
    let order = FrameOrder {
        class: FrameClass::Probe,
        sealed: FrameProtection::Unprotected,
        plan: ManagementTxPlan::new(LegacyRate::Ofdm6M, NonZeroU8::MIN),
        until,
        goes: FrameGoes::Home,
    };
    let channel = Channel::from(crate::channel::CHANNEL);
    let block = on.port.lend_block().map_err(|_| Refusal::StepFailed)?;
    let encoded = GivenFrame::encode(block, order, |octets| {
        ProbeRequest {
            destination: Eui48::BROADCAST,
            source: Eui48::new(own),
            bssid: Eui48::BROADCAST,
            sequence_number: SequenceNumber::ZERO,
            ssid: oer_hil_services_wifi_port::SSID,
            supported_rates: &RATES,
            operates: SupportedOperatingClasses::new(channel, [channel]),
            ht_capability: None,
            he_capability: None,
        }
        .encode(octets)
        .ok()
    });
    let frame = match encoded {
        Ok(frame) => frame,
        Err(block) => {
            on.port.block_unused(block);
            return Err(Refusal::StepFailed);
        }
    };
    let frame = match key {
        None => frame,
        Some(octets) => match on.ends.words.group.take() {
            Ok(room) => frame.behind(FrameKeys {
                pairwise: None,
                group: Some(Occupied::fill(
                    room,
                    GroupWord::Key(
                        key_id,
                        Ccmp128Key::new(&super::key(octets)),
                        CcmpPacketNumber::ZERO,
                    ),
                )),
            }),
            Err(refusal) => {
                on.port.block_unused(frame.into_parts().0);
                return Err(refusal);
            }
        },
    };
    let ticket = StationTickets::of([(); STATION_COMMANDS]).frame;
    Ok(on.engine.command(
        StationCommand::Frame(ticket, frame),
        &mut on.ends.turn(on.port, on.now),
    ))
}

/// MEASURE: give the engine a frame of the host's.
pub(crate) fn raw(
    on: On<'_, '_, '_, '_, '_>,
    asked: &oer_hil_services_wifi_port::Raw,
) -> Result<Rest, Refusal> {
    use oer_hil_services_wifi_port::Goes;
    let until = on.now.checked_add(PATIENCE).ok_or(Refusal::StepFailed)?;
    let mut data = flowing(on.engine).ok_or(Refusal::NotUp)?;
    if let ReceiveRule::Off(off) = data.rule() {
        let rule = StationReceive::OtherBssManagement;
        off.set(&rule, InterfaceProtection::Open, on.port);
    }
    let (zeroes, goes, _) = asked.goes();
    let written = asked.octets();
    let (rate, reserves) = match goes {
        Goes::Alone => (LegacyRate::Ofdm6M, 0),
        Goes::ByRts => (LegacyRate::Dsss1M, 1),
        Goes::ByWideRts => (LegacyRate::Ofdm6M, 2),
        Goes::ByAir(_) => (LegacyRate::Ofdm6M, 3),
    };
    if let Goes::ByAir(air) = goes {
        use oer_portable_machine_mmio::{measure_word, measured_word};
        // MEASURE: HE_DEFAULT_CONTROL.HE_USE_SOFTWARE_TXOP.
        let word = measured_word(0x2010_4c80);
        measure_word(0x2010_4c80, word & !(1 << 12) | (air >> 16 & 1) << 12);
    }
    if let oer_hil_services_wifi_port::Raw::Status {
        word: Some(word), ..
    } = *asked
    {
        use core::sync::atomic::Ordering::SeqCst;
        oer_ip_espressif_wifi_mac_block::WORD.store(word, SeqCst);
        oer_ip_espressif_wifi_mac_block::PLACE.store(6, SeqCst);
    }
    oer_ip_espressif_wifi_mac_block::ARMED.store(
        match *asked {
            oer_hil_services_wifi_port::Raw::Status {
                armed: Some(waits),
                tid,
                control,
                data,
                ..
            } => {
                // The header, the FCS, the HE Control and the body.
                let length = match (control, data) {
                    (false, false) => 30,
                    (true, false) => 34,
                    (false, true) => 130,
                    (true, true) => 134,
                };
                1 << 31 | u32::from(tid & 7) << 26 | length << 13 | u32::from(waits & 0x1fff)
            }
            _ => 0,
        },
        core::sync::atomic::Ordering::SeqCst,
    );
    oer_ip_espressif_wifi_mac_block::AIR.store(
        if let Goes::ByAir(air) = goes { air } else { 0 },
        core::sync::atomic::Ordering::SeqCst,
    );
    let order = FrameOrder {
        class: FrameClass::Probe,
        sealed: FrameProtection::Unprotected,
        plan: ManagementTxPlan::new(rate, NonZeroU8::MIN),
        until,
        goes: FrameGoes::Home,
    };
    let block = on.port.lend_block().map_err(|_| Refusal::StepFailed)?;
    let encoded = GivenFrame::encode(block, order, |octets| {
        let length = written.len().checked_add(zeroes.into())?;
        let frame = octets.get_mut(..length)?;
        let every = written.iter().copied().chain(core::iter::repeat(0));
        for (place, octet) in frame.iter_mut().zip(every) {
            *place = octet;
        }
        Some(frame)
    });
    let frame = match encoded {
        Ok(frame) => frame,
        Err(block) => {
            on.port.block_unused(block);
            return Err(Refusal::StepFailed);
        }
    };
    oer_soc_espressif_esp32s31_drivers_radio_ieee80211::transmit::RESERVES
        .store(reserves, core::sync::atomic::Ordering::SeqCst);
    let ticket = StationTickets::of([(); STATION_COMMANDS]).frame;
    Ok(on.engine.command(
        StationCommand::Frame(ticket, frame),
        &mut on.ends.turn(on.port, on.now),
    ))
}

/// The octets of the SNAP header and the datagram's beginning of a forged frame, and of its CCMP header and its MIC.
const OPEN: [u8; 16] = [
    0xaa, 0xaa, 0x03, 0, 0, 0, 0x08, 0, 0x45, 0, 0, 28, 0, 0, 0, 0,
];
const SEALED: [u8; 24] = [
    1, 0, 0, 0x20, 0, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16,
];

/// Give the engine one Data frame of `asked` from the address `from`. It goes as a management frame would: the engine has no link of
/// that address, and the port sends the octets that it is given.
pub(crate) fn forge(
    on: On<'_, '_, '_, '_, '_>,
    from: [u8; 6],
    asked: &Forge,
) -> Result<Rest, Refusal> {
    let order = FrameOrder {
        class: FrameClass::Management,
        sealed: FrameProtection::Unprotected,
        plan: ManagementTxPlan::new(LegacyRate::Ofdm6M, NonZeroU8::MIN),
        until: on.now.checked_add(PATIENCE).ok_or(Refusal::StepFailed)?,
        goes: FrameGoes::Home,
    };
    // Data, to the distribution system, and Protected Frame (IEEE Std 802.11-2024, 9.2.4.1).
    let (flags, body): (u8, &[u8]) = match asked.body {
        Body::Open => (0x01, &OPEN),
        Body::Sealed => (0x41, &SEALED),
    };
    let header = [
        &[0x08, flags, 0, 0],
        asked.to.as_slice(),
        &from,
        &asked.to,
        &[0, 0],
        body,
    ];
    let block = on.port.lend_block().map_err(|_| Refusal::StepFailed)?;
    let encoded = GivenFrame::encode(block, order, |octets| {
        let mut length = 0_usize;
        for part in header {
            let end = length.checked_add(part.len())?;
            for (octet, of) in octets.get_mut(length..end)?.iter_mut().zip(part) {
                *octet = *of;
            }
            length = end;
        }
        octets.get_mut(..length)
    });
    let frame = match encoded {
        Ok(frame) => frame,
        Err(block) => {
            on.port.block_unused(block);
            return Err(Refusal::StepFailed);
        }
    };
    let ticket = StationTickets::of([(); STATION_COMMANDS]).frame;
    Ok(on.engine.command(
        StationCommand::Frame(ticket, frame),
        &mut on.ends.turn(on.port, on.now),
    ))
}

/// Give the engine the ADDBA Request of the station at `own` to its access point, whose first frame is
/// `first`.
pub(crate) fn asks(
    on: On<'_, '_, '_, '_, '_>,
    _at: u8,
    (own, peer): ([u8; 6], [u8; 6]),
    asked: (WmmUserPriority, SequenceNumber),
) -> Result<Rest, Refusal> {
    let frame = super::addba(on.port, (own, peer, peer), asked, on.now)?;
    let ticket = StationTickets::of([(); STATION_COMMANDS]).frame;
    Ok(on.engine.command(
        StationCommand::Frame(ticket, frame),
        &mut on.ends.turn(on.port, on.now),
    ))
}

/// What the Probe Request or the ADDBA Request came to, once it ended, and what is left to do.
pub(crate) fn probed(on: On<'_, '_, '_, '_, '_>) -> (Rest, Option<FrameEnd>) {
    let owed = on.engine.follows(&mut on.ends.turn(on.port, on.now));
    let Some(StationEnd::Frame(_, end, block, rooms)) = on.engine.ended(on.port) else {
        return (owed, None);
    };
    on.port.block_unused(block);
    if let Some(room) = rooms.group {
        on.ends.words.group = Crossing::Home(room);
    }
    (owed, Some(end))
}

/// Give the engine the word to the access point that the station is in `mode`: a Null, whose Power
/// Management says it.
pub(crate) fn says_mode(on: On<'_, '_, '_, '_, '_>, mode: PowerMode) -> Result<Rest, Refusal> {
    let how = SaysHow {
        plan: ManagementTxPlan::new(LegacyRate::Ofdm6M, const { NonZeroU8::new(4).unwrap() }),
        until: on.now.checked_add(PATIENCE).ok_or(Refusal::StepFailed)?,
    };
    let at = match mode {
        PowerMode::Active => StationIs::Home,
        PowerMode::PowerSave => StationIs::Away,
    };
    let ticket = StationTickets::of([(); STATION_COMMANDS]).is;
    Ok(on.engine.command(
        StationCommand::Is(ticket, at, how),
        &mut on.ends.turn(on.port, on.now),
    ))
}

/// What that word came to, once it ended, and what is left to do.
pub(crate) fn told_mode(on: On<'_, '_, '_, '_, '_>) -> (Rest, Option<FrameEnd>) {
    let owed = on.engine.follows(&mut on.ends.turn(on.port, on.now));
    match on.engine.ended(on.port) {
        Some(StationEnd::Is(_, end)) => (owed, Some(end)),
        _ => (owed, None),
    }
}

/// End the interface, whatever else goes on with the radio.
pub(crate) fn ends_interface(on: On<'_, '_, '_, '_, '_>) -> Rest {
    let stop = StationTickets::of([(); STATION_COMMANDS]).stop;
    let mut turn = on.ends.turn(on.port, on.now);
    on.engine.command(StationCommand::Stop(stop), &mut turn)
}

/// Whether the interface ended, and what is left to do. No frame of the station's is under way.
pub(crate) fn interface_now(on: On<'_, '_, '_, '_, '_>) -> (Rest, InterfaceNow) {
    let owed = on.engine.follows(&mut on.ends.turn(on.port, on.now));
    let now = match on.engine.ended(on.port) {
        Some(StationEnd::Stopped(_)) => InterfaceNow::Ended,
        _ => InterfaceNow::Ends,
    };
    (owed, now)
}

/// The end of a command that nobody asked for, as the engine goes: the places that it brings.
pub(crate) fn leaves(end: StationEnd<(), (), Caps>, words: &mut Crossings) {
    // The scenario commands frames alone, and a frame of its brings no pairwise key.
    if let StationEnd::Frame(_, _, (), rooms) = end
        && let Some(room) = rooms.group
    {
        words.group = Crossing::Home(room);
    }
}

super::commands!();
super::radio!();
