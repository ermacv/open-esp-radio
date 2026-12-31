//! The first data of a client whose handshake ended: it comes a moment behind the Message 4 that
//! lets it go, which its controller reads on another level.

use super::clients_commanded::{A, a_handshake, on_clients, tell};
use super::receive::{addba, as_eapol, ciphered, from_client, meta, qos_data, tags, verified};
use super::sleep::{Beside, Two};
use super::*;

/// Client A's EAPOL, in the open.
fn message4<'id>(engine: &mut Two<'_, 'id>, around: &mut Beside<'id>) {
    let frame = as_eapol(from_client(CLIENT_A, qos_data(90, 0)));
    around.port.land(&frame, meta());
    let _ = engine.received(&mut around.turn());
}

/// Client A's data of this number and tag, under its key.
fn sends<'id>(engine: &mut Two<'_, 'id>, around: &mut Beside<'id>, number: u8) {
    let frame = ciphered(
        &from_client(CLIENT_A, qos_data(number.into(), number)),
        number,
    );
    around.port.land(&frame, verified());
    let _ = engine.received(&mut around.turn());
}

/// Client B, whose link is up, has its key.
fn key_b<'id>(engine: &mut Two<'_, 'id>, around: &mut Beside<'id>) {
    let mut data = ap_flowing(&mut *engine);
    let PeerPlace::Linked(mut peer) = data.client(Client::new(1).unwrap()) else {
        panic!("the client is linked");
    };
    let KeyPlace::Empty(empty) = peer.key() else {
        panic!("it has no key");
    };
    let _ = empty.install(super::client_keys::key_for(CLIENT_B, 6), &mut around.turn());
}

fn held(engine: &mut Two<'_, '_>) -> u16 {
    engine.rx_refusals().link_held
}

/// Two units of a client wait for its release and go in their order, before what comes behind it;
/// a third is refused, as one is without the message. Another client's data goes past them.
#[test]
fn the_first_data_of_a_client_waits_for_its_release() {
    on_clients(|engine, mut around| {
        a_handshake(engine, &mut around);
        key_b(engine, &mut around);
        sends(engine, &mut around, 1);
        assert_eq!((held(engine), tags(&around)), (1, Vec::new()));
        message4(engine, &mut around);
        for number in 2..5 {
            sends(engine, &mut around, number);
        }
        assert_eq!((held(engine), tags(&around)), (2, Vec::new()));
        around.port.land(
            &ciphered(&from_client(CLIENT_B, qos_data(1, 50)), 1),
            verified(),
        );
        let _ = engine.received(&mut around.turn());
        assert_eq!(tags(&around), [50]);
        tell(engine, &mut around, A, ClientWord::Release);
        assert_eq!(tags(&around), [50, 2, 3]);
        sends(engine, &mut around, 5);
        assert_eq!(tags(&around), [50, 2, 3, 5]);
        assert_eq!(held(engine), 2);
        // Its data goes under its key now, and so does its EAPOL: in the open it is nobody's.
        let before = around.told.frames.len();
        message4(engine, &mut around);
        assert_eq!(around.told.frames.len(), before);
        assert_eq!(around.told.desk.unheard().open, 1);
    });
}

/// What waits ends with its link, and with its time, and with the data: it goes nowhere, and its
/// places come home. A frame that was refused so is not taken when it comes again.
#[test]
fn first_data_that_nobody_lets_go_goes_home() {
    for end in ["its link", "its time", "the data"] {
        on_clients(|engine, mut around| {
            a_handshake(engine, &mut around);
            message4(engine, &mut around);
            let came = Instant::from_micros(around.micros);
            sends(engine, &mut around, 1);
            sends(engine, &mut around, 2);
            assert_eq!(around.port.places_held(), 2);
            match end {
                "its link" => tell(engine, &mut around, A, ClientWord::Unlink),
                "its time" => {
                    let over = came.checked_add(POLICY.first).unwrap();
                    assert_eq!(engine.deadline(), Some(over));
                    around.micros = over.as_micros() - 2;
                    let _ = engine.due(&mut around.turn());
                    assert_eq!(around.port.places_held(), 2, "not yet");
                    let _ = engine.due(&mut around.turn());
                    assert_eq!((held(engine), engine.deadline()), (2, None));
                    sends(engine, &mut around, 3);
                    assert_eq!(held(engine), 3, "nor is what comes later kept");
                }
                _ => {
                    let _ = stop_data!(engine, &mut around.turn());
                }
            }
            assert!(tags(&around).is_empty(), "{end}");
            around.told.up.clear();
            assert_eq!(around.port.places_held(), 0, "{end}");
        });
    }
}

/// The places run out behind a client's first data, which waits for its link: the ring drains until nobody waits for a
/// network, and that data does not hold it.
#[test]
fn first_data_does_not_hold_a_ring_that_drains() {
    on_clients(|engine, mut around| {
        a_handshake(engine, &mut around);
        key_b(engine, &mut around);
        message4(engine, &mut around);
        around.told.unread();
        sends(engine, &mut around, 2);
        assert_eq!(around.port.places_held(), 1);
        (around.net.lend_limit, around.net.copy_room) = (0, 0);
        let mut number = 0;
        while engine.reading() == Reading::Reads {
            number += 1;
            assert!(number < 64, "the places run out");
            let frame = ciphered(
                &from_client(CLIENT_B, qos_data(number.into(), number)),
                number,
            );
            around.port.land(&frame, verified());
            let _ = engine.received(&mut around.turn());
        }
        around.net.copy_room = number;
        let _ = engine.returned(&mut around.turn());
        assert_eq!(engine.reading(), Reading::Reads);
        assert_eq!(around.port.places_held(), 1, "the first data waits yet");
    });
}

/// The reorder lets a client's EAPOL go and its data behind it, both at once: the data waits from that EAPOL on,
/// and not from the one that came before.
#[test]
fn data_let_go_behind_eapol_waits_from_that_eapol_on() {
    on_clients(|engine, mut around| {
        a_handshake(engine, &mut around);
        message4(engine, &mut around);
        // Its management frames go under its key too.
        let request = ciphered(&from_client(CLIENT_A, addba(100)), 1);
        around.port.land(&request, verified());
        let _ = engine.received(&mut around.turn());
        sends(engine, &mut around, 101);
        assert_eq!(around.port.places_held(), 1, "101 waits for 100");
        assert_eq!(held(engine), 0);
        around.pass(10_000);
        let eapol = ciphered(&as_eapol(from_client(CLIENT_A, qos_data(100, 0))), 100);
        around.port.land(&eapol, verified());
        let _ = engine.received(&mut around.turn());
        let came = Instant::from_micros(around.micros);
        assert_eq!(held(engine), 0);
        assert_eq!(engine.deadline(), came.checked_add(POLICY.first));
    });
}
