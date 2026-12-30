//! What the board is, by its build: a station, an access point, or both on one radio. Each names
//! the same things of the engine, and the interfaces' own modules act on them.

#[cfg(all(feature = "access-point", feature = "both"))]
compile_error!("a board is an access point alone or both, not each");

mod commands;
use commands::{commands, radio};
use oer_protocols_ieee80211_core_upper_mac::protection::RtsThreshold;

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

use oer_hil_services_wifi_port::{Interface, Key, Refusal, Traffic};
use oer_portable_memory_placement::Occupied;
use oer_portable_time_values::{Duration, Instant, NonZeroDuration};
use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};
use oer_protocols_ieee80211_contracts_lower_mac::{
    LinkMetric, ManagementTxPlan, Running, Stopped, TxPort as _, TxTypes,
};
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
use oer_protocols_ieee80211_core_datapath::{
    AggregateRetry,
    engine::{
        EmptyKeyRoom, EngineData, FrameClass, FrameGoes, FrameOrder, GivenFrame, InterfacePolicy,
        KeyRoom, NewKey, Peer, PeerPlace, ReceivePolicy, Rest,
    },
    plane::{BssData, HtLimits, LinkRates, PeerLink},
};
use oer_protocols_ieee80211_core_upper_mac::{
    block_ack::BankShare,
    phy_mode::PeerFormat,
    rate_control::{NegotiatedLegacyRates, RatePeer},
};
use oer_protocols_ieee80211_wire::{
    ampdu::PsduOctets,
    block_ack::frame::{
        ADDBA_ACTION_BODY_LEN, AmsduSupport, BlockAckTimeout, BlockAckWindow, encode_addba_request,
    },
    data::{DataHeaderTemplate, DataLinkEnds, PeerQos},
    frame::{FrameControlFields, FrameProtection, ManagementSubtype},
    ht::MinimumMpduStartSpacing,
    management::{DialogToken, MANAGEMENT_HEADER_LEN},
    phy::LegacyRate,
    power::Dbm,
    sequence::SequenceNumber,
};

use core::num::NonZeroU8;

use crate::ends::{Ends, PRIORITY, Steady};
use crate::memory::{Caps, MPDU, ProbePort};
use crate::radio::Identity;

/// The clients that an access point has places for: the most that a network of ours serves, so that the
/// image's check of copies speaks of its tables. The scenario names the first few of them.
#[cfg(any(feature = "access-point", feature = "both"))]
pub(crate) const CLIENTS: usize = 15;
#[cfg(any(feature = "access-point", feature = "both"))]
const _: () = {
    if CLIENTS < oer_hil_services_wifi_port::CLIENTS {
        panic!("each client that the host may name has a place");
    }
};
/// The board's address in each interface's network.
pub(crate) fn owns(identity: &Identity) -> [[u8; 6]; crate::memory::SIDES] {
    let of_station = cfg!(not(feature = "access-point"));
    let first = if of_station {
        identity.station
    } else {
        identity.ap
    };
    let mut owns = [identity.ap.get().octets(); crate::memory::SIDES];
    if let Some(own) = owns.first_mut() {
        *own = first.get().octets();
    }
    owns
}

/// The host's numbers of the peers of the interface `of`: of a radio that is both, zero is the station's.
pub(crate) fn peers_of(of: Interface) -> core::ops::Range<u8> {
    let every = u8::try_from(oer_hil_services_wifi_port::PEERS).unwrap_or(u8::MAX);
    match of {
        Interface::Station => 0..1,
        Interface::AccessPoint if cfg!(feature = "both") => 1..every,
        Interface::AccessPoint => 0..every,
    }
}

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
    gap: NonZeroDuration::constant::<50_000>(),
    reassembly: Duration::from_millis(500),
};

/// What the interface goes by.
fn policy(steady: &'static Steady) -> InterfacePolicy<Caps, &'static Steady> {
    InterfacePolicy {
        bss: BssData::unknown(),
        rts: RtsThreshold::At(PsduOctets::new(1_000)),
        agreements: BankShare::new(1),
        rates: steady,
    }
}

/// A block of the port's transmit side.
type Block = <ProbePort<'static, 'static, 'static> as TxTypes>::Block;

/// The place of a peer in the flowing data of the interface `M`.
type PlaceOf<'a, 'r, 'e, 'p, 'id, M> = PeerPlace<'a, Engine<'r, 'e, 'p, 'id>, M>;

/// The engine with what a section of it is lent.
pub(crate) struct On<'a, 'r, 'e, 'p, 'id> {
    pub(crate) engine: &'a mut Engine<'r, 'e, 'p, 'id>,
    pub(crate) ends: &'a mut Ends,
    pub(crate) port: &'a mut ProbePort<'e, 'p, 'id>,
    pub(crate) now: Instant,
}

#[cfg(feature = "both")]
impl<'r, 'e, 'p, 'id> On<'_, 'r, 'e, 'p, 'id> {
    /// The same, lent on.
    fn again(&mut self) -> On<'_, 'r, 'e, 'p, 'id> {
        On {
            engine: self.engine,
            ends: self.ends,
            port: self.port,
            now: self.now,
        }
    }
}

/// The radio runs: the data flows, whatever interfaces the board has.
pub(crate) fn flows<'id>(engine: &mut Engine<'_, '_, '_, 'id>, running: &Running<'id>) {
    if let EngineData::Rested(rested) = engine.data() {
        let _flowing = rested.flows(running);
    }
}

/// The data stops, before the radio does.
pub(crate) fn stops(on: On<'_, '_, '_, '_, '_>) -> Option<Rest> {
    match on.engine.data() {
        EngineData::Flowing(data) => Some(data.stop(&mut on.ends.turn(on.port, on.now))),
        EngineData::Rested(_) | EngineData::Stopped(_) => None,
    }
}

/// How far the command that ends an interface came.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum InterfaceNow {
    /// Something of it is in the port or on the air still.
    Ends,
    /// It is empty.
    Ended,
}

/// The radio stopped: the places of the data rest.
pub(crate) fn rests<'id>(on: On<'_, '_, '_, '_, 'id>, stopped: &Stopped<'id>) {
    if let EngineData::Stopped(data) = on.engine.data() {
        data.rest(stopped, on.port, &mut on.ends.losses);
    }
}

/// The place in which a key came is back, once the engine wrote that key, or erased it with the end
/// of its link. There is one for both interfaces, so every peer of the radio is asked, the other's too.
pub(crate) fn keys_home(on: &mut On<'_, '_, '_, '_, '_>) {
    for peer in Peer::<PEERS>::every() {
        if let Some(room) = on.engine.key_room(peer) {
            on.ends.told.key = crate::ends::Crossing::Home(room);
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
        },
    )
}

/// What a link's controller is made of. The probe's asks for none of it.
fn link_rates() -> Option<LinkRates> {
    Some(LinkRates {
        peer: RatePeer {
            legacy_rates: NegotiatedLegacyRates::from_rate_elements(&[0x0c, 0x30], &[])?,
            format: PeerFormat::NonHt,
        },
        metric: LinkMetric::new(Dbm::new(0), Dbm::new(0)),
    })
}

/// A link. Its frames go in aggregates under an agreement alone, which a link without QoS never has:
/// the peer takes them back to back, as many octets as an HT one can.
fn new_link(ends: DataLinkEnds) -> PeerLink {
    PeerLink {
        ends,
        retry: Some(AggregateRetry {
            attempts: oer_hil_services_wifi_port::ATTEMPTS,
        }),
        ht: Some(HtLimits {
            spacing: MinimumMpduStartSpacing::NoRestriction,
            max_length: PsduOctets::new(65_535),
        }),
        windows: [None; 8],
        management: FrameProtection::Unprotected,
        sleeps: Duration::ZERO,
    }
}

/// Whether the link's data has the QoS Control field.
const fn qos(asked: Traffic) -> PeerQos {
    match asked {
        Traffic::Plain => PeerQos::NonQos,
        Traffic::Qos => PeerQos::Qos,
    }
}

/// How long an ADDBA Request may wait for the air.
const ASKS: Duration = Duration::from_millis(100);

/// The frame that is written next.
pub(crate) static NEXT: [core::sync::atomic::AtomicU8; 480] =
    [const { core::sync::atomic::AtomicU8::new(0) }; 480];

/// The frame of `asked`.
fn written(
    port: &mut ProbePort<'_, '_, '_>,
    asked: &oer_hil_services_wifi_port::Write,
    now: Instant,
) -> Result<GivenFrame<Block>, Refusal> {
    let order = FrameOrder {
        class: if asked.as_data {
            FrameClass::Eapol(PRIORITY, PeerQos::Qos)
        } else {
            FrameClass::Management
        },
        // The highest bit: the frame goes under the pairwise key.
        sealed: if asked.attempts & 0x80 == 0 {
            FrameProtection::Unprotected
        } else {
            FrameProtection::Protected
        },
        plan: ManagementTxPlan::new(
            LegacyRate::Ofdm24M,
            NonZeroU8::new(asked.attempts & 0x7f).unwrap_or(NonZeroU8::MIN),
        ),
        until: now.checked_add(ASKS).ok_or(Refusal::StepFailed)?,
        goes: FrameGoes::Home,
    };
    let block = port.lend_block().map_err(|_| Refusal::StepFailed)?;
    GivenFrame::encode(block, order, |octets| {
        let frame = octets.get_mut(..asked.length.into())?;
        for (place, octet) in frame.iter_mut().zip(&NEXT) {
            *place = octet.load(core::sync::atomic::Ordering::SeqCst);
        }
        Some(frame)
    })
    .map_err(|block| {
        port.block_unused(block);
        Refusal::StepFailed
    })
}

/// The ADDBA Request of `own` to `peer` in the network `bssid`: an agreement of [`WINDOW`] frames of
/// best effort, whose first one is `first`.
fn addba(
    port: &mut ProbePort<'_, '_, '_>,
    (own, peer, bssid): ([u8; 6], [u8; 6], [u8; 6]),
    first: SequenceNumber,
    now: Instant,
) -> Result<GivenFrame<Block>, Refusal> {
    const ACTION: FrameControlFields =
        match FrameControlFields::management(ManagementSubtype::Action) {
            Some(control) => control,
            None => panic!("an Action is a management frame"),
        };
    const ASKED: BlockAckWindow = {
        let window = BlockAckWindow::constant::<16>();
        if window.get() as usize != WINDOW {
            panic!("the window asked for is the one that a board of ours grants");
        }
        window
    };
    let order = FrameOrder {
        class: FrameClass::Management,
        sealed: FrameProtection::Unprotected,
        plan: ManagementTxPlan::new(LegacyRate::Ofdm6M, const { NonZeroU8::new(4).unwrap() }),
        until: now.checked_add(ASKS).ok_or(Refusal::StepFailed)?,
        goes: FrameGoes::Home,
    };
    let body = encode_addba_request(
        DialogToken::new(1),
        PRIORITY.tid(),
        ASKED,
        BlockAckTimeout::from_bytes([0; 2]),
        AmsduSupport::NotSupported,
        first,
    );
    let block = port.lend_block().map_err(|_| Refusal::StepFailed)?;
    let encoded = GivenFrame::encode(block, order, |octets| {
        let frame =
            octets.first_chunk_mut::<{ MANAGEMENT_HEADER_LEN + ADDBA_ACTION_BODY_LEN }>()?;
        // The Duration and the Sequence Control are the MAC's and the port's.
        let parts = ACTION.to_bytes().into_iter().chain([0; 2]);
        let parts = parts.chain(peer).chain(own).chain(bssid);
        for (place, octet) in frame.iter_mut().zip(parts.chain([0; 2]).chain(body)) {
            *place = octet;
        }
        Some(frame)
    });
    encoded.map_err(|block| {
        port.block_unused(block);
        Refusal::StepFailed
    })
}
