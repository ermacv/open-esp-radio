use super::*;
use crate::calibration::estimator::PhyDcIqEstimateOutcome;

#[test]
fn compensation_matches_reachable_rom_branches() {
    let step = |measurement, previous, population, upper| {
        rx_dco_compensation_step(
            DcOffset::new(measurement),
            DcOffset::new(previous),
            crate::rx::dc_offset::ControlPopulation::number(population),
            ControlUpper::number(upper),
        )
        .get()
    };
    assert_eq!(step(16, 16, 0, 0), 16);
    assert_eq!(step(16, 16, 2, 4), 2);
    assert_eq!(step(16, -16, 0, 0), 8);
    assert_eq!(step(0, 0, 6, 0), -1);
    assert_eq!(step(1, 1, 6, 4), 1);
}

const MINIMUM_REQUEST: PhyRxDcMinimumRequest = PhyRxDcMinimumRequest {
    window: crate::calibration::estimator::Window::constant::<0x0fa0>(),
    mode: crate::calibration::estimator::PhyDcIqEstimateMode::Radio,
    rx_saturation: crate::rx::saturation::RxSaturation::Clear,
    previous: PhyRxDcLeast {
        i: DcOffset::new(0),
        q: DcOffset::new(0),
        power: LeastPower::Of(WholeDb::new(0)),
    },
};

fn minimum_outcome(
    attempt: u8,
    power: i16,
    readiness_activity_edges: u16,
) -> PhyDcIqEstimateOutcome {
    PhyDcIqEstimateOutcome {
        request: PhyDcIqEstimateRequest {
            window: MINIMUM_REQUEST.window,
            mode: MINIMUM_REQUEST.mode,
        },
        estimate: PhyDcIqEstimate {
            i: DcOffset::new(i32::from(attempt)),
            q: DcOffset::new(-i32::from(attempt)),
            power: WholeDb::new(power),
        },
        readiness_activity_edges,
    }
}

#[test]
fn minimum_accepts_a_first_low_power_or_a_third_mid_power_estimate() {
    let mut policy = PhyRxDcMinimumPolicyState::new(MINIMUM_REQUEST.previous);
    let PhyRxDcMinimumDecision::Complete(outcome) =
        policy.accept(MINIMUM_REQUEST, minimum_outcome(0, 35, 0))
    else {
        panic!("low power must complete")
    };
    assert_eq!(outcome.attempts, 1);
    assert_eq!(outcome.estimate.power, LeastPower::Of(WholeDb::new(35)));
    let mut policy = PhyRxDcMinimumPolicyState::new(MINIMUM_REQUEST.previous);
    assert!(matches!(
        policy.accept(MINIMUM_REQUEST, minimum_outcome(0, 40, 0)),
        PhyRxDcMinimumDecision::Continue
    ));
    assert!(matches!(
        policy.accept(MINIMUM_REQUEST, minimum_outcome(1, 42, 0)),
        PhyRxDcMinimumDecision::Continue
    ));
    let PhyRxDcMinimumDecision::Complete(outcome) =
        policy.accept(MINIMUM_REQUEST, minimum_outcome(2, 41, 0))
    else {
        panic!("third mid power must complete")
    };
    assert_eq!(outcome.attempts, 3);
    assert_eq!(outcome.estimate.power, LeastPower::Of(WholeDb::new(40)));
}
#[test]
fn rejected_searches_preserve_the_previous_slot_and_exhaust_after_eight() {
    let previous = PhyRxDcLeast {
        i: DcOffset::new(17),
        q: DcOffset::new(-9),
        power: LeastPower::Of(WholeDb::new(3)),
    };
    let request = PhyRxDcMinimumRequest {
        previous,
        ..MINIMUM_REQUEST
    };
    let mut policy = PhyRxDcMinimumPolicyState::new(previous);
    for attempt in 0..RX_DC_MINIMUM_MAX_ATTEMPTS {
        let result = policy.accept(request, minimum_outcome(attempt, 1, 1));
        if attempt + 1 < RX_DC_MINIMUM_MAX_ATTEMPTS {
            assert!(matches!(result, PhyRxDcMinimumDecision::Continue));
        } else {
            let PhyRxDcMinimumDecision::Complete(outcome) = result else {
                panic!("finite search must complete")
            };
            assert_eq!(outcome.attempts, 8);
            assert_eq!(outcome.readiness_activity_edges, 8);
            assert_eq!(
                outcome.estimate,
                PhyRxDcLeast {
                    i: DcOffset::new(17),
                    q: DcOffset::new(-9),
                    power: LeastPower::NoneQuiet
                }
            );
        }
    }
}
#[test]
fn a_clean_attempt_after_activity_is_admitted_and_saturation_can_admit_activity() {
    let mut policy = PhyRxDcMinimumPolicyState::new(MINIMUM_REQUEST.previous);
    assert!(matches!(
        policy.accept(MINIMUM_REQUEST, minimum_outcome(0, 20, 1)),
        PhyRxDcMinimumDecision::Continue
    ));
    let PhyRxDcMinimumDecision::Complete(outcome) =
        policy.accept(MINIMUM_REQUEST, minimum_outcome(1, 35, 0))
    else {
        panic!("clean sample must be admitted")
    };
    assert_eq!(outcome.attempts, 2);
    assert_eq!(
        outcome.estimate,
        PhyRxDcLeast {
            i: DcOffset::new(1),
            q: DcOffset::new(-1),
            power: LeastPower::Of(WholeDb::new(35))
        }
    );
    assert_eq!(outcome.readiness_activity_edges, 1);
    let request = PhyRxDcMinimumRequest {
        rx_saturation: crate::rx::saturation::RxSaturation::Detected,
        ..MINIMUM_REQUEST
    };
    let mut policy = PhyRxDcMinimumPolicyState::new(request.previous);
    assert!(matches!(
        policy.accept(request, minimum_outcome(0, 20, 1)),
        PhyRxDcMinimumDecision::Complete(_)
    ));
}

/// The search's code is the vendor's halfword: a step takes it out of the field, and the command it
/// makes has the bits above the value on the path. The gain's calibration holds its code to the
/// field by the same step.
#[test]
fn a_searched_code_leaves_the_field_and_a_calibrated_one_stops_at_its_edge() {
    let first = SearchedReceiveDcPair::UNSET.i;
    for (step, halfword, held) in [
        (255, 1, 1),
        (257, 0xffff, 0),
        (-255, 0x1ff, 0x1ff),
        (-256, 0x200, 0x1ff),
        (8_386, (0x100_i32 - 8_386) as u16, 0),
        (-8_386, 0x100 + 8_386, 0x1ff),
    ] {
        let step = CodeStep::new(step);
        assert_eq!(
            first.less(step).force(Selector::DcoA),
            ForceTest::new(PbusPoint::new(Selector::DcoA, PbusPath::First), halfword),
            "{step:?}"
        );
        assert_eq!(ReceiveDcPair::MIDDLE.i.less(step).get(), held, "{step:?}");
    }
}
