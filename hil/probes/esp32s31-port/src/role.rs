//! What the board is, by its build: a station, an access point, or both on one radio. Each names
//! the same things of the engine, and the interfaces' own modules act on them.

#[cfg(all(feature = "access-point", feature = "both"))]
compile_error!("a board is an access point alone or both, not each");

mod commands;
use commands::{commands, radio};

#[cfg(feature = "access-point")]
mod access_point;
#[cfg(feature = "both")]
mod both;
#[cfg(not(any(feature = "access-point", feature = "both")))]
mod station;

#[cfg(any(feature = "access-point", feature = "both"))]
mod as_access_point;
#[cfg(not(feature = "access-point"))]
mod as_station;

#[cfg(feature = "access-point")]
pub(crate) use access_point::*;
#[cfg(feature = "both")]
pub(crate) use both::*;
#[cfg(not(any(feature = "access-point", feature = "both")))]
pub(crate) use station::*;

use oer_hil_services_wifi_port::{Key, Protection, Qos};
use oer_portable_memory_placement::Occupied;
use oer_portable_time_values::{Duration, Instant};
use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
use oer_protocols_ieee80211_core_datapath::{
    AggregateRetry,
    engine::{EmptyKeyRoom, InterfacePolicy, KeyRoom, NewKey, PeerPlace, ReceivePolicy},
    plane::{BssData, HtLimits, NewLink, PeerLink},
};
use oer_protocols_ieee80211_core_upper_mac::{block_ack::BankShare, ccmp::CcmpPacketNumberStep};
use oer_protocols_ieee80211_wire::{
    ampdu::PsduOctets,
    data::{DataHeaderTemplate, PeerQos},
    frame::FrameProtection,
    ht::MinimumMpduStartSpacing,
    security::LinkProtection,
    sequence::SequenceNumber,
};

use crate::ends::Ends;
use crate::memory::{Caps, MPDU, ProbePort};

/// The clients that an access point has places for.
#[cfg(any(feature = "access-point", feature = "both"))]
const CLIENTS: usize = oer_hil_services_wifi_port::CLIENTS;
/// The buffers that are out at once.
pub(crate) const LENT: usize = 4;
/// The receive window of an agreement: it leaves staging places free.
pub(crate) const WINDOW: usize = 16;
/// The longest payload behind an Ethernet header.
pub(crate) const MSDU: usize = MPDU - DataHeaderTemplate::MAX_PREFIX_LEN;
/// The buffers that a section grants at the most.
const BUDGET: u8 = 2;

/// What the receive half goes by. Nothing here makes a hole or a fragment, and the network has
/// room at every round.
const RECEIVE: ReceivePolicy = ReceivePolicy {
    late: Duration::from_millis(20),
    first: Duration::from_millis(60),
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

/// The place of a peer in the flowing data of the interface `M`.
type PlaceOf<'a, 'r, 'e, 'p, 'id, M> = PeerPlace<'a, Engine<'r, 'e, 'p, 'id>, M>;

/// The engine with what a section of it is lent.
pub(crate) struct On<'a, 'r, 'e, 'p, 'id> {
    pub(crate) engine: &'a mut Engine<'r, 'e, 'p, 'id>,
    pub(crate) ends: &'a mut Ends<'id>,
    pub(crate) port: &'a mut ProbePort<'e, 'p, 'id>,
    pub(crate) now: Instant,
}

#[cfg(feature = "both")]
impl<'r, 'e, 'p, 'id> On<'_, 'r, 'e, 'p, 'id> {
    /// The same, for one interface before the other.
    const fn again(&mut self) -> On<'_, 'r, 'e, 'p, 'id> {
        On {
            engine: self.engine,
            ends: self.ends,
            port: self.port,
            now: self.now,
        }
    }
}

/// The station at `address`.
const fn individual(address: [u8; 6]) -> Option<IndividualAddress> {
    IndividualAddress::new(Eui48::new(address))
}

/// The octets of the scenario's keys, which are no secret.
const fn key(key: Key) -> [u8; 16] {
    match key {
        Key::First => [0x31; 16],
        Key::Second => [0x32; 16],
        Key::Third => [0x33; 16],
        Key::Fourth => [0x34; 16],
    }
}

/// A pairwise key of `peer` in its place.
fn new_key(room: EmptyKeyRoom, peer: IndividualAddress, named: Key) -> KeyRoom {
    Occupied::fill(
        room,
        NewKey {
            peer,
            key: Ccmp128Key::new(&key(named)),
            step: CcmpPacketNumberStep::ONE,
        },
    )
}

/// The aggregates that a frame may miss.
const MISSES: AggregateRetry = AggregateRetry { attempts: 4 };

/// The engine's word of a link whose frames are as `asked`.
const fn peer_qos(asked: Qos) -> PeerQos {
    match asked {
        Qos::Without => PeerQos::NonQos,
        Qos::With => PeerQos::Qos,
    }
}

/// A link. Without QoS it has no aggregates; with it they are what any HT station takes.
fn new_link(header: DataHeaderTemplate, qos: Qos) -> NewLink {
    let (retry, ht) = match qos {
        Qos::Without => (None, None),
        Qos::With => (
            Some(MISSES),
            Some(HtLimits {
                spacing: MinimumMpduStartSpacing::NoRestriction,
                max_length: PsduOctets::new(65_535),
            }),
        ),
    };
    NewLink {
        data: PeerLink {
            header,
            retry,
            ht,
            windows: [None; 8],
            management: FrameProtection::Unprotected,
        },
        first: SequenceNumber::ZERO,
    }
}

/// How the link's data frames go.
const fn protection(asked: Protection) -> LinkProtection {
    match asked {
        Protection::Open => LinkProtection::Open,
        Protection::Sealed(_) => LinkProtection::Ccmp,
    }
}
