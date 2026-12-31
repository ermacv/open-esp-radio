//! The owner decides each agreement edge and writes it through its port at
//! once; the port here records each write. A frame's handle here is its name:
//! whose it is and its number.

extern crate std;

use super::*;
use crate::block_ack::{Age, Carried};
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_contracts_lower_mac::ReceiveRule;
use oer_protocols_ieee80211_contracts_lower_mac::Width;
use oer_protocols_ieee80211_contracts_lower_mac::data::Sealed;
use oer_protocols_ieee80211_contracts_lower_mac::data::forge_agreement_slots;
use oer_protocols_ieee80211_contracts_lower_mac::{
    AccessPoint, Agreement, GroupKeyId, GroupSlot, InstalledGroup, InstalledPairwise,
    InterfaceLayout, LowerMacCapabilities, PairwiseSlot, PortBase, RadioLayout, RateSupport,
};
use oer_protocols_ieee80211_wire::block_ack::frame::{
    AddbaParameters, AmsduSupport, BlockAckPolicy, parse_block_ack_action,
};
use oer_protocols_ieee80211_wire::channel::Band;
use oer_protocols_ieee80211_wire::management::DialogToken;
use oer_protocols_ieee80211_wire::phy::{HeMcs, HtMcs};
use oer_protocols_ieee80211_wire::status::StatusCode;
use oer_protocols_ieee80211_wire::tsf::TimeUnits;
use std::vec::Vec;

const GAP: NonZeroDuration = NonZeroDuration::constant::<10_000>();
/// More than any test asks: the share is the subject of its own test.
const ALL: BankShare = BankShare::new(u8::MAX);

struct Caps;

impl Ieee80211Capabilities for Caps {
    const CAPS: LowerMacCapabilities = LowerMacCapabilities {
        bands: Band::Ghz2_4.set(),
        formats: oer_protocols_ieee80211_contracts_lower_mac::FormatWidths {
            non_ht: Width::Mhz20.set(),
            ht: Width::Mhz20.set(),
            he: Width::Mhz20.set(),
        },
        rates: RateSupport {
            dsss_cck: oer_protocols_ieee80211_contracts_lower_mac::Support::Supported,
            ofdm: oer_protocols_ieee80211_contracts_lower_mac::Support::Supported,
            ht_max_mcs: HtMcs::new(7),
            ht_short_guard: Width::Mhz20.set(),
            he_max_mcs: HeMcs::new(9),

            he_dcm: oer_protocols_ieee80211_contracts_lower_mac::Support::Unsupported,
            he_ldpc: oer_protocols_ieee80211_contracts_lower_mac::Support::Unsupported,
            spatial_streams: oer_protocols_ieee80211_wire::phy::SpatialStreams::ONE,
        },
        ampdu: oer_protocols_ieee80211_contracts_lower_mac::AmpduCapabilities::NONE,
        max_mpdu_length: oer_protocols_ieee80211_contracts_lower_mac::MpduOctets::constant::<2304>(
        ),
        station_receive_filters: ReceiveRule::BSS_MEMBER,
        access_point_receive_filters: ReceiveRule::BSS_MEMBER,
        rx_block_ack_max_tid: oer_protocols_ieee80211_wire::qos::Tid::constant::<7>(),
        rx_block_ack_max_window: Some(
            oer_protocols_ieee80211_wire::block_ack::frame::BlockAckWindow::constant::<64>(),
        ),
        rx_amsdu_in_ampdu: true,
        edca_max_aifsn: oer_portable_values_bounded::bits::U8::constant::<15>(),
        edca_max_cw_exponent: oer_portable_values_bounded::bits::U8::constant::<10>(),
        edca_max_txop_limit: oer_protocols_ieee80211_wire::extensions::wmm::TxopLimit::new(
            u16::MAX,
        ),
    };
}

/// A frame of a peer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Frame {
    of: u8,
    number: u16,
}

struct Types;

impl RxBlockAckTypes for Types {
    type Frame = Frame;
    type Caps = Caps;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Call {
    Add {
        slot: u8,
        peer: u8,
        tid: u8,
        window: u16,
        start: u16,
    },
    /// The slot, and the traffic identifier that its agreement was added with.
    Remove(u8, u8),
}

/// The port's calls.
#[derive(Default)]
struct Recording(Vec<Call>);

impl<'id> PortBase<'id> for Recording {
    type Caps = Caps;
    type Layout = RadioLayout<(InterfaceLayout<AccessPoint, 3, 1, 4>,)>;
}

impl<'id> LinkCommands<'id> for Recording {
    fn install_pairwise<I: InterfaceRole>(
        &mut self,
        _: Sealed,
        _: &PairwiseSlot<'id, I>,
        _: IndividualAddress,
        _: &oer_protocols_ieee80211_contracts_security::Ccmp128Key,
    ) {
        panic!("the agreements write no key");
    }

    fn remove_pairwise<I: InterfaceRole>(&mut self, _: Sealed, _: &InstalledPairwise<'id, I>) {
        panic!("the agreements write no key");
    }

    fn install_group<I: InterfaceRole>(
        &mut self,
        _: Sealed,
        _: &GroupSlot<'id, I>,
        _: GroupKeyId,
        _: &oer_protocols_ieee80211_contracts_security::Ccmp128Key,
    ) {
        panic!("the agreements write no key");
    }

    fn remove_group<I: InterfaceRole>(&mut self, _: Sealed, _: &InstalledGroup<'id, I>) {
        panic!("the agreements write no key");
    }

    fn add_agreement<I: InterfaceRole>(
        &mut self,
        _: Sealed,
        slot: &AgreementSlot<'id, I>,
        agreement: &SupportedBlockAck<Caps>,
    ) {
        self.0.push(Call::Add {
            slot: slot.at().number(),
            peer: agreement.get().0.get().octets()[5],
            tid: agreement.get().1.get(),
            window: agreement.get().3.get(),
            start: agreement.get().2.get(),
        });
    }

    fn end_agreement<I: InterfaceRole>(&mut self, _: Sealed, agreement: &Agreement<'id, I>) {
        self.0
            .push(Call::Remove(agreement.at().number(), agreement.tid().get()));
    }
}

/// The store of an access point's three clients.
type Store<const BANKS: usize, const FRAMES: usize, const WINDOW: usize> =
    RxBlockAckStorage<'static, 'static, AccessPoint, Types, 3, BANKS, FRAMES, WINDOW>;

fn peer(at: u8) -> Index<3> {
    Index::try_from_byte(at).unwrap()
}

fn lane(of: u8, tid: u8) -> RxLane<3> {
    RxLane {
        peer: peer(of),
        tid: Tid::new(tid).unwrap(),
    }
}

/// Client `of`, whose agreements are admitted: its address ends in its
/// number.
fn client(of: u8) -> RxOffer<3> {
    RxOffer {
        peer: peer(of),
        address: IndividualAddress::new(Eui48::new([2, 0, 0, 0, 0, of])).unwrap(),
        agreements: RxAgreements::Admitted,
    }
}

fn now(micros: u64) -> Instant {
    Instant::from_micros(micros)
}

fn seq(number: u16) -> SequenceNumber {
    SequenceNumber::new(number).unwrap()
}

/// A request asked under `dialog` for `window` frames of `tid`, zero
/// included, from 100 on, idle for `timeout` at most.
fn asks(dialog: u8, tid: u8, window: u16, timeout: u16) -> BlockAckAction {
    BlockAckAction::AddbaRequest {
        dialog_token: DialogToken::new(dialog),
        timeout: oer_protocols_ieee80211_wire::block_ack::frame::BlockAckTimeout::of(
            TimeUnits::new(timeout),
        ),
        starting_sequence: seq(100),
        parameters: AddbaParameters::new(
            BlockAckPolicy::Immediate,
            AmsduSupport::NotSupported,
            Tid::new(tid).unwrap(),
            BlockAckWindow::new(window).map_or(BufferSize::Unnamed, BufferSize::Window),
        ),
    }
}

/// The DELBA of `tid` by `initiator`.
fn delba(tid: u8, initiator: DelbaInitiator) -> BlockAckAction {
    let body = encode_delba(Tid::new(tid).unwrap(), initiator, ReasonCode::TIMEOUT);
    parse_block_ack_action(&body).unwrap()
}

#[derive(Default)]
struct Kept(Vec<RxBlockAckEvent<3>>);

impl EventSink<RxBlockAckEvent<3>> for Kept {
    fn event(&mut self, event: RxBlockAckEvent<3>) {
        self.0.push(event);
    }
}

/// A store with its port and what it reported, at an instant.
struct Bench<const BANKS: usize, const FRAMES: usize, const WINDOW: usize> {
    store: Store<BANKS, FRAMES, WINDOW>,
    port: Recording,
    events: Kept,
    at: u64,
}

impl<const BANKS: usize, const FRAMES: usize, const WINDOW: usize> Bench<BANKS, FRAMES, WINDOW> {
    fn new() -> Self {
        Self::shared(ALL)
    }

    fn shared(share: BankShare) -> Self {
        Self {
            store: Store::new(
                std::boxed::Box::leak(std::boxed::Box::new(RxBlockAckRoom::EMPTY)),
                forge_agreement_slots(),
                GAP,
                share,
            ),
            port: Recording::default(),
            events: Kept::default(),
            at: 1,
        }
    }

    fn offer(&mut self, from: RxOffer<3>, action: BlockAckAction) -> RxReplyOwed {
        self.store
            .offer(&mut self.port, now(self.at), from, action, &mut self.events)
    }

    /// Client `of` asks for `tid`, is accepted and hears it.
    fn agreed(&mut self, of: u8, tid: u8) {
        assert_eq!(
            self.offer(client(of), asks(5, tid, 0, 0)),
            RxReplyOwed::Owed
        );
        assert_eq!(self.replies(of), [(tid, Said::Accepted(5))]);
    }

    /// A frame without a packet number, in an A-MPDU.
    fn receive(&mut self, of: u8, tid: u8, number: u16, room: Room) -> Went {
        self.arrive(of, tid, number, room, (Age::Unknown, Carried::Aggregate))
    }

    fn arrive(&mut self, of: u8, tid: u8, number: u16, room: Room, how: (Age, Carried)) -> Went {
        self.arrive_as(of, tid, number, room, how, Stay::Allowed)
    }

    fn arrive_as(
        &mut self,
        of: u8,
        tid: u8,
        number: u16,
        room: Room,
        (age, carried): (Age, Carried),
        stay: Stay,
    ) -> Went {
        let frame = Frame { of, number };
        let arrival = Arrival {
            sequence: seq(number),
            age,
            carried,
        };
        let went = self.store.receive(
            &mut self.port,
            now(self.at),
            RxArrival {
                lane: lane(of, tid),
                arrival,
                stay,
            },
            frame,
            &mut self.events,
        );
        match went {
            RxDisposition::Deliver(given) => {
                assert_eq!(given, frame);
                Went::Delivered
            }
            RxDisposition::Retained => {
                if room == Full {
                    self.store.hole_gives_way(now(self.at), &mut self.events);
                }
                Went::Retained
            }
            RxDisposition::Released => Went::Retained,
            RxDisposition::PastHoles => Went::PastHoles,
            RxDisposition::Recycle(given) => {
                assert_eq!(given, frame);
                Went::Back
            }
        }
    }

    /// The frames released, taken in their order.
    fn ready(&mut self) -> Vec<(u8, u16)> {
        core::iter::from_fn(|| self.store.pop_ready())
            .map(|frame| (frame.of, frame.number))
            .collect()
    }

    /// The peers a tick at this instant says are owed a DELBA.
    fn tick(&mut self) -> Vec<u8> {
        let owed = self
            .store
            .tick(&mut self.port, now(self.at), &mut self.events);
        let delba = |of: &u8| {
            let mut replies = self.store.replies(peer(*of));
            replies.any(|(_, reply)| matches!(reply, RxBlockAckReply::Delba(_)))
        };
        match owed {
            RxReplyOwed::Owed => (0..3).filter(delba).collect(),
            RxReplyOwed::Nothing => Vec::new(),
        }
    }

    fn end(&mut self, of: u8) {
        self.store.end(peer(of), &mut self.port, &mut self.events);
    }

    /// What `of` is owed, by TID, each taken as sent.
    fn replies(&mut self, of: u8) -> Vec<(u8, Said)> {
        let mut said = Vec::new();
        while let Some((lane, reply)) = {
            let mut replies = self.store.replies(peer(of));
            replies.next()
        } {
            assert_eq!(lane.peer, peer(of));
            let what = match parse_block_ack_action(reply.body()).unwrap() {
                BlockAckAction::AddbaResponse {
                    dialog_token,
                    status,
                    parameters,
                    ..
                } => {
                    assert_eq!(parameters.tid(), lane.tid);
                    if status == StatusCode::SUCCESS {
                        Said::Accepted(dialog_token.value())
                    } else {
                        assert_eq!(status, StatusCode::REQUEST_DECLINED);
                        Said::Declined(dialog_token.value())
                    }
                }
                BlockAckAction::Delba { tid, initiator, .. } => {
                    assert_eq!((tid, initiator), (lane.tid, DelbaInitiator::Recipient));
                    Said::Delba
                }
                BlockAckAction::AddbaRequest { .. } => panic!("a recipient asks for nothing"),
            };
            said.push((lane.tid.get(), what));
            self.store.written(lane);
            self.store.sent(lane);
        }
        said
    }

    /// The outcomes of the requests taken, with what each asked.
    fn outcomes(&self) -> Vec<(RxLane<3>, u16, AddbaOutcome)> {
        self.events
            .0
            .iter()
            .filter_map(|event| match *event {
                RxBlockAckEvent::Requested {
                    lane,
                    requested,
                    outcome,
                } => Some((lane, requested.field().get(), outcome)),
                _ => None,
            })
            .collect()
    }
}

/// What a reply says, by its dialog.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Said {
    Accepted(u8),
    Declined(u8),
    Delba,
}

/// Whether the bench has a place free beside a frame that is retained.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Room {
    Free,
    Full,
}

/// What became of a frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Went {
    Delivered,
    Retained,
    PastHoles,
    Back,
}

use DelbaInitiator::{Originator, Recipient};
use Room::{Free, Full};

fn accepted(window: u16) -> AddbaOutcome {
    AddbaOutcome::Accepted {
        window: BlockAckWindow::new(window).unwrap(),
    }
}

fn add(slot: u8, peer: u8, tid: u8, window: u16) -> Call {
    added_at(slot, peer, tid, window, 100)
}

fn added_at(slot: u8, peer: u8, tid: u8, window: u16, start: u16) -> Call {
    Call::Add {
        slot,
        peer,
        tid,
        window,
        start,
    }
}

#[test]
fn an_admitted_request_adds_one_agreement_and_owes_its_acceptance() {
    let mut bench = Bench::<2, 8, 8>::new();
    assert_eq!(bench.offer(client(1), asks(5, 3, 8, 0)), RxReplyOwed::Owed);
    assert_eq!(bench.port.0, [add(0, 1, 3, 8)]);
    assert_eq!(bench.replies(0), [], "nobody else is owed it");
    assert_eq!(bench.replies(1), [(3, Said::Accepted(5))]);
    assert_eq!(bench.replies(1), [], "sent once");
}

/// A reply that was written and did not go is owed again, and lies as long as it is the peer's: not
/// once the peer asked anew, whose own reply its end leaves alone, nor once its agreement ended.
#[test]
fn a_written_reply_is_owed_again_unless_it_is_needed_no_more() {
    let mut bench = Bench::<2, 8, 8>::new();
    let of = lane(1, 3);
    let _ = bench.offer(client(1), asks(5, 3, 8, 0));
    bench.store.written(of);
    assert!(bench.store.lies(of));
    assert_eq!(bench.store.replies(peer(1)).count(), 0);
    bench.store.unsent(of);
    assert!(!bench.store.lies(of));
    assert_eq!(bench.store.replies(peer(1)).count(), 1);
    bench.store.written(of);
    let _ = bench.offer(client(1), asks(6, 3, 8, 0));
    assert!(!bench.store.lies(of), "it asked anew");
    bench.store.sent(of);
    assert_eq!(bench.replies(1), [(3, Said::Accepted(6))]);
    let _ = bench.offer(client(1), asks(7, 3, 8, 0));
    bench.store.written(of);
    bench.end(1);
    assert!(!bench.store.lies(of));
    bench.store.unsent(of);
    assert_eq!(bench.replies(1), []);
}

/// A 64-MPDU request gets the window the store is of, and the first MPDU of
/// an aggregate missing, the other fifteen wait, then all leave in order.
#[test]
fn a_whole_window_reorders_across_its_hole() {
    let mut bench = Bench::<2, 16, 16>::new();
    let _ = bench.offer(client(0), asks(5, 0, 64, 0));
    assert_eq!(bench.port.0, [add(0, 0, 0, 16)]);
    for number in 101..116 {
        assert_eq!(bench.receive(0, 0, number, Free), Went::Retained);
    }
    assert_eq!(bench.ready(), []);
    assert_eq!(bench.receive(0, 0, 100, Free), Went::Retained);
    let whole: Vec<_> = (100..116).map(|number| (0, number)).collect();
    assert_eq!(bench.ready(), whole);
    assert_eq!(bench.store.retained().get(), 0);
}

/// The turns of the released wrap past a byte, and the frames keep their order across that.
#[test]
fn the_released_leave_in_their_order_however_many_went() {
    let mut bench = Bench::<2, 16, 16>::new();
    bench.agreed(0, 0);
    for first in (100..700).step_by(2) {
        assert_eq!(bench.receive(0, 0, first + 1, Free), Went::Retained);
        assert_eq!(bench.receive(0, 0, first, Free), Went::Retained);
        assert_eq!(bench.ready(), [(0, first), (0, first + 1)]);
    }
}

/// Each agreement orders the frames of its own peer and TID: two clients
/// under the same TID have two windows, and a lane without one passes.
#[test]
fn an_agreement_orders_its_own_peers_tid_alone() {
    let mut bench = Bench::<4, 16, 8>::new();
    bench.agreed(0, 0);
    bench.agreed(1, 0);
    assert_eq!(bench.receive(0, 0, 101, Free), Went::Retained);
    assert_eq!(bench.receive(1, 0, 100, Free), Went::Delivered);
    assert_eq!(bench.receive(0, 1, 500, Free), Went::Delivered);
    assert_eq!(bench.receive(2, 0, 500, Free), Went::Delivered);
    assert!(bench.store.orders(lane(0, 0)) && bench.store.orders(lane(1, 0)));
    assert!(!bench.store.orders(lane(0, 1)) && !bench.store.orders(lane(2, 0)));
    // A BlockAckReq of one moves its own window only.
    let at = now(bench.at);
    bench
        .store
        .block_ack_request(at, lane(1, 0), seq(300), &mut bench.events);
    assert_eq!(bench.ready(), []);
    bench
        .store
        .block_ack_request(at, lane(0, 0), seq(102), &mut bench.events);
    assert_eq!(bench.ready(), [(0, 101)]);
    assert_eq!(bench.receive(1, 0, 101, Free), Went::Back, "behind 300");
}

/// An idle agreement ends with a DELBA, told of its peer.
#[test]
fn inactivity_ends_the_agreement_with_a_delba_and_returns_its_slot() {
    let mut bench = Bench::<2, 8, 8>::new();
    let _ = bench.offer(client(2), asks(5, 2, 8, 1));
    assert_eq!(bench.replies(2), [(2, Said::Accepted(5))]);
    bench.agreed(1, 0);
    bench.at += 1023;
    assert_eq!(bench.tick(), []);
    bench.at += 1;
    assert_eq!(bench.tick(), [2]);
    assert_eq!(bench.port.0.last(), Some(&Call::Remove(0, 2)));
    assert_eq!(bench.replies(2), [(2, Said::Delba)]);
    assert!(bench.store.orders(lane(1, 0)), "the other runs on");
}

/// What the peer sent of the agreement's TID begins its inactivity anew, and that of another TID or of
/// another peer does not (IEEE Std 802.11-2024, 11.5.4).
#[test]
fn what_is_heard_of_a_lane_keeps_its_agreement_alone() {
    let mut bench = Bench::<2, 8, 8>::new();
    let _ = bench.offer(client(2), asks(5, 2, 8, 1));
    assert_eq!(bench.replies(2), [(2, Said::Accepted(5))]);
    bench.at += 500;
    bench.store.heard(now(bench.at), lane(2, 2));
    bench.at += 500;
    for other in [lane(2, 1), lane(1, 2)] {
        bench.store.heard(now(bench.at), other);
    }
    bench.at += 523;
    assert_eq!(bench.tick(), [], "a time unit after the request");
    bench.at += 1;
    assert_eq!(bench.tick(), [2], "a time unit after what was heard");
}

/// A request that is refused leaves the agreement of its lane as it was, with what it retains (IEEE
/// Std 802.11-2024, 10.25.2): under a delayed policy, as one more than the peer's share, or while
/// its requests are declined.
#[test]
fn a_refused_request_leaves_the_running_agreement() {
    let mut bench = Bench::<1, 8, 8>::new();
    bench.agreed(0, 0);
    assert_eq!(bench.receive(0, 0, 101, Free), Went::Retained);
    let declined = RxOffer {
        agreements: RxAgreements::Declined,
        ..client(0)
    };
    let BlockAckAction::AddbaRequest {
        dialog_token,
        timeout,
        starting_sequence,
        parameters,
    } = asks(7, 0, 4, 0)
    else {
        panic!("it is a request");
    };
    let delayed = BlockAckAction::AddbaRequest {
        dialog_token,
        parameters: parameters.with_policy(BlockAckPolicy::Delayed),
        timeout,
        starting_sequence,
    };
    let _ = bench.offer(declined, asks(6, 0, 4, 0));
    assert_eq!(bench.replies(0), [(0, Said::Declined(6))]);
    let _ = bench.offer(client(0), delayed);
    assert_eq!(bench.replies(0), [(0, Said::Declined(7))]);
    assert_eq!(bench.port.0, [add(0, 0, 0, 8)], "nothing was written");
    assert_eq!(bench.receive(0, 0, 100, Free), Went::Retained);
    assert_eq!(bench.ready(), [(0, 100), (0, 101)]);
}

/// A peer that uses an agreement that is not here is owed a DELBA that says so, once, and not beside
/// another answer of the TID (IEEE Std 802.11-2024, 11.5.4).
#[test]
fn a_peer_without_an_agreement_is_told_so() {
    let mut bench = Bench::<1, 8, 8>::new();
    assert_eq!(bench.store.not_agreed(lane(0, 3)), RxReplyOwed::Owed);
    assert_eq!(bench.store.not_agreed(lane(0, 3)), RxReplyOwed::Nothing);
    {
        let mut replies = bench.store.replies(peer(0));
        let (_, reply) = replies.next().unwrap();
        let said = parse_block_ack_action(reply.body()).unwrap();
        assert!(matches!(
            said,
            BlockAckAction::Delba {
                reason: ReasonCode::UNKNOWN_BLOCK_ACK,
                ..
            }
        ));
    }
    assert_eq!(bench.replies(0), [(3, Said::Delba)]);
    let _ = bench.offer(client(0), asks(5, 3, 8, 0));
    assert_eq!(bench.store.not_agreed(lane(0, 3)), RxReplyOwed::Nothing);
    assert_eq!(bench.replies(0), [(3, Said::Accepted(5))]);
}

/// A peer's end takes its own agreements down, what they retained, and what
/// it was owed; another peer's stay.
#[test]
fn a_peers_end_is_its_own() {
    let mut bench = Bench::<4, 16, 8>::new();
    for (of, tid) in [(0, 0), (1, 0), (0, 5)] {
        bench.agreed(of, tid);
    }
    let _ = bench.offer(client(0), asks(6, 9, 8, 0));
    let _ = bench.offer(client(1), asks(6, 9, 8, 0));
    for (of, tid) in [(0, 0), (1, 0), (0, 5)] {
        assert_eq!(
            bench.receive(of, tid, 101 + u16::from(tid), Free),
            Went::Retained
        );
    }
    bench.end(0);
    assert_eq!(bench.port.0[3..], [Call::Remove(0, 0), Call::Remove(2, 5)]);
    assert_eq!(bench.ready(), [(0, 101), (0, 106)]);
    assert_eq!(bench.replies(0), []);
    assert_eq!(bench.replies(1), [(9, Said::Declined(6))]);
    assert_eq!(bench.receive(1, 0, 100, Free), Went::Retained);
    assert_eq!(bench.ready(), [(1, 100), (1, 101)]);
}

/// A peer's key is replaced: every hole of its agreements is given up, what
/// waited leaves in order, and the agreements go on after it, in the port as they
/// were; another peer's keep their holes.
#[test]
fn a_peers_holes_given_up_leave_its_agreements_running() {
    let mut bench = Bench::<4, 16, 8>::new();
    for (of, tid) in [(0, 0), (1, 0), (0, 5)] {
        bench.agreed(of, tid);
    }
    let written = bench.port.0.len();
    // The agreements begin at 100 and the TID.
    for (of, tid, number) in [(0, 0, 101), (0, 0, 104), (1, 0, 101), (0, 5, 106)] {
        assert_eq!(bench.receive(of, tid, number, Free), Went::Retained);
    }
    bench.store.give_up_holes(peer(0), &mut bench.events);
    assert_eq!(bench.ready(), [(0, 101), (0, 104), (0, 106)]);
    assert_eq!(bench.port.0.len(), written, "the port is told nothing");
    assert_eq!(bench.replies(0), []);
    assert_eq!(bench.store.retained().get(), 1, "the other peer's");
    // The windows begin after what was released.
    assert_eq!(bench.receive(0, 0, 105, Free), Went::Delivered);
    assert_eq!(bench.receive(0, 0, 103, Free), Went::Back);
    assert_eq!(bench.receive(0, 5, 108, Free), Went::Retained);
    assert_eq!(bench.receive(0, 5, 107, Free), Went::Retained);
    assert_eq!(bench.ready(), [(0, 107), (0, 108)]);
    // Without a hole there is nothing to give up, and no gap runs.
    bench.store.give_up_holes(peer(0), &mut bench.events);
    assert_eq!(bench.ready(), []);
    bench.at += GAP.get().as_micros();
    assert_eq!(bench.tick(), [], "a gap owes nothing");
    assert_eq!(bench.ready(), [(1, 101)], "the other peer's gap alone");
}

/// A hole that opens after every one was given up has its whole time: nothing of
/// the last one's is left running.
#[test]
fn a_hole_after_those_given_up_waits_its_own_time() {
    let mut bench = Bench::<1, 8, 8>::new();
    bench.agreed(0, 0);
    let half = GAP.get().as_micros() / 2;
    assert_eq!(bench.receive(0, 0, 101, Free), Went::Retained);
    bench.at += half;
    bench.store.give_up_holes(peer(0), &mut bench.events);
    assert_eq!(bench.ready(), [(0, 101)]);
    assert_eq!(bench.receive(0, 0, 103, Free), Went::Retained);
    bench.at += half;
    assert_eq!(bench.tick(), [], "a gap owes nothing");
    assert_eq!(bench.ready(), [], "the first hole's time is over, not its");
    bench.at += half;
    assert_eq!(bench.tick(), [], "a gap owes nothing");
    assert_eq!(bench.ready(), [(0, 103)]);
}

#[test]
fn events_follow_the_reorders_decisions() {
    let mut bench = Bench::<1, 8, 8>::new();
    bench.agreed(1, 0);
    assert_eq!(bench.receive(1, 0, 101, Free), Went::Retained);
    assert_eq!(bench.receive(1, 0, 101, Free), Went::Back);
    assert_eq!(bench.receive(1, 0, 99, Free), Went::Back);
    bench.at += GAP.get().as_micros();
    assert_eq!(bench.tick(), [], "a gap owes nothing");
    assert_eq!(bench.ready(), [(1, 101)]);
    bench.end(1);
    let reordered = |cause, held, released, missing| RxBlockAckEvent::Reordered {
        lane: lane(1, 0),
        cause,
        held,
        released,
        missing,
    };
    assert_eq!(
        bench.events.0,
        [
            RxBlockAckEvent::Requested {
                lane: lane(1, 0),
                requested: BufferSize::Unnamed,
                outcome: accepted(8),
            },
            RxBlockAckEvent::Started {
                lane: lane(1, 0),
                window: BlockAckWindow::constant::<8>(),
            },
            reordered(ReorderCause::Receive, 1, 0, 0),
            reordered(ReorderCause::Duplicate, 0, 0, 0),
            reordered(ReorderCause::Behind, 0, 0, 0),
            reordered(ReorderCause::Timeout, 0, 1, 1),
            RxBlockAckEvent::Stopped {
                lane: lane(1, 0),
                reason: AgreementStop::LinkEnded,
            },
            reordered(ReorderCause::Stop, 0, 0, 0),
        ]
    );
}

#[test]
fn an_in_order_mpdu_goes_out_at_once_unless_released_frames_wait() {
    let mut bench = Bench::<2, 4, 4>::new();
    bench.agreed(0, 0);
    // The window's start, with nothing buffered behind it, is delivered
    // without taking a cell or a place in delivery order.
    for number in 100..103 {
        assert_eq!(bench.receive(0, 0, number, Free), Went::Delivered);
    }
    // 104 waits for 103; 103 then releases both in order, and the next in
    // order waits behind them.
    for number in [104, 103, 105] {
        assert_eq!(bench.receive(0, 0, number, Free), Went::Retained);
    }
    assert_eq!(bench.store.retained().get(), 3, "held until each is taken");
    assert_eq!(bench.ready(), [(0, 103), (0, 104), (0, 105)]);
    assert_eq!(bench.store.retained().get(), 0);
}

/// A frame that its caller cannot keep ends the wait for the holes before it: what was retained
/// goes before it, what lies behind a later hole waits its whole time from now, and a frame of a
/// hole given up is late.
#[test]
fn a_frame_that_may_not_stay_waits_behind_no_hole() {
    let mut bench = Bench::<2, 8, 8>::new();
    let how = (Age::Unknown, Carried::Aggregate);
    let joined =
        |bench: &mut Bench<2, 8, 8>, number| bench.arrive_as(0, 0, number, Free, how, Stay::Never);
    bench.agreed(0, 0);
    assert_eq!(joined(&mut bench, 100), Went::Delivered, "in its turn");
    // 101, 103 and 105 are missing.
    for number in [102, 106] {
        assert_eq!(bench.receive(0, 0, number, Free), Went::Retained);
    }
    bench.at += GAP.get().as_micros() - 1;
    assert_eq!(joined(&mut bench, 104), Went::PastHoles);
    assert_eq!(bench.ready(), [(0, 102), (0, 104)]);
    assert_eq!(bench.store.retained().get(), 1, "106, behind 105");
    bench.at += 1;
    assert_eq!(bench.tick(), [], "a gap owes nothing");
    assert_eq!(bench.ready(), [], "a hole of its own, with its own time");
    assert_eq!(bench.receive(0, 0, 101, Free), Went::Back);
    assert_eq!(
        joined(&mut bench, 105),
        Went::Retained,
        "it closes the hole"
    );
    assert_eq!(bench.ready(), [(0, 105), (0, 106)]);
    // A repeat of what is retained moves nothing.
    assert_eq!(bench.receive(0, 0, 109, Free), Went::Retained);
    assert_eq!(joined(&mut bench, 109), Went::Back);
    assert_eq!(bench.ready(), []);
}

/// Every agreement is granted the whole window or what it asked, whoever has
/// another: the frames are one pool.
#[test]
fn every_agreement_is_granted_the_whole_window() {
    let mut bench = Bench::<4, 16, 16>::new();
    for (of, tid, asked) in [(0, 0, 0), (0, 1, 64), (1, 0, 8), (2, 7, 16)] {
        let _ = bench.offer(client(of), asks(5, tid, asked, 0));
    }
    assert_eq!(
        bench.outcomes(),
        [
            (lane(0, 0), 0, accepted(16)),
            (lane(0, 1), 64, accepted(16)),
            (lane(1, 0), 8, accepted(8)),
            (lane(2, 7), 16, accepted(16)),
        ]
    );
}

/// The same dialog again repeats its acceptance, without a second bank, and
/// under other parameters is declined; a TID above the capability's too.
#[test]
fn a_repeat_and_a_refusal_are_answered() {
    let mut bench = Bench::<2, 8, 8>::new();
    bench.agreed(0, 0);
    let _ = bench.offer(client(0), asks(5, 0, 0, 0));
    assert_eq!(bench.replies(0), [(0, Said::Accepted(5))]);
    let _ = bench.offer(client(0), asks(5, 0, 4, 0));
    let _ = bench.offer(client(0), asks(9, 9, 8, 0));
    assert_eq!(
        bench.replies(0),
        [(0, Said::Declined(5)), (9, Said::Declined(9))]
    );
    assert_eq!(bench.port.0, [add(0, 0, 0, 8)]);
    let refused = AddbaOutcome::Refused(AddbaStatus::RequestDeclined);
    let window = BlockAckWindow::constant::<8>();
    assert_eq!(
        bench.outcomes(),
        [
            (lane(0, 0), 0, accepted(8)),
            (lane(0, 0), 0, AddbaOutcome::Repeated { window }),
            (lane(0, 0), 4, refused),
            (lane(0, 9), 8, refused),
        ]
    );
}

/// A request under another dialog ends its lane's agreement and adds the new
/// one in the same step, in the slot it freed, without a DELBA.
#[test]
fn a_request_with_another_dialog_replaces_its_lanes_agreement() {
    let mut bench = Bench::<1, 8, 8>::new();
    bench.agreed(0, 0);
    assert_eq!(bench.receive(0, 0, 101, Free), Went::Retained);
    let _ = bench.offer(client(0), asks(6, 0, 4, 0));
    assert_eq!(
        bench.port.0,
        [add(0, 0, 0, 8), Call::Remove(0, 0), add(0, 0, 0, 4)]
    );
    assert_eq!(bench.replies(0), [(0, Said::Accepted(6))]);
    assert_eq!(bench.ready(), [(0, 101)], "what the last one retained");
}

/// No reply is dropped, however many are declined before one is sent: each
/// client is answered of each TID it asked for.
#[test]
fn every_request_is_answered_whatever_waits() {
    let mut bench = Bench::<1, 8, 8>::new();
    bench.agreed(0, 0);
    let not_qos = |of| RxOffer {
        agreements: RxAgreements::Declined,
        ..client(of)
    };
    for tid in 1..16 {
        let _ = bench.offer(client(0), asks(tid, tid, 8, 0));
    }
    for tid in 0..16 {
        let _ = bench.offer(client(1), asks(tid, tid, 8, 0));
        let _ = bench.offer(not_qos(2), asks(tid, tid, 8, 0));
    }
    let declined = |from| (from..16).map(|tid| (tid, Said::Declined(tid)));
    assert!(bench.replies(0).into_iter().eq(declined(1)));
    assert!(bench.replies(1).into_iter().eq(declined(0)));
    assert!(bench.replies(2).into_iter().eq(declined(0)));
    assert_eq!(bench.port.0, [add(0, 0, 0, 8)]);
}

/// A lane is owed its last answer: a newer request's in place of an older's,
/// and of a DELBA, whose agreement the peer asks for anew.
#[test]
fn a_newer_request_is_answered_in_place_of_what_was_owed() {
    let mut bench = Bench::<1, 8, 8>::new();
    bench.agreed(1, 0);
    let _ = bench.offer(client(0), asks(6, 0, 8, 0));
    let _ = bench.offer(client(0), asks(7, 0, 8, 0));
    assert_eq!(bench.replies(0), [(0, Said::Declined(7))]);
    // The bank goes to client 0, idles, and is asked for again before its
    // DELBA was sent.
    bench.end(1);
    let _ = bench.offer(client(0), asks(8, 0, 8, 1));
    bench.at += 1024;
    assert_eq!(bench.tick(), [0]);
    let _ = bench.offer(client(0), asks(9, 0, 8, 0));
    assert_eq!(bench.replies(0), [(0, Said::Accepted(9))]);
}

/// The peer's DELBA ends the agreement; an acceptance not sent yet goes with
/// it, and a decline does not.
#[test]
fn a_peers_delba_ends_its_agreement_and_an_unsent_acceptance() {
    let mut bench = Bench::<2, 8, 8>::new();
    let _ = bench.offer(client(0), asks(5, 0, 8, 0));
    assert_eq!(
        bench.offer(client(1), delba(0, Originator)),
        RxReplyOwed::Nothing
    );
    let _ = bench.offer(client(0), delba(1, Originator));
    let _ = bench.offer(client(0), delba(0, Recipient));
    assert!(bench.store.orders(lane(0, 0)), "none was its agreement's");
    assert_eq!(
        bench.offer(client(0), delba(0, Originator)),
        RxReplyOwed::Nothing
    );
    assert_eq!(bench.port.0, [add(0, 0, 0, 8), Call::Remove(0, 0)]);
    assert_eq!(bench.replies(0), []);
    bench.agreed(0, 0);
    let _ = bench.offer(client(0), asks(5, 0, 4, 0));
    let _ = bench.offer(client(0), delba(0, Originator));
    assert_eq!(bench.replies(0), [(0, Said::Declined(5))]);
    assert!(bench.store.is_free());
}

/// A peer has its share of the banks, and one it asks for anew is the one it
/// had: the others' are left.
#[test]
fn one_peer_takes_no_more_than_its_share() {
    let mut bench = Bench::<4, 16, 8>::shared(BankShare::new(2));
    for tid in 0..3 {
        let _ = bench.offer(client(0), asks(5, tid, 8, 0));
    }
    assert_eq!(
        bench.replies(0),
        [
            (0, Said::Accepted(5)),
            (1, Said::Accepted(5)),
            (2, Said::Declined(5))
        ]
    );
    bench.agreed(1, 2);
    let _ = bench.offer(client(0), asks(6, 1, 8, 0));
    assert_eq!(bench.replies(0), [(1, Said::Accepted(6))], "its own anew");
    let mut none = Bench::<4, 16, 8>::shared(BankShare::new(0));
    let _ = none.offer(client(0), asks(5, 0, 8, 0));
    assert_eq!(none.replies(0), [(0, Said::Declined(5))]);
}

/// Whatever is asked in whatever order: a TID 0 is declined for want of a bank alone, another TID has one a peer and
/// leaves the banks that are kept.
#[test]
fn best_effort_has_an_agreement_whoever_asked_first() {
    const KEPT: usize = 2;
    const TIDS: [u8; 3] = [0, 6, 7];
    let asks_of = |at: usize| (u8::try_from(at / 3).unwrap(), TIDS[at % 3]);
    let mut declined = [0; 2];
    for order in 0..9_usize.pow(4) {
        let mut bench = Bench::<4, 16, 8>::shared(BankShare::best_effort_first(2));
        let mut has: Vec<(u8, u8)> = Vec::new();
        for turn in 0..4 {
            let (of, tid) = asks_of(order / 9_usize.pow(turn) % 9);
            let _ = bench.offer(client(of), asks(5, tid, 8, 0));
            let free = 4 - has.len();
            let runs = has.contains(&(of, tid));
            let may = runs
                || if tid == 0 {
                    free > 0
                } else {
                    free > KEPT && !has.iter().any(|(whose, other)| *whose == of && *other != 0)
                };
            let said = if may {
                Said::Accepted(5)
            } else {
                declined[usize::from(tid == 0)] += 1;
                Said::Declined(5)
            };
            let answer = bench.replies(of);
            assert!(
                answer.contains(&(tid, said)),
                "{order}: {has:?}, {of} {tid}: {answer:?}"
            );
            if may && !runs {
                has.push((of, tid));
            }
        }
    }
    assert!(declined[0] > 0, "another TID was declined somewhere");
    assert_eq!(
        declined[1], 0,
        "three peers have a TID 0 each of four banks"
    );
}

/// A frame retained in the last place makes the oldest hole give way,
/// whoever has it: what waited behind it goes, and the newcomer stays.
#[test]
fn at_the_last_place_the_oldest_hole_gives_way() {
    let mut bench = Bench::<4, 16, 8>::new();
    for of in 0..3 {
        bench.agreed(of, 0);
    }
    for (of, numbers) in [(1, [101, 102, 104]), (0, [101, 102, 103])] {
        for number in numbers {
            bench.at += 1;
            assert_eq!(bench.receive(of, 0, number, Free), Went::Retained);
        }
    }
    bench.at += 1;
    assert_eq!(bench.receive(2, 0, 105, Full), Went::Retained);
    assert_eq!(bench.ready(), [(1, 101), (1, 102)], "to the next hole");
    // Client 1's next hole is younger than client 0's.
    bench.at += 1;
    assert_eq!(bench.receive(2, 0, 106, Full), Went::Retained);
    assert_eq!(bench.ready(), [(0, 101), (0, 102), (0, 103)]);
    // Client 1's window came to its next hole as client 2's opened: of two
    // of one age the first bank's gives way.
    assert_eq!(bench.receive(2, 0, 107, Full), Went::Retained);
    assert_eq!(bench.ready(), [(1, 104)]);
    assert_eq!(bench.receive(2, 0, 110, Full), Went::Retained);
    assert_eq!(bench.ready(), [(2, 105), (2, 106), (2, 107)]);
    assert!(bench.events.0.contains(&RxBlockAckEvent::Reordered {
        lane: lane(1, 0),
        cause: ReorderCause::LastPlace,
        held: 0,
        released: 2,
        missing: 1,
    }));
    // Nothing given up is lost: the windows went on.
    assert_eq!(bench.receive(0, 0, 100, Free), Went::Back);
    assert_eq!(bench.receive(0, 0, 104, Free), Went::Delivered);
}

/// The newcomer's own hole may be the oldest: it goes in its order among
/// what waited, before or behind it.
#[test]
fn a_newcomer_in_the_last_place_goes_in_its_order() {
    for (waits, comes, goes) in [
        (103, 101, std::vec![101]),
        (101, 103, std::vec![101]),
        (102, 101, std::vec![101, 102]),
        (101, 102, std::vec![101, 102]),
    ] {
        let mut bench = Bench::<1, 8, 8>::new();
        bench.agreed(0, 0);
        assert_eq!(bench.receive(0, 0, waits, Free), Went::Retained);
        assert_eq!(bench.receive(0, 0, comes, Full), Went::Retained);
        let goes: Vec<_> = goes.into_iter().map(|number| (0, number)).collect();
        assert_eq!(bench.ready(), goes, "{comes} behind {waits}");
    }
}

/// In the last place what needs no wait makes none give way: the frame in
/// order, the one that closes a hole, the one that moves the window, and a
/// duplicate.
#[test]
fn only_what_waits_makes_a_hole_give_way() {
    let mut bench = Bench::<2, 16, 8>::new();
    bench.agreed(0, 0);
    bench.agreed(1, 0);
    assert_eq!(bench.receive(1, 0, 105, Free), Went::Retained);
    assert_eq!(bench.receive(0, 0, 100, Full), Went::Delivered);
    assert_eq!(bench.receive(0, 0, 102, Free), Went::Retained);
    assert_eq!(bench.receive(0, 0, 102, Full), Went::Back);
    assert_eq!(bench.receive(0, 0, 101, Full), Went::Retained);
    assert_eq!(bench.ready(), [(0, 101), (0, 102)]);
    assert_eq!(bench.receive(0, 0, 104, Free), Went::Retained);
    assert_eq!(bench.receive(0, 0, 120, Full), Went::Retained);
    assert_eq!(bench.ready(), [(0, 104)]);
    assert_eq!(bench.store.retained().get(), 2, "client 1's 105 and 120");
}

/// Every cell holds a frame: the one in order goes out all the same, since it takes none, and
/// one that has to wait goes back.
#[test]
fn a_frame_in_order_needs_no_cell() {
    let mut bench = Bench::<2, 4, 4>::new();
    for of in [0, 1] {
        let _ = bench.offer(client(of), asks(4, 0, 0, 0));
    }
    for (of, number) in [(1, 101), (1, 102), (1, 103), (0, 102)] {
        assert_eq!(bench.receive(of, 0, number, Free), Went::Retained);
    }
    assert_eq!(bench.store.retained().get(), 4);
    assert_eq!(bench.receive(0, 0, 100, Free), Went::Delivered);
    assert_eq!(bench.receive(0, 0, 103, Free), Went::Back);
    assert!(matches!(
        bench.events.0.last(),
        Some(RxBlockAckEvent::Reordered {
            cause: ReorderCause::Full,
            ..
        })
    ));
}

/// More is released at once than any window holds, and all of it leaves in
/// its order: the holes of three agreements time out in one tick.
#[test]
fn what_several_agreements_release_at_once_is_whole_and_in_order() {
    let mut bench = Bench::<3, 32, 8>::new();
    let mut whole = Vec::new();
    for of in 0..3 {
        bench.agreed(of, 0);
        for number in 101..108 {
            assert_eq!(bench.receive(of, 0, number, Free), Went::Retained);
            whole.push((of, number));
        }
    }
    bench.at += GAP.get().as_micros();
    assert_eq!(bench.tick(), [], "a gap owes nothing");
    assert_eq!(bench.ready(), whole);
}

/// One client's window as the rule says it, by sets: what a search compares
/// the store with.
#[derive(Clone, Debug)]
struct Window {
    next: u16,
    held: std::collections::BTreeSet<u16>,
    /// Since when it waits, while it holds something.
    since: Option<u64>,
}

impl Window {
    fn new() -> Self {
        Self {
            next: 100,
            held: std::collections::BTreeSet::new(),
            since: None,
        }
    }

    /// What is in order goes at `now`: the window begins further on, and a hole that is open
    /// there waits from now.
    fn run(&mut self, now: u64) -> Vec<u16> {
        let mut goes = Vec::new();
        while self.held.remove(&self.next) {
            goes.push(self.next);
            self.next += 1;
        }
        if self.held.is_empty() {
            self.since = None;
        } else if !goes.is_empty() {
            self.since = Some(now);
        } else {
            // The window stays, and so does its hole's time.
        }
        goes
    }

    /// The hole is given up at `now`.
    fn give_up(&mut self, now: u64) -> Vec<u16> {
        self.next = *self.held.first().unwrap();
        self.run(now)
    }
}

/// A step of the search.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Step {
    Arrives(u8, u16),
    /// The first gap runs out.
    Gap,
    /// Client 0's link ends.
    Ends,
}

/// Every order of two clients' frames, a gap and a link's end, over a pool
/// of four places whose last is left free: the store lets go of what the
/// rule says, as it says it, and at every step's end a place is free.
#[test]
fn every_order_of_two_clients_frames_follows_the_rule() {
    const STEPS: [Step; 8] = [
        Step::Arrives(0, 101),
        Step::Arrives(0, 102),
        Step::Arrives(0, 104),
        Step::Arrives(1, 101),
        Step::Arrives(1, 103),
        Step::Arrives(1, 100),
        Step::Gap,
        Step::Ends,
    ];
    const PLACES: usize = 4;
    let (mut paths, mut gave_way) = (0, 0);
    let mut stack = std::vec![Vec::<Step>::new()];
    while let Some(path) = stack.pop() {
        if path.len() < STEPS.len() {
            for step in STEPS.iter().filter(|step| !path.contains(step)) {
                let mut longer = path.clone();
                longer.push(*step);
                stack.push(longer);
            }
            continue;
        }
        paths += 1;
        let mut bench = Bench::<2, 8, 8>::new();
        let mut said = [Some(Window::new()), Some(Window::new())];
        bench.agreed(0, 0);
        bench.agreed(1, 0);
        for step in &path {
            bench.at += 1;
            let mut goes = Vec::new();
            match *step {
                Step::Arrives(of, number) => {
                    let held: usize = said.iter().flatten().map(|lane| lane.held.len()).sum();
                    let room = if held + 1 < PLACES { Free } else { Full };
                    let went = bench.receive(of, 0, number, room);
                    let Some(lane) = &mut said[usize::from(of)] else {
                        assert_eq!(went, Went::Delivered, "{path:?}");
                        continue;
                    };
                    if number < lane.next {
                        assert_eq!(went, Went::Back, "{path:?}");
                        continue;
                    }
                    lane.held.insert(number);
                    lane.since = lane.since.or(Some(bench.at));
                    goes.extend(lane.run(bench.at).into_iter().map(|number| (of, number)));
                    if went == Went::Delivered {
                        assert_eq!(goes, [(of, number)], "{path:?}");
                        continue;
                    }
                    assert_eq!(went, Went::Retained, "{path:?}");
                    if room == Full && goes.is_empty() {
                        gave_way += 1;
                        let oldest = (0..2_u8)
                            .filter(|of| {
                                said[usize::from(*of)]
                                    .as_ref()
                                    .is_some_and(|lane| lane.since.is_some())
                            })
                            .min_by_key(|of| said[usize::from(*of)].as_ref().unwrap().since)
                            .unwrap();
                        let lane = said[usize::from(oldest)].as_mut().unwrap();
                        let way = lane.give_up(bench.at);
                        goes.extend(way.into_iter().map(|number| (oldest, number)));
                    }
                }
                Step::Gap => {
                    let Some(at) = bench.store.deadline() else {
                        continue;
                    };
                    bench.at = at.as_micros();
                    assert_eq!(bench.tick(), [], "{path:?}");
                    for (of, lane) in (0_u8..).zip(&mut said) {
                        if let Some(lane) = lane
                            && lane
                                .since
                                .is_some_and(|since| since + GAP.get().as_micros() <= bench.at)
                        {
                            let way = lane.give_up(bench.at);
                            goes.extend(way.into_iter().map(|number| (of, number)));
                        }
                    }
                }
                Step::Ends => {
                    bench.end(0);
                    let held = said[0].take().unwrap().held;
                    goes.extend(held.into_iter().map(|number| (0, number)));
                }
            }
            assert_eq!(bench.ready(), goes, "{path:?} at {step:?}");
            let held: usize = said.iter().flatten().map(|lane| lane.held.len()).sum();
            assert_eq!(bench.store.retained().get(), held, "{path:?}");
            assert!(held < PLACES, "{path:?}: no place is free");
        }
    }
    assert_eq!(paths, 40_320);
    assert!(
        gave_way > 1_000,
        "the last place was reached {gave_way} times"
    );
}

/// With every cell taken a frame goes back, and nothing else moves.
#[test]
fn a_frame_without_a_cell_goes_back() {
    let mut bench = Bench::<2, 4, 4>::new();
    bench.agreed(0, 0);
    bench.agreed(1, 0);
    for (of, number) in [(0, 101), (0, 102), (1, 101), (1, 102)] {
        assert_eq!(bench.receive(of, 0, number, Free), Went::Retained);
    }
    assert_eq!(bench.receive(0, 0, 103, Free), Went::Back);
    assert_eq!(bench.ready(), []);
    assert_eq!(bench.store.retained().get(), 4);
}

/// The storage's reunion takes every slot back: a running agreement is
/// ended through the port first, and the frames it retained come with them.
#[test]
fn the_reunion_ends_each_running_agreement_and_takes_every_slot() {
    let mut bench = Bench::<2, 8, 8>::new();
    bench.agreed(0, 0);
    assert_eq!(bench.receive(0, 0, 101, Free), Went::Retained);
    assert!(!bench.store.is_free(), "an agreement runs");
    let (slots, frames) = bench.store.into_slots(&mut bench.port);
    assert_eq!(slots.map(|slot| slot.at().number()), [0, 1]);
    let frames: Vec<_> = frames.into_iter().flatten().collect();
    assert_eq!(frames, [Frame { of: 0, number: 101 }]);
    assert_eq!(bench.port.0, [add(0, 0, 0, 8), Call::Remove(0, 0)]);
}

/// At the radio's stop every bank rests free in place: a running agreement
/// ends with the radio, nothing is written through the port, nothing is
/// owed, and the storage takes a new agreement after.
#[test]
fn the_rest_frees_every_bank_in_place_without_a_write() {
    let mut bench = Bench::<2, 8, 8>::new();
    bench.agreed(0, 0);
    let _ = bench.offer(client(0), asks(6, 9, 8, 0));
    assert_eq!(bench.receive(0, 0, 101, Free), Went::Retained);
    // The data's stop took them first.
    assert_eq!(bench.store.held().count(), 1);
    let (_, stopped, _) = oer_protocols_ieee80211_contracts_lower_mac::life::forge::<'static>();
    bench.store.rest(&stopped);
    assert!(bench.store.is_free(), "every bank rests free");
    assert_eq!(bench.port.0, [add(0, 0, 0, 8)], "no write at rest");
    assert_eq!(bench.replies(0), []);
    bench.agreed(0, 0);
    assert_eq!(bench.port.0[1..], [add(0, 0, 0, 8)], "as the first");
}

#[test]
fn a_window_is_refused_exactly_at_its_bounds() {
    let capability = "the receive window is 1 to the capabilities' rx_block_ack_max_window";
    let frames = "the retained frames hold a whole window: WINDOW <= FRAMES";
    let cells = "a byte numbers the cells of the frames: FRAMES <= 256";
    let window_refusal =
        |window, frames, most| window_refusal(window, frames, BlockAckWindow::new(most));
    assert_eq!(window_refusal(16, 16, 64), None);
    assert_eq!(window_refusal(64, 64, 64), None);
    assert_eq!(window_refusal(1, 1, 1), None);
    assert_eq!(window_refusal(16, 32, 64), None);
    assert_eq!(window_refusal(0, 16, 64), Some(capability));
    assert_eq!(window_refusal(65, 65, 64), Some(capability));
    assert_eq!(window_refusal(16, 15, 64), Some(frames));
    assert_eq!(window_refusal(16, 256, 64), None);
    assert_eq!(window_refusal(16, 257, 64), Some(cells));
    // A port that runs no agreement.
    assert_eq!(window_refusal(1, 16, 0), Some(capability));
}

/// A TID the port acknowledges no agreement of is declined, the one below it
/// taken, and nothing is written of the first.
#[test]
fn a_tid_past_the_ports_is_declined() {
    let mut bench = Bench::<2, 8, 8>::new();
    let _ = bench.offer(client(0), asks(5, 8, 8, 0));
    assert_eq!(bench.replies(0), [(8, Said::Declined(5))]);
    assert_eq!(bench.port.0, []);
    let _ = bench.offer(client(0), asks(6, 7, 8, 0));
    assert_eq!(bench.replies(0), [(7, Said::Accepted(6))]);
}

/// A window that a stranger's request moved ahead goes back to its client's
/// first frame, in the hardware too: the agreement ends and begins at that
/// frame, what was held is released before it, and the client's next frames
/// are in order. Another client's agreement stays.
#[test]
fn a_wrong_window_begins_anew_at_its_peers_newest_frame() {
    const NEWEST: (Age, Carried) = (Age::Newest, Carried::Aggregate);
    let mut bench = Bench::<2, 16, 8>::new();
    bench.agreed(0, 0);
    bench.agreed(1, 0);
    let at = now(bench.at);
    bench
        .store
        .block_ack_request(at, lane(0, 0), seq(2000), &mut bench.events);
    // Sent under the wrong window: it waits behind a hole.
    assert_eq!(bench.receive(0, 0, 2002, Free), Went::Retained);
    bench.port.0.clear();
    bench.events.0.clear();
    assert_eq!(bench.arrive(0, 0, 101, Free, NEWEST), Went::Retained);
    assert_eq!(
        bench.port.0,
        [Call::Remove(0, 0), added_at(0, 0, 0, 8, 101)],
        "the port's window goes with it"
    );
    assert_eq!(bench.ready(), [(0, 2002), (0, 101)]);
    let restarted = RxBlockAckEvent::Restarted {
        lane: lane(0, 0),
        start: seq(101),
    };
    assert_eq!(bench.events.0.first(), Some(&restarted));
    assert_eq!(bench.arrive(0, 0, 102, Free, NEWEST), Went::Delivered);
    assert_eq!(bench.receive(1, 0, 100, Free), Went::Delivered);
    assert_eq!(bench.port.0.len(), 2, "nothing more is written");
    // Its peer's request again is the same agreement's.
    let _ = bench.offer(client(0), asks(5, 0, 0, 0));
    assert_eq!(bench.replies(0), [(0, Said::Accepted(5))]);
    assert_eq!(bench.port.0.len(), 2);
}

/// Without a packet number an old frame is told from a new one by nothing:
/// once an aggregate came, one behind the window goes back.
#[test]
fn an_unnumbered_frame_behind_a_window_in_use_goes_back() {
    let mut bench = Bench::<1, 8, 8>::new();
    bench.agreed(0, 0);
    assert_eq!(bench.receive(0, 0, 100, Free), Went::Delivered);
    bench.port.0.clear();
    assert_eq!(bench.receive(0, 0, 99, Free), Went::Back);
    assert_eq!(bench.port.0, []);
}
