//! The station's interface: its one peer is its access point.

use core::num::NonZeroU8;

use oer_hil_services_wifi_port::{Key, Qos};
use oer_portable_memory_placement::Occupied;
use oer_portable_time_values::Duration;
use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};
use oer_protocols_ieee80211_contracts_lower_mac::{
    ManagementTxPlan, Station, StationReceive, SupportedFilter, TxPort as _,
};
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
use oer_protocols_ieee80211_core_datapath::{
    engine::{
        Agreed, Carrying, FlowingData, FrameClass, FrameEnd, FrameGoes, FrameKeys, FrameOrder,
        FreePeer, GivenFrame, GroupWord, STATION_COMMANDS, StationCommand, StationCommanded as _,
        StationEnd, StationLink, StationTickets,
    },
    names::PeerOf,
    plane::BssData,
};
use oer_protocols_ieee80211_core_upper_mac::block_ack::AgreementAsk;
use oer_protocols_ieee80211_wire::{
    address::{Bssid, OwnAddress},
    ccmp::{CcmpPacketNumber, GroupKeyId},
    data::DataHeaderTemplate,
    frame::FrameProtection,
    management::ProbeRequest,
    phy::LegacyRate,
    qos::WmmUserPriority,
    security::LinkProtection,
    sequence::SequenceNumber,
};

use super::{Engine, PlaceOf, WINDOW, new_link, peer_qos};
use crate::ends::{Crossing, Lent};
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
    SupportedFilter::new(oer_protocols_ieee80211_contracts_lower_mac::ReceiveRule::BSS_MEMBER).map(
        |filter| StationReceive::Bss {
            bssid: peer,
            filter,
        },
    )
}

/// Link the peer.
fn link<'r, 'e, 'p, 'id>(
    free: FreePeer<'_, Engine<'r, 'e, 'p, 'id>, Part<'r, 'e, 'p, 'id>>,
    (own, peer): (IndividualAddress, IndividualAddress),
    (protection, qos): (LinkProtection, Qos),
    turn: &mut Lent<'_, 'e, 'p, 'id>,
) -> Option<oer_protocols_ieee80211_core_datapath::engine::Rest> {
    let header = DataHeaderTemplate::to_access_point(
        OwnAddress::new(own),
        Bssid::new(peer)?,
        peer_qos(qos),
        protection,
    );
    let link = StationLink {
        bss: BssData::unknown(),
        link: new_link(header, qos),
    };
    Some(free.link(link, Carrying::Carrying, turn))
}

/// The rates that a Probe Request names, in units of 500 kb/s: the basic ones of 802.11g.
const RATES: [u8; 3] = [0x0c, 0x18, 0x30];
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
    let block = on.port.lend_block().map_err(|_| Refusal::StepFailed)?;
    let encoded = GivenFrame::encode(block, order, |octets| {
        ProbeRequest {
            destination: Eui48::BROADCAST,
            source: Eui48::new(own),
            bssid: Eui48::BROADCAST,
            sequence_number: SequenceNumber::ZERO,
            ssid: oer_hil_services_wifi_port::SSID,
            supported_rates: &RATES,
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

/// What the Probe Request came to, once it ended, and what is left to do.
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

/// Ask the access point for an agreement: the TID's data waits for the answer.
pub(crate) fn ask(on: On<'_, '_, '_, '_, '_>, asked: AgreementAsk) -> Result<Rest, Refusal> {
    let mut data = flowing(on.engine).ok_or(Refusal::NotUp)?;
    let PeerPlace::Linked(_) = data.access_point() else {
        return Err(Refusal::NotLinked);
    };
    let ticket = StationTickets::of([(); STATION_COMMANDS]).ask;
    Ok(on.engine.command(
        StationCommand::Ask(ticket, asked),
        &mut on.ends.turn(on.port, on.now),
    ))
}

/// What the request came to, once it ended.
pub(crate) fn asked(on: On<'_, '_, '_, '_, '_>) -> Option<FrameEnd> {
    match on.engine.ended(on.port) {
        Some(StationEnd::Asked(_, end)) => Some(end),
        // Nothing else is under way.
        Some(_) | None => None,
    }
}

/// The TID's data goes so from now on.
pub(crate) fn agrees(on: On<'_, '_, '_, '_, '_>, tid: WmmUserPriority, agreed: Agreed) -> Rest {
    let ticket = StationTickets::of([(); STATION_COMMANDS]).agreement;
    let owed = on.engine.command(
        StationCommand::Agreement(ticket, tid, agreed),
        &mut on.ends.turn(on.port, on.now),
    );
    // It is so as it is taken: the end gives the ticket back.
    let _: Option<StationEnd<(), _, _>> = on.engine.ended(on.port);
    owed
}

super::commands!();
super::radio!();
