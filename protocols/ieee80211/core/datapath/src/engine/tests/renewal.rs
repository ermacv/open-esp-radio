//! A pairwise key put in the place of the link's, which goes on: what came
//! under the old key is taken under its numbers, what is still to be sent goes
//! under the new one's, and the agreements of both directions stay.

use super::receive::{
    IPV4, agreed, agreement_writes, ciphered, data, delba_frame, meta, on_protected, qos_data,
    refusals, tags, verified,
};
use super::*;
use oer_portable_values_bounded::Index;
use oer_protocols_ieee80211_contracts_lower_mac::{ChainKey, FrameSet, PairwiseAt};
use oer_protocols_ieee80211_testing_model::{Fault, Stamp};
use oer_protocols_ieee80211_wire::block_ack::frame::DelbaInitiator;
use oer_protocols_ieee80211_wire::frame::FrameControlFields;

const UP0: WmmUserPriority = WmmUserPriority::UP0;

type Engine<'r, 'id> = StationEngine<'r, 'id, 8>;

pub(super) fn renew<'id>(engine: &mut Engine<'_, 'id>, around: &mut Around<'id, StationModel>) {
    linked(engine, |peer| {
        let KeyPlace::Installed(installed) = peer.key() else {
            panic!("a key is installed and no write waits");
        };
        let _ = installed.renew(new_key(2), &mut around.turn());
    });
}

/// The chain on the air ends as `air` says, and the next one is held.
pub(super) fn ends<'id, const LENT: usize>(
    engine: &mut StationEngine<'_, 'id, LENT>,
    around: &mut Around<'id, StationModel>,
    air: Air,
) {
    around.port.set_air(BEST_EFFORT, air);
    let _ = engine.transmitted(&mut around.turn());
    around.port.set_air(BEST_EFFORT, Air::Hold);
}

fn hears<'id>(
    engine: &mut Engine<'_, 'id>,
    around: &mut Around<'id, StationModel>,
    frames: &[Vec<u8>],
) {
    for frame in frames {
        around.port.land(frame, verified());
    }
    let _ = engine.received(&mut around.turn());
}

/// A sent frame: its Sequence Number, its packet number, whether it is a
/// retry, and its MSDU's name.
pub(super) fn sent(frame: &[u8]) -> (u16, u8, bool, Option<u32>) {
    let control = FrameControlFields::from_bytes([frame[0], frame[1]]);
    assert!(control.protected());
    let sequence = SequenceNumber::from_sequence_control(
        oer_protocols_ieee80211_wire::sequence::SequenceControl::from_bytes([frame[22], frame[23]]),
    );
    (sequence.get(), frame[26], control.retry(), named(frame))
}

pub(super) fn last_sent(around: &Around<'_, StationModel>) -> Vec<(u16, u8, bool, Option<u32>)> {
    let last = around.port.published().last().unwrap();
    last.frames.iter().map(|frame| sent(frame)).collect()
}

/// An aggregate of the MSDUs 1 to 4 on the air under the first key, and 5 laid
/// beside it, under an agreement of eight.
pub(super) fn on_an_aggregate(
    test: impl for<'e, 'id> FnOnce(&'e mut Engine<'e, 'id>, Around<'id, StationModel>),
) {
    on_protected(|engine, mut around| {
        linked(&mut *engine, |peer| {
            agree(peer, UP0, 8, &mut around);
            let _ = peer.hold(&mut around.turn());
        });
        for id in 1..=4 {
            around.net.offer(id, UP0, DESTINATION);
        }
        let _ = engine.offered(&mut around.turn());
        linked(&mut *engine, |peer| {
            let _ = peer.release(&mut around.turn());
        });
        assert_eq!(
            last_sent(&around),
            [
                (0, 1, false, Some(1)),
                (1, 2, false, Some(2)),
                (2, 3, false, Some(3)),
                (3, 4, false, Some(4))
            ]
        );
        around.net.offer(5, UP0, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        assert!(
            mpdu_of(&around, 5).is_some(),
            "5 was laid under the first key"
        );
        test(engine, around);
    });
}

/// What waited behind a hole goes to the network as the renewal is asked, in its
/// order and with what the ring still holds, before the old key leaves; the
/// agreement goes on under the new key from after it.
#[test]
fn what_waited_in_a_window_is_delivered_before_the_old_key_leaves() {
    on_protected(|engine, mut around| {
        agreed(&mut *engine, &mut around, 100);
        around.net.offer(1, UP0, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        hears(
            engine,
            &mut around,
            &[
                ciphered(&qos_data(101, 1), 200),
                ciphered(&qos_data(103, 3), 202),
            ],
        );
        assert_eq!(tags(&around), []);
        around
            .port
            .land(&ciphered(&qos_data(105, 5), 204), verified());
        renew(engine, &mut around);
        assert_eq!(tags(&around), [1, 3, 5]);
        assert_eq!(key_writes(&around), [true], "the old key is still there");
        assert_eq!(key_ends(&around), [KeyWritten::Installed]);
        assert_eq!(engine.rx_held().1, 0);

        ends(engine, &mut around, Air::Ack);
        assert_eq!(key_writes(&around), [true, false, true]);
        assert_eq!(
            key_ends(&around),
            [
                KeyWritten::Installed,
                KeyWritten::Removed,
                KeyWritten::Installed
            ]
        );
        assert_eq!(agreement_writes(&around), [(0, true)], "it was not ended");
        // The new key's numbers begin anew; the window begins after 105 and
        // orders what follows.
        hears(
            engine,
            &mut around,
            &[
                ciphered(&qos_data(106, 6), 1),
                ciphered(&qos_data(108, 8), 3),
            ],
        );
        assert_eq!(tags(&around), [1, 3, 5, 6]);
        hears(engine, &mut around, &[ciphered(&qos_data(107, 7), 2)]);
        assert_eq!(tags(&around), [1, 3, 5, 6, 7, 8]);
    });
}

/// A frame of the old key that lands after the asking is judged by no numbers:
/// neither the old key's, which leaves, nor the new one's.
#[test]
fn a_frame_of_the_old_key_after_the_asking_is_refused() {
    on_protected(|engine, mut around| {
        around.net.offer(1, UP0, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        renew(engine, &mut around);
        hears(engine, &mut around, &[ciphered(&data(1, IPV4, 1), 200)]);
        around
            .port
            .land(&ciphered(&data(2, IPV4, 2), 201), verified());
        ends(engine, &mut around, Air::Ack);
        hears(engine, &mut around, &[ciphered(&data(3, IPV4, 3), 1)]);
        assert_eq!(tags(&around), [3]);
    });
}

/// A frame that runs as its key is replaced lands after the new one was written, verified
/// under the old one: it moves no number of the new key, whose first frame is taken.
/// One that lay in the ring meanwhile is the same.
#[test]
fn a_frame_that_ran_at_the_write_moves_no_number_of_the_new_key() {
    on_protected(|engine, mut around| {
        around.net.offer(1, UP0, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        renew(engine, &mut around);
        let old = |tag, number| ciphered(&qos_data(u16::from(tag), tag), number);
        around.port.land(&old(1, 200), verified());
        let _ = around.port.begin_protected(&old(2, 201), meta());
        ends(engine, &mut around, Air::Ack);
        assert_eq!(key_writes(&around), [true, false, true]);
        around.port.end_protected();
        let _ = engine.received(&mut around.turn());
        assert_eq!(tags(&around), []);
        hears(engine, &mut around, &[ciphered(&qos_data(3, 3), 1)]);
        assert_eq!(tags(&around), [3]);
        assert_eq!(refusals(engine).earlier_key, 2);
        assert_eq!(refusals(engine).replayed, 0);
    });
}

/// The key that sealed the last chain, as the port knows it.
fn last_key(around: &Around<'_, StationModel>) -> Option<Stamp> {
    let sealed = around.port.published().last().unwrap().sealed.unwrap();
    assert_eq!(
        (sealed.role, sealed.key),
        (
            VifRole::Station,
            ChainKey::Pairwise(PairwiseAt::at(Index::<1>::FIRST))
        )
    );
    sealed.stamp
}

/// A key replaced between a frame's lay and its start: the frame goes under the key whose packet
/// number it has, or not at all. One that the rewrite reached goes under the new key; one that
/// it did not has a number of the old key, so it joins no chain of the new one and goes in none
/// of its own: it is withdrawn, told as left behind, and the window moves past it.
#[test]
fn a_frame_that_the_rewrite_did_not_reach_goes_under_no_key() {
    on_an_aggregate(|engine, mut around| {
        let old = last_key(&around);
        renew(engine, &mut around);
        around.port.fault(Fault::RewriteMissesTheLast);
        around.port.acknowledge(FrameSet::from_bits(0b0101));
        ends(engine, &mut around, Air::Ack);
        // What was kept of the aggregate goes, and 5 beside it does not.
        assert_eq!(
            last_sent(&around),
            [(1, 1, true, Some(2)), (3, 2, true, Some(4))]
        );
        let new = last_key(&around);
        assert_ne!(new, old);
        assert_eq!(new, around.port.pairwise_installed());
        assert!(mpdu_of(&around, 5).is_some(), "it waits, as it was laid");
        ends(engine, &mut around, Air::Ack);
        assert_eq!(around.port.published().len(), 3, "nothing of it goes");
        assert!(mpdu_of(&around, 5).is_none());
        assert_eq!(lost(&around), 1);
        assert!(around.port.counts().sealed_well());
        assert_eq!(
            named_own(&take_own(&mut around)),
            [(ACCESS_POINT_ADDRESS, Own::Request(0, 5))]
        );
        ends(engine, &mut around, Air::Ack);
        // The next MSDU goes on under the new key.
        around.net.offer(6, UP0, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        assert_eq!(last_sent(&around), [(5, 3, false, Some(6))]);
        assert_eq!(last_key(&around), new);
    });
}

/// How many frames were told as left behind.
fn lost(around: &Around<'_, StationModel>) -> usize {
    let left = |event: &&Event| **event == Event::Lost(DataLoss::LeftBehind);
    around.seen.0.iter().filter(left).count()
}

/// An aggregate half acknowledged before the renewal: its rest goes after it
/// under the new key, each frame with the next of that key's packet numbers, its
/// own Sequence Number and its Retry bit, and the frame laid beside it with them.
/// Nothing is lost, and the peer's window needs no BlockAckReq.
#[test]
fn the_rest_of_an_aggregate_goes_under_the_new_key_with_its_old_sequence_numbers() {
    on_an_aggregate(|engine, mut around| {
        renew(engine, &mut around);
        assert_eq!(key_writes(&around), [true], "the aggregate is on the air");
        around.port.acknowledge(FrameSet::from_bits(0b0101));
        ends(engine, &mut around, Air::Ack);
        assert_eq!(key_writes(&around), [true, false, true]);
        assert_eq!(around.port.published().len(), 2);
        assert_eq!(
            last_sent(&around),
            [
                (1, 1, true, Some(2)),
                (3, 2, true, Some(4)),
                (4, 3, false, Some(5))
            ]
        );
        assert_eq!(around.port.counts().keys_under_air, 0);
        assert!(
            !around
                .seen
                .0
                .iter()
                .any(|event| matches!(event, Event::Lost(_))),
            "nothing is lost"
        );
        assert!(take_own(&mut around).is_empty());
        // The next MSDU goes on from both counters.
        ends(engine, &mut around, Air::Ack);
        around.net.offer(6, UP0, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        assert_eq!(last_sent(&around), [(5, 4, false, Some(6))]);
    });
}

/// The access point ends its own agreements in the midst of the renewal, before
/// it is asked for or while the old key's chain is still on the air: its DELBA is
/// followed as any other, and its data goes on in singles under the new key.
#[test]
fn an_access_points_delba_in_the_midst_of_a_renewal_ends_its_agreement() {
    for asked in [false, true] {
        on_protected(|engine, mut around| {
            agreed(&mut *engine, &mut around, 100);
            around.net.offer(1, UP0, DESTINATION);
            let _ = engine.offered(&mut around.turn());
            hears(engine, &mut around, &[ciphered(&qos_data(101, 1), 200)]);
            if asked {
                renew(engine, &mut around);
                assert!(key_waits(engine));
            }
            around
                .port
                .land(&delba_frame(DelbaInitiator::Originator), meta());
            let _ = engine.received(&mut around.turn());
            assert_eq!(agreement_writes(&around), [(0, true), (0, false)]);
            assert_eq!(tags(&around), [1], "what waited was delivered");
            if !asked {
                renew(engine, &mut around);
            }
            ends(engine, &mut around, Air::Ack);
            assert_eq!(key_writes(&around), [true, false, true]);
            // No window holds 103 back.
            hears(
                engine,
                &mut around,
                &[
                    ciphered(&qos_data(103, 3), 1),
                    ciphered(&qos_data(105, 5), 2),
                ],
            );
            assert_eq!(tags(&around), [1, 3, 5]);
            assert!(
                own_frames!(engine, around).is_empty(),
                "a DELBA is not answered"
            );
        });
    }
}

/// It ends the station's agreement too, while the key is being replaced: what of the aggregate was
/// not acknowledged is not sent again, under the new key neither, and what was never sent goes alone.
#[test]
fn a_transmit_agreement_ended_in_the_midst_of_a_renewal_leaves_nothing_that_was_sent() {
    on_an_aggregate(|engine, mut around| {
        renew(engine, &mut around);
        linked(&mut *engine, |peer| {
            let _ = peer.tx_agreement_ended(UP0, &mut around.turn());
        });
        around.port.acknowledge(FrameSet::from_bits(0b0101));
        ends(engine, &mut around, Air::Ack);
        assert_eq!(last_sent(&around), [(4, 1, false, Some(5))]);
        ends(engine, &mut around, Air::Ack);
        assert!(laid(&around).is_empty());
        let lost = around.seen.0.iter();
        let lost = lost.filter(|event| matches!(event, Event::Lost(_)));
        assert!(lost.eq(&[Event::Lost(DataLoss::LeftBehind); 2]));
    });
}

/// A removal without a next key is as it was: the agreement ends, what it
/// retained goes back, and what waits to be sent is left behind.
#[test]
fn a_removal_without_a_next_key_ends_the_agreements() {
    on_an_aggregate(|engine, mut around| {
        agreed(&mut *engine, &mut around, 100);
        hears(engine, &mut around, &[ciphered(&qos_data(101, 1), 200)]);
        let _ = remove_key(&mut *engine, &mut around);
        assert_eq!(agreement_writes(&around), [(0, true), (0, false)]);
        around.port.acknowledge(FrameSet::from_bits(0b0101));
        ends(engine, &mut around, Air::Ack);
        assert_eq!(tags(&around), []);
        assert_eq!(key_writes(&around), [true, false]);
        let lost = around
            .seen
            .0
            .iter()
            .filter(|event| **event == Event::Lost(DataLoss::LeftBehind));
        assert_eq!(lost.count(), 3);
        assert_eq!(take_own(&mut around).len(), 1);
        assert_eq!(around.port.published().len(), 1);
    });
}

/// A key that an open link holds is renewed: a frame of it that waits has a number of nobody's,
/// stays as it was laid and goes open.
#[test]
fn a_renewal_on_an_open_link_leaves_its_frames_as_they_are() {
    super::receive::on_open(|engine, mut around| {
        let _ = install_key(&mut *engine, &mut around, 1);
        for id in 1..=2 {
            around.net.offer(id, UP0, DESTINATION);
        }
        let _ = engine.offered(&mut around.turn());
        let waits = mpdu_of(&around, 2).expect("2 is laid behind the chain of 1");
        renew(engine, &mut around);
        ends(engine, &mut around, Air::Ack);
        assert_eq!(key_writes(&around), [true, false, true]);
        let went = around.port.published();
        let went: Vec<_> = went
            .iter()
            .map(|went| (went.sealed, &went.frames))
            .collect();
        assert_eq!(went.len(), 2);
        assert_eq!(went[1], (None, &[waits].to_vec()));
        assert!(around.port.counts().sealed_well());
    });
}

/// A frame that no buffer is free for draws no number: the frame that goes after it
/// waited has the next one.
#[test]
fn a_frame_that_waits_for_a_buffer_draws_no_packet_number() {
    on_protected(|engine, mut around| {
        let held: Vec<_> = (0..MODEL_TX_BUFFERS)
            .map(|_| {
                let queue = QueueId::of_tid(WmmUserPriority::UP1);
                let lent = around.port.lend(queue.list(), FrontLength::ZERO);
                lent.expect("a buffer is free")
            })
            .collect();
        around.net.offer(1, WmmUserPriority::UP0, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        assert_eq!(around.port.published().len(), 0, "no buffer is free");
        for room in held {
            around.port.unused(room);
        }
        let _ = engine.offered(&mut around.turn());
        assert_eq!(last_sent(&around), [(0, 1, false, Some(1))]);
    });
}
