use super::renewal::open_message1;
use super::*;

/// The wait for Message 3 is one: a Message 1 that comes again, which anybody can send, is
/// answered and does not move its end.
#[test]
fn a_repeated_message1_does_not_move_the_handshakes_end() {
    installed(|mint| {
        let (mut world, _) = wpa2_associated::<2>(mint);
        let end = Some(at(6032));
        assert_eq!(world.station.poll_deadline(), end);
        for (now, counter) in [(2000, 2), (4000, u64::MAX), (6000, 1)] {
            let before = world.frames.len();
            let stranger = Nonce::new([0x44; 32]);
            world.receive(at(now), &open_message1(counter, stranger));
            assert_eq!(world.frames.len(), before + 1, "it is answered");
            assert_eq!(world.station.poll_deadline(), end);
        }
        world.input(at(6032), StaInput::Tick);
        assert!(matches!(world.station.state, State::Leave(_)));
    });
}

/// Each wait of a join goes by its own number of the application's policy.
#[test]
fn each_wait_of_a_join_is_its_own_number() {
    let ms = Duration::from_millis;
    let some = |millis| NonZeroDuration::new(ms(millis)).unwrap();
    installed(|mint| {
        let mut world = World::with_groups::<2>(mint, 3, personal());
        let mut values = crate::policy::tests::VALUES;
        values.authentication = some(700);
        values.association.answer = some(800);
        values.message1 = some(900);
        values.message3 = some(1_100);
        world.station.config.policy = values;
        world.command(at(0), 1, StaCommand::Connect).unwrap();
        world.run(at(0));
        world.advance();
        world.receive(at(13), &wpa2_beacon());
        let mut now = at(13);
        while !world.frames.iter().any(|frame| frame[0] == 0xb0) {
            now = world.advance();
        }
        // Its acknowledgement came at once.
        assert_eq!(world.deadline(), Some(now.saturating_add(ms(700))));
        now = now.saturating_add(ms(1));
        world.answer_authentication(now, 0);
        world.run(now);
        // The same of the association's request.
        assert_eq!(world.deadline(), Some(now.saturating_add(ms(800))));
        now = now.saturating_add(ms(1));
        world.receive(now, &association_response(0));
        world.run(now);
        assert_eq!(world.deadline(), Some(now.saturating_add(ms(900))));
        now = now.saturating_add(ms(1));
        world.receive(now, &open_message1(1, ANONCE));
        world.run(now);
        assert_eq!(world.deadline(), Some(now.saturating_add(ms(1_100))));
    });
}

/// The access point answers 250 ms behind the request, as one does that first takes the station's association before
/// down: one request went.
#[test]
fn a_slow_answer_is_crossed_by_no_second_request() {
    installed(|mint| {
        let mut world = World::with_groups::<2>(mint, 3, personal());
        world.command(at(0), 1, StaCommand::Connect).unwrap();
        world.run(at(0));
        world.advance();
        world.receive(at(13), &wpa2_beacon());
        let mut now = at(13);
        while !world.frames.iter().any(|frame| frame[0] == 0xb0) {
            now = world.advance();
        }
        world.answer_authentication(now, 0);
        world.run(now);
        let requests = |world: &World<'_>| {
            let sent = world.frames.iter();
            sent.filter(|frame| frame[0] == 0x00).count()
        };
        assert_eq!(requests(&world), 1);
        for _ in 0..25 {
            now = now.saturating_add(Duration::from_millis(10));
            world.input(now, StaInput::Tick);
            world.run(now);
        }
        world.receive(now, &association_response(0));
        world.run(now);
        assert_eq!(requests(&world), 1);
        assert!(matches!(world.station.state, State::Associated(_)));
    });
}
