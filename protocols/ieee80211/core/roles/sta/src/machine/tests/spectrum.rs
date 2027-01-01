//! What the access point asks of the station's power and channel, and what it is answered (IEEE Std 802.11-2024, 11.7.7,
//! 11.8.7).

use super::*;
use oer_protocols_ieee80211_wire::phy::PhyRate;

/// The beacon of a network that manages the spectrum: 20 dBm on channels 1 to 13 less `constraint`, at `time` of its clock.
fn managed(constraint: u8, time: u64) -> Vec<u8> {
    let mut frame = beacon().to_vec();
    frame[24..32].copy_from_slice(&time.to_le_bytes());
    frame[35] |= 1;
    frame.extend_from_slice(&[7, 6, b'D', b'E', b' ', 1, 13, 20, 32, 1, constraint]);
    frame
}

/// A link without keys to the network of `beacon`.
pub(super) fn linked<'id>(mint: Mint<'id, TestPools>, beacon: &[u8]) -> World<'id> {
    let mut world = World::new(mint, 3);
    super::he_join::join(&mut world, 0, 1, beacon);
    world.receive(at(31), &open_association_response());
    assert!(world.station.is_connected());
    world
}

/// An Action frame of the access point's to the station.
pub(super) fn asks(body: &[u8]) -> Vec<u8> {
    let mut frame = super::switch::action(body);
    frame[4..10].copy_from_slice(&LOCAL);
    frame
}

/// A Measurement Request of the dialog `token`: Basic measurements of channel 6 at once, numbered from 1 to `count`.
fn measure(token: u8, count: u8) -> Vec<u8> {
    let mut body = std::vec![0, 0, token, 0, 0];
    body.truncate(3);
    for number in 1..=count {
        body.extend_from_slice(&[38, 14, number, 0, 0, 6]);
        body.extend_from_slice(&[0; 8]);
        body.extend_from_slice(&[10, 0]);
    }
    body
}

/// The bodies of the spectrum's management that went behind the first `before` frames.
fn answers(world: &World<'_>, before: usize) -> Vec<Vec<u8>> {
    let frames = world.frames[before..].iter();
    frames
        .filter(|frame| frame[0] == 0xd0 && frame[24] == 0)
        .map(|frame| frame[24..].to_vec())
        .collect()
}

const TPC_REQUEST: [u8; 5] = [0, 2, 9, 34, 0];

/// The station says at what power it sends, which is no more than the network lets it, and how far above the least of its rate
/// the question came.
#[test]
fn the_access_point_is_told_the_power_and_the_margin() {
    installed(|mint| {
        let mut world = linked(mint, &managed(6, 0));
        let mut heard = meta();
        heard.rate = RxEvidence::HardwareObserved(PhyRate::Legacy(LegacyRate::Ofdm6M));
        for (turn, (constraint, power)) in [(6, 14), (17, 3), (60, -11_i8)].into_iter().enumerate()
        {
            let now = at(40 + 10 * turn as u32);
            world.receive(now, &managed(constraint, 0));
            let before = world.frames.len();
            let _ = world.deliver(now, &asks(&TPC_REQUEST), heard);
            world.run(now);
            let answer = [0, 3, 9, 35, 2, power as u8, 82 - 40];
            assert_eq!(answers(&world, before), [answer.to_vec()], "{constraint}");
            // To the access point alone.
            assert_eq!(world.frames.last().unwrap()[4..10], BSSID);
        }
    });
}

/// A network that does not manage the spectrum is answered nothing.
#[test]
fn a_network_that_does_not_manage_the_spectrum_is_answered_nothing() {
    installed(|mint| {
        let mut world = linked(mint, &beacon());
        let before = world.frames.len();
        world.receive(at(40), &asks(&TPC_REQUEST));
        world.receive(at(41), &asks(&measure(3, 2)));
        world.run(at(60));
        assert_eq!(answers(&world, before), [] as [Vec<u8>; 0]);
    });
}

/// Every measurement is answered, in as many frames as that takes, one behind the other. A request that comes meanwhile takes
/// the place of what is still owed.
#[test]
fn every_measurement_is_answered_and_a_later_request_takes_the_place() {
    let dialogs = |answers: &[Vec<u8>]| -> Vec<(u8, usize)> {
        let of = |body: &Vec<u8>| (body[2], (body.len() - 3) / 17);
        answers.iter().map(of).collect()
    };
    installed(|mint| {
        let mut world = linked(mint, &managed(6, 0));
        let before = world.frames.len();
        world.receive(at(40), &asks(&measure(3, 20)));
        world.run(at(41));
        assert_eq!(dialogs(&answers(&world, before)), [(3, 14), (3, 6)]);

        let before = world.frames.len();
        world.switches.on(Switch::HoldTransmissions);
        world.receive(at(50), &asks(&measure(4, 20)));
        for token in 5..=9 {
            world.receive(at(51), &asks(&measure(token, 2)));
        }
        assert_eq!(dialogs(&answers(&world, before)), [(4, 14)]);
        world.switches.off(Switch::HoldTransmissions);
        world.end_transmissions(at(52));
        world.run(at(52));
        assert_eq!(dialogs(&answers(&world, before)), [(4, 14), (9, 2)]);
    });
}

/// A measurement whose time has passed by the network's clock, which goes on between two beacons, is late.
#[test]
fn a_measurement_whose_time_has_passed_is_late() {
    installed(|mint| {
        let mut world = linked(mint, &managed(6, 0));
        world.receive(at(40), &managed(6, 1_000_000));
        for (now, mode) in [(50, 0), (70, 1)] {
            let before = world.frames.len();
            let mut body = measure(3, 1);
            body[9..17].copy_from_slice(&1_020_000_u64.to_le_bytes());
            world.receive(at(now), &asks(&body));
            world.run(at(now));
            let answers = answers(&world, before);
            assert_eq!(answers.len(), 1);
            assert_eq!(answers[0][..8], [0, 1, 3, 39, answers[0][4], 1, mode, 0]);
        }
    });
}

/// A link that protects its management frames hears no question in the open and answers under its key.
#[test]
fn a_protected_link_is_asked_and_answers_under_its_keys() {
    installed(|mint| {
        let (mut world, _, _) = super::management::connected(mint);
        let State::Associated(associated) = &mut world.station.state else {
            unreachable!()
        };
        associated.member.spectrum.managed = true;
        let before = world.frames.len();
        world.receive(at(40), &asks(&TPC_REQUEST));
        world.receive(at(41), &asks(&measure(3, 1)));
        assert_eq!(world.frames.len(), before);
        for (number, body) in [(0x21, TPC_REQUEST.to_vec()), (0x22, measure(3, 1))] {
            let question = super::management::opened(0xd0, number, &body);
            world.receive_verified(at(42), &question);
        }
        let went = &world.frames[before..];
        assert_eq!(went.len(), 2);
        for (frame, action) in went.iter().zip([3, 1]) {
            assert_eq!((frame[0], frame[1] & 0x40), (0xd0, 0x40));
            assert_eq!(frame[32..34], [0, action]);
        }
    });
}

/// What is owed to one association is not answered in the next.
#[test]
fn a_new_association_owes_nothing_of_the_last() {
    installed(|mint| {
        let mut world = linked(mint, &managed(6, 0));
        world.switches.on(Switch::HoldTransmissions);
        world.receive(at(40), &asks(&measure(3, 20)));
        world.command(at(41), 2, StaCommand::Disconnect).unwrap();
        world.switches.off(Switch::HoldTransmissions);
        world.end_transmissions(at(42));
        world.run(at(42));
        super::he_join::join(&mut world, 100, 3, &managed(6, 0));
        world.receive(at(131), &open_association_response());
        assert!(world.station.is_connected());
        let before = world.frames.len();
        world.run(at(140));
        assert_eq!(answers(&world, before), [] as [Vec<u8>; 0]);
    });
}
