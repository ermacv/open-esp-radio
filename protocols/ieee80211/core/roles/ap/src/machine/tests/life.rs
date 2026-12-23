//! Runs, their ends and what crosses them: the clients' coming and going
//! under time, a full table and a restart.

use super::*;
use ApFrameEnd::{Acknowledged, NotSent, Unacknowledged};
use oer_protocols_ieee80211_core_security_rsn::{
    authenticator::RsnApHandshake, frames::parse_gtk_key_data,
};
use oer_protocols_ieee80211_wire::ap::profile::ApChannelError;

#[test]
fn a_network_is_given_before_it_starts_and_not_changed_while_it_serves() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::idle(&mut slot);
    assert_eq!(
        bench.ap.start(&mut bench.random),
        Err(ApStartRefused::NoNetwork)
    );
    assert_eq!(bench.ap.stop(), Err(ApNotServing));
    // A network on a channel the advertisement cannot be sent on is refused,
    // and the last one is gone.
    bench.ap.set_profile(&profile(wpa2(), 2)).unwrap();
    let refused = bench
        .ap
        .set_profile(&ApProfile {
            channel: oer_protocols_ieee80211_wire::channel::Channel::ghz2_4(
                14,
                ChannelWidth::Mhz20,
            )
            .unwrap(),
            ..profile(wpa2(), 1)
        })
        .unwrap_err();
    assert_eq!(
        refused,
        ApProfileError::Channel(ApChannelError::InvalidPrimaryChannel)
    );
    assert_eq!(
        bench.ap.start(&mut bench.random),
        Err(ApStartRefused::NoNetwork)
    );
    bench.ap.set_profile(&profile(wpa2(), 1)).unwrap();
    // Without a group key nothing starts, and the next draw may.
    assert_eq!(
        bench.ap.start(&mut Random::Spent),
        Err(ApStartRefused::NoRandom)
    );
    assert_eq!(bench.steps(), "");
    bench.ap.start(&mut bench.random).unwrap();
    assert_eq!(
        bench.ap.start(&mut bench.random),
        Err(ApStartRefused::Serving)
    );
    let refused = bench.ap.set_profile(&profile(wpa2(), 1)).unwrap_err();
    assert_eq!(refused, ApProfileError::Serving);
}

#[test]
fn nobody_is_heard_before_the_group_key_is_written() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::idle(&mut slot);
    let mut client = Client::new(1);
    let dropped = ApReceived::Dropped(ApDrop::NotServing);
    let request = client.authentication();
    assert_eq!(bench.take(&request, Integrity::Unverified), dropped);
    bench.ap.set_profile(&profile(wpa2(), 1)).unwrap();
    bench.ap.start(&mut bench.random).unwrap();
    assert_eq!(bench.steps(), "install group key");
    assert_eq!(bench.take(&request, Integrity::Unverified), dropped);
    assert_eq!(bench.ap.stranger(client.individual()), dropped);
    bench.ap.group_key_ended();
    assert_eq!(bench.steps(), "started");
    assert_eq!(bench.hear(&request), "0: authentication 0");
}

/// Whatever the data engine tells of a client has its input here, as the
/// engine says it: nothing is told to nobody.
#[test]
fn what_the_engine_hears_of_a_client_the_machine_takes() {
    use oer_protocols_ieee80211_core_datapath::engine::{ClientEvent, Peer};
    fn tell(bench: &mut Bench<'_>, event: ClientEvent<CLIENTS>) -> Option<ApPolled> {
        let of = |peer: Peer<CLIENTS>| place(usize::from(peer.to_u8()));
        match event {
            ClientEvent::Power(peer, said) => bench.ap.power(of(peer), said),
            ClientEvent::Polled(peer, association) => {
                return Some(bench.ap.polled(of(peer), association));
            }
            ClientEvent::Stranger(address) => {
                assert_eq!(bench.ap.stranger(address), ApReceived::Taken);
            }
        }
        None
    }
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::serving(&mut slot, wpa2(), CLIENTS);
    let mut client = Client::new(1);
    bench.admit(&mut client, 0);
    let peer = Peer::new(0).unwrap();
    let said = ClientEvent::Power(peer, StaPowerManagement::PowerSave);
    assert_eq!(tell(&mut bench, said), None);
    assert_eq!(bench.steps(), "group Held, 0: link Held");
    let id = AssociationId::of_place(0);
    let polled = tell(&mut bench, ClientEvent::Polled(peer, id));
    assert_eq!(polled, Some(ApPolled::Holder));
    let said = ClientEvent::Power(peer, StaPowerManagement::Active);
    assert_eq!(tell(&mut bench, said), None);
    assert_eq!(bench.steps(), "group Carrying, 0: link Carrying");
    let stranger = Client::new(2).individual();
    assert_eq!(tell(&mut bench, ClientEvent::Stranger(stranger)), None);
    assert_eq!(bench.steps(), "reply: deauthentication 6");
}

#[test]
fn a_lost_association_response_goes_again_and_message1_follows_its_acknowledgement() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::serving(&mut slot, wpa2(), CLIENTS);
    let mut client = Client::new(1);
    bench.hear(&client.authentication());
    bench.ended(Acknowledged);
    bench.hear(&client.association());
    assert_eq!(bench.ended(Unacknowledged), "");
    assert_eq!(
        bench.hear(&client.association()),
        "0: link ended, 0: link made Ccmp, 0: association 0"
    );
    assert_eq!(bench.ended(Acknowledged), "0: m1 #1");
}

#[test]
fn a_client_that_comes_back_during_its_leave_is_a_new_client_after_it() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::serving(&mut slot, wpa2(), 1);
    let mut client = Client::new(1);
    bench.admit(&mut client, 0);
    bench.ap.remove(client.individual()).unwrap();
    assert_eq!(bench.steps(), "0: link ended, 0: deauthentication 2");
    // Its Authentication is dropped while the leave runs.
    let request = client.authentication();
    assert_eq!(
        bench.take(&request, Integrity::Unverified),
        ApReceived::Dropped(ApDrop::State)
    );
    assert_eq!(bench.ended(Acknowledged), "0: remove key");
    assert_eq!(bench.key_ended(0), "0: left Removed");
    bench.admit(&mut client, 0);
    assert_eq!(bench.state(0), "authorized");
}

/// The moment of the machine's next deadline, and its steps then.
fn at_deadline(bench: &mut Bench<'_>) -> (u64, String) {
    bench.now = bench.ap.poll_deadline().unwrap().as_micros();
    (bench.now, bench.steps())
}

#[test]
fn a_message_that_nobody_answers_goes_by_its_windows_and_then_the_client_leaves() {
    // (how the first Message 1 ended, its window).
    for (end, first) in [(Acknowledged, 1_000_000), (Unacknowledged, 100_000)] {
        let mut slot = MaybeUninit::uninit();
        let mut bench = Bench::serving(&mut slot, wpa2(), CLIENTS);
        let mut client = Client::new(1);
        bench.hear(&client.authentication());
        bench.ended(Acknowledged);
        bench.hear(&client.association());
        assert_eq!(bench.ended(Acknowledged), "0: m1 #1");
        // The window begins at the frame's end, not at its hand-out.
        bench.now = 50;
        bench.ended(end);
        let mut expected = 50 + first;
        for counter in 2..=4 {
            assert_eq!(
                at_deadline(&mut bench),
                (expected, format!("0: m1 #{counter}"))
            );
            bench.ended(end);
            expected += 1_000_000;
        }
        assert_eq!(
            at_deadline(&mut bench),
            (
                expected,
                "0: link ended, 0: deauthentication 15".to_string()
            )
        );
        assert_eq!(bench.ended(NotSent), "0: left HandshakeTimeout");
        assert_eq!(bench.state(0), "free");
    }
}

#[test]
fn message3_takes_the_first_window_even_acknowledged_and_a_later_answer_to_it_counts() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::serving(&mut slot, wpa2(), CLIENTS);
    let mut client = Client::new(1);
    bench.hear(&client.authentication());
    bench.ended(Acknowledged);
    bench.hear(&client.association());
    bench.ended(Acknowledged);
    client.learn(&bench.frame);
    // Message 2 overtakes Message 1's own end: Message 3 waits for that end
    // and for the key's.
    assert_eq!(bench.hear(&client.message2()), "0: install key");
    assert_eq!(bench.key_ended(0), "");
    bench.group_number = 5;
    assert_eq!(bench.ended(Acknowledged), "0: m3 #2");
    assert_eq!(
        bench.number,
        ApFrameNumber::Link(FrameProtection::Unprotected)
    );
    let first = message(&bench.frame);
    bench.ended(Acknowledged);
    bench.group_number = 9;
    assert_eq!(at_deadline(&mut bench), (100_000, "0: m3 #3".to_string()));
    let again = message(&bench.frame);
    // Each carries the group's numbers of its own moment and the one group
    // key of the run, under the pairwise key of the handshake.
    let mut keys = Vec::new();
    for (message, number) in [(first, 5), (again, 9)] {
        let key = message.key_frame().unwrap();
        assert!(key.check_mic(&client.ptk(), &mut SoftwareAes128).is_ok());
        assert_eq!(key.key_receive_sequence(), &[number, 0, 0, 0, 0, 0, 0, 0]);
        let mut wrapped = key.key_data().to_vec();
        let plain = oer_portable_crypto_contracts_engine::rfc3394::unwrap(
            &mut SoftwareAes128,
            &oer_portable_crypto_contracts_engine::Aes128Key::copy_from(
                client.ptk().kek().as_bytes(),
            ),
            &mut wrapped,
        )
        .unwrap();
        let group = parse_gtk_key_data(plain, &RSN, &[], None).unwrap();
        assert_eq!(group.gtk.key_id().get(), 1);
        keys.push(*group.gtk.key().as_bytes());
    }
    assert_eq!(keys, [[1; 16], [1; 16]], "the run's first draw");
    // The answer to the first one, late.
    assert_eq!(
        bench.hear(&client.message4_to(2)),
        "0: link Carrying, 0: joined"
    );
}

#[test]
fn a_stopped_engine_builds_no_message3_and_its_window_tries_again() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::serving(&mut slot, wpa2(), CLIENTS);
    let mut client = Client::new(1);
    bench.hear(&client.authentication());
    bench.ended(Acknowledged);
    bench.hear(&client.association());
    bench.ended(Acknowledged);
    client.learn(&bench.frame);
    bench.ended(Acknowledged);
    bench.hear(&client.message2());
    bench.ap.pairwise_key_ended(place(0));
    assert_eq!(bench.steps_on(&mut Stopped), "");
    assert_eq!(bench.state(0), "m3");
    assert_eq!(at_deadline(&mut bench).1, "0: m3 #3");
    // An engine that never works ends as a client that never answers.
    bench.ended(Unacknowledged);
    for _ in 0..2 {
        bench.now = bench.ap.poll_deadline().unwrap().as_micros();
        assert_eq!(bench.steps_on(&mut Stopped), "");
    }
    assert_eq!(
        at_deadline(&mut bench).1,
        "0: link ended, 0: deauthentication 15"
    );
}

/// A Message 3 without a group key to carry is not built, as with an engine
/// that stopped: each window opens, and the client leaves by its attempts.
#[test]
fn a_network_without_its_group_key_builds_no_message3_and_the_client_leaves() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::serving(&mut slot, wpa2(), CLIENTS);
    let mut client = Client::new(1);
    bench.hear(&client.authentication());
    bench.ended(Acknowledged);
    bench.hear(&client.association());
    bench.ended(Acknowledged);
    client.learn(&bench.frame);
    bench.ended(Acknowledged);
    bench.hear(&client.message2());
    let Life::Given(_, security) = &mut bench.ap.life else {
        panic!("the network is given")
    };
    *security = Security::Open(OpenRun::Serving);
    bench.ap.pairwise_key_ended(place(0));
    assert_eq!(bench.steps(), "");
    let mut windows = Vec::new();
    for _ in 0..3 {
        assert_eq!(bench.state(0), "m3");
        let (at, did) = at_deadline(&mut bench);
        assert_eq!(did, "");
        windows.push(at);
    }
    assert_eq!(windows, [100_000, 1_100_000, 2_100_000]);
    assert_eq!(
        at_deadline(&mut bench),
        (
            3_100_000,
            "0: link ended, 0: deauthentication 15".to_string()
        )
    );
    assert_eq!(bench.ended(Acknowledged), "0: remove key");
    assert_eq!(bench.key_ended(0), "0: left HandshakeTimeout");
}

/// A place is counted after its time is settled: the farewell's end frees the
/// place at the poll that says the network stopped, and no later poll comes.
#[test]
fn an_open_network_stops_with_a_client_that_only_authenticated() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::serving(&mut slot, ApSecurity::Open, CLIENTS);
    let mut client = Client::new(1);
    assert_eq!(bench.hear(&client.authentication()), "0: authentication 0");
    assert_eq!(bench.ended(Acknowledged), "");
    bench.ap.stop().unwrap();
    assert_eq!(bench.steps(), "0: deauthentication 2");
    assert_eq!(bench.ended(Acknowledged), "stopped");
    // The network is idle: it starts again.
    bench.ap.start(&mut bench.random).unwrap();
    assert_eq!(bench.steps(), "started");
}

/// Two clients at one poll: every place is settled before anything is handed
/// out, so the first one's response does not count the second, whose time
/// passed at the same moment.
#[test]
fn a_member_whose_time_has_passed_is_not_in_another_s_response() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::serving(&mut slot, ApSecurity::Open, CLIENTS);
    let [mut first, mut second] = [1, 2].map(|last| {
        let mut client = Client::new(last);
        client.rsn.clear();
        client
    });
    for (index, client) in [&mut first, &mut second].into_iter().enumerate() {
        bench.hear(&client.authentication());
        bench.end_of(index, Acknowledged);
    }
    // The second has DSSS rates alone, and its response is not heard.
    let request = second.association_with(&[1, 2, 0x82, 0x84]);
    bench.hear(&request);
    bench.end_of(1, Unacknowledged);
    assert!(bench.ap.bss_protection().non_erp_present);
    let erp = |frame: &[u8]| {
        let at = frame.windows(2).position(|element| element == [42, 1]);
        frame[at.unwrap() + 2]
    };
    // One moment before its time passes, the first one's response counts it.
    bench.now = POLICY.association.as_micros() - 1;
    let request = first.association();
    let authentication = first.authentication();
    bench.hear(&authentication);
    bench.ended(Acknowledged);
    assert_eq!(bench.hear(&request), "0: link made Open, 0: association 0");
    assert_ne!(erp(&bench.frame), 0);
    bench.ended(Unacknowledged);
    // At that moment it does not, though the first one's place comes first.
    bench.now += 1;
    bench.take(&first.association(), Integrity::Unverified);
    let mut responses = Vec::new();
    while let Some(ApStep::Act(action)) = bench.ap.poll_action(at(bench.now)) {
        if let ApAction::Transmit(transmit) = action
            && transmit.bytes[0] == 0x10
        {
            responses.push(erp(transmit.bytes));
        }
    }
    assert_eq!(responses, [0]);
    assert_eq!(bench.state(1), "leaving");
}

#[test]
fn a_full_network_gives_a_newcomer_the_oldest_place_that_only_authenticated() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::serving(&mut slot, wpa2(), CLIENTS);
    let mut resident = Client::new(1);
    bench.admit(&mut resident, 0);
    let mut others = [2, 3, 4, 5].map(Client::new);
    for (index, other) in others[..2].iter_mut().enumerate() {
        bench.now += 1;
        bench.hear(&other.authentication());
        bench.end_of(index + 1, Acknowledged);
    }
    // The first of the two asks again: the second is the oldest now.
    bench.now += 1;
    assert_eq!(
        bench.hear(&others[0].authentication()),
        "1: authentication 0"
    );
    // A place whose frame is on its way is not given away.
    bench.now += 1;
    assert_eq!(
        bench.hear(&others[2].authentication()),
        "2: authentication 0"
    );
    assert_eq!(
        bench.hear(&others[3].authentication()),
        "reply: authentication 17"
    );
    bench.reply_ended();
    // The one that gave way is no client now.
    assert_eq!(
        bench.hear(&others[1].association()),
        "reply: deauthentication 9"
    );
    assert_eq!(
        bench.ap.authorized().collect::<Vec<_>>(),
        [(place(0), resident.individual())]
    );
}

#[test]
fn associated_clients_keep_their_places_and_the_limit_is_the_network_s() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::serving(&mut slot, wpa2(), 2);
    let mut clients = [1, 2, 3].map(Client::new);
    bench.admit(&mut clients[0], 0);
    bench.admit(&mut clients[1], 1);
    // The third place exists, and the network admits two.
    assert_eq!(
        bench.hear(&clients[2].authentication()),
        "reply: authentication 17"
    );
    bench.reply_ended();
    let frame = clients[0].management(12, &[3, 0]);
    assert_eq!(bench.hear(&frame), "0: link ended, 0: remove key");
    // Its place is not free before its key is out.
    assert_eq!(
        bench.hear(&clients[2].authentication()),
        "reply: authentication 17"
    );
    bench.reply_ended();
    assert_eq!(bench.key_ended(0), "0: left Departed");
    assert_eq!(
        bench.hear(&clients[2].authentication()),
        "0: authentication 0"
    );
}

#[test]
fn a_silent_client_is_asked_after_and_leaves_only_when_it_was_not_heard() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::serving(&mut slot, wpa2(), CLIENTS);
    let mut client = Client::new(1);
    bench.admit(&mut client, 0);
    let inactivity = POLICY.inactivity.as_micros();
    bench.heard = 7;
    assert_eq!(at_deadline(&mut bench), (inactivity, String::new()));
    // Heard at 7: its time runs from there.
    assert_eq!(
        at_deadline(&mut bench),
        (
            inactivity + 7,
            "0: link ended, 0: disassociation 4".to_string()
        )
    );
    assert_eq!(bench.ended(Unacknowledged), "0: deauthentication 2");
    assert_eq!(bench.ended(Unacknowledged), "0: remove key");
    assert_eq!(bench.key_ended(0), "0: left Inactivity");
}

/// Serve one client and stop, from `start` on: every step of the run.
fn run(bench: &mut Bench<'_>) -> Vec<String> {
    let mut client = Client::new(1);
    let mut steps = Vec::new();
    bench.ap.start(&mut bench.random).unwrap();
    steps.push(bench.steps());
    bench.ap.group_key_ended();
    steps.push(bench.steps());
    bench.admit(&mut client, 0);
    bench.ap.power(place(0), StaPowerManagement::PowerSave);
    steps.push(bench.steps());
    bench.ap.stop().unwrap();
    assert_eq!(bench.ap.stop(), Err(ApNotServing));
    steps.push(bench.steps());
    steps.push(bench.ended(Acknowledged));
    // Nobody is admitted while the network stops.
    let other = Client::new(2).authentication();
    assert_eq!(
        bench.take(&other, Integrity::Unverified),
        ApReceived::Dropped(ApDrop::NotServing)
    );
    steps.push(bench.ended(Acknowledged));
    steps.push(bench.key_ended(0));
    bench.ap.group_key_ended();
    steps.push(bench.steps());
    steps
}

#[test]
fn a_stop_takes_everything_down_and_the_next_run_is_as_the_first() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::idle(&mut slot);
    bench.ap.set_profile(&profile(wpa2(), CLIENTS)).unwrap();
    let first = run(&mut bench);
    assert_eq!(
        first,
        [
            "install group key",
            "started",
            "group Held, 0: link Held",
            "0: link ended, 0: disassociation 2",
            "0: deauthentication 2",
            "0: remove key",
            "0: left Stopped, remove group key",
            "stopped",
        ]
    );
    // It draws another group key: `admit` reads its handshake with it.
    assert_eq!(run(&mut bench), first);
    // Idle again: another network may be given.
    bench.ap.set_profile(&profile(ApSecurity::Open, 1)).unwrap();
}

#[test]
fn a_stop_during_the_group_key_s_write_waits_for_it() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::idle(&mut slot);
    bench.ap.set_profile(&profile(wpa2(), CLIENTS)).unwrap();
    bench.ap.start(&mut bench.random).unwrap();
    // Not asked yet: nothing to take down.
    bench.ap.stop().unwrap();
    assert_eq!(bench.steps(), "stopped");
    bench.ap.start(&mut bench.random).unwrap();
    assert_eq!(bench.steps(), "install group key");
    bench.ap.stop().unwrap();
    assert_eq!(bench.steps(), "");
    bench.ap.group_key_ended();
    assert_eq!(bench.steps(), "remove group key");
    bench.ap.group_key_ended();
    assert_eq!(bench.steps(), "stopped");
}

#[test]
fn a_finished_run_owes_the_port_nothing_and_keeps_no_secret() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::serving(&mut slot, wpa2(), 1);
    let mut client = Client::new(1);
    bench.admit(&mut client, 0);
    // A new handshake is under way, its Message 1 on the air.
    bench.hear(&client.association());
    assert_eq!(bench.key_ended(0), "0: link made Ccmp, 0: association 0");
    assert_eq!(bench.ended(Acknowledged), "0: m1 #1");
    bench.ap.finish();
    assert!(
        bench
            .ap
            .places
            .iter()
            .all(|place| matches!(place.client, super::super::Client::Free))
    );
    assert!(matches!(
        bench.ap.life,
        Life::Given(
            _,
            Security::Wpa2 {
                run: ProtectedRun::Ended,
                ..
            }
        )
    ));
    assert_eq!(bench.steps(), "stopped");
    bench.ap.finish();
    assert_eq!(bench.steps(), "");
    // The frame is the port's until its end, across the next start: its
    // place takes nobody, and the end tells no client anything.
    bench.ap.start(&mut bench.random).unwrap();
    bench.steps();
    bench.ap.group_key_ended();
    bench.steps();
    assert_eq!(bench.hear(&client.authentication()), "1: authentication 0");
    assert_eq!(bench.ended(Acknowledged), "");
    assert_eq!(bench.ap.places[0].air, Air::Quiet);
}

#[test]
fn an_open_network_authorizes_by_the_response_and_writes_no_key() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::serving(&mut slot, ApSecurity::Open, CLIENTS);
    let mut client = Client::new(1);
    bench.hear(&client.authentication());
    bench.ended(Acknowledged);
    // A client that protects is not taken down to an open one.
    assert_eq!(bench.hear(&client.association()), "reply: association 40");
    bench.reply_ended();
    client.rsn.clear();
    assert_eq!(
        bench.hear(&client.association()),
        "0: link made Open, 0: association 0"
    );
    assert_eq!(bench.ended(Acknowledged), "0: link Carrying, 0: joined");
    bench.ap.stop().unwrap();
    assert_eq!(bench.steps(), "0: link ended, 0: disassociation 2");
    assert_eq!(bench.ended(Acknowledged), "0: deauthentication 2");
    assert_eq!(bench.ended(Acknowledged), "0: left Stopped, stopped");
}

#[test]
fn one_reply_and_one_probe_response_are_out_at_a_time() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::serving(&mut slot, wpa2(), CLIENTS);
    let busy = ApReceived::Dropped(ApDrop::ReplyBusy);
    let mut client = Client::new(1);
    let probe = |client: &mut Client, ssid: &[u8]| {
        let mut body = vec![0, u8::try_from(ssid.len()).unwrap()];
        body.extend_from_slice(ssid);
        client.management(4, &body)
    };
    let request = client.association();
    assert_eq!(bench.hear(&request), "reply: deauthentication 9");
    assert_eq!(bench.take(&request, Integrity::Unverified), busy);
    // A probe has a place of its own, named or by the wildcard.
    for ssid in [SSID, b""] {
        let request = probe(&mut client, ssid);
        assert_eq!(bench.hear(&request), "probe response");
        assert_eq!(bench.take(&request, Integrity::Unverified), busy);
        bench
            .ap
            .frame_ended(ApTxTag::ProbeResponse, Unacknowledged, at(0));
    }
    let other = probe(&mut client, b"other");
    assert_eq!(
        bench.take(&other, Integrity::Unverified),
        ApReceived::Dropped(ApDrop::NotServed)
    );
    bench.reply_ended();
    assert_eq!(bench.hear(&request), "reply: deauthentication 9");
}

#[test]
fn the_machine_numbers_its_own_frames_in_one_space_and_a_link_its_client_s() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::serving(&mut slot, wpa2(), CLIENTS);
    let mut client = Client::new(1);
    let number = |bench: &Bench<'_>| {
        (
            bench.number,
            u16::from_le_bytes([bench.frame[22], bench.frame[23]]) >> 4,
        )
    };
    bench.hear(&client.authentication());
    assert_eq!(number(&bench), (ApFrameNumber::Written, 0));
    bench.ended(Acknowledged);
    bench.hear(&client.association());
    assert_eq!(
        number(&bench),
        (ApFrameNumber::Link(FrameProtection::Unprotected), 0)
    );
    bench.ended(Acknowledged);
    assert_eq!(
        number(&bench),
        (ApFrameNumber::Link(FrameProtection::Unprotected), 0)
    );
    bench.ended(Acknowledged);
    bench.hear(&Client::new(2).association());
    assert_eq!(number(&bench), (ApFrameNumber::Written, 1));
}

/// The AID of a response is its place's, and its elements say what the
/// present members require.
#[test]
fn an_association_response_names_the_place_and_the_members_protection() {
    let mut slot = MaybeUninit::uninit();
    let mut bench = Bench::serving(&mut slot, ApSecurity::Open, CLIENTS);
    // A DSSS-only client without short preambles, then an HT one.
    let mut old = Client::new(1);
    old.rsn.clear();
    bench.hear(&old.authentication());
    bench.ended(Acknowledged);
    let mut request = old.association_with(&[1, 2, 0x82, 0x84]);
    // Its Short Preamble bit.
    request[24] &= !0x20;
    bench.hear(&request);
    let erp = |frame: &[u8]| {
        frame
            .windows(2)
            .position(|element| element == [42, 1])
            .map(|at| frame[at + 2])
    };
    assert_eq!(bench.frame[28..30], [1, 0xc0]);
    assert_eq!(erp(&bench.frame), Some(0b111));
    bench.ended(Acknowledged);
    assert_eq!(
        bench.ap.bss_protection().ht.mode,
        HtProtectionMode::NonHtMixed
    );
    let mut new = Client::new(2);
    new.rsn.clear();
    bench.hear(&new.authentication());
    bench.end_of(1, Acknowledged);
    bench.hear(&new.association());
    assert_eq!(bench.frame[28..30], [2, 0xc0]);
    assert_eq!(erp(&bench.frame), Some(0b111));
    // A member that leaves requires nothing any more.
    let leave = old.management(12, &[3, 0]);
    bench.hear(&leave);
    assert!(!bench.ap.bss_protection().non_erp_present);
}

/// The clients' states, for the pull request's table: a client's place is its
/// largest state, the handshake.
#[test]
fn a_client_s_place_is_its_handshake_and_holds_no_frame_and_no_network_key() {
    use core::mem::size_of;
    let place = size_of::<Place>();
    std::println!(
        "place {place}, handshake {}, machine of 15 {}, of one {}",
        size_of::<RsnApHandshake>(),
        size_of::<AccessPoint<15, 4>>(),
        size_of::<AccessPoint<1, 4>>(),
    );
    assert!(place <= size_of::<RsnApHandshake>() + 88, "{place}");
    assert_eq!(
        size_of::<AccessPoint<15, 4>>() - size_of::<AccessPoint<1, 4>>(),
        14 * place
    );
}
