//! Rust-owned ESP32-S31 power-detector reference-code calibration.
//!
//! The required root is rev0 ROM `phy_pwdet_code_cal` at `0x2f82_b432`,
//! size 76 bytes. Its complete child graph enters PBus debug mode, configures
//! the TX calibration path, takes two four-sample SAR measurements, restores
//! the radio, stores two signed reference codes, and sets one calibrated bit
//! through the global `phy_param` pointer.
//!
//! No completion interrupt for the recovered three-bit SAR-ready field is
//! evidenced in the ROM symbol graph or public S31 material. Rust therefore
//! preserves that hardware poll. Each [`PhyPwdetReadyBinding`] consumes
//! exactly one issued identity and performs one volatile read; an outer async
//! executor decides when to issue another sample and owns the finite
//! deadline. The ROM spin loop and synchronous microsecond delays are not
//! copied.

#[cfg(test)]
use crate::analog::pbus::ForceTest;
#[cfg(test)]
use crate::analog::pbus::{PbusPath, PbusPoint, Selector};
#[cfg(test)]
use oer_chips_esp32s31_hal::types::PhyClockPair;

// Complete rev0 ROM `phy_pwdet_ref_code+0x24` and `+0x50` load `a0 = 4`
// before calling the runtime-table `phy_get_tone_sar_dout_` leaf. That leaf
// repeats `phy_pwdet_tone_start`/`phy_read_sar_dout` exactly `a0` times and
// returns the unsigned average.
pub const PHY_PWDET_SAMPLES_PER_REFERENCE: u8 = 4;

#[cfg(test)]
const ENTER_PBUS_COUNT: u8 = 15;
#[cfg(test)]
const EXIT_PBUS_COUNT: u8 = 7;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyPwdetParameters {
    pub already_calibrated: bool,
    pub pbus_tx_path_value: u8,
    pub pbus_rx_path_value: u8,
    pub dco: [u16; 4],
    pub clear_tone_after_ready: bool,
    pub reference_codes: [i16; 2],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyPwdetOutcome {
    pub reference_codes: [i16; 2],
    pub calibrated: bool,
    pub measurement_performed: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyPwdetFailure {
    PbusTimedOut(ForceTest),
    SarReadyDeadlineElapsed {
        measurement_index: u8,
        sample_index: u8,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyPwdetDelayPhase {
    ToneArmed {
        measurement_index: u8,
        sample_index: u8,
    },
    SarTriggered {
        measurement_index: u8,
        sample_index: u8,
    },
    PbusWorkMode,
    PbusWorkModePulse,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyPwdetAction {
    ConfigurePbusDebugMode,
    ForcePbus(ForceTest),
    ConfigureTxClock {
        state: PhyClockPair,
    },
    ConfigurePowerDetector,
    ConfigureCalibrationMode,
    ConfigureTone,
    WriteReferenceControl {
        value: u16,
    },
    ArmTone {
        measurement_index: u8,
        sample_index: u8,
    },
    DelayMicros {
        phase: PhyPwdetDelayPhase,
        micros: u32,
    },
    TriggerSar {
        measurement_index: u8,
        sample_index: u8,
    },
    PollSarReady {
        measurement_index: u8,
        sample_index: u8,
    },
    ClearToneArm {
        measurement_index: u8,
        sample_index: u8,
    },
    ReadSarSample {
        measurement_index: u8,
        sample_index: u8,
    },
    StopTone,
    ConfigurePbusWorkMode,
    ConfigurePbusWorkModePulse,
    ClearPbusWorkModePulse,
    Complete(PhyPwdetOutcome),
    Failed(PhyPwdetFailure),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyPwdetCompletion {
    PbusDebugModeConfigured,
    PbusCompleted(ForceTest),
    PbusTimedOut(ForceTest),
    TxClockConfigured {
        state: PhyClockPair,
    },
    PowerDetectorConfigured,
    CalibrationModeConfigured,
    ToneConfigured,
    ReferenceControlWritten {
        value: u16,
    },
    ToneArmed {
        measurement_index: u8,
        sample_index: u8,
    },
    DelayElapsed {
        phase: PhyPwdetDelayPhase,
        micros: u32,
    },
    SarTriggered {
        measurement_index: u8,
        sample_index: u8,
    },
    /// The SAR became ready after `not_ready_samples` reads that were not.
    SarReadyObserved {
        measurement_index: u8,
        sample_index: u8,
        not_ready_samples: u16,
    },
    /// The reads within the settle limit were not ready.
    SarReadyDeadlineElapsed {
        measurement_index: u8,
        sample_index: u8,
    },
    ToneArmCleared {
        measurement_index: u8,
        sample_index: u8,
    },
    SarSampled {
        measurement_index: u8,
        sample_index: u8,
        value: u16,
    },
    ToneStopped,
    PbusWorkModeConfigured {
        settle_required: bool,
    },
    PbusWorkModePulseConfigured,
    PbusWorkModePulseCleared,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyPwdetTransitionError {
    WrongCompletion,
    InvalidSarSample,
    AlreadyComplete,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
enum PhyPwdetTerminal {
    Complete(PhyPwdetOutcome),
    Failed(PhyPwdetFailure),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
enum PhyPwdetStep {
    ConfigurePbusDebugMode,
    EnterPbus {
        index: u8,
    },
    EnableTxClock,
    ConfigurePowerDetector,
    ConfigureCalibrationMode,
    ConfigureTone,
    WriteReferenceControl {
        measurement_index: u8,
    },
    ArmTone {
        measurement_index: u8,
        sample_index: u8,
        sample_sum: u32,
    },
    ArmDelay {
        measurement_index: u8,
        sample_index: u8,
        sample_sum: u32,
    },
    TriggerSar {
        measurement_index: u8,
        sample_index: u8,
        sample_sum: u32,
    },
    TriggerDelay {
        measurement_index: u8,
        sample_index: u8,
        sample_sum: u32,
    },
    PollSarReady {
        measurement_index: u8,
        sample_index: u8,
        sample_sum: u32,
    },
    ClearToneArm {
        measurement_index: u8,
        sample_index: u8,
        sample_sum: u32,
    },
    ReadSarSample {
        measurement_index: u8,
        sample_index: u8,
        sample_sum: u32,
    },
    WriteFinalReferenceControl,
    StopTone(PhyPwdetTerminal),
    DisableTxClock(PhyPwdetTerminal),
    ExitPbus {
        index: u8,
        terminal: PhyPwdetTerminal,
    },
    ConfigurePbusWorkMode(PhyPwdetTerminal),
    PbusSettleDelay(PhyPwdetTerminal),
    ConfigurePbusWorkModePulse(PhyPwdetTerminal),
    PbusPulseDelay(PhyPwdetTerminal),
    ClearPbusWorkModePulse(PhyPwdetTerminal),
    Complete(PhyPwdetOutcome),
    Failed(PhyPwdetFailure),
}

#[cfg(test)]
const fn enter_pbus_transaction(index: u8, parameters: PhyPwdetParameters) -> ForceTest {
    match index {
        0 => ForceTest::new(PbusPoint::new(Selector::Rfrx, PbusPath::First), 0x080),
        1 => ForceTest::new(PbusPoint::new(Selector::Rfrx, PbusPath::Second), 0),
        2 => ForceTest::new(PbusPoint::new(Selector::RftxA, PbusPath::Second), 0),
        3 => ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::First), 0x07c),
        4 => ForceTest::new(PbusPoint::new(Selector::DcoA, PbusPath::First), 0x100),
        5 => ForceTest::new(PbusPoint::new(Selector::DcoB, PbusPath::First), 0x100),
        6 => ForceTest::new(PbusPoint::new(Selector::DcoA, PbusPath::Second), 0x100),
        7 => ForceTest::new(PbusPoint::new(Selector::DcoB, PbusPath::Second), 0x100),
        8 => ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::Second), 0),
        9 => ForceTest::new(PbusPoint::new(Selector::RftxA, PbusPath::First), 0x00b),
        10 => ForceTest::new(
            PbusPoint::new(Selector::RftxB, PbusPath::First),
            (parameters.pbus_tx_path_value as u16).wrapping_add(0x1c0),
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

#[cfg(test)]
const fn exit_pbus_transaction(index: u8, parameters: PhyPwdetParameters) -> ForceTest {
    match index {
        0 => ForceTest::new(PbusPoint::new(Selector::RftxA, PbusPath::First), 0),
        1 => ForceTest::new(PbusPoint::new(Selector::RftxA, PbusPath::Second), 1),
        2 => ForceTest::new(PbusPoint::new(Selector::RftxB, PbusPath::First), 0),
        3 => ForceTest::new(PbusPoint::new(Selector::Rfrx, PbusPath::First), 0x040),
        4 => ForceTest::new(
            PbusPoint::new(Selector::Rfrx, PbusPath::Second),
            parameters.pbus_rx_path_value as u16,
        ),
        5 => ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::First), 0x189),
        _ => ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::Second), 0),
    }
}

#[cfg(test)]
const fn reference_control(measurement_index: u8) -> u16 {
    if measurement_index == 0 { 0 } else { 0x5555 }
}

#[cfg(test)]
const fn delay_phase(armed: bool, measurement_index: u8, sample_index: u8) -> PhyPwdetDelayPhase {
    if armed {
        PhyPwdetDelayPhase::ToneArmed {
            measurement_index,
            sample_index,
        }
    } else {
        PhyPwdetDelayPhase::SarTriggered {
            measurement_index,
            sample_index,
        }
    }
}

#[cfg(test)]
const fn terminal_after_pbus_timeout(
    terminal: PhyPwdetTerminal,
    transaction: ForceTest,
) -> PhyPwdetTerminal {
    match terminal {
        PhyPwdetTerminal::Complete(_) => {
            PhyPwdetTerminal::Failed(PhyPwdetFailure::PbusTimedOut(transaction))
        }
        failure @ PhyPwdetTerminal::Failed(_) => failure,
    }
}

#[cfg(test)]
const fn terminal_step(terminal: PhyPwdetTerminal) -> PhyPwdetStep {
    match terminal {
        PhyPwdetTerminal::Complete(outcome) => PhyPwdetStep::Complete(outcome),
        PhyPwdetTerminal::Failed(failure) => PhyPwdetStep::Failed(failure),
    }
}

/// Reproduce `phy_get_sar_sig_ref` using explicit Rust-owned reference codes.
pub const fn sar_signal_reference(sample: u16, reference_codes: [i16; 2]) -> [i16; 2] {
    let sample = sample.wrapping_add(25);
    let reference_0 = reference_codes[0] as u16;
    let reference_1 = reference_codes[1] as u16;
    [
        if sample >= reference_0 {
            sample.wrapping_sub(reference_0) as i16
        } else {
            0
        },
        if reference_1 >= reference_0 {
            reference_1.wrapping_sub(reference_0) as i16
        } else {
            0
        },
    ]
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub struct PhyPwdetTransition {
    parameters: PhyPwdetParameters,
    reference_codes: [i16; 2],
    step: PhyPwdetStep,
}

#[cfg(test)]
impl PhyPwdetTransition {
    #[cfg(test)]
    pub const fn new(parameters: PhyPwdetParameters) -> Self {
        let step = if parameters.already_calibrated {
            PhyPwdetStep::Complete(PhyPwdetOutcome {
                reference_codes: parameters.reference_codes,
                calibrated: true,
                measurement_performed: false,
            })
        } else {
            PhyPwdetStep::ConfigurePbusDebugMode
        };
        Self {
            parameters,
            reference_codes: parameters.reference_codes,
            step,
        }
    }

    #[cfg(test)]
    pub const fn action(self) -> PhyPwdetAction {
        match self.step {
            PhyPwdetStep::ConfigurePbusDebugMode => PhyPwdetAction::ConfigurePbusDebugMode,
            PhyPwdetStep::EnterPbus { index } => {
                PhyPwdetAction::ForcePbus(enter_pbus_transaction(index, self.parameters))
            }
            PhyPwdetStep::EnableTxClock => PhyPwdetAction::ConfigureTxClock {
                state: PhyClockPair::Enabled,
            },
            PhyPwdetStep::ConfigurePowerDetector => PhyPwdetAction::ConfigurePowerDetector,
            PhyPwdetStep::ConfigureCalibrationMode => PhyPwdetAction::ConfigureCalibrationMode,
            PhyPwdetStep::ConfigureTone => PhyPwdetAction::ConfigureTone,
            PhyPwdetStep::WriteReferenceControl { measurement_index } => {
                PhyPwdetAction::WriteReferenceControl {
                    value: reference_control(measurement_index),
                }
            }
            PhyPwdetStep::ArmTone {
                measurement_index,
                sample_index,
                ..
            } => PhyPwdetAction::ArmTone {
                measurement_index,
                sample_index,
            },
            PhyPwdetStep::ArmDelay {
                measurement_index,
                sample_index,
                ..
            } => PhyPwdetAction::DelayMicros {
                phase: delay_phase(true, measurement_index, sample_index),
                micros: 1,
            },
            PhyPwdetStep::TriggerSar {
                measurement_index,
                sample_index,
                ..
            } => PhyPwdetAction::TriggerSar {
                measurement_index,
                sample_index,
            },
            PhyPwdetStep::TriggerDelay {
                measurement_index,
                sample_index,
                ..
            } => PhyPwdetAction::DelayMicros {
                phase: delay_phase(false, measurement_index, sample_index),
                micros: 2,
            },
            PhyPwdetStep::PollSarReady {
                measurement_index,
                sample_index,
                ..
            } => PhyPwdetAction::PollSarReady {
                measurement_index,
                sample_index,
            },
            PhyPwdetStep::ClearToneArm {
                measurement_index,
                sample_index,
                ..
            } => PhyPwdetAction::ClearToneArm {
                measurement_index,
                sample_index,
            },
            PhyPwdetStep::ReadSarSample {
                measurement_index,
                sample_index,
                ..
            } => PhyPwdetAction::ReadSarSample {
                measurement_index,
                sample_index,
            },
            PhyPwdetStep::WriteFinalReferenceControl => {
                PhyPwdetAction::WriteReferenceControl { value: 0xaaaa }
            }
            PhyPwdetStep::StopTone(_) => PhyPwdetAction::StopTone,
            PhyPwdetStep::DisableTxClock(_) => PhyPwdetAction::ConfigureTxClock {
                state: PhyClockPair::Disabled,
            },
            PhyPwdetStep::ExitPbus { index, .. } => {
                PhyPwdetAction::ForcePbus(exit_pbus_transaction(index, self.parameters))
            }
            PhyPwdetStep::ConfigurePbusWorkMode(_) => PhyPwdetAction::ConfigurePbusWorkMode,
            PhyPwdetStep::PbusSettleDelay(_) => PhyPwdetAction::DelayMicros {
                phase: PhyPwdetDelayPhase::PbusWorkMode,
                micros: 1,
            },
            PhyPwdetStep::ConfigurePbusWorkModePulse(_) => {
                PhyPwdetAction::ConfigurePbusWorkModePulse
            }
            PhyPwdetStep::PbusPulseDelay(_) => PhyPwdetAction::DelayMicros {
                phase: PhyPwdetDelayPhase::PbusWorkModePulse,
                micros: 2,
            },
            PhyPwdetStep::ClearPbusWorkModePulse(_) => PhyPwdetAction::ClearPbusWorkModePulse,
            PhyPwdetStep::Complete(outcome) => PhyPwdetAction::Complete(outcome),
            PhyPwdetStep::Failed(failure) => PhyPwdetAction::Failed(failure),
        }
    }

    #[cfg(test)]
    pub fn advance(
        &mut self,
        completion: PhyPwdetCompletion,
    ) -> Result<(), PhyPwdetTransitionError> {
        self.step = match (self.step, completion) {
            (PhyPwdetStep::ConfigurePbusDebugMode, PhyPwdetCompletion::PbusDebugModeConfigured) => {
                PhyPwdetStep::EnterPbus { index: 0 }
            }
            (PhyPwdetStep::EnterPbus { index }, PhyPwdetCompletion::PbusCompleted(completed))
                if completed == enter_pbus_transaction(index, self.parameters) =>
            {
                if index + 1 == ENTER_PBUS_COUNT {
                    PhyPwdetStep::EnableTxClock
                } else {
                    PhyPwdetStep::EnterPbus { index: index + 1 }
                }
            }
            (PhyPwdetStep::EnterPbus { index }, PhyPwdetCompletion::PbusTimedOut(completed))
                if completed == enter_pbus_transaction(index, self.parameters) =>
            {
                PhyPwdetStep::ConfigurePbusWorkMode(PhyPwdetTerminal::Failed(
                    PhyPwdetFailure::PbusTimedOut(completed),
                ))
            }
            (
                PhyPwdetStep::EnableTxClock,
                PhyPwdetCompletion::TxClockConfigured {
                    state: PhyClockPair::Enabled,
                },
            ) => PhyPwdetStep::ConfigurePowerDetector,
            (PhyPwdetStep::ConfigurePowerDetector, PhyPwdetCompletion::PowerDetectorConfigured) => {
                PhyPwdetStep::ConfigureCalibrationMode
            }
            (
                PhyPwdetStep::ConfigureCalibrationMode,
                PhyPwdetCompletion::CalibrationModeConfigured,
            ) => PhyPwdetStep::ConfigureTone,
            (PhyPwdetStep::ConfigureTone, PhyPwdetCompletion::ToneConfigured) => {
                PhyPwdetStep::WriteReferenceControl {
                    measurement_index: 0,
                }
            }
            (
                PhyPwdetStep::WriteReferenceControl { measurement_index },
                PhyPwdetCompletion::ReferenceControlWritten { value },
            ) if value == reference_control(measurement_index) => PhyPwdetStep::ArmTone {
                measurement_index,
                sample_index: 0,
                sample_sum: 0,
            },
            (
                PhyPwdetStep::ArmTone {
                    measurement_index,
                    sample_index,
                    sample_sum,
                },
                PhyPwdetCompletion::ToneArmed {
                    measurement_index: completed_measurement,
                    sample_index: completed_sample,
                },
            ) if completed_measurement == measurement_index && completed_sample == sample_index => {
                PhyPwdetStep::ArmDelay {
                    measurement_index,
                    sample_index,
                    sample_sum,
                }
            }
            (
                PhyPwdetStep::ArmDelay {
                    measurement_index,
                    sample_index,
                    sample_sum,
                },
                PhyPwdetCompletion::DelayElapsed { phase, micros: 1 },
            ) if phase == delay_phase(true, measurement_index, sample_index) => {
                PhyPwdetStep::TriggerSar {
                    measurement_index,
                    sample_index,
                    sample_sum,
                }
            }
            (
                PhyPwdetStep::TriggerSar {
                    measurement_index,
                    sample_index,
                    sample_sum,
                },
                PhyPwdetCompletion::SarTriggered {
                    measurement_index: completed_measurement,
                    sample_index: completed_sample,
                },
            ) if completed_measurement == measurement_index && completed_sample == sample_index => {
                PhyPwdetStep::TriggerDelay {
                    measurement_index,
                    sample_index,
                    sample_sum,
                }
            }
            (
                PhyPwdetStep::TriggerDelay {
                    measurement_index,
                    sample_index,
                    sample_sum,
                },
                PhyPwdetCompletion::DelayElapsed { phase, micros: 2 },
            ) if phase == delay_phase(false, measurement_index, sample_index) => {
                PhyPwdetStep::PollSarReady {
                    measurement_index,
                    sample_index,
                    sample_sum,
                }
            }
            (
                PhyPwdetStep::PollSarReady {
                    measurement_index,
                    sample_index,
                    sample_sum,
                },
                PhyPwdetCompletion::SarReadyObserved {
                    measurement_index: completed_measurement,
                    sample_index: completed_sample,
                    ..
                },
            ) if completed_measurement == measurement_index && completed_sample == sample_index => {
                if self.parameters.clear_tone_after_ready {
                    PhyPwdetStep::ClearToneArm {
                        measurement_index,
                        sample_index,
                        sample_sum,
                    }
                } else {
                    PhyPwdetStep::ReadSarSample {
                        measurement_index,
                        sample_index,
                        sample_sum,
                    }
                }
            }
            (
                PhyPwdetStep::PollSarReady {
                    measurement_index,
                    sample_index,
                    ..
                },
                PhyPwdetCompletion::SarReadyDeadlineElapsed {
                    measurement_index: completed_measurement,
                    sample_index: completed_sample,
                },
            ) if completed_measurement == measurement_index && completed_sample == sample_index => {
                PhyPwdetStep::StopTone(PhyPwdetTerminal::Failed(
                    PhyPwdetFailure::SarReadyDeadlineElapsed {
                        measurement_index,
                        sample_index,
                    },
                ))
            }
            (
                PhyPwdetStep::ClearToneArm {
                    measurement_index,
                    sample_index,
                    sample_sum,
                },
                PhyPwdetCompletion::ToneArmCleared {
                    measurement_index: completed_measurement,
                    sample_index: completed_sample,
                },
            ) if completed_measurement == measurement_index && completed_sample == sample_index => {
                PhyPwdetStep::ReadSarSample {
                    measurement_index,
                    sample_index,
                    sample_sum,
                }
            }
            (
                PhyPwdetStep::ReadSarSample {
                    measurement_index,
                    sample_index,
                    sample_sum,
                },
                PhyPwdetCompletion::SarSampled {
                    measurement_index: completed_measurement,
                    sample_index: completed_sample,
                    value,
                },
            ) if completed_measurement == measurement_index && completed_sample == sample_index => {
                let sample_sum = sample_sum.wrapping_add(u32::from(value));
                if sample_index + 1 != PHY_PWDET_SAMPLES_PER_REFERENCE {
                    PhyPwdetStep::ArmTone {
                        measurement_index,
                        sample_index: sample_index + 1,
                        sample_sum,
                    }
                } else {
                    let average = (sample_sum / u32::from(PHY_PWDET_SAMPLES_PER_REFERENCE)) as u16;
                    // Complete rev0 ROM `phy_pwdet_ref_code+0x26` and `+0x52`
                    // store the raw `phy_get_tone_sar_dout_(4)` return value
                    // directly at `phy_param[0x1a]` and `[0x1c]`.
                    let [first, second] = &mut self.reference_codes;
                    *(if measurement_index == 0 {
                        first
                    } else {
                        second
                    }) = average as i16;
                    if measurement_index == 0 {
                        PhyPwdetStep::WriteReferenceControl {
                            measurement_index: 1,
                        }
                    } else {
                        PhyPwdetStep::WriteFinalReferenceControl
                    }
                }
            }
            (PhyPwdetStep::ReadSarSample { .. }, PhyPwdetCompletion::SarSampled { .. }) => {
                return Err(PhyPwdetTransitionError::InvalidSarSample);
            }
            (
                PhyPwdetStep::WriteFinalReferenceControl,
                PhyPwdetCompletion::ReferenceControlWritten { value: 0xaaaa },
            ) => PhyPwdetStep::StopTone(PhyPwdetTerminal::Complete(PhyPwdetOutcome {
                reference_codes: self.reference_codes,
                calibrated: true,
                measurement_performed: true,
            })),
            (PhyPwdetStep::StopTone(terminal), PhyPwdetCompletion::ToneStopped) => {
                PhyPwdetStep::DisableTxClock(terminal)
            }
            (
                PhyPwdetStep::DisableTxClock(terminal),
                PhyPwdetCompletion::TxClockConfigured {
                    state: PhyClockPair::Disabled,
                },
            ) => PhyPwdetStep::ExitPbus { index: 0, terminal },
            (
                PhyPwdetStep::ExitPbus { index, terminal },
                PhyPwdetCompletion::PbusCompleted(completed),
            ) if completed == exit_pbus_transaction(index, self.parameters) => {
                if index + 1 == EXIT_PBUS_COUNT {
                    PhyPwdetStep::ConfigurePbusWorkMode(terminal)
                } else {
                    PhyPwdetStep::ExitPbus {
                        index: index + 1,
                        terminal,
                    }
                }
            }
            (
                PhyPwdetStep::ExitPbus { index, terminal },
                PhyPwdetCompletion::PbusTimedOut(completed),
            ) if completed == exit_pbus_transaction(index, self.parameters) => {
                PhyPwdetStep::ConfigurePbusWorkMode(terminal_after_pbus_timeout(
                    terminal, completed,
                ))
            }
            (
                PhyPwdetStep::ConfigurePbusWorkMode(terminal),
                PhyPwdetCompletion::PbusWorkModeConfigured {
                    settle_required: false,
                },
            ) => terminal_step(terminal),
            (
                PhyPwdetStep::ConfigurePbusWorkMode(terminal),
                PhyPwdetCompletion::PbusWorkModeConfigured {
                    settle_required: true,
                },
            ) => PhyPwdetStep::PbusSettleDelay(terminal),
            (
                PhyPwdetStep::PbusSettleDelay(terminal),
                PhyPwdetCompletion::DelayElapsed {
                    phase: PhyPwdetDelayPhase::PbusWorkMode,
                    micros: 1,
                },
            ) => PhyPwdetStep::ConfigurePbusWorkModePulse(terminal),
            (
                PhyPwdetStep::ConfigurePbusWorkModePulse(terminal),
                PhyPwdetCompletion::PbusWorkModePulseConfigured,
            ) => PhyPwdetStep::PbusPulseDelay(terminal),
            (
                PhyPwdetStep::PbusPulseDelay(terminal),
                PhyPwdetCompletion::DelayElapsed {
                    phase: PhyPwdetDelayPhase::PbusWorkModePulse,
                    micros: 2,
                },
            ) => PhyPwdetStep::ClearPbusWorkModePulse(terminal),
            (
                PhyPwdetStep::ClearPbusWorkModePulse(terminal),
                PhyPwdetCompletion::PbusWorkModePulseCleared,
            ) => terminal_step(terminal),
            (PhyPwdetStep::Complete(_) | PhyPwdetStep::Failed(_), _) => {
                return Err(PhyPwdetTransitionError::AlreadyComplete);
            }
            _ => return Err(PhyPwdetTransitionError::WrongCompletion),
        };
        Ok(())
    }
}

/// The SAR's reference control before each reference measurement and
/// after the last: rev0 ROM `phy_pwdet_ref_code`'s three stores.
const REFERENCE_CONTROLS: [u16; 3] = [0, 0x5555, 0xaaaa];

/// The four conversions of a reference code.
const SAMPLES_PER_REFERENCE: core::num::NonZeroU8 =
    match core::num::NonZeroU8::new(PHY_PWDET_SAMPLES_PER_REFERENCE) {
        Some(samples) => samples,
        None => panic!("a reference takes conversions"),
    };

/// The longest [`pwdet`] spins: the entry's fifteen force tests, the
/// exit's seven and the work mode's two settles, and the two references'
/// conversions.
#[cfg(test)]
pub(crate) const PWDET_BOUND: oer_portable_time::Duration =
    oer_portable_time::Duration::from_micros(
        crate::tx::calibration::ENTER_TX_CALIBRATION_BOUND.as_micros()
            + crate::tx::calibration::EXIT_TX_CALIBRATION_BOUND.as_micros()
            + 2 * PHY_PWDET_SAMPLES_PER_REFERENCE as u64
                * crate::tx::sar::REFERENCE_CONVERSION_BOUND.as_micros(),
    );

/// `phy_pwdet_code_cal`, whole: nothing when the parameters say it is
/// calibrated; otherwise PBUS in its debug mode with the entry's force
/// tests ([`crate::tx::calibration::PbusDebug`]), inside it the
/// calibration path ([`crate::tx::calibration::CalibrationPath`]), the
/// tone, and for each of the two reference codes its control and the
/// average of four conversions; then the last control.
///
/// SOURCE: rev0 ROM `phy_pwdet_code_cal` at `0x2f82_b432` and
/// `phy_pwdet_ref_code`.
///
/// # Errors
///
/// [`PhyFault::Pbus`]: a force test ran out, the record keeping its
/// command and `site`; [`PhyFault::SarReady`]: a conversion's poll never
/// saw ready, the record keeping `site`. An entry that failed takes down
/// the work mode alone; a later fault takes the calibration path down
/// first.
pub(crate) fn pwdet<
    D: crate::executor::wait::PhyShortDelay,
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyContext,
    parameters: PhyPwdetParameters,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<PhyPwdetOutcome, crate::fault::PhyFault> {
    use crate::tx::calibration::{CalibrationPath, PbusDebug, PhyTxCalibrationParameters};
    if parameters.already_calibrated {
        return Ok(PhyPwdetOutcome {
            reference_codes: parameters.reference_codes,
            calibrated: true,
            measurement_performed: false,
        });
    }
    let environment = PhyTxCalibrationParameters {
        pbus_tx_path_value: parameters.pbus_tx_path_value,
        pbus_rx_path_value: parameters.pbus_rx_path_value,
        dco: parameters.dco,
    };
    crate::scope::within(
        PbusDebug::<D, K, _>::new(counter, registers, record, environment, site),
        |debug| {
            let (registers, record) = debug.parts();
            crate::scope::within(
                CalibrationPath::new(counter, registers, record, environment, site),
                |path| {
                    use oer_chips_esp32s31_hal::radio::phy::power_detector::write_reference;
                    let (registers, record) = path.parts();
                    // Rev0 ROM `phy_pwdet_ref_code+0x1c` calls the original
                    // `phy_start_tx_tone_step(1, 0x80, 0x50, 0, 0, 0)`.
                    crate::hardware::configure_phy_power_control_tone(registers, 0x80, 0x50);
                    let [first, second, last] = REFERENCE_CONTROLS;
                    let mut reference_codes = [0_i16; 2];
                    for (code, control) in reference_codes.iter_mut().zip([first, second]) {
                        write_reference(registers, control);
                        // Complete rev0 ROM `phy_pwdet_ref_code+0x26` and
                        // `+0x52` store the raw `phy_get_tone_sar_dout_(4)`
                        // return value directly.
                        *code = crate::tx::sar::tone_sar::<D, K>(
                            counter,
                            registers,
                            SAMPLES_PER_REFERENCE,
                            crate::tx::sar::ReadyPoll::Reference,
                            crate::tx::calibration::tone_arm(parameters.clear_tone_after_ready),
                            record,
                            site,
                        )? as i16;
                    }
                    write_reference(registers, last);
                    Ok(PhyPwdetOutcome {
                        reference_codes,
                        calibrated: true,
                        measurement_performed: true,
                    })
                },
            )
        },
    )
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyPwdetBindingError {
    NotDirectMmio,
    NotReadyPoll,
}

/// Non-cloneable lowering for one PWDET readiness poll.
///
/// A false completion deliberately returns to the same transition state. The
/// executor must yield or await its own async cadence/deadline before issuing
/// another token; this object itself cannot loop.
#[derive(Debug, Eq, PartialEq)]
#[cfg(test)]
pub struct PhyPwdetReadyBinding {
    measurement_index: u8,
    sample_index: u8,
}

#[cfg(test)]
impl PhyPwdetReadyBinding {
    #[cfg(test)]
    pub fn new(action: PhyPwdetAction) -> Result<Self, PhyPwdetBindingError> {
        match action {
            PhyPwdetAction::PollSarReady {
                measurement_index,
                sample_index,
            } => Ok(Self {
                measurement_index,
                sample_index,
            }),
            _ => Err(PhyPwdetBindingError::NotReadyPoll),
        }
    }

    #[cfg(test)]
    pub fn execute_target<
        C: oer_portable_clock::Clock + ?Sized + oer_portable_settle::SettleCounter,
    >(
        self,
        registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyContext,
        clock: &C,
    ) -> PhyPwdetCompletion {
        // The settle limit is this crate's, not a recovered value.
        let mut reads = 0_u16;
        match crate::executor::wait::poll::settled(clock, || {
            reads = reads.saturating_add(1);
            oer_chips_esp32s31_hal::radio::phy::power_detector::sample_ready(registers)
                .then_some(())
        }) {
            Ok(()) => PhyPwdetCompletion::SarReadyObserved {
                measurement_index: self.measurement_index,
                sample_index: self.sample_index,
                not_ready_samples: reads - 1,
            },
            Err(_) => PhyPwdetCompletion::SarReadyDeadlineElapsed {
                measurement_index: self.measurement_index,
                sample_index: self.sample_index,
            },
        }
    }
}

/// The actions this binding admits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
enum PhyPwdetMmioAction {
    ConfigurePbusDebugMode,
    ConfigureTxClock {
        state: PhyClockPair,
    },
    ConfigurePowerDetector,
    ConfigureCalibrationMode,
    ConfigureTone,
    WriteReferenceControl {
        value: u16,
    },
    ArmTone {
        measurement_index: u8,
        sample_index: u8,
    },
    TriggerSar {
        measurement_index: u8,
        sample_index: u8,
    },
    ClearToneArm {
        measurement_index: u8,
        sample_index: u8,
    },
    ReadSarSample {
        measurement_index: u8,
        sample_index: u8,
    },
    StopTone,
    ConfigurePbusWorkMode,
    ConfigurePbusWorkModePulse,
    ClearPbusWorkModePulse,
}

/// Non-cloneable lowering for one finite PWDET MMIO action.
#[derive(Debug, Eq, PartialEq)]
#[cfg(test)]
pub struct PhyPwdetMmioBinding {
    action: PhyPwdetMmioAction,
}

#[cfg(test)]
impl PhyPwdetMmioBinding {
    #[cfg(test)]
    pub fn new(action: PhyPwdetAction) -> Result<Self, PhyPwdetBindingError> {
        let action = match action {
            PhyPwdetAction::ConfigurePbusDebugMode => PhyPwdetMmioAction::ConfigurePbusDebugMode,
            PhyPwdetAction::ConfigureTxClock { state } => {
                PhyPwdetMmioAction::ConfigureTxClock { state }
            }
            PhyPwdetAction::ConfigurePowerDetector => PhyPwdetMmioAction::ConfigurePowerDetector,
            PhyPwdetAction::ConfigureCalibrationMode => {
                PhyPwdetMmioAction::ConfigureCalibrationMode
            }
            PhyPwdetAction::ConfigureTone => PhyPwdetMmioAction::ConfigureTone,
            PhyPwdetAction::WriteReferenceControl { value } => {
                PhyPwdetMmioAction::WriteReferenceControl { value }
            }
            PhyPwdetAction::ArmTone {
                measurement_index,
                sample_index,
            } => PhyPwdetMmioAction::ArmTone {
                measurement_index,
                sample_index,
            },
            PhyPwdetAction::TriggerSar {
                measurement_index,
                sample_index,
            } => PhyPwdetMmioAction::TriggerSar {
                measurement_index,
                sample_index,
            },
            PhyPwdetAction::ClearToneArm {
                measurement_index,
                sample_index,
            } => PhyPwdetMmioAction::ClearToneArm {
                measurement_index,
                sample_index,
            },
            PhyPwdetAction::ReadSarSample {
                measurement_index,
                sample_index,
            } => PhyPwdetMmioAction::ReadSarSample {
                measurement_index,
                sample_index,
            },
            PhyPwdetAction::StopTone => PhyPwdetMmioAction::StopTone,
            PhyPwdetAction::ConfigurePbusWorkMode => PhyPwdetMmioAction::ConfigurePbusWorkMode,
            PhyPwdetAction::ConfigurePbusWorkModePulse => {
                PhyPwdetMmioAction::ConfigurePbusWorkModePulse
            }
            PhyPwdetAction::ClearPbusWorkModePulse => PhyPwdetMmioAction::ClearPbusWorkModePulse,
            _ => return Err(PhyPwdetBindingError::NotDirectMmio),
        };
        Ok(Self { action })
    }

    #[cfg(test)]
    pub fn execute_target(
        self,
        registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyContext,
    ) -> PhyPwdetCompletion {
        match self.action {
            PhyPwdetMmioAction::ConfigurePbusDebugMode => {
                oer_chips_family_radio_phy::pbus::configure_debug_mode(
                    &mut oer_chips_esp32s31_hal::radio::phy::pbus::port(registers),
                );
                PhyPwdetCompletion::PbusDebugModeConfigured
            }
            PhyPwdetMmioAction::ConfigureTxClock { state } => {
                oer_chips_esp32s31_hal::radio::phy::pbus::configure_tx_clock(registers, state);
                PhyPwdetCompletion::TxClockConfigured { state }
            }
            PhyPwdetMmioAction::ConfigurePowerDetector => {
                oer_chips_esp32s31_hal::radio::phy::power_detector::configure_enabled(registers);
                PhyPwdetCompletion::PowerDetectorConfigured
            }
            PhyPwdetMmioAction::ConfigureCalibrationMode => {
                oer_chips_esp32s31_hal::radio::phy::power_detector::configure_calibration_mode(
                    registers,
                );
                PhyPwdetCompletion::CalibrationModeConfigured
            }
            PhyPwdetMmioAction::ConfigureTone => {
                // Rev0 ROM `phy_pwdet_ref_code+0x1c` calls the original
                // `phy_start_tx_tone_step(1, 0x80, 0x50, 0, 0, 0)`.
                // Its measurement invariant requires DAC scale and TX-gain
                // compensation to remain disabled until `StopTone`.
                crate::hardware::configure_phy_power_control_tone(registers, 0x80, 0x50);
                PhyPwdetCompletion::ToneConfigured
            }
            PhyPwdetMmioAction::WriteReferenceControl { value } => {
                oer_chips_esp32s31_hal::radio::phy::power_detector::write_reference(
                    registers, value,
                );
                PhyPwdetCompletion::ReferenceControlWritten { value }
            }
            PhyPwdetMmioAction::ArmTone {
                measurement_index,
                sample_index,
            } => {
                crate::hardware::arm_phy_power_detector_tone(registers);
                PhyPwdetCompletion::ToneArmed {
                    measurement_index,
                    sample_index,
                }
            }
            PhyPwdetMmioAction::TriggerSar {
                measurement_index,
                sample_index,
            } => {
                oer_chips_esp32s31_hal::radio::phy::power_detector::trigger_sar(registers);
                PhyPwdetCompletion::SarTriggered {
                    measurement_index,
                    sample_index,
                }
            }
            PhyPwdetMmioAction::ClearToneArm {
                measurement_index,
                sample_index,
            } => {
                crate::hardware::clear_phy_power_detector_tone_arm(registers);
                PhyPwdetCompletion::ToneArmCleared {
                    measurement_index,
                    sample_index,
                }
            }
            PhyPwdetMmioAction::ReadSarSample {
                measurement_index,
                sample_index,
            } => PhyPwdetCompletion::SarSampled {
                measurement_index,
                sample_index,
                value: oer_chips_esp32s31_hal::radio::phy::power_detector::sample_sar(registers),
            },
            PhyPwdetMmioAction::StopTone => {
                crate::hardware::stop_phy_power_detector_tone(registers);
                PhyPwdetCompletion::ToneStopped
            }
            PhyPwdetMmioAction::ConfigurePbusWorkMode => {
                PhyPwdetCompletion::PbusWorkModeConfigured {
                    settle_required: oer_chips_family_radio_phy::pbus::configure_work_mode(
                        &mut oer_chips_esp32s31_hal::radio::phy::pbus::port(registers),
                    ),
                }
            }
            PhyPwdetMmioAction::ConfigurePbusWorkModePulse => {
                oer_chips_esp32s31_hal::radio::phy::agc::configure_pbus_work_mode_pulse(registers);
                PhyPwdetCompletion::PbusWorkModePulseConfigured
            }
            PhyPwdetMmioAction::ClearPbusWorkModePulse => {
                oer_chips_esp32s31_hal::radio::phy::agc::clear_pbus_work_mode_pulse(registers);
                PhyPwdetCompletion::PbusWorkModePulseCleared
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyPwdetPbusBindingError {
    NotPbusAction,
}

/// The force test of one action: its command, and the parent's two
/// inputs, done or its wait run out.
#[derive(Debug, Eq, PartialEq)]
#[cfg(test)]
pub struct PhyPwdetPbusBinding {
    transaction: ForceTest,
}

#[cfg(test)]
impl PhyPwdetPbusBinding {
    #[cfg(test)]
    pub fn new(action: PhyPwdetAction) -> Result<Self, PhyPwdetPbusBindingError> {
        match action {
            PhyPwdetAction::ForcePbus(transaction) => Ok(Self { transaction }),
            _ => Err(PhyPwdetPbusBindingError::NotPbusAction),
        }
    }
}

#[cfg(test)]
impl crate::analog::pbus::ParentForceTest for PhyPwdetPbusBinding {
    type Completion = PhyPwdetCompletion;

    fn command(&self) -> crate::analog::pbus::ForceTest {
        self.transaction
    }

    fn completed(self) -> PhyPwdetCompletion {
        PhyPwdetCompletion::PbusCompleted(self.transaction)
    }

    fn timed_out(self) -> PhyPwdetCompletion {
        PhyPwdetCompletion::PbusTimedOut(self.transaction)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyPwdetTimerBindingError {
    NotTimerAction,
}

/// Consumed identity for one delay completed by an external Rust async timer.
#[derive(Debug, Eq, PartialEq)]
#[cfg(test)]
pub struct PhyPwdetTimerBinding {
    phase: PhyPwdetDelayPhase,
    micros: u32,
}

#[cfg(test)]
impl PhyPwdetTimerBinding {
    #[cfg(test)]
    pub fn new(action: PhyPwdetAction) -> Result<Self, PhyPwdetTimerBindingError> {
        match action {
            PhyPwdetAction::DelayMicros { phase, micros } => Ok(Self { phase, micros }),
            _ => Err(PhyPwdetTimerBindingError::NotTimerAction),
        }
    }

    #[cfg(test)]
    pub const fn micros(&self) -> u32 {
        self.micros
    }

    #[cfg(test)]
    pub const fn into_completion(self) -> PhyPwdetCompletion {
        PhyPwdetCompletion::DelayElapsed {
            phase: self.phase,
            micros: self.micros,
        }
    }
}

/// Exhaustive lowering of every non-terminal power-detector action.
#[derive(Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyPwdetExternalBinding {
    Mmio(PhyPwdetMmioBinding),
    Ready(PhyPwdetReadyBinding),
    Pbus(PhyPwdetPbusBinding),
    Timer(PhyPwdetTimerBinding),
}

#[cfg(test)]
impl PhyPwdetExternalBinding {
    #[cfg(test)]
    pub fn lower(action: PhyPwdetAction) -> Result<Self, PhyPwdetBindingError> {
        if let Ok(binding) = PhyPwdetMmioBinding::new(action) {
            return Ok(Self::Mmio(binding));
        }
        if let Ok(binding) = PhyPwdetReadyBinding::new(action) {
            return Ok(Self::Ready(binding));
        }
        if let Ok(binding) = PhyPwdetPbusBinding::new(action) {
            return Ok(Self::Pbus(binding));
        }
        if let Ok(binding) = PhyPwdetTimerBinding::new(action) {
            return Ok(Self::Timer(binding));
        }
        Err(PhyPwdetBindingError::NotDirectMmio)
    }
}

#[cfg(test)]
mod tests;
