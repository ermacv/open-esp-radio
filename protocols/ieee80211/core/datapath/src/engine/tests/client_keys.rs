//! An access point's clients have a pairwise key each: it protects the
//! client's data both ways, is written in the client's own air, and leaves
//! with the client's link.

use super::receive::{IPV4, asks, ciphered, data, meta, refusals_ap, tags, uplink, verified};
use super::*;
use oer_protocols_ieee80211_contracts_lower_mac::{RxEvidence, RxMeta};

const UP0: WmmUserPriority = WmmUserPriority::UP0;
const UP5: WmmUserPriority = WmmUserPriority::UP5;

/// The linked client of `engine` at `$peer`.
macro_rules! linked {
    ($engine:expr, $peer:expr) => {
        match ap_flowing(&mut *$engine).client(Client::new($peer).unwrap()) {
            PeerPlace::Linked(linked) => linked,
            PeerPlace::Free(_) => panic!("the client is linked"),
        }
    };
}

/// Client `peer`'s key place in `$place`, which it is, or the test ends.
macro_rules! key {
    ($engine:expr, $peer:expr, $place:ident) => {
        match linked!($engine, $peer).key() {
            KeyPlace::$place(key) => key,
            _ => panic!("the key's place is not {}", stringify!($place)),
        }
    };
}

pub(super) use {key, linked};

/// A link of `client`, whose data and management are protected.
fn protected_link(client: [u8; 6]) -> ClientLink {
    let mut link = client_link(client);
    link.link.ends = DataLinkEnds::to_client(
        IndividualAddress::new(Eui48::new(client)).unwrap(),
        access_point_address(),
        PeerQos::Qos,
    );
    link.link.management = oer_protocols_ieee80211_wire::frame::FrameProtection::Protected;
    link
}

pub(super) fn key_for(client: [u8; 6], byte: u8) -> KeyRoom {
    key_of(client, byte)
}

/// The access point with both clients' links protected, no key installed.
fn on_protected_clients(
    act: impl for<'e, 'id> FnOnce(&'e mut ApEngine<'e, 'id, 2, 3, 8>, Around<'id, AccessPointModel<2>>),
) {
    running::<AccessPointModel<2>, _>(|run| {
        let mut slot = Ground::<RoomOf<ApEngine<'_, '_, 2, 3, 8>>>::new();
        let (engine, mut around) = access_point(run, &mut slot, 8);
        for (peer, client) in [(0, CLIENT_A), (1, CLIENT_B)] {
            let _ = linked!(engine, peer).unlink(&mut around.turn());
            let mut data = ap_flowing(&mut *engine);
            rule_is!(data, access_point, CCMP, around);
            let PeerPlace::Free(free) = data.client(Client::new(peer).unwrap()) else {
                panic!("the client left");
            };
            let link = protected_link(client);
            let _ = free.link(link, Carrying::Carrying, &mut around.turn());
        }
        around.net.copy_room = 32;
        act(engine, around);
    });
}

/// The same with a key of each client installed.
pub(super) fn on_keyed_clients(
    act: impl for<'e, 'id> FnOnce(&'e mut ApEngine<'e, 'id, 2, 3, 8>, Around<'id, AccessPointModel<2>>),
) {
    on_protected_clients(|engine, mut around| {
        for (peer, client) in [(0, CLIENT_A), (1, CLIENT_B)] {
            let key = key_for(client, peer + 1);
            let _ = key!(engine, peer, Empty).install(key, &mut around.turn());
        }
        let installed = KeyWritten::Installed;
        assert_eq!(key_ends(&around), [installed; 2]);
        assert_eq!(key_places(&around), [0, 1]);
        act(engine, around);
    });
}

/// The packet number a protected MPDU of the port carries.
fn packet_number(mpdu: &[u8]) -> u8 {
    assert_ne!(mpdu[1] & 0x40, 0, "it is protected");
    mpdu[26]
}

fn ends<'id>(
    engine: &mut ApEngine<'_, 'id, 2, 3, 8>,
    around: &mut Around<'id, AccessPointModel<2>>,
    category: WmmAccessCategory,
) {
    around.port.set_air(category, Air::Ack);
    let _ = engine.transmitted(&mut around.turn());
    around.port.set_air(category, Air::Hold);
}

/// A client's MSDUs go protected under its own key's numbers, and those of one
/// without a key wait for it.
#[test]
fn each_client_is_sent_under_its_own_keys_numbers() {
    on_protected_clients(|engine, mut around| {
        let _ = key!(engine, 1, Empty).install(key_for(CLIENT_B, 2), &mut around.turn());
        around.net.offer(1, UP0, CLIENT_A);
        let _ = engine.offered(&mut around.turn());
        assert_eq!(around.net.offered(), [1], "A has no key");
        let _ = key!(engine, 0, Empty).install(key_for(CLIENT_A, 1), &mut around.turn());
        for (id, client) in [(2, CLIENT_A), (3, CLIENT_B)] {
            around.net.offer(id, UP0, client);
        }
        let _ = engine.offered(&mut around.turn());
        for _ in 0..2 {
            ends(engine, &mut around, BEST_EFFORT);
        }
        around.net.offer(4, UP0, CLIENT_A);
        let _ = engine.offered(&mut around.turn());
        let numbers: Vec<_> = around
            .port
            .published()
            .iter()
            .map(|publication| packet_number(&publication.frames[0]))
            .collect();
        assert_eq!(numbers, [1, 1, 2], "A's, B's, A's again");
    });
}

/// A client's key is written while another client's chain is on the air,
/// and waits for its own. The other client's data goes on meanwhile.
#[test]
fn a_clients_key_waits_for_its_own_chain_alone() {
    on_keyed_clients(|engine, mut around| {
        around.net.offer(1, UP0, CLIENT_B);
        let _ = engine.offered(&mut around.turn());
        let _ = key!(engine, 0, Installed).remove(&mut around.turn());
        assert_eq!(key_places(&around), [0, 1, 0], "B's is on the air");
        let _ = key!(engine, 1, Installed).remove(&mut around.turn());
        let _ = key!(engine, 0, Empty).install(key_for(CLIENT_A, 3), &mut around.turn());
        assert_eq!(key_places(&around), [0, 1, 0, 0], "B's own waits");
        around.net.offer(2, UP5, CLIENT_A);
        around.net.offer(3, UP5, CLIENT_B);
        let _ = engine.offered(&mut around.turn());
        assert_eq!(around.port.published().len(), 2, "A's goes, B's waits");
        ends(engine, &mut around, BEST_EFFORT);
        assert_eq!(key_places(&around), [0, 1, 0, 0, 1]);
        assert_eq!(key_ends(&around).last(), Some(&KeyWritten::Removed));
        assert_eq!(around.port.counts().keys_under_air, 0);
    });
}

/// Each client's frames count under its own key: the same packet number of
/// two clients is taken from both, a repeat from neither.
#[test]
fn each_clients_packet_numbers_are_its_own() {
    on_keyed_clients(|engine, mut around| {
        let from = |client, sequence, number, tag| {
            ciphered(&to_ds(client, data(sequence, IPV4, tag)), number)
        };
        for frame in [
            from(CLIENT_A, 1, 5, 1),
            from(CLIENT_B, 1, 5, 2),
            from(CLIENT_A, 2, 5, 3),
            from(CLIENT_B, 2, 4, 4),
            from(CLIENT_B, 3, 6, 5),
        ] {
            around.port.land(&frame, verified());
        }
        let _ = engine.received(&mut around.turn());
        assert_eq!(tags(&around), [1, 2, 5]);
        let expected = RxRefusals {
            replayed: 2,
            ..RxRefusals::default()
        };
        assert_eq!(refusals_ap(&mut *engine), expected);
    });
}

/// `frame`, a non-QoS data MPDU, from `client` to the access point.
fn to_ds(client: [u8; 6], mut frame: Vec<u8>) -> Vec<u8> {
    frame[1] = 0x01;
    frame[4..10].copy_from_slice(&ACCESS_POINT_ADDRESS);
    frame[10..16].copy_from_slice(&client);
    frame
}

/// A client's link ends, and its key with it; the other's stays, both ways.
#[test]
fn a_client_that_leaves_takes_its_own_key_alone() {
    on_keyed_clients(|engine, mut around| {
        let _ = linked!(engine, 0).unlink(&mut around.turn());
        assert_eq!(key_ends(&around).last(), Some(&KeyWritten::Removed));
        assert_eq!(key_places(&around), [0, 1, 0]);
        let frame = |client, tag| ciphered(&to_ds(client, data(1, IPV4, tag)), 1);
        around.port.land(&frame(CLIENT_A, 1), verified());
        around.port.land(&frame(CLIENT_B, 2), verified());
        let _ = engine.received(&mut around.turn());
        assert_eq!(tags(&around), [2]);
        around.net.offer(1, UP0, CLIENT_B);
        let _ = engine.offered(&mut around.turn());
        assert_eq!(around.port.published().len(), 1);
    });
}

/// A key is renewed once the client's chain ended: the old one is removed
/// and the new one installed in one step. What the ring held of the old key is refused and
/// counts for nothing under the new one, whose numbers begin again.
#[test]
fn a_renewed_key_counts_nothing_of_the_old_ones_frames() {
    on_keyed_clients(|engine, mut around| {
        let from = |number, tag| {
            let sequence = u16::from(tag);
            ciphered(&to_ds(CLIENT_A, data(sequence, IPV4, tag)), number)
        };
        around.port.land(&from(9, 1), verified());
        let _ = engine.received(&mut around.turn());
        around.net.offer(1, UP0, CLIENT_A);
        let _ = engine.offered(&mut around.turn());
        let _ = key!(engine, 0, Installed).renew(key_for(CLIENT_A, 7), &mut around.turn());
        assert_eq!(key_ends(&around).len(), 2, "its chain is on the air");
        around.net.offer(2, UP0, CLIENT_A);
        let _ = engine.offered(&mut around.turn());
        // Of the old key still, in the ring as the chain ends.
        around.port.land(&from(200, 2), verified());
        ends(engine, &mut around, BEST_EFFORT);
        assert_eq!(
            key_ends(&around)[2..],
            [KeyWritten::Removed, KeyWritten::Installed]
        );
        assert_eq!(around.port.counts().keys_under_air, 0);
        around.port.land(&from(1, 3), verified());
        let _ = engine.received(&mut around.turn());
        assert_eq!(tags(&around), [1, 3]);
        let last = around.port.published().last().unwrap();
        assert_eq!(packet_number(&last.frames[0]), 1, "2 goes under the new");
        assert_eq!(named(&last.frames[0]), Some(2));
    });
}

/// A client's key is renewed while another client's chain is on the air of the
/// same hardware queue: what waits of the client takes the new key's numbers all
/// the same, and nothing of it is lost.
#[test]
fn a_renewal_behind_another_clients_chain_renumbers_what_waits() {
    on_keyed_clients(|engine, mut around| {
        around.net.offer(1, UP0, CLIENT_A);
        let _ = engine.offered(&mut around.turn());
        ends(engine, &mut around, BEST_EFFORT);
        around.net.offer(2, UP0, CLIENT_B);
        let _ = engine.offered(&mut around.turn());
        around.net.offer(3, UP0, CLIENT_A);
        let _ = engine.offered(&mut around.turn());
        assert_eq!(around.port.published().len(), 2, "A's waits behind B's");
        let _ = key!(engine, 0, Installed).renew(key_for(CLIENT_A, 7), &mut around.turn());
        assert_eq!(
            key_places(&around),
            [0, 1, 0, 0],
            "B's chain holds nothing up"
        );
        around.net.offer(4, UP0, CLIENT_A);
        let _ = engine.offered(&mut around.turn());
        ends(engine, &mut around, BEST_EFFORT);
        ends(engine, &mut around, BEST_EFFORT);
        let sent: Vec<_> = (0..4)
            .map(|at| {
                let frame = &around.port.published()[at].frames[0];
                (
                    named(frame),
                    packet_number(frame),
                    first_sequence(&around, at),
                )
            })
            .collect();
        assert_eq!(
            sent,
            [
                (Some(1), 1, 0),
                (Some(2), 1, 0),
                // The new key's first numbers, A's next Sequence Numbers.
                (Some(3), 1, 1),
                (Some(4), 2, 2)
            ]
        );
        assert!(
            !around
                .seen
                .0
                .iter()
                .any(|event| matches!(event, Event::Lost(_)))
        );
        assert_eq!(around.port.counts().keys_under_air, 0);
    });
}

/// An access point is sent to at its own address: a frame of a linked client
/// to a group, or to another station, is not its to read, and moves nothing
/// of the client's. (A client reaches a group through the access point: IEEE
/// Std 802.11-2024, 9.3.2.1, Table 9-60, To DS: Address 1 is the BSSID.)
#[test]
fn a_clients_frame_to_somebody_else_is_not_the_access_points() {
    on_keyed_clients(|engine, mut around| {
        for receiver in [[0xff; 6], [1, 0, 0x5e, 0, 0, 1], STATION] {
            let mut frame = to_ds(CLIENT_A, data(1, IPV4, 9));
            frame[4..10].copy_from_slice(&receiver);
            around.port.land(&ciphered(&frame, 9), verified());
        }
        around
            .port
            .land(&ciphered(&to_ds(CLIENT_A, data(1, IPV4, 1)), 1), verified());
        let _ = engine.received(&mut around.turn());
        assert_eq!(tags(&around), [1]);
        assert_eq!(
            refusals_ap(&mut *engine),
            RxRefusals {
                foreign: 3,
                ..RxRefusals::default()
            }
        );
    });
}

/// A client that protects its management frames: an open Action changes no
/// agreement and goes to the controller, and a protected one is answered under the client's own
/// key.
#[test]
fn a_protecting_clients_action_is_answered_when_it_was_verified() {
    on_keyed_clients(|engine, mut around| {
        around.port.land(&asks(CLIENT_A, 0), meta());
        let _ = engine.received(&mut around.turn());
        assert!(
            own_frames!(engine, around).is_empty(),
            "nothing is answered"
        );
        assert_eq!(around.told.frames.len(), 1, "the controller read it");
        around
            .port
            .land(&ciphered(&asks(CLIENT_B, 0), 1), verified());
        let _ = engine.received(&mut around.turn());
        let went = own_frames!(engine, around);
        assert_eq!(named_own(&went), [(CLIENT_B, Own::Response(0))]);
        assert_eq!(went[0][1], 0x40);
        assert!(around.port.counts().sealed_well());
        assert_eq!(around.told.frames.len(), 1);
    });
}

/// The key leaves as the MSDU that answered a poll is on the air, and that one misses: it goes
/// under no key any more, and the poll is over with it. Under the next key a poll brings the
/// next MSDU.
#[test]
fn a_poll_ends_with_the_key_its_msdu_went_under() {
    on_keyed_clients(|engine, mut around| {
        super::lists::transmissions(engine, 8);
        around.port.land(&uplink(0x1148, CLIENT_A), meta());
        let _ = engine.received(&mut around.turn());
        around.net.offer(1, UP0, CLIENT_A);
        let _ = engine.offered(&mut around.turn());
        super::sleep::polls(engine, &mut around);
        assert_eq!(around.port.published().len(), 1);
        let _ = key!(engine, 0, Installed).remove(&mut around.turn());
        around.port.set_air(BEST_EFFORT, Air::NoAck);
        let _ = engine.transmitted(&mut around.turn());
        around.port.set_air(BEST_EFFORT, Air::Hold);
        assert_eq!(around.seen.0, [Event::Lost(DataLoss::LeftBehind)]);
        let key = key_for(CLIENT_A, 9);
        let _ = key!(engine, 0, Empty).install(key, &mut around.turn());
        around.net.offer(2, UP0, CLIENT_A);
        let _ = engine.offered(&mut around.turn());
        assert_eq!(around.port.published().len(), 1, "it waits for a poll");
        super::sleep::polls(engine, &mut around);
        assert_eq!(around.port.published().len(), 2);
    });
}

/// A client fell asleep under its frame, whose miss is none of its attempts. Its number may
/// have been seen all the same: when the key leaves and takes the frame with it, the number is
/// not drawn again.
#[test]
fn a_number_a_sleeper_may_have_seen_is_not_drawn_again() {
    on_keyed_clients(|engine, mut around| {
        super::lists::transmissions(engine, 8);
        around.net.offer(1, UP0, CLIENT_A);
        let _ = engine.offered(&mut around.turn());
        around.port.land(&uplink(0x1148, CLIENT_A), meta());
        let _ = engine.received(&mut around.turn());
        around.port.set_air(BEST_EFFORT, Air::NoAck);
        let _ = engine.transmitted(&mut around.turn());
        around.port.set_air(BEST_EFFORT, Air::Hold);
        let _ = key!(engine, 0, Installed).remove(&mut around.turn());
        let _ = key!(engine, 0, Empty).install(key_for(CLIENT_A, 9), &mut around.turn());
        around.net.offer(2, UP0, CLIENT_A);
        around.port.land(&uplink(0x0148, CLIENT_A), meta());
        let _ = engine.received(&mut around.turn());
        let _ = engine.round(&mut around.turn());
        let published = around.port.published().iter();
        let numbers: Vec<u8> = published.map(|went| went.frames[0][22] >> 4).collect();
        assert_eq!(numbers, [0, 1]);
    });
}

/// Only a frame that the client's key verified, of a packet number that is new, says that the
/// client holds its association: whatever else comes in its name anybody can send.
#[test]
fn a_client_is_verified_by_new_frames_under_its_key_alone() {
    on_keyed_clients(|engine, mut around| {
        let other = engine.parts.0.last_heard(Client::new(1).unwrap());
        let mut last = engine
            .parts
            .0
            .last_heard(Client::new(0).unwrap())
            .unwrap()
            .frame;
        let mut hear = |frame: &[u8], meta: RxMeta| {
            around.pass(1_000);
            around.port.land(frame, meta);
            let _ = engine.received(&mut around.turn());
            let now = Instant::from_micros(around.micros);
            let heard = engine.parts.0.last_heard(Client::new(0).unwrap()).unwrap();
            // Of data that the port has no key for not even that it came is known of the client.
            let keyless = frame[0] & 0x0c == 0x08
                && frame[1] & 0x40 != 0
                && meta.crypto == RxEvidence::Unavailable;
            last = if keyless { last } else { now };
            assert_eq!(heard.frame, last);
            assert_eq!(engine.parts.0.last_heard(Client::new(1).unwrap()), other);
            (heard.verified, now)
        };
        let open = |sequence| to_ds(CLIENT_A, data(sequence, IPV4, 5));
        let frame = |sequence, number| ciphered(&open(sequence), number);
        let action = |number| ciphered(&uplink(0x00d0, CLIENT_A), number);
        for (what, frame, port_says, says) in [
            ("an open one", open(1), meta(), false),
            ("a damaged one", frame(1, 1), meta(), false),
            ("a new one", frame(1, 1), verified(), true),
            ("the same again", frame(1, 1), verified(), false),
            ("one played back", frame(2, 1), verified(), false),
            ("the next", frame(3, 2), verified(), true),
            // Management frames have a counter of their own.
            ("an Action of its own number", action(1), verified(), true),
            ("the same Action again", action(1), verified(), false),
            ("a damaged Action", action(2), meta(), false),
            ("the next Action", action(2), verified(), true),
            ("an open Action", uplink(0x00d0, CLIENT_A), meta(), false),
        ] {
            // A Null, which nothing protects.
            let before = hear(&uplink(0x0148, CLIENT_A), meta()).0;
            let (at, now) = hear(&frame, port_says);
            assert_eq!(at, if says { now } else { before }, "{what}");
        }
    });
}
