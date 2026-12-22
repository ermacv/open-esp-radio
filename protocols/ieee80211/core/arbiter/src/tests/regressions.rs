use super::*;

#[test]
fn failure_withdraws_a_pending_access_point_start() {
    installed(|mint| {
        let (mut arbiter, _) = alone::<NoReservation>(mint);
        arbiter.want_access_point();
        arbiter.upstream(at(0), UpstreamFact::Connected(channel(6)));
        let mut failed = failed(arbiter);
        assert_eq!(
            failed_notices(&mut failed),
            [
                Seen::AccessPoint(AccessPointCommand::Stop),
                Seen::Station(StationNotice::Leave(LeaveReason::PortFailed)),
            ]
        );
        assert!(failed.poll_notice().is_none());
    });
}

#[test]
fn failure_drains_each_lease_once_at_every_gate_stage() {
    // Waiting, Closing, Closed, Retuning,
    // and Running. Both the primary and absence stay owned until failure.
    for stage in 0..5 {
        installed(|mint| {
            let (mut arbiter, home, place) = connected(mint);
            let away = absence(arbiter.request_absence(at(0), scan(6, 10), &home, place));
            arbiter.ready(away.id());
            let now = away.from();
            let mut late_retune = None;
            if stage > 0 {
                let Some(ArbiterAction::CloseGate { .. }) = arbiter.poll_action(now) else {
                    panic!("begin the absence gate cycle")
                };
                if stage > 1 {
                    arbiter.gate_closed();
                }
            }
            if stage > 2 {
                let Some(ArbiterAction::Retune(pending)) = arbiter.poll_action(now) else {
                    panic!("begin the absence retune")
                };
                if stage == 3 {
                    late_retune = Some(pending);
                } else {
                    arbiter.retuned(pending);
                    assert_eq!(
                        run(&mut arbiter, now),
                        [
                            Seen::OpenGate,
                            Seen::Station(StationNotice::AbsenceStarted(away.id())),
                        ]
                    );
                }
            }
            let mut failed = failed(arbiter);
            assert_eq!(
                failed_notices(&mut failed),
                [
                    Seen::AccessPoint(AccessPointCommand::Stop),
                    Seen::Station(StationNotice::AbsenceCancelled(
                        CancelReason::PortFailed,
                        absence_place()
                    )),
                    Seen::Station(StationNotice::LeaseCancelled(
                        CancelReason::PortFailed,
                        self::place()
                    )),
                    Seen::Station(StationNotice::Leave(LeaveReason::PortFailed)),
                ],
                "stage {stage}"
            );
            if let Some(pending) = late_retune {
                failed.retune_ended(pending);
            }
            assert!(
                failed.poll_notice().is_none(),
                "late owners cannot begin another lifecycle"
            );
            assert!(failed.poll_notice().is_none(), "terminals are emitted once");
        });
    }
}

#[test]
fn policy_checks_the_actual_publication_budget_before_consuming_authority() {
    let budget = Duration::from_millis(3);
    let minimum = Duration::from_millis(15); // 2 * (publication 3 + retune 2) + listen 5
    let exact = ArbiterPolicy {
        absence: minimum,
        ..ArbiterPolicy::DEFAULT
    };
    assert!(exact.checked::<AirReservation>(budget).is_ok());
    let short = ArbiterPolicy {
        absence: Duration::from_micros(14_999),
        ..exact
    };
    assert_eq!(
        short.checked::<AirReservation>(budget).err(),
        Some(ArbiterPolicyError::AbsenceTooShort { needed: minimum })
    );
    let long = ArbiterPolicy {
        absence: Duration::from_micros(32_768),
        ..exact
    };
    assert_eq!(
        long.checked::<AirReservation>(budget).err(),
        Some(ArbiterPolicyError::ReservationTooLong)
    );
    assert!(long.checked::<NoReservation>(budget).is_ok());
    assert_eq!(
        exact
            .checked::<NoReservation>(Duration::from_micros(u64::MAX))
            .err(),
        Some(ArbiterPolicyError::AbsenceBudgetOverflow)
    );
    let unordered = ArbiterPolicy {
        follow: ApFollowPolicy {
            min_follow_interval: Duration::from_secs(2),
            max_follow_interval: Duration::from_secs(1),
            ..ApFollowPolicy::DEFAULT
        },
        ..exact
    };
    assert_eq!(
        unordered.checked::<NoReservation>(budget).err(),
        Some(ArbiterPolicyError::FollowIntervalOrder)
    );
    installed(|mint| {
        let authority = mint.into_pools();
        assert!(short.checked::<NoReservation>(budget).is_err());
        let (_arbiter, _primary, _absence) =
            Arbiter::<Caps>::new(exact.checked(budget).unwrap(), channel(1), authority);
    });
}

#[test]
fn exhausted_identities_return_places_without_reusing_an_old_lease_name() {
    installed(|mint| {
        let (mut arbiter, home, absence_place) = connected(mint);
        arbiter.next_id = Some(u64::MAX);
        let final_lease = absence(arbiter.request_absence(at(0), scan(6, 5), &home, absence_place));
        assert_ne!(final_lease.id(), home.id());
        arbiter.release(final_lease);
        let absence_place = run(&mut arbiter, at(0))
            .into_iter()
            .find_map(|event| match event {
                Seen::Station(StationNotice::AbsenceCancelled(CancelReason::Released, place)) => {
                    Some(place)
                }
                _ => None,
            })
            .unwrap();
        assert!(matches!(
            arbiter.request_absence(at(0), scan(6, 5), &home, absence_place),
            AbsenceAnswer::Refused(AbsenceRefusal::IdentityExhausted, _)
        ));
        arbiter.access_point(at(1), AccessPointFact::SwitchDue(channel(6)));
        run(&mut arbiter, at(1));
        let old_id = home.id();
        let home = arbiter.exchange(home).unwrap_err();
        assert_eq!(home.id(), old_id);
        arbiter.release(home);
        let place = run(&mut arbiter, at(1))
            .into_iter()
            .find_map(|event| match event {
                Seen::Station(StationNotice::LeaseEnded(place)) => Some(place),
                _ => None,
            })
            .unwrap();
        assert!(matches!(
            arbiter.request(at(1), connect(11), place),
            Answer::Refused(Refusal::IdentityExhausted, _)
        ));
        assert!(run(&mut arbiter, at(1)).is_empty());
    });
}

#[test]
fn schedule_exhaustion_has_no_announcement_or_follow_backoff() {
    installed(|mint| {
        let (mut arbiter, place) = alone::<NoReservation>(mint);
        let end = Instant::from_micros(u64::MAX);
        arbiter.access_point(
            end,
            AccessPointFact::Running {
                channel: channel(1),
                next_tbtt: end,
                beacon_interval: BeaconInterval::new(Duration::from_millis(100)).unwrap(),
            },
        );
        let Answer::Refused(Refusal::ScheduleExhausted, place) =
            arbiter.request(end, connect(6), place)
        else {
            panic!("unrepresentable move must return its admission place")
        };
        assert!(run(&mut arbiter, end).is_empty());
        assert_eq!(arbiter.channel(), Some(channel(1)));
        assert_eq!(arbiter.poll_deadline(), None);
        assert_eq!(arbiter.coordinator.last_follow_for_test(), None);
        // The returned place admits an on-channel request even at the limit.
        let home = lease(arbiter.request(end, connect(1), place));
        assert_eq!(home.channel(), channel(1));
    });
}

#[test]
fn follow_without_switch_fact_cancels_once_after_one_beacon_interval() {
    installed(|mint| {
        let (mut arbiter, place) = beside_access_point::<NoReservation>(mint);
        let pending = lease(arbiter.request(at(0), connect(6), place));
        assert_eq!(pending.from(), at(550));
        run(&mut arbiter, at(0));
        assert_eq!(arbiter.poll_deadline(), Some(at(650)));
        assert!(run(&mut arbiter, at(649)).is_empty());
        let events = run(&mut arbiter, at(650));
        assert!(matches!(
            events.as_slice(),
            [Seen::Station(StationNotice::LeaseCancelled(_, _))]
        ));
        assert!(run(&mut arbiter, at(650)).is_empty());
        assert_eq!(arbiter.poll_deadline(), None);
        assert_eq!(arbiter.channel(), Some(channel(1)));
        // A later AP terminal may still move its announced BSS, but cannot
        // resurrect the cancelled station lease or publish its Started.
        arbiter.access_point(at(651), AccessPointFact::SwitchDue(channel(6)));
        assert!(
            !run(&mut arbiter, at(651))
                .iter()
                .any(|event| matches!(event, Seen::Station(StationNotice::LeaseStarted(_))))
        );
    });
}

#[test]
fn stopping_ap_preserves_the_promised_earliest_start() {
    installed(|mint| {
        let (mut arbiter, place) = beside_access_point::<NoReservation>(mint);
        let pending = lease(arbiter.request(at(0), connect(6), place));
        run(&mut arbiter, at(0));
        arbiter.access_point(at(100), AccessPointFact::Stopped);
        assert!(run(&mut arbiter, at(100)).is_empty());
        assert_eq!(arbiter.poll_deadline(), Some(pending.from()));
        assert_eq!(arbiter.channel(), Some(channel(1)));
        let events = run(&mut arbiter, pending.from());
        assert!(
            matches!(events.last(), Some(Seen::Station(StationNotice::LeaseStarted(id))) if *id == pending.id())
        );
    });
}

#[test]
fn release_while_closing_cancels_before_outbound_retune() {
    for to in [1, 6] {
        installed(|mint| {
            let (mut arbiter, place) = alone::<NoReservation>(mint);
            let pending = lease(arbiter.request(at(0), connect(to), place));
            let Some(ArbiterAction::CloseGate { .. }) = arbiter.poll_action(at(0)) else {
                panic!("close outgoing gate")
            };
            arbiter.release(pending);
            arbiter.gate_closed();
            assert_eq!(
                run(&mut arbiter, at(0)),
                [
                    Seen::Station(StationNotice::LeaseCancelled(
                        CancelReason::Released,
                        self::place()
                    )),
                    Seen::OpenGate,
                ]
            );
            assert_eq!(arbiter.channel(), Some(channel(1)));
        });
    }
}

#[test]
fn fallback_restart_waits_for_the_completed_return_cycle() {
    for scan_channel in [1, 6] {
        for refuse in [false, true] {
            installed(|mint| {
                let (mut arbiter, place) = beside_access_point::<NoReservation>(mint);
                arbiter.upstream(at(0), UpstreamFact::Connected(channel(1)));
                arbiter.upstream(at(0), UpstreamFact::Lost);
                run(&mut arbiter, at(30_000));
                let scanning = lease(arbiter.request(at(30_001), scan(scan_channel, 10), place));
                run(&mut arbiter, at(30_001));
                run(&mut arbiter, scanning.until().unwrap());
                arbiter.upstream(at(30_020), UpstreamFact::NotFound);
                let Some(ArbiterAction::CloseGate { .. }) = arbiter.poll_action(at(30_020)) else {
                    panic!("AP restart must first complete the return cycle")
                };
                assert!(arbiter.poll_notice(at(30_020)).is_none());
                arbiter.gate_closed();
                if scan_channel != 1 {
                    let Some(ArbiterAction::Retune(pending)) = arbiter.poll_action(at(30_020))
                    else {
                        panic!("return to channel 1 before starting AP")
                    };
                    assert_eq!(pending.channel(), channel(1));
                    if refuse {
                        let RetuneRefused::Failed(mut failed) = arbiter.retune_refused(pending)
                        else {
                            panic!("a refused fallback return must be terminal")
                        };
                        let events = failed_notices(&mut failed);
                        assert!(failed.poll_notice().is_none());
                        assert!(!events.iter().any(|event| matches!(
                            event,
                            Seen::AccessPoint(AccessPointCommand::Start(_))
                        )));
                        return;
                    }
                    arbiter.retuned(pending);
                    assert!(arbiter.poll_notice(at(30_020)).is_none());
                }
                let Some(ArbiterAction::OpenGate) = arbiter.poll_action(at(30_020)) else {
                    panic!("reopen returned gate before AP restart")
                };
                arbiter.gate_opened();
                let events = run(&mut arbiter, at(30_020));
                assert_eq!(events.iter().filter(|event| matches!(event, Seen::AccessPoint(AccessPointCommand::Start(to)) if *to == channel(1))).count(), 1);
            });
        }
    }
}

#[test]
fn an_application_stop_does_not_report_port_failure() {
    installed(|mint| {
        let (mut arbiter, home, place) = connected(mint);
        let _away = absence(arbiter.request_absence(at(0), scan(6, 10), &home, place));
        let mut stopped = arbiter.finish(ArbiterEnd::Stopped);
        let notices: Vec<_> = core::iter::from_fn(|| stopped.poll_notice()).collect();
        assert!(
            notices.iter().all(|notice| !matches!(
                notice,
                ArbiterNotice::Station(
                    StationNotice::LeaseCancelled(CancelReason::PortFailed, _)
                        | StationNotice::AbsenceCancelled(CancelReason::PortFailed, _)
                        | StationNotice::Leave(LeaveReason::PortFailed)
                )
            )),
            "Stop must retain its own terminal cause: {notices:?}"
        );
        assert_eq!(notices.len(), 4);
    });
}

/// What `seen` asked of the gate.
fn gate_asks<'s, 'id>(seen: &'s [Seen<'id, ()>]) -> Vec<&'s Seen<'id, ()>> {
    seen.iter()
        .filter(|seen| matches!(seen, Seen::OpenGate | Seen::CloseGate(())))
        .collect()
}

#[test]
fn stopped_bank_reuses_places_and_opens_its_gate_without_reusing_lease_identity() {
    for closed in [false, true] {
        installed(|mint| {
            let authority = mint.into_pools();
            let (mut arbiter, place, absence) = Arbiter::<Caps>::new(
                ArbiterPolicy::DEFAULT.checked(Duration::ZERO).unwrap(),
                channel(1),
                authority,
            );
            first_cycle(&mut arbiter);
            let first = lease(arbiter.request(at(0), scan(6, 10), place));
            arbiter.ready(first.id());
            if closed {
                let Some(ArbiterAction::CloseGate { .. }) = arbiter.poll_action(at(0)) else {
                    panic!()
                };
                arbiter.gate_closed();
            }
            let mut retired = arbiter.finish(ArbiterEnd::Stopped);
            let mut places = StationPlaceReturns::new(None, Some(absence));
            while let Some(notice) = retired.poll_notice() {
                if let ArbiterNotice::Station(notice) = notice {
                    places.returned(notice);
                }
            }
            let RetiredArbiter::Stopped(bank) = retired else {
                panic!("Stop is reusable")
            };
            let (mut arbiter, places) = bank
                .restart(channel(1), places)
                .unwrap_or_else(|_| panic!("the station's places were returned"))
                .into_parts();
            assert_eq!(
                gate_asks(&run(&mut arbiter, at(1))),
                [&Seen::OpenGate],
                "the radio's stop shut the gate, open or closed before"
            );
            let (place, _absence) = places.into_parts();
            let second = lease(arbiter.request(at(2), scan(6, 10), place));
            assert_ne!(
                second.id(),
                first.id(),
                "an installation must never reuse an old lease ID"
            );
        });
    }
}

/// The first actions of a run whose places are `places`: before the station
/// asks anything, and of its first scan, by what they ask of the port.
fn first_actions<'id>(
    arbiter: &mut TestArbiter<'id>,
    place: LeasePlace<'id>,
) -> (Vec<Seen<'id, ()>>, Vec<Seen<'id, ()>>) {
    let first = run(arbiter, at(0));
    let scan = lease(arbiter.request(at(0), scan(6, 10), place));
    arbiter.ready(scan.id());
    let port = run(arbiter, at(0))
        .into_iter()
        .filter(|seen| matches!(seen, Seen::OpenGate | Seen::CloseGate(()) | Seen::Retune(_)))
        .collect();
    (first, port)
}

/// An arbiter's first run is as its second: the radio's start leaves the
/// gate shut in both, so both begin by opening it, and act alike on the
/// same request.
#[test]
fn a_first_run_begins_as_a_restarted_one() {
    installed(|mint| {
        let (mut arbiter, place, absence) = Arbiter::<Caps>::new(
            ArbiterPolicy::DEFAULT.checked(Duration::ZERO).unwrap(),
            channel(1),
            mint.into_pools(),
        );
        let first = first_actions(&mut arbiter, place);
        assert_eq!(first.0, [Seen::OpenGate]);
        assert_eq!(
            first.1,
            [Seen::CloseGate(()), Seen::Retune(6), Seen::OpenGate]
        );
        let mut retired = arbiter.finish(ArbiterEnd::Stopped);
        let mut places = StationPlaceReturns::new(None, Some(absence));
        while let Some(notice) = retired.poll_notice() {
            if let ArbiterNotice::Station(notice) = notice {
                places.returned(notice);
            }
        }
        let RetiredArbiter::Stopped(bank) = retired else {
            panic!("Stop is reusable")
        };
        let Ok(restart) = bank.restart(channel(1), places) else {
            panic!("the station's places were returned")
        };
        let (mut arbiter, places) = restart.into_parts();
        let (place, _absence) = places.into_parts();
        assert_eq!(first_actions(&mut arbiter, place), first);
    });
}

/// What the arbiter owed and nobody took before the restart is told by the
/// restarted one, first and once: the access point's stop of a run beside
/// one, and the station's order to leave.
#[test]
fn notices_nobody_took_at_the_stop_are_told_after_the_restart() {
    installed(|mint| {
        let (mut arbiter, place, absence) = Arbiter::<Caps>::new(
            ArbiterPolicy::DEFAULT.checked(Duration::ZERO).unwrap(),
            channel(1),
            mint.into_pools(),
        );
        first_cycle(&mut arbiter);
        running(&mut arbiter);
        // The station holds both places: no lease ends at the stop.
        let RetiredArbiter::Stopped(bank) = arbiter.finish(ArbiterEnd::Stopped) else {
            panic!("Stop is reusable")
        };
        let places = StationPlaceReturns::new(Some(place), Some(absence));
        let Ok(restart) = bank.restart(channel(1), places) else {
            panic!("the station's places are its own")
        };
        let (mut arbiter, _places) = restart.into_parts();
        assert_eq!(
            run(&mut arbiter, at(1)),
            [
                Seen::AccessPoint(AccessPointCommand::Stop),
                Seen::Station(StationNotice::Leave(LeaveReason::Stopped)),
                Seen::OpenGate,
            ]
        );
        assert!(arbiter.poll_notice(at(1)).is_none(), "each is told once");
    });
}

#[test]
fn a_stop_while_the_gate_closes_restarts_with_the_places_alone_and_opens_it() {
    installed(|mint| {
        let authority = mint.into_pools();
        let (mut arbiter, place, absence) = Arbiter::<Caps>::new(
            ArbiterPolicy::DEFAULT.checked(Duration::ZERO).unwrap(),
            channel(1),
            authority,
        );
        first_cycle(&mut arbiter);
        let first = lease(arbiter.request(at(0), scan(6, 10), place));
        arbiter.ready(first.id());
        let Some(ArbiterAction::CloseGate { .. }) = arbiter.poll_action(at(0)) else {
            panic!()
        };
        let RetiredArbiter::Stopped(bank) = arbiter.finish(ArbiterEnd::Stopped) else {
            panic!()
        };
        let Err(IncompleteArbiter { bank, mut places }) =
            bank.restart(channel(1), StationPlaceReturns::new(None, Some(absence)))
        else {
            panic!("a missing place has no restart")
        };
        let mut retired = RetiredArbiter::Stopped(bank);
        while let Some(notice) = retired.poll_notice() {
            if let ArbiterNotice::Station(notice) = notice {
                places.returned(notice);
            }
        }
        let RetiredArbiter::Stopped(bank) = retired else {
            panic!()
        };
        let Ok(restart) = bank.restart(channel(1), places) else {
            panic!("the places came back: the closing that ran asks nothing")
        };
        let (mut arbiter, _places) = restart.into_parts();
        assert_eq!(gate_asks(&run(&mut arbiter, at(1))), [&Seen::OpenGate]);
    });
}
