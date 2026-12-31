//! The access point's interface: its clients are told of it, whatever its beacons say.

use oer_portable_memory_placement::Occupied;
use oer_portable_time_values::Duration;
use oer_portable_values_bounded::bits::U8;
use oer_protocols_ieee802_wire::IndividualAddress;
use oer_protocols_ieee80211_contracts_lower_mac::BssChannel;
use oer_protocols_ieee80211_contracts_lower_mac::{
    AccessPoint, AccessPointReceive, Ieee80211Capabilities, ReceiveFilter, SupportedFilter,
    TxPort as _,
};
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
use oer_protocols_ieee80211_core_datapath::{
    engine::{
        AccessPointCommanded as _, AccessPointEnd, BSS_COMMANDS, BssCommand, BssEnd, BssFacts,
        BssKeys, BssSays, BssTickets, Carrying, FlowingData, FrameEnd, FrameTo, FreePeer,
        GroupWindow, NotStarted, Starts,
    },
    names::Client,
    plane::BssData,
    plane::ClientLink,
};
use oer_protocols_ieee80211_wire::{
    ap::profile::{Advertisement, ApChannel, LegacyRates},
    beacon::DtimPeriod,
    ccmp::GroupKeyId,
    channel::Channel,
    country::BssCountry,
    data::DataLinkEnds,
    extensions::wmm::{TxopLimit, Uapsd, WmmAcParameters, WmmParameterSet},
    ht::{HtAmpduParameters, HtCapabilityInfo, HtLocalCapabilities},
    management::CapabilityInformation,
    phy::LegacyRate,
    security::BssSecurityElements,
    ssid::Ssid,
    tsf::{BeaconInterval, TimeUnits},
};

use oer_protocols_radio_regulatory::{Country, RegulatoryDomain};

use super::{CLIENTS, Engine, InterfaceNow, PlaceOf, WINDOW, link_rates, new_link};
use crate::ends::{Crossing, Crossings, Lent, Steadily};
use crate::memory::{Caps, ProbePort, STAGING};

pub(super) const AGREEMENTS: usize = 1;
/// The peers of the interface.
const COUNT: usize = CLIENTS;
/// Its group key's place is its group's.
pub(crate) type Part<'r, 'e, 'p, 'id> = oer_protocols_ieee80211_core_datapath::engine::Part<
    'r,
    'id,
    ProbePort<'e, 'p, 'id>,
    AccessPoint,
    Steadily,
    CLIENTS,
    0,
    AGREEMENTS,
    STAGING,
    WINDOW,
>;
type Flowing<'a, 'r, 'e, 'p, 'id> = FlowingData<'a, Engine<'r, 'e, 'p, 'id>, Part<'r, 'e, 'p, 'id>>;
type Name = Client<CLIENTS>;

/// The place of the peer `name`.
fn peer<'a, 'r, 'e, 'p, 'id>(
    data: &'a mut Flowing<'_, 'r, 'e, 'p, 'id>,
    name: Name,
) -> PlaceOf<'a, 'r, 'e, 'p, 'id, Part<'r, 'e, 'p, 'id>> {
    data.client(name)
}

/// What it asks to receive: its BSS and the Probe Requests that it answers.
const RECEIVES: ReceiveFilter = Caps::CAPS.access_point_receive_filters;

/// What is received: its own BSS, whoever the peer is.
fn rule(_peer: IndividualAddress) -> Option<AccessPointReceive<Caps>> {
    SupportedFilter::new(RECEIVES).map(|filter| AccessPointReceive { filter })
}

/// Link the peer.
fn link<'r, 'e, 'p, 'id>(
    free: FreePeer<'_, Engine<'r, 'e, 'p, 'id>, Part<'r, 'e, 'p, 'id>>,
    (own, peer): (IndividualAddress, IndividualAddress),
    join: &Join,
    turn: &mut Lent<'_, 'e, 'p, 'id>,
) -> Option<oer_protocols_ieee80211_core_datapath::engine::Rest> {
    let ends = DataLinkEnds::to_client(peer, own, super::qos(join.traffic));
    Some(free.link(
        ClientLink {
            link: new_link(ends),
            rates: link_rates()?,
        },
        Carrying::Carrying,
        turn,
    ))
}

/// What the network advertises. Nobody joins by it: the host tells each board its peers.
const ADVERTISEMENT: Advertisement = match Advertisement::new(
    LegacyRates::DSSS_BASIC,
    HtLocalCapabilities::new(
        HtCapabilityInfo::from_bytes([0x6c, 0x10]),
        HtAmpduParameters::from_bytes([0x03]),
    ),
    WmmParameterSet::new(
        U8::constant::<4>(),
        Uapsd::NotSupported,
        [WmmAcParameters {
            admission_control_mandatory: false,
            aifsn: U8::constant::<3>(),
            ecw_min: U8::constant::<4>(),
            ecw_max: U8::constant::<10>(),
            txop_limit: TxopLimit::new(0),
        }; 4],
    ),
    CapabilityInformation::from_bytes([0x21, 0x04]),
) {
    Some(advertisement) => advertisement,
    None => panic!("the advertisement leaves Privacy to the security"),
};

/// Where the BSS may be: on the stand's channel, as the domain of the stand permits it.
static COUNTRY: BssCountry = {
    let domain = match Country::new(*b"DE") {
        Ok(country) => RegulatoryDomain::of(country),
        Err(_) => None,
    };
    let Some(domain) = domain else {
        panic!("the stand has a domain");
    };
    let channel = Channel::from_ghz2_4_channel(crate::channel::CHANNEL);
    match BssChannel::<Caps>::all(&domain, &ADVERTISEMENT, [channel]) {
        Ok(channels) => BssChannel::country(&channels),
        Err(_) => panic!("the domain permits the channel"),
    }
};

/// What the BSS says of itself: an open network, whatever its keys are.
fn says() -> Option<BssSays> {
    Some(BssSays {
        advertisement: ADVERTISEMENT,
        ssid: Ssid::new(oer_hil_services_wifi_port::SSID).ok()?,
        channel: ApChannel::new(crate::channel::CHANNEL.into(), &ADVERTISEMENT)?,
        country: &COUNTRY,
        interval: BeaconInterval::new(TimeUnits::new(oer_hil_services_wifi_port::BEACON_UNITS))?,
        dtim: DtimPeriod::new(2)?,
        security: BssSecurityElements::OPEN,
        answers: Duration::from_millis(4),
    })
}

/// Start the BSS: what it receives and says, and its group, sealed under the key of `group` when
/// there is one.
pub(crate) fn start_bss(on: On<'_, '_, '_, '_, '_>, group: Protection) -> Result<Rest, Refusal> {
    let receives = AccessPointReceive {
        filter: SupportedFilter::new(RECEIVES).ok_or(Refusal::StepFailed)?,
    };
    let says = says().ok_or(Refusal::StepFailed)?;
    let room = on.ends.words.bss.take()?;
    let keys = match group {
        Protection::Open => BssKeys::Open,
        Protection::Sealed(octets) => BssKeys::Ccmp128 {
            spp: Spp::NotNegotiated,
            key_id: GroupKeyId::new(oer_hil_services_wifi_port::GROUP_KEY_ID)
                .ok_or(Refusal::StepFailed)?,
            key: Occupied::fill(
                on.ends.words.bss_key.take()?,
                Ccmp128Key::new(&super::key(octets)),
            ),
        },
    };
    let facts = BssFacts {
        bss: BssData::unknown(),
        rule: receives,
        group_rate: LegacyRate::Ofdm24M,
        // One frame, and the one ahead of it.
        window: const { GroupWindow::new(core::num::NonZeroU8::new(2).unwrap()) },
        says,
    };
    let start = BssTickets::of([(); BSS_COMMANDS]).start;
    let owed = on.engine.bss(
        BssCommand::Start(start, Occupied::fill(room, facts), keys),
        &mut on.ends.turn(on.port, on.now),
    );
    // A start ends as it is taken.
    match on.engine.bss_ended(on.port) {
        Some(BssEnd::Started(_, starts, key)) => {
            if let Some(room) = key {
                on.ends.words.bss_key = Crossing::Home(room);
            }
            match starts {
                Starts::Started(_) => Ok(owed),
                Starts::Refused(why, room) => {
                    on.ends.words.bss = Crossing::Home(room);
                    Err(match why {
                        NotStarted::Stopped => Refusal::NotUp,
                        NotStarted::Runs => Refusal::StepFailed,
                    })
                }
            }
        }
        Some(
            BssEnd::Frame(..) | BssEnd::Protected(..) | BssEnd::Switches(..) | BssEnd::Stopped(..),
        )
        | None => Err(Refusal::StepFailed),
    }
}

/// Give the engine the ADDBA Request of the access point at `own` to its client `at`, whose first
/// frame is `first`.
pub(crate) fn asks(
    on: On<'_, '_, '_, '_, '_>,
    at: u8,
    (own, peer): ([u8; 6], [u8; 6]),
    asked: (WmmUserPriority, SequenceNumber),
) -> Result<Rest, Refusal> {
    let to = FrameTo::Client(named(at)?);
    let frame = super::addba(on.port, (own, peer, own), asked, on.now)?;
    let [ticket, ..] = BssTickets::of([(); BSS_COMMANDS]).frames;
    Ok(on.engine.bss(
        BssCommand::Frame(ticket, to, frame),
        &mut on.ends.turn(on.port, on.now),
    ))
}

/// MEASURE: give the engine a frame of the host's.
pub(crate) fn raw(
    on: On<'_, '_, '_, '_, '_>,
    asked: &oer_hil_services_wifi_port::Raw,
) -> Result<Rest, Refusal> {
    use oer_hil_services_wifi_port::Goes;
    let until = on
        .now
        .checked_add(Duration::from_millis(100))
        .ok_or(Refusal::StepFailed)?;
    let (zeroes, goes, _) = asked.goes();
    let written = asked.octets();
    let (rate, reserves) = match goes {
        Goes::Alone => (oer_protocols_ieee80211_wire::phy::LegacyRate::Ofdm6M, 0),
        Goes::ByRts => (oer_protocols_ieee80211_wire::phy::LegacyRate::Dsss1M, 1),
        Goes::ByWideRts => (oer_protocols_ieee80211_wire::phy::LegacyRate::Ofdm6M, 2),
    };
    let order = oer_protocols_ieee80211_core_datapath::engine::FrameOrder {
        class: oer_protocols_ieee80211_core_datapath::engine::FrameClass::Probe,
        sealed: oer_protocols_ieee80211_wire::frame::FrameProtection::Unprotected,
        plan: oer_protocols_ieee80211_contracts_lower_mac::ManagementTxPlan::new(
            rate,
            core::num::NonZeroU8::MIN,
        ),
        until,
        goes: oer_protocols_ieee80211_core_datapath::engine::FrameGoes::Home,
    };
    let block = on.port.lend_block().map_err(|_| Refusal::StepFailed)?;
    let encoded =
        oer_protocols_ieee80211_core_datapath::engine::GivenFrame::encode(block, order, |octets| {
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
    let [ticket, ..] = BssTickets::of([(); BSS_COMMANDS]).frames;
    Ok(on.engine.bss(
        BssCommand::Frame(ticket, FrameTo::Nobodys, frame),
        &mut on.ends.turn(on.port, on.now),
    ))
}

/// What the ADDBA Request came to, once it ended, and what is left to do.
pub(crate) fn asked(on: On<'_, '_, '_, '_, '_>) -> (Rest, Option<FrameEnd>) {
    let owed = on.engine.clients_follow(&mut on.ends.turn(on.port, on.now));
    let Some(BssEnd::Frame(_, end, block, _)) = on.engine.bss_ended(on.port) else {
        return (owed, None);
    };
    on.port.block_unused(block);
    (owed, Some(end))
}

/// The radio stopped, and the interface's data rests: the BSS that ran ends, and the place of its
/// facts comes back.
pub(crate) fn end_bss(on: On<'_, '_, '_, '_, '_>) {
    let stop = BssTickets::of([(); BSS_COMMANDS]).stop;
    let _owed = on
        .engine
        .bss(BssCommand::Stop(stop), &mut on.ends.turn(on.port, on.now));
    if let Some(BssEnd::Stopped(_, Some(room))) = on.engine.bss_ended(on.port) {
        on.ends.words.bss = Crossing::Home(room);
    }
}

/// End the interface, whatever else goes on with the radio.
pub(crate) fn ends_interface(on: On<'_, '_, '_, '_, '_>) -> Rest {
    let stop = BssTickets::of([(); BSS_COMMANDS]).stop;
    let mut turn = on.ends.turn(on.port, on.now);
    on.engine.bss(BssCommand::Stop(stop), &mut turn)
}

/// Whether the interface ended, and what is left to do: the place of its BSS's facts comes back with
/// the end. No frame of the BSS's is under way.
pub(crate) fn interface_now(on: On<'_, '_, '_, '_, '_>) -> (Rest, InterfaceNow) {
    let owed = on.engine.clients_follow(&mut on.ends.turn(on.port, on.now));
    let Some(BssEnd::Stopped(_, room)) = on.engine.bss_ended(on.port) else {
        return (owed, InterfaceNow::Ends);
    };
    if let Some(room) = room {
        on.ends.words.bss = Crossing::Home(room);
    }
    (owed, InterfaceNow::Ended)
}

/// The end of a command that nobody asked for, as the engine goes: the places that it brings.
pub(crate) fn leaves(end: AccessPointEnd<(), Caps, CLIENTS>, words: &mut Crossings) {
    // The scenario links its clients with no word, and gives no frame.
    match end {
        AccessPointEnd::Bss(BssEnd::Started(_, starts, key)) => {
            if let Some(room) = key {
                words.bss_key = Crossing::Home(room);
            }
            if let Starts::Refused(_, room) = starts {
                words.bss = Crossing::Home(room);
            }
        }
        AccessPointEnd::Bss(BssEnd::Stopped(_, Some(room))) => words.bss = Crossing::Home(room),
        AccessPointEnd::Bss(
            BssEnd::Stopped(_, None)
            | BssEnd::Frame(..)
            | BssEnd::Protected(..)
            | BssEnd::Switches(..),
        )
        | AccessPointEnd::Client(_)
        | AccessPointEnd::Query(_)
        | AccessPointEnd::Watch(_) => {}
    }
}

super::commands!();
// Of a radio that is both, the station's answers.
#[cfg(not(feature = "both"))]
super::radio!();
