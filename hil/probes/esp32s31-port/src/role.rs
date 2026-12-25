//! What the board is, by its build: a station, or an access point. Both name the
//! same things of the engine.

#[cfg(feature = "access-point")]
mod access_point;
#[cfg(not(feature = "access-point"))]
mod station;

#[cfg(feature = "access-point")]
pub(crate) use access_point::*;
#[cfg(not(feature = "access-point"))]
pub(crate) use station::*;

use oer_portable_time_values::Duration;
use oer_protocols_ieee80211_contracts_lower_mac::{ReceiveRule, SupportedFilter};
use oer_protocols_ieee80211_core_datapath::{
    engine::{InterfacePolicy, PeerPlace, ReceivePolicy},
    plane::{BssData, NewLink, PeerLink},
};
use oer_protocols_ieee80211_core_upper_mac::block_ack::BankShare;
use oer_protocols_ieee80211_wire::{
    data::DataHeaderTemplate, frame::FrameProtection, security::LinkProtection,
    sequence::SequenceNumber,
};

use crate::memory::{Caps, TX_BYTES};

/// The buffers that are out at once.
pub(crate) const LENT: usize = 4;
/// The receive window of an agreement: it leaves staging places free.
const WINDOW: usize = 16;
/// The longest payload behind an Ethernet header.
pub(crate) const MSDU: usize = TX_BYTES - DataHeaderTemplate::MAX_PREFIX_LEN;
/// The buffers that a section grants at the most.
const BUDGET: u8 = 2;

/// What the receive half goes by. Nothing here makes a hole or a fragment, and the network has
/// room at every round.
const RECEIVE: ReceivePolicy = ReceivePolicy {
    late: Duration::from_millis(20),
    gap: Duration::from_millis(50),
    reassembly: Duration::from_millis(500),
};

/// What the interface goes by.
fn policy() -> InterfacePolicy<Caps> {
    InterfacePolicy {
        bss: BssData::unknown(),
        agreements: BankShare::new(1),
    }
}

/// The place of a peer in the flowing data.
pub(crate) type PlaceOf<'a, 'r, 'e, 'p, 'id> =
    PeerPlace<'a, Engine<'r, 'e, 'p, 'id>, Part<'r, 'e, 'p, 'id>>;

/// The members of a BSS, received.
const MEMBERS: Option<SupportedFilter<Caps, Role>> = SupportedFilter::new(ReceiveRule::BSS_MEMBER);

/// A link without QoS, so without aggregates.
fn new_link(header: DataHeaderTemplate) -> NewLink {
    NewLink {
        data: PeerLink {
            header,
            retry: None,
            ht: None,
            windows: [None; 8],
            management: FrameProtection::Unprotected,
        },
        first: SequenceNumber::ZERO,
    }
}

/// How the link's data frames go.
pub(crate) const fn protection(asked: oer_hil_services_wifi_port::Protection) -> LinkProtection {
    match asked {
        oer_hil_services_wifi_port::Protection::Open => LinkProtection::Open,
        oer_hil_services_wifi_port::Protection::Sealed(_) => LinkProtection::Ccmp,
    }
}
