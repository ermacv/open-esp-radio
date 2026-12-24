//! A frame whose buffer is not the port's as it is to go, to be kept or to be
//! written again, which the port's own book excludes: it goes nowhere, is told as
//! lost, and its TID's window moves past it.

use super::receive::on_protected;
use super::renewal::{ends, last_sent, on_an_aggregate, renew};
use super::*;
use crate::queues::QueueId;
use oer_protocols_ieee80211_contracts_lower_mac::FrontLength;

const UP0: WmmUserPriority = WmmUserPriority::UP0;
const LOST: Event = Event::Lost(DataLoss::BufferLost);

fn losses(around: &Around<'_, StationModel>) -> usize {
    around.seen.0.iter().filter(|event| **event == LOST).count()
}

/// The numbers of the BlockAckReqs that went.
fn owed(around: &mut Around<'_, StationModel>) -> Vec<u16> {
    let went = named_own(&take_own(around)).into_iter();
    went.map(|(_, frame)| match frame {
        Own::Request(0, start) => start,
        other => panic!("{other:?}"),
    })
    .collect()
}

/// The renewed key's numbers go to the frames that are still there, without a gap,
/// and the frame that is not has no chance to go under the old one's.
#[test]
fn a_renewal_writes_what_is_there_and_tells_what_is_not() {
    for (stray, goes, head) in [(4, 6, 5), (5, 5, 4)] {
        on_an_aggregate(|engine, mut around| {
            around.net.offer(6, UP0, DESTINATION);
            let _ = engine.offered(&mut around.turn());
            around.port.stray(QueueId::of_tid(UP0).list(), stray);
            renew(engine, &mut around);
            assert_eq!(losses(&around), 0, "the key waits for the air");
            ends(engine, &mut around, Air::Ack);
            assert_eq!(losses(&around), 1);
            // The window waits for no number of a frame that is gone.
            assert_eq!(owed(&mut around), [head]);
            ends(engine, &mut around, Air::Ack);
            assert_eq!(last_sent(&around), [(head, 1, false, Some(goes))]);
        });
    }
}

/// With nothing else that waits, the window moves to the next number.
#[test]
fn a_renewal_that_finds_nothing_moves_the_window_to_the_next_number() {
    on_an_aggregate(|engine, mut around| {
        around.port.stray(QueueId::of_tid(UP0).list(), 4);
        renew(engine, &mut around);
        ends(engine, &mut around, Air::Ack);
        assert_eq!(losses(&around), 1);
        assert_eq!(owed(&mut around), [5]);
        assert_eq!(around.port.published().len(), 1);
    });
}

/// A frame that would be kept for a retry leaves: the others are sent again, and the
/// recipient is told to wait for it no more.
#[test]
fn a_frame_that_would_be_kept_without_its_buffer_is_dropped() {
    on_an_aggregate(|engine, mut around| {
        around.port.stray(QueueId::of_tid(UP0).list(), 0);
        ends(engine, &mut around, Air::NoAck);
        assert_eq!(losses(&around), 1);
        assert_eq!(owed(&mut around), [1], "it goes before the data");
        ends(engine, &mut around, Air::Ack);
        let sent: Vec<_> = last_sent(&around).iter().map(|sent| sent.3).collect();
        assert_eq!(sent, [Some(2), Some(3), Some(4), Some(5)]);
    });
    // One that was acknowledged was delivered, whatever became of its buffer.
    on_an_aggregate(|engine, mut around| {
        around.port.stray(QueueId::of_tid(UP0).list(), 0);
        ends(engine, &mut around, Air::Ack);
        assert_eq!(losses(&around), 0);
        assert_eq!(owed(&mut around), []);
    });
}

/// The head of a list without its buffer does not go: the next frame does, in the same
/// turn.
#[test]
fn a_head_without_its_buffer_gives_its_turn_to_the_next() {
    on_an_aggregate(|engine, mut around| {
        around.net.offer(6, UP0, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        around.port.stray(QueueId::of_tid(UP0).list(), 4);
        ends(engine, &mut around, Air::Ack);
        assert_eq!(losses(&around), 1);
        assert_eq!(last_sent(&around), [(5, 6, false, Some(6))]);
        ends(engine, &mut around, Air::Ack);
        assert_eq!(owed(&mut around), [5]);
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
        around.net.offer(1, UP0, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        assert_eq!(around.port.published().len(), 0, "no buffer is free");
        for room in held {
            around.port.unused(room);
        }
        let _ = engine.offered(&mut around.turn());
        assert_eq!(last_sent(&around), [(0, 1, false, Some(1))]);
    });
}
