//! Today's RX saturation machine and its bindings, kept for the
//! comparison with [`super::rx_saturation`] on the journal.

use super::{
    PHY_RX_SATURATION_DELAY_MICROS, PHY_RX_SATURATION_PBUS_COUNT, PHY_RX_SATURATION_SAMPLE_COUNT,
    pbus_transaction,
};
use crate::analog::pbus::ForceTest;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyRxSaturationOutcome {
    Measured { saturated_samples: u8, samples: u8 },
    PbusTimedOut(ForceTest),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyRxSaturationAction {
    ConfigureDebugMode,
    ForcePbus(ForceTest),
    DelayMicros { micros: u32 },
    SampleStatus { sample_index: u8, samples: u8 },
    ConfigureWorkMode,
    Complete(PhyRxSaturationOutcome),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyRxSaturationCompletion {
    DebugModeConfigured,
    PbusCompleted(ForceTest),
    PbusTimedOut(ForceTest),
    DelayElapsed { micros: u32 },
    StatusSampled { sample_index: u8, active: bool },
    WorkModeConfigured,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyRxSaturationTransitionError {
    WrongCompletion,
    InvalidCapture,
    AlreadyComplete,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PhyRxSaturationStep {
    DebugMode,
    Pbus {
        index: u8,
    },
    Delay,
    Sample {
        sample_index: u8,
        saturated_samples: u8,
    },
    WorkMode(PhyRxSaturationOutcome),
    Complete(PhyRxSaturationOutcome),
}

/// Caller-driven `phy_check_rx_sat` state machine.
///
/// Each status read is a separate action/completion pair. This preserves the
/// reference's bounded 100-sample policy while allowing the Rust executor to
/// yield between samples.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyRxSaturationTransition {
    parameter_002: u8,
    step: PhyRxSaturationStep,
}

impl PhyRxSaturationTransition {
    pub const fn new(parameter_002: u8) -> Self {
        Self {
            parameter_002,
            step: PhyRxSaturationStep::DebugMode,
        }
    }

    pub const fn action(self) -> PhyRxSaturationAction {
        match self.step {
            PhyRxSaturationStep::DebugMode => PhyRxSaturationAction::ConfigureDebugMode,
            PhyRxSaturationStep::Pbus { index } => {
                PhyRxSaturationAction::ForcePbus(pbus_transaction(index, self.parameter_002))
            }
            PhyRxSaturationStep::Delay => PhyRxSaturationAction::DelayMicros {
                micros: PHY_RX_SATURATION_DELAY_MICROS,
            },
            PhyRxSaturationStep::Sample { sample_index, .. } => {
                PhyRxSaturationAction::SampleStatus {
                    sample_index,
                    samples: PHY_RX_SATURATION_SAMPLE_COUNT,
                }
            }
            PhyRxSaturationStep::WorkMode(_) => PhyRxSaturationAction::ConfigureWorkMode,
            PhyRxSaturationStep::Complete(outcome) => PhyRxSaturationAction::Complete(outcome),
        }
    }

    pub fn advance(
        &mut self,
        completion: PhyRxSaturationCompletion,
    ) -> Result<(), PhyRxSaturationTransitionError> {
        self.step = match (self.step, completion) {
            (PhyRxSaturationStep::DebugMode, PhyRxSaturationCompletion::DebugModeConfigured) => {
                PhyRxSaturationStep::Pbus { index: 0 }
            }
            (
                PhyRxSaturationStep::Pbus { index },
                PhyRxSaturationCompletion::PbusCompleted(completed),
            ) if completed == pbus_transaction(index, self.parameter_002) => {
                let next = index + 1;
                if next == PHY_RX_SATURATION_PBUS_COUNT {
                    PhyRxSaturationStep::Delay
                } else {
                    PhyRxSaturationStep::Pbus { index: next }
                }
            }
            (
                PhyRxSaturationStep::Pbus { index },
                PhyRxSaturationCompletion::PbusTimedOut(completed),
            ) if completed == pbus_transaction(index, self.parameter_002) => {
                PhyRxSaturationStep::WorkMode(PhyRxSaturationOutcome::PbusTimedOut(completed))
            }
            (
                PhyRxSaturationStep::Delay,
                PhyRxSaturationCompletion::DelayElapsed {
                    micros: PHY_RX_SATURATION_DELAY_MICROS,
                },
            ) => PhyRxSaturationStep::Sample {
                sample_index: 0,
                saturated_samples: 0,
            },
            (
                PhyRxSaturationStep::Sample {
                    sample_index,
                    saturated_samples,
                },
                PhyRxSaturationCompletion::StatusSampled {
                    sample_index: completed_index,
                    active,
                },
            ) if completed_index == sample_index => {
                let saturated_samples = saturated_samples.wrapping_add(u8::from(active));
                let next = sample_index + 1;
                if next == PHY_RX_SATURATION_SAMPLE_COUNT {
                    PhyRxSaturationStep::WorkMode(PhyRxSaturationOutcome::Measured {
                        saturated_samples,
                        samples: PHY_RX_SATURATION_SAMPLE_COUNT,
                    })
                } else {
                    PhyRxSaturationStep::Sample {
                        sample_index: next,
                        saturated_samples,
                    }
                }
            }
            (
                PhyRxSaturationStep::Sample { .. },
                PhyRxSaturationCompletion::StatusSampled { .. },
            ) => return Err(PhyRxSaturationTransitionError::InvalidCapture),
            (
                PhyRxSaturationStep::WorkMode(outcome),
                PhyRxSaturationCompletion::WorkModeConfigured,
            ) => PhyRxSaturationStep::Complete(outcome),
            (PhyRxSaturationStep::Complete(_), _) => {
                return Err(PhyRxSaturationTransitionError::AlreadyComplete);
            }
            _ => return Err(PhyRxSaturationTransitionError::WrongCompletion),
        };
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyRxSaturationSampleBindingError {
    NotStatusSample,
}

/// A non-cloneable token for exactly one polling sample.
///
/// Repeating the poll is a state-machine/executor decision. The target leaf
/// itself performs one volatile read and cannot spin.
#[derive(Debug, Eq, PartialEq)]
pub struct PhyRxSaturationSampleBinding {
    sample_index: u8,
}

impl PhyRxSaturationSampleBinding {
    pub fn new(action: PhyRxSaturationAction) -> Result<Self, PhyRxSaturationSampleBindingError> {
        match action {
            PhyRxSaturationAction::SampleStatus {
                sample_index,
                samples: PHY_RX_SATURATION_SAMPLE_COUNT,
            } => Ok(Self { sample_index }),
            _ => Err(PhyRxSaturationSampleBindingError::NotStatusSample),
        }
    }

    /// Perform one volatile sample and consume the issued identity.
    pub fn execute_target(
        self,
        registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyContext,
    ) -> PhyRxSaturationCompletion {
        PhyRxSaturationCompletion::StatusSampled {
            sample_index: self.sample_index,
            active: oer_chips_esp32s31_hal::radio::phy::iq_estimator::sample_activity(registers),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyRxSaturationBindingError {
    UnsupportedAction,
}

/// The actions this binding admits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PhyRxSaturationMmioAction {
    ConfigureDebugMode,
    ConfigureWorkMode,
}

#[derive(Debug, Eq, PartialEq)]
pub struct PhyRxSaturationMmioBinding {
    action: PhyRxSaturationMmioAction,
}

impl PhyRxSaturationMmioBinding {
    pub fn new(action: PhyRxSaturationAction) -> Result<Self, PhyRxSaturationBindingError> {
        let action = match action {
            PhyRxSaturationAction::ConfigureDebugMode => {
                PhyRxSaturationMmioAction::ConfigureDebugMode
            }
            PhyRxSaturationAction::ConfigureWorkMode => {
                PhyRxSaturationMmioAction::ConfigureWorkMode
            }
            _ => return Err(PhyRxSaturationBindingError::UnsupportedAction),
        };
        Ok(Self { action })
    }

    pub fn execute_target(
        self,
        registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyContext,
    ) -> PhyRxSaturationCompletion {
        match self.action {
            PhyRxSaturationMmioAction::ConfigureDebugMode => {
                oer_chips_family_radio_phy::pbus::configure_debug_mode(
                    &mut oer_chips_esp32s31_hal::radio::phy::pbus::port(registers),
                );
                PhyRxSaturationCompletion::DebugModeConfigured
            }
            PhyRxSaturationMmioAction::ConfigureWorkMode => {
                let _ = oer_chips_family_radio_phy::pbus::configure_work_mode(
                    &mut oer_chips_esp32s31_hal::radio::phy::pbus::port(registers),
                );
                PhyRxSaturationCompletion::WorkModeConfigured
            }
        }
    }
}

/// The force test of one action: its command, and the parent's two
/// inputs, done or its wait run out.
#[derive(Debug, Eq, PartialEq)]
pub struct PhyRxSaturationPbusBinding {
    transaction: ForceTest,
}

impl PhyRxSaturationPbusBinding {
    pub fn new(action: PhyRxSaturationAction) -> Result<Self, PhyRxSaturationBindingError> {
        let PhyRxSaturationAction::ForcePbus(transaction) = action else {
            return Err(PhyRxSaturationBindingError::UnsupportedAction);
        };
        Ok(Self { transaction })
    }
}

impl crate::analog::pbus::ParentForceTest for PhyRxSaturationPbusBinding {
    type Completion = PhyRxSaturationCompletion;

    fn command(&self) -> crate::analog::pbus::ForceTest {
        self.transaction
    }

    fn completed(self) -> PhyRxSaturationCompletion {
        PhyRxSaturationCompletion::PbusCompleted(self.transaction)
    }

    fn timed_out(self) -> PhyRxSaturationCompletion {
        PhyRxSaturationCompletion::PbusTimedOut(self.transaction)
    }
}

#[derive(Debug, Eq, PartialEq)]
pub struct PhyRxSaturationTimerBinding {
    micros: u32,
}

impl PhyRxSaturationTimerBinding {
    pub fn new(action: PhyRxSaturationAction) -> Result<Self, PhyRxSaturationBindingError> {
        match action {
            PhyRxSaturationAction::DelayMicros { micros } => Ok(Self { micros }),
            _ => Err(PhyRxSaturationBindingError::UnsupportedAction),
        }
    }

    pub const fn into_completion(self) -> PhyRxSaturationCompletion {
        PhyRxSaturationCompletion::DelayElapsed {
            micros: self.micros,
        }
    }
}

/// Exhaustive lowering for one bounded RX-saturation action.
#[derive(Debug, Eq, PartialEq)]
pub enum PhyRxSaturationExternalBinding {
    Mmio(PhyRxSaturationMmioBinding),
    Pbus(PhyRxSaturationPbusBinding),
    Timer(PhyRxSaturationTimerBinding),
    Sample(PhyRxSaturationSampleBinding),
}

impl PhyRxSaturationExternalBinding {
    pub fn lower(action: PhyRxSaturationAction) -> Result<Self, PhyRxSaturationBindingError> {
        if let Ok(binding) = PhyRxSaturationMmioBinding::new(action) {
            return Ok(Self::Mmio(binding));
        }
        if let Ok(binding) = PhyRxSaturationPbusBinding::new(action) {
            return Ok(Self::Pbus(binding));
        }
        if let Ok(binding) = PhyRxSaturationTimerBinding::new(action) {
            return Ok(Self::Timer(binding));
        }
        if let Ok(binding) = PhyRxSaturationSampleBinding::new(action) {
            return Ok(Self::Sample(binding));
        }
        Err(PhyRxSaturationBindingError::UnsupportedAction)
    }
}

#[cfg(test)]
mod tests;
