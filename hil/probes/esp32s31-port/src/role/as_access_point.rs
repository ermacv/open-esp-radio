//! The access point's interface: its clients are told of it, for it has no beacon and no group.

use oer_portable_memory_placement::Occupied;
use oer_protocols_ieee802_wire::IndividualAddress;
use oer_protocols_ieee80211_contracts_lower_mac::{
    AccessPoint, AccessPointReceive, PhyRate, SupportedFilter,
};
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
use oer_protocols_ieee80211_core_datapath::{
    engine::{
        AccessPointCommanded as _, BSS_COMMANDS, BssCommand, BssEnd, BssFacts, BssKeys, BssTickets,
        Carrying, FlowingData, FreePeer, Starts,
    },
    names::Client,
    plane::BssData,
};
use oer_protocols_ieee80211_core_upper_mac::ccmp::CcmpPacketNumberStep;
use oer_protocols_ieee80211_wire::{
    ccmp::GroupKeyId,
    data::{DataHeaderTemplate, PeerQos},
    phy::LegacyRate,
    security::LinkProtection,
};

use super::{CLIENTS, Engine, PlaceOf, WINDOW, new_link};
use crate::ends::{Crossing, Lent};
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

/// What is received: its own BSS, whoever the peer is.
fn rule(_peer: IndividualAddress) -> Option<AccessPointReceive<Caps>> {
    SupportedFilter::new(crate::memory::ACCESS_POINT_RECEIVES)
        .map(|filter| AccessPointReceive { filter })
}

/// Link the peer.
fn link<'r, 'e, 'p, 'id>(
    free: FreePeer<'_, Engine<'r, 'e, 'p, 'id>, Part<'r, 'e, 'p, 'id>>,
    (own, peer): (IndividualAddress, IndividualAddress),
    protection: LinkProtection,
    turn: &mut Lent<'_, 'e, 'p, 'id>,
) -> Option<oer_protocols_ieee80211_core_datapath::engine::Rest> {
    let header = DataHeaderTemplate::to_client(peer, own, PeerQos::NonQos, protection);
    Some(free.link(new_link(header), Carrying::Carrying, turn))
}

/// Start the BSS: what it receives, and its group, sealed under the key of `group` when there is one.
pub(crate) fn start_bss(on: On<'_, '_, '_, '_, '_>, group: Protection) -> Result<Rest, Refusal> {
    let receives = AccessPointReceive {
        filter: SupportedFilter::new(crate::memory::ACCESS_POINT_RECEIVES)
            .ok_or(Refusal::StepFailed)?,
    };
    let keys = match group {
        Protection::Open => BssKeys::Open,
        Protection::Sealed(octets) => BssKeys::Ccmp128 {
            spp: Spp::NotNegotiated,
            key_id: GroupKeyId::new(oer_hil_services_wifi_port::GROUP_KEY_ID)
                .ok_or(Refusal::StepFailed)?,
            key: Ccmp128Key::new(&super::key(octets)),
            step: CcmpPacketNumberStep::ONE,
        },
    };
    let room = on.ends.words.bss.take()?;
    let facts = BssFacts {
        bss: BssData::unknown(),
        rule: receives,
        keys,
        group_rate: PhyRate::Legacy(LegacyRate::Ofdm24M),
    };
    let start = BssTickets::of([(); BSS_COMMANDS]).start;
    let owed = on.engine.bss(
        BssCommand::Start(start, Occupied::fill(room, facts)),
        &mut on.ends.turn(on.port, on.now),
    );
    // A start ends as it is taken.
    match on.engine.bss_ended(on.port) {
        Some(BssEnd::Started(_, starts, room)) => {
            on.ends.words.bss = Crossing::Home(room);
            match starts {
                Starts::Started => Ok(owed),
                Starts::Stopped => Err(Refusal::NotUp),
                Starts::NoRate => Err(Refusal::StepFailed),
            }
        }
        Some(BssEnd::Frame(..) | BssEnd::Protected(..) | BssEnd::Stopped(_)) | None => {
            Err(Refusal::StepFailed)
        }
    }
}

super::commands!();
// Of a radio that is both, the station's answers.
#[cfg(not(feature = "both"))]
super::radio!();
