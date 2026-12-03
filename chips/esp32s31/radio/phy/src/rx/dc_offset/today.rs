//! Today's RX DC offset machine, kept beside the procedure that replaces
//! it until the journal comparisons have held them equal.

use super::{
    MAX_ITERATIONS, PhyDcIqEstimate, PhyRxDcoOutcome, PhyRxDcoRequest, initial_i, initial_q,
    output_configuration, rx_dco_compensation_step, setup_transaction, threshold,
};
use crate::analog::pbus::{ForceTest, PbusPath, PbusPoint, Selector};
use crate::calibration::estimator::{
    PhyDcIqAction, PhyDcIqCompletion, PhyDcIqEstimateRequest, PhyDcIqEstimateTransition,
    PhyDcIqFailure,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyRxDcoFailure {
    PbusForceTimedOut(ForceTest),
    DcIq(PhyDcIqFailure),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyRxDcoAction {
    PrepareRxDcoControlRestore,
    ReadPbus(crate::analog::pbus::PbusPoint),
    ForcePbus(ForceTest),
    DelayMicros { iteration: u8, micros: u32 },
    DcIq(PhyDcIqAction),
    RestoreRxDcoControl,
    Complete(PhyRxDcoOutcome),
    Failed(PhyRxDcoFailure),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyRxDcoCompletion {
    RxDcoControlRestorePrepared,
    PbusRead {
        point: crate::analog::pbus::PbusPoint,
        value: u32,
    },
    PbusForceCompleted(ForceTest),
    PbusForceTimedOut(ForceTest),
    DelayElapsed {
        iteration: u8,
        micros: u32,
    },
    DcIq(PhyDcIqCompletion),
    RxDcoControlRestored,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyRxDcoTransitionError {
    WrongCompletion,
    AlreadyComplete,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PhyRxDcoStep {
    PrepareControlRestore,
    ReadPbus,
    SetupPbus {
        index: u8,
    },
    ForceI,
    ForceQ,
    Delay,
    Measure {
        transition: PhyDcIqEstimateTransition,
    },
    RestoreSuccess {
        outcome: PhyRxDcoOutcome,
    },
    RestoreFailure {
        failure: PhyRxDcoFailure,
    },
    Complete(PhyRxDcoOutcome),
    Failed(PhyRxDcoFailure),
}

/// Caller-driven, heap-free translation of the reachable RX-DCO loop.
///
/// It has no future, waker, allocation, callback, internal delay, readiness
/// poll, or retry. Each PBus command, timer expiry, and IQ measurement is
/// accepted only through an identity-bound completion. Both success and
/// typed child failure restore the saved RX-DCO control field before becoming
/// terminal.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyRxDcoTransition {
    request: PhyRxDcoRequest,
    step: PhyRxDcoStep,
    population: u8,
    upper: u8,
    threshold: i32,
    current_i: i16,
    current_q: i16,
    previous: PhyDcIqEstimate,
    iteration: u8,
}

impl PhyRxDcoTransition {
    pub const fn new(request: PhyRxDcoRequest) -> Self {
        Self {
            request,
            step: PhyRxDcoStep::PrepareControlRestore,
            population: 0,
            upper: 0,
            threshold: 0,
            current_i: initial_i(request.configuration),
            current_q: initial_q(request.configuration),
            previous: PhyDcIqEstimate {
                i: 0,
                q: 0,
                power: 0,
            },
            iteration: 0,
        }
    }

    const fn estimate_request(self) -> PhyDcIqEstimateRequest {
        PhyDcIqEstimateRequest {
            iteration: self.iteration,
            chain: 1,
            control: self.request.control,
            mode: 0,
        }
    }

    pub const fn action(self) -> PhyRxDcoAction {
        match self.step {
            PhyRxDcoStep::PrepareControlRestore => PhyRxDcoAction::PrepareRxDcoControlRestore,
            PhyRxDcoStep::ReadPbus => PhyRxDcoAction::ReadPbus(crate::analog::pbus::BB_SECOND),
            PhyRxDcoStep::SetupPbus { index, .. } => PhyRxDcoAction::ForcePbus(setup_transaction(
                index,
                initial_i(self.request.configuration),
                initial_q(self.request.configuration),
            )),
            PhyRxDcoStep::ForceI => PhyRxDcoAction::ForcePbus(ForceTest::new(
                PbusPoint::new(Selector::DcoA, PbusPath::First),
                self.current_i as u16,
            )),
            PhyRxDcoStep::ForceQ => PhyRxDcoAction::ForcePbus(ForceTest::new(
                PbusPoint::new(Selector::DcoB, PbusPath::First),
                self.current_q as u16,
            )),
            PhyRxDcoStep::Delay => PhyRxDcoAction::DelayMicros {
                iteration: self.iteration,
                micros: self.request.delay_micros,
            },
            PhyRxDcoStep::Measure { transition } => PhyRxDcoAction::DcIq(transition.action()),
            PhyRxDcoStep::RestoreSuccess { .. } | PhyRxDcoStep::RestoreFailure { .. } => {
                PhyRxDcoAction::RestoreRxDcoControl
            }
            PhyRxDcoStep::Complete(outcome) => PhyRxDcoAction::Complete(outcome),
            PhyRxDcoStep::Failed(failure) => PhyRxDcoAction::Failed(failure),
        }
    }

    fn pbus_failure(&mut self, transaction: ForceTest) {
        self.step = PhyRxDcoStep::RestoreFailure {
            failure: PhyRxDcoFailure::PbusForceTimedOut(transaction),
        };
    }

    fn accept_estimate(&mut self, estimate: PhyDcIqEstimate) {
        let i_within = estimate.i.wrapping_abs() <= self.threshold;
        let q_within = estimate.q.wrapping_abs() <= self.threshold;
        let completed_iterations = self.iteration + 1;

        if i_within && q_within {
            self.step = PhyRxDcoStep::RestoreSuccess {
                outcome: PhyRxDcoOutcome {
                    configuration: output_configuration(
                        self.request.configuration,
                        self.current_i,
                        self.current_q,
                    ),
                    iterations: completed_iterations,
                    converged: true,
                    last_estimate: estimate,
                },
            };
            return;
        }

        let previous = if self.iteration == 0 {
            estimate
        } else {
            self.previous
        };
        if !i_within {
            let compensation =
                rx_dco_compensation_step(estimate.i, previous.i, self.population, self.upper);
            self.current_i = i32::from(self.current_i).wrapping_sub(compensation) as i16;
        }
        if !q_within {
            let compensation =
                rx_dco_compensation_step(estimate.q, previous.q, self.population, self.upper);
            self.current_q = i32::from(self.current_q).wrapping_sub(compensation) as i16;
        }
        self.previous = estimate;

        if completed_iterations == MAX_ITERATIONS {
            self.step = PhyRxDcoStep::RestoreSuccess {
                outcome: PhyRxDcoOutcome {
                    configuration: output_configuration(
                        self.request.configuration,
                        self.current_i,
                        self.current_q,
                    ),
                    iterations: completed_iterations,
                    converged: false,
                    last_estimate: estimate,
                },
            };
        } else {
            self.iteration = completed_iterations;
            self.step = PhyRxDcoStep::ForceI;
        }
    }

    pub fn advance(
        &mut self,
        completion: PhyRxDcoCompletion,
    ) -> Result<(), PhyRxDcoTransitionError> {
        match (self.step, completion) {
            (
                PhyRxDcoStep::PrepareControlRestore,
                PhyRxDcoCompletion::RxDcoControlRestorePrepared,
            ) => {
                self.step = PhyRxDcoStep::ReadPbus;
            }
            (
                PhyRxDcoStep::ReadPbus,
                PhyRxDcoCompletion::PbusRead {
                    point: crate::analog::pbus::BB_SECOND,
                    value,
                },
            ) => {
                let low = (value & 0x3f) as u8;
                self.population = low.count_ones() as u8;
                self.upper = ((value >> 6) & 0xff) as u8;
                self.threshold = threshold(self.population);
                self.step = PhyRxDcoStep::SetupPbus { index: 0 };
            }
            (
                PhyRxDcoStep::SetupPbus { index },
                PhyRxDcoCompletion::PbusForceCompleted(transaction),
            ) if transaction
                == setup_transaction(
                    index,
                    initial_i(self.request.configuration),
                    initial_q(self.request.configuration),
                ) =>
            {
                self.step = if index == 3 {
                    PhyRxDcoStep::ForceI
                } else {
                    PhyRxDcoStep::SetupPbus { index: index + 1 }
                };
            }
            (
                PhyRxDcoStep::SetupPbus { index },
                PhyRxDcoCompletion::PbusForceTimedOut(transaction),
            ) if transaction
                == setup_transaction(
                    index,
                    initial_i(self.request.configuration),
                    initial_q(self.request.configuration),
                ) =>
            {
                self.pbus_failure(transaction);
            }
            (PhyRxDcoStep::ForceI, PhyRxDcoCompletion::PbusForceCompleted(transaction))
                if transaction
                    == ForceTest::new(
                        PbusPoint::new(Selector::DcoA, PbusPath::First),
                        self.current_i as u16,
                    ) =>
            {
                self.step = PhyRxDcoStep::ForceQ;
            }
            (PhyRxDcoStep::ForceI, PhyRxDcoCompletion::PbusForceTimedOut(transaction))
                if transaction
                    == ForceTest::new(
                        PbusPoint::new(Selector::DcoA, PbusPath::First),
                        self.current_i as u16,
                    ) =>
            {
                self.pbus_failure(transaction);
            }
            (PhyRxDcoStep::ForceQ, PhyRxDcoCompletion::PbusForceCompleted(transaction))
                if transaction
                    == ForceTest::new(
                        PbusPoint::new(Selector::DcoB, PbusPath::First),
                        self.current_q as u16,
                    ) =>
            {
                self.step = PhyRxDcoStep::Delay;
            }
            (PhyRxDcoStep::ForceQ, PhyRxDcoCompletion::PbusForceTimedOut(transaction))
                if transaction
                    == ForceTest::new(
                        PbusPoint::new(Selector::DcoB, PbusPath::First),
                        self.current_q as u16,
                    ) =>
            {
                self.pbus_failure(transaction);
            }
            (PhyRxDcoStep::Delay, PhyRxDcoCompletion::DelayElapsed { iteration, micros })
                if iteration == self.iteration && micros == self.request.delay_micros =>
            {
                self.step = PhyRxDcoStep::Measure {
                    transition: PhyDcIqEstimateTransition::new(self.estimate_request()),
                };
            }
            (PhyRxDcoStep::Measure { mut transition }, PhyRxDcoCompletion::DcIq(completion)) => {
                transition
                    .advance(completion)
                    .map_err(|_| PhyRxDcoTransitionError::WrongCompletion)?;
                match transition.action() {
                    PhyDcIqAction::Complete(outcome) => {
                        self.accept_estimate(outcome.estimate);
                    }
                    PhyDcIqAction::Failed(failure) => {
                        self.step = PhyRxDcoStep::RestoreFailure {
                            failure: PhyRxDcoFailure::DcIq(failure),
                        };
                    }
                    _ => {
                        self.step = PhyRxDcoStep::Measure { transition };
                    }
                }
            }
            (
                PhyRxDcoStep::RestoreSuccess { outcome },
                PhyRxDcoCompletion::RxDcoControlRestored,
            ) => {
                self.step = PhyRxDcoStep::Complete(outcome);
            }
            (
                PhyRxDcoStep::RestoreFailure { failure },
                PhyRxDcoCompletion::RxDcoControlRestored,
            ) => {
                self.step = PhyRxDcoStep::Failed(failure);
            }
            (PhyRxDcoStep::Complete(_), _) | (PhyRxDcoStep::Failed(_), _) => {
                return Err(PhyRxDcoTransitionError::AlreadyComplete);
            }
            _ => return Err(PhyRxDcoTransitionError::WrongCompletion),
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyRxDcoBindingError {
    UnsupportedAction,
}

/// An RX-DCO restore-stack invariant was violated by target execution.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyRxDcoRestoreInvariant {
    /// The physical temperature/SAR-I2C owner is unavailable.
    TemperatureUnavailable,
    /// Another calibration owns the shared route restore slot.
    OwnedByOtherCalibration,
    /// More than the reviewed outer-plus-inner nesting was attempted.
    NestingExceeded,
    /// Cleanup reached restore without a matching successful prepare.
    NotPending,
}

/// The actions this binding admits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PhyRxDcoMmioAction {
    PrepareRxDcoControlRestore,
    ReadPbus(crate::analog::pbus::PbusPoint),
    RestoreRxDcoControl,
}

#[derive(Debug, Eq, PartialEq)]
pub struct PhyRxDcoMmioBinding {
    action: PhyRxDcoMmioAction,
}

impl PhyRxDcoMmioBinding {
    pub fn new(action: PhyRxDcoAction) -> Result<Self, PhyRxDcoBindingError> {
        let action = match action {
            PhyRxDcoAction::PrepareRxDcoControlRestore => {
                PhyRxDcoMmioAction::PrepareRxDcoControlRestore
            }
            PhyRxDcoAction::ReadPbus(point) => PhyRxDcoMmioAction::ReadPbus(point),
            PhyRxDcoAction::RestoreRxDcoControl => PhyRxDcoMmioAction::RestoreRxDcoControl,
            _ => return Err(PhyRxDcoBindingError::UnsupportedAction),
        };
        Ok(Self { action })
    }

    pub fn execute_target(
        self,
        registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyAccess,
    ) -> Result<PhyRxDcoCompletion, PhyRxDcoRestoreInvariant> {
        match self.action {
            PhyRxDcoMmioAction::PrepareRxDcoControlRestore => {
                oer_chips_esp32s31_hal::radio::phy::rx_dco::prepare_control_restore(registers).map_err(
                    |error| match error {
                        oer_chips_esp32s31_hal::types::RxDcoControlPrepareError::TemperatureUnavailable => {
                            PhyRxDcoRestoreInvariant::TemperatureUnavailable
                        }
                        oer_chips_esp32s31_hal::types::RxDcoControlPrepareError::RestorePending => {
                            PhyRxDcoRestoreInvariant::OwnedByOtherCalibration
                        }
                        oer_chips_esp32s31_hal::types::RxDcoControlPrepareError::RestoreStackFull => {
                            PhyRxDcoRestoreInvariant::NestingExceeded
                        }
                    },
                )?;
                Ok(PhyRxDcoCompletion::RxDcoControlRestorePrepared)
            }
            PhyRxDcoMmioAction::ReadPbus(point) => Ok(PhyRxDcoCompletion::PbusRead {
                point,
                value: u32::from(oer_chips_esp32s31_hal::radio::phy::pbus::read_result(
                    registers, point,
                )),
            }),
            PhyRxDcoMmioAction::RestoreRxDcoControl => {
                oer_chips_esp32s31_hal::radio::phy::rx_dco::restore_control(registers)
                    .map_err(|_| PhyRxDcoRestoreInvariant::NotPending)?;
                Ok(PhyRxDcoCompletion::RxDcoControlRestored)
            }
        }
    }
}

/// The force test of one action: its command, and the parent's two
/// inputs, done or its wait run out.
#[derive(Debug, Eq, PartialEq)]
pub struct PhyRxDcoPbusBinding {
    transaction: ForceTest,
}

impl PhyRxDcoPbusBinding {
    pub fn new(action: PhyRxDcoAction) -> Result<Self, PhyRxDcoBindingError> {
        let PhyRxDcoAction::ForcePbus(transaction) = action else {
            return Err(PhyRxDcoBindingError::UnsupportedAction);
        };
        Ok(Self { transaction })
    }
}

impl crate::analog::pbus::ParentForceTest for PhyRxDcoPbusBinding {
    type Completion = PhyRxDcoCompletion;

    fn command(&self) -> crate::analog::pbus::ForceTest {
        self.transaction
    }

    fn completed(self) -> PhyRxDcoCompletion {
        PhyRxDcoCompletion::PbusForceCompleted(self.transaction)
    }

    fn timed_out(self) -> PhyRxDcoCompletion {
        PhyRxDcoCompletion::PbusForceTimedOut(self.transaction)
    }
}

#[derive(Debug, Eq, PartialEq)]
pub struct PhyRxDcoTimerBinding {
    iteration: u8,
    micros: u32,
}

impl PhyRxDcoTimerBinding {
    pub fn new(action: PhyRxDcoAction) -> Result<Self, PhyRxDcoBindingError> {
        match action {
            PhyRxDcoAction::DelayMicros { iteration, micros } => Ok(Self { iteration, micros }),
            _ => Err(PhyRxDcoBindingError::UnsupportedAction),
        }
    }

    pub const fn into_completion(self) -> PhyRxDcoCompletion {
        PhyRxDcoCompletion::DelayElapsed {
            iteration: self.iteration,
            micros: self.micros,
        }
    }
}

#[derive(Debug, Eq, PartialEq)]
pub enum PhyRxDcoExternalBinding {
    Mmio(PhyRxDcoMmioBinding),
    Pbus(PhyRxDcoPbusBinding),
    Timer(PhyRxDcoTimerBinding),
    DcIq(crate::calibration::estimator::PhyDcIqExternalBinding),
}

impl PhyRxDcoExternalBinding {
    pub fn lower(action: PhyRxDcoAction) -> Result<Self, PhyRxDcoBindingError> {
        if let Ok(binding) = PhyRxDcoMmioBinding::new(action) {
            return Ok(Self::Mmio(binding));
        }
        if let Ok(binding) = PhyRxDcoPbusBinding::new(action) {
            return Ok(Self::Pbus(binding));
        }
        if let Ok(binding) = PhyRxDcoTimerBinding::new(action) {
            return Ok(Self::Timer(binding));
        }
        if let PhyRxDcoAction::DcIq(action) = action {
            return crate::calibration::estimator::PhyDcIqExternalBinding::lower(action)
                .map(Self::DcIq)
                .map_err(|_| PhyRxDcoBindingError::UnsupportedAction);
        }
        Err(PhyRxDcoBindingError::UnsupportedAction)
    }
}

#[cfg(test)]
mod tests;
