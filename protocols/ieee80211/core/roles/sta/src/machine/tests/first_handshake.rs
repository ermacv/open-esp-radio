//! The first four-way handshake, while the station's block is another frame's.
use super::renewal::open_message1;
use super::repeated_message3::response_counters;
use super::*;

/// The keys that the engine wrote since the last look.
fn installs(world: &mut World<'_>) -> usize {
    let pairwise = |event: &Seen| matches!(event, Seen::InstallPairwise(_));
    world.take().iter().filter(|event| pairwise(event)).count()
}

/// The Message 1 that comes while a Message 2 waits for the station's block is the one that is answered, once
/// (IEEE Std 802.11-2024, 12.7.6.2).
#[test]
fn a_message1_that_comes_while_an_answer_waits_is_answered() {
    installed(|mint| {
        let (mut world, ptk) = wpa2_associated::<2>(mint);
        world.switches.on(Switch::HoldTransmissions);
        world.receive(at(33), &open_message1(2, ANONCE));
        let before = world.frames.len();
        for counter in [3, 4] {
            world.receive(at(33), &open_message1(counter, ANONCE));
        }
        assert_eq!(world.frames.len(), before, "the block is out");
        world.switches.off(Switch::HoldTransmissions);
        world.end_transmissions(at(34));
        world.run(at(34));
        assert_eq!(response_counters(&world, before), [4]);
        world.receive(at(35), &retry_message3(&ptk, 5, 0x99));
        assert!(world.station.is_connected());
    });
}

/// A Message 3 that verifies while a Message 2 waits is taken: Message 4 goes in its place, and the pairwise key is
/// written once.
#[test]
fn a_message3_that_comes_while_an_answer_waits_ends_the_wait() {
    installed(|mint| {
        let (mut world, ptk) = wpa2_associated::<2>(mint);
        world.switches.on(Switch::HoldTransmissions);
        world.receive(at(33), &open_message1(2, ANONCE));
        let before = world.frames.len();
        world.receive(at(33), &open_message1(3, ANONCE));
        world.receive(at(33), &retry_message3(&ptk, 4, 0x99));
        world.switches.off(Switch::HoldTransmissions);
        world.end_transmissions(at(34));
        world.run(at(34));
        assert_eq!(response_counters(&world, before), [4]);
        assert!(world.station.is_connected());
        assert_eq!(installs(&mut world), 1);
    });
}

/// The recorded Message 3 of the first handshake writes no key again, nor behind the recorded Message 1.
#[test]
fn a_recorded_handshake_writes_no_key_again() {
    installed(|mint| {
        let (mut world, ptk) = wpa2_associated::<2>(mint);
        let message3 = retry_message3(&ptk, 2, 0x99);
        world.receive(at(33), &message3);
        assert!(world.station.is_connected());
        assert_eq!(installs(&mut world), 1);
        let before = world.frames.len();
        for recorded in [&message3, &open_message1(1, ANONCE), &message3] {
            let refused = world.deliver(at(34), recorded, meta());
            assert!(matches!(refused, Err(StaRxError::Security(_))));
            world.run(at(34));
        }
        assert_eq!((installs(&mut world), world.frames.len()), (0, before));
        assert!(world.station.is_connected());
    });
}

/// A Message 1 whose key was not computed draws no answer and ends nothing: the access point says it
/// again, and the station joins.
#[test]
fn a_stop_at_a_message1_waits_for_the_next() {
    installed(|mint| {
        let (mut world, ptk) = wpa2_associated::<2>(mint);
        let before = world.frames.len();
        world.engines.hash = HashRuns(0);
        world.receive(
            at(33),
            &open_message1(
                2,
                oer_protocols_ieee80211_wire::eapol::Nonce::new([0x77; 32]),
            ),
        );
        world.engines.hash = HashRuns(usize::MAX);
        assert_eq!(world.frames.len(), before, "nothing is answered");
        world.receive(at(34), &open_message1(3, ANONCE));
        assert_eq!(response_counters(&world, before), [3]);
        world.receive(at(35), &retry_message3(&ptk, 4, 0x99));
        assert!(world.station.is_connected());
    });
}
