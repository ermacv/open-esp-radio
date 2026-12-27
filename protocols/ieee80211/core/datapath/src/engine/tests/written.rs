//! What the engine writes itself: a reply of a receive agreement and a BlockAckReq, from its debt to
//! what becomes of it.

use super::client_keys::{key, key_for, linked, on_keyed_clients};
use super::receive::{asks, ciphered, meta, uplink, verified};
use super::*;
use oer_protocols_ieee80211_contracts_lower_mac::RxMeta;
use oer_protocols_ieee80211_wire::station_beacon::BufferedTraffic;

const UP0: WmmUserPriority = WmmUserPriority::UP0;
const VOICE: WmmAccessCategory = WmmAccessCategory::Voice;

type Two<'r, 'id> = ApEngine<'r, 'id, 2, 3, 8>;
type Beside<'id> = Around<'id, AccessPointModel<2>>;

/// An access point of two open clients, every chain on the air until it is answered.
fn on_clients(act: impl for<'e, 'id> FnOnce(&'e mut Two<'e, 'id>, Beside<'id>)) {
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = MaybeUninit::<RoomOf<Two<'_, '_>>>::uninit();
        let (engine, around) = access_point(run, &mut slot, 8);
        act(engine, around);
    });
}

/// The chain of `category` on the air ends as `air` says, and the next one is held.
fn ends<'id>(
    engine: &mut Two<'_, 'id>,
    around: &mut Beside<'id>,
    category: WmmAccessCategory,
    air: Air,
) {
    around.port.set_air(category, air);
    let _ = engine.transmitted(&mut around.turn());
    around.port.set_air(category, Air::Hold);
}

/// `frame` comes, and the round that is owed behind it is made.
fn hears<'id>(engine: &mut Two<'_, 'id>, around: &mut Beside<'id>, frame: &[u8], meta: RxMeta) {
    around.port.land(frame, meta);
    if engine.received(&mut around.turn()) == Rest::Round {
        let _ = engine.round(&mut around.turn());
    }
}

/// `client` says in a Null whether it sleeps.
fn says<'id>(engine: &mut Two<'_, 'id>, around: &mut Beside<'id>, client: [u8; 6], sleeps: bool) {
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

/// How often a frame of the engine's own goes that nobody acknowledges: dot11ShortRetryLimit.
const LIMIT: usize = 7;

/// A reply that nobody acknowledges goes as often as its plan says, whatever the policy gives data,
/// marked from the second on, and then it is given up: its originator asks again.
#[test]
fn an_unanswered_reply_goes_as_often_as_its_plan_and_no_more() {
    on_clients(|engine, mut around| {
        super::lists::transmissions(engine, 3);
        hears(engine, &mut around, &asks(CLIENT_A, 0), meta());
        for _ in 0..LIMIT {
            ends(engine, &mut around, VOICE, Air::NoAck);
        }
        let went = take_own(&mut around);
        assert_eq!(named_own(&went), [(CLIENT_A, Own::Response(0)); LIMIT]);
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

/// A BlockAckReq that nobody answered goes again once its recipient is there: it answers a reply of
/// the engine's, or a frame of its own is taken. On a link with nothing to send it would keep its
/// hole for good.
#[test]
fn an_unanswered_request_goes_again_on_a_quiet_link() {
    for answers in [true, false] {
        on_clients(|engine, mut around| {
            super::lists::transmissions(engine, 1);
            super::clients::agree(engine, &mut around, 0, 8);
            around.net.offer(1, UP0, CLIENT_A);
            let _ = engine.offered(&mut around.turn());
            for _ in 0..1 + LIMIT {
                ends(engine, &mut around, BEST_EFFORT, Air::NoAck);
            }
            assert_eq!(take_own(&mut around).len(), LIMIT);
            // Another's frame says nothing of it.
            hears(engine, &mut around, &uplink(0x0108, CLIENT_B), meta());
            assert!(own_frames!(engine, around).is_empty());
            if answers {
                hears(engine, &mut around, &asks(CLIENT_A, 0), meta());
                assert_eq!(
                    named_own(&own_frames!(engine, around)),
                    [(CLIENT_A, Own::Response(0)), (CLIENT_A, Own::Request(0, 1))]
                );
            } else {
                hears(engine, &mut around, &uplink(0x0108, CLIENT_A), meta());
                assert_eq!(
                    named_own(&own_frames!(engine, around)),
                    [(CLIENT_A, Own::Request(0, 1))]
                );
            }
        });
    }
}

/// A BlockAckReq that its recipient does not answer is no control frame that is marked, and is
/// asked again when the recipient answers something, once.
#[test]
fn an_unanswered_request_goes_again_when_its_recipient_answers() {
    on_clients(|engine, mut around| {
        super::lists::transmissions(engine, 2);
        super::clients::agree(engine, &mut around, 0, 8);
        around.net.offer(1, UP0, CLIENT_A);
        let _ = engine.offered(&mut around.turn());
        // The data by the policy's plan, and then the request by its own.
        for _ in 0..2 + LIMIT {
            ends(engine, &mut around, BEST_EFFORT, Air::NoAck);
        }
        let went = take_own(&mut around);
        assert_eq!(named_own(&went), [(CLIENT_A, Own::Request(0, 1)); LIMIT]);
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

/// What the engine writes rests with its link: neither an answer nor a DELBA goes to a client that
/// sleeps, and it keeps nobody else waiting.
#[test]
fn what_is_owed_to_a_sleeper_waits_for_its_waking() {
    for (timeout, owed) in [(0, Own::Response(0)), (1, Own::Delba(0))] {
        on_clients(|engine, mut around| {
            if timeout == 0 {
                says(engine, &mut around, CLIENT_A, true);
                // It asks, and says that it sleeps on.
                let mut frame = request(CLIENT_A, 0, timeout);
                frame[1] |= 0x10;
                hears(engine, &mut around, &frame, meta());
            } else {
                hears(engine, &mut around, &request(CLIENT_A, 0, timeout), meta());
                assert_eq!(own_frames!(engine, around).len(), 1);
                says(engine, &mut around, CLIENT_A, true);
                around.pass(1_100);
                assert_eq!(engine.due(&mut around.turn()), Rest::Round);
            }
            assert!(own_frames!(engine, around).is_empty(), "it sleeps");
            hears(engine, &mut around, &asks(CLIENT_B, 0), meta());
            assert_eq!(
                named_own(&own_frames!(engine, around)),
                [(CLIENT_B, Own::Response(0))]
            );
            says(engine, &mut around, CLIENT_A, false);
            assert_eq!(named_own(&own_frames!(engine, around)), [(CLIENT_A, owed)]);
        });
    }
}

/// What `client`'s beacon says of it.
fn waits<'id>(engine: &Two<'_, 'id>, around: &Beside<'id>, client: u8) -> BufferedTraffic {
    buffered(engine, &around.port, Peer::new(client).unwrap())
}

/// A client that sleeps and lives on its polls is told by its beacon that a reply waits, and a poll
/// brings that one, before the data that waits beside it: it says that more does, goes again after a
/// miss, and is the poll's one answer.
#[test]
fn a_poll_brings_a_sleeper_the_reply_that_it_is_owed() {
    for (timeout, owed) in [(0, Own::Response(0)), (1, Own::Delba(0))] {
        for data in [false, true] {
            on_clients(|engine, mut around| {
                if timeout == 0 {
                    let mut frame = request(CLIENT_A, 0, timeout);
                    frame[1] |= 0x10;
                    says(engine, &mut around, CLIENT_A, true);
                    assert_eq!(waits(engine, &around, 0), BufferedTraffic::Clear);
                    hears(engine, &mut around, &frame, meta());
                } else {
                    hears(engine, &mut around, &request(CLIENT_A, 0, timeout), meta());
                    assert_eq!(own_frames!(engine, around).len(), 1);
                    says(engine, &mut around, CLIENT_A, true);
                    around.pass(1_100);
                    let _ = engine.due(&mut around.turn());
                }
                if data {
                    around.net.offer(1, WmmUserPriority::UP6, CLIENT_A);
                    let _ = engine.offered(&mut around.turn());
                }
                assert!(take_own(&mut around).is_empty(), "it sleeps");
                assert_eq!(waits(engine, &around, 0), BufferedTraffic::Buffered);
                super::sleep::polls(engine, &mut around);
                ends(engine, &mut around, VOICE, Air::NoAck);
                ends(engine, &mut around, VOICE, Air::Ack);
                let went = take_own(&mut around);
                assert_eq!(named_own(&went), [(CLIENT_A, owed); 2]);
                let more = if data { 0x20 } else { 0 };
                assert_eq!(went[0][1], more);
                assert_eq!(went[1][1], more | 0x08, "again");
                assert_eq!(super::sleep::sent(&around).len(), 0, "one frame a poll");
                let left = if data {
                    BufferedTraffic::Buffered
                } else {
                    BufferedTraffic::Clear
                };
                assert_eq!(waits(engine, &around, 0), left);
                super::sleep::polls(engine, &mut around);
                // The next brings the data, or a Null that says that nothing waits.
                let next = if data { std::vec![1] } else { std::vec![] };
                assert_eq!(super::sleep::sent(&around), [(next, false, false)]);
            });
        }
    }
}

/// A reply that nobody answers and the data of its category take turns: a client that asks and is
/// gone costs the others one attempt between two of their frames, and not a whole plan.
#[test]
fn a_reply_that_missed_goes_behind_the_data_that_waits() {
    on_clients(|engine, mut around| {
        for id in 1..=3 {
            around.net.offer(id, WmmUserPriority::UP6, CLIENT_B);
        }
        hears(engine, &mut around, &asks(CLIENT_A, 0), meta());
        let _ = engine.offered(&mut around.turn());
        let mut went = Vec::new();
        while went.len() < LIMIT + 3 {
            let frame = around
                .port
                .published_mut()
                .pop()
                .expect("a chain is out")
                .frames;
            let reply = frame[0][0] == 0xd0;
            went.push(reply);
            let air = if reply { Air::NoAck } else { Air::Ack };
            ends(engine, &mut around, VOICE, air);
        }
        let expected = [
            true, false, true, false, true, false, true, true, true, true,
        ];
        assert_eq!(went, expected);
    });
}

/// A DELBA whose client falls asleep between two attempts is taken back into its debt, which keeps
/// nobody's answer waiting, and is written anew as the client wakes.
#[test]
fn a_frame_that_missed_rests_while_its_client_sleeps() {
    on_clients(|engine, mut around| {
        super::lists::transmissions(engine, 3);
        hears(engine, &mut around, &request(CLIENT_A, 0, 1), meta());
        assert_eq!(own_frames!(engine, around).len(), 1);
        around.pass(1_100);
        let _ = engine.due(&mut around.turn());
        let _ = engine.round(&mut around.turn());
        assert_eq!(take_own(&mut around).len(), 1, "the first attempt");
        says(engine, &mut around, CLIENT_A, true);
        ends(engine, &mut around, VOICE, Air::NoAck);
        assert!(take_own(&mut around).is_empty(), "it sleeps");
        assert_eq!(lies(&around), 0);
        hears(engine, &mut around, &asks(CLIENT_B, 0), meta());
        assert_eq!(
            named_own(&own_frames!(engine, around)),
            [(CLIENT_B, Own::Response(0))]
        );
        says(engine, &mut around, CLIENT_A, false);
        let went = own_frames!(engine, around);
        assert_eq!(named_own(&went), [(CLIENT_A, Own::Delba(0))]);
        assert_eq!(went[0][1] & 0x08, 0, "of a number of its own");
    });
}

/// What was written and lies as it is needed no more does not go: a DELBA whose client asked anew,
/// and an acceptance whose agreement its client ended.
#[test]
fn a_reply_that_is_needed_no_more_does_not_go() {
    for delba in [true, false] {
        on_clients(|engine, mut around| {
            if delba {
                hears(engine, &mut around, &request(CLIENT_A, 0, 1), meta());
                assert_eq!(own_frames!(engine, around).len(), 1);
            }
            let _ = close_gate!(ap_flowing(&mut *engine), around);
            let _ = engine.round(&mut around.turn());
            if delba {
                around.pass(1_100);
                let _ = engine.due(&mut around.turn());
                let _ = engine.round(&mut around.turn());
                assert_eq!(lies(&around), 1);
                hears(engine, &mut around, &request(CLIENT_A, 0, 0), meta());
            } else {
                hears(engine, &mut around, &request(CLIENT_A, 0, 0), meta());
                assert_eq!(lies(&around), 1);
                // Its originator ends it.
                let mut frame = request(CLIENT_A, 0, 0);
                frame.truncate(24);
                frame.extend([3, 2, 0, 0x08, 37, 0]);
                hears(engine, &mut around, &frame, meta());
            }
            let _ = open_gate!(ap_flowing(&mut *engine), around);
            let went = named_own(&own_frames!(engine, around));
            let expected = delba.then_some((CLIENT_A, Own::Response(0)));
            assert_eq!(went, Vec::from_iter(expected));
        });
    }
}

/// A station's link is held for an absence: an answer that lies and an agreement that runs out rest
/// until its release. A frame between, its Power Management bit clear, would tell the access point
/// that the station is awake.
#[test]
fn a_held_link_answers_nothing_until_its_release() {
    super::receive::on_open(|engine, mut around| {
        let addba = |timeout: u16| {
            let mut frame = super::receive::addba(0);
            frame[29..31].copy_from_slice(&timeout.to_le_bytes());
            frame
        };
        // Laid behind a shut gate, and then held.
        let _ = close_gate!(station_flowing(&mut *engine), around);
        let _ = engine.round(&mut around.turn());
        around.port.land(&addba(1), meta());
        let _ = engine.received(&mut around.turn());
        let _ = engine.round(&mut around.turn());
        let own = TxList::Own(
            VifRole::Station,
            crate::queues::OwnList::Home(TxContender::Category(VOICE)),
        );
        assert_eq!(around.port.queue(own).laid.get(), 1);
        super::linked(engine, |peer| {
            let _ = peer.hold(&mut around.turn());
        });
        let _ = open_gate!(station_flowing(&mut *engine), around);
        assert!(own_frames!(engine, around).is_empty());
        super::linked(engine, |peer| {
            let _ = peer.release(&mut around.turn());
        });
        let went = named_own(&own_frames!(engine, around));
        assert_eq!(went, [(ACCESS_POINT_ADDRESS, Own::Response(0))]);
        // The agreement runs out while the link is held.
        super::linked(engine, |peer| {
            let _ = peer.hold(&mut around.turn());
        });
        around.pass(1_100);
        let _ = engine.due(&mut around.turn());
        let _ = engine.round(&mut around.turn());
        assert!(own_frames!(engine, around).is_empty());
        super::linked(engine, |peer| {
            let _ = peer.release(&mut around.turn());
        });
        let went = named_own(&own_frames!(engine, around));
        assert_eq!(went, [(ACCESS_POINT_ADDRESS, Own::Delba(0))]);
    });
}

/// A reply that waits as its client's key is replaced goes under the new one, with a number of its
/// own; and one whose client left goes to nobody.
#[test]
fn a_reply_that_waits_goes_under_the_key_that_is_there() {
    on_keyed_clients(|engine, mut around| {
        let _ = close_gate!(ap_flowing(&mut *engine), around);
        let _ = engine.round(&mut around.turn());
        assert_eq!(engine.gate.is(), GateIs::Shut);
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
        assert_eq!(key_ends(&around).len(), 2, "both clients' first keys");
        ends(engine, &mut around, VOICE, Air::Ack);
        assert_eq!(key_ends(&around).len(), 4, "one goes and one comes");
        assert_eq!(around.port.counts().keys_under_air, 0);
    });
}

/// What waits for the gate lies there as long as it is needed: it asks for no moment, and goes as
/// the gate opens.
#[test]
fn what_is_owed_outlasts_a_shut_gate() {
    for (timeout, owed) in [(0, Own::Response(0)), (1, Own::Delba(0))] {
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
            assert_eq!(engine.deadline(), None);
            around.pass(5_000_000);
            let _ = open_gate!(ap_flowing(&mut *engine), around);
            let went = own_frames!(engine, around);
            assert_eq!(named_own(&went), [(CLIENT_A, owed)]);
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
        let _ = stop_data!(engine, &mut around.turn());
        assert_eq!(lies(&around), 0);
        assert_eq!(around.port.buffers_free().get(), MODEL_TX_BUFFERS);
    });
}
