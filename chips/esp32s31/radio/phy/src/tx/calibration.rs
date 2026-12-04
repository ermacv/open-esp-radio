//! Shared heap-free primitives for ESP32-S31 TX calibration.
//!
//! The first recovered child is complete rev0 ROM `phy_get_power_atten`,
//! size 278 bytes. Its six-iteration search used a blocking two-microsecond
//! delay and a synchronous SAR callback. Rust exposes both as one externally
//! completed operation per transition step.

use crate::analog::pbus::{PbusPath, PbusPoint, Selector};
use crate::ordinal::Ordinal;
use crate::{
    analog::{
        i2c::analog_i2c,
        pbus::ForceTest,
        rfpll::{TableFrequency, table_frequency},
    },
    calibration::estimator::phy_linear_to_db,
    fault::PhyFault,
    tx::power_detector::sar_signal_reference,
};
use oer_chips_esp32s31_hal::types::PhyClockPair;

pub const PHY_POWER_ATTENUATION_MAX_ITERATIONS: u8 = 6;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyTxCalibrationParameters {
    pub pbus_tx_path_value: u8,
    pub pbus_rx_path_value: u8,
    pub dco: [u16; 4],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyTxCalibrationEnvironment {
    Debug,
    Work,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyTxCalibrationEnvironmentFailure {
    PbusTimedOut(ForceTest),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyTxCalibrationEnvironmentDelayPhase {
    PbusWorkMode,
    PbusWorkModePulse,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyTxCalibrationEnvironmentAction {
    ConfigurePbusDebugMode,
    ForcePbus(ForceTest),
    ConfigureTxClock {
        state: PhyClockPair,
    },
    ConfigurePowerDetector,
    ConfigureCalibrationMode,
    StopTone,
    ConfigurePbusWorkMode,
    DelayMicros {
        phase: PhyTxCalibrationEnvironmentDelayPhase,
        micros: u32,
    },
    ConfigurePbusWorkModePulse,
    ClearPbusWorkModePulse,
    Complete(PhyTxCalibrationEnvironment),
    Failed(PhyTxCalibrationEnvironmentFailure),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyTxCalibrationEnvironmentCompletion {
    PbusDebugModeConfigured,
    PbusCompleted(ForceTest),
    PbusTimedOut(ForceTest),
    TxClockConfigured {
        state: PhyClockPair,
    },
    PowerDetectorConfigured,
    CalibrationModeConfigured,
    ToneStopped,
    PbusWorkModeConfigured {
        settle_required: bool,
    },
    DelayElapsed {
        phase: PhyTxCalibrationEnvironmentDelayPhase,
        micros: u32,
    },
    PbusWorkModePulseConfigured,
    PbusWorkModePulseCleared,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyTxCalibrationEnvironmentTransitionError {
    WrongCompletion,
    AlreadyComplete,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum EnvironmentStep {
    Debug,
    EnterPbus(u8),
    EnableClock,
    PowerDetector,
    CalibrationMode,
    StopTone,
    DisableClock,
    ExitPbus(u8),
    WorkMode,
    WorkModeDelay,
    WorkModePulse,
    WorkModePulseDelay,
    WorkModePulseClear,
    Complete(PhyTxCalibrationEnvironment),
    Failed(PhyTxCalibrationEnvironmentFailure),
}

const fn tx_debug_pbus(index: u8, parameters: PhyTxCalibrationParameters) -> ForceTest {
    match index {
        0 => ForceTest::new(PbusPoint::new(Selector::Rfrx, PbusPath::First), 0x80),
        1 => ForceTest::new(PbusPoint::new(Selector::Rfrx, PbusPath::Second), 0),
        2 => ForceTest::new(PbusPoint::new(Selector::RftxA, PbusPath::Second), 0),
        3 => ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::First), 0x7c),
        4 => ForceTest::new(PbusPoint::new(Selector::DcoA, PbusPath::First), 0x100),
        5 => ForceTest::new(PbusPoint::new(Selector::DcoB, PbusPath::First), 0x100),
        6 => ForceTest::new(PbusPoint::new(Selector::DcoA, PbusPath::Second), 0x100),
        7 => ForceTest::new(PbusPoint::new(Selector::DcoB, PbusPath::Second), 0x100),
        8 => ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::Second), 0),
        9 => ForceTest::new(PbusPoint::new(Selector::RftxA, PbusPath::First), 0x0b),
        10 => ForceTest::new(
            PbusPoint::new(Selector::RftxB, PbusPath::First),
            parameters.pbus_tx_path_value as u16 + 0x1c0,
        ),
        11 => ForceTest::new(
            PbusPoint::new(Selector::DcoA, PbusPath::First),
            parameters.dco[0],
        ),
        12 => ForceTest::new(
            PbusPoint::new(Selector::DcoB, PbusPath::First),
            parameters.dco[1],
        ),
        13 => ForceTest::new(
            PbusPoint::new(Selector::DcoA, PbusPath::Second),
            parameters.dco[2],
        ),
        _ => ForceTest::new(
            PbusPoint::new(Selector::DcoB, PbusPath::Second),
            parameters.dco[3],
        ),
    }
}

const fn tx_work_pbus(index: u8, parameters: PhyTxCalibrationParameters) -> ForceTest {
    match index {
        0 => ForceTest::new(PbusPoint::new(Selector::RftxA, PbusPath::First), 0),
        1 => ForceTest::new(PbusPoint::new(Selector::RftxA, PbusPath::Second), 1),
        2 => ForceTest::new(PbusPoint::new(Selector::RftxB, PbusPath::First), 0),
        3 => ForceTest::new(PbusPoint::new(Selector::Rfrx, PbusPath::First), 0x40),
        4 => ForceTest::new(
            PbusPoint::new(Selector::Rfrx, PbusPath::Second),
            parameters.pbus_rx_path_value as u16,
        ),
        5 => ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::First), 0x189),
        _ => ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::Second), 0),
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyTxCalibrationEnvironmentTransition {
    parameters: PhyTxCalibrationParameters,
    step: EnvironmentStep,
}

impl PhyTxCalibrationEnvironmentTransition {
    pub const fn enter(parameters: PhyTxCalibrationParameters) -> Self {
        Self {
            parameters,
            step: EnvironmentStep::Debug,
        }
    }

    pub const fn exit(parameters: PhyTxCalibrationParameters) -> Self {
        Self {
            parameters,
            step: EnvironmentStep::StopTone,
        }
    }

    pub const fn action(self) -> PhyTxCalibrationEnvironmentAction {
        match self.step {
            EnvironmentStep::Debug => PhyTxCalibrationEnvironmentAction::ConfigurePbusDebugMode,
            EnvironmentStep::EnterPbus(index) => {
                PhyTxCalibrationEnvironmentAction::ForcePbus(tx_debug_pbus(index, self.parameters))
            }
            EnvironmentStep::EnableClock => PhyTxCalibrationEnvironmentAction::ConfigureTxClock {
                state: PhyClockPair::Enabled,
            },
            EnvironmentStep::PowerDetector => {
                PhyTxCalibrationEnvironmentAction::ConfigurePowerDetector
            }
            EnvironmentStep::CalibrationMode => {
                PhyTxCalibrationEnvironmentAction::ConfigureCalibrationMode
            }
            EnvironmentStep::StopTone => PhyTxCalibrationEnvironmentAction::StopTone,
            EnvironmentStep::DisableClock => PhyTxCalibrationEnvironmentAction::ConfigureTxClock {
                state: PhyClockPair::Disabled,
            },
            EnvironmentStep::ExitPbus(index) => {
                PhyTxCalibrationEnvironmentAction::ForcePbus(tx_work_pbus(index, self.parameters))
            }
            EnvironmentStep::WorkMode => PhyTxCalibrationEnvironmentAction::ConfigurePbusWorkMode,
            EnvironmentStep::WorkModeDelay => PhyTxCalibrationEnvironmentAction::DelayMicros {
                phase: PhyTxCalibrationEnvironmentDelayPhase::PbusWorkMode,
                micros: 1,
            },
            EnvironmentStep::WorkModePulse => {
                PhyTxCalibrationEnvironmentAction::ConfigurePbusWorkModePulse
            }
            EnvironmentStep::WorkModePulseDelay => {
                // SOURCE: complete rev0 ROM
                // `esp32s31_rev0_rom.elf::phy_pbus_force_mode(0)`
                // holds the second work-mode pulse for two microseconds. This
                // exit is reached by archive `phy_tx_cap_init`,
                // `phy_tx_pwctrl_init`, `phy_txdc_cal_pwdet_init` and TXIQ.
                PhyTxCalibrationEnvironmentAction::DelayMicros {
                    phase: PhyTxCalibrationEnvironmentDelayPhase::PbusWorkModePulse,
                    micros: 2,
                }
            }
            EnvironmentStep::WorkModePulseClear => {
                PhyTxCalibrationEnvironmentAction::ClearPbusWorkModePulse
            }
            EnvironmentStep::Complete(mode) => PhyTxCalibrationEnvironmentAction::Complete(mode),
            EnvironmentStep::Failed(failure) => PhyTxCalibrationEnvironmentAction::Failed(failure),
        }
    }

    pub fn advance(
        &mut self,
        completion: PhyTxCalibrationEnvironmentCompletion,
    ) -> Result<(), PhyTxCalibrationEnvironmentTransitionError> {
        self.step = match (self.step, completion) {
            (
                EnvironmentStep::Debug,
                PhyTxCalibrationEnvironmentCompletion::PbusDebugModeConfigured,
            ) => EnvironmentStep::EnterPbus(0),
            (
                EnvironmentStep::EnterPbus(index),
                PhyTxCalibrationEnvironmentCompletion::PbusCompleted(transaction),
            ) if transaction == tx_debug_pbus(index, self.parameters) => {
                if index == 14 {
                    EnvironmentStep::EnableClock
                } else {
                    EnvironmentStep::EnterPbus(index + 1)
                }
            }
            (
                EnvironmentStep::EnterPbus(index),
                PhyTxCalibrationEnvironmentCompletion::PbusTimedOut(transaction),
            ) if transaction == tx_debug_pbus(index, self.parameters) => EnvironmentStep::Failed(
                PhyTxCalibrationEnvironmentFailure::PbusTimedOut(transaction),
            ),
            (
                EnvironmentStep::EnableClock,
                PhyTxCalibrationEnvironmentCompletion::TxClockConfigured {
                    state: PhyClockPair::Enabled,
                },
            ) => EnvironmentStep::PowerDetector,
            (
                EnvironmentStep::PowerDetector,
                PhyTxCalibrationEnvironmentCompletion::PowerDetectorConfigured,
            ) => EnvironmentStep::CalibrationMode,
            (
                EnvironmentStep::CalibrationMode,
                PhyTxCalibrationEnvironmentCompletion::CalibrationModeConfigured,
            ) => EnvironmentStep::Complete(PhyTxCalibrationEnvironment::Debug),
            (EnvironmentStep::StopTone, PhyTxCalibrationEnvironmentCompletion::ToneStopped) => {
                EnvironmentStep::DisableClock
            }
            (
                EnvironmentStep::DisableClock,
                PhyTxCalibrationEnvironmentCompletion::TxClockConfigured {
                    state: PhyClockPair::Disabled,
                },
            ) => EnvironmentStep::ExitPbus(0),
            (
                EnvironmentStep::ExitPbus(index),
                PhyTxCalibrationEnvironmentCompletion::PbusCompleted(transaction),
            ) if transaction == tx_work_pbus(index, self.parameters) => {
                if index == 6 {
                    EnvironmentStep::WorkMode
                } else {
                    EnvironmentStep::ExitPbus(index + 1)
                }
            }
            (
                EnvironmentStep::ExitPbus(index),
                PhyTxCalibrationEnvironmentCompletion::PbusTimedOut(transaction),
            ) if transaction == tx_work_pbus(index, self.parameters) => EnvironmentStep::Failed(
                PhyTxCalibrationEnvironmentFailure::PbusTimedOut(transaction),
            ),
            (
                EnvironmentStep::WorkMode,
                PhyTxCalibrationEnvironmentCompletion::PbusWorkModeConfigured {
                    settle_required: false,
                },
            ) => EnvironmentStep::Complete(PhyTxCalibrationEnvironment::Work),
            (
                EnvironmentStep::WorkMode,
                PhyTxCalibrationEnvironmentCompletion::PbusWorkModeConfigured {
                    settle_required: true,
                },
            ) => EnvironmentStep::WorkModeDelay,
            (
                EnvironmentStep::WorkModeDelay,
                PhyTxCalibrationEnvironmentCompletion::DelayElapsed {
                    phase: PhyTxCalibrationEnvironmentDelayPhase::PbusWorkMode,
                    micros: 1,
                },
            ) => EnvironmentStep::WorkModePulse,
            (
                EnvironmentStep::WorkModePulse,
                PhyTxCalibrationEnvironmentCompletion::PbusWorkModePulseConfigured,
            ) => EnvironmentStep::WorkModePulseDelay,
            (
                EnvironmentStep::WorkModePulseDelay,
                PhyTxCalibrationEnvironmentCompletion::DelayElapsed {
                    phase: PhyTxCalibrationEnvironmentDelayPhase::PbusWorkModePulse,
                    micros: 2,
                },
            ) => EnvironmentStep::WorkModePulseClear,
            (
                EnvironmentStep::WorkModePulseClear,
                PhyTxCalibrationEnvironmentCompletion::PbusWorkModePulseCleared,
            ) => EnvironmentStep::Complete(PhyTxCalibrationEnvironment::Work),
            (EnvironmentStep::Complete(_), _) | (EnvironmentStep::Failed(_), _) => {
                return Err(PhyTxCalibrationEnvironmentTransitionError::AlreadyComplete);
            }
            _ => return Err(PhyTxCalibrationEnvironmentTransitionError::WrongCompletion),
        };
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyToneSarRequest {
    pub measurement: u8,
    pub samples: u8,
    pub clear_tone_after_ready: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyToneSarOutcome {
    pub request: PhyToneSarRequest,
    pub sample: u16,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyToneSarFailure {
    /// The timer-woken direct TX path did not observe readiness by its
    /// measured elapsed-time deadline. No SAR result was consumed.
    ReadyDeadlineExceeded { measurement: u8, sample: u8 },
    /// Readiness was not observed within the bounded sample budget. This is
    /// independent of elapsed time and must not be reported as a timer expiry.
    ReadyObservationLimit {
        measurement: u8,
        sample: u8,
        observations: u16,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyToneSarDelayPhase {
    ToneArmed,
    SarTriggered,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyToneSarAction {
    ArmTone {
        measurement: u8,
        sample: u8,
    },
    DelayMicros {
        measurement: u8,
        sample: u8,
        phase: PhyToneSarDelayPhase,
        micros: u32,
    },
    TriggerSar {
        measurement: u8,
        sample: u8,
    },
    PollReady {
        measurement: u8,
        sample: u8,
    },
    ClearTone {
        measurement: u8,
        sample: u8,
    },
    ReadSar {
        measurement: u8,
        sample: u8,
    },
    Complete(PhyToneSarOutcome),
    Failed(PhyToneSarFailure),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyToneSarCompletion {
    ToneArmed {
        measurement: u8,
        sample: u8,
    },
    DelayElapsed {
        measurement: u8,
        sample: u8,
        phase: PhyToneSarDelayPhase,
        micros: u32,
    },
    SarTriggered {
        measurement: u8,
        sample: u8,
    },
    ReadySampled {
        measurement: u8,
        sample: u8,
        ready: bool,
    },
    ToneCleared {
        measurement: u8,
        sample: u8,
    },
    SarRead {
        measurement: u8,
        sample: u8,
        value: u16,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyToneSarTransitionError {
    WrongCompletion,
    #[cfg(test)]
    InvalidSampleCount,
    AlreadyComplete,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ToneSarStep {
    Arm,
    ArmDelay,
    Trigger,
    TriggerDelay,
    Poll,
    Clear,
    Read,
    Complete(PhyToneSarOutcome),
    Failed(PhyToneSarFailure),
}

/// Complete event-driven translation of `phy_get_tone_sar_dout_`.
///
/// No completion interrupt is evidenced for the ready field. Each `PollReady`
/// action is exactly one volatile sample. The transition bounds unsuccessful
/// observations per conversion; an async owner may additionally supply an
/// external deadline. Neither mechanism fabricates a hardware completion.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyToneSarTransition {
    request: PhyToneSarRequest,
    step: ToneSarStep,
    sample: u8,
    sum: u32,
    ready_observations: u16,
}

impl PhyToneSarTransition {
    /// Construct a transition when the caller proves the sample count in its
    /// type-local control flow.
    ///
    /// Calibration roots use fixed counts of two or four. Keeping this
    /// constructor separate removes runtime `unwrap`/`expect` paths without
    /// weakening the checked public constructor used for dynamic requests.
    pub const fn new_nonzero(request: PhyToneSarRequest) -> Self {
        debug_assert!(request.samples != 0);
        Self {
            request,
            step: ToneSarStep::Arm,
            sample: 0,
            sum: 0,
            ready_observations: 0,
        }
    }

    #[cfg(test)]
    pub const fn new(request: PhyToneSarRequest) -> Result<Self, PhyToneSarTransitionError> {
        if request.samples == 0 {
            Err(PhyToneSarTransitionError::InvalidSampleCount)
        } else {
            Ok(Self::new_nonzero(request))
        }
    }

    pub const fn action(self) -> PhyToneSarAction {
        let measurement = self.request.measurement;
        let sample = self.sample;
        match self.step {
            ToneSarStep::Arm => PhyToneSarAction::ArmTone {
                measurement,
                sample,
            },
            ToneSarStep::ArmDelay => PhyToneSarAction::DelayMicros {
                measurement,
                sample,
                phase: PhyToneSarDelayPhase::ToneArmed,
                micros: 1,
            },
            ToneSarStep::Trigger => PhyToneSarAction::TriggerSar {
                measurement,
                sample,
            },
            ToneSarStep::TriggerDelay => PhyToneSarAction::DelayMicros {
                measurement,
                sample,
                phase: PhyToneSarDelayPhase::SarTriggered,
                micros: 2,
            },
            ToneSarStep::Poll => PhyToneSarAction::PollReady {
                measurement,
                sample,
            },
            ToneSarStep::Clear => PhyToneSarAction::ClearTone {
                measurement,
                sample,
            },
            ToneSarStep::Read => PhyToneSarAction::ReadSar {
                measurement,
                sample,
            },
            ToneSarStep::Complete(outcome) => PhyToneSarAction::Complete(outcome),
            ToneSarStep::Failed(failure) => PhyToneSarAction::Failed(failure),
        }
    }

    pub fn advance(
        &mut self,
        completion: PhyToneSarCompletion,
    ) -> Result<(), PhyToneSarTransitionError> {
        let measurement = self.request.measurement;
        let sample = self.sample;
        self.step = match (self.step, completion) {
            (
                ToneSarStep::Arm,
                PhyToneSarCompletion::ToneArmed {
                    measurement: completed,
                    sample: completed_sample,
                },
            ) if completed == measurement && completed_sample == sample => ToneSarStep::ArmDelay,
            (
                ToneSarStep::ArmDelay,
                PhyToneSarCompletion::DelayElapsed {
                    measurement: completed,
                    sample: completed_sample,
                    phase: PhyToneSarDelayPhase::ToneArmed,
                    micros: 1,
                },
            ) if completed == measurement && completed_sample == sample => ToneSarStep::Trigger,
            (
                ToneSarStep::Trigger,
                PhyToneSarCompletion::SarTriggered {
                    measurement: completed,
                    sample: completed_sample,
                },
            ) if completed == measurement && completed_sample == sample => {
                self.ready_observations = 0;
                ToneSarStep::TriggerDelay
            }
            (
                ToneSarStep::TriggerDelay,
                PhyToneSarCompletion::DelayElapsed {
                    measurement: completed,
                    sample: completed_sample,
                    phase: PhyToneSarDelayPhase::SarTriggered,
                    micros: 2,
                },
            ) if completed == measurement && completed_sample == sample => ToneSarStep::Poll,
            (
                ToneSarStep::Poll,
                PhyToneSarCompletion::ReadySampled {
                    measurement: completed,
                    sample: completed_sample,
                    ready,
                },
            ) if completed == measurement && completed_sample == sample => {
                if ready {
                    if self.request.clear_tone_after_ready {
                        ToneSarStep::Clear
                    } else {
                        ToneSarStep::Read
                    }
                } else {
                    self.ready_observations += 1;
                    if self.ready_observations == crate::HARDWARE_EDGE_LIMIT {
                        ToneSarStep::Failed(PhyToneSarFailure::ReadyObservationLimit {
                            measurement,
                            sample,
                            observations: self.ready_observations,
                        })
                    } else {
                        ToneSarStep::Poll
                    }
                }
            }
            (
                ToneSarStep::Clear,
                PhyToneSarCompletion::ToneCleared {
                    measurement: completed,
                    sample: completed_sample,
                },
            ) if completed == measurement && completed_sample == sample => ToneSarStep::Read,
            (
                ToneSarStep::Read,
                PhyToneSarCompletion::SarRead {
                    measurement: completed,
                    sample: completed_sample,
                    value,
                },
            ) if completed == measurement && completed_sample == sample => {
                self.sum = self.sum.wrapping_add(u32::from(value));
                if self.sample + 1 == self.request.samples {
                    ToneSarStep::Complete(PhyToneSarOutcome {
                        request: self.request,
                        sample: (self.sum
                            / core::num::NonZeroU32::MIN.saturating_add(u32::from(self.sample)))
                            as u16,
                    })
                } else {
                    self.sample += 1;
                    ToneSarStep::Arm
                }
            }
            (ToneSarStep::Complete(_), _) | (ToneSarStep::Failed(_), _) => {
                return Err(PhyToneSarTransitionError::AlreadyComplete);
            }
            _ => return Err(PhyToneSarTransitionError::WrongCompletion),
        };
        Ok(())
    }
}

pub fn phy_tx_power_db(sample: u16, reference_codes: [i16; 2], offset: i16) -> i16 {
    let signal = sar_signal_reference(sample, reference_codes);
    phy_linear_to_db(i32::from(signal[0]), 3)
        .wrapping_add(i32::from(offset))
        .wrapping_sub(phy_linear_to_db(i32::from(signal[1]), 3)) as i16
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyPowerAttenuationRequest {
    pub tone_selector: u16,
    pub initial_attenuation: u8,
    pub target_power: i16,
    pub power_offset: i16,
    pub reference_codes: [i16; 2],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyPowerAttenuationOutcome {
    pub attenuation: u8,
    pub iterations: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyPowerAttenuationAction {
    ConfigureTone {
        iteration: u8,
        selector: u16,
        attenuation: u8,
    },
    ToneSar(PhyToneSarAction),
    Complete(PhyPowerAttenuationOutcome),
    Failed(PhyToneSarFailure),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyPowerAttenuationCompletion {
    ToneConfigured {
        iteration: u8,
        selector: u16,
        attenuation: u8,
    },
    ToneSar(PhyToneSarCompletion),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyPowerAttenuationTransitionError {
    WrongCompletion,
    AlreadyComplete,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Step {
    Tone,
    ToneSar(PhyToneSarTransition),
    Complete(PhyPowerAttenuationOutcome),
    Failed(PhyToneSarFailure),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyPowerAttenuationTransition {
    request: PhyPowerAttenuationRequest,
    iteration: u8,
    attenuation: i16,
    previous_attenuation: i16,
    previous_power: i16,
    step: Step,
}

impl PhyPowerAttenuationTransition {
    pub const fn new(request: PhyPowerAttenuationRequest) -> Self {
        Self {
            request,
            iteration: 0,
            attenuation: request.initial_attenuation as i16,
            previous_attenuation: 0,
            previous_power: 0,
            step: Step::Tone,
        }
    }

    pub const fn action(self) -> PhyPowerAttenuationAction {
        match self.step {
            Step::Tone => PhyPowerAttenuationAction::ConfigureTone {
                iteration: self.iteration,
                selector: self.request.tone_selector,
                attenuation: self.attenuation as u8,
            },
            Step::ToneSar(transition) => PhyPowerAttenuationAction::ToneSar(transition.action()),
            Step::Complete(outcome) => PhyPowerAttenuationAction::Complete(outcome),
            Step::Failed(failure) => PhyPowerAttenuationAction::Failed(failure),
        }
    }

    pub fn advance(
        &mut self,
        completion: PhyPowerAttenuationCompletion,
    ) -> Result<(), PhyPowerAttenuationTransitionError> {
        self.step = match (self.step, completion) {
            (
                Step::Tone,
                PhyPowerAttenuationCompletion::ToneConfigured {
                    iteration,
                    selector,
                    attenuation,
                },
            ) if iteration == self.iteration
                && selector == self.request.tone_selector
                && attenuation == self.attenuation as u8 =>
            {
                Step::ToneSar(PhyToneSarTransition::new_nonzero(PhyToneSarRequest {
                    measurement: self.iteration,
                    samples: 2,
                    clear_tone_after_ready: false,
                }))
            }
            (Step::ToneSar(mut transition), PhyPowerAttenuationCompletion::ToneSar(completion)) => {
                transition
                    .advance(completion)
                    .map_err(|_| PhyPowerAttenuationTransitionError::WrongCompletion)?;
                let PhyToneSarAction::Complete(sample) = transition.action() else {
                    if let PhyToneSarAction::Failed(failure) = transition.action() {
                        return {
                            self.step = Step::Failed(failure);
                            Ok(())
                        };
                    }
                    self.step = Step::ToneSar(transition);
                    return Ok(());
                };
                let power = phy_tx_power_db(
                    sample.sample,
                    self.request.reference_codes,
                    self.request.power_offset,
                ) >> 2;
                let error = power.wrapping_sub(self.request.target_power);
                if self.iteration != 0
                    && self.previous_attenuation < self.attenuation
                    && self.previous_power < power
                {
                    self.attenuation = self.previous_attenuation.wrapping_sub(20);
                }
                let output = self.attenuation;
                if (-3..=3).contains(&error) {
                    Step::Complete(PhyPowerAttenuationOutcome {
                        attenuation: output as u8,
                        iterations: self.iteration + 1,
                    })
                } else {
                    let delta = if error < 1 {
                        error.wrapping_mul(3) / 4
                    } else {
                        error
                    };
                    let next = output.wrapping_add(delta).clamp(0, 120);
                    self.previous_attenuation = output;
                    self.previous_power = power;
                    self.attenuation = next;
                    self.iteration += 1;
                    if self.iteration == PHY_POWER_ATTENUATION_MAX_ITERATIONS {
                        Step::Complete(PhyPowerAttenuationOutcome {
                            attenuation: next as u8,
                            iterations: self.iteration,
                        })
                    } else {
                        Step::Tone
                    }
                }
            }
            (Step::Complete(_), _) | (Step::Failed(_), _) => {
                return Err(PhyPowerAttenuationTransitionError::AlreadyComplete);
            }
            _ => return Err(PhyPowerAttenuationTransitionError::WrongCompletion),
        };
        Ok(())
    }
}

/// The channels `phy_tx_cap_init` visits, each a table frequency.
const TX_CAP_CHANNELS: [TableFrequency; 3] = [
    table_frequency!(1),
    table_frequency!(6),
    table_frequency!(11),
];

/// The capacitances of all channels, in channel order.
const fn flat_capacitance(capacitance: [[u8; 2]; TX_CAP_CHANNELS.len()]) -> [u8; 6] {
    let [[a, b], [c, d], [e, f]] = capacitance;
    [a, b, c, d, e, f]
}

type TxCapBank = Ordinal<2>;
type TxCapChannel = Ordinal<{ TX_CAP_CHANNELS.len() }>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyTxCapSearchRequest {
    pub tone_selector: u16,
    pub attenuation: u8,
    pub clear_tone_after_ready: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyTxCapSearchOutcome {
    pub capacitance: [u8; 2],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxCapSearchFailure {
    ToneSar(PhyToneSarFailure),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxCapSearchAction {
    ConfigureTone {
        selector: u16,
        attenuation: u8,
        enabled: bool,
    },
    /// A capacitance field, one write, whole.
    WriteField(crate::analog::i2c::FieldValue),
    ToneSar(PhyToneSarAction),
    Complete(PhyTxCapSearchOutcome),
    Failed(PhyTxCapSearchFailure),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxCapSearchCompletion {
    ToneConfigured {
        selector: u16,
        attenuation: u8,
        enabled: bool,
    },
    FieldWritten,
    ToneSar(PhyToneSarCompletion),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxCapSearchTransitionError {
    WrongCompletion,
    AlreadyComplete,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
enum TxCapSearchStep {
    ConfigureTone,
    WriteCandidate,
    Measure(PhyToneSarTransition),
    WriteBest,
    StopTone,
    Complete(PhyTxCapSearchOutcome),
    Failed(PhyTxCapSearchFailure),
}

const fn tx_cap_field(bank: u8) -> crate::analog::i2c::Field {
    if bank == 0 {
        analog_i2c::txrf::tx_capacitor_low::TX_CAPACITOR_LOW
    } else {
        analog_i2c::txrf::tx_capacitor_low::TX_CAPACITOR_HIGH
    }
}

const fn tx_cap_max(bank: TxCapBank) -> TxCapCandidate {
    Ordinal::clamped(if bank.get() == 0 { 7 } else { 13 })
}

/// A value of a capacitance field, four bits wide.
type TxCapCandidate = Ordinal<16>;

type TxCapWrite = crate::analog::i2c::FieldValue;

/// The write of each value of each bank: all of them fit, at compile time.
const TX_CAP_WRITES: [[TxCapWrite; 16]; 2] = {
    /// Every value's write of one bank; read by this item alone.
    const fn bank(bank: u8) -> [TxCapWrite; 16] {
        let field =
            match oer_chips_esp32s31_hal::peripherals::analog_bus::routed_field(tx_cap_field(bank))
            {
                Some(field) => field,
                None => panic!("a host serves the capacitance's block"),
            };
        let mut writes = match field.place(0) {
            Some(zero) => [zero; 16],
            None => panic!("zero fits every field"),
        };
        let mut value = 1;
        while value < 16 {
            writes[value] = match field.place(value as u8) {
                Some(write) => write,
                None => panic!("every value of four bits fits its field"),
            };
            value += 1;
        }
        writes
    }
    [bank(0), bank(1)]
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub struct PhyTxCapSearchTransition {
    request: PhyTxCapSearchRequest,
    step: TxCapSearchStep,
    bank: TxCapBank,
    candidate: TxCapCandidate,
    best: [TxCapCandidate; 2],
    best_sample: u16,
}

#[cfg(test)]
impl PhyTxCapSearchTransition {
    #[cfg(test)]
    pub const fn new(request: PhyTxCapSearchRequest) -> Self {
        Self {
            request,
            step: TxCapSearchStep::ConfigureTone,
            bank: Ordinal::FIRST,
            candidate: tx_cap_max(TxCapBank::FIRST),
            best: [
                tx_cap_max(TxCapBank::FIRST),
                tx_cap_max(TxCapBank::clamped(1)),
            ],
            best_sample: 0,
        }
    }

    #[cfg(test)]
    const fn write(self, value: TxCapCandidate) -> TxCapWrite {
        value.at(&self.bank.at(&TX_CAP_WRITES))
    }

    #[cfg(test)]
    pub const fn action(self) -> PhyTxCapSearchAction {
        match self.step {
            TxCapSearchStep::ConfigureTone => PhyTxCapSearchAction::ConfigureTone {
                selector: self.request.tone_selector,
                attenuation: self.request.attenuation,
                enabled: true,
            },
            TxCapSearchStep::WriteCandidate => {
                PhyTxCapSearchAction::WriteField(self.write(self.candidate))
            }
            TxCapSearchStep::WriteBest => {
                PhyTxCapSearchAction::WriteField(self.write(self.bank.at(&self.best)))
            }
            TxCapSearchStep::Measure(transition) => {
                PhyTxCapSearchAction::ToneSar(transition.action())
            }
            TxCapSearchStep::StopTone => PhyTxCapSearchAction::ConfigureTone {
                selector: self.request.tone_selector,
                attenuation: self.request.attenuation,
                enabled: false,
            },
            TxCapSearchStep::Complete(outcome) => PhyTxCapSearchAction::Complete(outcome),
            TxCapSearchStep::Failed(failure) => PhyTxCapSearchAction::Failed(failure),
        }
    }

    #[cfg(test)]
    pub fn advance(
        &mut self,
        completion: PhyTxCapSearchCompletion,
    ) -> Result<(), PhyTxCapSearchTransitionError> {
        match (self.step, completion) {
            (
                TxCapSearchStep::ConfigureTone,
                PhyTxCapSearchCompletion::ToneConfigured {
                    selector,
                    attenuation,
                    enabled: true,
                },
            ) if selector == self.request.tone_selector
                && attenuation == self.request.attenuation =>
            {
                self.step = TxCapSearchStep::WriteCandidate;
            }
            (TxCapSearchStep::WriteCandidate, PhyTxCapSearchCompletion::FieldWritten) => {
                self.step = {
                    TxCapSearchStep::Measure(PhyToneSarTransition::new_nonzero(PhyToneSarRequest {
                        measurement: self
                            .bank
                            .get()
                            .wrapping_mul(16)
                            .wrapping_add(self.candidate.get()),
                        samples: 1,
                        clear_tone_after_ready: self.request.clear_tone_after_ready,
                    }))
                };
            }
            (
                TxCapSearchStep::Measure(mut transition),
                PhyTxCapSearchCompletion::ToneSar(completion),
            ) => {
                transition
                    .advance(completion)
                    .map_err(|_| PhyTxCapSearchTransitionError::WrongCompletion)?;
                match transition.action() {
                    PhyToneSarAction::Complete(outcome) => {
                        if outcome.sample > self.best_sample {
                            self.best_sample = outcome.sample;
                            *self.bank.slot(&mut self.best) = self.candidate;
                        }
                        match self.candidate.previous() {
                            None => {
                                self.step = TxCapSearchStep::WriteBest;
                            }
                            Some(candidate) => {
                                self.candidate = candidate;
                                self.step = TxCapSearchStep::WriteCandidate;
                            }
                        }
                    }
                    PhyToneSarAction::Failed(failure) => {
                        self.step =
                            TxCapSearchStep::Failed(PhyTxCapSearchFailure::ToneSar(failure));
                    }
                    _ => self.step = TxCapSearchStep::Measure(transition),
                }
            }
            (TxCapSearchStep::WriteBest, PhyTxCapSearchCompletion::FieldWritten) => {
                if let Some(bank) = self.bank.next() {
                    self.bank = bank;
                    self.candidate = tx_cap_max(bank);
                    self.best_sample = 0;
                    self.step = TxCapSearchStep::WriteCandidate;
                } else {
                    self.step = TxCapSearchStep::StopTone;
                }
            }
            (
                TxCapSearchStep::StopTone,
                PhyTxCapSearchCompletion::ToneConfigured {
                    selector,
                    attenuation,
                    enabled: false,
                },
            ) if selector == self.request.tone_selector
                && attenuation == self.request.attenuation =>
            {
                self.step = TxCapSearchStep::Complete(PhyTxCapSearchOutcome {
                    capacitance: {
                        let [low, high] = self.best;
                        [low.get(), high.get()]
                    },
                });
            }
            (TxCapSearchStep::Complete(_), _) | (TxCapSearchStep::Failed(_), _) => {
                return Err(PhyTxCapSearchTransitionError::AlreadyComplete);
            }
            _ => return Err(PhyTxCapSearchTransitionError::WrongCompletion),
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyTxCapParameters {
    pub crystal_selector: u8,
    pub environment: PhyTxCalibrationParameters,
    pub clear_tone_after_ready: bool,
    pub reference_codes: [i16; 2],
    pub power_offset: i16,
    pub initial_attenuation: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyTxCapOutcome {
    pub capacitance: [u8; 6],
    pub attenuation: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxCapFailure {
    Environment(PhyTxCalibrationEnvironmentFailure),
    /// A channel's table frequency; the record keeps
    /// [`crate::record::WaitSite::TxCapFrequency`].
    Rfpll(PhyFault),
    ToneSar(PhyToneSarFailure),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxCapAction {
    Environment(PhyTxCalibrationEnvironmentAction),
    /// A channel's table frequency, whole: its driver runs
    /// [`crate::analog::rfpll::set_table_frequency`].
    Rfpll(TableFrequency),
    /// A capacitance field, one write, whole.
    WriteField(crate::analog::i2c::FieldValue),
    Attenuation(PhyPowerAttenuationAction),
    Search(PhyTxCapSearchAction),
    Complete(PhyTxCapOutcome),
    Failed(PhyTxCapFailure),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxCapCompletion {
    Environment(PhyTxCalibrationEnvironmentCompletion),
    Rfpll(Result<(), PhyFault>),
    FieldWritten,
    Attenuation(PhyPowerAttenuationCompletion),
    Search(PhyTxCapSearchCompletion),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxCapTransitionError {
    WrongCompletion,
    AlreadyComplete,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
enum TxCapTerminal {
    Complete,
    Failed(PhyTxCapFailure),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
enum TxCapStep {
    Enter(PhyTxCalibrationEnvironmentTransition),
    Rfpll,
    SetLow,
    SetHigh,
    Attenuation(PhyPowerAttenuationTransition),
    Search(PhyTxCapSearchTransition),
    Exit {
        terminal: TxCapTerminal,
        transition: PhyTxCalibrationEnvironmentTransition,
    },
    Complete,
    Failed(PhyTxCapFailure),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub struct PhyTxCapTransition {
    parameters: PhyTxCapParameters,
    step: TxCapStep,
    channel: TxCapChannel,
    attenuation: u8,
    /// The low and high capacitance of each channel.
    capacitance: [[u8; 2]; TX_CAP_CHANNELS.len()],
}

#[cfg(test)]
impl PhyTxCapTransition {
    #[cfg(test)]
    pub const fn new(parameters: PhyTxCapParameters) -> Self {
        Self {
            parameters,
            step: TxCapStep::Enter(PhyTxCalibrationEnvironmentTransition::enter(
                parameters.environment,
            )),
            channel: Ordinal::FIRST,
            attenuation: parameters.initial_attenuation,
            capacitance: [[0; 2]; TX_CAP_CHANNELS.len()],
        }
    }

    #[cfg(test)]
    fn exit(&mut self, terminal: TxCapTerminal) {
        self.step = TxCapStep::Exit {
            terminal,
            transition: PhyTxCalibrationEnvironmentTransition::exit(self.parameters.environment),
        };
    }

    #[cfg(test)]
    fn fail(&mut self, failure: PhyTxCapFailure) {
        self.exit(TxCapTerminal::Failed(failure));
    }

    #[cfg(test)]
    pub const fn action(self) -> PhyTxCapAction {
        match self.step {
            TxCapStep::Enter(transition) | TxCapStep::Exit { transition, .. } => {
                PhyTxCapAction::Environment(transition.action())
            }
            TxCapStep::Rfpll => PhyTxCapAction::Rfpll(self.channel.at(&TX_CAP_CHANNELS)),
            TxCapStep::SetLow => PhyTxCapAction::WriteField(routed!(
                analog_i2c::txrf::tx_capacitor_low::TX_CAPACITOR_LOW,
                7
            )),
            TxCapStep::SetHigh => PhyTxCapAction::WriteField(routed!(
                analog_i2c::txrf::tx_capacitor_low::TX_CAPACITOR_HIGH,
                13
            )),
            TxCapStep::Attenuation(transition) => PhyTxCapAction::Attenuation(transition.action()),
            TxCapStep::Search(transition) => PhyTxCapAction::Search(transition.action()),
            TxCapStep::Complete => PhyTxCapAction::Complete(PhyTxCapOutcome {
                capacitance: flat_capacitance(self.capacitance),
                attenuation: self.attenuation,
            }),
            TxCapStep::Failed(failure) => PhyTxCapAction::Failed(failure),
        }
    }

    #[cfg(test)]
    pub fn advance(
        &mut self,
        completion: PhyTxCapCompletion,
    ) -> Result<(), PhyTxCapTransitionError> {
        match (self.step, completion) {
            (TxCapStep::Enter(mut transition), PhyTxCapCompletion::Environment(completion)) => {
                transition
                    .advance(completion)
                    .map_err(|_| PhyTxCapTransitionError::WrongCompletion)?;
                match transition.action() {
                    PhyTxCalibrationEnvironmentAction::Complete(
                        PhyTxCalibrationEnvironment::Debug,
                    ) => {
                        self.step = TxCapStep::Rfpll;
                    }
                    PhyTxCalibrationEnvironmentAction::Failed(failure) => {
                        self.fail(PhyTxCapFailure::Environment(failure));
                    }
                    _ => self.step = TxCapStep::Enter(transition),
                }
            }
            (TxCapStep::Rfpll, PhyTxCapCompletion::Rfpll(result)) => match result {
                Ok(()) => self.step = TxCapStep::SetLow,
                Err(fault) => self.fail(PhyTxCapFailure::Rfpll(fault)),
            },
            (TxCapStep::SetLow, PhyTxCapCompletion::FieldWritten) => {
                self.step = TxCapStep::SetHigh;
            }
            (TxCapStep::SetHigh, PhyTxCapCompletion::FieldWritten) => {
                self.step = if self.channel == Ordinal::FIRST {
                    TxCapStep::Attenuation(PhyPowerAttenuationTransition::new(
                        PhyPowerAttenuationRequest {
                            tone_selector: 0x80,
                            initial_attenuation: self.attenuation,
                            target_power: 0x28,
                            power_offset: self.parameters.power_offset,
                            reference_codes: self.parameters.reference_codes,
                        },
                    ))
                } else {
                    TxCapStep::Search(PhyTxCapSearchTransition::new(PhyTxCapSearchRequest {
                        tone_selector: 0x80,
                        attenuation: self.attenuation,
                        clear_tone_after_ready: self.parameters.clear_tone_after_ready,
                    }))
                };
            }
            (
                TxCapStep::Attenuation(mut transition),
                PhyTxCapCompletion::Attenuation(completion),
            ) => {
                transition
                    .advance(completion)
                    .map_err(|_| PhyTxCapTransitionError::WrongCompletion)?;
                match transition.action() {
                    PhyPowerAttenuationAction::Complete(outcome) => {
                        self.attenuation = outcome.attenuation;
                        self.step = TxCapStep::Search(PhyTxCapSearchTransition::new(
                            PhyTxCapSearchRequest {
                                tone_selector: 0x80,
                                attenuation: self.attenuation,
                                clear_tone_after_ready: self.parameters.clear_tone_after_ready,
                            },
                        ));
                    }
                    PhyPowerAttenuationAction::Failed(failure) => {
                        self.fail(PhyTxCapFailure::ToneSar(failure));
                    }
                    _ => self.step = TxCapStep::Attenuation(transition),
                }
            }
            (TxCapStep::Search(mut transition), PhyTxCapCompletion::Search(completion)) => {
                transition
                    .advance(completion)
                    .map_err(|_| PhyTxCapTransitionError::WrongCompletion)?;
                match transition.action() {
                    PhyTxCapSearchAction::Complete(outcome) => {
                        *self.channel.slot(&mut self.capacitance) = outcome.capacitance;
                        match self.channel.next() {
                            None => self.exit(TxCapTerminal::Complete),
                            Some(channel) => {
                                self.channel = channel;
                                self.step = TxCapStep::Rfpll;
                            }
                        }
                    }
                    PhyTxCapSearchAction::Failed(PhyTxCapSearchFailure::ToneSar(failure)) => {
                        self.fail(PhyTxCapFailure::ToneSar(failure));
                    }
                    _ => self.step = TxCapStep::Search(transition),
                }
            }
            (
                TxCapStep::Exit {
                    terminal,
                    mut transition,
                },
                PhyTxCapCompletion::Environment(completion),
            ) => {
                transition
                    .advance(completion)
                    .map_err(|_| PhyTxCapTransitionError::WrongCompletion)?;
                match transition.action() {
                    PhyTxCalibrationEnvironmentAction::Complete(
                        PhyTxCalibrationEnvironment::Work,
                    ) => {
                        self.step = match terminal {
                            TxCapTerminal::Complete => TxCapStep::Complete,
                            TxCapTerminal::Failed(failure) => TxCapStep::Failed(failure),
                        };
                    }
                    PhyTxCalibrationEnvironmentAction::Failed(failure) => {
                        self.step = TxCapStep::Failed(PhyTxCapFailure::Environment(failure));
                    }
                    _ => {
                        self.step = TxCapStep::Exit {
                            terminal,
                            transition,
                        };
                    }
                }
            }
            (TxCapStep::Complete, _) | (TxCapStep::Failed(_), _) => {
                return Err(PhyTxCapTransitionError::AlreadyComplete);
            }
            _ => return Err(PhyTxCapTransitionError::WrongCompletion),
        }
        Ok(())
    }
}

/// The longest [`enter_tx_calibration`] spins: its fifteen force tests,
/// each at its longest; the rest are writes.
#[cfg(test)]
pub(crate) const ENTER_TX_CALIBRATION_BOUND: oer_portable_time::Duration =
    oer_portable_time::Duration::from_micros(
        TX_DEBUG_PBUS_COUNT as u64 * crate::analog::pbus::FORCE_TEST_BOUND.as_micros(),
    );

/// The longest [`exit_tx_calibration`] spins: its seven force tests, each
/// at its longest, and the work mode's two settles.
#[cfg(test)]
pub(crate) const EXIT_TX_CALIBRATION_BOUND: oer_portable_time::Duration =
    oer_portable_time::Duration::from_micros(
        TX_WORK_PBUS_COUNT as u64 * crate::analog::pbus::FORCE_TEST_BOUND.as_micros() + 1 + 2,
    );

/// The force tests of the environment's entry ([`tx_debug_pbus`]).
const TX_DEBUG_PBUS_COUNT: u8 = 15;
/// The force tests of its exit ([`tx_work_pbus`]).
const TX_WORK_PBUS_COUNT: u8 = 7;

/// PBUS in its debug mode and the fifteen force tests of the TX
/// calibration's entry ([`tx_debug_pbus`]).
///
/// # Errors
///
/// [`PhyFault::Pbus`]: a force test ran out; the tests after it do not
/// run and the record keeps its command and `site`.
pub(crate) fn enter_debug<
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyContext,
    parameters: PhyTxCalibrationParameters,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<(), PhyFault> {
    oer_chips_family_radio_phy::pbus::configure_debug_mode(
        &mut oer_chips_esp32s31_hal::radio::phy::pbus::port(registers),
    );
    for index in 0..TX_DEBUG_PBUS_COUNT {
        crate::analog::pbus::force(
            counter,
            registers,
            tx_debug_pbus(index, parameters),
            record,
            site,
        )?;
    }
    Ok(())
}

/// The calibration path on: the TX clock, the power detector and its
/// calibration mode.
pub(crate) fn calibration_path_on(
    registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyContext,
) {
    use oer_chips_esp32s31_hal::radio::phy::{pbus, power_detector};
    pbus::configure_tx_clock(registers, PhyClockPair::Enabled);
    power_detector::configure_enabled(registers);
    power_detector::configure_calibration_mode(registers);
}

/// The calibration path off: the tone stopped, the TX clock off, then the
/// seven force tests of the exit ([`tx_work_pbus`]). Every write runs; the
/// answer is the first force test that ran out, none when every one ended,
/// each one that ran out in the record at `site`.
pub(crate) fn calibration_path_off<
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyContext,
    parameters: PhyTxCalibrationParameters,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Option<PhyFault> {
    crate::hardware::stop_phy_power_detector_tone(registers);
    oer_chips_esp32s31_hal::radio::phy::pbus::configure_tx_clock(registers, PhyClockPair::Disabled);
    let mut first = None;
    for index in 0..TX_WORK_PBUS_COUNT {
        if let Err(fault) = crate::analog::pbus::force(
            counter,
            registers,
            tx_work_pbus(index, parameters),
            record,
            site,
        ) {
            first = first.or(Some(fault));
        }
    }
    first
}

/// The TX calibration's environment entered, whole: [`enter_debug`], then
/// [`calibration_path_on`].
///
/// SOURCE: libphy `phy_tx_cal` family, the entry its leaves share
/// (`phy_tx_cap_init`, `phy_tx_pwctrl_init`, `phy_txdc_cal_pwdet_init`).
///
/// # Errors
///
/// [`PhyFault::Pbus`]: a force test ran out; what follows it is not
/// written and the record keeps its command and `site`.
pub(crate) fn enter_tx_calibration<
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyContext,
    parameters: PhyTxCalibrationParameters,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<(), PhyFault> {
    enter_debug(counter, registers, parameters, record, site)?;
    calibration_path_on(registers);
    Ok(())
}

/// The TX calibration's environment left, whole: [`calibration_path_off`],
/// then PBUS back in its work mode with its pulse
/// ([`crate::analog::pbus::work_mode`]). Every write runs; the answer is
/// the path's.
pub(crate) fn exit_tx_calibration<
    D: crate::executor::wait::PhyShortDelay,
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyContext,
    parameters: PhyTxCalibrationParameters,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Option<PhyFault> {
    let first = calibration_path_off(counter, registers, parameters, record, site);
    crate::analog::pbus::work_mode::<D, K>(counter, registers);
    first
}

/// PBUS in its debug mode with the entry's force tests, a level run by
/// [`crate::scope::within`]: [`enter_debug`] its set-up, the work mode
/// with its pulse its take-down, which cannot fail.
pub(crate) struct PbusDebug<'a, D, K: ?Sized, R> {
    counter: &'a K,
    registers: &'a mut R,
    record: &'a mut crate::record::PhyRecord,
    parameters: PhyTxCalibrationParameters,
    site: crate::record::WaitSite,
    delay: core::marker::PhantomData<D>,
}

impl<'a, D, K: ?Sized, R> PbusDebug<'a, D, K, R> {
    pub(crate) fn new(
        counter: &'a K,
        registers: &'a mut R,
        record: &'a mut crate::record::PhyRecord,
        parameters: PhyTxCalibrationParameters,
        site: crate::record::WaitSite,
    ) -> Self {
        Self {
            counter,
            registers,
            record,
            parameters,
            site,
            delay: core::marker::PhantomData,
        }
    }

    /// The registers and the record, lent to the level's body.
    pub(crate) fn parts(&mut self) -> (&mut R, &mut crate::record::PhyRecord) {
        (self.registers, self.record)
    }
}

impl<
    D: crate::executor::wait::PhyShortDelay,
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
    R: oer_chips_esp32s31_hal::system::owner::SharedPhyContext,
> crate::scope::Level for PbusDebug<'_, D, K, R>
{
    fn set_up(&mut self) -> Result<(), PhyFault> {
        enter_debug(
            self.counter,
            self.registers,
            self.parameters,
            self.record,
            self.site,
        )
    }

    fn take_down(&mut self) -> Option<PhyFault> {
        crate::analog::pbus::work_mode::<D, K>(self.counter, self.registers);
        None
    }
}

/// The calibration path, a level run by [`crate::scope::within`] inside
/// [`PbusDebug`]: [`calibration_path_on`] its set-up, which cannot fail,
/// [`calibration_path_off`] its take-down.
pub(crate) struct CalibrationPath<'a, K: ?Sized, R> {
    counter: &'a K,
    registers: &'a mut R,
    record: &'a mut crate::record::PhyRecord,
    parameters: PhyTxCalibrationParameters,
    site: crate::record::WaitSite,
}

impl<'a, K: ?Sized, R> CalibrationPath<'a, K, R> {
    pub(crate) fn new(
        counter: &'a K,
        registers: &'a mut R,
        record: &'a mut crate::record::PhyRecord,
        parameters: PhyTxCalibrationParameters,
        site: crate::record::WaitSite,
    ) -> Self {
        Self {
            counter,
            registers,
            record,
            parameters,
            site,
        }
    }

    /// The registers and the record, lent to the level's body.
    pub(crate) fn parts(&mut self) -> (&mut R, &mut crate::record::PhyRecord) {
        (self.registers, self.record)
    }
}

impl<
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
    R: oer_chips_esp32s31_hal::system::owner::SharedPhyContext,
> crate::scope::Level for CalibrationPath<'_, K, R>
{
    fn set_up(&mut self) -> Result<(), PhyFault> {
        calibration_path_on(self.registers);
        Ok(())
    }

    fn take_down(&mut self) -> Option<PhyFault> {
        calibration_path_off(
            self.counter,
            self.registers,
            self.parameters,
            self.record,
            self.site,
        )
    }
}

/// The TX calibration's environment, a level run by
/// [`crate::scope::within`]: [`enter_tx_calibration`] its set-up,
/// [`exit_tx_calibration`] its take-down, whose force tests are recorded
/// at [`crate::record::WaitSite::TxCalibrationEnvironment`].
pub(crate) struct TxCalibration<'a, D, K: ?Sized, R> {
    counter: &'a K,
    registers: &'a mut R,
    record: &'a mut crate::record::PhyRecord,
    parameters: PhyTxCalibrationParameters,
    delay: core::marker::PhantomData<D>,
}

impl<'a, D, K: ?Sized, R> TxCalibration<'a, D, K, R> {
    pub(crate) fn new(
        counter: &'a K,
        registers: &'a mut R,
        record: &'a mut crate::record::PhyRecord,
        parameters: PhyTxCalibrationParameters,
    ) -> Self {
        Self {
            counter,
            registers,
            record,
            parameters,
            delay: core::marker::PhantomData,
        }
    }

    /// The registers and the record, lent to the level's body.
    pub(crate) fn parts(&mut self) -> (&mut R, &mut crate::record::PhyRecord) {
        (self.registers, self.record)
    }
}

impl<
    D: crate::executor::wait::PhyShortDelay,
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
    R: oer_chips_esp32s31_hal::system::owner::SharedPhyContext,
> crate::scope::Level for TxCalibration<'_, D, K, R>
{
    fn set_up(&mut self) -> Result<(), PhyFault> {
        enter_tx_calibration(
            self.counter,
            self.registers,
            self.parameters,
            self.record,
            crate::record::WaitSite::TxCalibrationEnvironment,
        )
    }

    fn take_down(&mut self) -> Option<PhyFault> {
        exit_tx_calibration::<D, K>(
            self.counter,
            self.registers,
            self.parameters,
            self.record,
            crate::record::WaitSite::TxCalibrationEnvironment,
        )
    }
}

/// The two tone conversions of an attenuation's or a point's measurement.
const TWO_SAMPLES: core::num::NonZeroU8 = match core::num::NonZeroU8::new(2) {
    Some(samples) => samples,
    None => panic!("two is not zero"),
};

/// The one tone conversion of a capacitance candidate.
const ONE_SAMPLE: core::num::NonZeroU8 = core::num::NonZeroU8::MIN;

/// The arm a request's flag names: cleared after ready when it is set.
pub(crate) const fn tone_arm(clear_tone_after_ready: bool) -> crate::tx::sar::ToneArm {
    if clear_tone_after_ready {
        crate::tx::sar::ToneArm::Cleared
    } else {
        crate::tx::sar::ToneArm::Kept
    }
}

/// The longest [`power_attenuation`] spins: its iterations, each two tone
/// conversions; the tone's writes are writes.
#[cfg(test)]
pub(crate) const POWER_ATTENUATION_BOUND: oer_portable_time::Duration =
    oer_portable_time::Duration::from_micros(
        PHY_POWER_ATTENUATION_MAX_ITERATIONS as u64
            * 2
            * crate::tx::sar::TONE_CONVERSION_BOUND.as_micros(),
    );

/// `phy_get_power_atten`, whole: up to
/// [`PHY_POWER_ATTENUATION_MAX_ITERATIONS`] of the tone at an attenuation
/// and two tone conversions, the attenuation moved by the measured power's
/// error until it lies within ±3.
///
/// SOURCE: rev0 ROM `phy_get_power_atten`, size 278 bytes.
///
/// # Errors
///
/// [`PhyFault::SarReady`]: a conversion's poll never saw ready; the
/// record keeps `site`.
pub(crate) fn power_attenuation<
    D: crate::executor::wait::PhyShortDelay,
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyAccess,
    request: PhyPowerAttenuationRequest,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<PhyPowerAttenuationOutcome, PhyFault> {
    let mut attenuation = i16::from(request.initial_attenuation);
    let mut previous_attenuation = 0_i16;
    let mut previous_power = 0_i16;
    let mut iteration = 0_u8;
    loop {
        crate::hardware::configure_phy_power_control_tone(
            registers,
            request.tone_selector,
            attenuation as u8,
        );
        let sample = crate::tx::sar::tone_sar::<D, K>(
            counter,
            registers,
            TWO_SAMPLES,
            crate::tx::sar::ReadyPoll::Tone,
            crate::tx::sar::ToneArm::Kept,
            record,
            site,
        )?;
        let power = phy_tx_power_db(sample, request.reference_codes, request.power_offset) >> 2;
        let error = power.wrapping_sub(request.target_power);
        if iteration != 0 && previous_attenuation < attenuation && previous_power < power {
            attenuation = previous_attenuation.wrapping_sub(20);
        }
        let output = attenuation;
        if (-3..=3).contains(&error) {
            return Ok(PhyPowerAttenuationOutcome {
                attenuation: output as u8,
                iterations: iteration.wrapping_add(1),
            });
        }
        let delta = if error < 1 {
            error.wrapping_mul(3) / 4
        } else {
            error
        };
        let next = output.wrapping_add(delta).clamp(0, 120);
        previous_attenuation = output;
        previous_power = power;
        attenuation = next;
        iteration = iteration.wrapping_add(1);
        if iteration == PHY_POWER_ATTENUATION_MAX_ITERATIONS {
            return Ok(PhyPowerAttenuationOutcome {
                attenuation: next as u8,
                iterations: iteration,
            });
        }
    }
}

/// The candidates of the capacitance search, both banks: 8 and 14.
#[cfg(test)]
const TX_CAP_CANDIDATES: u64 = 8 + 14;

/// The longest one field write waits: its four observation settles.
#[cfg(test)]
const TX_CAP_FIELD_WRITE_MICROS: u64 =
    crate::analog::i2c::FIELD_WRITE_WAITS * crate::executor::wait::poll::OBSERVATION_MICROS;

/// The longest [`tx_cap_search`] spins: each candidate's field write and
/// conversion, each bank's best written.
#[cfg(test)]
pub(crate) const TX_CAP_SEARCH_BOUND: oer_portable_time::Duration =
    oer_portable_time::Duration::from_micros(
        TX_CAP_CANDIDATES
            * (TX_CAP_FIELD_WRITE_MICROS + crate::tx::sar::TONE_CONVERSION_BOUND.as_micros())
            + 2 * TX_CAP_FIELD_WRITE_MICROS,
    );

/// The capacitance search of one channel, whole: the tone at the request's
/// attenuation; for each bank, every candidate from its largest down
/// written and measured by one tone conversion, the one of the largest
/// sample written last; then the tone stopped.
///
/// SOURCE: libphy `phy_tx_cap_init`'s search, as `PhyTxCapSearchTransition`
/// recovered it.
///
/// # Errors
///
/// [`PhyFault::AnalogBus`]: a field write's wait ran out, the record keeps
/// its byte and [`crate::record::WaitSite::TxCalibrationField`];
/// [`PhyFault::SarReady`]: a conversion never saw ready, the record keeps
/// `site`. The tone is not stopped: the environment's take-down stops it.
pub(crate) fn tx_cap_search<
    D: crate::executor::wait::PhyShortDelay,
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyAccess,
    request: PhyTxCapSearchRequest,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<PhyTxCapSearchOutcome, PhyFault> {
    crate::hardware::configure_phy_power_control_tone(
        registers,
        request.tone_selector,
        request.attenuation,
    );
    let mut capacitance = [0_u8; 2];
    let mut bank = Some(TxCapBank::FIRST);
    while let Some(this) = bank {
        let writes = this.at(&TX_CAP_WRITES);
        let mut best = tx_cap_max(this);
        let mut best_sample = 0_u16;
        let mut candidate = Some(tx_cap_max(this));
        while let Some(value) = candidate {
            crate::analog::i2c::write_field(
                counter,
                registers,
                value.at(&writes),
                record,
                crate::record::WaitSite::TxCalibrationField,
            )?;
            let sample = crate::tx::sar::tone_sar::<D, K>(
                counter,
                registers,
                ONE_SAMPLE,
                crate::tx::sar::ReadyPoll::Tone,
                tone_arm(request.clear_tone_after_ready),
                record,
                site,
            )?;
            if sample > best_sample {
                best_sample = sample;
                best = value;
            }
            candidate = value.previous();
        }
        crate::analog::i2c::write_field(
            counter,
            registers,
            best.at(&writes),
            record,
            crate::record::WaitSite::TxCalibrationField,
        )?;
        *this.slot(&mut capacitance) = best.get();
        bank = this.next();
    }
    crate::hardware::stop_phy_power_detector_tone(registers);
    Ok(PhyTxCapSearchOutcome { capacitance })
}

/// `phy_tx_cap_init`, whole: in the TX calibration's environment
/// ([`TxCalibration`]), for each of channels 1, 6 and 11 its table
/// frequency, the capacitance's two fields set to their largest, on the
/// first channel the attenuation ([`power_attenuation`]), then the
/// channel's search ([`tx_cap_search`]).
///
/// # Errors
///
/// [`PhyFault::Pbus`]: a force test of the environment ran out;
/// [`PhyFault::FrequencyReady`] or [`PhyFault::AnalogBus`]: a channel's
/// table frequency or a field write; [`PhyFault::SarReady`]: a conversion,
/// the record keeping `site`. The environment is left on every way out.
pub(crate) fn tx_cap<
    D: crate::executor::wait::PhyShortDelay,
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyContext,
    parameters: PhyTxCapParameters,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<PhyTxCapOutcome, PhyFault> {
    crate::scope::within(
        TxCalibration::<D, K, _>::new(counter, registers, record, parameters.environment),
        |environment| {
            let (registers, record) = environment.parts();
            let mut attenuation = parameters.initial_attenuation;
            let mut capacitance = [[0_u8; 2]; TX_CAP_CHANNELS.len()];
            let mut channel = Some(TxCapChannel::FIRST);
            while let Some(this) = channel {
                crate::analog::rfpll::set_table_frequency::<D, K>(
                    counter,
                    registers,
                    this.at(&TX_CAP_CHANNELS),
                    record,
                    crate::record::WaitSite::TxCapFrequency,
                )?;
                for largest in [
                    routed!(analog_i2c::txrf::tx_capacitor_low::TX_CAPACITOR_LOW, 7),
                    routed!(analog_i2c::txrf::tx_capacitor_low::TX_CAPACITOR_HIGH, 13),
                ] {
                    crate::analog::i2c::write_field(
                        counter,
                        registers,
                        largest,
                        record,
                        crate::record::WaitSite::TxCalibrationField,
                    )?;
                }
                if this == TxCapChannel::FIRST {
                    attenuation = power_attenuation::<D, K>(
                        counter,
                        registers,
                        PhyPowerAttenuationRequest {
                            tone_selector: 0x80,
                            initial_attenuation: attenuation,
                            target_power: 0x28,
                            power_offset: parameters.power_offset,
                            reference_codes: parameters.reference_codes,
                        },
                        record,
                        site,
                    )?
                    .attenuation;
                }
                *this.slot(&mut capacitance) = tx_cap_search::<D, K>(
                    counter,
                    registers,
                    PhyTxCapSearchRequest {
                        tone_selector: 0x80,
                        attenuation,
                        clear_tone_after_ready: parameters.clear_tone_after_ready,
                    },
                    record,
                    site,
                )?
                .capacitance;
                channel = this.next();
            }
            Ok(PhyTxCapOutcome {
                capacitance: flat_capacitance(capacitance),
                attenuation,
            })
        },
    )
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyPowerAttenuationBindingError {
    NotDirectMmio,
}

/// The actions this binding admits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PhyPowerAttenuationMmioAction {
    ConfigureTone {
        iteration: u8,
        selector: u16,
        attenuation: u8,
    },
}

#[derive(Debug, Eq, PartialEq)]
pub struct PhyPowerAttenuationMmioBinding {
    action: PhyPowerAttenuationMmioAction,
}

impl PhyPowerAttenuationMmioBinding {
    pub fn new(action: PhyPowerAttenuationAction) -> Result<Self, PhyPowerAttenuationBindingError> {
        let action = match action {
            PhyPowerAttenuationAction::ConfigureTone {
                iteration,
                selector,
                attenuation,
            } => PhyPowerAttenuationMmioAction::ConfigureTone {
                iteration,
                selector,
                attenuation,
            },
            _ => return Err(PhyPowerAttenuationBindingError::NotDirectMmio),
        };
        Ok(Self { action })
    }

    pub fn execute_target(
        self,
        registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyContext,
    ) -> PhyPowerAttenuationCompletion {
        match self.action {
            PhyPowerAttenuationMmioAction::ConfigureTone {
                iteration,
                selector,
                attenuation,
            } => {
                crate::hardware::configure_phy_power_control_tone(registers, selector, attenuation);
                PhyPowerAttenuationCompletion::ToneConfigured {
                    iteration,
                    selector,
                    attenuation,
                }
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyToneSarBindingError {
    NotDirectMmio,
}

/// The actions this binding admits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PhyToneSarMmioAction {
    ArmTone { measurement: u8, sample: u8 },
    TriggerSar { measurement: u8, sample: u8 },
    PollReady { measurement: u8, sample: u8 },
    ClearTone { measurement: u8, sample: u8 },
    ReadSar { measurement: u8, sample: u8 },
}

#[derive(Debug, Eq, PartialEq)]
pub struct PhyToneSarMmioBinding {
    action: PhyToneSarMmioAction,
}

impl PhyToneSarMmioBinding {
    pub fn new(action: PhyToneSarAction) -> Result<Self, PhyToneSarBindingError> {
        let action = match action {
            PhyToneSarAction::ArmTone {
                measurement,
                sample,
            } => PhyToneSarMmioAction::ArmTone {
                measurement,
                sample,
            },
            PhyToneSarAction::TriggerSar {
                measurement,
                sample,
            } => PhyToneSarMmioAction::TriggerSar {
                measurement,
                sample,
            },
            PhyToneSarAction::PollReady {
                measurement,
                sample,
            } => PhyToneSarMmioAction::PollReady {
                measurement,
                sample,
            },
            PhyToneSarAction::ClearTone {
                measurement,
                sample,
            } => PhyToneSarMmioAction::ClearTone {
                measurement,
                sample,
            },
            PhyToneSarAction::ReadSar {
                measurement,
                sample,
            } => PhyToneSarMmioAction::ReadSar {
                measurement,
                sample,
            },
            _ => return Err(PhyToneSarBindingError::NotDirectMmio),
        };
        Ok(Self { action })
    }

    pub fn execute_target(
        self,
        registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyAccess,
    ) -> PhyToneSarCompletion {
        match self.action {
            PhyToneSarMmioAction::ArmTone {
                measurement,
                sample,
            } => {
                crate::hardware::arm_phy_power_detector_tone(registers);
                PhyToneSarCompletion::ToneArmed {
                    measurement,
                    sample,
                }
            }
            PhyToneSarMmioAction::TriggerSar {
                measurement,
                sample,
            } => {
                oer_chips_esp32s31_hal::radio::phy::power_detector::trigger_sar(registers);
                PhyToneSarCompletion::SarTriggered {
                    measurement,
                    sample,
                }
            }
            PhyToneSarMmioAction::PollReady {
                measurement,
                sample,
            } => PhyToneSarCompletion::ReadySampled {
                measurement,
                sample,
                ready: oer_chips_esp32s31_hal::radio::phy::power_detector::sample_ready(registers),
            },
            PhyToneSarMmioAction::ClearTone {
                measurement,
                sample,
            } => {
                crate::hardware::clear_phy_power_detector_tone_arm(registers);
                PhyToneSarCompletion::ToneCleared {
                    measurement,
                    sample,
                }
            }
            PhyToneSarMmioAction::ReadSar {
                measurement,
                sample,
            } => PhyToneSarCompletion::SarRead {
                measurement,
                sample,
                value: oer_chips_esp32s31_hal::radio::phy::power_detector::sample_sar(registers),
            },
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyTxCalibrationBindingError {
    NotDirectMmio,
}

/// The actions this binding admits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PhyTxCalibrationEnvironmentMmioAction {
    ConfigurePbusDebugMode,
    ConfigureTxClock { state: PhyClockPair },
    ConfigurePowerDetector,
    ConfigureCalibrationMode,
    StopTone,
    ConfigurePbusWorkMode,
    ConfigurePbusWorkModePulse,
    ClearPbusWorkModePulse,
}

/// Non-cloneable direct-MMIO token for entering or leaving TX calibration.
/// PBus force commands and both one-microsecond intervals stay separately
/// bound to the async executor.
#[derive(Debug, Eq, PartialEq)]
pub struct PhyTxCalibrationEnvironmentMmioBinding {
    action: PhyTxCalibrationEnvironmentMmioAction,
}

impl PhyTxCalibrationEnvironmentMmioBinding {
    pub fn new(
        action: PhyTxCalibrationEnvironmentAction,
    ) -> Result<Self, PhyTxCalibrationBindingError> {
        let action = match action {
            PhyTxCalibrationEnvironmentAction::ConfigurePbusDebugMode => {
                PhyTxCalibrationEnvironmentMmioAction::ConfigurePbusDebugMode
            }
            PhyTxCalibrationEnvironmentAction::ConfigureTxClock { state } => {
                PhyTxCalibrationEnvironmentMmioAction::ConfigureTxClock { state }
            }
            PhyTxCalibrationEnvironmentAction::ConfigurePowerDetector => {
                PhyTxCalibrationEnvironmentMmioAction::ConfigurePowerDetector
            }
            PhyTxCalibrationEnvironmentAction::ConfigureCalibrationMode => {
                PhyTxCalibrationEnvironmentMmioAction::ConfigureCalibrationMode
            }
            PhyTxCalibrationEnvironmentAction::StopTone => {
                PhyTxCalibrationEnvironmentMmioAction::StopTone
            }
            PhyTxCalibrationEnvironmentAction::ConfigurePbusWorkMode => {
                PhyTxCalibrationEnvironmentMmioAction::ConfigurePbusWorkMode
            }
            PhyTxCalibrationEnvironmentAction::ConfigurePbusWorkModePulse => {
                PhyTxCalibrationEnvironmentMmioAction::ConfigurePbusWorkModePulse
            }
            PhyTxCalibrationEnvironmentAction::ClearPbusWorkModePulse => {
                PhyTxCalibrationEnvironmentMmioAction::ClearPbusWorkModePulse
            }
            _ => return Err(PhyTxCalibrationBindingError::NotDirectMmio),
        };
        Ok(Self { action })
    }

    pub fn execute_target(
        self,
        registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyContext,
    ) -> PhyTxCalibrationEnvironmentCompletion {
        match self.action {
            PhyTxCalibrationEnvironmentMmioAction::ConfigurePbusDebugMode => {
                oer_chips_family_radio_phy::pbus::configure_debug_mode(
                    &mut oer_chips_esp32s31_hal::radio::phy::pbus::port(registers),
                );
                PhyTxCalibrationEnvironmentCompletion::PbusDebugModeConfigured
            }
            PhyTxCalibrationEnvironmentMmioAction::ConfigureTxClock { state } => {
                oer_chips_esp32s31_hal::radio::phy::pbus::configure_tx_clock(registers, state);
                PhyTxCalibrationEnvironmentCompletion::TxClockConfigured { state }
            }
            PhyTxCalibrationEnvironmentMmioAction::ConfigurePowerDetector => {
                oer_chips_esp32s31_hal::radio::phy::power_detector::configure_enabled(registers);
                PhyTxCalibrationEnvironmentCompletion::PowerDetectorConfigured
            }
            PhyTxCalibrationEnvironmentMmioAction::ConfigureCalibrationMode => {
                oer_chips_esp32s31_hal::radio::phy::power_detector::configure_calibration_mode(
                    registers,
                );
                PhyTxCalibrationEnvironmentCompletion::CalibrationModeConfigured
            }
            PhyTxCalibrationEnvironmentMmioAction::StopTone => {
                crate::hardware::stop_phy_power_detector_tone(registers);
                PhyTxCalibrationEnvironmentCompletion::ToneStopped
            }
            PhyTxCalibrationEnvironmentMmioAction::ConfigurePbusWorkMode => {
                PhyTxCalibrationEnvironmentCompletion::PbusWorkModeConfigured {
                    settle_required: oer_chips_family_radio_phy::pbus::configure_work_mode(
                        &mut oer_chips_esp32s31_hal::radio::phy::pbus::port(registers),
                    ),
                }
            }
            PhyTxCalibrationEnvironmentMmioAction::ConfigurePbusWorkModePulse => {
                oer_chips_esp32s31_hal::radio::phy::agc::configure_pbus_work_mode_pulse(registers);
                PhyTxCalibrationEnvironmentCompletion::PbusWorkModePulseConfigured
            }
            PhyTxCalibrationEnvironmentMmioAction::ClearPbusWorkModePulse => {
                oer_chips_esp32s31_hal::radio::phy::agc::clear_pbus_work_mode_pulse(registers);
                PhyTxCalibrationEnvironmentCompletion::PbusWorkModePulseCleared
            }
        }
    }
}

/// The actions this binding admits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
enum PhyTxCapSearchMmioAction {
    ConfigureTone {
        selector: u16,
        attenuation: u8,
        enabled: bool,
    },
}

/// Direct tone-programming edge of the TX-capacitance search.
#[derive(Debug, Eq, PartialEq)]
#[cfg(test)]
pub struct PhyTxCapSearchMmioBinding {
    action: PhyTxCapSearchMmioAction,
}

#[cfg(test)]
impl PhyTxCapSearchMmioBinding {
    #[cfg(test)]
    pub fn new(action: PhyTxCapSearchAction) -> Result<Self, PhyTxCalibrationBindingError> {
        let action = match action {
            PhyTxCapSearchAction::ConfigureTone {
                selector,
                attenuation,
                enabled,
            } => PhyTxCapSearchMmioAction::ConfigureTone {
                selector,
                attenuation,
                enabled,
            },
            _ => return Err(PhyTxCalibrationBindingError::NotDirectMmio),
        };
        Ok(Self { action })
    }

    #[cfg(test)]
    pub fn execute_target(
        self,
        registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyAccess,
    ) -> PhyTxCapSearchCompletion {
        match self.action {
            PhyTxCapSearchMmioAction::ConfigureTone {
                selector,
                attenuation,
                enabled,
            } => {
                if enabled {
                    crate::hardware::configure_phy_power_control_tone(
                        registers,
                        selector,
                        attenuation,
                    );
                } else {
                    crate::hardware::stop_phy_power_detector_tone(registers);
                }
                PhyTxCapSearchCompletion::ToneConfigured {
                    selector,
                    attenuation,
                    enabled,
                }
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyTxCapExternalBindingError {
    UnsupportedAction,
}

/// The force test of one action: its command, and the parent's two
/// inputs, done or its wait run out.
#[derive(Debug, Eq, PartialEq)]
pub struct PhyTxCalibrationEnvironmentPbusBinding {
    transaction: ForceTest,
}

impl PhyTxCalibrationEnvironmentPbusBinding {
    pub fn new(
        action: PhyTxCalibrationEnvironmentAction,
    ) -> Result<Self, PhyTxCapExternalBindingError> {
        let PhyTxCalibrationEnvironmentAction::ForcePbus(transaction) = action else {
            return Err(PhyTxCapExternalBindingError::UnsupportedAction);
        };
        Ok(Self { transaction })
    }
}

impl crate::analog::pbus::ParentForceTest for PhyTxCalibrationEnvironmentPbusBinding {
    type Completion = PhyTxCalibrationEnvironmentCompletion;

    fn command(&self) -> crate::analog::pbus::ForceTest {
        self.transaction
    }

    fn completed(self) -> PhyTxCalibrationEnvironmentCompletion {
        PhyTxCalibrationEnvironmentCompletion::PbusCompleted(self.transaction)
    }

    fn timed_out(self) -> PhyTxCalibrationEnvironmentCompletion {
        PhyTxCalibrationEnvironmentCompletion::PbusTimedOut(self.transaction)
    }
}

#[derive(Debug, Eq, PartialEq)]
pub struct PhyTxCalibrationEnvironmentTimerBinding {
    phase: PhyTxCalibrationEnvironmentDelayPhase,
    micros: u32,
}

impl PhyTxCalibrationEnvironmentTimerBinding {
    pub fn new(
        action: PhyTxCalibrationEnvironmentAction,
    ) -> Result<Self, PhyTxCapExternalBindingError> {
        match action {
            PhyTxCalibrationEnvironmentAction::DelayMicros { phase, micros } => {
                Ok(Self { phase, micros })
            }
            _ => Err(PhyTxCapExternalBindingError::UnsupportedAction),
        }
    }

    pub const fn micros(&self) -> u32 {
        self.micros
    }

    pub const fn into_completion(self) -> PhyTxCalibrationEnvironmentCompletion {
        PhyTxCalibrationEnvironmentCompletion::DelayElapsed {
            phase: self.phase,
            micros: self.micros,
        }
    }
}

#[derive(Debug, Eq, PartialEq)]
pub enum PhyTxCalibrationEnvironmentExternalBinding {
    Mmio(PhyTxCalibrationEnvironmentMmioBinding),
    Pbus(PhyTxCalibrationEnvironmentPbusBinding),
    Timer(PhyTxCalibrationEnvironmentTimerBinding),
}

impl PhyTxCalibrationEnvironmentExternalBinding {
    pub fn lower(
        action: PhyTxCalibrationEnvironmentAction,
    ) -> Result<Self, PhyTxCapExternalBindingError> {
        if let Ok(binding) = PhyTxCalibrationEnvironmentMmioBinding::new(action) {
            return Ok(Self::Mmio(binding));
        }
        if let Ok(binding) = PhyTxCalibrationEnvironmentPbusBinding::new(action) {
            return Ok(Self::Pbus(binding));
        }
        if let Ok(binding) = PhyTxCalibrationEnvironmentTimerBinding::new(action) {
            return Ok(Self::Timer(binding));
        }
        Err(PhyTxCapExternalBindingError::UnsupportedAction)
    }
}

#[derive(Debug, Eq, PartialEq)]
pub struct PhyToneSarTimerBinding {
    measurement: u8,
    sample: u8,
    phase: PhyToneSarDelayPhase,
    micros: u32,
}

impl PhyToneSarTimerBinding {
    pub const fn phase(&self) -> PhyToneSarDelayPhase {
        self.phase
    }

    pub fn new(action: PhyToneSarAction) -> Result<Self, PhyTxCapExternalBindingError> {
        match action {
            PhyToneSarAction::DelayMicros {
                measurement,
                sample,
                phase,
                micros,
            } => Ok(Self {
                measurement,
                sample,
                phase,
                micros,
            }),
            _ => Err(PhyTxCapExternalBindingError::UnsupportedAction),
        }
    }

    pub const fn micros(&self) -> u32 {
        self.micros
    }

    pub const fn into_completion(self) -> PhyToneSarCompletion {
        PhyToneSarCompletion::DelayElapsed {
            measurement: self.measurement,
            sample: self.sample,
            phase: self.phase,
            micros: self.micros,
        }
    }
}

#[derive(Debug, Eq, PartialEq)]
pub enum PhyToneSarExternalBinding {
    Mmio(PhyToneSarMmioBinding),
    Timer(PhyToneSarTimerBinding),
}

impl PhyToneSarExternalBinding {
    pub fn lower(action: PhyToneSarAction) -> Result<Self, PhyTxCapExternalBindingError> {
        if let Ok(binding) = PhyToneSarMmioBinding::new(action) {
            return Ok(Self::Mmio(binding));
        }
        if let Ok(binding) = PhyToneSarTimerBinding::new(action) {
            return Ok(Self::Timer(binding));
        }
        Err(PhyTxCapExternalBindingError::UnsupportedAction)
    }
}

#[derive(Debug, Eq, PartialEq)]
pub enum PhyPowerAttenuationExternalBinding {
    Mmio(PhyPowerAttenuationMmioBinding),
    ToneSar(PhyToneSarExternalBinding),
}

impl PhyPowerAttenuationExternalBinding {
    pub fn lower(action: PhyPowerAttenuationAction) -> Result<Self, PhyTxCapExternalBindingError> {
        match action {
            PhyPowerAttenuationAction::ConfigureTone { .. } => {
                PhyPowerAttenuationMmioBinding::new(action)
                    .map(Self::Mmio)
                    .map_err(|_| PhyTxCapExternalBindingError::UnsupportedAction)
            }
            PhyPowerAttenuationAction::ToneSar(action) => {
                PhyToneSarExternalBinding::lower(action).map(Self::ToneSar)
            }
            PhyPowerAttenuationAction::Complete(_) | PhyPowerAttenuationAction::Failed(_) => {
                Err(PhyTxCapExternalBindingError::UnsupportedAction)
            }
        }
    }
}

#[derive(Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxCapSearchExternalBinding {
    Mmio(PhyTxCapSearchMmioBinding),
    Field(crate::analog::i2c::FieldValue),
    ToneSar(PhyToneSarExternalBinding),
}

#[cfg(test)]
impl PhyTxCapSearchExternalBinding {
    #[cfg(test)]
    pub fn lower(action: PhyTxCapSearchAction) -> Result<Self, PhyTxCapExternalBindingError> {
        match action {
            PhyTxCapSearchAction::ConfigureTone { .. } => PhyTxCapSearchMmioBinding::new(action)
                .map(Self::Mmio)
                .map_err(|_| PhyTxCapExternalBindingError::UnsupportedAction),
            PhyTxCapSearchAction::WriteField(value) => Ok(Self::Field(value)),
            PhyTxCapSearchAction::ToneSar(action) => {
                PhyToneSarExternalBinding::lower(action).map(Self::ToneSar)
            }
            PhyTxCapSearchAction::Complete(_) | PhyTxCapSearchAction::Failed(_) => {
                Err(PhyTxCapExternalBindingError::UnsupportedAction)
            }
        }
    }
}

/// Exhaustive lowering of every non-terminal `phy_tx_cap_init` action.
#[derive(Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxCapExternalBinding {
    Environment(PhyTxCalibrationEnvironmentExternalBinding),
    Rfpll(TableFrequency),
    Field(crate::analog::i2c::FieldValue),
    Attenuation(PhyPowerAttenuationExternalBinding),
    Search(PhyTxCapSearchExternalBinding),
}

#[cfg(test)]
impl PhyTxCapExternalBinding {
    #[cfg(test)]
    pub fn lower(action: PhyTxCapAction) -> Result<Self, PhyTxCapExternalBindingError> {
        match action {
            PhyTxCapAction::Environment(action) => {
                PhyTxCalibrationEnvironmentExternalBinding::lower(action).map(Self::Environment)
            }
            PhyTxCapAction::Rfpll(frequency) => Ok(Self::Rfpll(frequency)),
            PhyTxCapAction::WriteField(value) => Ok(Self::Field(value)),
            PhyTxCapAction::Attenuation(action) => {
                PhyPowerAttenuationExternalBinding::lower(action).map(Self::Attenuation)
            }
            PhyTxCapAction::Search(action) => {
                PhyTxCapSearchExternalBinding::lower(action).map(Self::Search)
            }
            PhyTxCapAction::Complete(_) | PhyTxCapAction::Failed(_) => {
                Err(PhyTxCapExternalBindingError::UnsupportedAction)
            }
        }
    }
}

#[cfg(test)]
mod tests;
