//! Today's signal-power machine, kept for the comparison with
//! [`super::signal_power`] on the journal.

use super::{PhySignalPowerAccumulatorSnapshot, power, signal_power_estimator_control};
use crate::calibration::estimator::PhyDcIqEnable;
use crate::calibration::estimator::{PhyDcIqDelayPhase, PhyDcIqReadinessSnapshot};
use oer_chips_esp32s31_hal::types::PhyClockPair;
use oer_chips_esp32s31_hal::types::{PhyEstimatorMeasurement, PhyEstimatorStart};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhySignalPowerRequest {
    /// Parent-owned identity; ROM receives only `shift`.
    pub measurement: u16,
    pub shift: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhySignalPowerOutcome {
    pub request: PhySignalPowerRequest,
    pub value: i64,
    /// Rust-owned replacement for `phy_param_rom + 0x1ac`.
    pub readiness_activity_edges: u16,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhySignalPowerFailure {
    ReadinessTimedOut {
        request: PhySignalPowerRequest,
        readiness_activity_edges: u16,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhySignalPowerClock {
    Tx,
    Rx,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhySignalPowerAction {
    ConfigureClock {
        request: PhySignalPowerRequest,
        clock: PhySignalPowerClock,
        state: PhyClockPair,
    },
    SetEstimatorEnable {
        request: PhySignalPowerRequest,
        enable: PhyDcIqEnable,
    },
    DelayMicros {
        request: PhySignalPowerRequest,
        phase: PhyDcIqDelayPhase,
        micros: u32,
    },
    ConfigureEstimator {
        request: PhySignalPowerRequest,
        control: u16,
    },
    AwaitReadinessEdge {
        request: PhySignalPowerRequest,
        readiness_activity_edges: u16,
        readiness_samples: u16,
    },
    ReadAccumulators(PhySignalPowerRequest),
    Complete(PhySignalPowerOutcome),
    Failed(PhySignalPowerFailure),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhySignalPowerCompletion {
    ClockConfigured {
        request: PhySignalPowerRequest,
        clock: PhySignalPowerClock,
        state: PhyClockPair,
    },
    EstimatorEnableSet {
        request: PhySignalPowerRequest,
        enable: PhyDcIqEnable,
    },
    DelayElapsed {
        request: PhySignalPowerRequest,
        phase: PhyDcIqDelayPhase,
        micros: u32,
    },
    EstimatorConfigured {
        request: PhySignalPowerRequest,
        control: u16,
    },
    ReadinessObserved {
        request: PhySignalPowerRequest,
        snapshot: PhyDcIqReadinessSnapshot,
    },
    ReadinessTimedOut(PhySignalPowerRequest),
    AccumulatorsRead {
        request: PhySignalPowerRequest,
        snapshot: PhySignalPowerAccumulatorSnapshot,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhySignalPowerTransitionError {
    WrongCompletion,
    AlreadyComplete,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PhySignalPowerStep {
    EnableTxClock,
    EnableRxClock,
    DisablePreviousMeasurement,
    PreviousStopDelay,
    DisablePreviousStart,
    ConfigureEstimator,
    EnableStart,
    StartDelay,
    EnableMeasurement,
    AwaitReadiness,
    ReadAccumulators,
    DisableFailedMeasurement(PhySignalPowerFailure),
    FailedStopDelay(PhySignalPowerFailure),
    DisableFailedStart(PhySignalPowerFailure),
    Complete(PhySignalPowerOutcome),
    Failed(PhySignalPowerFailure),
}

/// Exact stateless arithmetic suffix of rev0 ROM `phy_get_rx_sig_pwr`.
pub fn calculate_signal_power(
    request: PhySignalPowerRequest,
    snapshot: PhySignalPowerAccumulatorSnapshot,
) -> i64 {
    power(request.shift, snapshot)
}

/// Heap-free, caller-driven replacement for `phy_get_rx_sig_pwr`.
///
/// Success intentionally leaves the estimator enabled, matching the complete
/// ROM body. The next measurement begins with the ROM-equivalent disable
/// tail. A typed timeout performs that same disable tail before failing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhySignalPowerTransition {
    request: PhySignalPowerRequest,
    readiness_activity_edges: u16,
    readiness_samples: u16,
    step: PhySignalPowerStep,
}

impl PhySignalPowerTransition {
    pub const fn new(request: PhySignalPowerRequest) -> Self {
        Self {
            request,
            readiness_activity_edges: 0,
            readiness_samples: 0,
            step: PhySignalPowerStep::EnableTxClock,
        }
    }

    pub const fn action(self) -> PhySignalPowerAction {
        match self.step {
            PhySignalPowerStep::EnableTxClock => PhySignalPowerAction::ConfigureClock {
                request: self.request,
                clock: PhySignalPowerClock::Tx,
                state: PhyClockPair::Enabled,
            },
            PhySignalPowerStep::EnableRxClock => PhySignalPowerAction::ConfigureClock {
                request: self.request,
                clock: PhySignalPowerClock::Rx,
                state: PhyClockPair::Enabled,
            },
            PhySignalPowerStep::DisablePreviousMeasurement
            | PhySignalPowerStep::DisableFailedMeasurement(_) => {
                PhySignalPowerAction::SetEstimatorEnable {
                    request: self.request,
                    enable: PhyDcIqEnable::Measurement(PhyEstimatorMeasurement::Disabled),
                }
            }
            PhySignalPowerStep::PreviousStopDelay | PhySignalPowerStep::FailedStopDelay(_) => {
                PhySignalPowerAction::DelayMicros {
                    request: self.request,
                    phase: PhyDcIqDelayPhase::Stop,
                    micros: 1,
                }
            }
            PhySignalPowerStep::DisablePreviousStart
            | PhySignalPowerStep::DisableFailedStart(_) => {
                PhySignalPowerAction::SetEstimatorEnable {
                    request: self.request,
                    enable: PhyDcIqEnable::Start(PhyEstimatorStart::Disabled),
                }
            }
            PhySignalPowerStep::ConfigureEstimator => PhySignalPowerAction::ConfigureEstimator {
                request: self.request,
                control: signal_power_estimator_control(self.request.shift),
            },
            PhySignalPowerStep::EnableStart => PhySignalPowerAction::SetEstimatorEnable {
                request: self.request,
                enable: PhyDcIqEnable::Start(PhyEstimatorStart::Enabled),
            },
            PhySignalPowerStep::StartDelay => PhySignalPowerAction::DelayMicros {
                request: self.request,
                phase: PhyDcIqDelayPhase::Start,
                micros: 1,
            },
            PhySignalPowerStep::EnableMeasurement => PhySignalPowerAction::SetEstimatorEnable {
                request: self.request,
                enable: PhyDcIqEnable::Measurement(PhyEstimatorMeasurement::Enabled),
            },
            PhySignalPowerStep::AwaitReadiness => PhySignalPowerAction::AwaitReadinessEdge {
                request: self.request,
                readiness_activity_edges: self.readiness_activity_edges,
                readiness_samples: self.readiness_samples,
            },
            PhySignalPowerStep::ReadAccumulators => {
                PhySignalPowerAction::ReadAccumulators(self.request)
            }
            PhySignalPowerStep::Complete(outcome) => PhySignalPowerAction::Complete(outcome),
            PhySignalPowerStep::Failed(failure) => PhySignalPowerAction::Failed(failure),
        }
    }

    pub fn advance(
        &mut self,
        completion: PhySignalPowerCompletion,
    ) -> Result<(), PhySignalPowerTransitionError> {
        self.step = match (self.step, completion) {
            (
                PhySignalPowerStep::EnableTxClock,
                PhySignalPowerCompletion::ClockConfigured {
                    request,
                    clock: PhySignalPowerClock::Tx,
                    state: PhyClockPair::Enabled,
                },
            ) if request == self.request => PhySignalPowerStep::EnableRxClock,
            (
                PhySignalPowerStep::EnableRxClock,
                PhySignalPowerCompletion::ClockConfigured {
                    request,
                    clock: PhySignalPowerClock::Rx,
                    state: PhyClockPair::Enabled,
                },
            ) if request == self.request => PhySignalPowerStep::DisablePreviousMeasurement,
            (
                PhySignalPowerStep::DisablePreviousMeasurement,
                PhySignalPowerCompletion::EstimatorEnableSet {
                    request,
                    enable: PhyDcIqEnable::Measurement(PhyEstimatorMeasurement::Disabled),
                },
            ) if request == self.request => PhySignalPowerStep::PreviousStopDelay,
            (
                PhySignalPowerStep::PreviousStopDelay,
                PhySignalPowerCompletion::DelayElapsed {
                    request,
                    phase: PhyDcIqDelayPhase::Stop,
                    micros: 1,
                },
            ) if request == self.request => PhySignalPowerStep::DisablePreviousStart,
            (
                PhySignalPowerStep::DisablePreviousStart,
                PhySignalPowerCompletion::EstimatorEnableSet {
                    request,
                    enable: PhyDcIqEnable::Start(PhyEstimatorStart::Disabled),
                },
            ) if request == self.request => PhySignalPowerStep::ConfigureEstimator,
            (
                PhySignalPowerStep::ConfigureEstimator,
                PhySignalPowerCompletion::EstimatorConfigured { request, control },
            ) if request == self.request
                && control == signal_power_estimator_control(self.request.shift) =>
            {
                PhySignalPowerStep::EnableStart
            }
            (
                PhySignalPowerStep::EnableStart,
                PhySignalPowerCompletion::EstimatorEnableSet {
                    request,
                    enable: PhyDcIqEnable::Start(PhyEstimatorStart::Enabled),
                },
            ) if request == self.request => PhySignalPowerStep::StartDelay,
            (
                PhySignalPowerStep::StartDelay,
                PhySignalPowerCompletion::DelayElapsed {
                    request,
                    phase: PhyDcIqDelayPhase::Start,
                    micros: 1,
                },
            ) if request == self.request => PhySignalPowerStep::EnableMeasurement,
            (
                PhySignalPowerStep::EnableMeasurement,
                PhySignalPowerCompletion::EstimatorEnableSet {
                    request,
                    enable: PhyDcIqEnable::Measurement(PhyEstimatorMeasurement::Enabled),
                },
            ) if request == self.request => PhySignalPowerStep::AwaitReadiness,
            (
                PhySignalPowerStep::AwaitReadiness,
                PhySignalPowerCompletion::ReadinessObserved {
                    request,
                    snapshot: PhyDcIqReadinessSnapshot { ready: true, .. },
                },
            ) if request == self.request => {
                self.readiness_samples = self.readiness_samples.saturating_add(1);
                PhySignalPowerStep::ReadAccumulators
            }
            (
                PhySignalPowerStep::AwaitReadiness,
                PhySignalPowerCompletion::ReadinessObserved {
                    request,
                    snapshot:
                        PhyDcIqReadinessSnapshot {
                            ready: false,
                            activity,
                        },
                },
            ) if request == self.request => {
                self.readiness_samples = self.readiness_samples.saturating_add(1);
                if activity {
                    self.readiness_activity_edges = self.readiness_activity_edges.wrapping_add(1);
                }
                PhySignalPowerStep::AwaitReadiness
            }
            (
                PhySignalPowerStep::AwaitReadiness,
                PhySignalPowerCompletion::ReadinessTimedOut(request),
            ) if request == self.request => PhySignalPowerStep::DisableFailedMeasurement(
                PhySignalPowerFailure::ReadinessTimedOut {
                    request,
                    readiness_activity_edges: self.readiness_activity_edges,
                },
            ),
            (
                PhySignalPowerStep::ReadAccumulators,
                PhySignalPowerCompletion::AccumulatorsRead { request, snapshot },
            ) if request == self.request => PhySignalPowerStep::Complete(PhySignalPowerOutcome {
                request,
                value: calculate_signal_power(request, snapshot),
                readiness_activity_edges: self.readiness_activity_edges,
            }),
            (
                PhySignalPowerStep::DisableFailedMeasurement(failure),
                PhySignalPowerCompletion::EstimatorEnableSet {
                    request,
                    enable: PhyDcIqEnable::Measurement(PhyEstimatorMeasurement::Disabled),
                },
            ) if request == self.request => PhySignalPowerStep::FailedStopDelay(failure),
            (
                PhySignalPowerStep::FailedStopDelay(failure),
                PhySignalPowerCompletion::DelayElapsed {
                    request,
                    phase: PhyDcIqDelayPhase::Stop,
                    micros: 1,
                },
            ) if request == self.request => PhySignalPowerStep::DisableFailedStart(failure),
            (
                PhySignalPowerStep::DisableFailedStart(failure),
                PhySignalPowerCompletion::EstimatorEnableSet {
                    request,
                    enable: PhyDcIqEnable::Start(PhyEstimatorStart::Disabled),
                },
            ) if request == self.request => PhySignalPowerStep::Failed(failure),
            (PhySignalPowerStep::Complete(_), _) | (PhySignalPowerStep::Failed(_), _) => {
                return Err(PhySignalPowerTransitionError::AlreadyComplete);
            }
            _ => return Err(PhySignalPowerTransitionError::WrongCompletion),
        };
        Ok(())
    }
}

#[cfg(test)]
mod tests;
