//! What a station's controller gives its engine: each command's one end, whatever ends it, and what
//! a frame of the controller's does among those of the data and of the engine.

use super::receive::{addba, meta, on_open, on_protected, protecting, protecting_over_qos};
use super::*;
use crate::plane::DataLink;
use core::num::NonZeroU8;
use oer_protocols_ieee80211_contracts_lower_mac::{
    FrameRoom, InterfaceProtection, ManagementTxPlan, SoundingReport, StationHe, StationReceive,
};
use oer_protocols_ieee80211_core_upper_mac::block_ack::{Agreed, AgreementAsk, Idleness};
use oer_protocols_ieee80211_wire::block_ack::frame::{AmsduSupport, BlockAckWindow};
use oer_protocols_ieee80211_wire::ccmp::{CcmpPacketNumber, GroupKeyId};
use oer_protocols_ieee80211_wire::frame::FrameProtection;
use oer_protocols_ieee80211_wire::management::DialogToken;
use oer_protocols_ieee80211_wire::tsf::NonZeroTimeUnits;
use std::vec;

pub(super) const UP0: WmmUserPriority = WmmUserPriority::UP0;
const UP6: WmmUserPriority = WmmUserPriority::UP6;
pub(super) const VOICE: WmmAccessCategory = WmmAccessCategory::Voice;

pub(super) type Station<'r, 'id> = StationEngine<'r, 'id, 8>;
pub(super) type Beside<'id> = Around<'id, StationModel>;

/// Of a frame that waits long.
const LONG: Duration = Duration::from_secs(1);

pub(super) fn order(class: FrameClass, sealed: FrameProtection) -> FrameOrder {
    FrameOrder {
        class,
        sealed,
        plan: ManagementTxPlan::new(LegacyRate::Ofdm6M, NonZeroU8::new(2).unwrap()),
        until: Instant::from_micros(1).saturating_add(LONG),
        goes: FrameGoes::Home,
    }
}

/// The MPDU of `class` with nothing behind its headers but the octet `tag`, thrice.
fn mpdu(class: FrameClass, sealed: FrameProtection, tag: u8) -> Vec<u8> {
    let (control, header) = match class {
        FrameClass::Probe => (0x40, 24),
        FrameClass::Management => (0xc0, 24),
        FrameClass::Eapol(_, PeerQos::Qos) => (0x88, 26),
        FrameClass::Eapol(_, PeerQos::NonQos) => (0x08, 24),
    };
    let sealed = sealed == FrameProtection::Protected;
    let mut mpdu = vec![0; header + if sealed { 8 } else { 0 }];
    mpdu[0] = control;
    mpdu[1] = if sealed { 0x40 } else { 0 };
    mpdu[4..10].copy_from_slice(&ACCESS_POINT_ADDRESS);
    mpdu.extend([tag; 3]);
    mpdu
}

/// Give the frame `tag` as `order` says, in `block`: what the engine left to do.
pub(super) fn give<'id>(
    engine: &mut Station<'_, 'id>,
    around: &mut Beside<'id>,
    block: ModelBlock,
    order: FrameOrder,
    tag: u8,
) -> Rest {
    let bytes = mpdu(order.class, order.sealed, tag);
    let Ok(frame) = GivenFrame::encode(block, order, |octets| {
        let frame = &mut octets[..bytes.len()];
        frame.copy_from_slice(&bytes);
        Some(frame)
    }) else {
        panic!("the frame fits its block");
    };
    engine.command(
        StationCommand::Frame(tickets().frame, frame),
        &mut around.turn(),
    )
}

/// The tickets of a lane that is the test's.
pub(super) fn tickets() -> StationTickets<()> {
    StationTickets::of([(); STATION_COMMANDS])
}

/// What the commands came to, in their order, and the block that came home.
pub(super) fn ends<'id>(
    engine: &mut Station<'_, 'id>,
    around: &mut Beside<'id>,
) -> (Vec<End>, Option<ModelBlock>) {
    let (mut ends, mut home) = (Vec::new(), None);
    while engine.follows(&mut around.turn()) == Rest::Round {
        let _ = engine.round(&mut around.turn());
    }
    while let Some(end) = engine.ended(&mut around.port) {
        ends.push(match end {
            StationEnd::Frame(_, end, block, _) => {
                home = Some(block);
                End::Frame(end)
            }
            StationEnd::Asked(_, end) => End::Asked(end),
            StationEnd::Agreed(_) => End::Agreed,
            StationEnd::Watched(_, what) => End::Watched(what),
            StationEnd::Linked(_, done, _) => End::Linked(done),
            StationEnd::Unlinked(_) => End::Unlinked,
            StationEnd::Released(_, done) => End::Released(done),
            StationEnd::Rested(_, done) => End::Rested(done),
            StationEnd::Receives(_, done) => End::Receives(done),
            StationEnd::He(_, done) => End::He(done),
            StationEnd::Power(_, done) => End::Power(done),
            StationEnd::Quiet(_, done) => End::Quiet(done),
            StationEnd::Is(_, end) => End::Is(end),
            StationEnd::Idle(_) => End::Idle,
            StationEnd::Stopped(_) => End::Stopped,
        });
    }
    (ends, home)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum End {
    Frame(FrameEnd),
    Asked(FrameEnd),
    Agreed,
    Watched(Watched),
    Linked(Done),
    Unlinked,
    Released(Done),
    Rested(Done),
    Receives(Done),
    He(Done),
    Power(Done),
    Quiet(Done),
    Is(FrameEnd),
    Idle,
    Stopped,
}

pub(super) fn answers<'id>(
    engine: &mut Station<'_, 'id>,
    around: &mut Beside<'id>,
    category: WmmAccessCategory,
    air: Air,
) {
    around.port.set_air(category, air);
    let _ = engine.transmitted(&mut around.turn());
    around.port.set_air(category, Air::Hold);
}

/// The Sequence Number of an MPDU, and its last octet.
fn numbered(mpdu: &[u8]) -> (u16, u8) {
    let control = u16::from_le_bytes([mpdu[22], mpdu[23]]);
    (control >> 4, *mpdu.last().unwrap())
}

/// Every frame that went.
pub(super) fn sent(around: &Beside<'_>) -> Vec<Vec<u8>> {
    let chains = around.port.published().iter();
    chains.flat_map(|went| went.frames.clone()).collect()
}

fn shut<'id>(engine: &mut Station<'_, 'id>, around: &mut Beside<'id>) {
    let mut data = station_flowing(&mut *engine);
    let _ = close_gate!(data, around);
}

const OPEN: FrameProtection = FrameProtection::Unprotected;
const SEALED: FrameProtection = FrameProtection::Protected;

/// A frame goes as often as its own plan says and at its rate, marked from the second time on, and
/// its end brings a block for the next. The station's frames take one row of numbers, with a link
/// and without.
#[test]
fn a_frame_ends_once_and_brings_a_block() {
    on_open(|engine, mut around| {
        let block = around.port.lend_block().unwrap();
        let _ = give(
            engine,
            &mut around,
            block,
            order(FrameClass::Management, OPEN),
            1,
        );
        assert!(ends(engine, &mut around).0.is_empty(), "it is on the air");
        answers(engine, &mut around, VOICE, Air::NoAck);
        assert!(ends(engine, &mut around).0.is_empty(), "it goes again");
        answers(engine, &mut around, VOICE, Air::NoAck);
        let (came, block) = ends(engine, &mut around);
        assert_eq!(came, [End::Frame(FrameEnd::NotAcknowledged)]);
        let went = sent(&around);
        assert_eq!(went.len(), 2);
        assert_eq!([went[0][1] & 8, went[1][1] & 8], [0, 8]);
        linked(&mut *engine, |_| {});
        let mut data = station_flowing(&mut *engine);
        let PeerPlace::Linked(peer) = data.access_point() else {
            panic!("the access point is linked");
        };
        let _ = peer.unlink(&mut around.turn());
        let _ = give(
            engine,
            &mut around,
            block.unwrap(),
            order(FrameClass::Management, OPEN),
            2,
        );
        answers(engine, &mut around, VOICE, Air::Ack);
        assert_eq!(
            ends(engine, &mut around).0,
            [End::Frame(FrameEnd::Delivered)]
        );
        let numbers: Vec<_> = sent(&around).iter().map(|mpdu| numbered(mpdu)).collect();
        assert_eq!(numbers, [(0, 1), (0, 1), (1, 2)]);
    });
}

/// Nobody acknowledges a Probe Request to everybody: it is delivered as it went.
#[test]
fn a_probe_goes_once_and_asks_for_no_answer() {
    on_open(|engine, mut around| {
        let block = around.port.lend_block().unwrap();
        let _ = give(
            engine,
            &mut around,
            block,
            order(FrameClass::Probe, OPEN),
            1,
        );
        answers(engine, &mut around, VOICE, Air::NoAck);
        assert_eq!(
            ends(engine, &mut around).0,
            [End::Frame(FrameEnd::Delivered)]
        );
        assert_eq!(sent(&around).len(), 1);
    });
}

/// A frame ends by its own time behind a shut gate, and the engine names that time. Its buffer is
/// free again.
#[test]
fn a_frame_that_waits_ends_by_its_time() {
    on_open(|engine, mut around| {
        shut(engine, &mut around);
        let block = around.port.lend_block().unwrap();
        let free = around.port.buffers_free().get();
        let order = order(FrameClass::Management, OPEN);
        let _ = give(engine, &mut around, block, order, 1);
        assert_eq!(engine.deadline(), Some(order.until));
        assert!(ends(engine, &mut around).0.is_empty());
        around.micros = order.until.as_micros();
        let _ = engine.due(&mut around.turn());
        assert_eq!(engine.deadline(), None);
        let (came, block) = ends(engine, &mut around);
        assert_eq!(came, [End::Frame(FrameEnd::NotSent(Unsent::Over))]);
        assert!(block.is_some());
        assert_eq!(around.port.buffers_free().get(), free);
        assert!(sent(&around).is_empty());
    });
}

/// A frame that a closing gate takes back lies in its list, goes again behind the opening with both
/// its attempts, and one whose time is over by then ends.
#[test]
fn a_frame_taken_back_by_a_closing_gate_goes_again_in_its_time() {
    for late in [false, true] {
        on_open(|engine, mut around| {
            let block = around.port.lend_block().unwrap();
            let order = order(FrameClass::Management, OPEN);
            around.port.set_air(VOICE, Air::Waits);
            let _ = give(engine, &mut around, block, order, 1);
            shut(engine, &mut around);
            if late {
                around.micros = order.until.as_micros();
            }
            let _ = engine.transmitted(&mut around.turn());
            assert_eq!(engine.gate.is(), GateIs::Shut);
            if late {
                let _ = engine.due(&mut around.turn());
                let over = FrameEnd::NotSent(Unsent::Over);
                assert_eq!(ends(engine, &mut around).0, [End::Frame(over)]);
                assert_eq!(sent(&around).len(), 1);
                return;
            }
            assert!(ends(engine, &mut around).0.is_empty(), "it waits");
            around.port.set_air(VOICE, Air::Hold);
            let _ = open_gate!(station_flowing(&mut *engine), around);
            let _ = engine.round(&mut around.turn());
            answers(engine, &mut around, VOICE, Air::NoAck);
            assert!(ends(engine, &mut around).0.is_empty(), "one attempt spent");
            answers(engine, &mut around, VOICE, Air::NoAck);
            let unheard = [End::Frame(FrameEnd::NotAcknowledged)];
            assert_eq!(ends(engine, &mut around).0, unheard);
            let went = sent(&around);
            let marks: Vec<_> = went.iter().map(|mpdu| mpdu[1] & 8).collect();
            assert_eq!(marks, [0, 0, 8]);
        });
    }
}

/// Somebody waits for the air, so that the radio is not to sleep: a frame of the controller's from its command to its end, a
/// reply of the engine's own, and what the network has for the access point, over a shut gate as over an open one. Behind
/// the last of them nobody does.
#[test]
fn the_air_is_waited_for_until_the_last_frame_ends() {
    on_open(|engine, mut around| {
        linked(&mut *engine, |_| {});
        assert_eq!(engine.waits(&around.port), WhoWaits::Nobody);
        let four = RetryStage {
            rate: SINGLE,
            transmissions: NonZeroU8::new(4).unwrap(),
        };
        plans(engine, RetryPlan::new(four));
        let block = around.port.lend_block().unwrap();
        let order = order(FrameClass::Management, OPEN);
        let _ = give(engine, &mut around, block, order, 1);
        assert_eq!(engine.waits(&around.port), WhoWaits::Somebody);
        answers(engine, &mut around, VOICE, Air::Ack);
        let (came, block) = ends(engine, &mut around);
        assert_eq!(came, [End::Frame(FrameEnd::Delivered)]);
        assert_eq!(engine.waits(&around.port), WhoWaits::Nobody);

        shut(engine, &mut around);
        let _ = engine.transmitted(&mut around.turn());
        assert_eq!(engine.gate.is(), GateIs::Shut);
        let _ = give(engine, &mut around, block.unwrap(), order, 2);
        assert_eq!(engine.waits(&around.port), WhoWaits::Somebody);
        let _ = open_gate!(station_flowing(&mut *engine), around);
        let _ = engine.round(&mut around.turn());
        answers(engine, &mut around, VOICE, Air::Ack);
        assert_eq!(ends(engine, &mut around).0, came);
        assert_eq!(engine.waits(&around.port), WhoWaits::Nobody);

        shut(engine, &mut around);
        let _ = engine.transmitted(&mut around.turn());
        around
            .port
            .set_air(WmmAccessCategory::BestEffort, Air::Hold);
        around.net.offer(1, UP0, ACCESS_POINT_ADDRESS);
        let _ = engine.offered(&mut around.turn());
        assert_eq!(engine.waits(&around.port), WhoWaits::Somebody);
        let _ = open_gate!(station_flowing(&mut *engine), around);
        let _ = engine.round(&mut around.turn());
        assert_eq!(around.port.published().len(), 3, "it is on the air");
        // The gate waits for it, and it goes again as it missed.
        shut(engine, &mut around);
        answers(
            engine,
            &mut around,
            WmmAccessCategory::BestEffort,
            Air::NoAck,
        );
        assert_eq!(engine.gate.is(), GateIs::Shut);
        assert_eq!(engine.waits(&around.port), WhoWaits::Somebody);
        let _ = open_gate!(station_flowing(&mut *engine), around);
        let _ = engine.round(&mut around.turn());
        answers(engine, &mut around, WmmAccessCategory::BestEffort, Air::Ack);
        assert_eq!(engine.waits(&around.port), WhoWaits::Nobody);
    });
}

/// A frame ends by its time behind a reply of the engine's that waits in the same list: the reply
/// gives way, and is owed still.
#[test]
fn a_frame_behind_a_reply_ends_by_its_time() {
    on_open(|engine, mut around| {
        shut(engine, &mut around);
        around.port.land(&addba(0), meta());
        let _ = engine.received(&mut around.turn());
        let _ = engine.round(&mut around.turn());
        let block = around.port.lend_block().unwrap();
        let mut first = order(FrameClass::Management, OPEN);
        first.until = Instant::from_micros(around.micros + 100);
        let _ = give(engine, &mut around, block, first, 1);
        assert_eq!(engine.deadline(), Some(first.until));
        around.micros = first.until.as_micros();
        let _ = engine.due(&mut around.turn());
        let came = ends(engine, &mut around).0;
        assert_eq!(came, [End::Frame(FrameEnd::NotSent(Unsent::Over))]);
        assert_eq!(engine.deadline(), None);
        assert!(sent(&around).is_empty());
        let _ = open_gate!(station_flowing(&mut *engine), around);
        let went: Vec<_> = sent(&around)
            .iter()
            .map(|mpdu| mpdu[24..26].to_vec())
            .collect();
        assert_eq!(went, [[3, 1]], "the reply");
    });
}

/// The commands of a station whose data does not flow end at once, and so does a frame that needs
/// a key or a link that there is none of.
#[test]
fn a_frame_that_cannot_go_ends_as_it_is_taken() {
    on_open(|engine, mut around| {
        let not = |why| End::Frame(FrameEnd::NotSent(why));
        let block = around.port.lend_block().unwrap();
        let sealed = order(FrameClass::Management, SEALED);
        let _ = give(engine, &mut around, block, sealed, 1);
        assert_eq!(ends(engine, &mut around).0, [not(Unsent::NoKey)]);
        let mut data = station_flowing(&mut *engine);
        let PeerPlace::Linked(peer) = data.access_point() else {
            panic!("the access point is linked");
        };
        let _ = peer.unlink(&mut around.turn());
        let eapol = FrameClass::Eapol(UP6, PeerQos::Qos);
        let block = around.port.lend_block().unwrap();
        let _ = give(engine, &mut around, block, order(eapol, OPEN), 1);
        assert_eq!(ends(engine, &mut around).0, [not(Unsent::NoLink)]);
        let _ = stop_data!(engine, &mut around.turn());
        let block = around.port.lend_block().unwrap();
        let _ = give(
            engine,
            &mut around,
            block,
            order(FrameClass::Management, OPEN),
            1,
        );
        let ask = requests(UP0);
        let _ = engine.command(ask, &mut around.turn());
        let nothing = StationCommand::Agreement(tickets().agreement, UP0, Agreed::Nothing);
        let _ = engine.command(nothing, &mut around.turn());
        assert_eq!(
            ends(engine, &mut around).0,
            [
                End::Agreed,
                End::Asked(FrameEnd::NotSent(Unsent::Stopped)),
                not(Unsent::Stopped)
            ]
        );
        assert!(sent(&around).is_empty());
    });
}

/// The link ends over a frame: one that waits is not sent, and one on the air is told as its chain
/// ended.
#[test]
fn the_links_end_ends_its_frames() {
    for waits in [true, false] {
        on_open(|engine, mut around| {
            if waits {
                shut(engine, &mut around);
            }
            let block = around.port.lend_block().unwrap();
            let _ = give(
                engine,
                &mut around,
                block,
                order(FrameClass::Management, OPEN),
                1,
            );
            let mut data = station_flowing(&mut *engine);
            let PeerPlace::Linked(peer) = data.access_point() else {
                panic!("the access point is linked");
            };
            let _ = peer.unlink(&mut around.turn());
            let came = ends(engine, &mut around).0;
            if waits {
                assert_eq!(came, [End::Frame(FrameEnd::NotSent(Unsent::Over))]);
                return;
            }
            assert!(came.is_empty(), "it is on the air");
            answers(engine, &mut around, VOICE, Air::Ack);
            assert_eq!(
                ends(engine, &mut around).0,
                [End::Frame(FrameEnd::Delivered)]
            );
        });
    }
}

/// The data stops over a frame that waits, and the radio over one on the air: each ends, the first
/// at once.
#[test]
fn a_stop_ends_a_frame() {
    on_open(|engine, mut around| {
        shut(engine, &mut around);
        let block = around.port.lend_block().unwrap();
        let _ = give(
            engine,
            &mut around,
            block,
            order(FrameClass::Management, OPEN),
            1,
        );
        let _ = stop_data!(engine, &mut around.turn());
        let came = ends(engine, &mut around).0;
        assert_eq!(came, [End::Frame(FrameEnd::NotSent(Unsent::Over))]);
    });
}

/// The controller's protected management frames and the engine's to one peer take one row of
/// packet numbers and go in it: their receiver has one counter for all.
#[test]
fn protected_management_goes_in_one_row_whoever_wrote_it() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<Station<'_, '_>>>::new();
        let (engine, mut around) = protecting(run, &mut slot);
        let _ = install_key(&mut *engine, &mut around, 1);
        let block = around.port.lend_block().unwrap();
        let _ = give(
            engine,
            &mut around,
            block,
            order(FrameClass::Management, SEALED),
            1,
        );
        let _ = engine.command(requests(UP0), &mut around.turn());
        answers(engine, &mut around, VOICE, Air::Ack);
        answers(engine, &mut around, VOICE, Air::Ack);
        let row: Vec<_> = sent(&around)
            .iter()
            .map(|mpdu| (mpdu[0], numbered(mpdu).0, mpdu[24]))
            .collect();
        assert_eq!(row, [(0xc0, 0, 1), (0xd0, 1, 2)]);
        assert_eq!(
            ends(engine, &mut around).0,
            [
                End::Asked(FrameEnd::Delivered),
                End::Frame(FrameEnd::Delivered)
            ]
        );
        assert!(around.port.counts().sealed_well());
    });
}

pub(super) fn ask(tid: WmmUserPriority) -> AgreementAsk {
    AgreementAsk {
        tid,
        dialog_token: DialogToken::new(7),
        window: BlockAckWindow::new(8).unwrap(),
        amsdu: AmsduSupport::NotSupported,
        timeout: oer_protocols_ieee80211_wire::block_ack::frame::BlockAckTimeout::NEVER,
    }
}

/// The access point is asked for an agreement of `tid`, which takes long to end.
pub(super) fn requests(tid: WmmUserPriority) -> StationCommand<(), ModelBlock, ModelCaps> {
    requests_until(tid, (10_000_000, 7))
}

/// The same, until this moment at the latest and so often at the most.
pub(super) fn requests_until(
    tid: WmmUserPriority,
    (until, attempts): (u64, u8),
) -> StationCommand<(), ModelBlock, ModelCaps> {
    StationCommand::Ask(
        tickets().ask,
        ask(tid),
        SaysHow {
            plan: ManagementTxPlan::new(LegacyRate::Ofdm6M, NonZeroU8::new(attempts).unwrap()),
            until: Instant::from_micros(until),
        },
    )
}

/// On a held link the engine's own frames rest, and the controller's go: neither a reply nor the
/// request for an agreement stands before what the controller says there, and each goes with the
/// release.
#[test]
fn a_frame_passes_what_rests_with_a_held_link() {
    for asks in [true, false] {
        on_open(|engine, mut around| {
            shut(engine, &mut around);
            if asks {
                let _ = engine.command(requests(UP0), &mut around.turn());
            } else {
                around.port.land(&addba(0), meta());
                let _ = engine.received(&mut around.turn());
            }
            let _ = engine.round(&mut around.turn());
            let voice = TxList::Own(
                VifRole::Station,
                crate::queues::OwnList::Home(TxContender::Category(VOICE)),
            );
            assert_eq!(around.port.queue(voice).laid.get(), 1);
            linked(&mut *engine, |peer| {
                let _ = peer.hold(&mut around.turn());
            });
            let block = around.port.lend_block().unwrap();
            let order = order(FrameClass::Management, OPEN);
            let _ = give(engine, &mut around, block, order, 1);
            let _ = open_gate!(station_flowing(&mut *engine), around);
            let _ = engine.round(&mut around.turn());
            let went: Vec<_> = sent(&around).iter().map(|mpdu| mpdu[0]).collect();
            assert_eq!(went, [0xc0]);
            answers(engine, &mut around, VOICE, Air::Ack);
            let (came, _) = ends(engine, &mut around);
            assert_eq!(came, [End::Frame(FrameEnd::Delivered)]);
            assert_eq!(sent(&around).len(), 1, "the link is held");
            linked(&mut *engine, |peer| {
                let _ = peer.release(&mut around.turn());
            });
            let _ = engine.round(&mut around.turn());
            let went: Vec<_> = sent(&around)[1..]
                .iter()
                .map(|mpdu| mpdu[24..26].to_vec())
                .collect();
            assert_eq!(went, [[3, if asks { 0 } else { 1 }]]);
        });
    }
}

/// The TID that an agreement is asked for rests from the asking: its request goes once the port
/// holds nothing of it and names the next number, and the granted window begins there.
#[test]
fn a_request_names_the_number_that_the_next_data_has() {
    on_open(|engine, mut around| {
        for id in 1..=2 {
            around.net.offer(id, UP0, DESTINATION);
        }
        let _ = engine.offered(&mut around.turn());
        let _ = engine.command(requests(UP0), &mut around.turn());
        around.net.offer(3, UP0, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        while !laid(&around).is_empty() {
            assert!(take_own(&mut around).is_empty(), "data of it lies here");
            answers(engine, &mut around, BEST_EFFORT, Air::Ack);
        }
        assert_eq!(around.net.offered(), [3], "the TID rests");
        let _ = engine.offered(&mut around.turn());
        assert_eq!(
            named_own(&take_own(&mut around)),
            [(ACCESS_POINT_ADDRESS, Own::Ask(0, 2))]
        );
        assert!(ends(engine, &mut around).0.is_empty());
        answers(engine, &mut around, VOICE, Air::Ack);
        assert_eq!(
            ends(engine, &mut around).0,
            [End::Asked(FrameEnd::Delivered)]
        );
        assert_eq!(around.net.offered(), [3], "nobody has answered it");
        let granted = StationCommand::Agreement(
            tickets().agreement,
            UP0,
            Agreed::Window(BlockAckWindow::constant::<8>(), Idleness::Never),
        );
        let _ = engine.command(granted, &mut around.turn());
        assert_eq!(ends(engine, &mut around).0, [End::Agreed]);
        assert_eq!(
            first_sequence(&around, around.port.published().len() - 1),
            2
        );
        assert!(engine.parts.0.number_of(PeerOf::ACCESS_POINT).is_none());
    });
}

/// A watch says which of its TIDs wants an agreement as their data is laid and a request may go: not of
/// one that is not watched, and of a link that rests as it goes on.
#[test]
fn a_watch_says_which_tid_wants_an_agreement() {
    on_open(|engine, mut around| {
        let watched = Priorities::EMPTY.with(UP0).with(UP6);
        let watch = StationCommand::Watch(tickets().watch, watched);
        let _ = engine.command(watch, &mut around.turn());
        around.net.offer(1, WmmUserPriority::UP5, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        answers(engine, &mut around, WmmAccessCategory::Video, Air::Ack);
        assert!(ends(engine, &mut around).0.is_empty(), "nobody watches it");
        around.net.offer(2, UP0, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        linked(&mut *engine, |peer| {
            let _ = peer.hold(&mut around.turn());
        });
        assert!(ends(engine, &mut around).0.is_empty(), "the link rests");
        linked(&mut *engine, |peer| {
            let _ = peer.release(&mut around.turn());
        });
        let wants = End::Watched(Watched::Wants(Priorities::EMPTY.with(UP0)));
        assert_eq!(ends(engine, &mut around).0, [wants]);
        // It is so until it has one.
        let watch = StationCommand::Watch(tickets().watch, watched);
        let _ = engine.command(watch, &mut around.turn());
        assert_eq!(ends(engine, &mut around).0, [wants]);
    });
}

/// `tid` has an agreement that may be idle for so long, and is watched.
fn watched_agreement<'id>(
    engine: &mut Station<'_, 'id>,
    around: &mut Beside<'id>,
    tid: WmmUserPriority,
    after: NonZeroTimeUnits,
) {
    let asks = requests(tid);
    let _ = engine.command(asks, &mut around.turn());
    answers(engine, around, VOICE, Air::Ack);
    let window = Agreed::Window(BlockAckWindow::constant::<8>(), Idleness::After(after));
    let granted = StationCommand::Agreement(tickets().agreement, tid, window);
    let _ = engine.command(granted, &mut around.turn());
    let watch = StationCommand::Watch(tickets().watch, Priorities::EMPTY.with(tid));
    let _ = engine.command(watch, &mut around.turn());
    assert_eq!(
        ends(engine, around).0,
        [End::Agreed, End::Asked(FrameEnd::Delivered)]
    );
}

/// An agreement is idle from its beginning or from its last BlockAck on: at its time, which the engine
/// names while it is watched, the watch says so.
#[test]
fn a_watch_says_which_agreement_is_idle() {
    on_open(|engine, mut around| {
        watched_agreement(engine, &mut around, UP0, NonZeroTimeUnits::constant::<50>());
        let first = engine.deadline().unwrap();
        around.micros = 20_000;
        for id in 1..=3 {
            around.net.offer(id, UP0, DESTINATION);
        }
        let _ = engine.offered(&mut around.turn());
        while !laid(&around).is_empty() {
            answers(engine, &mut around, BEST_EFFORT, Air::Ack);
        }
        let went = around.port.published().iter();
        assert!(went.map(|went| went.frames.len()).any(|chain| chain > 1));
        around.micros = first.as_micros();
        let _ = engine.due(&mut around.turn());
        assert!(ends(engine, &mut around).0.is_empty(), "a BlockAck came");
        let next = engine.deadline().unwrap();
        assert!(next.as_micros() >= 70_000);
        around.micros = next.as_micros();
        let _ = engine.due(&mut around.turn());
        let idle = Watched::Idle(Priorities::EMPTY.with(UP0));
        assert_eq!(ends(engine, &mut around).0, [End::Watched(idle)]);
        assert_eq!(engine.deadline(), None, "it is said");
    });
}

/// The BlockAck that answers a BlockAckReq is one of the agreement too.
#[test]
fn the_answer_to_a_block_ack_request_holds_an_agreement() {
    on_open(|engine, mut around| {
        watched_agreement(
            engine,
            &mut around,
            UP6,
            NonZeroTimeUnits::constant::<{ u16::MAX }>(),
        );
        let first = engine.deadline().unwrap();
        let block = around.port.lend_block().unwrap();
        let eapol = FrameClass::Eapol(UP6, PeerQos::Qos);
        let _ = give(engine, &mut around, block, order(eapol, OPEN), 0xee);
        for _ in 0..2 {
            answers(engine, &mut around, VOICE, Air::NoAck);
        }
        assert_eq!(
            ends(engine, &mut around).0,
            [End::Frame(FrameEnd::NotAcknowledged)]
        );
        let went = around.port.published().last().unwrap();
        let request = own(&went.frames[0]).map(|(_, own)| own);
        assert_eq!(request, Some(Own::Request(6, 1)));
        around.micros = 20_000;
        answers(engine, &mut around, VOICE, Air::Ack);
        around.micros = first.as_micros();
        let _ = engine.due(&mut around.turn());
        assert!(ends(engine, &mut around).0.is_empty());
        assert!(engine.deadline().unwrap() > first);
    });
}

/// A watch ends with what it watches: at once without a link or with the data stopped, else with its
/// link.
#[test]
fn a_watch_is_over_with_its_link() {
    let watch = || StationCommand::Watch(tickets().watch, Priorities::EMPTY.with(UP0));
    let over = End::Watched(Watched::Over);
    on_open(|engine, mut around| {
        let _ = engine.command(watch(), &mut around.turn());
        assert!(ends(engine, &mut around).0.is_empty());
        let unlink = StationCommand::Unlink(tickets().unlink);
        let _ = engine.command(unlink, &mut around.turn());
        assert_eq!(ends(engine, &mut around).0, [over, End::Unlinked]);
        let _ = engine.command(watch(), &mut around.turn());
        assert_eq!(ends(engine, &mut around).0, [over]);
    });
    on_open(|engine, mut around| {
        let _ = engine.command(watch(), &mut around.turn());
        let _ = stop_data!(engine, &mut around.turn());
        assert_eq!(ends(engine, &mut around).0, [over]);
        let _ = engine.command(watch(), &mut around.turn());
        assert_eq!(ends(engine, &mut around).0, [over]);
    });
}

/// A negotiation that comes to nothing, also before its request went, ends the TID's rest.
#[test]
fn a_tid_goes_on_after_a_negotiation_that_came_to_nothing() {
    for asked in [true, false] {
        on_open(|engine, mut around| {
            around.net.offer(1, UP0, DESTINATION);
            let _ = engine.offered(&mut around.turn());
            let _ = engine.command(requests(UP0), &mut around.turn());
            around.net.offer(2, UP0, DESTINATION);
            if asked {
                answers(engine, &mut around, BEST_EFFORT, Air::Ack);
                for _ in 0..7 {
                    answers(engine, &mut around, VOICE, Air::NoAck);
                }
                let came = ends(engine, &mut around).0;
                assert_eq!(came, [End::Asked(FrameEnd::NotAcknowledged)]);
                assert_eq!(around.net.offered(), [2]);
            }
            let nothing = StationCommand::Agreement(tickets().agreement, UP0, Agreed::Nothing);
            let _ = engine.command(nothing, &mut around.turn());
            let mut came = vec![End::Agreed];
            if !asked {
                came.push(End::Asked(FrameEnd::NotSent(Unsent::Over)));
            }
            assert_eq!(ends(engine, &mut around).0, came);
            assert!(around.net.offered().is_empty());
        });
    }
}

/// EAPOL of a link with QoS lies behind the data of its TID, takes its number and goes alone; the
/// data behind it waits for it, and its end moves the TID's window as theirs do.
#[test]
fn eapol_goes_in_the_row_of_its_tid() {
    on_protected(|engine, mut around| {
        linked(&mut *engine, |peer| agree(peer, UP6, 8, &mut around));
        for id in 1..=2 {
            around.net.offer(id, UP6, DESTINATION);
        }
        let _ = engine.offered(&mut around.turn());
        let block = around.port.lend_block().unwrap();
        let eapol = FrameClass::Eapol(UP6, PeerQos::Qos);
        let _ = give(engine, &mut around, block, order(eapol, SEALED), 0xee);
        around.net.offer(3, UP6, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        for _ in 0..4 {
            answers(engine, &mut around, VOICE, Air::Ack);
        }
        assert_eq!(
            ends(engine, &mut around).0,
            [End::Frame(FrameEnd::Delivered)]
        );
        let chains: Vec<Vec<(u16, u8)>> = around
            .port
            .published()
            .iter()
            .map(|went| {
                went.frames
                    .iter()
                    .map(|mpdu| (numbered(mpdu).0, mpdu[26]))
                    .collect()
            })
            .collect();
        assert_eq!(chains, [vec![(0, 1), (1, 2)], vec![(2, 3)], vec![(3, 4)]]);
        assert_eq!(numbered(&around.port.published()[1].frames[0]).1, 0xee);
        let state = around.port.counts();
        assert!(state.sealed_well());
        let lost = |event: &Event| matches!(event, Event::Lost(_));
        assert!(
            !around.seen.0.iter().any(lost),
            "it is none of the network's"
        );
    });
}

/// EAPOL of a TID that is given up under an agreement leaves a hole that nobody fills: the peer's
/// window is moved past it.
#[test]
fn eapol_given_up_moves_the_peers_window() {
    on_protected(|engine, mut around| {
        linked(&mut *engine, |peer| agree(peer, UP6, 8, &mut around));
        let block = around.port.lend_block().unwrap();
        let eapol = FrameClass::Eapol(UP6, PeerQos::Qos);
        let _ = give(engine, &mut around, block, order(eapol, SEALED), 0xee);
        for _ in 0..2 {
            answers(engine, &mut around, VOICE, Air::NoAck);
        }
        assert_eq!(
            ends(engine, &mut around).0,
            [End::Frame(FrameEnd::NotAcknowledged)]
        );
        assert_eq!(
            named_own(&take_own(&mut around)),
            [(ACCESS_POINT_ADDRESS, Own::Request(6, 1))]
        );
        assert!(
            around.seen.0.is_empty(),
            "nothing of it is the network's loss"
        );
    });
}

/// EAPOL of a TID that goes between the request and its answer passes the number that the request
/// named: the window begins there, and the peer's is moved past what is behind it.
#[test]
fn eapol_between_a_request_and_its_answer_is_passed() {
    on_protected(|engine, mut around| {
        let _ = engine.command(requests(UP6), &mut around.turn());
        answers(engine, &mut around, VOICE, Air::Ack);
        assert_eq!(
            named_own(&take_own(&mut around)),
            [(ACCESS_POINT_ADDRESS, Own::Ask(6, 0))]
        );
        let block = around.port.lend_block().unwrap();
        let eapol = FrameClass::Eapol(UP6, PeerQos::Qos);
        let _ = give(engine, &mut around, block, order(eapol, SEALED), 0xee);
        answers(engine, &mut around, VOICE, Air::Ack);
        let granted = StationCommand::Agreement(
            tickets().agreement,
            UP6,
            Agreed::Window(BlockAckWindow::constant::<8>(), Idleness::Never),
        );
        let _ = engine.command(granted, &mut around.turn());
        assert_eq!(
            named_own(&take_own(&mut around)),
            [(ACCESS_POINT_ADDRESS, Own::Request(6, 1))]
        );
    });
}

/// The end of a frame waits for a block: the network's data does not take the buffer that is owed.
#[test]
fn a_block_is_kept_for_the_controller() {
    on_open(|engine, mut around| {
        let block = around.port.lend_block().unwrap();
        let _ = give(
            engine,
            &mut around,
            block,
            order(FrameClass::Management, OPEN),
            1,
        );
        for id in 1..=40 {
            around.net.offer(id, UP0, DESTINATION);
            around.net.offer(id + 40, WmmUserPriority::UP5, DESTINATION);
            around.net.offer(id + 80, WmmUserPriority::UP1, DESTINATION);
        }
        for _ in 0..8 {
            let _ = engine.round(&mut around.turn());
        }
        answers(engine, &mut around, VOICE, Air::Ack);
        for _ in 0..8 {
            let _ = engine.round(&mut around.turn());
        }
        let (came, block) = ends(engine, &mut around);
        assert_eq!(came, [End::Frame(FrameEnd::Delivered)]);
        assert!(block.unwrap().octets().len() >= 24);
    });
}

/// The end of a frame that finds no buffer free is told behind the section that brings one back, and not before.
#[test]
fn an_end_without_a_block_is_told_as_one_comes_back() {
    on_open(|engine, mut around| {
        around
            .port
            .set_air(WmmAccessCategory::BestEffort, Air::Hold);
        around.net.offer(1, UP0, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        let block = around.port.lend_block().unwrap();
        let deauthentication = order(FrameClass::Management, OPEN);
        let _ = give(engine, &mut around, block, deauthentication, 1);
        answers(engine, &mut around, VOICE, Air::Ack);
        // Its own buffer is free, and somebody takes it with all the others.
        let taken: Vec<_> = core::iter::from_fn(|| around.port.lend_block().ok()).collect();
        assert!(!taken.is_empty());
        assert_eq!(ends(engine, &mut around).0, []);
        assert_eq!(
            ends(engine, &mut around).0,
            [],
            "it asks again, and is not told twice"
        );
        // The data's buffer comes back with its chain.
        answers(engine, &mut around, WmmAccessCategory::BestEffort, Air::Ack);
        let (came, block) = ends(engine, &mut around);
        assert_eq!(came, [End::Frame(FrameEnd::Delivered)]);
        assert!(block.is_some());
        assert_eq!(ends(engine, &mut around).0, [], "once");
    });
}

/// The first handshake goes open over a link that is protected and held: its EAPOL goes behind its
/// TID, and no data with it, until the link is let go. One behind data that a hold caught waits
/// with it.
#[test]
fn eapol_goes_on_a_held_link_and_no_data_with_it() {
    let eapol = order(FrameClass::Eapol(UP6, PeerQos::Qos), OPEN);
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<Station<'_, '_>>>::new();
        let (engine, mut around) = protecting_over_qos(run, &mut slot);
        linked(&mut *engine, |peer| {
            let _ = peer.hold(&mut around.turn());
        });
        around.net.offer(1, UP6, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        let block = around.port.lend_block().unwrap();
        let _ = give(engine, &mut around, block, eapol, 1);
        assert_eq!(sent(&around).len(), 1);
        assert_eq!(sent(&around)[0][1] & 0x40, 0, "open");
        answers(engine, &mut around, VOICE, Air::Ack);
        assert_eq!(
            ends(engine, &mut around).0,
            [End::Frame(FrameEnd::Delivered)]
        );
        assert_eq!(sent(&around).len(), 1);
        linked(&mut *engine, |peer| {
            let _ = peer.release(&mut around.turn());
        });
        assert_eq!(sent(&around).len(), 2);
    });
    on_open(|engine, mut around| {
        shut(engine, &mut around);
        around.net.offer(1, UP6, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        linked(&mut *engine, |peer| {
            let _ = peer.hold(&mut around.turn());
        });
        let block = around.port.lend_block().unwrap();
        let _ = give(engine, &mut around, block, eapol, 1);
        let _ = open_gate!(station_flowing(&mut *engine), around);
        assert!(sent(&around).is_empty(), "the data is before it");
        linked(&mut *engine, |peer| {
            let _ = peer.release(&mut around.turn());
        });
        answers(engine, &mut around, VOICE, Air::Ack);
        answers(engine, &mut around, VOICE, Air::Ack);
        assert_eq!(sent(&around).len(), 2);
    });
}

/// EAPOL among the data of its TID ends by its time on a held link and behind a shut gate, alone
/// there and behind data that waits, and the engine names that time. The data goes after it as
/// ever, and nothing of the frame does.
#[test]
fn eapol_that_waits_ends_by_its_time_wherever_it_lies() {
    for (held, data) in [(true, false), (false, false), (true, true), (false, true)] {
        on_open(|engine, mut around| {
            shut(engine, &mut around);
            if data {
                around.net.offer(1, UP6, DESTINATION);
                let _ = engine.offered(&mut around.turn());
            }
            let mut eapol = order(FrameClass::Eapol(UP6, PeerQos::Qos), OPEN);
            // Before the data's own time is over.
            eapol.until = Instant::from_micros(100_000);
            let block = around.port.lend_block().unwrap();
            let _ = give(engine, &mut around, block, eapol, 1);
            if held {
                linked(&mut *engine, |peer| {
                    let _ = peer.hold(&mut around.turn());
                });
                if data {
                    let _ = open_gate!(station_flowing(&mut *engine), around);
                }
            }
            assert_eq!(engine.deadline(), Some(eapol.until));
            assert!(ends(engine, &mut around).0.is_empty());
            around.micros = eapol.until.as_micros();
            let _ = engine.due(&mut around.turn());
            let (came, block) = ends(engine, &mut around);
            assert_eq!(came, [End::Frame(FrameEnd::NotSent(Unsent::Over))]);
            assert!(block.is_some());
            assert_eq!(engine.deadline(), None);
            if held {
                linked(&mut *engine, |peer| {
                    let _ = peer.release(&mut around.turn());
                });
            }
            if !(held && data) {
                let _ = open_gate!(station_flowing(&mut *engine), around);
            }
            answers(engine, &mut around, VOICE, Air::Ack);
            let _ = engine.round(&mut around.turn());
            assert_eq!(sent(&around).len(), usize::from(data));
            assert!(laid(&around).is_empty());
        });
    }
}

/// The open link of a station, as its controller tells it.
pub(super) fn data_link() -> DataLink<ModelCaps> {
    let StationLink { bss, link, rates } = station_link(1, HOUR);
    DataLink {
        bss,
        peer: link.data,
        rates,
    }
}

/// A link lives by its commands: made it rests, released its data goes, ended its key ends with it
/// and only then is the next one made. The place of its facts comes back with each word.
#[test]
fn a_link_lives_by_its_commands() {
    on_open(|engine, mut around| {
        let turn = &mut around.turn();
        let _ = engine.command(StationCommand::Unlink(tickets().unlink), turn);
        assert_eq!(ends(engine, &mut around).0, [End::Unlinked]);
        let facts = LinkFacts::Made(data_link());
        let made = StationCommand::Link(tickets().link, Occupied::fill(leaked(), facts));
        let _ = engine.command(made, &mut around.turn());
        assert_eq!(ends(engine, &mut around).0, [End::Linked(Done::Done)]);
        around.net.offer(1, UP0, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        assert!(sent(&around).is_empty(), "it rests");
        let _ = engine.command(
            StationCommand::Release(tickets().release, LetGo::Now),
            &mut around.turn(),
        );
        assert_eq!(ends(engine, &mut around).0, [End::Released(Done::Done)]);
        assert_eq!(sent(&around).len(), 1);
        let _ = install_key(&mut *engine, &mut around, 1);
        assert_eq!(key_ends(&around).len(), 0, "a chain is on the air");
        let _ = engine.command(StationCommand::Unlink(tickets().unlink), &mut around.turn());
        answers(engine, &mut around, BEST_EFFORT, Air::Ack);
        assert_eq!(ends(engine, &mut around).0, [End::Unlinked]);
    });
}

/// Another color of a standing association goes to the port behind the association, and leaves the rest of it and
/// the report of the link as they are.
#[test]
fn another_color_leaves_the_association_and_its_report() {
    use oer_protocols_ieee80211_contracts_lower_mac::{HeAssociation, HeBssColor};
    use oer_protocols_ieee80211_wire::{
        he::{BssColorInformation, HeOperationFields, HePeerState},
        ht::MinimumMpduStartSpacing,
        management::AidField,
    };
    let peer = HePeerState {
        operation: HeOperationFields::from_bytes([0, 0, 0, 5, 0xfd, 0xff]),
        max_co_hosted_bssid_indicator: None,
    };
    let association = HeAssociation::new(
        &peer,
        AidField::from_bytes([1, 0]),
        MinimumMpduStartSpacing::NoRestriction,
    )
    .unwrap();
    let color = HeBssColor::named(BssColorInformation::from_bytes([6]));
    on_open(|engine, mut around| {
        let _ = engine.command(StationCommand::Unlink(tickets().unlink), &mut around.turn());
        assert_eq!(ends(engine, &mut around).0, [End::Unlinked]);
        let he = StationCommand::He(
            tickets().he,
            StationHe::He {
                association,
                set: None,
            },
        );
        let _ = engine.command(he, &mut around.turn());
        let facts = LinkFacts::Made(data_link());
        let made = StationCommand::Link(tickets().link, Occupied::fill(leaked(), facts));
        let _ = engine.command(made, &mut around.turn());
        assert_eq!(
            ends(engine, &mut around).0,
            [End::Linked(Done::Done), End::He(Done::Done)]
        );
        let report = around.port.state().values.report;
        assert!(report.is_some());
        let he = StationCommand::He(tickets().he, StationHe::Color(color));
        let _ = engine.command(he, &mut around.turn());
        assert_eq!(ends(engine, &mut around).0, [End::He(Done::Done)]);
        let held = around.port.state().values;
        assert_eq!(
            held.he,
            Some(StationHe::He {
                association: association.in_color(color),
                set: None
            })
        );
        assert_ne!(
            held.he,
            Some(StationHe::He {
                association,
                set: None
            })
        );
        assert_eq!(held.report, report);
    });
}

/// What the network lets the station send at is written at once, with a link or without one.
#[test]
fn the_networks_power_is_written_as_it_is_told() {
    use oer_portable_values_power::Dbm;
    use oer_protocols_ieee80211_wire::network_power::NetworkPower;
    on_open(|engine, mut around| {
        for limit in [NetworkPower::AtMost(Dbm::new(14)), NetworkPower::Unlimited] {
            let power = StationCommand::Power(tickets().power, limit);
            let _ = engine.command(power, &mut around.turn());
            assert_eq!(ends(engine, &mut around).0, [End::Power(Done::Done)]);
            assert_eq!(around.port.state().values.power, limit);
        }
    });
}

/// How a link's reports of a sounding go is written as the link is made, behind the HE state, and
/// then where an end moved the controller, no more.
#[test]
fn a_links_report_is_written_as_its_controller_moves() {
    on_open(|engine, mut around| {
        let _ = engine.command(StationCommand::Unlink(tickets().unlink), &mut around.turn());
        assert_eq!(ends(engine, &mut around).0, [End::Unlinked]);
        let he = StationCommand::He(tickets().he, StationHe::Off);
        let _ = engine.command(he, &mut around.turn());
        assert_eq!(around.port.state().values.report, None);
        let facts = LinkFacts::Made(data_link());
        let made = StationCommand::Link(tickets().link, Occupied::fill(leaked(), facts));
        let _ = engine.command(made, &mut around.turn());
        assert_eq!(
            around.port.state().values.report,
            Some(SoundingReport::LowestIndex)
        );
        let _ = engine.command(
            StationCommand::Release(tickets().release, LetGo::Now),
            &mut around.turn(),
        );
        let written = |around: &Beside<'_>| {
            let record = around.port.record().iter();
            record
                .filter(|programmed| **programmed == Programmed::SoundingReport)
                .count()
        };
        let before = written(&around);
        for id in 1..=3 {
            around.net.offer(id, UP0, DESTINATION);
            let _ = engine.offered(&mut around.turn());
            answers(engine, &mut around, BEST_EFFORT, Air::Ack);
            assert_eq!(
                around.port.state().values.report,
                Some(SoundingReport::Ofdm6M)
            );
            assert_eq!(written(&around), before + 1, "behind frame {id}");
        }
    });
}

/// The rule says how the link's data goes: of a station without one none does, with the network's
/// the same link's data goes as the network is protected, open or under its key.
#[test]
fn a_links_data_goes_as_the_rule_says_and_not_before_it() {
    let nothing: [Vec<u8>; 0] = [];
    for (protection, sealed) in [(InterfaceProtection::Open, false), (CCMP, true)] {
        on_open(|engine, mut around| {
            let mut data = station_flowing(&mut *engine);
            let ReceiveRule::Set(set) = data.rule() else {
                panic!("the rule is set");
            };
            set.end(&mut around.port);
            around.net.offer(1, UP0, DESTINATION);
            let _ = engine.offered(&mut around.turn());
            assert_eq!(sent(&around), nothing, "nobody said how it is protected");
            assert_eq!(around.net.offered(), [1], "it waits");
            let rule = StationReceive::OtherBssManagement;
            let set = StationCommand::Receive(tickets().receive, rule, protection);
            let _ = engine.command(set, &mut around.turn());
            if sealed {
                let _ = engine.offered(&mut around.turn());
                assert_eq!(sent(&around), nothing, "it has no key");
                let _ = install_key(&mut *engine, &mut around, 1);
            }
            let _ = engine.offered(&mut around.turn());
            let went = sent(&around);
            assert_eq!(went.len(), 1);
            assert_eq!(went[0][1] & 0x40 != 0, sealed, "Protected Frame");
        });
    }
}

/// Of a command that finds no data flowing the end says so, and brings home what it brought.
#[test]
fn a_command_of_a_stopped_station_says_so() {
    on_open(|engine, mut around| {
        let _ = stop_data!(engine, &mut around.turn());
        let facts = LinkFacts::Follows(BssData::<ModelCaps>::unknown());
        for command in [
            StationCommand::Link(tickets().link, Occupied::fill(leaked(), facts)),
            StationCommand::Release(tickets().release, LetGo::Now),
            StationCommand::Rest(tickets().rest),
            StationCommand::Receive(
                tickets().receive,
                StationReceive::OtherBssManagement,
                InterfaceProtection::Open,
            ),
            StationCommand::He(tickets().he, StationHe::Off),
            StationCommand::Power(tickets().power, Default::default()),
            StationCommand::Unlink(tickets().unlink),
            StationCommand::Stop(tickets().stop),
        ] {
            let _ = engine.command(command, &mut around.turn());
        }
        assert_eq!(
            ends(engine, &mut around).0,
            [
                End::Linked(Done::Stopped),
                End::Released(Done::Stopped),
                End::Rested(Done::Stopped),
                End::Receives(Done::Stopped),
                End::He(Done::Stopped),
                End::Power(Done::Stopped),
                End::Unlinked,
                End::Stopped,
            ]
        );
    });
}

/// A stop lets the frame that was given before it go, takes the rule, the link and its keys down
/// and withdraws what the engine owed; its end is the last of all, once the air is quiet.
#[test]
fn a_stop_ends_behind_everything_and_leaves_the_interface_empty() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<Station<'_, '_>>>::new();
        let (engine, mut around) = protecting_over_qos(run, &mut slot);
        around.net.offer(1, UP0, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        around.net.offer(2, UP0, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        given(
            engine,
            &mut around,
            order(FrameClass::Management, SEALED),
            |frame| frame,
        );
        let _ = engine.command(requests(UP0), &mut around.turn());
        let _ = engine.command(StationCommand::Stop(tickets().stop), &mut around.turn());
        assert!(
            ends(engine, &mut around).0.is_empty(),
            "a farewell is on the air"
        );
        answers(engine, &mut around, VOICE, Air::Ack);
        assert_eq!(
            ends(engine, &mut around).0,
            [
                End::Asked(FrameEnd::NotSent(Unsent::NoLink)),
                End::Frame(FrameEnd::Delivered)
            ],
            "a chain is on the air"
        );
        answers(engine, &mut around, BEST_EFFORT, Air::Ack);
        assert_eq!(ends(engine, &mut around).0, [End::Stopped]);
        assert_eq!(installed(engine), (false, 0));
        let mut data = station_flowing(&mut *engine);
        assert!(matches!(data.rule(), ReceiveRule::Off(_)));
        assert!(matches!(data.access_point(), PeerPlace::Free(_)));
        assert_eq!(
            sent(&around).len(),
            2,
            "the network's other frame went back"
        );
        // An interface that has nothing is empty at once.
        let _ = engine.command(StationCommand::Stop(tickets().stop), &mut around.turn());
        assert_eq!(ends(engine, &mut around).0, [End::Stopped]);
    });
}

/// Give `frame` of `tag` as `order` says, changed by `with`.
pub(super) fn given<'id>(
    engine: &mut Station<'_, 'id>,
    around: &mut Beside<'id>,
    order: FrameOrder,
    with: impl FnOnce(GivenFrame<ModelBlock>) -> GivenFrame<ModelBlock>,
) {
    let bytes = mpdu(order.class, order.sealed, 1);
    let block = around.port.lend_block().unwrap();
    let Ok(frame) = GivenFrame::encode(block, order, |octets| {
        let frame = &mut octets[..bytes.len()];
        frame.copy_from_slice(&bytes);
        Some(frame)
    }) else {
        panic!("the frame fits its block");
    };
    let _ = engine.command(
        StationCommand::Frame(tickets().frame, with(frame)),
        &mut around.turn(),
    );
}

/// The end of the frame that was given, and which places of its keys came back.
fn frame_end<'id>(
    engine: &mut Station<'_, 'id>,
    around: &mut Beside<'id>,
) -> Option<(FrameEnd, bool, bool)> {
    let _ = engine.follows(&mut around.turn());
    let end = engine.ended(&mut around.port)?;
    let StationEnd::Frame(_, end, _, rooms) = end else {
        panic!("a frame ended");
    };
    Some((end, rooms.pairwise.is_some(), rooms.group.is_some()))
}

/// A pairwise and a group key of material `byte`.
pub(super) fn keys(byte: u8) -> FrameKeys {
    let group = GroupWord::Key(
        GroupKeyId::new(1).unwrap(),
        oer_protocols_ieee80211_contracts_security::Ccmp128Key::new(&[byte; 16]),
        CcmpPacketNumber::ZERO,
    );
    FrameKeys {
        pairwise: Some(new_key(byte)),
        group: Some(Occupied::fill(leaked(), group)),
    }
}

/// Which keys of the station are installed: the pairwise one, and how many of the group's.
fn installed(engine: &Station<'_, '_>) -> (bool, usize) {
    let station = &engine.parts.0;
    let groups = station.groups.iter().filter(|group| group.live().is_some());
    (
        station.keys.place(Index::residue(0)).is() == KeyIs::Installed,
        groups.count(),
    )
}

pub(super) const EAPOL: FrameClass = FrameClass::Eapol(UP6, PeerQos::Qos);

/// EAPOL without QoS does not go over a link with QoS: it was written for another, and its peer is
/// sent QoS Data alone. Nor does EAPOL go without a link.
#[test]
fn eapol_goes_over_the_link_that_it_was_written_for() {
    on_open(|engine, mut around| {
        let nonqos = FrameClass::Eapol(UP6, PeerQos::NonQos);
        given(engine, &mut around, order(nonqos, OPEN), |frame| frame);
        let unsent = Some((FrameEnd::NotSent(Unsent::NoLink), false, false));
        assert_eq!(frame_end(engine, &mut around), unsent);
        let _ = engine.command(StationCommand::Unlink(tickets().unlink), &mut around.turn());
        assert_eq!(ends(engine, &mut around).0, [End::Unlinked]);
        for class in [nonqos, EAPOL] {
            given(engine, &mut around, order(class, OPEN), |frame| frame);
            assert_eq!(frame_end(engine, &mut around), unsent);
        }
        assert_eq!(sent(&around).len(), 0);
    });
}

/// The keys that go before a frame are written before it goes, and the frame goes open though its
/// link has a key; the link's data goes once the frame is delivered, and not when it is not. The
/// keys stay either way, and their places come back with the end.
#[test]
fn keys_go_before_a_frame_and_a_release_follows_its_delivery() {
    for delivered in [true, false] {
        running::<StationModel, _>(|run| {
            let mut slot = Ground::<RoomOf<Station<'_, '_>>>::new();
            let (engine, mut around) = protecting_over_qos(run, &mut slot);
            linked(&mut *engine, |peer| {
                let _ = peer.hold(&mut around.turn());
            });
            around.net.offer(1, UP0, DESTINATION);
            let _ = engine.offered(&mut around.turn());
            given(engine, &mut around, order(EAPOL, OPEN), |frame| {
                frame.behind(keys(1)).then(Then::Release)
            });
            assert_eq!(installed(engine), (true, 1));
            assert_eq!(sent(&around).len(), 1, "the frame alone");
            assert_eq!(sent(&around)[0][1] & 0x40, 0);
            assert_eq!(frame_end(engine, &mut around), None);
            if delivered {
                answers(engine, &mut around, VOICE, Air::Ack);
                let end = frame_end(engine, &mut around);
                assert_eq!(end, Some((FrameEnd::Delivered, true, true)));
            } else {
                answers(engine, &mut around, VOICE, Air::NoAck);
                answers(engine, &mut around, VOICE, Air::NoAck);
                let end = frame_end(engine, &mut around);
                assert_eq!(end, Some((FrameEnd::NotAcknowledged, true, true)));
            }
            assert_eq!(installed(engine), (true, 1));
            let data = sent(&around)
                .iter()
                .filter(|mpdu| named(mpdu).is_some())
                .count();
            assert_eq!(data, usize::from(delivered));
        });
    }
}

/// The access point has Message 4 and its acknowledgement was lost: its first frame under the key opens
/// the link and is delivered, and the message's end says that it was. What proves nothing opens
/// nothing: a frame to a group, one in the open, one of a link whose message did not go, and one of a
/// link that a farewell holds.
#[test]
fn a_frame_under_the_key_says_that_message_4_came() {
    use super::receive::{ciphered, data, qos_data, tags, under, verified};
    let to_group = |number| {
        let mut frame = data(number, 0x0800, 9);
        frame[4..10].copy_from_slice(&[0xff; 6]);
        under(&frame, 1, 1)
    };
    for resent in [false, true] {
        running::<StationModel, _>(|run| {
            let mut slot = Ground::<RoomOf<Station<'_, '_>>>::new();
            let (engine, mut around) = protecting_over_qos(run, &mut slot);
            linked(&mut *engine, |peer| {
                let _ = peer.hold(&mut around.turn());
            });
            around.net.offer(1, UP0, DESTINATION);
            let _ = engine.offered(&mut around.turn());
            around.port.land(&ciphered(&qos_data(1, 1), 1), verified());
            let _ = engine.received(&mut around.turn());
            given(engine, &mut around, order(EAPOL, OPEN), |frame| {
                frame.behind(keys(1)).then(Then::Release)
            });
            around.port.land(&to_group(2), verified());
            around.port.land(&qos_data(3, 3), meta());
            let _ = engine.received(&mut around.turn());
            assert_eq!(tags(&around), []);
            if resent {
                answers(engine, &mut around, VOICE, Air::NoAck);
                answers(engine, &mut around, VOICE, Air::NoAck);
                let end = frame_end(engine, &mut around);
                assert_eq!(end, Some((FrameEnd::NotAcknowledged, true, true)));
            }
            around.port.land(&ciphered(&qos_data(4, 4), 2), verified());
            around.port.land(&ciphered(&qos_data(5, 5), 3), verified());
            let _ = engine.received(&mut around.turn());
            assert_eq!(tags(&around), [4, 5]);
            if resent {
                given(engine, &mut around, order(EAPOL, OPEN), |frame| {
                    frame.then(Then::Release)
                });
            }
            answers(engine, &mut around, VOICE, Air::NoAck);
            answers(engine, &mut around, VOICE, Air::NoAck);
            let (end, ..) = frame_end(engine, &mut around).unwrap();
            assert_eq!(end, FrameEnd::Delivered);
            let _ = engine.intake(&mut around.turn());
            assert!(sent(&around).iter().any(|mpdu| named(mpdu).is_some()));
        });
    }
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<Station<'_, '_>>>::new();
        let (engine, mut around) = protecting_over_qos(run, &mut slot);
        linked(&mut *engine, |peer| {
            let _ = peer.hold(&mut around.turn());
        });
        given(engine, &mut around, order(EAPOL, OPEN), |frame| {
            frame.behind(keys(1)).then(Then::Release)
        });
        answers(engine, &mut around, VOICE, Air::NoAck);
        answers(engine, &mut around, VOICE, Air::NoAck);
        let _ = frame_end(engine, &mut around);
        given(
            engine,
            &mut around,
            order(FrameClass::Management, OPEN),
            |frame| frame.then(Then::Farewell),
        );
        around.port.land(&ciphered(&qos_data(1, 1), 1), verified());
        let _ = engine.received(&mut around.turn());
        assert_eq!(tags(&around), []);
    });
}

/// A release that waits ends as the link is open, whatever opened it: at once on one that is, by the
/// access point's first frame behind a Message 4 that nobody acknowledged, by another Message 4. It
/// ends unfulfilled with the link, and at once where there is none.
#[test]
fn a_release_that_waits_ends_with_what_opens_the_link() {
    use super::receive::{ciphered, qos_data, verified};
    for by in ["open", "a frame", "a message", "its end", "a stop"] {
        running::<StationModel, _>(|run| {
            let mut slot = Ground::<RoomOf<Station<'_, '_>>>::new();
            let (engine, mut around) = protecting_over_qos(run, &mut slot);
            let waits = || StationCommand::Release(tickets().release, LetGo::AsShown);
            let message = |engine: &mut _, around: &mut _, brings: bool| {
                given(engine, around, order(EAPOL, OPEN), |frame| {
                    let keys = if brings { keys(1) } else { FrameKeys::NONE };
                    frame.behind(keys).then(Then::Release)
                });
            };
            if by != "open" {
                linked(&mut *engine, |peer| {
                    let _ = peer.hold(&mut around.turn());
                });
                message(engine, &mut around, true);
                answers(engine, &mut around, VOICE, Air::NoAck);
                answers(engine, &mut around, VOICE, Air::NoAck);
                let (end, ..) = frame_end(engine, &mut around).unwrap();
                assert_eq!(end, FrameEnd::NotAcknowledged);
            }
            let _ = engine.command(waits(), &mut around.turn());
            let mut done = Done::Done;
            if by != "open" {
                assert_eq!(ends(engine, &mut around).0, [], "{by}");
            }
            match by {
                "open" => {}
                "a frame" => {
                    around.port.land(&ciphered(&qos_data(1, 1), 1), verified());
                    let _ = engine.received(&mut around.turn());
                }
                "a message" => {
                    message(engine, &mut around, false);
                    assert_eq!(ends(engine, &mut around).0, []);
                    answers(engine, &mut around, VOICE, Air::Ack);
                }
                "its end" => {
                    let unlink = StationCommand::Unlink(tickets().unlink);
                    let _ = engine.command(unlink, &mut around.turn());
                    done = Done::Stopped;
                }
                _ => {
                    let stop = StationCommand::Stop(tickets().stop);
                    let _ = engine.command(stop, &mut around.turn());
                    done = Done::Stopped;
                }
            }
            let (ended, _) = ends(engine, &mut around);
            assert_eq!(ended.first(), Some(&End::Released(done)), "{by}: {ended:?}");
        });
    }
    on_open(|engine, mut around| {
        let _ = engine.command(StationCommand::Unlink(tickets().unlink), &mut around.turn());
        assert_eq!(ends(engine, &mut around).0, [End::Unlinked]);
        let waits = StationCommand::Release(tickets().release, LetGo::AsShown);
        let _ = engine.command(waits, &mut around.turn());
        assert_eq!(ends(engine, &mut around).0, [End::Released(Done::Stopped)]);
    });
}

/// All that goes to a peer without QoS under its key is one row of packet numbers to it, so EAPOL
/// goes behind the data that was numbered before it, whatever its priority.
#[test]
fn eapol_goes_behind_the_data_of_a_peer_without_qos() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<Station<'_, '_>>>::new();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        link_without_qos(engine, &mut around);
        let _ = install_key(&mut *engine, &mut around, 1);
        for id in 1..=3 {
            around.net.offer(id, UP0, DESTINATION);
        }
        let _ = engine.offered(&mut around.turn());
        let eapol = order(FrameClass::Eapol(UP6, PeerQos::NonQos), SEALED);
        let block = around.port.lend_block().unwrap();
        let _ = give(engine, &mut around, block, eapol, 1);
        for _ in 0..4 {
            answers(engine, &mut around, BEST_EFFORT, Air::Ack);
        }
        let numbers: Vec<_> = sent(&around)
            .iter()
            .map(|mpdu| (numbered(mpdu).0, mpdu[24]))
            .collect();
        assert!(numbers.is_sorted(), "{numbers:?}");
        assert_eq!(numbers.len(), 4);
    });
}

/// The station's link is one under CCMP to an access point without QoS.
pub(super) fn link_without_qos<'id>(engine: &mut Station<'_, 'id>, around: &mut Beside<'id>) {
    let mut data = station_flowing(&mut *engine);
    let PeerPlace::Linked(peer) = data.access_point() else {
        panic!("the access point is linked");
    };
    let _ = peer.unlink(&mut around.turn());
    rule_is!(data, station, CCMP, around);
    let PeerPlace::Free(free) = data.access_point() else {
        panic!("its link ended");
    };
    let mut link = station_link(2, HOUR);
    let to = |address| IndividualAddress::new(Eui48::new(address)).unwrap();
    link.link.data.ends = DataLinkEnds::to_access_point(
        OwnAddress::new(to(STATION)),
        Bssid::new(to(ACCESS_POINT_ADDRESS)).unwrap(),
        PeerQos::NonQos,
    );
    let _ = free.link(link, Carrying::Carrying, &mut around.turn());
}

/// The keys that follow a frame are written once it is delivered, the pairwise one in the place of
/// the link's; of a frame that nobody acknowledged none is, and the last ones stay.
#[test]
fn keys_that_follow_a_frame_come_with_its_delivery_alone() {
    for delivered in [true, false] {
        running::<StationModel, _>(|run| {
            let mut slot = Ground::<RoomOf<Station<'_, '_>>>::new();
            let (engine, mut around) = protecting_over_qos(run, &mut slot);
            let before = around.port.pairwise_installed();
            given(engine, &mut around, order(EAPOL, SEALED), |frame| {
                frame.then(Then::Keys(keys(2)))
            });
            assert_eq!(around.port.pairwise_installed(), before);
            let end = if delivered {
                answers(engine, &mut around, VOICE, Air::Ack);
                FrameEnd::Delivered
            } else {
                answers(engine, &mut around, VOICE, Air::NoAck);
                answers(engine, &mut around, VOICE, Air::NoAck);
                FrameEnd::NotAcknowledged
            };
            assert_eq!(frame_end(engine, &mut around), Some((end, true, true)));
            assert_eq!(around.port.pairwise_installed() != before, delivered);
            assert_eq!(installed(engine), (true, usize::from(delivered)));
        });
    }
}

/// A farewell ends its link, however it ends itself: the link's data rests from its taking on, and
/// the end is told once no key of the link is there. Keys that a frame would have brought to a link
/// that is gone come to nobody, and their places come back.
#[test]
fn a_farewell_ends_its_link_behind_it() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<Station<'_, '_>>>::new();
        let (engine, mut around) = protecting_over_qos(run, &mut slot);
        let farewell = order(FrameClass::Management, SEALED);
        given(engine, &mut around, farewell, |frame| {
            frame.then(Then::Unlink)
        });
        around.net.offer(1, UP0, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        assert_eq!(sent(&around).len(), 1, "the data rests");
        answers(engine, &mut around, VOICE, Air::NoAck);
        answers(engine, &mut around, VOICE, Air::NoAck);
        let end = frame_end(engine, &mut around);
        assert_eq!(end, Some((FrameEnd::NotAcknowledged, false, false)));
        assert_eq!(installed(engine), (false, 0));
        let gone = station_flowing(&mut *engine);
        let mut gone = gone;
        assert!(matches!(gone.access_point(), PeerPlace::Free(_)));
        given(engine, &mut around, order(EAPOL, OPEN), |frame| {
            frame.behind(keys(2))
        });
        let end = frame_end(engine, &mut around);
        assert_eq!(end, Some((FrameEnd::NotSent(Unsent::NoLink), true, true)));
        assert_eq!(installed(engine), (false, 0));
    });
}

/// The station leaves behind everything that is on the air, since a frame behind its word would say
/// that it is here; from then on its link's data rests, and goes from the word that it is back on,
/// whatever becomes of that word.
#[test]
fn a_station_says_that_it_leaves_and_that_it_is_back() {
    on_open(|engine, mut around| {
        let how = |around: &Beside<'_>| SaysHow {
            plan: ManagementTxPlan::new(LegacyRate::Ofdm6M, NonZeroU8::new(2).unwrap()),
            until: Instant::from_micros(around.micros).saturating_add(LONG),
        };
        around.net.offer(1, UP0, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        let away = StationCommand::Is(tickets().is, StationIs::Away, how(&around));
        let _ = engine.command(away, &mut around.turn());
        around.net.offer(2, UP0, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        assert_eq!(sent(&around).len(), 1, "a chain is on the air");
        answers(engine, &mut around, BEST_EFFORT, Air::Ack);
        let null = |mpdu: &[u8]| (mpdu[0], mpdu[1]);
        assert_eq!(null(&sent(&around)[1]), (0xc8, 0x11));
        answers(engine, &mut around, VOICE, Air::Ack);
        assert_eq!(ends(engine, &mut around).0, [End::Is(FrameEnd::Delivered)]);
        assert_eq!(sent(&around).len(), 2, "the data rests");
        let home = StationCommand::Is(tickets().is, StationIs::Home, how(&around));
        let _ = engine.command(home, &mut around.turn());
        let went = sent(&around);
        assert_eq!(went.len(), 4);
        assert!(went[2..].iter().any(|mpdu| null(mpdu) == (0xc8, 0x01)));
        answers(engine, &mut around, VOICE, Air::NoAck);
        answers(engine, &mut around, VOICE, Air::NoAck);
        assert_eq!(
            ends(engine, &mut around).0,
            [End::Is(FrameEnd::NotAcknowledged)]
        );
    });
}

/// How the station's word goes that it leaves or is back.
fn how(around: &Beside<'_>) -> SaysHow {
    SaysHow {
        plan: ManagementTxPlan::new(LegacyRate::Ofdm6M, NonZeroU8::new(2).unwrap()),
        until: Instant::from_micros(around.micros).saturating_add(LONG),
    }
}

/// The access point sends until it has heard that the station sleeps. What comes before that was acknowledged, so it goes to the
/// network, and is no hole of its agreement; so does what comes behind the word, by the same agreement.
#[test]
fn what_comes_as_the_station_leaves_is_taken() {
    on_open(|engine, mut around| {
        around.port.land(&receive::addba(0), receive::meta());
        let _ = engine.received(&mut around.turn());
        answers(engine, &mut around, VOICE, Air::Ack);
        around.net.offer(1, UP0, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        let _ = engine.command(
            StationCommand::Is(tickets().is, StationIs::Away, how(&around)),
            &mut around.turn(),
        );
        for (number, tag) in [(0, 7), (1, 8)] {
            // The first while its word waits behind the chain on the air.
            around
                .port
                .land(&receive::qos_data(number, tag), receive::meta());
            let _ = engine.received(&mut around.turn());
            answers(engine, &mut around, BEST_EFFORT, Air::Ack);
        }
        assert_eq!(receive::tags(&around), [7, 8]);
        let refused = engine.interface().unwrap().refusals();
        assert_eq!(refused, RxRefusals::default());
    });
}

/// Behind the word that it sleeps nothing of the engine's goes, for each frame of it would say that the station is awake
/// (IEEE Std 802.11-2024, 11.2.3.2): an agreement that is asked for then is answered from the word that it is back on.
#[test]
fn the_engine_answers_nothing_behind_the_word_that_it_leaves() {
    on_open(|engine, mut around| {
        let _ = engine.command(
            StationCommand::Is(tickets().is, StationIs::Away, how(&around)),
            &mut around.turn(),
        );
        answers(engine, &mut around, VOICE, Air::Ack);
        around.port.land(&receive::addba(0), receive::meta());
        let _ = engine.received(&mut around.turn());
        around.net.offer(1, UP0, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        let kinds = |around: &Beside<'_>| -> Vec<(u8, u8)> {
            sent(around).iter().map(|mpdu| (mpdu[0], mpdu[1])).collect()
        };
        assert_eq!(kinds(&around), [(0xc8, 0x11)]);
        let _ = engine.command(
            StationCommand::Is(tickets().is, StationIs::Home, how(&around)),
            &mut around.turn(),
        );
        answers(engine, &mut around, VOICE, Air::Ack);
        answers(engine, &mut around, VOICE, Air::Ack);
        let went = kinds(&around);
        assert_eq!(went[..2], [(0xc8, 0x11), (0xc8, 0x01)]);
        assert!(went[2..].contains(&(0xd0, 0x00)), "{went:?}");
        assert!(went[2..].contains(&(0x88, 0x01)), "{went:?}");
    });
}

/// A link that its controller held refuses on: the leaving opens nothing.
#[test]
fn a_held_link_refuses_as_the_station_leaves_too() {
    on_open(|engine, mut around| {
        linked(&mut *engine, |peer| {
            let _ = peer.hold(&mut around.turn());
        });
        let _ = engine.command(
            StationCommand::Is(tickets().is, StationIs::Away, how(&around)),
            &mut around.turn(),
        );
        around.port.land(&receive::qos_data(0, 7), receive::meta());
        let _ = engine.received(&mut around.turn());
        assert!(receive::tags(&around).is_empty());
        assert_eq!(engine.interface().unwrap().refusals().link_held, 1);
    });
}

/// One that is held as the station leaves refuses from then on: a farewell means it.
#[test]
fn a_link_held_behind_the_leaving_refuses() {
    on_open(|engine, mut around| {
        let _ = engine.command(
            StationCommand::Is(tickets().is, StationIs::Away, how(&around)),
            &mut around.turn(),
        );
        linked(&mut *engine, |peer| {
            let _ = peer.hold(&mut around.turn());
        });
        around.port.land(&receive::qos_data(0, 7), receive::meta());
        let _ = engine.received(&mut around.turn());
        assert!(receive::tags(&around).is_empty());
        assert_eq!(engine.interface().unwrap().refusals().link_held, 1);
    });
}

/// A message behind which a link's data goes opens none that carried before the station left: what comes under the key
/// says that the access point has the message, and nothing of where the station is.
#[test]
fn a_message_of_a_station_that_is_away_lets_nothing_go() {
    use super::receive::{ciphered, qos_data, verified};
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<Station<'_, '_>>>::new();
        let (engine, mut around) = protecting_over_qos(run, &mut slot);
        let _ = engine.command(
            StationCommand::Is(tickets().is, StationIs::Away, how(&around)),
            &mut around.turn(),
        );
        given(engine, &mut around, order(EAPOL, OPEN), |frame| {
            frame.then(Then::Release)
        });
        around.port.land(&ciphered(&qos_data(1, 1), 1), verified());
        let _ = engine.received(&mut around.turn());
        assert_eq!(receive::tags(&around), [1], "what comes is taken yet");
        around.net.offer(1, UP0, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        let _ = engine.intake(&mut around.turn());
        assert!(!sent(&around).iter().any(|mpdu| named(mpdu).is_some()));
    });
}

/// A silence around a move takes what comes, and does so of a station that leaves meanwhile. Its end lets nothing of ours go:
/// that is the word's that the station is back.
#[test]
fn a_silence_that_ends_leaves_the_station_away() {
    on_open(|engine, mut around| {
        let _ = engine.command(StationCommand::Rest(tickets().rest), &mut around.turn());
        let _ = engine.command(
            StationCommand::Is(tickets().is, StationIs::Away, how(&around)),
            &mut around.turn(),
        );
        around.port.land(&receive::qos_data(0, 7), receive::meta());
        let _ = engine.received(&mut around.turn());
        assert_eq!(receive::tags(&around), [7]);
        around.net.offer(1, UP0, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        let _ = engine.command(
            StationCommand::Release(tickets().release, LetGo::FromRest),
            &mut around.turn(),
        );
        let data = |around: &Beside<'_>| sent(around).iter().filter(|mpdu| mpdu[0] == 0x88).count();
        answers(engine, &mut around, VOICE, Air::Ack);
        assert_eq!(data(&around), 0);
        let _ = engine.command(
            StationCommand::Is(tickets().is, StationIs::Home, how(&around)),
            &mut around.turn(),
        );
        answers(engine, &mut around, VOICE, Air::Ack);
        assert_eq!(data(&around), 1);
    });
}

/// A farewell that is not sent ends its link all the same, and says so once the link's key is gone.
#[test]
fn a_farewell_that_does_not_go_ends_its_link_too() {
    running::<StationModel, _>(|run| {
        let mut slot = Ground::<RoomOf<Station<'_, '_>>>::new();
        let (engine, mut around) = protecting_over_qos(run, &mut slot);
        around.net.offer(1, UP0, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        let mut farewell = order(FrameClass::Management, SEALED);
        farewell.until = Instant::EPOCH;
        given(engine, &mut around, farewell, |frame| {
            frame.then(Then::Unlink)
        });
        assert_eq!(
            frame_end(engine, &mut around),
            None,
            "a chain is on the air"
        );
        answers(engine, &mut around, BEST_EFFORT, Air::Ack);
        let end = frame_end(engine, &mut around);
        assert_eq!(end, Some((FrameEnd::NotSent(Unsent::Over), false, false)));
        assert_eq!(installed(engine), (false, 0));
    });
}
