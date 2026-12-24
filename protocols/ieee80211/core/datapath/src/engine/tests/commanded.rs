//! What a station's controller gives its engine: each command's one end, whatever ends it, and what
//! a frame of the controller's does among those of the data and of the engine.

use super::receive::{addba, meta, on_open, on_protected, protecting, protecting_over_qos};
use super::*;
use core::num::NonZeroU8;
use oer_protocols_ieee80211_contracts_lower_mac::{FrameRoom, ManagementTxPlan};
use oer_protocols_ieee80211_core_upper_mac::block_ack::AgreementAsk;
use oer_protocols_ieee80211_wire::block_ack::frame::{AmsduSupport, BlockAckWindow};
use oer_protocols_ieee80211_wire::frame::FrameProtection;
use oer_protocols_ieee80211_wire::management::DialogToken;
use oer_protocols_ieee80211_wire::tsf::TimeUnits;
use std::vec;

const UP0: WmmUserPriority = WmmUserPriority::UP0;
const UP6: WmmUserPriority = WmmUserPriority::UP6;
const VOICE: WmmAccessCategory = WmmAccessCategory::Voice;

type Station<'id> = StationEngine<'id, 8>;
type Beside<'id> = Around<'id, StationModel>;

/// Of a frame that waits long.
const LONG: Duration = Duration::from_secs(1);

pub(super) fn order(class: FrameClass, sealed: FrameProtection) -> FrameOrder {
    FrameOrder {
        class,
        sealed,
        plan: ManagementTxPlan::new(LegacyRate::Ofdm6M, NonZeroU8::new(2).unwrap()),
        until: Instant::from_micros(1).saturating_add(LONG),
    }
}

/// The MPDU of `class` with nothing behind its headers but the octet `tag`, thrice.
fn mpdu(class: FrameClass, sealed: FrameProtection, tag: u8) -> Vec<u8> {
    let (control, header) = match class {
        FrameClass::Probe => (0x40, 24),
        FrameClass::Management => (0xc0, 24),
        FrameClass::Eapol(_, PeerQos::Qos) => (0x88, 26),
        FrameClass::Eapol(_, PeerQos::NonQos) => (0x08, 24),
        FrameClass::Null => (0x48, 24),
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
    engine: &mut Station<'id>,
    around: &mut Beside<'id>,
    block: ModelBlock,
    order: FrameOrder,
    tag: u8,
) -> Rest {
    let bytes = mpdu(order.class, order.sealed, tag);
    let Ok(frame) = GivenFrame::encode(block, order, |octets| {
        octets[..bytes.len()].copy_from_slice(&bytes);
        Some(bytes.len())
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
fn ends<'id>(
    engine: &mut Station<'id>,
    around: &mut Beside<'id>,
) -> (Vec<End>, Option<ModelBlock>) {
    let (mut ends, mut home) = (Vec::new(), None);
    while let Some(end) = engine.ended::<()>(&mut around.port) {
        ends.push(match end {
            StationEnd::Frame(_, end, block) => {
                home = Some(block);
                End::Frame(end)
            }
            StationEnd::Asked(_, end) => End::Asked(end),
            StationEnd::Agreed(_) => End::Agreed,
        });
    }
    (ends, home)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum End {
    Frame(FrameEnd),
    Asked(FrameEnd),
    Agreed,
}

fn answers<'id>(
    engine: &mut Station<'id>,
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
fn sent(around: &Beside<'_>) -> Vec<Vec<u8>> {
    let chains = around.port.published().iter();
    chains.flat_map(|went| went.frames.clone()).collect()
}

fn shut<'id>(engine: &mut Station<'id>, around: &mut Beside<'id>) {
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
        answers(engine, &mut around, VOICE, Air::Ack);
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
        let _ = station_flowing(&mut *engine).stop(&mut around.turn());
        let block = around.port.lend_block().unwrap();
        let _ = give(
            engine,
            &mut around,
            block,
            order(FrameClass::Management, OPEN),
            1,
        );
        let ask = StationCommand::Ask(tickets().ask, ask(UP0));
        let _ = engine.command(ask, &mut around.turn());
        let nothing = StationCommand::Agreement(tickets().agreement, UP0, Agreed::Nothing);
        let _ = engine.command(nothing, &mut around.turn());
        assert_eq!(
            ends(engine, &mut around).0,
            [
                End::Agreed,
                End::Asked(FrameEnd::NotSent(Unsent::Over)),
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
        let _ = station_flowing(&mut *engine).stop(&mut around.turn());
        let came = ends(engine, &mut around).0;
        assert_eq!(came, [End::Frame(FrameEnd::NotSent(Unsent::Over))]);
    });
}

/// The controller's protected management frames and the engine's to one peer take one row of
/// packet numbers and go in it: their receiver has one counter for all.
#[test]
fn protected_management_goes_in_one_row_whoever_wrote_it() {
    running::<StationModel, _>(|run| {
        let mut slot = MaybeUninit::<Station<'_>>::uninit();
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
        let _ = engine.command(
            StationCommand::Ask(tickets().ask, ask(UP0)),
            &mut around.turn(),
        );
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
        timeout: TimeUnits::new(0),
    }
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
                let _ = engine.command(
                    StationCommand::Ask(tickets().ask, ask(UP0)),
                    &mut around.turn(),
                );
            } else {
                around.port.land(&addba(0), meta());
                let _ = engine.received(&mut around.turn());
            }
            let _ = engine.round(&mut around.turn());
            let voice = TxList::Own(VifRole::Station, VOICE);
            assert_eq!(around.port.queue(voice).laid.get(), 1);
            linked(&mut *engine, |peer| {
                let _ = peer.hold(&mut around.turn());
            });
            let block = around.port.lend_block().unwrap();
            let order = order(FrameClass::Null, OPEN);
            let _ = give(engine, &mut around, block, order, 1);
            let _ = open_gate!(station_flowing(&mut *engine), around);
            let _ = engine.round(&mut around.turn());
            let went: Vec<_> = sent(&around).iter().map(|mpdu| mpdu[0]).collect();
            assert_eq!(went, [0x48]);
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
        let _ = engine.command(
            StationCommand::Ask(tickets().ask, ask(UP0)),
            &mut around.turn(),
        );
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
            Agreed::Window(BlockAckWindow::constant::<8>()),
        );
        let _ = engine.command(granted, &mut around.turn());
        assert_eq!(ends(engine, &mut around).0, [End::Agreed]);
        assert_eq!(
            first_sequence(&around, around.port.published().len() - 1),
            2
        );
        assert!(around.told.named.is_empty());
    });
}

/// A negotiation that comes to nothing, also before its request went, ends the TID's rest.
#[test]
fn a_tid_goes_on_after_a_negotiation_that_came_to_nothing() {
    for asked in [true, false] {
        on_open(|engine, mut around| {
            around.net.offer(1, UP0, DESTINATION);
            let _ = engine.offered(&mut around.turn());
            let _ = engine.command(
                StationCommand::Ask(tickets().ask, ask(UP0)),
                &mut around.turn(),
            );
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
        let _ = engine.command(
            StationCommand::Ask(tickets().ask, ask(UP6)),
            &mut around.turn(),
        );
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
            Agreed::Window(BlockAckWindow::constant::<8>()),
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

/// The first handshake goes open over a link that is protected and held: its EAPOL goes behind its
/// TID, and no data with it, until the link is let go. One behind data that a hold caught waits
/// with it.
#[test]
fn eapol_goes_on_a_held_link_and_no_data_with_it() {
    let eapol = order(FrameClass::Eapol(UP6, PeerQos::Qos), OPEN);
    running::<StationModel, _>(|run| {
        let mut slot = MaybeUninit::<Station<'_>>::uninit();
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

/// All that goes to a peer without QoS under its key is one row of packet numbers to it, so EAPOL
/// goes behind the data that was numbered before it, whatever its priority.
#[test]
fn eapol_goes_behind_the_data_of_a_peer_without_qos() {
    running::<StationModel, _>(|run| {
        let mut slot = MaybeUninit::<Station<'_>>::uninit();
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
pub(super) fn link_without_qos<'id>(engine: &mut Station<'id>, around: &mut Beside<'id>) {
    let mut data = station_flowing(&mut *engine);
    let PeerPlace::Linked(peer) = data.access_point() else {
        panic!("the access point is linked");
    };
    let _ = peer.unlink(&mut around.turn());
    let PeerPlace::Free(free) = data.access_point() else {
        panic!("its link ended");
    };
    let mut link = station_link(2, HOUR);
    let to = |address| IndividualAddress::new(Eui48::new(address)).unwrap();
    link.link.data.header = DataHeaderTemplate::to_access_point(
        OwnAddress::new(to(STATION)),
        Bssid::new(to(ACCESS_POINT_ADDRESS)).unwrap(),
        PeerQos::NonQos,
        LinkProtection::Ccmp,
    );
    let _ = free.link(link, Carrying::Carrying, &mut around.turn());
}
