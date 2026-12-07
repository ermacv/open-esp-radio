use core::{
    future::{Future, ready},
    task::{Context, Poll, Waker},
};

use super::{
    PhyCalibrationTrackingPort, PhyParamTrackingPort, PhyRegisterPort, PhyRegisterRunError,
    run_phy_calibration_tracking, run_phy_param_tracking, run_phy_register,
};
use crate::calibration::registration::{
    PhyRegisterAction, PhyRegisterCompletion, PhyRegisterExternalBinding,
    PhyRegisterMmioCompletion, PhyRegisterTransition,
};

fn run_ready<F: Future>(future: F) -> F::Output {
    let mut context = Context::from_waker(Waker::noop());
    let mut future = std::pin::pin!(future);
    match future.as_mut().poll(&mut context) {
        Poll::Ready(output) => output,
        Poll::Pending => panic!("test port unexpectedly waited"),
    }
}

struct StopAfterFirstMmio {
    calls: u8,
}

impl PhyRegisterPort for StopAfterFirstMmio {
    type Error = u8;

    fn rx_gain<'a>(
        &mut self,
        _parameters: crate::rx::gain::PhyRxGainInitParameters,
        _tables: &'a mut crate::rx::gain_calibration::PhyRxGainTables,
        _record: &mut crate::record::PhyRecord,
    ) -> Result<crate::rx::gain::RxGainWritten<'a>, crate::fault::PhyFault> {
        // The run stops at its first MMIO edge, before the RX gain.
        Err(crate::fault::PhyFault::Pbus)
    }

    fn tx_chain(
        &mut self,
        _results: &mut crate::tx::chain::TxResults,
        _record: &mut crate::record::PhyRecord,
    ) -> Result<
        Result<crate::tx::chain::TxChainDone, crate::calibration::baseband::PhyBbInitFailure>,
        Self::Error,
    > {
        // The run stops at its first MMIO edge, before the chain.
        Err(0xfe)
    }

    fn complete<'a>(
        &'a mut self,
        binding: PhyRegisterExternalBinding,
        _record: &'a mut crate::record::PhyRecord,
    ) -> impl Future<Output = Result<PhyRegisterCompletion, Self::Error>> + 'a {
        self.calls += 1;
        if self.calls != 1 {
            return ready(Err(self.calls));
        }
        let PhyRegisterExternalBinding::Mmio(binding) = binding else {
            return ready(Err(0xff));
        };
        ready(Ok(PhyRegisterCompletion::Mmio(PhyRegisterMmioCompletion {
            action: binding.action(),
        })))
    }
}

#[test]
fn executor_awaits_only_lowered_identity_bound_operations() {
    let mut transition = PhyRegisterTransition::production();
    let mut state = crate::state::PhyState::new(crate::state::PhyConfig::production());
    let mut port = StopAfterFirstMmio { calls: 0 };

    assert_eq!(
        run_ready(run_phy_register(&mut transition, &mut state, &mut port)),
        Err(PhyRegisterRunError::Port(2))
    );
    assert_eq!(port.calls, 2);
    assert!(matches!(
        transition.step_local(&mut state),
        Ok(
            crate::calibration::registration::PhyRegisterLocalStep::External(
                PhyRegisterAction::ForceTxRx(crate::analog::pbus::ForceTxRx::Hold)
            )
        )
    ));
}

struct RestoreOnlyCalibrationPort {
    calls: u8,
}

impl PhyCalibrationTrackingPort for RestoreOnlyCalibrationPort {
    type Error = ();

    fn complete<'port, 'state>(
        &'port mut self,
        transition: &'port mut crate::tracking::parameters::PhyParamTrackingCalibrationTransition<
            'state,
        >,
    ) -> impl Future<
        Output = Result<
            crate::tracking::calibration::PhyCalibrationTrackingCompletion,
            Self::Error,
        >,
    > + 'port {
        self.calls += 1;
        ready(match transition.action() {
                crate::tracking::calibration::PhyCalibrationTrackingAction::RestoreTxGainCompensation => {
                    Ok(crate::tracking::calibration::PhyCalibrationTrackingCompletion::TxGainCompensationRestored)
                }
                _ => Err(()),
            })
    }
}

#[test]
fn skipped_calibration_executor_never_calls_the_hardware_port() {
    let policy = crate::tracking::parameters::PhyParamTrackingPolicy {
        tracking_inhibited: false,
        rfpll_cap_tracking_enabled: false,
        rfpll_cap_tracking_threshold: None,
        calibration_tracking_threshold: None,
        diagnostics: crate::tracking::parameters::PhyTrackingDiagnostics::Enabled,
        calibration_tracking_enabled: true,
    };
    let mut outer = crate::tracking::parameters::PhyParamTrackingTransition::new(policy);
    outer
        .advance(crate::tracking::parameters::PhyParamTrackingCompletion::EnteredCritical)
        .unwrap();
    outer
        .advance(
            crate::tracking::parameters::PhyParamTrackingCompletion::WifiI2cTracked {
                band_changed: false,
            },
        )
        .unwrap();
    outer
        .advance(
            crate::tracking::parameters::PhyParamTrackingCompletion::WifiTxPowerTracked {
                enabled: true,
                gain_updated: false,
            },
        )
        .unwrap();

    let mut state = crate::PhyState::new(crate::PhyConfig::production());
    let mut child = outer.begin_calibration_tracking(&mut state).unwrap();
    let mut port = RestoreOnlyCalibrationPort { calls: 0 };
    assert_eq!(
        run_ready(run_phy_calibration_tracking(&mut child, &mut port)),
        Ok(())
    );
    assert_eq!(port.calls, 0);
    assert!(matches!(
        child.action(),
        crate::tracking::calibration::PhyCalibrationTrackingAction::Complete(_)
    ));
    let completion = child.commit().unwrap();
    outer.advance(completion).unwrap();
    assert_eq!(
        outer.action(),
        crate::tracking::parameters::PhyParamTrackingAction::TemperatureRead
    );
}

struct CriticalOnlyTrackingPort {
    calls: u8,
}

impl PhyParamTrackingPort for CriticalOnlyTrackingPort {
    type Error = ();

    fn complete<'port>(
        &'port mut self,
        pending: &'port mut crate::tracking::parameters::PhyParamTrackingTransition,
        _state: &'port mut crate::PhyState,
    ) -> impl Future<
        Output = Result<crate::tracking::parameters::PhyParamTrackingCompletion, Self::Error>,
    > + 'port {
        self.calls += 1;
        ready(match pending.action() {
            crate::tracking::parameters::PhyParamTrackingAction::EnterCritical => {
                Ok(crate::tracking::parameters::PhyParamTrackingCompletion::EnteredCritical)
            }
            crate::tracking::parameters::PhyParamTrackingAction::ExitCritical => {
                Ok(crate::tracking::parameters::PhyParamTrackingCompletion::ExitedCritical)
            }
            _ => Err(()),
        })
    }
}

#[test]
fn outer_executor_runs_only_the_critical_section_of_an_inhibited_pass() {
    let policy = crate::tracking::parameters::PhyParamTrackingPolicy {
        tracking_inhibited: true,
        rfpll_cap_tracking_enabled: true,
        rfpll_cap_tracking_threshold: None,
        calibration_tracking_threshold: None,
        diagnostics: crate::tracking::parameters::PhyTrackingDiagnostics::Enabled,
        calibration_tracking_enabled: true,
    };
    let mut pending = crate::tracking::parameters::PhyParamTrackingTransition::new(policy);
    let mut state = crate::PhyState::new(crate::PhyConfig::production());
    let mut port = CriticalOnlyTrackingPort { calls: 0 };
    let outcome = run_ready(run_phy_param_tracking(&mut pending, &mut state, &mut port)).unwrap();
    assert!(outcome.tracking_inhibited);
    assert_eq!(port.calls, 2);
}

struct FailingTrackingPort;

struct WaitingTrackingPort;

impl PhyParamTrackingPort for WaitingTrackingPort {
    type Error = ();

    async fn complete<'port>(
        &'port mut self,
        pending: &'port mut crate::tracking::parameters::PhyParamTrackingTransition,
        _state: &'port mut crate::PhyState,
    ) -> Result<crate::tracking::parameters::PhyParamTrackingCompletion, Self::Error> {
        use crate::tracking::parameters::{PhyParamTrackingAction, PhyParamTrackingCompletion};
        if pending.action() == PhyParamTrackingAction::EnterCritical {
            Ok(PhyParamTrackingCompletion::EnteredCritical)
        } else {
            core::future::pending().await
        }
    }
}

#[test]
fn cancelling_tracking_while_waiting_leaves_the_pass_unfinished() {
    let policy = crate::tracking::parameters::PhyParamTrackingPolicy {
        tracking_inhibited: false,
        rfpll_cap_tracking_enabled: false,
        rfpll_cap_tracking_threshold: None,
        calibration_tracking_threshold: None,
        diagnostics: crate::tracking::parameters::PhyTrackingDiagnostics::Enabled,
        calibration_tracking_enabled: true,
    };
    let mut pending = crate::tracking::parameters::PhyParamTrackingTransition::new(policy);
    let mut state = crate::PhyState::new(crate::PhyConfig::production());
    let mut port = WaitingTrackingPort;
    {
        let mut future =
            std::pin::pin!(run_phy_param_tracking(&mut pending, &mut state, &mut port,));
        let mut context = Context::from_waker(Waker::noop());
        assert!(future.as_mut().poll(&mut context).is_pending());
        // Dropping the suspended executor must not manufacture completion.
    }
    assert!(matches!(
        pending.action(),
        crate::tracking::parameters::PhyParamTrackingAction::WifiI2cTrack
    ));
}

impl PhyParamTrackingPort for FailingTrackingPort {
    type Error = u8;

    fn complete<'port>(
        &'port mut self,
        _pending: &'port mut crate::tracking::parameters::PhyParamTrackingTransition,
        _state: &'port mut crate::PhyState,
    ) -> impl Future<
        Output = Result<crate::tracking::parameters::PhyParamTrackingCompletion, Self::Error>,
    > + 'port {
        ready(Err(9))
    }
}

#[test]
fn outer_executor_error_leaves_the_pass_where_it_failed() {
    let policy = crate::tracking::parameters::PhyParamTrackingPolicy {
        tracking_inhibited: false,
        rfpll_cap_tracking_enabled: false,
        rfpll_cap_tracking_threshold: None,
        calibration_tracking_threshold: None,
        diagnostics: crate::tracking::parameters::PhyTrackingDiagnostics::Enabled,
        calibration_tracking_enabled: true,
    };
    let mut pending = crate::tracking::parameters::PhyParamTrackingTransition::new(policy);
    let mut state = crate::PhyState::new(crate::PhyConfig::production());
    assert_eq!(
        run_ready(run_phy_param_tracking(
            &mut pending,
            &mut state,
            &mut FailingTrackingPort,
        )),
        Err(super::PhyParamTrackingRunError::Port(9))
    );
    assert_eq!(
        pending.action(),
        crate::tracking::parameters::PhyParamTrackingAction::EnterCritical
    );
}
