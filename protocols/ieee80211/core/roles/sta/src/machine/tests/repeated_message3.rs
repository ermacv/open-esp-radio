use super::*;

fn exchange_terminals() -> [FrameEnd; 3] {
    [
        FrameEnd::Delivered,
        FrameEnd::NotAcknowledged,
        FrameEnd::NotSent(Unsent::Over),
    ]
}

pub(super) fn response_counters(world: &World<'_>, from: usize) -> Vec<u64> {
    world.frames[from..]
        .iter()
        .map(|frame| {
            let protected = frame[1] & 0x40 != 0;
            let qos = frame[0] & 0x80 != 0;
            let start = 32 + usize::from(qos) * 2 + usize::from(protected) * 8;
            let end = frame.len();
            oer_protocols_ieee80211_core_security_rsn::EapolKeyFrame::parse(&frame[start..end])
                .unwrap()
                .replay_counter()
                .get()
        })
        .collect()
}

#[test]
fn a_waiting_m3_responds_only_to_the_latest_counter_after_the_current_m4_terminal() {
    for connected in [false, true] {
        for counters in [&[4][..], &[4, 5][..]] {
            for outcome in exchange_terminals() {
                installed(|mint| {
                    let (mut world, ptk) = if connected {
                        wpa2_connected::<2>(mint)
                    } else {
                        wpa2_associated::<2>(mint)
                    };
                    world.switches.on(Switch::HoldTransmissions);
                    world.receive(at(50), &retry_message3(&ptk, 3, 0x99));
                    assert_eq!(world.submitted.len(), 1);
                    let before = world.frames.len();
                    for counter in counters {
                        world.receive(at(51), &retry_message3(&ptk, *counter, 0x99));
                    }
                    assert_eq!(world.frames.len(), before);
                    world.take();
                    world.outcomes.push_back(outcome);
                    world.end_transmissions(at(52));
                    world.run(at(52));
                    assert_eq!(
                        response_counters(&world, before),
                        [*counters.last().unwrap()]
                    );
                    assert_eq!(
                        world.station.is_connected(),
                        connected || outcome == FrameEnd::Delivered
                    );
                    assert!(
                        world
                            .seen
                            .iter()
                            .all(|event| !matches!(event, Seen::InstallPairwise(_)))
                    );
                    world.switches.off(Switch::HoldTransmissions);
                    world.run(at(53));
                    assert!(world.station.is_connected());
                });
            }
        }
    }
}

#[test]
fn a_waiting_gm1_responds_only_to_the_latest_counter_after_the_current_gm2_terminal() {
    for counters in [&[4][..], &[4, 5][..]] {
        for outcome in exchange_terminals() {
            installed(|mint| {
                let (mut world, ptk) = wpa2_connected::<2>(mint);
                world.switches.on(Switch::HoldTransmissions);
                world.receive_verified(at(50), &group_message1(&ptk, 3, 2));
                let before = world.frames.len();
                for counter in counters {
                    world.receive_verified(at(51), &group_message1(&ptk, *counter, 2));
                }
                assert_eq!(world.frames.len(), before);
                world.outcomes.push_back(outcome);
                world.end_transmissions(at(52));
                world.run(at(52));
                assert_eq!(
                    response_counters(&world, before),
                    [*counters.last().unwrap()]
                );
                world.switches.off(Switch::HoldTransmissions);
                world.run(at(53));
                assert!(world.station.is_connected());
            });
        }
    }
}

#[test]
fn waiting_kinds_follow_the_shared_replay_order_without_dropping_either_frame() {
    for group_first in [true, false] {
        for outcome in exchange_terminals() {
            installed(|mint| {
                let (mut world, ptk) = wpa2_connected::<2>(mint);
                world.switches.on(Switch::HoldTransmissions);
                world.receive_verified(at(50), &group_message1(&ptk, 3, 2));
                let before = world.frames.len();
                if group_first {
                    world.receive_verified(at(51), &group_message1(&ptk, 4, 2));
                    world.receive(at(51), &retry_message3(&ptk, 5, 0x99));
                } else {
                    world.receive(at(51), &retry_message3(&ptk, 4, 0x99));
                    world.receive_verified(at(51), &group_message1(&ptk, 5, 2));
                }
                assert_eq!(world.frames.len(), before);
                world.outcomes.push_back(outcome);
                world.end_transmissions(at(52));
                world.run(at(52));
                assert_eq!(response_counters(&world, before), [4]);
                world.outcomes.push_back(outcome);
                world.end_transmissions(at(53));
                world.run(at(53));
                assert_eq!(response_counters(&world, before), [4, 5]);
                world.switches.off(Switch::HoldTransmissions);
                world.run(at(54));
                assert!(world.station.is_connected());
                assert!(world.deadline().is_none());
            });
        }
    }
}

/// The responses from `from` on: whether each answers a pairwise message
/// (Message 4) or a group one (Group Message 2).
fn response_kinds(world: &World<'_>, from: usize) -> Vec<bool> {
    world.frames[from..]
        .iter()
        .map(|frame| {
            let protected = frame[1] & 0x40 != 0;
            let qos = frame[0] & 0x80 != 0;
            let start = 32 + usize::from(qos) * 2 + usize::from(protected) * 8;
            oer_protocols_ieee80211_core_security_rsn::EapolKeyFrame::parse(&frame[start..])
                .unwrap()
                .key_info()
                .pairwise()
        })
        .collect()
}

/// The two kinds share one frontier: of a Message 3 and a Group Message 1 that wait, a later message under a counter
/// that either has, or under a lower one, is none (IEEE Std 802.11-2024, 12.7.2, field d)).
#[test]
fn the_kinds_that_wait_share_one_frontier() {
    installed(|mint| {
        let (mut world, ptk) = wpa2_connected::<2>(mint);
        world.switches.on(Switch::HoldTransmissions);
        world.receive_verified(at(50), &group_message1(&ptk, 3, 2));
        let before = world.frames.len();
        world.receive_verified(at(51), &group_message1(&ptk, 5, 2));
        for counter in [4, 5] {
            let refused = world.deliver(at(51), &retry_message3(&ptk, counter, 0x99), meta());
            assert_eq!(
                refused,
                Err(StaRxError::Security(
                    RsnConnectedSupplicantError::StaleReplayCounter
                ))
            );
        }
        for step in [52, 53] {
            world.outcomes.push_back(FrameEnd::Delivered);
            world.end_transmissions(at(step));
            world.run(at(step));
        }
        assert_eq!(response_counters(&world, before), [5]);
        assert_eq!(response_kinds(&world, before), [false]);
    });
}

/// Three messages in a row while an answer is on its way: the third takes the place of the one of its kind that waits,
/// and the other kind's stays. The last of each kind is answered, in the order in which the two came, and the
/// station has the keys of both.
#[test]
fn a_third_message_takes_the_place_of_its_own_kind_alone() {
    const M3: bool = true;
    const GM1: bool = false;
    for (kinds, answered) in [
        ([M3, GM1, M3], [(5, GM1), (6, M3)]),
        ([GM1, M3, GM1], [(5, M3), (6, GM1)]),
        ([M3, M3, GM1], [(5, M3), (6, GM1)]),
        ([GM1, GM1, M3], [(5, GM1), (6, M3)]),
    ] {
        installed(|mint| {
            let (mut world, ptk) = wpa2_connected::<2>(mint);
            world.switches.on(Switch::HoldTransmissions);
            world.receive_verified(at(50), &group_message1(&ptk, 3, 2));
            let before = world.frames.len();
            for (counter, kind) in (4..).zip(kinds) {
                if kind == M3 {
                    world.receive(at(51), &retry_message3(&ptk, counter, 0x55));
                } else {
                    world.receive_verified(at(51), &group_message1(&ptk, counter, 2));
                }
            }
            assert_eq!(world.frames.len(), before, "the first answer is out");
            for step in [52, 53, 54] {
                world.end_transmissions(at(step));
                world.run(at(step));
            }
            let answers = response_counters(&world, before).into_iter();
            let answers: Vec<_> = answers.zip(response_kinds(&world, before)).collect();
            assert_eq!(answers, answered, "{kinds:?}");
            assert!(world.groups().contains(&(1, 0x55)), "{kinds:?}");
            assert!(world.station.is_connected());
        });
    }
}

/// A Message 3 that is repeated before its keys are installed asks for nothing: its one Message 4 is still to go.
#[test]
fn a_message3_repeated_before_its_keys_are_installed_is_answered_once() {
    installed(|mint| {
        let (mut world, ptk) = wpa2_connected::<2>(mint);
        let before = world.frames.len();
        let message3 = retry_message3(&ptk, 3, 0x77);
        let stale = Err(StaRxError::Security(
            RsnConnectedSupplicantError::StaleReplayCounter,
        ));
        assert_eq!(world.deliver(at(50), &message3, meta()), Ok(()));
        assert_eq!(world.deliver(at(50), &message3, meta()), stale);
        let answer = given!(world, at(50), "Message 4 brings the key");
        assert_eq!(world.deliver(at(50), &message3, meta()), stale);
        world.transmitted(answer);
        world.run(at(50));
        assert_eq!(response_counters(&world, before), [3]);
        // Its Message 4 was lost: the access point counts on.
        assert_eq!(world.deliver(at(51), &message3, meta()), stale);
        let counted = retry_message3(&ptk, 4, 0x77);
        assert_eq!(world.deliver(at(51), &counted, meta()), Ok(()));
        world.run(at(51));
        assert_eq!(response_counters(&world, before), [3, 4]);
        assert_eq!(world.groups(), [(1, 0x77)]);
    });
}

#[test]
fn invalid_mic_and_non_increasing_counters_never_replace_waiting_keys() {
    for group in [false, true] {
        for initial in [false, true] {
            installed(|mint| {
                let (mut world, ptk) = if initial {
                    wpa2_associated::<2>(mint)
                } else {
                    wpa2_connected::<2>(mint)
                };
                world.switches.on(Switch::HoldTransmissions);
                world.receive(at(50), &retry_message3(&ptk, 3, 0x99));
                let before = world.frames.len();
                let candidate = |counter| {
                    if group {
                        let mut frame = group_message1(&ptk, counter, 2);
                        // Vary CCMP's independent frontier separately from the
                        // EAPOL replay counter being tested.
                        frame.drain(24..32);
                        frame[1] &= !0x40;
                        frame
                    } else {
                        retry_message3(&ptk, counter, 0x99)
                    }
                };
                world.receive_verified(at(51), &protected_received(candidate(5), 100));
                let mut bad_mic = candidate(7);
                *bad_mic.last_mut().unwrap() ^= 1;
                for (index, (frame, reason)) in [
                    (bad_mic, RsnConnectedSupplicantError::InvalidMic),
                    (
                        candidate(4),
                        RsnConnectedSupplicantError::StaleReplayCounter,
                    ),
                    (
                        candidate(5),
                        RsnConnectedSupplicantError::StaleReplayCounter,
                    ),
                ]
                .into_iter()
                .enumerate()
                {
                    assert_eq!(
                        world.deliver(
                            at(51),
                            &protected_received(frame, 101 + index as u64),
                            verified_meta()
                        ),
                        Err(StaRxError::Security(reason))
                    );
                }
                assert_eq!(world.frames.len(), before);
                world.end_transmissions(at(52));
                world.run(at(52));
                assert_eq!(response_counters(&world, before), [5]);
            });
        }
    }
}

#[test]
fn connected_deferral_has_no_station_timeout_and_waits_for_the_port_terminal() {
    for group in [false, true] {
        installed(|mint| {
            let (mut world, ptk) = wpa2_connected::<2>(mint);
            world.switches.on(Switch::HoldTransmissions);
            world.receive(at(50), &retry_message3(&ptk, 3, 0x99));
            if group {
                world.receive_verified(at(51), &group_message1(&ptk, 4, 2));
            } else {
                world.receive(at(51), &retry_message3(&ptk, 4, 0x99));
            }
            let before = world.frames.len();
            world.take();
            assert!(world.deadline().is_none());
            let late = Instant::from_micros(u64::MAX - 1);
            world.input(late, StaInput::Tick);
            world.run(late);
            assert!(world.station.is_connected());
            assert!(world.take().is_empty());
            assert_eq!(world.frames.len(), before);
            world.outcomes.push_back(FrameEnd::NotAcknowledged);
            world.end_transmissions(late);
            world.run(late);
            assert_eq!(response_counters(&world, before), [4]);
            assert!(world.station.is_connected());
        });
    }
}

#[test]
fn original_d4_deadline_with_a_deferred_m3_fails_once_even_if_the_old_m4_later_delivers() {
    installed(|mint| {
        let (mut world, ptk) = wpa2_associated::<2>(mint);
        let deadline = world.station.poll_deadline().unwrap();
        world.switches.on(Switch::HoldTransmissions);
        world.receive(at(50), &retry_message3(&ptk, 3, 0x99));
        for counter in [4, 5] {
            world.receive(at(51), &retry_message3(&ptk, counter, 0x99));
            assert_eq!(world.station.poll_deadline(), Some(deadline));
        }
        let before = world.frames.len();
        world.input(deadline, StaInput::Tick);
        world.switches.off(Switch::HoldTransmissions);
        world.run(deadline);
        for _ in 0..2 {
            world.input(deadline, StaInput::Tick);
            world.run(deadline);
        }
        assert!(!world.station.is_connected());
        assert_eq!(
            world
                .completed
                .iter()
                .filter(|terminal| terminal.outcome
                    == StaCommandOutcome::ConnectFailed(StaDisconnectReason::HandshakeFailed))
                .count(),
            1
        );
        assert_eq!(
            world
                .seen
                .iter()
                .filter(|event| **event
                    == Seen::Notify(StaNotice::Disconnected(
                        StaDisconnectReason::HandshakeFailed
                    )))
                .count(),
            1
        );
        assert!(
            world.frames[before..]
                .iter()
                .all(|frame| frame[0] & 0xfc == 0xc0)
        );
        assert!(world.no_keys());
    });
}

#[test]
fn a_disabled_link_takes_what_it_deferred_along() {
    for initial in [false, true] {
        installed(|mint| {
            let (mut world, ptk) = if initial {
                wpa2_associated::<2>(mint)
            } else {
                wpa2_connected::<2>(mint)
            };
            world.switches.on(Switch::HoldTransmissions);
            world.receive(at(50), &retry_message3(&ptk, 3, 0x99));
            world.receive(at(51), &retry_message3(&ptk, 4, 0x99));
            world.receive_verified(at(51), &group_message1(&ptk, 5, 2));
            let before = world.frames.len();
            world.outcomes.push_back(FrameEnd::NotSent(Unsent::Stopped));
            world.end_transmissions(at(52));
            world.run(at(52));
            assert!(matches!(
                world.station.state,
                State::Leave(ref leave) if leave.step == LeaveStep::Disabled
            ));
            assert_eq!(world.frames.len(), before);
            let mut world = restarted(world);
            world.take();
            world.run(at(60));
            assert_eq!(world.frames.len(), before, "nothing of it is answered");
        });
    }
}

#[test]
fn authenticated_higher_m3_keeps_ptk_and_answers_with_matching_mac_protection() {
    for protected in [false, true] {
        for material in [0x99, 0x55] {
            installed(|mint| {
                let (mut world, ptk) = wpa2_connected::<2>(mint);
                let before = world.frames.len();
                let frame = retry_message3(&ptk, 3, material);
                if protected {
                    world.receive_verified(at(50), &protected_received(frame, 901));
                } else {
                    world.receive(at(50), &frame);
                }
                assert!(world.station.is_connected());
                assert_eq!(
                    world.frames.len(),
                    before + 1,
                    "higher authenticated M3 needs M4"
                );
                assert_eq!(world.eapol.last(), Some(&(protected, protected)));
                assert!(
                    !world
                        .seen
                        .iter()
                        .any(|event| matches!(event, Seen::InstallPairwise(_)))
                );
                assert_eq!(world.groups(), [(1, material)]);
                let State::Associated(Associated {
                    link: Link::Rsn(_, RsnStep::Connected(_, rsn)),
                    ..
                }) = &mut world.station.state
                else {
                    panic!()
                };
                assert_eq!(rsn.supplicant.replay_counter().get(), 3);
            });
        }
    }
}

#[test]
fn failed_initial_m4_answers_a_protected_repeat_with_a_protected_m4() {
    for material in [0x99, 0x55] {
        installed(|mint| {
            let (mut world, ptk) = wpa2_associated::<2>(mint);
            world.outcomes.push_back(FrameEnd::NotAcknowledged);
            world.receive(at(33), &retry_message3(&ptk, 2, 0x99));
            assert!(!world.station.is_connected());
            world.take();
            world.receive_verified(
                at(34),
                &protected_received(retry_message3(&ptk, 3, material), 901),
            );
            assert!(world.station.is_connected());
            assert_eq!(world.eapol.last(), Some(&(true, true)));
            assert!(
                world
                    .seen
                    .iter()
                    .all(|event| !matches!(event, Seen::InstallPairwise(_)))
            );
        });
    }
}

/// Keys of other IDs stay beside a new one until their places are needed: then
/// the oldest goes. One whose material is asked for again is not written.
#[test]
fn a_key_of_another_id_stays_until_its_place_is_needed() {
    fn exercise<const GROUPS: usize>() {
        installed(|mint| {
            let (mut world, ptk) = wpa2_connected::<GROUPS>(mint);
            let mut held = std::vec![(1, 0x99)];
            for (counter, key_id) in (3..).zip([2, 3, 0, 1, 2]) {
                let material = u8::try_from(counter).unwrap();
                world.take();
                world.receive(at(50), &message3_of(&ptk, counter, key_id, material));
                let before = held.len();
                held.retain(|(id, _)| *id != key_id);
                if held.len() == GROUPS {
                    held.remove(0);
                }
                let removes = before - held.len();
                held.push((key_id, material));
                assert_eq!(world.groups(), held);
                let seen = world.take();
                let count = |of: &Seen| seen.iter().filter(|seen| *seen == of).count();
                assert_eq!(count(&Seen::RemoveKey), removes);
                assert_eq!(count(&Seen::InstallGroup(key_id)), 1);
            }
            for (counter, (key_id, material)) in (8..).zip(held.clone()) {
                world.take();
                world.receive(at(51), &message3_of(&ptk, counter, key_id, material));
                assert!(
                    world
                        .take()
                        .iter()
                        .all(|event| !matches!(event, Seen::InstallGroup(_) | Seen::RemoveKey))
                );
            }
            assert_eq!(world.groups(), held);
            world.command(at(52), 2, StaCommand::Disconnect).unwrap();
            world.run(at(52));
            assert_eq!(world.groups(), []);
            assert!(world.no_keys());
        });
    }
    exercise::<1>();
    exercise::<2>();
    exercise::<3>();
    exercise::<4>();
}

/// A Message 3 with new group keys comes while those of the one before it are being installed, before the step that installs
/// them or behind it. Before it they wait yet: the newer keys take their place, and the older are neither installed nor
/// answered. Behind it their answer is out: the newer wait for its end, and both are installed and answered in turn.
#[test]
fn keys_that_come_as_others_are_installed_replace_them_or_wait_behind_their_answer() {
    let installs = |world: &mut World<'_>| -> Vec<u8> {
        let took = world.take().into_iter();
        took.filter_map(|event| match event {
            Seen::InstallGroup(key_id) => Some(key_id),
            _ => None,
        })
        .collect()
    };
    installed(|mint| {
        let (mut world, ptk) = wpa2_connected::<2>(mint);
        let before = world.frames.len();
        world.take();
        for (counter, key_id) in [(3, 2), (4, 3)] {
            let frame = message3_of(&ptk, counter, key_id, 0x70 + key_id);
            world.deliver(at(50), &frame, meta()).unwrap();
        }
        world.run(at(50));
        assert_eq!(installs(&mut world), [3], "the older was never installed");
        assert_eq!(response_counters(&world, before), [4]);
        assert!(world.groups().contains(&(3, 0x73)));
    });
    installed(|mint| {
        let (mut world, ptk) = wpa2_connected::<2>(mint);
        let before = world.frames.len();
        world.take();
        world.switches.on(Switch::HoldTransmissions);
        world.receive(at(50), &message3_of(&ptk, 3, 2, 0x72));
        assert_eq!(installs(&mut world), [2]);
        world.receive(at(51), &message3_of(&ptk, 4, 3, 0x73));
        assert_eq!(installs(&mut world), [], "an answer is out");
        assert_eq!(response_counters(&world, before), [3]);
        world.outcomes.push_back(FrameEnd::Delivered);
        world.end_transmissions(at(52));
        world.run(at(52));
        assert_eq!(installs(&mut world), [3]);
        assert_eq!(response_counters(&world, before), [3, 4]);
        assert!(world.station.is_connected());
    });
}
