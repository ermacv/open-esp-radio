//! What a turn of the station does not do yet, or not twice: each wait ends with what it is for.

use super::renewal;
use super::*;
use crate::machine::{agreements_room, frame_room};
use oer_protocols_ieee80211_core_arbiter::ArbiterEnd;

fn connected_of<'w, 'id>(world: &'w mut World<'id>) -> &'w mut Connected<Ours> {
    match &mut world.station.state {
        State::Associated(Associated {
            link: Link::Open(connected) | Link::Rsn(_, RsnStep::Connected(connected, _)),
            ..
        }) => connected,
        _ => panic!("it is connected"),
    }
}

/// The scan of a connected station.
fn scan_of(connected: &mut Connected<Ours>) -> &mut Background<Ours> {
    match &mut connected.background {
        Absences::Of(background) => background,
        Absences::None => panic!("a scan runs"),
    }
}

/// The run ends, and of what the arbiter says the station hears that its lease is over alone.
fn loses_its_lease(world: &mut World<'_>, now: Instant) {
    world.arbiter.ends(ArbiterEnd::PortFailed);
    while let Some(action) = world.arbiter.poll_action(now) {
        if let ArbiterAction::Station(notice @ StationNotice::LeaseCancelled(..)) = action {
            world.input(now, StaInput::Arbiter(notice));
        }
    }
}

/// A station before each of its states: its scan, its join, its handshake, its link.
fn stations(each: impl Fn(&str, &mut World<'_>, Instant)) {
    for at_most in ["scan", "join", "handshake", "link"] {
        installed(|mint| {
            if at_most == "handshake" {
                let (mut world, _) = wpa2_associated::<2>(mint);
                return each(at_most, &mut world, at(40));
            }
            if at_most == "link" {
                return each(at_most, &mut connected_world(mint), at(40));
            }
            let mut world = World::new(mint, 3);
            world.command(at(0), 1, StaCommand::Connect).unwrap();
            world.run(at(0));
            if at_most == "join" {
                world.advance();
                world.receive(at(13), &beacon());
                world.advance();
                assert!(matches!(world.station.state, State::Join(_)));
            }
            each(at_most, &mut world, at(40));
        });
    }
}

fn why(world: &mut World<'_>) -> Vec<StaDisconnectReason> {
    let notices = world.take().into_iter().filter_map(|seen| match seen {
        Seen::Notify(StaNotice::Disconnected(reason)) => Some(reason),
        _ => None,
    });
    notices.collect()
}

/// The arbiter has the station leave, wherever it is: it does, by that reason, and tells an access point
/// that has taken it.
#[test]
fn a_station_leaves_from_each_of_its_states() {
    stations(|state, world, now| {
        world.take();
        let leave = LeaveReason::AnotherBand;
        world.input(now, StaInput::Arbiter(StationNotice::Leave(leave)));
        world.run(now);
        assert_eq!(why(world), [StaDisconnectReason::Arbiter(leave)], "{state}");
        let told: &[ReasonCode] = match state {
            "handshake" | "link" => &[ReasonCode::DEAUTH_LEAVING],
            _ => &[],
        };
        assert_eq!(world.deauthentications, told, "{state}");
        assert!(matches!(world.station.state, State::Idle), "{state}");
    });
}

/// The lease is over before its station gave it back: a join and a link end with it, and nothing is
/// said on a channel that is not theirs any more. A scan asks for its channel again.
#[test]
fn a_lease_that_is_over_ends_what_stood_on_it() {
    stations(|state, world, now| {
        world.take();
        loses_its_lease(world, now);
        if state == "scan" {
            assert!(matches!(world.station.state, State::Scan(_)));
            return;
        }
        world.run(now);
        let lost = StaDisconnectReason::Arbiter(LeaveReason::PortFailed);
        assert_eq!(why(world), [lost], "{state}");
        assert!(world.deauthentications.is_empty(), "{state}");
        assert!(matches!(world.station.state, State::Idle), "{state}");
    });
}

/// The word that a lease started moves only who waits for it.
#[test]
fn a_start_that_nobody_waits_for_changes_nothing() {
    stations(|state, world, now| {
        world.input(now, StaInput::Arbiter(StationNotice::LeaseStarted));
        match &world.station.state {
            State::Scan(scan) => {
                assert!(matches!(scan.step, ScanStep::Listen { .. }), "{state}");
            }
            State::Join(join) => assert!(matches!(join.step, JoinStep::Authenticate(..))),
            State::Associated(_) => {}
            _ => panic!("{state}"),
        }
    });
}

/// How a handshake ends.
#[derive(Clone, Copy, Debug)]
enum Ends {
    Late,
    /// The access point sends the station away.
    Refused,
    /// By Message 3.
    Connected,
}

/// Of a handshake that comes to nothing no association is left. One that makes the connection leaves the
/// association as it was and where it was: its link alone is another.
#[test]
fn a_handshake_ends_with_its_association_or_leaves_it_in_its_place() {
    fn lies<'w, 'id>(world: &'w World<'id>) -> Option<&'w Membership<Ours>> {
        match &world.station.state {
            State::Associated(associated) => Some(&associated.member),
            _ => None,
        }
    }
    for ends in [Ends::Late, Ends::Refused, Ends::Connected] {
        installed(|mint| {
            let (mut world, ptk) = wpa2_associated::<2>(mint);
            let before = lies(&world).expect("the handshake runs");
            let (place, was) = (core::ptr::from_ref(before).addr(), facts(before));
            assert!(!world.station.is_connected());
            match ends {
                Ends::Late => {
                    let over = world.station.poll_deadline().unwrap();
                    world.input(over, StaInput::Tick);
                }
                Ends::Refused => {
                    let mut away = std::vec![0xc0, 0, 0, 0];
                    for address in [LOCAL, BSSID, BSSID] {
                        away.extend(address);
                    }
                    away.extend([0, 0, 2, 0]);
                    world.receive(at(33), &away);
                }
                Ends::Connected => {
                    world.receive(at(50), &retry_message3(&ptk, 2, 0x99));
                    let after = lies(&world).expect("the link stands");
                    assert_eq!(core::ptr::from_ref(after).addr(), place);
                    assert_eq!(facts(after), was);
                    assert!(world.station.is_connected());
                    return;
                }
            }
            assert!(lies(&world).is_none(), "{ends:?}");
            assert!(world.station.peer().is_none(), "{ends:?}");
        });
    }
}

/// What tells one association from another.
fn facts(member: &Membership<Ours>) -> impl PartialEq + core::fmt::Debug + use<> {
    (
        (member.network.bssid(), member.channel, member.rate),
        (member.association_id, member.qos, member.bss),
    )
}

/// A tick before its time ends no handshake, whether Message 3 is waited for or the end of Message 4.
#[test]
fn a_handshake_has_all_of_its_time() {
    for confirms in [false, true] {
        installed(|mint| {
            let (mut world, ptk) = wpa2_associated::<2>(mint);
            if confirms {
                world.switches.on(Switch::HoldTransmissions);
                world.receive(at(50), &retry_message3(&ptk, 2, 0x99));
            }
            let over = world.station.poll_deadline().unwrap();
            let before = Instant::from_micros(over.as_micros() - 1);
            world.input(before, StaInput::Tick);
            world.run(before);
            assert!(matches!(
                (&world.station.state, confirms),
                (
                    State::Associated(Associated {
                        link: Link::Rsn(_, RsnStep::Handshake(_)),
                        ..
                    }),
                    false
                ) | (
                    State::Associated(Associated {
                        link: Link::Open(_) | Link::Rsn(_, RsnStep::Connected(..)),
                        ..
                    }),
                    true
                )
            ));
            world.input(over, StaInput::Tick);
            assert!(matches!(world.station.state, State::Leave(_)));
        });
    }
}

/// A scan whose lease was cancelled while its receive rule was being set asks for the channel anew. The
/// old rule's end sets no scan listening: the rule is set again first. What is heard until then is no
/// part of the scan.
#[test]
fn a_scan_listens_behind_its_own_receive_rule_alone() {
    installed(|mint| {
        let mut world = World::new(mint, 3);
        world.switches.on(Switch::HoldConfigured);
        world.command(at(0), 1, StaCommand::Connect).unwrap();
        world.run(at(0));
        assert!(world.switches.take(Switch::Configuring));
        world.receive(at(0), &beacon_on(1));
        assert_eq!(world.station.scan.records().count(), 0);
        loses_its_lease(&mut world, at(1));
        world.arbiter.begins(channel(1));
        world.run(at(1));
        let step = |world: &World<'_>| match &world.station.state {
            State::Scan(scan) => scan.step,
            _ => panic!("it scans"),
        };
        assert_eq!(step(&world), ScanStep::NeedConfigure);
        assert!(!world.switches.take(Switch::Configuring), "one at a time");
        world.input(at(2), configured());
        world.run(at(2));
        assert_eq!(step(&world), ScanStep::AwaitConfigured);
        assert_eq!(world.losses.built, 0);
        assert!(world.switches.take(Switch::Configuring));
        world.input(at(3), configured());
        world.run(at(3));
        assert_eq!(world.losses.built, 1);
    });
}

/// A scan and a background scan end at the last of their cancelled absences, and not one before it.
#[test]
fn a_scan_ends_at_the_last_absence_that_it_may_lose() {
    installed(|mint| {
        let mut world = World::new(mint, 2);
        world.command(at(0), 1, StaCommand::Connect).unwrap();
        world.run(at(0));
        loses_its_lease(&mut world, at(1));
        assert!(matches!(world.station.state, State::Scan(_)));
        world.arbiter.begins(channel(1));
        // The station asks again, and its visit is off before it begins.
        assert!(poll!(world, at(1)).is_none());
        loses_its_lease(&mut world, at(2));
        world.run(at(2));
        let scan = ScanCoverage::Partial;
        assert_eq!(why(&mut world), [StaDisconnectReason::NotFound { scan }]);
    });
    installed(|mint| {
        let mut world = connected_world(mint);
        world.station.config.skipped_absences = 2;
        world.completed.clear();
        world
            .command(at(40), 3, StaCommand::BackgroundScan)
            .unwrap();
        for ends in [false, true] {
            // A frame of its own is out: the station has not said that it leaves.
            connected_of(&mut world).transmission = Transmission::Busy;
            world.run(at(40));
            assert!(matches!(world.station.absence, AbsenceRight::Away(_)));
            world.arbiter.access_point(AccessPointFact::Stopped);
            connected_of(&mut world).transmission = Transmission::Busy;
            while let Some(ArbiterAction::Station(notice)) = world.arbiter.poll_action(at(40)) {
                world.input(at(40), StaInput::Arbiter(notice));
            }
            let background = &connected_of(&mut world).background;
            assert_eq!(matches!(background, Absences::None), ends);
        }
        world.run(at(40));
        let interrupted = Some(BackgroundScanEnd::CancelledAbsences);
        assert_eq!(
            world.completed.last().map(|terminal| terminal.outcome),
            Some(StaCommandOutcome::BackgroundScan { interrupted })
        );
    });
}

/// While a word or a frame of the station's is out, no step of a background scan sends another; as it
/// ends, the step goes.
#[test]
fn a_background_step_waits_for_what_is_out() {
    let until = at(60);
    for step in [
        BackgroundStep::NeedSleep,
        BackgroundStep::NeedProbe,
        BackgroundStep::NeedWake,
        BackgroundStep::HomeProbe { until },
    ] {
        installed(|mint| {
            let mut world = connected_world(mint);
            world
                .command(at(40), 3, StaCommand::BackgroundScan)
                .unwrap();
            let connected = connected_of(&mut world);
            connected.transmission = Transmission::Busy;
            scan_of(connected).step = step;
            assert!(poll!(world, at(41)).is_none(), "{step:?}");
            let connected = connected_of(&mut world);
            assert_eq!(scan_of(connected).step, step);
            connected.transmission = Transmission::Free;
            assert!(
                matches!(poll!(world, at(41)), Some(StaAction::Command(_))),
                "{step:?}"
            );
        });
    }
}

/// While a receive rule is being set, no step of a background scan sets another; as it is, the step goes.
#[test]
fn a_background_step_waits_for_the_rule_before_its_own() {
    for step in [
        // On the network's own channel.
        BackgroundStep::NeedAbsence,
        BackgroundStep::NeedConfigure,
        BackgroundStep::NeedHome,
        BackgroundStep::Narrow,
    ] {
        installed(|mint| {
            let mut world = connected_world(mint);
            world.station.config.channels = scans([scanned(channel(6))]);
            world
                .command(at(40), 3, StaCommand::BackgroundScan)
                .unwrap();
            let epoch = world.station.epochs.current();
            let rule = StationReceive::OtherBssManagement;
            let earlier = world
                .station
                .courier
                .receive(epoch, rule, InterfaceProtection::Open);
            assert!(earlier.is_some());
            scan_of(connected_of(&mut world)).step = step;
            assert!(poll!(world, at(41)).is_none(), "{step:?}");
            assert_eq!(scan_of(connected_of(&mut world)).step, step);
            world.input(at(42), configured());
            assert!(matches!(
                poll!(world, at(42)),
                Some(StaAction::Command(StationCommand::Receive(..)))
            ));
            assert_ne!(scan_of(connected_of(&mut world)).step, step);
        });
    }
}

/// The dwell on the network's own channel lasts, whatever ticks in it.
#[test]
fn a_tick_ends_no_dwell_before_its_time() {
    let until = at(60);
    for step in [
        BackgroundStep::HomeProbe { until },
        BackgroundStep::HomeListen { until },
    ] {
        for (now, over) in [(59, false), (60, true)] {
            installed(|mint| {
                let mut world = connected_world(mint);
                world
                    .command(at(40), 3, StaCommand::BackgroundScan)
                    .unwrap();
                scan_of(connected_of(&mut world)).step = step;
                world.input(at(now), StaInput::Tick);
                let background = scan_of(connected_of(&mut world));
                assert_eq!(background.step != step, over, "{now}");
            });
        }
    }
}

/// A beacon that says nothing of frames for the station has it say nothing. One that does has it say
/// once that it is awake: not again while that word is out.
#[test]
fn the_station_says_once_that_it_is_awake() {
    installed(|mint| {
        let mut world = connected_world(mint);
        // The access point did not hear the last word that it is.
        world.station.config.channels = scans([scanned(channel(1))]);
        world
            .command(at(40), 3, StaCommand::BackgroundScan)
            .unwrap();
        world.run(at(40));
        world.advance();
        world.outcomes.push_back(FrameEnd::NotAcknowledged);
        world.advance();
        world.take();
        world.receive(at(200), &beacon());
        assert_eq!(world.take(), []);
        let mut buffered = [0_u8; 62];
        buffered[..55].copy_from_slice(&beacon());
        buffered[55..].copy_from_slice(&[5, 5, 0, 1, 4, 0, 0b100]);
        world.switches.on(Switch::HoldTransmissions);
        world.receive(at(201), &buffered);
        world.receive(at(202), &buffered);
        assert_eq!(world.submitted.len(), 1);
        world.end_transmissions(at(203));
        world.run(at(203));
        assert_eq!(world.submitted.len(), 0, "it is said");
    });
}

/// While the station's word where it is is out, it answers nothing. Behind it go the answers in the order
/// of what they answer.
#[test]
fn an_answer_waits_for_the_word_that_is_out() {
    installed(|mint| {
        let (mut world, ptk) = wpa2_connected::<2>(mint);
        connected_of(&mut world).transmission = Transmission::Waking;
        let before = world.frames.len();
        for counter in [3, 4] {
            world.receive(at(50), &retry_message3(&ptk, counter, 0x99));
        }
        assert_eq!(world.frames.len(), before);
        connected_of(&mut world).transmission = Transmission::Free;
        world.run(at(51));
        assert_eq!(
            super::repeated_message3::response_counters(&world, before),
            [3, 4]
        );
    });
    // So Message 4 of a renewal.
    installed(|mint| {
        let (mut world, _) = wpa2_connected::<2>(mint);
        world.receive_verified(at(50), &renewal::message1(3));
        connected_of(&mut world).transmission = Transmission::Waking;
        let before = world.frames.len();
        world.receive_verified(at(51), &renewal::message3(4, 2, 0x77));
        assert_eq!(world.frames.len(), before);
        connected_of(&mut world).transmission = Transmission::Free;
        world.run(at(52));
        assert_eq!(world.frames.len(), before + 1);
    });
}

/// A Message 3 that comes again before the first Message 4 went has it answer the last one alone: the
/// access point is past the other.
#[test]
fn an_unsent_message_4_gives_way_to_the_next() {
    installed(|mint| {
        let (mut world, ptk) = wpa2_associated::<2>(mint);
        let earlier = world.out(TxPurpose::HandshakeResponse);
        let before = world.frames.len();
        for counter in [2, 3] {
            world.receive(at(50), &retry_message3(&ptk, counter, 0x99));
        }
        assert_eq!(world.frames.len(), before);
        world.end_transmission(at(51), earlier, FrameEnd::Delivered);
        world.run(at(51));
        assert_eq!(
            super::repeated_message3::response_counters(&world, before),
            [3]
        );
        assert!(world.station.is_connected());
    });
}

/// A frame of the station's own goes at once where nothing is out, the station is home and awake and
/// its block is there; and an agreement is asked for where the engine has answered the last ask.
#[test]
fn a_frame_has_room_where_nothing_stands_in_its_way() {
    installed(|mint| {
        let mut world = connected_world(mint);
        let rooms = |world: &World<'_>| {
            let station = &*world.station;
            let State::Associated(Associated {
                link: Link::Open(connected) | Link::Rsn(_, RsnStep::Connected(connected, _)),
                member,
            }) = &station.state
            else {
                panic!("it is connected");
            };
            (
                frame_room((member, connected), &station.absence, &station.courier),
                agreements_room((member, connected), &station.absence, &station.courier),
            )
        };
        let (free, blocked) = (SendRoom::Free, SendRoom::Blocked);
        assert_eq!(rooms(&world), (free, free));
        for transmission in [Transmission::Busy, Transmission::Waking] {
            connected_of(&mut world).transmission = transmission;
            assert_eq!(rooms(&world), (blocked, blocked));
        }
        connected_of(&mut world).transmission = Transmission::Free;
        use oer_protocols_ieee80211_wire::block_ack::frame::{
            AmsduSupport, BlockAckTimeout, BlockAckWindow,
        };
        let whose = world.station.epochs.current();
        let ask = AgreementAsk {
            tid: WmmUserPriority::UP0,
            dialog_token: oer_protocols_ieee80211_wire::management::DialogToken::new(1),
            window: BlockAckWindow::constant::<8>(),
            amsdu: AmsduSupport::NotSupported,
            timeout: BlockAckTimeout::NEVER,
        };
        let asked = world.station.courier.ask(
            whose,
            ask,
            SaysHow {
                plan: unicast(LegacyRate::Dsss1M),
                until: at(40),
            },
        );
        assert!(asked.is_some());
        assert_eq!(rooms(&world), (free, blocked));
        world
            .command(at(40), 3, StaCommand::BackgroundScan)
            .unwrap();
        world.switches.on(Switch::HoldTransmissions);
        world.run(at(40));
        connected_of(&mut world).transmission = Transmission::Free;
        assert_eq!(rooms(&world).0, blocked, "away");
    });
    installed(|mint| {
        let mut world = connected_world(mint);
        world.out(TxPurpose::Connected(Sending::SaQuery));
        let station = &*world.station;
        let State::Associated(Associated {
            link: Link::Open(connected) | Link::Rsn(_, RsnStep::Connected(connected, _)),
            member,
        }) = &station.state
        else {
            panic!("it is connected");
        };
        assert_eq!(
            frame_room((member, connected), &station.absence, &station.courier),
            SendRoom::Blocked,
            "its block is out"
        );
    });
}

/// A scan visits a channel at least: a list of none is refused where it is made. Behind the last
/// there is no other.
#[test]
fn a_scan_has_a_channel_and_ends_behind_its_last() {
    assert!(ScanChannels::<Ours>::new(&[]).is_none());
    let visit = ScanVisit::first(scans([scanned(channel(1)), scanned(channel(6))]));
    assert_eq!(visit.channel, channel(1));
    let next = visit.next().expect("there is a second");
    assert_eq!(next.channel, channel(6));
    assert!(next.next().is_none());
}
