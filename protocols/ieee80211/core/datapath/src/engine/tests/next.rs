//! The chain that is ready behind the one on the air: when it goes, and what takes it back. Each case is
//! "ready, then the change, then a whole end".

use super::receive::on_protected;
use super::renewal::{ends, renew};
use super::*;
use crate::events::NextChain::{Held, Missed, Ready, Unanswered, Went as Goes};
use oer_protocols_ieee80211_contracts_lower_mac::FrameSet;

const UP0: WmmUserPriority = WmmUserPriority::UP0;
const VOICE: WmmAccessCategory = WmmAccessCategory::Voice;

type Engine<'r, 'id> = StationEngine<'r, 'id, 8>;

/// The MSDUs of each publication, by name.
fn went(around: &Around<'_, StationModel>) -> Vec<Vec<u32>> {
    let published = around.port.published().iter();
    published
        .map(|went| {
            went.frames
                .iter()
                .filter_map(|frame| named(frame))
                .collect()
        })
        .collect()
}

/// 1 and 2 are on the air under an agreement of two, and 3 and 4 are ready behind them; the others wait
/// at the network.
fn on_ready(test: impl for<'e, 'id> FnOnce(&'e mut Engine<'e, 'id>, Around<'id, StationModel>)) {
    running::<StationModel, _>(|run| {
        let mut slot = MaybeUninit::<RoomOf<Engine<'_, '_>>>::uninit();
        let (engine, mut around) = station(run, &mut slot, 8, 2, HOUR);
        linked(&mut *engine, |peer| agree(peer, UP0, 2, &mut around));
        around.port.set_air(VOICE, Air::Hold);
        // A frame alone goes first: behind its end two lie.
        for id in 0..=9 {
            around.net.offer(id, UP0, DESTINATION);
        }
        let _ = engine.offered(&mut around.turn());
        ends(engine, &mut around, Air::Ack);
        let sent = went(&around);
        assert_eq!(sent.last().unwrap().len(), 2, "{sent:?}");
        assert_eq!(around.seen.2.last(), Some(&Ready));
        around.seen.2.clear();
        around.port.published_mut().clear();
        test(engine, around);
    });
}

/// Behind a chain that was acknowledged whole the ready one goes, before the settlement, and the next
/// lies ready behind it.
#[test]
fn a_ready_chain_goes_behind_a_whole_end_and_the_next_is_made_ready() {
    on_ready(|engine, mut around| {
        ends(engine, &mut around, Air::Ack);
        assert_eq!(went(&around).len(), 1);
        assert_eq!(went(&around)[0].len(), 2);
        let _ = engine.offered(&mut around.turn());
        assert_eq!(around.seen.2, [Goes, Ready]);
    });
}

/// A chain that is not whole, or that nothing answered, takes the ready one back: what it keeps goes
/// first, and the frames that were ready behind it, in their order.
#[test]
fn a_frame_that_was_missed_goes_before_what_was_ready() {
    // Which of the four frames that lie go next: a window of two holds no number past the second behind
    // its head.
    for (air, frames, told, next) in [
        (Air::NoAck, FrameSet::EMPTY, Unanswered, 0..2),
        (Air::Ack, FrameSet::from_bits(0b01), Missed, 1..3),
        (Air::Ack, FrameSet::from_bits(0b10), Missed, 0..1),
    ] {
        on_ready(|engine, mut around| {
            let waited = laid(&around);
            if air == Air::Ack {
                around.port.acknowledge(frames);
            }
            ends(engine, &mut around, air);
            assert_eq!(around.seen.2.first(), Some(&told));
            assert!(!around.seen.2.contains(&Goes));
            assert_eq!(went(&around), [&waited[next]], "{frames:?}");
        });
    }
}

/// What a chain was made of changed as it was ready: the first ends whole, and what goes behind it is
/// made anew by the new word, or does not go.
#[test]
fn a_change_of_what_it_was_made_of_takes_a_ready_chain_back() {
    // The agreement ends: each frame goes alone.
    on_ready(|engine, mut around| {
        linked(&mut *engine, |peer| {
            let _ = peer.tx_agreement_ended(UP0, &mut around.turn());
        });
        ends(engine, &mut around, Air::Ack);
        assert!(!around.seen.2.contains(&Goes));
        assert_eq!(went(&around)[0].len(), 1);
    });
    // The BSS announces another contention; one that says the same takes nothing back.
    for (aifsn, goes) in [(5, false), (0, true)] {
        on_ready(|engine, mut around| {
            let plane = &mut engine.parts.0.plane;
            let mut bss = *plane.bss();
            if !goes {
                bss.edca = crate::plane::tests::best_effort_set(aifsn, 5, 10);
            }
            plane.follow(bss, &mut around.port);
            ends(engine, &mut around, Air::Ack);
            assert_eq!(around.seen.2.contains(&Goes), goes);
            assert_eq!(went(&around)[0].len(), 2, "it goes all the same");
            let started = around.port.published()[0].aifsn.get();
            assert_eq!(started == aifsn, !goes);
        });
    }
    // The link ends: nothing goes.
    on_ready(|engine, mut around| {
        let mut data = station_flowing(&mut *engine);
        let PeerPlace::Linked(peer) = data.access_point() else {
            panic!("the access point is linked");
        };
        let _ = peer.unlink(&mut around.turn());
        ends(engine, &mut around, Air::Ack);
        assert!(went(&around).is_empty());
        assert!(around.seen.2.is_empty());
    });
}

/// A link that is held lets nothing go: the ready chain stays, and goes no more by its word when the
/// link is let go behind the end.
#[test]
fn a_held_link_lets_no_ready_chain_go() {
    on_ready(|engine, mut around| {
        linked(&mut *engine, |peer| {
            let _ = peer.hold(&mut around.turn());
        });
        ends(engine, &mut around, Air::Ack);
        assert_eq!(around.seen.2, [Held]);
        assert_eq!(went(&around).len(), 0);
        linked(&mut *engine, |peer| {
            let _ = peer.release(&mut around.turn());
        });
        assert_eq!(went(&around).len(), 1, "published anew");
    });
}

/// A more important category takes nothing back: its frame goes at once on its own hardware queue, and
/// the ready chain behind its own chain's end.
#[test]
fn a_higher_category_goes_beside_a_ready_chain() {
    on_ready(|engine, mut around| {
        around.net.offer(50, WmmUserPriority::UP6, DESTINATION);
        let _ = engine.offered(&mut around.turn());
        assert_eq!(went(&around), [[50]]);
        ends(engine, &mut around, Air::Ack);
        assert!(around.seen.2.contains(&Goes));
        assert_eq!(went(&around)[1].len(), 2);
    });
}

/// A key is renewed under a ready chain: what goes behind the end is sealed by the new one, under its
/// own numbers.
#[test]
fn a_renewed_key_takes_a_ready_chain_back() {
    on_protected(|engine, mut around| {
        for id in 1..=3 {
            around.net.offer(id, UP0, DESTINATION);
        }
        let _ = engine.offered(&mut around.turn());
        assert_eq!(around.seen.2, [Ready]);
        renew(engine, &mut around);
        ends(engine, &mut around, Air::Ack);
        assert!(!around.seen.2.contains(&Goes), "{:?}", around.seen.2);
        assert_eq!(around.port.published().len(), 2);
        assert!(around.port.counts().sealed_well());
    });
}
