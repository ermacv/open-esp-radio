use super::super::{PhyDcIqEstimate, PhyRxDcoRequest};
use super::*;
use crate::calibration::estimator::{
    PhyDcIqAccumulatorSnapshot, PhyDcIqAction, PhyDcIqCompletion, PhyDcIqReadinessSnapshot,
};

fn complete_dc_iq_action(action: PhyDcIqAction, estimate: PhyDcIqEstimate) -> PhyDcIqCompletion {
    match action {
        PhyDcIqAction::Configure(request) => PhyDcIqCompletion::Configured(request),
        PhyDcIqAction::SetEnable { request, enable } => {
            PhyDcIqCompletion::EnableSet { request, enable }
        }
        PhyDcIqAction::DelayMicros {
            request,
            phase,
            micros,
        } => PhyDcIqCompletion::DelayElapsed {
            request,
            phase,
            micros,
        },
        PhyDcIqAction::AwaitReadinessEdge { request, .. } => PhyDcIqCompletion::ReadinessObserved {
            request,
            snapshot: PhyDcIqReadinessSnapshot {
                ready: true,
                activity: false,
            },
        },
        PhyDcIqAction::ReadAccumulators(request) => {
            let divisor = i32::from(request.control) + 1;
            PhyDcIqCompletion::AccumulatorsRead {
                request,
                snapshot: PhyDcIqAccumulatorSnapshot {
                    i: estimate.i.wrapping_mul(divisor).wrapping_shl(6),
                    q: estimate.q.wrapping_mul(divisor).wrapping_shl(6),
                    power: 0,
                },
            }
        }
        action => panic!("unexpected terminal DC/IQ action: {action:?}"),
    }
}

fn complete_until_measurement(transition: &mut PhyRxDcoTransition) {
    transition
        .advance(PhyRxDcoCompletion::RxDcoControlRestorePrepared)
        .unwrap();
    transition
        .advance(PhyRxDcoCompletion::PbusRead {
            point: crate::analog::pbus::BB_SECOND,
            value: 0,
        })
        .unwrap();
    loop {
        match transition.action() {
            PhyRxDcoAction::ForcePbus(transaction) => transition
                .advance(PhyRxDcoCompletion::PbusForceCompleted(transaction))
                .unwrap(),
            PhyRxDcoAction::DelayMicros { iteration, micros } => transition
                .advance(PhyRxDcoCompletion::DelayElapsed { iteration, micros })
                .unwrap(),
            PhyRxDcoAction::DcIq(_) => return,
            action => panic!("unexpected RX-DCO setup action: {action:?}"),
        }
    }
}

fn complete_one_measurement(transition: &mut PhyRxDcoTransition, estimate: PhyDcIqEstimate) {
    loop {
        let PhyRxDcoAction::DcIq(action) = transition.action() else {
            return;
        };
        transition
            .advance(PhyRxDcoCompletion::DcIq(complete_dc_iq_action(
                action, estimate,
            )))
            .unwrap();
    }
}

fn advance_to_next_measurement(transition: &mut PhyRxDcoTransition) {
    loop {
        match transition.action() {
            PhyRxDcoAction::ForcePbus(transaction) => transition
                .advance(PhyRxDcoCompletion::PbusForceCompleted(transaction))
                .unwrap(),
            PhyRxDcoAction::DelayMicros { iteration, micros } => transition
                .advance(PhyRxDcoCompletion::DelayElapsed { iteration, micros })
                .unwrap(),
            PhyRxDcoAction::DcIq(_) => return,
            action => panic!("unexpected RX-DCO loop action: {action:?}"),
        }
    }
}

#[test]
fn early_success_restores_control_field_before_completion() {
    let mut transition = PhyRxDcoTransition::new(PhyRxDcoRequest::XTAL_DUTY);
    complete_until_measurement(&mut transition);
    complete_one_measurement(
        &mut transition,
        PhyDcIqEstimate {
            i: 2,
            q: -2,
            power: 0,
        },
    );

    let PhyRxDcoAction::RestoreRxDcoControl = transition.action() else {
        panic!("RX-DCO control restoration was not requested");
    };
    transition
        .advance(PhyRxDcoCompletion::RxDcoControlRestored)
        .unwrap();

    let PhyRxDcoAction::Complete(outcome) = transition.action() else {
        panic!("RX-DCO did not complete");
    };
    assert!(outcome.converged);
    assert_eq!(outcome.iterations, 1);
    assert_eq!(outcome.configuration, [0x0100_0100; 2]);
}

#[test]
fn non_converging_measurement_stops_after_twelve_iterations() {
    let mut transition = PhyRxDcoTransition::new(PhyRxDcoRequest::XTAL_DUTY);
    complete_until_measurement(&mut transition);
    for iteration in 0..MAX_ITERATIONS {
        complete_one_measurement(
            &mut transition,
            PhyDcIqEstimate {
                i: 100,
                q: -100,
                power: 0,
            },
        );
        if iteration + 1 != MAX_ITERATIONS {
            advance_to_next_measurement(&mut transition);
        }
    }
    let PhyRxDcoAction::RestoreRxDcoControl = transition.action() else {
        panic!("bounded RX-DCO loop did not request restoration");
    };
    transition
        .advance(PhyRxDcoCompletion::RxDcoControlRestored)
        .unwrap();
    let PhyRxDcoAction::Complete(outcome) = transition.action() else {
        panic!("bounded RX-DCO loop did not complete");
    };
    assert_eq!(outcome.iterations, MAX_ITERATIONS);
    assert!(!outcome.converged);
}

#[test]
fn pbus_timeout_restores_control_field_before_typed_failure() {
    let mut transition = PhyRxDcoTransition::new(PhyRxDcoRequest::XTAL_DUTY);
    transition
        .advance(PhyRxDcoCompletion::RxDcoControlRestorePrepared)
        .unwrap();
    transition
        .advance(PhyRxDcoCompletion::PbusRead {
            point: crate::analog::pbus::BB_SECOND,
            value: 0,
        })
        .unwrap();
    let PhyRxDcoAction::ForcePbus(transaction) = transition.action() else {
        panic!("setup PBus command was not requested");
    };
    transition
        .advance(PhyRxDcoCompletion::PbusForceTimedOut(transaction))
        .unwrap();
    assert!(matches!(
        transition.action(),
        PhyRxDcoAction::RestoreRxDcoControl
    ));
    transition
        .advance(PhyRxDcoCompletion::RxDcoControlRestored)
        .unwrap();
    assert_eq!(
        transition.action(),
        PhyRxDcoAction::Failed(PhyRxDcoFailure::PbusForceTimedOut(transaction))
    );
}
