//! What the access point is answered that would have the station in another network (IEEE Std 802.11-2024, 11.21.7).

use super::spectrum::{asks, linked};
use super::*;

/// A request of the number `token` and of `mode`, whose end comes `timer` beacons later. Its list names nobody.
fn request(token: u8, mode: u8, timer: u16) -> Vec<u8> {
    let [low, high] = timer.to_le_bytes();
    std::vec![10, 7, token, mode, low, high, 255]
}

/// The bodies of the answers that went open behind the first `before` frames.
fn answers(world: &World<'_>, before: usize) -> Vec<Vec<u8>> {
    let frames = world.frames[before..].iter();
    frames
        .filter(|frame| frame[0] == 0xd0 && frame[24] == 10)
        .map(|frame| {
            assert_eq!(frame[4..10], BSSID);
            frame[24..].to_vec()
        })
        .collect()
}

/// Every request is refused by its own number, whatever it says of the link's end: the link stays, until the access point ends
/// it.
#[test]
fn a_request_is_refused_and_the_link_stays() {
    installed(|mint| {
        let mut world = linked(mint, &beacon());
        // Nothing; a preferred list; the end is near, at no time and at one; the network ends; the session does.
        for (token, (mode, timer)) in (1..).zip([(0, 0), (1, 0), (4, 0), (5, 2), (8, 0), (0x10, 9)])
        {
            let now = at(40 + u32::from(token));
            let before = world.frames.len();
            world.receive(now, &asks(&request(token, mode, timer)));
            world.run(now);
            assert_eq!(answers(&world, before), [[10, 8, token, 7, 0]], "{mode}");
            assert!(world.station.is_connected());
        }
        // Past the end that was named.
        world.receive(at(900), &beacon());
        world.run(at(901));
        assert!(world.station.is_connected());
        world.receive(at(902), &super::management::plain_disconnect(0xa0, 12));
        world.run(at(902));
        assert!(!world.station.is_connected());
    });
}

/// One to everybody has no answer, nor has one that is cut short.
#[test]
fn a_request_to_everybody_has_no_answer() {
    installed(|mint| {
        let mut world = linked(mint, &beacon());
        let before = world.frames.len();
        world.receive(at(40), &super::switch::action(&request(1, 4, 9)));
        world.receive(at(41), &asks(&request(2, 4, 9)[..6]));
        world.run(at(60));
        assert_eq!(answers(&world, before), [] as [Vec<u8>; 0]);
        assert!(world.station.is_connected());
    });
}

/// A flood has one answer out at a time, and the last request is the one that is answered behind it.
#[test]
fn a_later_request_takes_the_place_of_one_that_waits() {
    installed(|mint| {
        let mut world = linked(mint, &beacon());
        let before = world.frames.len();
        world.switches.on(Switch::HoldTransmissions);
        for token in 1..=200 {
            world.receive(at(40), &asks(&request(token, 0, 0)));
        }
        assert_eq!(answers(&world, before), [[10, 8, 1, 7, 0]]);
        world.switches.off(Switch::HoldTransmissions);
        world.end_transmissions(at(41));
        world.run(at(41));
        assert_eq!(
            answers(&world, before),
            [[10, 8, 1, 7, 0], [10, 8, 200, 7, 0]]
        );
    });
}

/// Under protected management frames an open request is nobody's, to the station or to everybody; a sealed one is answered under
/// the key.
#[test]
fn a_forged_request_to_a_protected_link_is_nobody_s() {
    installed(|mint| {
        let (mut world, _, _) = super::management::connected(mint);
        let before = world.frames.len();
        world.receive(at(40), &asks(&request(1, 4, 1)));
        world.receive(at(41), &super::switch::action(&request(2, 4, 1)));
        world.run(at(42));
        assert_eq!(world.frames.len(), before);
        let sealed = super::management::opened(0xd0, 0x21, &request(3, 4, 1));
        world.receive_verified(at(43), &sealed);
        let went = &world.frames[before..];
        assert_eq!(went.len(), 1);
        assert_eq!((went[0][0], went[0][1] & 0x40), (0xd0, 0x40));
        assert_eq!(went[0][32..37], [10, 8, 3, 7, 0]);
        assert!(world.station.is_connected());
    });
}

/// Nor has a true one to everybody, which verifies under the group's key for management frames.
#[test]
fn a_sealed_request_to_everybody_has_no_answer() {
    use oer_portable_crypto_contracts_engine::Aes128Key;
    use oer_portable_crypto_software_aes::SoftwareAes128;
    use oer_protocols_ieee80211_wire::bip::{IgtkKeyId, MANAGEMENT_MIC_ELEMENT_LEN};

    installed(|mint| {
        let (mut world, _, _) = super::management::connected(mint);
        let sealed = |of: u8, number: u64, body: &[u8]| {
            let mut frame = super::switch::action(body);
            frame[0] = of;
            frame.resize(frame.len() + MANAGEMENT_MIC_ELEMENT_LEN, 0);
            let number = oer_portable_values_bounded::bits::U64::new(number).unwrap();
            let key = Aes128Key::copy_from(&[0x77; 16]);
            oer_protocols_ieee80211_core_security_cipher::bip::protect(
                &mut SoftwareAes128,
                IgtkKeyId::Four,
                &key,
                number,
                &mut frame,
            )
            .unwrap();
            frame
        };
        let before = world.frames.len();
        world.receive(at(40), &sealed(0xd0, 2, &request(1, 4, 1)));
        world.run(at(41));
        assert_eq!(world.frames.len(), before);
        assert!(world.station.is_connected());
        // The key is the group's: the access point's end under it is believed.
        world.receive(at(42), &sealed(0xa0, 3, &[7, 0]));
        assert!(!world.station.is_connected());
    });
}
