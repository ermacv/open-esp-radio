//! What the engine writes itself: a reply of a receive agreement and a BlockAckReq, from its debt to
//! what becomes of it.

use super::client_keys::{key, key_for, linked, on_keyed_clients};
use super::receive::{asks, ciphered, meta, uplink, verified};
use super::*;
use oer_protocols_ieee80211_contracts_lower_mac::RxMeta;

const UP0: WmmUserPriority = WmmUserPriority::UP0;
const VOICE: WmmAccessCategory = WmmAccessCategory::Voice;

type Two<'id> = ApEngine<'id, 2, 3, 8>;
type Beside<'id> = Around<'id, AccessPointModel<2>>;

/// An access point of two open clients, every chain on the air until it is answered.
fn on_clients(act: impl for<'e, 'id> FnOnce(&'e mut Two<'id>, Beside<'id>)) {
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = MaybeUninit::<Two<'_>>::uninit();
        let (engine, around) = access_point(run, &mut slot, 8);
        act(engine, around);
    });
}

/// The chain of `category` on the air ends as `air` says, and the next one is held.
fn ends<'id>(
    engine: &mut Two<'id>,
    around: &mut Beside<'id>,
    category: WmmAccessCategory,
    air: Air,
) {
    around.port.set_air(category, air);
    let _ = engine.transmitted(&mut around.turn());
    around.port.set_air(category, Air::Hold);
}

/// `frame` comes, and the round that is owed behind it is made.
fn hears<'id>(engine: &mut Two<'id>, around: &mut Beside<'id>, frame: &[u8], meta: RxMeta) {
    around.port.land(frame, meta);
    if engine.received(&mut around.turn()) == Rest::Round {
        let _ = engine.round(&mut around.turn());
    }
}

/// `client` says in a Null whether it sleeps.
fn says<'id>(engine: &mut Two<'id>, around: &mut Beside<'id>, client: [u8; 6], sleeps: bool) {
    let null = 0x0148 | if sleeps { 0x1000 } else { 0 };
    hears(engine, around, &uplink(null, client), meta());
}

fn request(client: [u8; 6], tid: u8, timeout: u16) -> Vec<u8> {
    let mut frame = asks(client, timeout);
    frame[27] = frame[27] & !0x3c | tid << 2;
    frame
}

/// The frames of the engine's own that lie in the port.
fn lies(around: &Beside<'_>) -> usize {
    TxList::own(VifRole::AccessPoint)
        .map(|list| around.port.queue(list).laid.get())
        .sum()
}

/// A reply that nobody acknowledges goes as often as its plan says, marked from the second on, and
/// then it is given up: its originator asks again.
#[test]
fn an_unanswered_reply_goes_as_often_as_its_plan_and_no_more() {
    on_clients(|engine, mut around| {
        super::lists::transmissions(&mut around, 3);
        hears(engine, &mut around, &asks(CLIENT_A, 0), meta());
        for _ in 0..3 {
            ends(engine, &mut around, VOICE, Air::NoAck);
        }
        let went = take_own(&mut around);
        assert_eq!(named_own(&went), [(CLIENT_A, Own::Response(0)); 3]);
        assert_eq!(went[0][..2], [0xd0, 0]);
        assert_eq!(went[1][..2], [0xd0, 0x08]);
        assert_eq!(went[1][2..], went[0][2..]);
        assert_eq!(went[2], went[1]);
        assert_eq!(lies(&around), 0);
        assert!(own_frames!(engine, around).is_empty());
        hears(engine, &mut around, &asks(CLIENT_A, 0), meta());
        assert_eq!(own_frames!(engine, around).len(), 1);
        assert!(around.seen.0.is_empty(), "none of it is the network's loss");
    });
}

/// A BlockAckReq that its recipient does not answer is no control frame that is marked, and is
/// asked again when the recipient answers something, once.
#[test]
fn an_unanswered_request_goes_again_when_its_recipient_answers() {
    on_clients(|engine, mut around| {
        super::lists::transmissions(&mut around, 2);
        super::clients::agree(engine, &mut around, 0, 8);
        around.net.offer(1, UP0, CLIENT_A);
        let _ = engine.offered(&mut around.turn());
        for _ in 0..2 {
            ends(engine, &mut around, BEST_EFFORT, Air::NoAck);
        }
        for _ in 0..2 {
            ends(engine, &mut around, BEST_EFFORT, Air::NoAck);
        }
        let went = take_own(&mut around);
        assert_eq!(named_own(&went), [(CLIENT_A, Own::Request(0, 1)); 2]);
        assert_eq!(went[0], went[1], "a control frame has no Retry bit");
        assert!(own_frames!(engine, around).is_empty(), "nobody answers");
        around.net.offer(2, UP0, CLIENT_A);
        let _ = engine.offered(&mut around.turn());
        ends(engine, &mut around, BEST_EFFORT, Air::Ack);
        assert_eq!(
            named_own(&take_own(&mut around)),
            [(CLIENT_A, Own::Request(0, 2))],
            "to the head that the window has now"
        );
        ends(engine, &mut around, BEST_EFFORT, Air::Ack);
        assert!(own_frames!(engine, around).is_empty());
    });
}

/// Who asks is answered at once, asleep or not. A DELBA answers nothing: it waits for the client to
/// listen.
#[test]
fn a_reply_goes_to_a_sleeper_and_a_delba_waits_for_it() {
    on_clients(|engine, mut around| {
        says(engine, &mut around, CLIENT_A, true);
        // It asks, and says that it sleeps on.
        let mut frame = request(CLIENT_A, 0, 1);
        frame[1] |= 0x10;
        hears(engine, &mut around, &frame, meta());
        assert_eq!(
            named_own(&own_frames!(engine, around)),
            [(CLIENT_A, Own::Response(0))]
        );
        around.pass(1_100);
        assert_eq!(engine.due(&mut around.turn()), Rest::Round);
        assert!(own_frames!(engine, around).is_empty(), "it sleeps");
        // It keeps nobody else waiting.
        hears(engine, &mut around, &asks(CLIENT_B, 0), meta());
        assert_eq!(
            named_own(&own_frames!(engine, around)),
            [(CLIENT_B, Own::Response(0))]
        );
        says(engine, &mut around, CLIENT_A, false);
        assert_eq!(
            named_own(&own_frames!(engine, around)),
            [(CLIENT_A, Own::Delba(0))]
        );
    });
}

/// A reply that waits as its client's key is replaced goes under the new one, with a number of its
/// own; and one whose client left goes to nobody.
#[test]
fn a_reply_that_waits_goes_under_the_key_that_is_there() {
    on_keyed_clients(|engine, mut around| {
        let _ = close_gate!(ap_flowing(&mut *engine), around);
        let _ = engine.round(&mut around.turn());
        assert_eq!(around.told.gates, 1);
        hears(
            engine,
            &mut around,
            &ciphered(&asks(CLIENT_A, 0), 1),
            verified(),
        );
        assert_eq!(lies(&around), 1, "it waits for the gate");
        let _ = key!(engine, 0, Installed).renew(key_for(CLIENT_A, 9), &mut around.turn());
        let _ = open_gate!(ap_flowing(&mut *engine), around);
        let went = own_frames!(engine, around);
        assert_eq!(named_own(&went), [(CLIENT_A, Own::Response(0))]);
        assert_eq!(went[0][24..32], [1, 0, 0, 0x20, 0, 0, 0, 0]);
        assert!(around.port.counts().sealed_well());

        let _ = close_gate!(ap_flowing(&mut *engine), around);
        let _ = engine.round(&mut around.turn());
        hears(
            engine,
            &mut around,
            &ciphered(&asks(CLIENT_B, 0), 1),
            verified(),
        );
        assert_eq!(lies(&around), 1);
        let _ = linked!(engine, 1).unlink(&mut around.turn());
        let _ = open_gate!(ap_flowing(&mut *engine), around);
        assert!(own_frames!(engine, around).is_empty());
        assert_eq!(lies(&around), 0);
    });
}

/// A key is not written while a reply under it is on the air, and is as the reply ends.
#[test]
fn a_key_waits_for_the_reply_that_is_on_the_air_under_it() {
    on_keyed_clients(|engine, mut around| {
        let asks = ciphered(&asks(CLIENT_A, 0), 1);
        hears(engine, &mut around, &asks, verified());
        assert_eq!(take_own(&mut around).len(), 1, "it is on the air");
        let _ = key!(engine, 0, Installed).renew(key_for(CLIENT_A, 9), &mut around.turn());
        assert_eq!(around.told.keys.len(), 2, "both clients' first keys");
        ends(engine, &mut around, VOICE, Air::Ack);
        assert_eq!(around.told.keys.len(), 3);
        assert_eq!(around.port.counts().keys_under_air, 0);
    });
}

/// What waited for the gate past its lifetime does not go. An answer is late, and is let go; a DELBA
/// is owed still, and is written anew.
#[test]
fn what_the_gate_outlasted_is_written_anew_but_an_answer() {
    for (timeout, again) in [(0, None), (1, Some(Own::Delba(0)))] {
        on_clients(|engine, mut around| {
            if timeout != 0 {
                hears(engine, &mut around, &request(CLIENT_A, 0, timeout), meta());
                assert_eq!(own_frames!(engine, around).len(), 1);
            }
            let _ = close_gate!(ap_flowing(&mut *engine), around);
            let _ = engine.round(&mut around.turn());
            if timeout == 0 {
                hears(engine, &mut around, &asks(CLIENT_A, 0), meta());
            } else {
                around.pass(1_100);
                let _ = engine.due(&mut around.turn());
                let _ = engine.round(&mut around.turn());
            }
            assert_eq!(lies(&around), 1);
            // A frame of voice lives 500 TU.
            around.pass(512_000);
            let _ = open_gate!(ap_flowing(&mut *engine), around);
            let went = named_own(&own_frames!(engine, around));
            assert_eq!(went, Vec::from_iter(again.map(|again| (CLIENT_A, again))));
            assert_eq!(lies(&around), 0);
        });
    }
}

/// The network is never lent the last buffer: with all the others taken a client is answered.
#[test]
fn a_client_is_answered_while_every_other_buffer_is_taken() {
    on_clients(|engine, mut around| {
        let queue = QueueId::new(Peer::new(1).unwrap(), UP0);
        let taken: Vec<_> = (0..DATA_BUFFERS)
            .map(|_| around.port.lend(queue.list(), FrontLength::ZERO).unwrap())
            .collect();
        around.net.offer(1, UP0, CLIENT_A);
        let _ = engine.offered(&mut around.turn());
        assert_eq!(around.net.offered(), [1], "the last is not the network's");
        hears(engine, &mut around, &asks(CLIENT_A, 0), meta());
        assert_eq!(
            named_own(&own_frames!(engine, around)),
            [(CLIENT_A, Own::Response(0))]
        );
        assert_eq!(around.net.offered(), [1]);
        for room in taken {
            around.port.unused(room);
        }
    });
}

/// The interface stops with a reply that waits: nothing of it is left in the port, and the next
/// run answers what it is asked.
#[test]
fn a_stop_leaves_nothing_that_the_engine_wrote() {
    on_clients(|engine, mut around| {
        let _ = close_gate!(ap_flowing(&mut *engine), around);
        let _ = engine.round(&mut around.turn());
        hears(engine, &mut around, &asks(CLIENT_A, 0), meta());
        assert_eq!(lies(&around), 1);
        let _ = ap_flowing(&mut *engine).stop(&mut around.turn());
        assert_eq!(lies(&around), 0);
        assert_eq!(around.port.buffers_free().get(), MODEL_TX_BUFFERS);
    });
}
