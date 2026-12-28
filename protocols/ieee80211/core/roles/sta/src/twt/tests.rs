use super::*;
use std::vec::Vec;

use MpduOutcome::{Acknowledged, Unacknowledged};
use oer_protocols_ieee80211_wire::twt::TwtRequestFields;

/// Two attempts of a setup and three of a teardown.
const POLICY: IndividualTwtPolicy = IndividualTwtPolicy {
    response_timeout: NonZeroDuration::constant::<1_000>(),
    retry_interval: NonZeroDuration::constant::<100>(),
    setup_attempts: NonZeroU8::new(2).unwrap(),
    teardown_attempts: NonZeroU8::new(3).unwrap(),
};

fn at(micros: u64) -> Instant {
    Instant::from_micros(micros)
}

fn tsf(micros: u64) -> TsfInstant {
    TsfInstant::from_micros(micros)
}

fn span(micros: u64) -> TsfDuration {
    TsfDuration::from_micros(micros)
}

fn flow(id: u8) -> IndividualTwtFlowId {
    IndividualTwtFlowId::new(id).unwrap()
}

/// Periods of 256 µs every 1 024, from 10 000 on.
fn parameters(command: IndividualTwtSetupCommand) -> IndividualTwtParameterSet {
    IndividualTwtParameterSet {
        request: TwtRequestFields::from_bytes([0; 2])
            .with_requesting_sta(command.is_requester_command())
            .with_setup_command(command)
            .with_implicit(true),
        target_wake_time: tsf(10_000),
        nominal_minimum_wake_duration: 1,
        wake_interval_mantissa: 1_024,
        twt_channel: 0,
    }
}

fn proposal(command: IndividualTwtSetupCommand) -> IndividualTwtProposal {
    IndividualTwtProposal::new(TwtControlFields::REQUEST, parameters(command)).unwrap()
}

const REQUEST: IndividualTwtSetupCommand = IndividualTwtSetupCommand::Request;
const DEMAND: IndividualTwtSetupCommand = IndividualTwtSetupCommand::Demand;
const ACCEPT: IndividualTwtSetupCommand = IndividualTwtSetupCommand::Accept;

/// An answer in `id` with `token`.
fn answer(id: u8, token: u8, parameters: IndividualTwtParameterSet) -> IndividualTwtAction {
    let setup =
        IndividualTwtSetup::new(DialogToken::ZERO, TwtControlFields::REQUEST, parameters).unwrap();
    IndividualTwtAction::Setup(setup.of_flow(flow(id), DialogToken::new(token)))
}

fn tears(teardown: IndividualTwtTeardown) -> IndividualTwtAction {
    IndividualTwtAction::Teardown(teardown)
}

/// Runs `act` on a requester of its own.
fn requester(act: impl for<'r> FnOnce(IndividualTwtRequester<'r>)) {
    let mut room = IndividualTwtRoom::EMPTY;
    act(IndividualTwtRequester::new(&mut room, POLICY));
}

fn asks(of: &mut IndividualTwtRequester<'_>, id: u8, command: IndividualTwtSetupCommand, now: u64) {
    let IndividualTwtFlow::Idle(idle) = of.flow(flow(id)) else {
        panic!("the flow is idle");
    };
    idle.queue_setup(proposal(command), at(now));
}

fn tears_down(of: &mut IndividualTwtRequester<'_>, id: u8, now: u64) {
    let IndividualTwtFlow::Held(held) = of.flow(flow(id)) else {
        panic!("the flow is held");
    };
    held.queue_teardown(at(now));
}

/// The frame that is owed.
fn frame<'r>(of: &mut IndividualTwtRequester<'r>, now: u64) -> IndividualTwtTransmission<'r> {
    match of.service(at(now)) {
        IndividualTwtService::Transmit(frame) => frame,
        other => panic!("a frame is due: {other:?}"),
    }
}

fn event(of: &mut IndividualTwtRequester<'_>, now: u64) -> IndividualTwtRequesterEvent {
    match of.service(at(now)) {
        IndividualTwtService::Event(event) => event,
        other => panic!("something happened: {other:?}"),
    }
}

fn removal<'r>(of: &mut IndividualTwtRequester<'r>, now: u64) -> IndividualTwtRemoval<'r> {
    match of.service(at(now)) {
        IndividualTwtService::Remove(removal) => removal,
        other => panic!("the hardware holds one: {other:?}"),
    }
}

fn rests(of: &mut IndividualTwtRequester<'_>, now: u64) -> bool {
    matches!(of.service(at(now)), IndividualTwtService::Idle)
}

fn is_idle(of: &mut IndividualTwtRequester<'_>, id: u8) -> bool {
    matches!(of.flow(flow(id)), IndividualTwtFlow::Idle(_))
}

fn is_busy(of: &mut IndividualTwtRequester<'_>, id: u8) -> bool {
    matches!(of.flow(flow(id)), IndividualTwtFlow::Busy)
}

/// `id` asked with `token` and its access point accepted: what the hardware is to take.
fn accepted<'r>(
    of: &mut IndividualTwtRequester<'r>,
    (id, token): (u8, u8),
    now: u64,
) -> IndividualTwtInstall<'r> {
    asks(of, id, REQUEST, now);
    let sent = frame(of, now);
    let _ = of.complete(sent, Acknowledged, at(now));
    match of.on_action(answer(id, token, parameters(ACCEPT)), at(now)) {
        IndividualTwtAnswer::Install(install) => install,
        other => panic!("it was accepted: {other:?}"),
    }
}

/// The same, and the hardware holds it.
fn active(of: &mut IndividualTwtRequester<'_>, whose: (u8, u8), now: u64) {
    let install = accepted(of, whose, now);
    of.installed(install);
    assert!(of.agreement(flow(whose.0)).is_some());
}

/// A setup goes at its time with the association's next token, and goes again in the policy's time.
/// Of two attempts the second is the last.
#[test]
fn a_setup_goes_as_often_as_the_policy_says() {
    requester(|mut of| {
        asks(&mut of, 2, REQUEST, 50);
        assert!(rests(&mut of, 49));
        assert_eq!(of.next_deadline(), Some(at(50)));
        let first = frame(&mut of, 50);
        assert_eq!(first.flow(), flow(2));
        // Category, action, token, the element, its length and the control; then the flow's bits.
        assert_eq!(first.body().as_slice()[..6], [22, 6, 1, 216, 15, 0]);
        assert_eq!(first.body().as_slice()[7], 1);
        assert_eq!(of.next_deadline(), None);
        assert_eq!(
            of.complete(first, Unacknowledged, at(60)),
            Some(IndividualTwtRequesterEvent::SetupRetryScheduled {
                flow_id: flow(2),
                retry_at: at(160),
            })
        );
        assert!(rests(&mut of, 159));
        let second = frame(&mut of, 160);
        assert_eq!(second.body().as_slice()[2], 2, "a token of its own");
        assert_eq!(
            of.complete(second, Unacknowledged, at(170)),
            Some(IndividualTwtRequesterEvent::SetupTxFailed { flow_id: flow(2) })
        );
        assert!(is_idle(&mut of, 2));
    });
}

/// The answer to a delivered setup is waited for until its time, and no longer: then it goes again,
/// or was the last.
#[test]
fn a_setup_without_an_answer_times_out() {
    requester(|mut of| {
        asks(&mut of, 0, REQUEST, 0);
        let sent = frame(&mut of, 0);
        assert_eq!(
            of.complete(sent, Acknowledged, at(10)),
            Some(IndividualTwtRequesterEvent::SetupPublished {
                flow_id: flow(0),
                response_deadline: at(1_010),
            })
        );
        assert_eq!(of.next_deadline(), Some(at(1_010)));
        assert!(rests(&mut of, 1_009));
        assert_eq!(
            event(&mut of, 1_010),
            IndividualTwtRequesterEvent::SetupRetryScheduled {
                flow_id: flow(0),
                retry_at: at(1_110),
            }
        );
        let sent = frame(&mut of, 1_110);
        let _ = of.complete(sent, Acknowledged, at(1_110));
        assert_eq!(
            event(&mut of, 3_000),
            IndividualTwtRequesterEvent::SetupTimedOut { flow_id: flow(0) }
        );
        assert!(is_idle(&mut of, 0));
    });
}

/// A teardown has its own number of attempts, and ends with the first that is delivered.
#[test]
fn a_teardown_goes_as_often_as_the_policy_says() {
    for delivered in [1, 3, 4] {
        requester(|mut of| {
            active(&mut of, (5, 1), 0);
            tears_down(&mut of, 5, 0);
            assert!(is_busy(&mut of, 5), "the hardware lets it go first");
            assert_eq!(of.agreement(flow(5)), None);
            let gone = removal(&mut of, 0);
            assert_eq!(gone.flow(), flow(5));
            assert!(rests(&mut of, 0), "it is asked once");
            of.removed(gone, at(20));
            let mut now = 20;
            for attempt in 1..=3 {
                assert!(rests(&mut of, now - 1));
                let sent = frame(&mut of, now);
                assert_eq!(sent.body().as_slice(), [22, 7, 5]);
                let flow_id = flow(5);
                let retry_at = at(now + 100);
                let (outcome, expected) = if attempt == delivered {
                    (
                        Acknowledged,
                        IndividualTwtRequesterEvent::TeardownComplete { flow_id },
                    )
                } else if attempt == 3 {
                    (
                        Unacknowledged,
                        IndividualTwtRequesterEvent::TeardownTxFailed { flow_id },
                    )
                } else {
                    (
                        Unacknowledged,
                        IndividualTwtRequesterEvent::TeardownRetryScheduled { flow_id, retry_at },
                    )
                };
                assert_eq!(of.complete(sent, outcome, at(now)), Some(expected));
                if attempt == delivered {
                    break;
                }
                now += 100;
            }
            assert!(is_idle(&mut of, 5));
        });
    }
}

/// Neither the end of time nor the last token refuses a setup.
#[test]
fn the_ends_of_the_clock_and_of_the_tokens_refuse_nothing() {
    requester(|mut of| {
        of.room.next_dialog_token = DialogToken::new(255);
        asks(&mut of, 2, REQUEST, u64::MAX);
        let sent = frame(&mut of, u64::MAX);
        assert_eq!(sent.body().as_slice()[2], 255);
        assert_eq!(
            of.complete(sent, Acknowledged, at(u64::MAX)),
            Some(IndividualTwtRequesterEvent::SetupPublished {
                flow_id: flow(2),
                response_deadline: at(u64::MAX),
            })
        );
        assert_eq!(of.room.next_dialog_token, DialogToken::new(1));
    });
}

#[test]
fn a_proposal_is_a_request_for_a_periodic_agreement() {
    let of = |parameters| IndividualTwtProposal::new(TwtControlFields::REQUEST, parameters).err();
    assert_eq!(of(parameters(REQUEST)), None);
    assert_eq!(
        of(parameters(ACCEPT)),
        Some(IndividualTwtProposalError::Wire(
            TwtWireError::RequestCommandFromResponder
        ))
    );
    let explicit = IndividualTwtParameterSet {
        request: parameters(REQUEST).request.with_implicit(false),
        ..parameters(REQUEST)
    };
    assert_eq!(of(explicit), Some(IndividualTwtProposalError::Explicit));
    let endless = IndividualTwtParameterSet {
        wake_interval_mantissa: 0,
        ..parameters(REQUEST)
    };
    assert_eq!(
        of(endless),
        Some(IndividualTwtProposalError::Wire(
            TwtWireError::ZeroWakeIntervalMantissa
        ))
    );
}

/// Only the answer to the setup that waits for one counts: by its flow, its token and its sender.
#[test]
fn an_answer_is_that_of_the_setup_that_waits() {
    requester(|mut of| {
        let accept = parameters(ACCEPT);
        let stale =
            |answered: IndividualTwtAnswer<'_>| matches!(answered, IndividualTwtAnswer::Stale);
        assert!(stale(of.on_action(answer(2, 1, accept), at(0))));
        asks(&mut of, 2, REQUEST, 0);
        let sent = frame(&mut of, 0);
        let _ = of.complete(sent, Acknowledged, at(0));
        assert!(stale(of.on_action(answer(2, 2, accept), at(0))));
        assert!(stale(of.on_action(answer(3, 1, accept), at(0))));
        assert!(stale(
            of.on_action(answer(2, 1, parameters(REQUEST)), at(0))
        ));
        let IndividualTwtAnswer::Install(install) = of.on_action(answer(2, 1, accept), at(0))
        else {
            panic!("that is it");
        };
        let agreement = *install.agreement();
        assert_eq!(agreement.flow_id, flow(2));
        assert_eq!(agreement.target_wake_time, tsf(10_000));
        assert_eq!(
            agreement.schedule,
            TwtWakeSchedule::new(span(1_024), span(256)).unwrap()
        );
        assert_eq!(of.agreement(flow(2)), None, "the hardware does not hold it");
        assert!(is_busy(&mut of, 2));
        of.installed(install);
        assert_eq!(of.agreement(flow(2)), Some(agreement));
    });
}

/// The answer that came to be owed.
fn owed_answer<'r>(of: &mut IndividualTwtRequester<'r>, now: u64) -> IndividualTwtAnswer<'r> {
    match of.service(at(now)) {
        IndividualTwtService::Answer(answer) => answer,
        other => panic!("an answer was read: {other:?}"),
    }
}

/// The answer may be read before its setup comes back. It counts as that does, however it did: an
/// answered setup went. Nothing is asked again, and the flow is busy until the end.
#[test]
fn an_answer_may_come_before_its_setup_is_back() {
    use IndividualTwtSetupCommand::{Dictate, Reject};
    for came in [Some(Acknowledged), Some(Unacknowledged), None] {
        for command in [ACCEPT, Dictate, Reject] {
            requester(|mut of| {
                asks(&mut of, 2, REQUEST, 0);
                let sent = frame(&mut of, 0);
                for (token, early) in [(2, false), (1, true), (1, false)] {
                    match of.on_action(answer(2, token, parameters(command)), at(0)) {
                        IndividualTwtAnswer::Early => assert!(early),
                        IndividualTwtAnswer::Stale => assert!(!early),
                        other => panic!("its setup is out: {other:?}"),
                    }
                }
                assert!(is_busy(&mut of, 2) && rests(&mut of, 5_000));
                match came {
                    Some(outcome) => assert_eq!(of.complete(sent, outcome, at(9)), None),
                    None => of.not_sent(sent),
                }
                assert!(is_busy(&mut of, 2) && of.next_deadline().is_none());
                match owed_answer(&mut of, 9) {
                    IndividualTwtAnswer::Install(install) => {
                        assert_eq!(command, ACCEPT);
                        of.installed(install);
                        assert!(of.agreement(flow(2)).is_some());
                    }
                    IndividualTwtAnswer::Alternative { .. } => assert_eq!(command, Dictate),
                    IndividualTwtAnswer::Rejected { .. } => assert_eq!(command, Reject),
                    other => panic!("{command:?}: {other:?}"),
                }
                assert_eq!(is_idle(&mut of, 2), command != ACCEPT);
                assert!(rests(&mut of, 5_000), "nothing is asked again");
            });
        }
    }
}

/// A flow that ends behind an early answer forgets it, before its setup is back and after.
#[test]
fn an_early_answer_is_forgotten_with_its_flow() {
    for ends in ENDS {
        for back in [false, true] {
            requester(|mut of| {
                asks(&mut of, 2, REQUEST, 0);
                let sent = frame(&mut of, 0);
                let _ = of.on_action(answer(2, 1, parameters(ACCEPT)), at(0));
                if back {
                    assert_eq!(of.complete(sent, Acknowledged, at(0)), None);
                    ends(&mut of);
                } else {
                    ends(&mut of);
                    let late = of.on_action(answer(2, 1, parameters(ACCEPT)), at(0));
                    assert!(matches!(late, IndividualTwtAnswer::Stale));
                    assert!(is_busy(&mut of, 2));
                    assert_eq!(of.complete(sent, Acknowledged, at(0)), None);
                }
                assert!(is_idle(&mut of, 2) && rests(&mut of, 5_000));
            });
        }
    }
}

/// A Reject, an Alternate and a Dictate leave the flow idle; a Reject needs no schedule.
#[test]
fn an_answer_that_is_no_accept_leaves_the_flow_idle() {
    use IndividualTwtSetupCommand::{Alternate, Dictate, Reject};
    for command in [Reject, Alternate, Dictate] {
        requester(|mut of| {
            asks(&mut of, 6, REQUEST, 0);
            let sent = frame(&mut of, 0);
            let _ = of.complete(sent, Acknowledged, at(0));
            let mut fields = parameters(command);
            if command == Reject {
                fields.wake_interval_mantissa = 0;
            }
            match of.on_action(answer(6, 1, fields), at(0)) {
                IndividualTwtAnswer::Rejected { flow_id } => {
                    assert_eq!((command, flow_id), (Reject, flow(6)));
                }
                IndividualTwtAnswer::Alternative {
                    command: said,
                    proposed,
                } => {
                    assert_eq!((said, proposed.flow_id), (command, flow(6)));
                    assert_ne!(command, Reject);
                }
                other => panic!("{command:?}: {other:?}"),
            }
            assert!(is_idle(&mut of, 6));
        });
    }
}

/// An explicit agreement is not installed: the access point is told at once.
#[test]
fn an_accepted_explicit_agreement_is_torn_down() {
    requester(|mut of| {
        asks(&mut of, 2, REQUEST, 0);
        let sent = frame(&mut of, 0);
        let _ = of.complete(sent, Acknowledged, at(10));
        let mut explicit = parameters(ACCEPT);
        explicit.request = explicit.request.with_implicit(false);
        let IndividualTwtAnswer::ExplicitUnsupported(agreement) =
            of.on_action(answer(2, 1, explicit), at(30))
        else {
            panic!("it cannot be followed");
        };
        assert_eq!(agreement.implicit, IndividualTwtImplicit::Explicit);
        assert_eq!(of.next_deadline(), Some(at(30)));
        assert_eq!(frame(&mut of, 30).body().as_slice(), [22, 7, 2]);
    });
}

/// A Demand is met by its own parameters alone; a Request by whatever is accepted.
#[test]
fn a_demand_is_met_only_by_its_own_parameters() {
    let same = parameters(ACCEPT);
    let changed = [
        IndividualTwtParameterSet {
            target_wake_time: tsf(10_001),
            ..same
        },
        IndividualTwtParameterSet {
            nominal_minimum_wake_duration: 2,
            ..same
        },
        IndividualTwtParameterSet {
            wake_interval_mantissa: 1_025,
            ..same
        },
        IndividualTwtParameterSet {
            request: same.request.with_trigger(true),
            ..same
        },
        IndividualTwtParameterSet {
            request: same.request.with_flow_type(true),
            ..same
        },
        IndividualTwtParameterSet {
            request: same.request.with_protection(true),
            ..same
        },
        IndividualTwtParameterSet {
            request:
                same.request.with_wake_interval_exponent(
                    oer_portable_values_bounded::bits::U8::constant::<1>(),
                ),
            ..same
        },
    ];
    let answers = [(same, true)]
        .into_iter()
        .chain(changed.map(|changed| (changed, false)));
    for (accepted, met) in answers {
        for command in [DEMAND, REQUEST] {
            requester(|mut of| {
                asks(&mut of, 1, command, 0);
                let sent = frame(&mut of, 0);
                let _ = of.complete(sent, Acknowledged, at(0));
                match of.on_action(answer(1, 1, accepted), at(0)) {
                    IndividualTwtAnswer::Install(_) => assert!(met || command == REQUEST),
                    IndividualTwtAnswer::DemandNotMet { flow_id } => {
                        assert!(!met && command == DEMAND && flow_id == flow(1));
                        // The access point believes in an agreement, and is told.
                        assert_eq!(frame(&mut of, 0).body().as_slice(), [22, 7, 1]);
                    }
                    other => panic!("{accepted:?}: {other:?}"),
                }
            });
        }
    }
}

/// The hardware does not take what was accepted: the access point is told.
#[test]
fn an_agreement_that_the_hardware_does_not_take_is_torn_down() {
    requester(|mut of| {
        let install = accepted(&mut of, (4, 1), 0);
        of.not_installed(install, at(70));
        assert_eq!(of.agreement(flow(4)), None);
        assert_eq!(of.next_deadline(), Some(at(70)));
        assert_eq!(frame(&mut of, 70).body().as_slice(), [22, 7, 4]);
    });
}

/// What never goes on the air frees its flow, a setup and a teardown.
#[test]
fn a_frame_that_does_not_go_frees_its_flow() {
    requester(|mut of| {
        asks(&mut of, 3, REQUEST, 0);
        let sent = frame(&mut of, 0);
        of.not_sent(sent);
        assert!(is_idle(&mut of, 3));
        asks(&mut of, 3, REQUEST, 0);
        tears_down(&mut of, 3, 0);
        let sent = frame(&mut of, 0);
        assert_eq!(sent.body().as_slice(), [22, 7, 3]);
        of.not_sent(sent);
        assert!(is_idle(&mut of, 3));
    });
}

/// How the access point, or the association, ends a flow.
const ENDS: [fn(&mut IndividualTwtRequester<'_>); 3] = [
    |of| {
        let _ = of.on_action(tears(IndividualTwtTeardown::One(flow(2))), at(0));
    },
    |of| {
        let _ = of.on_action(tears(IndividualTwtTeardown::All), at(0));
    },
    |of| of.leaves(),
];

/// A frame is out as its flow ends: no setup is taken before it comes back, however it did, and then
/// the flow is idle and nothing of it goes on.
#[test]
fn a_flow_whose_frame_is_out_is_busy_until_it_comes_back() {
    for ends in ENDS {
        for teardown in [false, true] {
            for came in [Some(Acknowledged), Some(Unacknowledged), None] {
                requester(|mut of| {
                    asks(&mut of, 2, REQUEST, 0);
                    if teardown {
                        tears_down(&mut of, 2, 0);
                    }
                    let sent = frame(&mut of, 0);
                    assert!(is_busy(&mut of, 2));
                    ends(&mut of);
                    assert!(is_busy(&mut of, 2) && rests(&mut of, 5_000));
                    match came {
                        Some(outcome) => assert_eq!(of.complete(sent, outcome, at(9)), None),
                        None => of.not_sent(sent),
                    }
                    assert!(is_idle(&mut of, 2) && rests(&mut of, 5_000));
                });
            }
        }
    }
}

/// The hardware takes an agreement as its flow ends: what it took it lets go again, and until then
/// the flow is busy. What it did not take is nothing.
#[test]
fn a_flow_that_ends_while_the_hardware_takes_it_lets_it_go() {
    for ends in ENDS {
        for taken in [true, false] {
            requester(|mut of| {
                let install = accepted(&mut of, (2, 1), 0);
                ends(&mut of);
                assert!(is_busy(&mut of, 2) && rests(&mut of, 5_000));
                if taken {
                    of.installed(install);
                    assert_eq!(of.agreement(flow(2)), None);
                    assert!(is_busy(&mut of, 2));
                    let gone = removal(&mut of, 0);
                    assert!(is_busy(&mut of, 2) && rests(&mut of, 0));
                    of.removed(gone, at(0));
                } else {
                    of.not_installed(install, at(0));
                }
                assert!(
                    is_idle(&mut of, 2) && rests(&mut of, 5_000),
                    "nobody is told"
                );
            });
        }
    }
}

/// The access point's own teardown is not answered with one: not of an agreement that the hardware
/// held, and not of one that it was letting go for a teardown of ours.
#[test]
fn the_access_points_teardown_is_not_answered() {
    for ends in ENDS {
        for ours in [None, Some(false), Some(true)] {
            requester(|mut of| {
                active(&mut of, (2, 1), 0);
                if ours.is_some() {
                    tears_down(&mut of, 2, 0);
                }
                let out = (ours == Some(true)).then(|| removal(&mut of, 0));
                ends(&mut of);
                let gone = out.unwrap_or_else(|| removal(&mut of, 0));
                assert!(is_busy(&mut of, 2));
                of.removed(gone, at(0));
                assert!(is_idle(&mut of, 2) && rests(&mut of, 5_000));
            });
        }
    }
}

/// A flow with nothing out is idle at once: one that asks, waits for an answer or tells of its end.
#[test]
fn a_flow_with_nothing_out_ends_at_once() {
    for ends in ENDS {
        for stage in 0..3 {
            requester(|mut of| {
                asks(&mut of, 2, REQUEST, 0);
                if stage == 1 {
                    let sent = frame(&mut of, 0);
                    let _ = of.complete(sent, Acknowledged, at(0));
                }
                if stage == 2 {
                    tears_down(&mut of, 2, 0);
                }
                ends(&mut of);
                assert!(is_idle(&mut of, 2) && rests(&mut of, 5_000));
            });
        }
    }
}

/// A teardown of one flow leaves the others, and says itself which ended.
#[test]
fn a_teardown_ends_its_flow_alone() {
    requester(|mut of| {
        active(&mut of, (1, 1), 0);
        active(&mut of, (2, 2), 0);
        let one = IndividualTwtTeardown::One(flow(1));
        assert!(matches!(
            of.on_action(tears(one), at(0)),
            IndividualTwtAnswer::TornDown(said) if said == one
        ));
        assert_eq!(removal(&mut of, 0).flow(), flow(1));
        assert!(rests(&mut of, 0));
        assert!(of.agreement(flow(1)).is_none() && of.agreement(flow(2)).is_some());
    });
}

/// The end of the association lets every agreement go, tells nobody and begins the tokens anew.
#[test]
fn a_new_association_begins_with_no_agreement() {
    requester(|mut of| {
        active(&mut of, (1, 1), 0);
        active(&mut of, (7, 2), 0);
        of.leaves();
        let gone: Vec<_> = (0..2).map(|_| removal(&mut of, 0)).collect();
        assert_eq!(
            gone.iter()
                .map(|gone| gone.flow().get())
                .collect::<Vec<_>>(),
            [1, 7]
        );
        for gone in gone {
            of.removed(gone, at(0));
        }
        assert!(rests(&mut of, 5_000));
        active(&mut of, (7, 1), 5_000);
    });
}

/// The value `install` as it would be for flow 2.
fn of_flow_2<'r>(install: &IndividualTwtInstall<'r>) -> IndividualTwtInstall<'r> {
    IndividualTwtInstall {
        agreement: IndividualTwtAgreement {
            flow_id: flow(2),
            ..install.agreement
        },
        of: install.of,
    }
}

/// A value of another requester changes no flow that has none out.
#[test]
fn a_value_of_another_requester_changes_nothing() {
    let (mut one, mut two) = (IndividualTwtRoom::EMPTY, IndividualTwtRoom::EMPTY);
    let mut one = IndividualTwtRequester::new(&mut one, POLICY);
    let mut two = IndividualTwtRequester::new(&mut two, POLICY);
    active(&mut two, (2, 1), 0);
    let held = two.agreement(flow(2));
    asks(&mut one, 2, REQUEST, 0);
    let sent = frame(&mut one, 0);
    assert_eq!(two.complete(sent, Acknowledged, at(0)), None);
    asks(&mut one, 3, REQUEST, 0);
    let sent = frame(&mut one, 0);
    two.not_sent(IndividualTwtTransmission {
        flow: flow(2),
        ..sent
    });
    let install = accepted(&mut one, (4, 3), 0);
    two.installed(of_flow_2(&install));
    two.not_installed(of_flow_2(&install), at(0));
    one.installed(install);
    tears_down(&mut one, 4, 0);
    let gone = removal(&mut one, 0);
    two.removed(
        IndividualTwtRemoval {
            flow: flow(2),
            ..gone
        },
        at(0),
    );
    assert_eq!(two.agreement(flow(2)), held);
}

fn agreement(id: u8, target: u64, interval: u64, duration: u64) -> IndividualTwtAgreement {
    IndividualTwtAgreement {
        flow_id: flow(id),
        control: TwtControlFields::REQUEST,
        trigger: IndividualTwtTrigger::NonTriggerEnabled,
        implicit: IndividualTwtImplicit::Implicit,
        flow_type: IndividualTwtFlowType::Announced,
        protection: IndividualTwtProtection::Unprotected,
        target_wake_time: tsf(target),
        schedule: TwtWakeSchedule::new(span(interval), span(duration)).unwrap(),
    }
}

/// The plan of these agreements at `now`, with a guard of 10.
fn plan(
    agreements: &[IndividualTwtAgreement],
    now: u64,
) -> Result<Option<IndividualTwtWakePlan>, IndividualTwtWakePlanError> {
    let mut room = IndividualTwtRoom::EMPTY;
    let mut of = IndividualTwtRequester::new(&mut room, POLICY);
    for agreement in agreements {
        *agreement.flow_id.select_mut(&mut of.room.flows) = Flow::Active(*agreement);
    }
    of.plan_next_wake(tsf(now), span(10))
}

/// The plan of `flows`: its wake, and its window from and to, open or not.
fn planned(
    flows: &[u8],
    wake: u64,
    window: (u64, u64),
    service_open: bool,
) -> IndividualTwtWakePlan {
    let [first, rest @ ..] = flows else {
        panic!("a plan is of a flow");
    };
    let one = |id: &u8| IndividualTwtFlows::of(flow(*id));
    IndividualTwtWakePlan {
        flows: rest.iter().fold(one(first), |all, id| all.union(one(id))),
        wake: tsf(wake),
        service_start: tsf(window.0),
        service_end: tsf(window.1),
        service_open,
    }
}

#[test]
fn flows_are_those_they_are_made_of() {
    let both = IndividualTwtFlows::of(flow(1)).union(IndividualTwtFlows::of(flow(6)));
    for id in 0..8 {
        assert_eq!(both.contains(flow(id)), id == 1 || id == 6);
        assert_eq!(IndividualTwtFlows::of(flow(3)).contains(flow(id)), id == 3);
    }
}

/// A window ends past 2^64: beyond the TSF generation of the plan, so it is refused and does not
/// wrap. One that ends with the generation is of it.
#[test]
fn a_window_past_the_tsf_is_refused() {
    let beyond = Err(IndividualTwtWakePlanError::BeyondTsfRange);
    let late = agreement(0, u64::MAX - 600, 1_000, 256);
    assert_eq!(plan(&[late], u64::MAX - 100), beyond);
    let last = agreement(0, u64::MAX - 256, 1_000, 256);
    let window = (u64::MAX - 256, u64::MAX);
    assert_eq!(
        plan(&[last], u64::MAX - 256),
        Ok(Some(planned(&[0], u64::MAX - 256, window, true)))
    );
    let past = agreement(0, u64::MAX - 255, 1_000, 256);
    assert_eq!(plan(&[past], u64::MAX - 255), beyond);
}

/// The windows follow the target by the interval. One is open from its start to its end, that not
/// included; the wake is the guard before the next, and never before now nor before the TSF.
#[test]
fn a_plan_follows_the_schedule_from_the_target() {
    let periodic = agreement(1, 1_000, 1_000, 256);
    for (now, wake, start, open) in [
        (0, 990, 1_000, false),
        (995, 995, 1_000, false),
        (1_000, 1_000, 1_000, true),
        (3_100, 3_100, 3_000, true),
        (3_255, 3_255, 3_000, true),
        (3_256, 3_990, 4_000, false),
        (3_995, 3_995, 4_000, false),
    ] {
        assert_eq!(
            plan(&[periodic], now),
            Ok(Some(planned(&[1], wake, (start, start + 256), open))),
            "{now}"
        );
    }
    let early = agreement(0, 5, 1_000, 256);
    assert_eq!(
        plan(&[early], 0),
        Ok(Some(planned(&[0], 0, (5, 261), false)))
    );
    assert_eq!(plan(&[], 0), Ok(None));
}

/// A period as long as its interval is open always, and a guard is shorter than the interval.
#[test]
fn a_guard_is_shorter_than_the_interval() {
    let always = agreement(3, 0, 11, 11);
    assert_eq!(
        plan(&[always], 21),
        Ok(Some(planned(&[3], 21, (11, 22), true)))
    );
    assert_eq!(
        plan(&[agreement(3, 0, 10, 5)], 0),
        Err(IndividualTwtWakePlanError::WakeGuardOutsideInterval {
            flow_id: flow(3),
            wake_guard: span(10),
            interval: span(10),
        })
    );
}

/// Of two flows the plan is that of the open window, or of both when both are open; else of the
/// earlier wake, or of both that wake at once. The order of the flows does not matter.
#[test]
fn a_plan_of_two_flows_is_of_the_first_window() {
    let at_500 = |id| agreement(id, 500, 10_000, 100);
    let at_900 = |id| agreement(id, 900, 10_000, 200);
    for (one, two) in [(0, 1), (1, 0)] {
        let sooner = plan(&[at_500(one), at_900(two)], 0);
        assert_eq!(sooner, Ok(Some(planned(&[one], 490, (500, 600), false))));
        // The later is open, and the sooner is over.
        let open = plan(&[at_500(one), at_900(two)], 950);
        assert_eq!(open, Ok(Some(planned(&[two], 950, (900, 1_100), true))));
        // One is open, and the other wakes now.
        let near = agreement(two, 605, 10_000, 100);
        let first = plan(&[agreement(one, 500, 10_000, 101), near], 600);
        assert_eq!(first, Ok(Some(planned(&[one], 600, (500, 601), true))));
        let both = [
            agreement(one, 0, 10_000, 600),
            agreement(two, 500, 10_000, 600),
        ];
        assert_eq!(
            plan(&both, 550),
            Ok(Some(planned(&[0, 1], 550, (0, 1_100), true)))
        );
        let together = [at_500(one), agreement(two, 500, 10_000, 300)];
        assert_eq!(
            plan(&together, 0),
            Ok(Some(planned(&[0, 1], 490, (500, 800), false)))
        );
    }
}
