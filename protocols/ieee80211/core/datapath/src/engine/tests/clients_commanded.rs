//! What an access point's controller gives its engine: each command's one end, whatever ends it, the
//! frames of several clients beside each other, and the question that waits for a client that
//! sleeps.

use super::sleep::{Beside, Two, polls, says};
use super::*;
use crate::plane::PeerLink;
use core::num::NonZeroU8;
use oer_portable_values_bounded::bits::U8;
use oer_protocols_ieee80211_contracts_lower_mac::{
    AccessPointReceive, ManagementTxPlan, ReceiveRule as Receives, SupportedFilter,
};
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
use oer_protocols_ieee80211_core_upper_mac::protection::BssProtection;
use oer_protocols_ieee80211_wire::ap::profile::{
    Advertisement, ApChannel, LegacyRates, WmmParameters,
};
use oer_protocols_ieee80211_wire::beacon::{AP_BEACON_CAPACITY, ApBss, DtimPeriod, GroupTraffic};
use oer_protocols_ieee80211_wire::ccmp::GroupKeyId;
use oer_protocols_ieee80211_wire::channel::{Channel, ChannelWidth};
use oer_protocols_ieee80211_wire::extensions::wmm::{TxopLimit, Uapsd, WmmAcParameters};
use oer_protocols_ieee80211_wire::frame::FrameProtection;
use oer_protocols_ieee80211_wire::ht::{HtCapabilityInfo, HtLocalCapabilities};
use oer_protocols_ieee80211_wire::management::CapabilityInformation;
use oer_protocols_ieee80211_wire::management_protection::{SaQuery, SaQueryTransaction};
use oer_protocols_ieee80211_wire::protection::ApBssProtection;
use oer_protocols_ieee80211_wire::security::{BssSecurityElements, Spp};
use oer_protocols_ieee80211_wire::ssid::Ssid;
use oer_protocols_ieee80211_wire::tsf::{BeaconInterval, TimeUnits, TsfInstant};
use std::vec;

const VOICE: WmmAccessCategory = WmmAccessCategory::Voice;
const UP0: WmmUserPriority = WmmUserPriority::UP0;
const OPEN: FrameProtection = FrameProtection::Unprotected;
const SEALED: FrameProtection = FrameProtection::Protected;
const NONQOS: FrameClass = FrameClass::Eapol(WmmUserPriority::UP6, PeerQos::NonQos);
/// Of a frame that waits long.
const LONG: Instant = Instant::from_micros(1_000_000);
pub(super) const A: Client<2> = Client::<2>::new(0).unwrap();
pub(super) const B: Client<2> = Client::<2>::new(1).unwrap();

/// What a command came to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum End {
    /// The frame of this place, its number among [`BssTickets::frames`].
    Frame(usize, FrameEnd),
    Started(Starts),
    Protected(Done),
    Stopped,
    Linked(u8, Done),
    Released(u8, Done),
    Unlinked(u8),
    Reads(u8, Option<ClientReading>),
    Asked(u8, FrameEnd),
}

/// The access point with both clients linked, open and carrying, voice held on the air.
fn on_clients(act: impl for<'e, 'id> FnOnce(&'e mut Two<'e, 'id>, Beside<'id>)) {
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = MaybeUninit::<RoomOf<Two<'_, '_>>>::uninit();
        let (engine, mut around) = access_point(run, &mut slot, 8);
        around.port.set_air(VOICE, Air::Hold);
        act(engine, around);
    });
}

fn plan() -> ManagementTxPlan {
    ManagementTxPlan::new(LegacyRate::Ofdm6M, NonZeroU8::new(2).unwrap())
}

pub(super) fn order(class: FrameClass, sealed: FrameProtection) -> FrameOrder {
    FrameOrder {
        class,
        sealed,
        plan: plan(),
        until: LONG,
    }
}

/// The frame of `order` with nothing behind its headers but the octet `tag`, thrice.
pub(super) fn frame(around: &mut Beside<'_>, order: FrameOrder, tag: u8) -> GivenFrame<ModelBlock> {
    let control = match order.class {
        FrameClass::Beacon(_) => 0x80,
        FrameClass::Eapol(..) => 0x08,
        FrameClass::Probe | FrameClass::Management => 0xc0,
    };
    let sealed = order.sealed == SEALED;
    let mut mpdu = vec![0; 24 + if sealed { 8 } else { 0 }];
    mpdu[0] = control;
    mpdu[1] = if sealed { 0x40 } else { 0 };
    mpdu.extend([tag; 3]);
    let block = around.port.lend_block().expect("a block is free");
    let encoded = GivenFrame::encode(block, order, |octets| {
        let place = &mut octets[..mpdu.len()];
        place.copy_from_slice(&mpdu);
        Some(place)
    });
    let Ok(frame) = encoded else {
        panic!("the frame fits its block");
    };
    frame
}

pub(super) fn tickets() -> BssTickets<()> {
    BssTickets::of([(); BSS_COMMANDS])
}

/// Give `frame` to `to` with the ticket of the place `at`.
fn give<'id>(
    engine: &mut Two<'_, 'id>,
    around: &mut Beside<'id>,
    (at, to): (usize, FrameTo<2>),
    frame: GivenFrame<ModelBlock>,
) {
    let ticket = tickets().frames.into_iter().nth(at).unwrap();
    let command = BssCommand::Frame(ticket, to, frame);
    let _ = engine.bss(command, &mut around.turn());
}

pub(super) fn tell<'id>(
    engine: &mut Two<'_, 'id>,
    around: &mut Beside<'id>,
    client: Client<2>,
    word: ClientWord,
) {
    let command = ClientCommand {
        client,
        ticket: (),
        word,
    };
    let _ = engine.client(command, &mut around.turn());
}

pub(super) fn asks<'id>(
    engine: &mut Two<'_, 'id>,
    around: &mut Beside<'id>,
    client: Client<2>,
    until: u64,
) {
    let command = QueryCommand {
        client,
        ticket: (),
        word: QueryWord {
            transaction: SaQueryTransaction::from_bytes([7, 9]),
            how: SaysHow {
                plan: plan(),
                until: Instant::from_micros(until),
            },
        },
    };
    let _ = engine.query(command, &mut around.turn());
}

/// What the commands came to, in the order a pump reads their ends; each block goes home.
fn ends<'id>(engine: &mut Two<'_, 'id>, around: &mut Beside<'id>) -> Vec<End> {
    let mut ends = Vec::new();
    while engine.clients_follow(&mut around.turn()) == Rest::Round {
        let _ = engine.round(&mut around.turn());
    }
    while let Some(ClientEnd { client, word, .. }) = engine.client_ended() {
        let client = client.index().get() as u8;
        ends.push(match word {
            ClientEndWord::Linked(done, _) => End::Linked(client, done),
            ClientEndWord::Released(done) => End::Released(client, done),
            ClientEndWord::Unlinked => End::Unlinked(client),
            ClientEndWord::Reads(reads) => End::Reads(client, reads),
        });
    }
    while let Some(QueryEnd { client, end, .. }) = engine.query_ended() {
        ends.push(End::Asked(client.index().get() as u8, end));
    }
    while let Some(end) = engine.bss_ended(&mut around.port) {
        ends.push(match end.part().1 {
            BssEndWord::Frame(at, end, block, _) => {
                around.port.block_unused(block);
                End::Frame(at.get(), end)
            }
            BssEndWord::Started(starts, _) => End::Started(starts),
            BssEndWord::Protected(done) => End::Protected(done),
            BssEndWord::Stopped => End::Stopped,
        });
    }
    ends
}

fn answers<'id>(engine: &mut Two<'_, 'id>, around: &mut Beside<'id>, air: Air) {
    around.port.set_air(VOICE, air);
    let _ = engine.transmitted(&mut around.turn());
    around.port.set_air(VOICE, Air::Hold);
}

/// The last octet of each frame that went.
fn sent(around: &Beside<'_>) -> Vec<u8> {
    let chains = around.port.published().iter();
    chains
        .flat_map(|went| went.frames.iter())
        .map(|mpdu| *mpdu.last().unwrap())
        .collect()
}

/// The facts of a protected BSS.
fn facts() -> BssRoom<ModelCaps> {
    let facts = BssFacts {
        bss: BssData {
            edca: lives(AP_LIFETIME),
            ..BssData::unknown()
        },
        rule: AccessPointReceive {
            filter: SupportedFilter::new(Receives::OwnUnicast.set()).unwrap(),
        },
        keys: BssKeys::Ccmp128 {
            spp: Spp::NotNegotiated,
            key_id: GroupKeyId::new(1).unwrap(),
            key: Ccmp128Key::new(&[3; 16]),
            step: CcmpPacketNumberStep::ONE,
        },
        group_rate: PhyRate::Legacy(LegacyRate::Ofdm6M),
    };
    Occupied::fill(leaked(), facts)
}

/// The link of `client`, protected.
fn protected(client: [u8; 6]) -> ClientRoom {
    let mut link: PeerLink = client_link(client).data;
    link.header = DataHeaderTemplate::to_client(
        IndividualAddress::new(Eui48::new(client)).unwrap(),
        access_point_address(),
        PeerQos::Qos,
        LinkProtection::Ccmp,
    );
    link.management = SEALED;
    Occupied::fill(leaked(), link)
}

/// Client A leaves its open link, comes back on a protected one, held, and gets its key before a
/// Message 3: what a controller does of a handshake.
fn a_handshake<'id>(engine: &mut Two<'_, 'id>, around: &mut Beside<'id>) {
    tell(engine, around, A, ClientWord::Unlink);
    assert_eq!(ends(engine, around), [End::Unlinked(0)]);
    tell(engine, around, A, ClientWord::Link(protected(CLIENT_A)));
    assert_eq!(ends(engine, around), [End::Linked(0, Done::Done)]);
    let message3 = frame(around, order(NONQOS, OPEN), 3).behind(FrameKeys {
        pairwise: Some(key_of(CLIENT_A, 5)),
        group: None,
    });
    give(engine, around, (0, FrameTo::Client(A)), message3);
    assert_eq!(around.told.keys.last(), Some(&KeyWritten::Installed));
    answers(engine, around, Air::Ack);
    assert_eq!(ends(engine, around), [End::Frame(0, FrameEnd::Delivered)]);
}

/// A BSS from its start to its stop by its lanes: a key goes before the Message 3 that brings it,
/// data waits for the release, both farewells go under the key with the link's data at rest, the
/// link ends behind the second, and the stop leaves nothing of the interface in the port.
#[test]
fn a_bss_starts_serves_and_stops_by_its_lanes() {
    on_clients(|engine, mut around| {
        let free = around.port.buffers_free();
        for client in [A, B] {
            tell(engine, &mut around, client, ClientWord::Unlink);
        }
        assert_eq!(
            ends(engine, &mut around),
            [End::Unlinked(0), End::Unlinked(1)]
        );
        let _ = engine.bss(
            BssCommand::Start(tickets().start, facts()),
            &mut around.turn(),
        );
        let protection = BssProtection {
            short_preamble: true,
            ..BssProtection::default()
        };
        let _ = engine.bss(
            BssCommand::Protection(tickets().protection, protection),
            &mut around.turn(),
        );
        assert_eq!(
            ends(engine, &mut around),
            [End::Started(Starts::Started), End::Protected(Done::Done)]
        );
        assert_eq!(engine.parts.0.plane.bss().protection, protection);
        a_handshake(engine, &mut around);

        around.net.offer(1, UP0, CLIENT_A);
        let _ = engine.offered(&mut around.turn());
        assert_eq!(around.net.offered(), [1], "the link is held");
        tell(engine, &mut around, A, ClientWord::Release);
        assert_eq!(ends(engine, &mut around), [End::Released(0, Done::Done)]);
        assert!(around.net.offered().is_empty());
        around.port.set_air(BEST_EFFORT, Air::Ack);
        let _ = engine.transmitted(&mut around.turn());

        let first = frame(&mut around, order(FrameClass::Management, SEALED), 8);
        give(
            engine,
            &mut around,
            (0, FrameTo::Client(A)),
            first.then(Then::Farewell),
        );
        around.net.offer(2, UP0, CLIENT_A);
        let _ = engine.offered(&mut around.turn());
        assert_eq!(
            around.net.offered(),
            [2],
            "its data rests from the first on"
        );
        let second = frame(&mut around, order(FrameClass::Management, SEALED), 9);
        give(
            engine,
            &mut around,
            (1, FrameTo::Client(A)),
            second.then(Then::Unlink),
        );
        answers(engine, &mut around, Air::Ack);
        answers(engine, &mut around, Air::Ack);
        assert_eq!(
            ends(engine, &mut around),
            [
                End::Frame(0, FrameEnd::Delivered),
                End::Frame(1, FrameEnd::Delivered)
            ]
        );
        assert_eq!(around.told.keys.last(), Some(&KeyWritten::Removed));

        let _ = engine.bss(BssCommand::Stop(tickets().stop), &mut around.turn());
        assert_eq!(ends(engine, &mut around), [End::Stopped]);
        let state = around.port.state().access_point;
        assert_eq!(state.receive, None);
        assert!(state.groups.iter().all(Option::is_none));
        assert!(state.pairwise.iter().all(Option::is_none));
        assert_eq!(around.port.buffers_free(), free);
        assert!(around.port.counts().sealed_well());
    });
}

/// The frames of several clients wait for none of one another's: each ends once by its own fate, and
/// one whose time is over ends while another's is on the air before it.
#[test]
fn each_frame_ends_by_itself_whatever_lies_before_it() {
    on_clients(|engine, mut around| {
        let order = order(FrameClass::Management, OPEN);
        let soon = FrameOrder {
            until: Instant::from_micros(500),
            ..order
        };
        for (at, to, order) in [
            (0, FrameTo::Client(A), order),
            (1, FrameTo::Nobodys, order),
            (2, FrameTo::Client(B), soon),
            (3, FrameTo::Client(A), order),
        ] {
            let frame = frame(&mut around, order, at as u8);
            give(engine, &mut around, (at, to), frame);
        }
        assert_eq!(sent(&around), [0], "the others lie behind it");
        assert_eq!(engine.deadline(), Some(Instant::from_micros(500)));
        around.micros = 600;
        let _ = engine.due(&mut around.turn());
        assert_eq!(
            ends(engine, &mut around),
            [End::Frame(2, FrameEnd::NotSent(Unsent::Over))]
        );
        for _ in 0..4 {
            answers(engine, &mut around, Air::Ack);
        }
        assert_eq!(sent(&around), [0, 1, 3]);
        assert_eq!(
            ends(engine, &mut around),
            [0, 1, 3].map(|at| End::Frame(at, FrameEnd::Delivered))
        );
    });
}

/// Whether the beacon says that something waits for client A.
fn waits<'id>(engine: &Two<'_, 'id>, around: &Beside<'id>) -> bool {
    engine.buffered(&around.port, A.peer()) == BufferedTraffic::Buffered
}

/// The question to a client that sleeps waits in its place: the beacon says so, a poll brings it
/// before the data, and the waking does; the client's other commands go on beside it. One that
/// listens is asked at once.
#[test]
fn a_question_waits_for_a_client_that_sleeps() {
    on_clients(|engine, mut around| {
        let asleep = StaPowerManagement::PowerSave;
        let _ = says(engine, &mut around, CLIENT_A, asleep);
        assert!(!waits(engine, &around));
        asks(engine, &mut around, A, 1_000_000);
        assert!(waits(engine, &around));
        assert!(ends(engine, &mut around).is_empty());
        around.net.offer(1, UP0, CLIENT_A);
        let _ = engine.offered(&mut around.turn());
        assert!(around.port.published().is_empty());
        polls(engine, &mut around);
        let query = around.port.published().last().unwrap().frames[0].clone();
        let request = SaQuery::Request {
            transaction: SaQueryTransaction::from_bytes([7, 9]),
        };
        assert_eq!(query[24..], request.encode());
        assert_eq!(query[1] & 0x20, 0x20, "the data waits behind it");
        answers(engine, &mut around, Air::Ack);
        assert_eq!(
            ends(engine, &mut around),
            [End::Asked(0, FrameEnd::Delivered)]
        );
        assert_eq!(around.port.published().len(), 1, "a poll brings one frame");

        asks(engine, &mut around, A, 1_000_000);
        let _ = says(engine, &mut around, CLIENT_A, StaPowerManagement::Active);
        let _ = engine.round(&mut around.turn());
        answers(engine, &mut around, Air::NoAck);
        answers(engine, &mut around, Air::NoAck);
        let unheard = [End::Asked(0, FrameEnd::NotAcknowledged)];
        assert_eq!(ends(engine, &mut around), unheard, "its plan is two");
    });
}

/// A question ends by its time, with its link, and as it is asked of nobody; its ticket is back
/// before the link's end is told to the whole.
#[test]
fn a_question_ends_by_its_time_and_with_its_link() {
    on_clients(|engine, mut around| {
        let _ = says(engine, &mut around, CLIENT_A, StaPowerManagement::PowerSave);
        asks(engine, &mut around, A, 500);
        assert_eq!(engine.deadline(), Some(Instant::from_micros(500)));
        around.micros = 600;
        let _ = engine.due(&mut around.turn());
        let over = FrameEnd::NotSent(Unsent::Over);
        assert_eq!(ends(engine, &mut around), [End::Asked(0, over)]);
        assert!(!waits(engine, &around));

        asks(engine, &mut around, A, 1_000_000);
        tell(engine, &mut around, A, ClientWord::Unlink);
        let gone = End::Asked(0, FrameEnd::NotSent(Unsent::NoLink));
        assert_eq!(ends(engine, &mut around), [End::Unlinked(0), gone]);
        asks(engine, &mut around, A, 1_000_000);
        assert_eq!(ends(engine, &mut around), [gone]);
    });
}

/// The advertisement of the beacons.
const ADVERTISEMENT: Advertisement = {
    let access = WmmAcParameters {
        admission_control_mandatory: false,
        aifsn: U8::constant::<3>(),
        ecw_min: U8::constant::<4>(),
        ecw_max: U8::constant::<10>(),
        txop_limit: TxopLimit::new(0),
    };
    let Some(wmm) = WmmParameters::new(4, Uapsd::NotSupported, [access; 4]) else {
        panic!("the parameters fit their fields");
    };
    let ht = HtLocalCapabilities::new(HtCapabilityInfo::from_bytes([0x0c, 0x10]), 3, 0xff, 1);
    let rates = LegacyRates::new(
        [0x8b, 0x96, 0x82, 0x84, 0x0c, 0x18, 0x30, 0x60],
        [0x6c, 0x12, 0x24, 0x48],
    );
    let said = CapabilityInformation::from_bytes([0x21, 0x04]);
    match Advertisement::new(rates, ht, wmm, said) {
        Some(advertisement) => advertisement,
        None => panic!("privacy is not the hardware's"),
    }
};

/// The beacon of a period of `period` beacons, the next of which is `behind` a DTIM one.
fn beacon(around: &mut Beside<'_>, period: u8, behind: u64) -> GivenFrame<ModelBlock> {
    let channel = Channel::ghz2_4(6, ChannelWidth::Mhz20).unwrap();
    let interval = BeaconInterval::new(TimeUnits::new(100)).unwrap();
    let bss = ApBss {
        advertisement: &ADVERTISEMENT,
        access_point: Eui48::new(ACCESS_POINT_ADDRESS),
        ssid: &Ssid::new(b"ap").unwrap(),
        channel: ApChannel::new(channel, &ADVERTISEMENT).unwrap(),
        interval,
        security: BssSecurityElements::OPEN,
        protection: ApBssProtection::default(),
        switch: None,
    };
    let period = DtimPeriod::new(period).unwrap();
    let tsf = TsfInstant::from_micros(behind * 102_400);
    let mut written = [0; AP_BEACON_CAPACITY];
    let tim = bss.tim(period, period.count_at(interval, tsf));
    let length = bss.write_beacon(&mut written);
    let block = around.port.lend_block().expect("a block is free");
    let encoded = GivenFrame::encode(block, order(FrameClass::Beacon(tim), OPEN), |octets| {
        let place = octets.get_mut(..length.get())?;
        place.copy_from_slice(length.prefix(&written));
        Some(place)
    });
    let Ok(frame) = encoded else {
        panic!("the frame fits its block");
    };
    frame
}

/// The body of the TIM of the beacon that went first.
fn tim(around: &Beside<'_>) -> Vec<u8> {
    let mut rest = &around.port.published()[0].frames[0][36..];
    loop {
        let (element, after) = rest.split_at(2 + usize::from(rest[1]));
        if element[0] == 5 {
            return element[2..].to_vec();
        }
        rest = after;
    }
}

/// The group's frames go behind the beacon that announced them, once it went and by itself; behind
/// one that did not go they wait.
#[test]
fn the_groups_frames_go_behind_their_beacon() {
    for went in [true, false] {
        on_clients(|engine, mut around| {
            super::group::link(engine, &mut around, LinkProtection::Open);
            let _ = says(engine, &mut around, CLIENT_A, StaPowerManagement::PowerSave);
            super::group::offer(engine, &mut around, (super::group::ALL, UP0), 1..2);
            assert!(around.port.published().is_empty(), "A sleeps");
            let mut beacon = beacon(&mut around, 1, 0);
            if !went {
                beacon.order.until = Instant::from_micros(500);
                let mut data = ap_flowing(&mut *engine);
                let _ = close_gate!(data, around);
            }
            give(engine, &mut around, (0, FrameTo::Nobodys), beacon);
            around.micros = 600;
            let _ = engine.due(&mut around.turn());
            answers(engine, &mut around, Air::Ack);
            let end = match went {
                true => FrameEnd::Delivered,
                false => FrameEnd::NotSent(Unsent::Over),
            };
            assert_eq!(ends(engine, &mut around), [End::Frame(0, end)]);
            let going = if went {
                GroupTraffic::Going
            } else {
                GroupTraffic::Waits
            };
            assert_eq!(super::group::traffic(engine, &around), going);
            assert_eq!(around.port.published().len(), if went { 2 } else { 0 });
        });
    }
}

/// A beacon says for whom frames wait as it is laid: for each client that sleeps, not for one that
/// listens, and for the group in a DTIM beacon alone, behind which alone the group's go.
#[test]
fn a_beacon_says_for_whom_frames_wait() {
    // The DTIM Count and Period, the group's bit, and the map: B's identifier is two.
    for (behind, count, says_group, map, behind_it) in [(1, 0, 1, 0b100, 1), (0, 1, 0, 0b100, 0)] {
        on_clients(|engine, mut around| {
            super::group::link(engine, &mut around, LinkProtection::Open);
            let _ = says(engine, &mut around, CLIENT_B, StaPowerManagement::PowerSave);
            super::group::offer(engine, &mut around, (super::group::ALL, UP0), 1..2);
            super::group::offer(engine, &mut around, (CLIENT_B, UP0), 2..3);
            assert!(around.port.published().is_empty(), "B sleeps");
            let beacon = beacon(&mut around, 2, behind);
            give(engine, &mut around, (0, FrameTo::Nobodys), beacon);
            answers(engine, &mut around, Air::Ack);
            assert_eq!(
                ends(engine, &mut around),
                [End::Frame(0, FrameEnd::Delivered)]
            );
            assert_eq!(tim(&around), [count, 2, says_group, map]);
            assert_eq!(around.port.published().len(), 1 + behind_it);
        });
    }
}

/// A frame that says it is a beacon and has no place for its TIM does not go, and its block is
/// back.
#[test]
fn a_beacon_without_a_place_for_its_tim_does_not_go() {
    on_clients(|engine, mut around| {
        let FrameClass::Beacon(tim) = beacon(&mut around, 1, 0).order.class else {
            panic!("it is a beacon");
        };
        let short = frame(&mut around, order(FrameClass::Beacon(tim), OPEN), 7);
        give(engine, &mut around, (0, FrameTo::Nobodys), short);
        let none = FrameEnd::NotSent(Unsent::NoBeacon);
        assert_eq!(ends(engine, &mut around), [End::Frame(0, none)]);
        assert!(around.port.published().is_empty());
    });
}

/// What a controller reads of a client is the engine's as it takes the command: when the client was
/// heard, and the number that the group's last frame drew. Of nobody it reads nothing.
#[test]
fn a_client_is_read_with_the_groups_number() {
    on_clients(|engine, mut around| {
        super::group::link(engine, &mut around, LinkProtection::Ccmp);
        super::group::install(engine, &mut around, 1);
        around.micros = 700;
        let _ = says(engine, &mut around, CLIENT_A, StaPowerManagement::Active);
        let said = Instant::from_micros(around.micros);
        super::group::offer(engine, &mut around, (super::group::ALL, UP0), 1..3);
        tell(engine, &mut around, A, ClientWord::Reads);
        let [End::Reads(0, Some(reads))] = ends(engine, &mut around)[..] else {
            panic!("A is linked");
        };
        assert_eq!(reads.heard.frame, said);
        assert_eq!(
            reads.group.value(),
            1,
            "the second draws its own as it goes"
        );
        tell(engine, &mut around, A, ClientWord::Unlink);
        assert_eq!(ends(engine, &mut around), [End::Unlinked(0)]);
        tell(engine, &mut around, A, ClientWord::Reads);
        assert_eq!(ends(engine, &mut around), [End::Reads(0, None)]);
    });
}

/// Commands to an interface whose data does not flow end at once and change nothing.
#[test]
fn every_command_ends_where_the_data_does_not_flow() {
    on_clients(|engine, mut around| {
        let _ = ap_flowing(&mut *engine).stop(&mut around.turn());
        let _ = engine.bss(
            BssCommand::Start(tickets().start, facts()),
            &mut around.turn(),
        );
        let protection = BssCommand::Protection(tickets().protection, BssProtection::default());
        let _ = engine.bss(protection, &mut around.turn());
        let frame = frame(&mut around, order(FrameClass::Management, OPEN), 1);
        give(
            engine,
            &mut around,
            (2, FrameTo::Client(A)),
            frame.then(Then::Unlink),
        );
        tell(
            engine,
            &mut around,
            A,
            ClientWord::Link(protected(CLIENT_A)),
        );
        tell(engine, &mut around, B, ClientWord::Release);
        asks(engine, &mut around, B, 1_000_000);
        let stopped = FrameEnd::NotSent(Unsent::Stopped);
        assert_eq!(
            ends(engine, &mut around),
            [
                End::Linked(0, Done::Stopped),
                End::Released(1, Done::Stopped),
                End::Asked(1, stopped),
                End::Started(Starts::Stopped),
                End::Protected(Done::Stopped),
                End::Frame(2, stopped),
            ]
        );
    });
}

/// No order holds between two lanes, so a link may be taken behind the stop that was given after it:
/// it is not made, and the stop ends.
#[test]
fn a_link_behind_the_stop_is_not_made() {
    on_clients(|engine, mut around| {
        tell(engine, &mut around, A, ClientWord::Unlink);
        assert_eq!(ends(engine, &mut around), [End::Unlinked(0)]);
        let _ = engine.bss(BssCommand::Stop(tickets().stop), &mut around.turn());
        tell(
            engine,
            &mut around,
            A,
            ClientWord::Link(protected(CLIENT_A)),
        );
        assert_eq!(
            ends(engine, &mut around),
            [End::Linked(0, Done::Stopped), End::Stopped]
        );
    });
}

/// The engine of both interfaces takes the commands of each controller by its own lanes, and what
/// one of them ends the other's keeps.
#[test]
fn an_engine_of_both_takes_each_controllers_commands() {
    use super::both::{BothEngine, Layout, both};
    running::<Layout, _>(|run| {
        let mut slot = MaybeUninit::<RoomOf<BothEngine<'_, '_>>>::uninit();
        let (engine, mut around, ..) = both(run, &mut slot);
        let release = StationCommand::Release(super::commanded::tickets().release);
        let _ = engine.command(release, &mut around.turn());
        let unlink = ClientCommand {
            client: A,
            ticket: (),
            word: ClientWord::Unlink,
        };
        let _ = engine.client(unlink, &mut around.turn());
        let ended = engine.client_ended().expect("A's link ended");
        assert!(ended.client == A && matches!(ended.word, ClientEndWord::Unlinked));
        assert!(engine.client_ended().is_none());
        let ended = engine.ended(&mut around.port);
        assert!(matches!(ended, Some(StationEnd::Released(_, Done::Done))));
        assert!(engine.bss_ended(&mut around.port).is_none());
        assert!(engine.query_ended().is_none());
    });
}
