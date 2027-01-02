//! What an access point's controller gives its engine: each command's one end, whatever ends it, the
//! frames of several clients beside each other, and the question that waits for a client that
//! sleeps.

use super::receive::{meta, ps_poll};
use super::sleep::{Beside, Two, polls, says};
use super::*;
use core::num::NonZeroU8;
use oer_protocols_ieee80211_contracts_lower_mac::{
    AccessPointReceive, ManagementTxPlan, ReceiveRule as Receives, SupportedFilter,
};
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
use oer_protocols_ieee80211_core_upper_mac::block_ack::{Agreed, Idleness};
use oer_protocols_ieee80211_wire::ccmp::GroupKeyId;
use oer_protocols_ieee80211_wire::frame::FrameProtection;
use oer_protocols_ieee80211_wire::management_protection::{SaQuery, SaQueryTransaction};
use oer_protocols_ieee80211_wire::protection::ApBssProtection;
use oer_protocols_ieee80211_wire::qos::Priorities;
use oer_protocols_ieee80211_wire::security::Spp;
use oer_protocols_ieee80211_wire::tsf::NonZeroTimeUnits;
use std::vec;

const VOICE: WmmAccessCategory = WmmAccessCategory::Voice;
const UP0: WmmUserPriority = WmmUserPriority::UP0;
pub(super) const OPEN: FrameProtection = FrameProtection::Unprotected;
const SEALED: FrameProtection = FrameProtection::Protected;
const EAPOL: FrameClass = FrameClass::Eapol(WmmUserPriority::UP6, PeerQos::Qos);
/// Of a frame that waits long.
pub(super) const LONG: Instant = Instant::from_micros(1_000_000);
pub(super) const A: Client<2> = Client::<2>::new(0).unwrap();
pub(super) const B: Client<2> = Client::<2>::new(1).unwrap();

/// What a command came to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum End {
    /// The frame of this place, its number among [`BssTickets::frames`].
    Frame(usize, FrameEnd),
    /// Or why it did not.
    Started(Option<NotStarted>),
    Protected(Done),
    Switches(Switches),
    GroupKeyed(Done),
    Closes,
    Stopped,
    Linked(u8, Done),
    Released(u8, Done),
    Unlinked(u8),
    Reads(u8, Option<ClientReading>),
    Agreed(u8),
    Watched(u8, Watched),
    Asked(u8, FrameEnd),
}

/// The access point with both clients linked, open and carrying, voice held on the air.
pub(super) fn on_clients(act: impl for<'e, 'id> FnOnce(&'e mut Two<'e, 'id>, Beside<'id>)) {
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = Ground::<RoomOf<Two<'_, '_>>>::new();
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
        goes: FrameGoes::Home,
    }
}

/// The frame of `order` with nothing behind its headers but the octet `tag`, thrice.
pub(super) fn frame(around: &mut Beside<'_>, order: FrameOrder, tag: u8) -> GivenFrame<ModelBlock> {
    let (control, header) = match order.class {
        FrameClass::Eapol(..) => (0x88, 26),
        FrameClass::Probe | FrameClass::Management => (0xc0, 24),
    };
    let sealed = order.sealed == SEALED;
    let mut mpdu = vec![0; header + if sealed { 8 } else { 0 }];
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
pub(super) fn give<'id>(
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

pub(super) const WHETHER: Question = Question::Association(SaQueryTransaction::from_bytes([7, 9]));

pub(super) fn asks<'id>(
    engine: &mut Two<'_, 'id>,
    around: &mut Beside<'id>,
    (client, question): (Client<2>, Question),
    until: u64,
) {
    let command = QueryCommand {
        client,
        ticket: (),
        word: QueryWord {
            question,
            how: SaysHow {
                plan: plan(),
                until: Instant::from_micros(until),
            },
        },
    };
    let _ = engine.query(command, &mut around.turn());
}

/// What the commands came to, in the order a pump reads their ends; each block goes home.
pub(super) fn ends<'id>(engine: &mut Two<'_, 'id>, around: &mut Beside<'id>) -> Vec<End> {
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
            ClientEndWord::Agreed => End::Agreed(client),
        });
    }
    while let Some(QueryEnd { client, end, .. }) = engine.query_ended() {
        ends.push(End::Asked(client.index().get() as u8, end));
    }
    while let Some(WatchEnd { client, what, .. }) = engine.watch_ended() {
        ends.push(End::Watched(client.index().get() as u8, what));
    }
    while let Some(end) = engine.bss_ended(&mut around.port) {
        ends.push(match end.part().1 {
            BssEndWord::Frame(at, end, block, _) => {
                around.port.block_unused(block);
                End::Frame(at.get(), end)
            }
            BssEndWord::Started(Starts::Started(_), _) => End::Started(None),
            BssEndWord::Started(Starts::Refused(why, _), _) => End::Started(Some(why)),
            BssEndWord::Protected(done) => End::Protected(done),
            BssEndWord::Switches(switches) => End::Switches(switches),
            BssEndWord::GroupKeyed(done, _) => End::GroupKeyed(done),
            BssEndWord::Closes => End::Closes,
            BssEndWord::Stopped(_) => End::Stopped,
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
pub(super) fn facts() -> BssRoom<ModelCaps> {
    let facts = BssFacts {
        bss: BssData {
            edca: lives(AP_LIFETIME),
            ..BssData::unknown()
        },
        rule: AccessPointReceive {
            filter: SupportedFilter::new(Receives::OwnUnicast.set()).unwrap(),
        },
        group_rate: LegacyRate::Ofdm6M,
        window: super::group::window(GROUP_WINDOW),
        says: super::beacons::says(1),
    };
    Occupied::fill(leaked(), facts)
}

/// Its keys.
pub(super) fn keys() -> BssKeys {
    BssKeys::Ccmp128 {
        spp: Spp::NotNegotiated,
        key_id: GroupKeyId::new(1).unwrap(),
        key: Occupied::fill(leaked(), Ccmp128Key::new(&[3; 16])),
    }
}

/// Another key of the group's.
pub(super) fn group_key(id: u8) -> BssCommand<(), ModelBlock, ModelCaps, 2> {
    BssCommand::GroupKey(
        tickets().group_key,
        GroupKeyId::new(id).unwrap(),
        Occupied::fill(leaked(), Ccmp128Key::new(&[id; 16])),
    )
}

/// The link of `client`, protected.
pub(super) fn protected(client: [u8; 6]) -> ClientRoom {
    let mut link = client_link(client);
    link.link.ends = DataLinkEnds::to_client(
        IndividualAddress::new(Eui48::new(client)).unwrap(),
        access_point_address(),
        PeerQos::Qos,
    );
    link.link.management = SEALED;
    Occupied::fill(leaked(), link)
}

/// Client A leaves its open link, comes back on a protected one, held, and gets its key before a
/// Message 3: what a controller does of a handshake.
pub(super) fn a_handshake<'id>(engine: &mut Two<'_, 'id>, around: &mut Beside<'id>) {
    tell(engine, around, A, ClientWord::Unlink);
    assert_eq!(ends(engine, around), [End::Unlinked(0)]);
    rule_is!(ap_flowing(&mut *engine), access_point, CCMP, around);
    tell(engine, around, A, ClientWord::Link(protected(CLIENT_A)));
    assert_eq!(ends(engine, around), [End::Linked(0, Done::Done)]);
    let message3 = frame(around, order(EAPOL, OPEN), 3).behind(FrameKeys {
        pairwise: Some(key_of(CLIENT_A, 5)),
        group: None,
    });
    give(engine, around, (0, FrameTo::Client(A)), message3);
    assert_eq!(key_ends(around).last(), Some(&KeyWritten::Installed));
    answers(engine, around, Air::Ack);
    assert_eq!(ends(engine, around), [End::Frame(0, FrameEnd::Delivered)]);
}

/// Of an access point too: the end of a frame that finds no buffer free is told as one is free again.
#[test]
fn an_end_without_a_block_is_told_as_one_is_free_again() {
    on_clients(|engine, mut around| {
        let probe = frame(&mut around, order(FrameClass::Management, OPEN), 7);
        give(engine, &mut around, (2, FrameTo::Client(A)), probe);
        answers(engine, &mut around, Air::Ack);
        let mut taken: Vec<_> = core::iter::from_fn(|| around.port.lend_block().ok()).collect();
        assert_eq!(ends(engine, &mut around), []);
        around.port.block_unused(taken.pop().unwrap());
        assert_eq!(
            ends(engine, &mut around),
            [End::Frame(2, FrameEnd::Delivered)]
        );
    });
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
            BssCommand::Start(tickets().start, facts(), keys()),
            &mut around.turn(),
        );
        let protection = ApBssProtection {
            non_erp_present: true,
            ..ApBssProtection::default()
        };
        let _ = engine.bss(
            BssCommand::Protection(tickets().protection, protection),
            &mut around.turn(),
        );
        assert_eq!(
            ends(engine, &mut around),
            [End::Started(None), End::Protected(Done::Done)]
        );
        // Its first beacon goes, and its end lets the others go.
        let _ = engine.transmitted(&mut around.turn());
        // What its own frames go by has the rates and the preamble of what it says of itself.
        let told = engine.parts.0.plane.bss().protection;
        assert!(told.short_preamble && !told.basic_rates.is_empty());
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
        assert_eq!(key_ends(&around).last(), Some(&KeyWritten::Removed));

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
    buffered(engine, &around.port, A.peer()) == BufferedTraffic::Buffered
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
        asks(engine, &mut around, (A, WHETHER), 1_000_000);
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

        asks(engine, &mut around, (A, WHETHER), 1_000_000);
        let _ = says(engine, &mut around, CLIENT_A, StaPowerManagement::Active);
        let _ = engine.round(&mut around.turn());
        answers(engine, &mut around, Air::NoAck);
        answers(engine, &mut around, Air::NoAck);
        let unheard = [End::Asked(0, FrameEnd::NotAcknowledged)];
        assert_eq!(ends(engine, &mut around), unheard, "its plan is two");
    });
}

/// A message of EAPOL that the controller gives for client A, tagged `tag`.
fn message<'id>(engine: &mut Two<'_, 'id>, around: &mut Beside<'id>, tag: u8, until: u64) {
    let class = FrameClass::Eapol(WmmUserPriority::UP7, PeerQos::Qos);
    let order = FrameOrder {
        until: Instant::from_micros(until),
        ..order(class, OPEN)
    };
    let frame = frame(around, order, tag);
    give(engine, around, (0, FrameTo::Client(A)), frame);
}

/// A message of EAPOL is an MSDU, so it is kept for a client that sleeps as its data is (IEEE Std 802.11-2024, 11.2.3.6):
/// the beacon says so, and a poll brings it, or the waking. Its time ends it.
#[test]
fn a_controllers_message_waits_for_a_client_that_sleeps() {
    for wakes in [false, true] {
        on_clients(|engine, mut around| {
            let _ = says(engine, &mut around, CLIENT_A, StaPowerManagement::PowerSave);
            message(engine, &mut around, 5, 1_000_000);
            let _ = engine.round(&mut around.turn());
            assert!(sent(&around).is_empty(), "it sleeps");
            assert!(waits(engine, &around));
            assert!(ends(engine, &mut around).is_empty());
            if wakes {
                let _ = says(engine, &mut around, CLIENT_A, StaPowerManagement::Active);
                let _ = engine.round(&mut around.turn());
            } else {
                polls(engine, &mut around);
            }
            assert_eq!(sent(&around), [5]);
            answers(engine, &mut around, Air::Ack);
            let delivered = [End::Frame(0, FrameEnd::Delivered)];
            assert_eq!(ends(engine, &mut around), delivered);
            assert!(!waits(engine, &around));

            let _ = says(engine, &mut around, CLIENT_A, StaPowerManagement::PowerSave);
            message(engine, &mut around, 6, 1_500);
            around.micros = 1_600;
            let _ = engine.due(&mut around.turn());
            let over = [End::Frame(0, FrameEnd::NotSent(Unsent::Over))];
            assert_eq!(ends(engine, &mut around), over);
            assert_eq!(sent(&around), [5]);
            assert!(!waits(engine, &around));
        });
    }
}

/// The network takes a sleeper's data as buffers are short, all of it if need be, and not the controller's message, whose
/// buffer is not its own.
#[test]
fn a_message_that_waits_is_not_given_up_for_a_buffer() {
    on_clients(|engine, mut around| {
        for client in [0, 1] {
            super::clients::agree(engine, &mut around, client, 64);
        }
        // Its data fills the port, and it falls asleep over it.
        for id in 1..40 {
            around.net.offer(id, UP0, CLIENT_A);
        }
        let _ = engine.offered(&mut around.turn());
        let _ = says(engine, &mut around, CLIENT_A, StaPowerManagement::PowerSave);
        around.port.set_air(BEST_EFFORT, Air::NoAck);
        let _ = engine.transmitted(&mut around.turn());
        around.port.set_air(BEST_EFFORT, Air::Hold);
        message(engine, &mut around, 5, 1_000_000);
        for id in 101..200 {
            around.net.offer(id, UP0, CLIENT_B);
            let _ = engine.offered(&mut around.turn());
        }
        let lost = Event::Lost(DataLoss::HeldTooLong);
        assert!(around.seen.0.contains(&lost), "the buffers are short");
        assert!(ends(engine, &mut around).is_empty());
        polls(engine, &mut around);
        assert!(sent(&around).contains(&5));
    });
}

/// The client falls asleep while the message is on the air and does not hear it: it waits from then on, and the poll brings
/// it again.
#[test]
fn a_message_that_its_client_slept_through_waits_for_it() {
    on_clients(|engine, mut around| {
        message(engine, &mut around, 5, 1_000_000);
        assert_eq!(sent(&around), [5]);
        let _ = says(engine, &mut around, CLIENT_A, StaPowerManagement::PowerSave);
        answers(engine, &mut around, Air::NoAck);
        let _ = engine.round(&mut around.turn());
        assert_eq!(sent(&around), [5], "it sleeps");
        assert!(waits(engine, &around));
        assert!(ends(engine, &mut around).is_empty());
        polls(engine, &mut around);
        assert_eq!(sent(&around), [5, 5]);
        answers(engine, &mut around, Air::Ack);
        let delivered = [End::Frame(0, FrameEnd::Delivered)];
        assert_eq!(ends(engine, &mut around), delivered);
    });
}

/// The two farewells to client A, tagged 7 and 8, at the places 0 and 1: the second is given as the first ended.
fn farewell<'id>(engine: &mut Two<'_, 'id>, around: &mut Beside<'id>, tag: u8, until: u64) {
    let (at, then) = match tag {
        7 => (0, Then::Farewell),
        _ => (1, Then::Unlink),
    };
    let order = FrameOrder {
        until: Instant::from_micros(until),
        ..order(FrameClass::Management, OPEN)
    };
    let frame = frame(around, order, tag).then(then);
    give(engine, around, (at, FrameTo::Client(A)), frame);
}

fn closes<'id>(engine: &mut Two<'_, 'id>, around: &mut Beside<'id>) {
    let _ = engine.bss(BssCommand::Closes(tickets().closes), &mut around.turn());
}

/// What brings a farewell to a client that sleeps.
#[derive(Clone, Copy)]
enum Brings {
    APoll,
    TheWaking,
    AReturn,
}

/// A farewell is bufferable (IEEE Std 802.11-2024, 11.2.2), and waits for a client that sleeps in no list of the port's, so
/// another client's goes past it. The beacon says so; a poll brings it, before the data, or the waking, or the client's own
/// wish to come back. It says that another follows, and that one goes at once. Behind it the link ends.
#[test]
fn a_farewell_waits_for_a_client_that_sleeps() {
    for brings in [Brings::APoll, Brings::TheWaking, Brings::AReturn] {
        on_clients(|engine, mut around| {
            let _ = says(engine, &mut around, CLIENT_A, StaPowerManagement::PowerSave);
            farewell(engine, &mut around, 7, 1_000_000);
            around.net.offer(1, UP0, CLIENT_A);
            let _ = engine.offered(&mut around.turn());
            let other = frame(&mut around, order(FrameClass::Management, OPEN), 9);
            give(engine, &mut around, (2, FrameTo::Client(B)), other);
            assert_eq!(sent(&around), [9], "it waits, and the other's does not");
            assert!(waits(engine, &around));
            answers(engine, &mut around, Air::Ack);
            let passed = [End::Frame(2, FrameEnd::Delivered)];
            assert_eq!(ends(engine, &mut around), passed);

            match brings {
                Brings::APoll => polls(engine, &mut around),
                Brings::TheWaking => {
                    let _ = says(engine, &mut around, CLIENT_A, StaPowerManagement::Active);
                }
                Brings::AReturn => {
                    let mut authentication = vec![0xb0, 0, 0, 0];
                    for address in [ACCESS_POINT_ADDRESS, CLIENT_A, ACCESS_POINT_ADDRESS] {
                        authentication.extend(address);
                    }
                    authentication.extend([0x50, 0, 0, 0, 1, 0, 0, 0]);
                    around.port.land(&authentication, meta());
                    let _ = engine.received(&mut around.turn());
                }
            }
            assert!(ends(engine, &mut around).is_empty());
            assert_eq!(sent(&around), [9, 7]);
            let first = around.port.published().last().unwrap().frames[0].clone();
            let listens = matches!(brings, Brings::TheWaking);
            assert_eq!(first[1] & 0x20 == 0, listens, "another follows");
            answers(engine, &mut around, Air::Ack);
            let said = [End::Frame(0, FrameEnd::Delivered)];
            assert_eq!(ends(engine, &mut around), said);
            farewell(engine, &mut around, 8, 1_000_000);
            assert!(ends(engine, &mut around).is_empty());
            assert_eq!(sent(&around), [9, 7, 8], "at once");
            answers(engine, &mut around, Air::Ack);
            let said = [End::Frame(1, FrameEnd::Delivered)];
            assert_eq!(ends(engine, &mut around), said);
            assert!(engine.parts.0.unlinked(A));
        });
    }
}

/// The time of a farewell ends it though its client sleeps on, and what follows it follows.
#[test]
fn a_farewell_that_waited_for_its_whole_time_ends_the_link() {
    on_clients(|engine, mut around| {
        let _ = says(engine, &mut around, CLIENT_A, StaPowerManagement::PowerSave);
        farewell(engine, &mut around, 8, 1_500);
        assert_eq!(engine.deadline(), Some(Instant::from_micros(1_500)));
        around.micros = 1_400;
        let _ = engine.due(&mut around.turn());
        assert_eq!(ends(engine, &mut around), []);
        around.micros = 1_500;
        let _ = engine.due(&mut around.turn());
        let over = [End::Frame(1, FrameEnd::NotSent(Unsent::Over))];
        assert_eq!(ends(engine, &mut around), over);
        assert!(sent(&around).is_empty());
        assert!(engine.parts.0.unlinked(A));
    });
}

/// A network that closes waits for nobody: what waits for a client that sleeps goes at the word, a farewell or a message, and
/// what comes behind it is not kept. The client's data is.
#[test]
fn nothing_waits_in_a_network_that_closes() {
    for message_waits in [false, true] {
        on_clients(|engine, mut around| {
            let _ = says(engine, &mut around, CLIENT_A, StaPowerManagement::PowerSave);
            around.net.offer(1, UP0, CLIENT_A);
            let _ = engine.offered(&mut around.turn());
            if message_waits {
                message(engine, &mut around, 7, 1_000_000);
            } else {
                farewell(engine, &mut around, 7, 1_000_000);
            }
            assert!(sent(&around).is_empty());
            closes(engine, &mut around);
            assert_eq!(ends(engine, &mut around), [End::Closes]);
            assert_eq!(sent(&around), [7]);
            for _ in 0..2 {
                answers(engine, &mut around, Air::NoAck);
            }
            let unheard = [End::Frame(0, FrameEnd::NotAcknowledged)];
            assert_eq!(ends(engine, &mut around), unheard, "by its plan of two");
            farewell(engine, &mut around, 8, 1_000_000);
            assert!(ends(engine, &mut around).is_empty());
            assert_eq!(sent(&around), [7, 7, 8]);
        });
    }
}

/// The question that a poll was to bring is over in the poll's own section: the data answers it there.
#[test]
fn a_question_that_is_over_leaves_the_poll_to_the_data() {
    on_clients(|engine, mut around| {
        for (client, id) in [(CLIENT_B, 11), (CLIENT_A, 1)] {
            around.net.offer(id, UP0, client);
            let _ = engine.offered(&mut around.turn());
        }
        let _ = says(engine, &mut around, CLIENT_A, StaPowerManagement::PowerSave);
        around.port.set_air(BEST_EFFORT, Air::Ack);
        let _ = engine.transmitted(&mut around.turn());
        asks(engine, &mut around, (A, WHETHER), 500);
        assert_eq!(around.port.published().len(), 1);
        around.micros = 600;
        around
            .port
            .land(&ps_poll(1, ACCESS_POINT_ADDRESS, CLIENT_A), meta());
        let _ = engine.received(&mut around.turn());
        let _ = engine.round(&mut around.turn());
        let last = around.port.published().last().unwrap();
        assert_eq!(named(&last.frames[0]), Some(1));
    });
}

/// A question ends by its time, with its link, and as it is asked of nobody; its ticket is back
/// before the link's end is told to the whole.
#[test]
fn a_question_ends_by_its_time_and_with_its_link() {
    on_clients(|engine, mut around| {
        let _ = says(engine, &mut around, CLIENT_A, StaPowerManagement::PowerSave);
        asks(engine, &mut around, (A, WHETHER), 500);
        assert_eq!(engine.deadline(), Some(Instant::from_micros(500)));
        around.micros = 600;
        let _ = engine.due(&mut around.turn());
        let over = FrameEnd::NotSent(Unsent::Over);
        assert_eq!(ends(engine, &mut around), [End::Asked(0, over)]);
        assert!(!waits(engine, &around));

        asks(engine, &mut around, (A, WHETHER), 1_000_000);
        tell(engine, &mut around, A, ClientWord::Unlink);
        let gone = End::Asked(0, FrameEnd::NotSent(Unsent::NoLink));
        assert_eq!(ends(engine, &mut around), [End::Unlinked(0), gone]);
        asks(engine, &mut around, (A, WHETHER), 1_000_000);
        assert_eq!(ends(engine, &mut around), [gone]);
    });
}

/// The ends are looked for in the places that hold a command, and in no others: a pump asks for them
/// behind each section. An `Unlink` ends when no link names its client any more.
#[test]
fn an_end_is_looked_for_where_a_command_lies() {
    on_clients(|engine, mut around| {
        tell(engine, &mut around, B, ClientWord::Unlink);
        asks(engine, &mut around, (B, WHETHER), 1_000_000);
        let before = crate::names::tests::STEPS.with(core::cell::Cell::get);
        let gone = End::Asked(1, FrameEnd::NotSent(Unsent::NoLink));
        assert_eq!(ends(engine, &mut around), [End::Unlinked(1), gone]);
        assert!(ends(engine, &mut around).is_empty());
        let after = crate::names::tests::STEPS.with(core::cell::Cell::get);
        assert_eq!(after, before, "no walk over the table");
    });
}

/// What a controller reads of a client is the engine's as it takes the command: when the client was
/// heard, and the number that the group's last frame drew. Of nobody it reads nothing.
#[test]
fn a_client_is_read_with_the_groups_number() {
    on_clients(|engine, mut around| {
        super::group::link(engine, &mut around, CCMP);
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
        let _ = stop_data!(engine, &mut around.turn());
        let _ = engine.bss(
            BssCommand::Start(tickets().start, facts(), keys()),
            &mut around.turn(),
        );
        let protection = BssCommand::Protection(tickets().protection, ApBssProtection::default());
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
        asks(engine, &mut around, (B, WHETHER), 1_000_000);
        let stopped = FrameEnd::NotSent(Unsent::Stopped);
        assert_eq!(
            ends(engine, &mut around),
            [
                End::Linked(0, Done::Stopped),
                End::Released(1, Done::Stopped),
                End::Asked(1, stopped),
                End::Started(Some(NotStarted::Stopped)),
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
        let mut slot = Ground::<RoomOf<BothEngine<'_, '_>>>::new();
        let (engine, mut around, ..) = both(run, &mut slot);
        let release = StationCommand::Release(super::commanded::tickets().release, LetGo::Now);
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

/// A request for an agreement waits for the waking of a client that sleeps: its polls are answered with
/// the TID's data, which rests from the waking on, and the request has the number behind it.
#[test]
fn a_request_for_an_agreement_waits_for_the_waking() {
    on_clients(|engine, mut around| {
        let asleep = StaPowerManagement::PowerSave;
        let _ = says(engine, &mut around, CLIENT_A, asleep);
        let request = Question::Agreement(super::commanded::ask(UP0));
        asks(engine, &mut around, (A, request), 1_000_000);
        assert!(!waits(engine, &around), "no poll would bring it");
        for id in 1..=2 {
            around.net.offer(id, UP0, CLIENT_A);
        }
        let _ = engine.offered(&mut around.turn());
        polls(engine, &mut around);
        around.port.set_air(WmmAccessCategory::BestEffort, Air::Ack);
        let _ = engine.transmitted(&mut around.turn());
        let last = |around: &Beside<'_>| around.port.published().last().unwrap().frames[0].clone();
        assert_eq!(last(&around)[0] & 0x0c, 0x08, "the poll brought data");
        assert!(ends(engine, &mut around).is_empty());
        let _ = says(engine, &mut around, CLIENT_A, StaPowerManagement::Active);
        let _ = engine.transmitted(&mut around.turn());
        let went = last(&around);
        assert_eq!(own(&went), Some((CLIENT_A, Own::Ask(0, 1))));
        answers(engine, &mut around, Air::Ack);
        assert_eq!(
            ends(engine, &mut around),
            [End::Asked(0, FrameEnd::Delivered)]
        );
        let went = around.port.published().len();
        let _ = engine.round(&mut around.turn());
        assert_eq!(around.port.published().len(), went, "the TID rests");
        let nothing = ClientWord::Agreement(UP0, Agreed::Nothing);
        tell(engine, &mut around, A, nothing);
        assert_eq!(ends(engine, &mut around), [End::Agreed(0)]);
        assert_eq!(around.port.published().len(), went + 1);
    });
}

/// A request that its client did not hear before it fell asleep waits for its waking as one that was not
/// written: until then the client's polls are answered with the TID's data, whose number is another.
#[test]
fn a_request_that_a_client_slept_through_lets_the_tids_data_go() {
    on_clients(|engine, mut around| {
        let request = Question::Agreement(super::commanded::ask(UP0));
        asks(engine, &mut around, (A, request), 1_000_000);
        let last = |around: &Beside<'_>| around.port.published().last().unwrap().frames[0].clone();
        assert_eq!(own(&last(&around)), Some((CLIENT_A, Own::Ask(0, 0))));
        let asleep = StaPowerManagement::PowerSave;
        let _ = says(engine, &mut around, CLIENT_A, asleep);
        answers(engine, &mut around, Air::NoAck);
        assert!(ends(engine, &mut around).is_empty(), "it waits again");
        around.net.offer(1, UP0, CLIENT_A);
        let _ = engine.offered(&mut around.turn());
        polls(engine, &mut around);
        assert_eq!(last(&around)[0] & 0x0c, 0x08, "the poll brought data");
        around.port.set_air(WmmAccessCategory::BestEffort, Air::Ack);
        let _ = engine.transmitted(&mut around.turn());
        let _ = says(engine, &mut around, CLIENT_A, StaPowerManagement::Active);
        let _ = engine.transmitted(&mut around.turn());
        assert_eq!(own(&last(&around)), Some((CLIENT_A, Own::Ask(0, 1))));
    });
}

/// The end of an agreement is kept for a client that sleeps, and a poll brings it.
#[test]
fn a_poll_brings_the_end_of_an_agreement() {
    use oer_protocols_ieee80211_core_upper_mac::block_ack::OwedDelba;
    use oer_protocols_ieee80211_wire::status::ReasonCode;
    on_clients(|engine, mut around| {
        let asleep = StaPowerManagement::PowerSave;
        let _ = says(engine, &mut around, CLIENT_A, asleep);
        let delba = OwedDelba {
            tid: UP0,
            reason: ReasonCode::END_BLOCK_ACK,
        };
        asks(engine, &mut around, (A, Question::Ends(delba)), 1_000_000);
        assert!(waits(engine, &around));
        assert!(around.port.published().is_empty());
        polls(engine, &mut around);
        let went = around.port.published().last().unwrap().frames[0].clone();
        assert_eq!(went[24..], delba.body());
        answers(engine, &mut around, Air::Ack);
        assert_eq!(
            ends(engine, &mut around),
            [End::Asked(0, FrameEnd::Delivered)]
        );
    });
}

/// The TIDs of one client that are watched say what is so of that client alone, and one watch ends as the
/// client's link does.
#[test]
fn a_watch_is_of_one_client() {
    on_clients(|engine, mut around| {
        let of = Priorities::EMPTY.with(UP0);
        for client in [A, B] {
            engine.watch(WatchCommand {
                client,
                ticket: (),
                word: WatchWord { of },
            });
        }
        around.net.offer(1, UP0, CLIENT_A);
        let _ = engine.offered(&mut around.turn());
        assert_eq!(
            ends(engine, &mut around),
            [End::Watched(0, Watched::Wants(of))]
        );
        tell(engine, &mut around, B, ClientWord::Unlink);
        assert_eq!(
            ends(engine, &mut around),
            [End::Unlinked(1), End::Watched(1, Watched::Over)]
        );
    });
}

/// A client whose agreement has a time, and nothing else, is asked for its time alone; at that time its watch says
/// so, and as it is changed meanwhile it is looked at again.
#[test]
fn a_client_with_a_time_alone_is_asked_for_its_time() {
    on_clients(|engine, mut around| {
        let mut data = ap_flowing(engine);
        let PeerPlace::Linked(mut linked) = data.client(A) else {
            panic!("the client is linked");
        };
        let NamePlace::Unnamed(tids) = linked.naming() else {
            panic!("no TID is named");
        };
        let _ = tids.name(UP0, &mut around.turn()).unwrap();
        let after = Idleness::After(NonZeroTimeUnits::constant::<50>());
        let window = Agreed::Window(BlockAckWindow::constant::<8>(), after);
        let began = Instant::from_micros(around.micros);
        tell(engine, &mut around, A, ClientWord::Agreement(UP0, window));
        assert_eq!(ends(engine, &mut around), [End::Agreed(0)]);
        let of = Priorities::EMPTY.with(UP0);
        engine.watch(WatchCommand {
            client: A,
            ticket: (),
            word: WatchWord { of },
        });
        let _ = engine.clients_follow(&mut around.turn());
        // Once to see the watch, and once to have found it.
        let asked = |engine: &Two<'_, '_>| {
            let part = &engine.parts.0;
            (part.looks().has(A.index()), part.times().has(A.index()))
        };
        for _ in 0..2 {
            let _ = engine.round(&mut around.turn());
        }
        assert_eq!(asked(engine), (false, true));
        let until = engine.deadline().unwrap();
        assert!(until >= began.saturating_add(Duration::from_micros(51_200)));

        let _ = says(engine, &mut around, CLIENT_A, StaPowerManagement::PowerSave);
        let _ = engine.round(&mut around.turn());
        assert_eq!(asked(engine), (true, true), "it sleeps");
        let _ = says(engine, &mut around, CLIENT_A, StaPowerManagement::Active);
        for _ in 0..2 {
            let _ = engine.round(&mut around.turn());
        }
        assert_eq!(asked(engine), (false, true));

        around.micros = until.as_micros();
        let _ = engine.due(&mut around.turn());
        assert_eq!(
            ends(engine, &mut around),
            [End::Watched(0, Watched::Idle(of))]
        );
    });
}
