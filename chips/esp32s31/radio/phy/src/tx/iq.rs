//! Rust-owned ESP32-S31 transmit-IQ calibration.
//!
//! The mandatory archive root is `phy_txiq_cal_init`, size 332 bytes. Its
//! algorithmic ROM graph is `phy_rfcal_txiq`, `phy_txiq_cover`,
//! `phy_txiq_get_mis_pwr`, `phy_txtone_linear_pwr`, and the finite register,
//! PBus and I2C leaves named by their actions below. Formatting-only branches
//! are deliberately absent.
//!
//! Every SAR acquisition, two-microsecond interval, PHY-I2C access, PBus
//! command and RFPLL operation is an externally completed edge. The seven
//! cover iterations are explicit state, so advancing this module never polls,
//! sleeps, allocates, or runs an unbounded loop.

#[cfg(test)]
use crate::{
    analog::{
        i2c::{Address, Field, analog_i2c},
        rfpll::{RfpllFrequencyOutcome, RfpllFrequencyRequest},
    },
    tx::{
        calibration::{
            PhyPowerAttenuationAction, PhyPowerAttenuationCompletion, PhyPowerAttenuationRequest,
            PhyPowerAttenuationTransition, PhyToneSarAction, PhyToneSarCompletion,
            PhyToneSarFailure, PhyToneSarRequest, PhyToneSarTransition,
            PhyTxCalibrationEnvironment, PhyTxCalibrationEnvironmentAction,
            PhyTxCalibrationEnvironmentCompletion, PhyTxCalibrationEnvironmentFailure,
            PhyTxCalibrationEnvironmentTransition,
        },
        power_detector::sar_signal_reference,
    },
};
use crate::{
    analog::{
        pbus::{ForceTest, PbusPath, PbusPoint, Selector},
        temperature::PhyTemperatureOutcome,
    },
    tx::calibration::PhyTxCalibrationParameters,
};
#[cfg(test)]
use oer_chips_esp32s31_hal::types::PhyClockPair;
use oer_chips_esp32s31_hal::types::TxIqMismatchPolarity;

#[cfg(test)]
const TX_CAP_ADDRESS: Address = analog_i2c::txrf::tx_capacitor_low::ADDRESS;
#[cfg(test)]
const D_CODE_0_ADDRESS: Address =
    analog_i2c::rfpll::dcode_0_source_select::EXTERNAL_DCODE_0.address();
#[cfg(test)]
const D_CODE_1_ADDRESS: Address =
    analog_i2c::rfpll::dcode_1_source_select::EXTERNAL_DCODE_1.address();
const TXIQ_COVER_ITERATIONS: u8 = 7;

mod procedure;
pub(crate) use procedure::{
    Dcodes, TX_CAP_BYTE, read_dcodes, tx_iq_init, tx_iq_loopback, write_external_dcodes,
};
#[cfg(test)]
pub(crate) use procedure::{
    TX_IQ_CALIBRATION_BOUND, TX_IQ_COVER_BOUND, TX_IQ_INIT_BOUND, TX_IQ_LINEAR_POWER_BOUND,
    TX_IQ_LOOPBACK_BOUND, TX_IQ_MIS_POWER_BOUND,
};
#[cfg(test)]
pub(crate) use procedure::{tx_iq_calibration, tx_iq_cover, tx_iq_linear_power, tx_iq_mis_power};

const fn txiq_coefficient(value: i16, kind: PhyTxIqCoefficientKind) -> i8 {
    match kind {
        PhyTxIqCoefficientKind::Gain => {
            crate::calibration::math::saturate_signed(value as i32, 31, -31) as i8
        }
        PhyTxIqCoefficientKind::Phase => {
            crate::calibration::math::saturate_signed(value as i32, 63, -63) as i8
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub struct PhyTxIqLinearPowerRequest {
    pub identity: u8,
    pub reference_codes: [i16; 2],
    pub clear_tone_after_ready: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub struct PhyTxIqLinearPowerOutcome {
    pub identity: u8,
    pub power: i16,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxIqLinearPowerAction {
    ToneSar(PhyToneSarAction),
    Complete(PhyTxIqLinearPowerOutcome),
    Failed(PhyToneSarFailure),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxIqLinearPowerCompletion {
    ToneSar(PhyToneSarCompletion),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxIqLinearPowerTransitionError {
    WrongCompletion,
    AlreadyComplete,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
enum LinearPowerStep {
    Sample {
        pass: u8,
        transition: PhyToneSarTransition,
    },
    Complete,
    Failed(PhyToneSarFailure),
}

/// Complete bounded translation of ROM `phy_txtone_linear_pwr`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub struct PhyTxIqLinearPowerTransition {
    request: PhyTxIqLinearPowerRequest,
    step: LinearPowerStep,
    accumulator: i16,
}

#[cfg(test)]
impl PhyTxIqLinearPowerTransition {
    #[cfg(test)]
    fn sample(request: PhyTxIqLinearPowerRequest, pass: u8) -> PhyToneSarTransition {
        PhyToneSarTransition::new_nonzero(PhyToneSarRequest {
            measurement: request.identity.wrapping_mul(2).wrapping_add(pass),
            samples: 2,
            clear_tone_after_ready: request.clear_tone_after_ready,
        })
    }

    #[cfg(test)]
    pub fn new(request: PhyTxIqLinearPowerRequest) -> Self {
        Self {
            request,
            step: LinearPowerStep::Sample {
                pass: 0,
                transition: Self::sample(request, 0),
            },
            accumulator: 0,
        }
    }

    #[cfg(test)]
    pub const fn action(&self) -> PhyTxIqLinearPowerAction {
        match self.step {
            LinearPowerStep::Sample { transition, .. } => {
                PhyTxIqLinearPowerAction::ToneSar(transition.action())
            }
            LinearPowerStep::Complete => {
                PhyTxIqLinearPowerAction::Complete(PhyTxIqLinearPowerOutcome {
                    identity: self.request.identity,
                    power: self.accumulator,
                })
            }
            LinearPowerStep::Failed(failure) => PhyTxIqLinearPowerAction::Failed(failure),
        }
    }

    #[cfg(test)]
    pub fn advance(
        &mut self,
        completion: PhyTxIqLinearPowerCompletion,
    ) -> Result<(), PhyTxIqLinearPowerTransitionError> {
        match (self.step, completion) {
            (
                LinearPowerStep::Sample {
                    pass,
                    mut transition,
                },
                PhyTxIqLinearPowerCompletion::ToneSar(completion),
            ) => {
                transition
                    .advance(completion)
                    .map_err(|_| PhyTxIqLinearPowerTransitionError::WrongCompletion)?;
                match transition.action() {
                    PhyToneSarAction::Complete(outcome) => {
                        let signal =
                            sar_signal_reference(outcome.sample, self.request.reference_codes);
                        let denominator = if signal[1] == 0 { 1 } else { signal[1] };
                        let ratio = ((i32::from(signal[0]) << 10) / i32::from(denominator)) as i16;
                        self.accumulator = self.accumulator.wrapping_add(ratio);
                        self.step = if pass == 1 {
                            LinearPowerStep::Complete
                        } else {
                            LinearPowerStep::Sample {
                                pass: 1,
                                transition: Self::sample(self.request, 1),
                            }
                        };
                    }
                    PhyToneSarAction::Failed(failure) => {
                        self.step = LinearPowerStep::Failed(failure);
                    }
                    _ => self.step = LinearPowerStep::Sample { pass, transition },
                }
            }
            (LinearPowerStep::Complete | LinearPowerStep::Failed(_), _) => {
                return Err(PhyTxIqLinearPowerTransitionError::AlreadyComplete);
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyTxIqMisPowerRequest {
    pub identity: u8,
    pub polarity: TxIqMismatchPolarity,
    pub attenuation: u8,
    pub selector: u16,
    pub reference_codes: [i16; 2],
    pub clear_tone_after_ready: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyTxIqMisPowerOutcome {
    pub identity: u8,
    pub power: [i16; 2],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxIqMisPowerDelayPhase {
    FirstPolarity,
    SecondPolarity,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxIqMisPowerAction {
    Configure {
        identity: u8,
        first: bool,
        polarity: TxIqMismatchPolarity,
        attenuation: u8,
        selector: u16,
    },
    DelayMicros {
        identity: u8,
        phase: PhyTxIqMisPowerDelayPhase,
        micros: u32,
    },
    LinearPower(PhyTxIqLinearPowerAction),
    Complete(PhyTxIqMisPowerOutcome),
    Failed(PhyToneSarFailure),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxIqMisPowerCompletion {
    Configured {
        identity: u8,
        first: bool,
        polarity: TxIqMismatchPolarity,
        attenuation: u8,
        selector: u16,
    },
    DelayElapsed {
        identity: u8,
        phase: PhyTxIqMisPowerDelayPhase,
        micros: u32,
    },
    LinearPower(PhyTxIqLinearPowerCompletion),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxIqMisPowerTransitionError {
    WrongCompletion,
    AlreadyComplete,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
enum MisPowerStep {
    ConfigureFirst,
    DelayFirst,
    First(PhyTxIqLinearPowerTransition),
    ConfigureSecond,
    DelaySecond,
    Second(PhyTxIqLinearPowerTransition),
    Complete,
    Failed(PhyToneSarFailure),
}

/// Complete translation of ROM `phy_txiq_get_mis_pwr`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub struct PhyTxIqMisPowerTransition {
    request: PhyTxIqMisPowerRequest,
    step: MisPowerStep,
    power: [i16; 2],
}

#[cfg(test)]
impl PhyTxIqMisPowerTransition {
    #[cfg(test)]
    pub const fn new(request: PhyTxIqMisPowerRequest) -> Self {
        Self {
            request,
            step: MisPowerStep::ConfigureFirst,
            power: [0; 2],
        }
    }

    #[cfg(test)]
    fn linear(&self, phase: u8) -> PhyTxIqLinearPowerTransition {
        PhyTxIqLinearPowerTransition::new(PhyTxIqLinearPowerRequest {
            identity: self.request.identity.wrapping_mul(2).wrapping_add(phase),
            reference_codes: self.request.reference_codes,
            clear_tone_after_ready: self.request.clear_tone_after_ready,
        })
    }

    #[cfg(test)]
    pub const fn action(&self) -> PhyTxIqMisPowerAction {
        match self.step {
            MisPowerStep::ConfigureFirst => PhyTxIqMisPowerAction::Configure {
                identity: self.request.identity,
                first: true,
                polarity: self.request.polarity,
                attenuation: self.request.attenuation,
                selector: self.request.selector,
            },
            MisPowerStep::DelayFirst => PhyTxIqMisPowerAction::DelayMicros {
                identity: self.request.identity,
                phase: PhyTxIqMisPowerDelayPhase::FirstPolarity,
                micros: 2,
            },
            MisPowerStep::First(transition) | MisPowerStep::Second(transition) => {
                PhyTxIqMisPowerAction::LinearPower(transition.action())
            }
            MisPowerStep::ConfigureSecond => PhyTxIqMisPowerAction::Configure {
                identity: self.request.identity,
                first: false,
                polarity: self.request.polarity,
                attenuation: self.request.attenuation,
                selector: self.request.selector,
            },
            MisPowerStep::DelaySecond => PhyTxIqMisPowerAction::DelayMicros {
                identity: self.request.identity,
                phase: PhyTxIqMisPowerDelayPhase::SecondPolarity,
                micros: 2,
            },
            MisPowerStep::Complete => PhyTxIqMisPowerAction::Complete(PhyTxIqMisPowerOutcome {
                identity: self.request.identity,
                power: self.power,
            }),
            MisPowerStep::Failed(failure) => PhyTxIqMisPowerAction::Failed(failure),
        }
    }

    #[cfg(test)]
    pub fn advance(
        &mut self,
        completion: PhyTxIqMisPowerCompletion,
    ) -> Result<(), PhyTxIqMisPowerTransitionError> {
        match (self.step, completion) {
            (
                MisPowerStep::ConfigureFirst,
                PhyTxIqMisPowerCompletion::Configured {
                    identity,
                    first: true,
                    polarity,
                    attenuation,
                    selector,
                },
            ) if identity == self.request.identity
                && polarity == self.request.polarity
                && attenuation == self.request.attenuation
                && selector == self.request.selector =>
            {
                self.step = MisPowerStep::DelayFirst;
            }
            (
                MisPowerStep::DelayFirst,
                PhyTxIqMisPowerCompletion::DelayElapsed {
                    identity,
                    phase: PhyTxIqMisPowerDelayPhase::FirstPolarity,
                    micros: 2,
                },
            ) if identity == self.request.identity => {
                self.step = MisPowerStep::First(self.linear(0));
            }
            (
                MisPowerStep::First(mut transition),
                PhyTxIqMisPowerCompletion::LinearPower(completion),
            ) => {
                transition
                    .advance(completion)
                    .map_err(|_| PhyTxIqMisPowerTransitionError::WrongCompletion)?;
                match transition.action() {
                    PhyTxIqLinearPowerAction::Complete(outcome) => {
                        self.power[0] = outcome.power;
                        self.step = MisPowerStep::ConfigureSecond;
                    }
                    PhyTxIqLinearPowerAction::Failed(failure) => {
                        self.step = MisPowerStep::Failed(failure);
                    }
                    PhyTxIqLinearPowerAction::ToneSar(_) => {
                        self.step = MisPowerStep::First(transition)
                    }
                }
            }
            (
                MisPowerStep::ConfigureSecond,
                PhyTxIqMisPowerCompletion::Configured {
                    identity,
                    first: false,
                    polarity,
                    attenuation,
                    selector,
                },
            ) if identity == self.request.identity
                && polarity == self.request.polarity
                && attenuation == self.request.attenuation
                && selector == self.request.selector =>
            {
                self.step = MisPowerStep::DelaySecond;
            }
            (
                MisPowerStep::DelaySecond,
                PhyTxIqMisPowerCompletion::DelayElapsed {
                    identity,
                    phase: PhyTxIqMisPowerDelayPhase::SecondPolarity,
                    micros: 2,
                },
            ) if identity == self.request.identity => {
                self.step = MisPowerStep::Second(self.linear(1));
            }
            (
                MisPowerStep::Second(mut transition),
                PhyTxIqMisPowerCompletion::LinearPower(completion),
            ) => {
                transition
                    .advance(completion)
                    .map_err(|_| PhyTxIqMisPowerTransitionError::WrongCompletion)?;
                match transition.action() {
                    PhyTxIqLinearPowerAction::Complete(outcome) => {
                        self.power[1] = outcome.power;
                        self.step = MisPowerStep::Complete;
                    }
                    PhyTxIqLinearPowerAction::Failed(failure) => {
                        self.step = MisPowerStep::Failed(failure);
                    }
                    PhyTxIqLinearPowerAction::ToneSar(_) => {
                        self.step = MisPowerStep::Second(transition)
                    }
                }
            }
            (MisPowerStep::Complete | MisPowerStep::Failed(_), _) => {
                return Err(PhyTxIqMisPowerTransitionError::AlreadyComplete);
            }
            _ => return Err(PhyTxIqMisPowerTransitionError::WrongCompletion),
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyTxIqCoefficientKind {
    Gain,
    Phase,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyTxIqCoverRequest {
    pub identity: u8,
    pub attenuation: u8,
    pub selector: u16,
    pub reference_codes: [i16; 2],
    pub clear_tone_after_ready: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyTxIqCoverOutcome {
    pub identity: u8,
    pub gain: i8,
    pub phase: i8,
    pub iterations: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxIqCoverAction {
    ConfigureCoefficient {
        identity: u8,
        iteration: u8,
        kind: PhyTxIqCoefficientKind,
        value: i8,
    },
    MisPower(PhyTxIqMisPowerAction),
    Complete(PhyTxIqCoverOutcome),
    Failed(PhyToneSarFailure),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxIqCoverCompletion {
    CoefficientConfigured {
        identity: u8,
        iteration: u8,
        kind: PhyTxIqCoefficientKind,
        value: i8,
    },
    MisPower(PhyTxIqMisPowerCompletion),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxIqCoverTransitionError {
    WrongCompletion,
    AlreadyComplete,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
enum CoverStep {
    Gain,
    Phase,
    GainMis(PhyTxIqMisPowerTransition),
    PhaseMis(PhyTxIqMisPowerTransition),
    FinalGain,
    FinalPhase,
    Complete,
    Failed(PhyToneSarFailure),
}

/// Exact seven-iteration coefficient solver from ROM `phy_txiq_cover`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub struct PhyTxIqCoverTransition {
    request: PhyTxIqCoverRequest,
    step: CoverStep,
    iteration: u8,
    gain: i8,
    phase: i8,
    gain_accumulator: i8,
    phase_accumulator: i8,
    gain_delta: i8,
}

#[cfg(test)]
impl PhyTxIqCoverTransition {
    #[cfg(test)]
    pub const fn new(request: PhyTxIqCoverRequest) -> Self {
        Self {
            request,
            step: CoverStep::Gain,
            iteration: 0,
            gain: 0,
            phase: 0,
            gain_accumulator: 0,
            phase_accumulator: 0,
            gain_delta: 0,
        }
    }

    #[cfg(test)]
    const fn mis_identity(&self, phase: u8) -> u8 {
        self.request
            .identity
            .wrapping_mul(16)
            .wrapping_add(self.iteration.wrapping_mul(2))
            .wrapping_add(phase)
    }

    #[cfg(test)]
    fn mis(&self, phase: u8) -> PhyTxIqMisPowerTransition {
        let gain_path = phase == 0;
        PhyTxIqMisPowerTransition::new(PhyTxIqMisPowerRequest {
            identity: self.mis_identity(phase),
            // The gain path measures the inverted polarity, the phase path
            // the normal one (`phy_txiq_get_mis_pwr`'s first argument).
            polarity: if gain_path {
                TxIqMismatchPolarity::Inverted
            } else {
                TxIqMismatchPolarity::Normal
            },
            attenuation: if gain_path {
                self.request.attenuation.saturating_sub(12)
            } else {
                self.request.attenuation
            },
            selector: self.request.selector,
            reference_codes: self.request.reference_codes,
            clear_tone_after_ready: self.request.clear_tone_after_ready,
        })
    }

    #[cfg(test)]
    pub const fn action(&self) -> PhyTxIqCoverAction {
        match self.step {
            CoverStep::Gain | CoverStep::FinalGain => PhyTxIqCoverAction::ConfigureCoefficient {
                identity: self.request.identity,
                iteration: self.iteration,
                kind: PhyTxIqCoefficientKind::Gain,
                value: txiq_coefficient(self.gain as i16, PhyTxIqCoefficientKind::Gain),
            },
            CoverStep::Phase | CoverStep::FinalPhase => PhyTxIqCoverAction::ConfigureCoefficient {
                identity: self.request.identity,
                iteration: self.iteration,
                kind: PhyTxIqCoefficientKind::Phase,
                value: txiq_coefficient(self.phase as i16, PhyTxIqCoefficientKind::Phase),
            },
            CoverStep::GainMis(transition) | CoverStep::PhaseMis(transition) => {
                PhyTxIqCoverAction::MisPower(transition.action())
            }
            CoverStep::Complete => PhyTxIqCoverAction::Complete(PhyTxIqCoverOutcome {
                identity: self.request.identity,
                gain: self.gain,
                phase: self.phase,
                iterations: TXIQ_COVER_ITERATIONS,
            }),
            CoverStep::Failed(failure) => PhyTxIqCoverAction::Failed(failure),
        }
    }

    #[cfg(test)]
    fn finish_iteration(&mut self, phase_delta: i8) {
        if self.iteration < 3 {
            self.gain = self.gain.wrapping_sub(self.gain_delta);
            self.phase = self.phase.wrapping_sub(phase_delta);
        } else {
            self.gain_accumulator = self.gain_accumulator.wrapping_add(self.gain_delta);
            self.phase_accumulator = self.phase_accumulator.wrapping_add(phase_delta);
            if self.iteration == 6 {
                let gain_average = self.gain_accumulator.wrapping_add(2) >> 2;
                let phase_average = self.phase_accumulator.wrapping_add(2) >> 2;
                self.gain = self.gain.wrapping_sub(gain_average);
                self.phase = self.phase.wrapping_sub(phase_average);
                self.gain = txiq_coefficient(i16::from(self.gain), PhyTxIqCoefficientKind::Gain);
                self.phase = txiq_coefficient(i16::from(self.phase), PhyTxIqCoefficientKind::Phase);
                self.step = CoverStep::FinalGain;
                return;
            }
        }
        self.iteration += 1;
        self.step = CoverStep::Gain;
    }

    #[cfg(test)]
    pub fn advance(
        &mut self,
        completion: PhyTxIqCoverCompletion,
    ) -> Result<(), PhyTxIqCoverTransitionError> {
        match (self.step, completion) {
            (
                CoverStep::Gain,
                PhyTxIqCoverCompletion::CoefficientConfigured {
                    identity,
                    iteration,
                    kind: PhyTxIqCoefficientKind::Gain,
                    value,
                },
            ) if identity == self.request.identity
                && iteration == self.iteration
                && value
                    == txiq_coefficient(i16::from(self.gain), PhyTxIqCoefficientKind::Gain) =>
            {
                self.gain = value;
                self.step = CoverStep::Phase;
            }
            (
                CoverStep::Phase,
                PhyTxIqCoverCompletion::CoefficientConfigured {
                    identity,
                    iteration,
                    kind: PhyTxIqCoefficientKind::Phase,
                    value,
                },
            ) if identity == self.request.identity
                && iteration == self.iteration
                && value
                    == txiq_coefficient(i16::from(self.phase), PhyTxIqCoefficientKind::Phase) =>
            {
                self.phase = value;
                self.step = CoverStep::GainMis(self.mis(0));
            }
            (CoverStep::GainMis(mut transition), PhyTxIqCoverCompletion::MisPower(completion)) => {
                transition
                    .advance(completion)
                    .map_err(|_| PhyTxIqCoverTransitionError::WrongCompletion)?;
                match transition.action() {
                    PhyTxIqMisPowerAction::Complete(outcome) => {
                        let minimum = i32::from(outcome.power[0].min(outcome.power[1]));
                        let minimum = if minimum == 0 { 1 } else { minimum };
                        let delta = ((i32::from(outcome.power[1]) - i32::from(outcome.power[0]))
                            * 0x800
                            / minimum
                            + 0x10)
                            >> 5;
                        self.gain_delta = delta as i8;
                        self.step = CoverStep::PhaseMis(self.mis(1));
                    }
                    PhyTxIqMisPowerAction::Failed(failure) => {
                        self.step = CoverStep::Failed(failure);
                    }
                    _ => self.step = CoverStep::GainMis(transition),
                }
            }
            (CoverStep::PhaseMis(mut transition), PhyTxIqCoverCompletion::MisPower(completion)) => {
                transition
                    .advance(completion)
                    .map_err(|_| PhyTxIqCoverTransitionError::WrongCompletion)?;
                match transition.action() {
                    PhyTxIqMisPowerAction::Complete(outcome) => {
                        let sum = outcome.power[0].wrapping_add(outcome.power[1]);
                        let denominator = if sum == 0 { 1 } else { sum };
                        let delta = ((i32::from(outcome.power[0]) - i32::from(outcome.power[1]))
                            * 0x1000
                            / i32::from(denominator)
                            + 8)
                            >> 4;
                        self.finish_iteration(delta as i8);
                    }
                    PhyTxIqMisPowerAction::Failed(failure) => {
                        self.step = CoverStep::Failed(failure);
                    }
                    _ => self.step = CoverStep::PhaseMis(transition),
                }
            }
            (
                CoverStep::FinalGain,
                PhyTxIqCoverCompletion::CoefficientConfigured {
                    identity,
                    iteration: 6,
                    kind: PhyTxIqCoefficientKind::Gain,
                    value,
                },
            ) if identity == self.request.identity && value == self.gain => {
                self.step = CoverStep::FinalPhase;
            }
            (
                CoverStep::FinalPhase,
                PhyTxIqCoverCompletion::CoefficientConfigured {
                    identity,
                    iteration: 6,
                    kind: PhyTxIqCoefficientKind::Phase,
                    value,
                },
            ) if identity == self.request.identity && value == self.phase => {
                self.step = CoverStep::Complete;
            }
            (CoverStep::Complete | CoverStep::Failed(_), _) => {
                return Err(PhyTxIqCoverTransitionError::AlreadyComplete);
            }
            _ => return Err(PhyTxIqCoverTransitionError::WrongCompletion),
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxIqLoopbackAction {
    /// The loopback's enable, one field write, whole.
    WriteField(crate::analog::i2c::FieldValue),
    ConfigureTxClock {
        state: PhyClockPair,
    },
    ConfigureRxClock {
        state: PhyClockPair,
    },
    Complete {
        enabled: bool,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxIqLoopbackCompletion {
    FieldWritten,
    TxClockConfigured { state: PhyClockPair },
    RxClockConfigured { state: PhyClockPair },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxIqLoopbackTransitionError {
    WrongCompletion,
    AlreadyComplete,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
enum LoopbackStep {
    Field,
    TxClock,
    RxClock,
    Complete,
}

/// Exact three-edge expansion of ROM `phy_loopback_mode_en`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub struct PhyTxIqLoopbackTransition {
    enabled: bool,
    step: LoopbackStep,
}

#[cfg(test)]
impl PhyTxIqLoopbackTransition {
    #[cfg(test)]
    pub fn new(enabled: bool) -> Self {
        Self {
            enabled,
            step: LoopbackStep::Field,
        }
    }

    /// The loopback's enable as the transition asks for it.
    #[cfg(test)]
    const fn enable(self) -> crate::analog::i2c::FieldValue {
        use analog_i2c::bbtop::tx_iq_loopback_enable::TX_IQ_LOOPBACK_ENABLE as ENABLE;
        if self.enabled {
            routed!(ENABLE, 1)
        } else {
            routed!(ENABLE, 0)
        }
    }

    /// The clock pairs' state the loopback's enable asks for.
    #[cfg(test)]
    const fn clocks(self) -> PhyClockPair {
        if self.enabled {
            PhyClockPair::Enabled
        } else {
            PhyClockPair::Disabled
        }
    }

    #[cfg(test)]
    pub const fn action(self) -> PhyTxIqLoopbackAction {
        match self.step {
            LoopbackStep::Field => PhyTxIqLoopbackAction::WriteField(self.enable()),
            LoopbackStep::TxClock => PhyTxIqLoopbackAction::ConfigureTxClock {
                state: self.clocks(),
            },
            LoopbackStep::RxClock => PhyTxIqLoopbackAction::ConfigureRxClock {
                state: self.clocks(),
            },
            LoopbackStep::Complete => PhyTxIqLoopbackAction::Complete {
                enabled: self.enabled,
            },
        }
    }

    #[cfg(test)]
    pub fn advance(
        &mut self,
        completion: PhyTxIqLoopbackCompletion,
    ) -> Result<(), PhyTxIqLoopbackTransitionError> {
        match (self.step, completion) {
            (LoopbackStep::Field, PhyTxIqLoopbackCompletion::FieldWritten) => {
                self.step = LoopbackStep::TxClock;
            }
            (LoopbackStep::TxClock, PhyTxIqLoopbackCompletion::TxClockConfigured { state })
                if state == self.clocks() =>
            {
                self.step = LoopbackStep::RxClock;
            }
            (LoopbackStep::RxClock, PhyTxIqLoopbackCompletion::RxClockConfigured { state })
                if state == self.clocks() =>
            {
                self.step = LoopbackStep::Complete;
            }
            (LoopbackStep::Complete, _) => {
                return Err(PhyTxIqLoopbackTransitionError::AlreadyComplete);
            }
            _ => return Err(PhyTxIqLoopbackTransitionError::WrongCompletion),
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyTxIqCalibrationVariant {
    Initial,
    Loopback,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyTxIqCalibrationRequest {
    pub identity: u8,
    pub variant: PhyTxIqCalibrationVariant,
    pub environment: PhyTxCalibrationParameters,
    pub attenuation: u8,
    pub selector: u16,
    pub power_offset: i16,
    pub reference_codes: [i16; 2],
    pub clear_tone_after_ready: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyTxIqCalibrationOutcome {
    pub identity: u8,
    pub coefficient: u16,
    pub gain: i8,
    pub phase: i8,
    pub attenuation: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxIqCalibrationFailure {
    Environment(PhyTxCalibrationEnvironmentFailure),
    PbusTimedOut(ForceTest),
    ToneSar(PhyToneSarFailure),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxIqCalibrationAction {
    ConfigureCorrection { begin: bool },
    ConfigurePbusDebugMode,
    Loopback(PhyTxIqLoopbackAction),
    ForcePbus(ForceTest),
    Environment(PhyTxCalibrationEnvironmentAction),
    PrepareToneControlRestore,
    PowerAttenuation(PhyPowerAttenuationAction),
    Cover(PhyTxIqCoverAction),
    RestoreToneControl,
    Complete(PhyTxIqCalibrationOutcome),
    Failed(PhyTxIqCalibrationFailure),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxIqCalibrationCompletion {
    CorrectionConfigured { begin: bool },
    PbusDebugModeConfigured,
    Loopback(PhyTxIqLoopbackCompletion),
    PbusCompleted(ForceTest),
    PbusTimedOut(ForceTest),
    Environment(PhyTxCalibrationEnvironmentCompletion),
    ToneControlRestorePrepared,
    PowerAttenuation(PhyPowerAttenuationCompletion),
    Cover(PhyTxIqCoverCompletion),
    ToneControlRestored,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxIqCalibrationTransitionError {
    WrongCompletion,
    AlreadyComplete,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
enum CalibrationTerminal {
    Complete,
    Failed(PhyTxIqCalibrationFailure),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
enum CalibrationStep {
    Begin,
    Enter(PhyTxCalibrationEnvironmentTransition),
    PbusDebug,
    EnableLoopback(PhyTxIqLoopbackTransition),
    LoopbackGain {
        index: u8,
    },
    PrepareRestore,
    PowerAttenuation(PhyPowerAttenuationTransition),
    Cover(PhyTxIqCoverTransition),
    Exit {
        terminal: CalibrationTerminal,
        transition: PhyTxCalibrationEnvironmentTransition,
    },
    Restore {
        terminal: CalibrationTerminal,
    },
    DisableLoopback {
        terminal: CalibrationTerminal,
        transition: PhyTxIqLoopbackTransition,
    },
    Finish {
        terminal: CalibrationTerminal,
    },
    Complete,
    Failed(PhyTxIqCalibrationFailure),
}

const fn loopback_gain_transaction(index: u8, parameter_002: u8) -> ForceTest {
    match index {
        0 => ForceTest::new(PbusPoint::new(Selector::RftxA, PbusPath::Second), 1),
        1 => ForceTest::new(PbusPoint::new(Selector::RftxA, PbusPath::First), 0x83),
        2 => ForceTest::new(PbusPoint::new(Selector::RftxB, PbusPath::First), 0x1df),
        3 => ForceTest::new(PbusPoint::new(Selector::Rfrx, PbusPath::First), 0),
        4 => ForceTest::new(
            PbusPoint::new(Selector::Rfrx, PbusPath::Second),
            parameter_002 as u16,
        ),
        5 => ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::First), 0x1f9),
        _ => ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::Second), 0),
    }
}

/// Complete heap-free composition of ROM `phy_rfcal_txiq`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub struct PhyTxIqCalibrationTransition {
    request: PhyTxIqCalibrationRequest,
    step: CalibrationStep,
    tone_control_restore_prepared: bool,
    attenuation: u8,
    gain: i8,
    phase: i8,
}

#[cfg(test)]
impl PhyTxIqCalibrationTransition {
    #[cfg(test)]
    pub const fn new(request: PhyTxIqCalibrationRequest) -> Self {
        Self {
            request,
            step: CalibrationStep::Begin,
            tone_control_restore_prepared: false,
            attenuation: request.attenuation,
            gain: 0,
            phase: 0,
        }
    }

    #[cfg(test)]
    const fn coefficient(&self) -> u16 {
        ((self.gain as u8 as u16 & 0x3f) << 7) | (self.phase as u8 as u16 & 0x7f)
    }

    #[cfg(test)]
    fn fail(&mut self, failure: PhyTxIqCalibrationFailure) {
        self.step = CalibrationStep::Exit {
            terminal: CalibrationTerminal::Failed(failure),
            transition: PhyTxCalibrationEnvironmentTransition::exit(self.request.environment),
        };
    }

    #[cfg(test)]
    fn after_exit(&mut self, terminal: CalibrationTerminal) {
        self.step = if self.tone_control_restore_prepared {
            CalibrationStep::Restore { terminal }
        } else if self.request.variant == PhyTxIqCalibrationVariant::Loopback {
            CalibrationStep::DisableLoopback {
                terminal,
                transition: PhyTxIqLoopbackTransition::new(false),
            }
        } else {
            CalibrationStep::Finish { terminal }
        };
    }

    #[cfg(test)]
    fn after_restore(&mut self, terminal: CalibrationTerminal) {
        self.step = if self.request.variant == PhyTxIqCalibrationVariant::Loopback {
            CalibrationStep::DisableLoopback {
                terminal,
                transition: PhyTxIqLoopbackTransition::new(false),
            }
        } else {
            CalibrationStep::Finish { terminal }
        };
    }

    #[cfg(test)]
    pub const fn action(&self) -> PhyTxIqCalibrationAction {
        match self.step {
            CalibrationStep::Begin => PhyTxIqCalibrationAction::ConfigureCorrection { begin: true },
            CalibrationStep::Enter(transition) | CalibrationStep::Exit { transition, .. } => {
                PhyTxIqCalibrationAction::Environment(transition.action())
            }
            CalibrationStep::PbusDebug => PhyTxIqCalibrationAction::ConfigurePbusDebugMode,
            CalibrationStep::EnableLoopback(transition)
            | CalibrationStep::DisableLoopback { transition, .. } => {
                PhyTxIqCalibrationAction::Loopback(transition.action())
            }
            CalibrationStep::LoopbackGain { index } => PhyTxIqCalibrationAction::ForcePbus(
                loopback_gain_transaction(index, self.request.environment.pbus_rx_path_value),
            ),
            CalibrationStep::PrepareRestore => PhyTxIqCalibrationAction::PrepareToneControlRestore,
            CalibrationStep::PowerAttenuation(transition) => {
                PhyTxIqCalibrationAction::PowerAttenuation(transition.action())
            }
            CalibrationStep::Cover(transition) => {
                PhyTxIqCalibrationAction::Cover(transition.action())
            }
            CalibrationStep::Restore { .. } => PhyTxIqCalibrationAction::RestoreToneControl,
            CalibrationStep::Finish { .. } => {
                PhyTxIqCalibrationAction::ConfigureCorrection { begin: false }
            }
            CalibrationStep::Complete => {
                PhyTxIqCalibrationAction::Complete(PhyTxIqCalibrationOutcome {
                    identity: self.request.identity,
                    coefficient: self.coefficient(),
                    gain: self.gain,
                    phase: self.phase,
                    attenuation: self.attenuation,
                })
            }
            CalibrationStep::Failed(failure) => PhyTxIqCalibrationAction::Failed(failure),
        }
    }

    #[cfg(test)]
    fn power_attenuation(&self) -> PhyPowerAttenuationTransition {
        PhyPowerAttenuationTransition::new(PhyPowerAttenuationRequest {
            tone_selector: self.request.selector,
            initial_attenuation: self.request.attenuation,
            target_power: 0x40,
            power_offset: self.request.power_offset,
            reference_codes: self.request.reference_codes,
        })
    }

    #[cfg(test)]
    fn cover(&self) -> PhyTxIqCoverTransition {
        PhyTxIqCoverTransition::new(PhyTxIqCoverRequest {
            identity: self.request.identity,
            attenuation: self.attenuation,
            selector: self.request.selector,
            reference_codes: self.request.reference_codes,
            clear_tone_after_ready: self.request.clear_tone_after_ready,
        })
    }

    #[cfg(test)]
    pub fn advance(
        &mut self,
        completion: PhyTxIqCalibrationCompletion,
    ) -> Result<(), PhyTxIqCalibrationTransitionError> {
        match (self.step, completion) {
            (
                CalibrationStep::Begin,
                PhyTxIqCalibrationCompletion::CorrectionConfigured { begin: true },
            ) => {
                self.step = match self.request.variant {
                    PhyTxIqCalibrationVariant::Initial => CalibrationStep::Enter(
                        PhyTxCalibrationEnvironmentTransition::enter(self.request.environment),
                    ),
                    PhyTxIqCalibrationVariant::Loopback => CalibrationStep::PbusDebug,
                };
            }
            (
                CalibrationStep::Enter(mut transition),
                PhyTxIqCalibrationCompletion::Environment(completion),
            ) => {
                transition
                    .advance(completion)
                    .map_err(|_| PhyTxIqCalibrationTransitionError::WrongCompletion)?;
                match transition.action() {
                    PhyTxCalibrationEnvironmentAction::Complete(
                        PhyTxCalibrationEnvironment::Debug,
                    ) => self.step = CalibrationStep::PrepareRestore,
                    PhyTxCalibrationEnvironmentAction::Failed(failure) => {
                        self.fail(PhyTxIqCalibrationFailure::Environment(failure));
                    }
                    _ => self.step = CalibrationStep::Enter(transition),
                }
            }
            (CalibrationStep::PbusDebug, PhyTxIqCalibrationCompletion::PbusDebugModeConfigured) => {
                self.step = CalibrationStep::EnableLoopback(PhyTxIqLoopbackTransition::new(true));
            }
            (
                CalibrationStep::EnableLoopback(mut transition),
                PhyTxIqCalibrationCompletion::Loopback(completion),
            ) => {
                transition
                    .advance(completion)
                    .map_err(|_| PhyTxIqCalibrationTransitionError::WrongCompletion)?;
                self.step = if matches!(
                    transition.action(),
                    PhyTxIqLoopbackAction::Complete { enabled: true }
                ) {
                    CalibrationStep::LoopbackGain { index: 0 }
                } else {
                    CalibrationStep::EnableLoopback(transition)
                };
            }
            (
                CalibrationStep::LoopbackGain { index },
                PhyTxIqCalibrationCompletion::PbusCompleted(transaction),
            ) if transaction
                == loopback_gain_transaction(
                    index,
                    self.request.environment.pbus_rx_path_value,
                ) =>
            {
                self.step = if index == 6 {
                    CalibrationStep::PrepareRestore
                } else {
                    CalibrationStep::LoopbackGain { index: index + 1 }
                };
            }
            (
                CalibrationStep::LoopbackGain { index },
                PhyTxIqCalibrationCompletion::PbusTimedOut(transaction),
            ) if transaction
                == loopback_gain_transaction(
                    index,
                    self.request.environment.pbus_rx_path_value,
                ) =>
            {
                self.fail(PhyTxIqCalibrationFailure::PbusTimedOut(transaction));
            }
            (
                CalibrationStep::PrepareRestore,
                PhyTxIqCalibrationCompletion::ToneControlRestorePrepared,
            ) => {
                self.tone_control_restore_prepared = true;
                self.step = CalibrationStep::PowerAttenuation(self.power_attenuation());
            }
            (
                CalibrationStep::PowerAttenuation(mut transition),
                PhyTxIqCalibrationCompletion::PowerAttenuation(completion),
            ) => {
                transition
                    .advance(completion)
                    .map_err(|_| PhyTxIqCalibrationTransitionError::WrongCompletion)?;
                match transition.action() {
                    PhyPowerAttenuationAction::Complete(outcome) => {
                        self.attenuation = outcome.attenuation;
                        self.step = CalibrationStep::Cover(self.cover());
                    }
                    PhyPowerAttenuationAction::Failed(failure) => {
                        self.fail(PhyTxIqCalibrationFailure::ToneSar(failure));
                    }
                    _ => self.step = CalibrationStep::PowerAttenuation(transition),
                }
            }
            (
                CalibrationStep::Cover(mut transition),
                PhyTxIqCalibrationCompletion::Cover(completion),
            ) => {
                transition
                    .advance(completion)
                    .map_err(|_| PhyTxIqCalibrationTransitionError::WrongCompletion)?;
                match transition.action() {
                    PhyTxIqCoverAction::Complete(outcome) => {
                        self.gain =
                            txiq_coefficient(i16::from(outcome.gain), PhyTxIqCoefficientKind::Gain);
                        self.phase = txiq_coefficient(
                            i16::from(outcome.phase),
                            PhyTxIqCoefficientKind::Phase,
                        );
                        self.step = CalibrationStep::Exit {
                            terminal: CalibrationTerminal::Complete,
                            transition: PhyTxCalibrationEnvironmentTransition::exit(
                                self.request.environment,
                            ),
                        };
                    }
                    PhyTxIqCoverAction::Failed(failure) => {
                        self.fail(PhyTxIqCalibrationFailure::ToneSar(failure));
                    }
                    _ => self.step = CalibrationStep::Cover(transition),
                }
            }
            (
                CalibrationStep::Exit {
                    terminal,
                    mut transition,
                },
                PhyTxIqCalibrationCompletion::Environment(completion),
            ) => {
                transition
                    .advance(completion)
                    .map_err(|_| PhyTxIqCalibrationTransitionError::WrongCompletion)?;
                match transition.action() {
                    PhyTxCalibrationEnvironmentAction::Complete(
                        PhyTxCalibrationEnvironment::Work,
                    ) => self.after_exit(terminal),
                    PhyTxCalibrationEnvironmentAction::Failed(failure) => {
                        self.after_exit(CalibrationTerminal::Failed(
                            PhyTxIqCalibrationFailure::Environment(failure),
                        ));
                    }
                    _ => {
                        self.step = CalibrationStep::Exit {
                            terminal,
                            transition,
                        }
                    }
                }
            }
            (
                CalibrationStep::Restore { terminal },
                PhyTxIqCalibrationCompletion::ToneControlRestored,
            ) => {
                self.tone_control_restore_prepared = false;
                self.after_restore(terminal);
            }
            (
                CalibrationStep::DisableLoopback {
                    terminal,
                    mut transition,
                },
                PhyTxIqCalibrationCompletion::Loopback(completion),
            ) => {
                transition
                    .advance(completion)
                    .map_err(|_| PhyTxIqCalibrationTransitionError::WrongCompletion)?;
                self.step = if matches!(
                    transition.action(),
                    PhyTxIqLoopbackAction::Complete { enabled: false }
                ) {
                    CalibrationStep::Finish { terminal }
                } else {
                    CalibrationStep::DisableLoopback {
                        terminal,
                        transition,
                    }
                };
            }
            (
                CalibrationStep::Finish { terminal },
                PhyTxIqCalibrationCompletion::CorrectionConfigured { begin: false },
            ) => {
                self.step = match terminal {
                    CalibrationTerminal::Complete => CalibrationStep::Complete,
                    CalibrationTerminal::Failed(failure) => CalibrationStep::Failed(failure),
                };
            }
            (CalibrationStep::Complete | CalibrationStep::Failed(_), _) => {
                return Err(PhyTxIqCalibrationTransitionError::AlreadyComplete);
            }
            _ => return Err(PhyTxIqCalibrationTransitionError::WrongCompletion),
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyTxIqInitParameters {
    pub already_calibrated: bool,
    pub crystal_selector: u8,
    pub environment: PhyTxCalibrationParameters,
    pub capacitance: [u8; 6],
    pub channel_6_dcode: [u8; 2],
    pub initial_attenuation: i8,
    pub power_offset: i16,
    pub reference_codes: [i16; 2],
    pub clear_tone_after_ready: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyTxIqInitOutcome {
    pub coefficient: [u16; 2],
    pub external_dcode: [u8; 2],
    pub temperature: Option<PhyTemperatureOutcome>,
    pub calibration_performed: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxIqInitFailure {
    /// The direct frequency; the record keeps
    /// [`crate::record::WaitSite::TxIqInitFrequency`].
    Rfpll(crate::fault::PhyFault),
    Calibration(PhyTxIqCalibrationFailure),
    /// The temperature read; the record keeps
    /// [`crate::record::WaitSite::TxIqTemperature`].
    Temperature(crate::fault::PhyFault),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxIqInitAction {
    /// The direct frequency, whole: its driver runs
    /// [`crate::analog::rfpll::set_frequency`].
    Rfpll(RfpllFrequencyRequest),
    WriteI2c {
        address: Address,
        value: u8,
    },
    ReadI2cMasked {
        field: Field,
    },
    Calibration(PhyTxIqCalibrationAction),
    /// The temperature read, whole: its driver runs
    /// [`crate::analog::temperature::temperature`].
    Temperature,
    Complete(PhyTxIqInitOutcome),
    Failed(PhyTxIqInitFailure),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxIqInitCompletion {
    Rfpll(Result<RfpllFrequencyOutcome, crate::fault::PhyFault>),
    I2cWritten { address: Address, value: u8 },
    I2cMaskedRead { field: Field, value: u8 },
    Calibration(PhyTxIqCalibrationCompletion),
    Temperature(Result<PhyTemperatureOutcome, crate::fault::PhyFault>),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxIqInitTransitionError {
    WrongCompletion,
    AlreadyComplete,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
enum InitStep {
    Rfpll,
    TxCap,
    Dcode0,
    Dcode1,
    ReadDcodeMode,
    ReadDcode0 {
        external: bool,
    },
    ReadDcode1 {
        external: bool,
    },
    Calibration {
        phase: u8,
        transition: PhyTxIqCalibrationTransition,
    },
    Temperature,
    Complete,
    Failed(PhyTxIqInitFailure),
}

/// Complete Rust-owned composition of archive `phy_txiq_cal_init`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub struct PhyTxIqInitTransition {
    parameters: PhyTxIqInitParameters,
    step: InitStep,
    attenuation: u8,
    coefficient: [u16; 2],
    external_dcode: [u8; 2],
    temperature: Option<PhyTemperatureOutcome>,
}

#[cfg(test)]
impl PhyTxIqInitTransition {
    #[cfg(test)]
    pub const fn new(parameters: PhyTxIqInitParameters) -> Self {
        let attenuation = crate::calibration::math::saturate_signed(
            parameters.initial_attenuation as i32,
            0x78,
            0,
        ) as u8;
        let step = if parameters.already_calibrated {
            InitStep::Complete
        } else {
            InitStep::Rfpll
        };
        Self {
            parameters,
            step,
            attenuation,
            coefficient: [0; 2],
            external_dcode: [0; 2],
            temperature: None,
        }
    }

    #[cfg(test)]
    const fn outcome(&self) -> PhyTxIqInitOutcome {
        PhyTxIqInitOutcome {
            coefficient: self.coefficient,
            external_dcode: self.external_dcode,
            temperature: self.temperature,
            calibration_performed: !self.parameters.already_calibrated,
        }
    }

    #[cfg(test)]
    fn calibration(&self, phase: u8) -> PhyTxIqCalibrationTransition {
        PhyTxIqCalibrationTransition::new(PhyTxIqCalibrationRequest {
            identity: phase,
            variant: if phase == 0 {
                PhyTxIqCalibrationVariant::Initial
            } else {
                PhyTxIqCalibrationVariant::Loopback
            },
            environment: self.parameters.environment,
            attenuation: if phase == 0 {
                self.attenuation
            } else {
                self.attenuation.saturating_sub(0x28)
            },
            selector: 0x80,
            power_offset: self.parameters.power_offset,
            reference_codes: self.parameters.reference_codes,
            clear_tone_after_ready: self.parameters.clear_tone_after_ready,
        })
    }

    #[cfg(test)]
    pub const fn action(&self) -> PhyTxIqInitAction {
        match self.step {
            InitStep::Rfpll => PhyTxIqInitAction::Rfpll(RfpllFrequencyRequest {
                crystal_selector: self.parameters.crystal_selector,
                frequency_code: 0x985,
                offset: 0,
            }),
            InitStep::TxCap => PhyTxIqInitAction::WriteI2c {
                address: TX_CAP_ADDRESS,
                value: self.parameters.capacitance[2] | 0xc0,
            },
            InitStep::Dcode0 => PhyTxIqInitAction::WriteI2c {
                address: D_CODE_0_ADDRESS,
                value: (self.parameters.channel_6_dcode[0] & 0x3f) | 0x40,
            },
            InitStep::Dcode1 => PhyTxIqInitAction::WriteI2c {
                address: D_CODE_1_ADDRESS,
                value: (self.parameters.channel_6_dcode[1] & 0x3f) | 0x40,
            },
            InitStep::ReadDcodeMode => PhyTxIqInitAction::ReadI2cMasked {
                field: analog_i2c::rfpll::dcode_0_source_select::DCODE_0_SOURCE_SELECT,
            },
            InitStep::ReadDcode0 { external } => PhyTxIqInitAction::ReadI2cMasked {
                field: if external {
                    analog_i2c::rfpll::dcode_0_source_select::EXTERNAL_DCODE_0
                } else {
                    analog_i2c::rfpll::internal_dcode_0::INTERNAL_DCODE_0
                },
            },
            InitStep::ReadDcode1 { external } => PhyTxIqInitAction::ReadI2cMasked {
                field: if external {
                    analog_i2c::rfpll::dcode_1_source_select::EXTERNAL_DCODE_1
                } else {
                    analog_i2c::rfpll::internal_dcode_1::INTERNAL_DCODE_1
                },
            },
            InitStep::Calibration { transition, .. } => {
                PhyTxIqInitAction::Calibration(transition.action())
            }
            InitStep::Temperature => PhyTxIqInitAction::Temperature,
            InitStep::Complete => PhyTxIqInitAction::Complete(self.outcome()),
            InitStep::Failed(failure) => PhyTxIqInitAction::Failed(failure),
        }
    }

    #[cfg(test)]
    pub fn advance(
        &mut self,
        completion: PhyTxIqInitCompletion,
    ) -> Result<(), PhyTxIqInitTransitionError> {
        match (self.step, completion) {
            (InitStep::Rfpll, PhyTxIqInitCompletion::Rfpll(result)) => match result {
                Ok(_) => self.step = InitStep::TxCap,
                Err(fault) => self.step = InitStep::Failed(PhyTxIqInitFailure::Rfpll(fault)),
            },
            (
                InitStep::TxCap,
                PhyTxIqInitCompletion::I2cWritten {
                    address: TX_CAP_ADDRESS,
                    value,
                },
            ) if value == self.parameters.capacitance[2] | 0xc0 => {
                self.step = if self.parameters.channel_6_dcode[0] != 0
                    && self.parameters.channel_6_dcode[1] != 0
                {
                    InitStep::Dcode0
                } else {
                    InitStep::ReadDcodeMode
                };
            }
            (
                InitStep::Dcode0,
                PhyTxIqInitCompletion::I2cWritten {
                    address: D_CODE_0_ADDRESS,
                    value,
                },
            ) if value == (self.parameters.channel_6_dcode[0] & 0x3f) | 0x40 => {
                self.step = InitStep::Dcode1;
            }
            (
                InitStep::Dcode1,
                PhyTxIqInitCompletion::I2cWritten {
                    address: D_CODE_1_ADDRESS,
                    value,
                },
            ) if value == (self.parameters.channel_6_dcode[1] & 0x3f) | 0x40 => {
                self.step = InitStep::ReadDcodeMode;
            }
            (
                InitStep::ReadDcodeMode,
                PhyTxIqInitCompletion::I2cMaskedRead {
                    field: analog_i2c::rfpll::dcode_0_source_select::DCODE_0_SOURCE_SELECT,
                    value,
                },
            ) => {
                self.step = InitStep::ReadDcode0 {
                    external: value & 1 != 0,
                };
            }
            (
                InitStep::ReadDcode0 { external },
                PhyTxIqInitCompletion::I2cMaskedRead { field, value },
            ) if field
                == if external {
                    analog_i2c::rfpll::dcode_0_source_select::EXTERNAL_DCODE_0
                } else {
                    analog_i2c::rfpll::internal_dcode_0::INTERNAL_DCODE_0
                } =>
            {
                self.external_dcode[0] = value & 0x3f;
                self.step = InitStep::ReadDcode1 { external };
            }
            (
                InitStep::ReadDcode1 { external },
                PhyTxIqInitCompletion::I2cMaskedRead { field, value },
            ) if field
                == if external {
                    analog_i2c::rfpll::dcode_1_source_select::EXTERNAL_DCODE_1
                } else {
                    analog_i2c::rfpll::internal_dcode_1::INTERNAL_DCODE_1
                } =>
            {
                self.external_dcode[1] = value & 0x3f;
                self.step = InitStep::Calibration {
                    phase: 0,
                    transition: self.calibration(0),
                };
            }
            (
                InitStep::Calibration {
                    phase,
                    mut transition,
                },
                PhyTxIqInitCompletion::Calibration(completion),
            ) => {
                transition
                    .advance(completion)
                    .map_err(|_| PhyTxIqInitTransitionError::WrongCompletion)?;
                match transition.action() {
                    PhyTxIqCalibrationAction::Complete(outcome) => {
                        let [first, second] = &mut self.coefficient;
                        *(if phase == 0 { first } else { second }) = outcome.coefficient;
                        if phase == 0 {
                            self.step = InitStep::Temperature;
                        } else {
                            self.step = InitStep::Complete;
                        }
                    }
                    PhyTxIqCalibrationAction::Failed(failure) => {
                        self.step = InitStep::Failed(PhyTxIqInitFailure::Calibration(failure));
                    }
                    _ => self.step = InitStep::Calibration { phase, transition },
                }
            }
            (InitStep::Temperature, PhyTxIqInitCompletion::Temperature(result)) => match result {
                Ok(outcome) => {
                    self.temperature = Some(outcome);
                    self.step = InitStep::Calibration {
                        phase: 1,
                        transition: self.calibration(1),
                    };
                }
                Err(fault) => {
                    self.step = InitStep::Failed(PhyTxIqInitFailure::Temperature(fault));
                }
            },
            (InitStep::Complete | InitStep::Failed(_), _) => {
                return Err(PhyTxIqInitTransitionError::AlreadyComplete);
            }
            _ => return Err(PhyTxIqInitTransitionError::WrongCompletion),
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxIqBindingError {
    NotDirectMmio,
}

/// A TX-IQ restore-slot invariant was violated by target execution.
///
/// This is not a model completion. The calibration ends with this error
/// instead of attempting ordinary cleanup, and the take-down writes back
/// what the restore slot owed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxIqHardwareInvariant {
    /// A second calibration tried to replace a pending restore image.
    RestoreAlreadyPending,
    /// Cleanup reached restore without a successful prepare operation.
    RestoreNotPending,
}

/// The actions this binding admits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
enum PhyTxIqMmioAction {
    ConfigureCorrection { begin: bool },
    ConfigurePbusDebugMode,
    PrepareToneControlRestore,
    RestoreToneControl,
}

/// Non-cloneable direct-MMIO token for TXIQ-specific register edges.
#[derive(Debug, Eq, PartialEq)]
#[cfg(test)]
pub struct PhyTxIqMmioBinding {
    action: PhyTxIqMmioAction,
}

#[cfg(test)]
impl PhyTxIqMmioBinding {
    #[cfg(test)]
    pub fn new(action: PhyTxIqCalibrationAction) -> Result<Self, PhyTxIqBindingError> {
        let action = match action {
            PhyTxIqCalibrationAction::ConfigureCorrection { begin } => {
                PhyTxIqMmioAction::ConfigureCorrection { begin }
            }
            PhyTxIqCalibrationAction::ConfigurePbusDebugMode => {
                PhyTxIqMmioAction::ConfigurePbusDebugMode
            }
            PhyTxIqCalibrationAction::PrepareToneControlRestore => {
                PhyTxIqMmioAction::PrepareToneControlRestore
            }
            PhyTxIqCalibrationAction::RestoreToneControl => PhyTxIqMmioAction::RestoreToneControl,
            _ => return Err(PhyTxIqBindingError::NotDirectMmio),
        };
        Ok(Self { action })
    }

    #[cfg(test)]
    pub fn execute_target(
        self,
        registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyAccess,
    ) -> Result<PhyTxIqCalibrationCompletion, PhyTxIqHardwareInvariant> {
        match self.action {
            PhyTxIqMmioAction::ConfigureCorrection { begin } => {
                crate::hardware::configure_phy_txiq_correction(registers, begin);
                Ok(PhyTxIqCalibrationCompletion::CorrectionConfigured { begin })
            }
            PhyTxIqMmioAction::ConfigurePbusDebugMode => {
                oer_chips_family_radio_phy::pbus::configure_debug_mode(
                    &mut oer_chips_esp32s31_hal::radio::phy::pbus::port(registers),
                );
                Ok(PhyTxIqCalibrationCompletion::PbusDebugModeConfigured)
            }
            PhyTxIqMmioAction::PrepareToneControlRestore => {
                crate::hardware::prepare_phy_txiq_tone_control_restore(registers)
                    .map_err(|_| PhyTxIqHardwareInvariant::RestoreAlreadyPending)?;
                Ok(PhyTxIqCalibrationCompletion::ToneControlRestorePrepared)
            }
            PhyTxIqMmioAction::RestoreToneControl => {
                crate::hardware::restore_phy_txiq_tone_control(registers)
                    .map_err(|_| PhyTxIqHardwareInvariant::RestoreNotPending)?;
                Ok(PhyTxIqCalibrationCompletion::ToneControlRestored)
            }
        }
    }
}

/// The actions this binding admits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
enum PhyTxIqMisPowerMmioAction {
    Configure {
        identity: u8,
        first: bool,
        polarity: TxIqMismatchPolarity,
        attenuation: u8,
        selector: u16,
    },
}

#[derive(Debug, Eq, PartialEq)]
#[cfg(test)]
pub struct PhyTxIqMisPowerMmioBinding {
    action: PhyTxIqMisPowerMmioAction,
}

#[cfg(test)]
impl PhyTxIqMisPowerMmioBinding {
    #[cfg(test)]
    pub fn new(action: PhyTxIqMisPowerAction) -> Result<Self, PhyTxIqBindingError> {
        let action = match action {
            PhyTxIqMisPowerAction::Configure {
                identity,
                first,
                polarity,
                attenuation,
                selector,
            } => PhyTxIqMisPowerMmioAction::Configure {
                identity,
                first,
                polarity,
                attenuation,
                selector,
            },
            _ => return Err(PhyTxIqBindingError::NotDirectMmio),
        };
        Ok(Self { action })
    }

    #[cfg(test)]
    pub fn execute_target(
        self,
        registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyAccess,
    ) -> PhyTxIqMisPowerCompletion {
        match self.action {
            PhyTxIqMisPowerMmioAction::Configure {
                identity,
                first,
                polarity,
                attenuation,
                selector,
            } => {
                crate::hardware::configure_phy_txiq_mis_power(
                    registers,
                    first,
                    polarity,
                    attenuation,
                    selector,
                );
                PhyTxIqMisPowerCompletion::Configured {
                    identity,
                    first,
                    polarity,
                    attenuation,
                    selector,
                }
            }
        }
    }
}

/// The actions this binding admits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
enum PhyTxIqCoverMmioAction {
    ConfigureCoefficient {
        identity: u8,
        iteration: u8,
        kind: PhyTxIqCoefficientKind,
        value: i8,
    },
}

#[derive(Debug, Eq, PartialEq)]
#[cfg(test)]
pub struct PhyTxIqCoverMmioBinding {
    action: PhyTxIqCoverMmioAction,
}

#[cfg(test)]
impl PhyTxIqCoverMmioBinding {
    #[cfg(test)]
    pub fn new(action: PhyTxIqCoverAction) -> Result<Self, PhyTxIqBindingError> {
        let action = match action {
            PhyTxIqCoverAction::ConfigureCoefficient {
                identity,
                iteration,
                kind,
                value,
            } => PhyTxIqCoverMmioAction::ConfigureCoefficient {
                identity,
                iteration,
                kind,
                value,
            },
            _ => return Err(PhyTxIqBindingError::NotDirectMmio),
        };
        Ok(Self { action })
    }

    #[cfg(test)]
    pub fn execute_target(
        self,
        registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyAccess,
    ) -> PhyTxIqCoverCompletion {
        match self.action {
            PhyTxIqCoverMmioAction::ConfigureCoefficient {
                identity,
                iteration,
                kind,
                value,
            } => {
                crate::hardware::configure_phy_txiq_coefficient(registers, kind, value);
                PhyTxIqCoverCompletion::CoefficientConfigured {
                    identity,
                    iteration,
                    kind,
                    value,
                }
            }
        }
    }
}

/// The actions this binding admits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
enum PhyTxIqLoopbackMmioAction {
    ConfigureTxClock { state: PhyClockPair },
    ConfigureRxClock { state: PhyClockPair },
}

#[derive(Debug, Eq, PartialEq)]
#[cfg(test)]
pub struct PhyTxIqLoopbackMmioBinding {
    action: PhyTxIqLoopbackMmioAction,
}

#[cfg(test)]
impl PhyTxIqLoopbackMmioBinding {
    #[cfg(test)]
    pub fn new(action: PhyTxIqLoopbackAction) -> Result<Self, PhyTxIqBindingError> {
        let action = match action {
            PhyTxIqLoopbackAction::ConfigureTxClock { state } => {
                PhyTxIqLoopbackMmioAction::ConfigureTxClock { state }
            }
            PhyTxIqLoopbackAction::ConfigureRxClock { state } => {
                PhyTxIqLoopbackMmioAction::ConfigureRxClock { state }
            }
            _ => return Err(PhyTxIqBindingError::NotDirectMmio),
        };
        Ok(Self { action })
    }

    #[cfg(test)]
    pub fn execute_target(
        self,
        registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyAccess,
    ) -> PhyTxIqLoopbackCompletion {
        match self.action {
            PhyTxIqLoopbackMmioAction::ConfigureTxClock { state } => {
                oer_chips_esp32s31_hal::radio::phy::pbus::configure_tx_clock(registers, state);
                PhyTxIqLoopbackCompletion::TxClockConfigured { state }
            }
            PhyTxIqLoopbackMmioAction::ConfigureRxClock { state } => {
                oer_chips_esp32s31_hal::radio::phy::pbus::configure_rx_clock(registers, state);
                PhyTxIqLoopbackCompletion::RxClockConfigured { state }
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxIqExternalBindingError {
    UnsupportedAction,
    IncompleteTransaction,
    UnexpectedOutcome,
}

#[derive(Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxIqLinearPowerExternalBinding {
    ToneSar(crate::tx::calibration::PhyToneSarExternalBinding),
}

#[cfg(test)]
impl PhyTxIqLinearPowerExternalBinding {
    #[cfg(test)]
    pub fn lower(action: PhyTxIqLinearPowerAction) -> Result<Self, PhyTxIqExternalBindingError> {
        match action {
            PhyTxIqLinearPowerAction::ToneSar(action) => {
                crate::tx::calibration::PhyToneSarExternalBinding::lower(action)
                    .map(Self::ToneSar)
                    .map_err(|_| PhyTxIqExternalBindingError::UnsupportedAction)
            }
            PhyTxIqLinearPowerAction::Complete(_) | PhyTxIqLinearPowerAction::Failed(_) => {
                Err(PhyTxIqExternalBindingError::UnsupportedAction)
            }
        }
    }
}

#[derive(Debug, Eq, PartialEq)]
#[cfg(test)]
pub struct PhyTxIqMisPowerTimerBinding {
    identity: u8,
    phase: PhyTxIqMisPowerDelayPhase,
    micros: u32,
}

#[cfg(test)]
impl PhyTxIqMisPowerTimerBinding {
    #[cfg(test)]
    pub fn new(action: PhyTxIqMisPowerAction) -> Result<Self, PhyTxIqExternalBindingError> {
        match action {
            PhyTxIqMisPowerAction::DelayMicros {
                identity,
                phase,
                micros,
            } => Ok(Self {
                identity,
                phase,
                micros,
            }),
            _ => Err(PhyTxIqExternalBindingError::UnsupportedAction),
        }
    }

    #[cfg(test)]
    pub const fn micros(&self) -> u32 {
        self.micros
    }

    #[cfg(test)]
    pub const fn into_completion(self) -> PhyTxIqMisPowerCompletion {
        PhyTxIqMisPowerCompletion::DelayElapsed {
            identity: self.identity,
            phase: self.phase,
            micros: self.micros,
        }
    }
}

#[derive(Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxIqMisPowerExternalBinding {
    Mmio(PhyTxIqMisPowerMmioBinding),
    Timer(PhyTxIqMisPowerTimerBinding),
    LinearPower(PhyTxIqLinearPowerExternalBinding),
}

#[cfg(test)]
impl PhyTxIqMisPowerExternalBinding {
    #[cfg(test)]
    pub fn lower(action: PhyTxIqMisPowerAction) -> Result<Self, PhyTxIqExternalBindingError> {
        match action {
            PhyTxIqMisPowerAction::Configure { .. } => PhyTxIqMisPowerMmioBinding::new(action)
                .map(Self::Mmio)
                .map_err(|_| PhyTxIqExternalBindingError::UnsupportedAction),
            PhyTxIqMisPowerAction::DelayMicros { .. } => {
                PhyTxIqMisPowerTimerBinding::new(action).map(Self::Timer)
            }
            PhyTxIqMisPowerAction::LinearPower(action) => {
                PhyTxIqLinearPowerExternalBinding::lower(action).map(Self::LinearPower)
            }
            PhyTxIqMisPowerAction::Complete(_) | PhyTxIqMisPowerAction::Failed(_) => {
                Err(PhyTxIqExternalBindingError::UnsupportedAction)
            }
        }
    }
}

#[derive(Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxIqCoverExternalBinding {
    Mmio(PhyTxIqCoverMmioBinding),
    MisPower(PhyTxIqMisPowerExternalBinding),
}

#[cfg(test)]
impl PhyTxIqCoverExternalBinding {
    #[cfg(test)]
    pub fn lower(action: PhyTxIqCoverAction) -> Result<Self, PhyTxIqExternalBindingError> {
        match action {
            PhyTxIqCoverAction::ConfigureCoefficient { .. } => PhyTxIqCoverMmioBinding::new(action)
                .map(Self::Mmio)
                .map_err(|_| PhyTxIqExternalBindingError::UnsupportedAction),
            PhyTxIqCoverAction::MisPower(action) => {
                PhyTxIqMisPowerExternalBinding::lower(action).map(Self::MisPower)
            }
            PhyTxIqCoverAction::Complete(_) | PhyTxIqCoverAction::Failed(_) => {
                Err(PhyTxIqExternalBindingError::UnsupportedAction)
            }
        }
    }
}

#[derive(Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxIqLoopbackExternalBinding {
    Field(crate::analog::i2c::FieldValue),
    Mmio(PhyTxIqLoopbackMmioBinding),
}

#[cfg(test)]
impl PhyTxIqLoopbackExternalBinding {
    #[cfg(test)]
    pub fn lower(action: PhyTxIqLoopbackAction) -> Result<Self, PhyTxIqExternalBindingError> {
        match action {
            PhyTxIqLoopbackAction::WriteField(value) => Ok(Self::Field(value)),
            PhyTxIqLoopbackAction::ConfigureTxClock { .. }
            | PhyTxIqLoopbackAction::ConfigureRxClock { .. } => {
                PhyTxIqLoopbackMmioBinding::new(action)
                    .map(Self::Mmio)
                    .map_err(|_| PhyTxIqExternalBindingError::UnsupportedAction)
            }
            PhyTxIqLoopbackAction::Complete { .. } => {
                Err(PhyTxIqExternalBindingError::UnsupportedAction)
            }
        }
    }
}

/// The force test of one action: its command, and the parent's two
/// inputs, done or its wait run out.
#[derive(Debug, Eq, PartialEq)]
#[cfg(test)]
pub struct PhyTxIqPbusBinding {
    transaction: ForceTest,
}

#[cfg(test)]
impl PhyTxIqPbusBinding {
    #[cfg(test)]
    pub fn new(action: PhyTxIqCalibrationAction) -> Result<Self, PhyTxIqExternalBindingError> {
        let PhyTxIqCalibrationAction::ForcePbus(transaction) = action else {
            return Err(PhyTxIqExternalBindingError::UnsupportedAction);
        };
        Ok(Self { transaction })
    }
}

#[cfg(test)]
impl crate::analog::pbus::ParentForceTest for PhyTxIqPbusBinding {
    type Completion = PhyTxIqCalibrationCompletion;

    fn command(&self) -> crate::analog::pbus::ForceTest {
        self.transaction
    }

    fn completed(self) -> PhyTxIqCalibrationCompletion {
        PhyTxIqCalibrationCompletion::PbusCompleted(self.transaction)
    }

    fn timed_out(self) -> PhyTxIqCalibrationCompletion {
        PhyTxIqCalibrationCompletion::PbusTimedOut(self.transaction)
    }
}

#[derive(Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxIqCalibrationExternalBinding {
    Mmio(PhyTxIqMmioBinding),
    Loopback(PhyTxIqLoopbackExternalBinding),
    Pbus(PhyTxIqPbusBinding),
    Environment(crate::tx::calibration::PhyTxCalibrationEnvironmentExternalBinding),
    PowerAttenuation(crate::tx::calibration::PhyPowerAttenuationExternalBinding),
    Cover(PhyTxIqCoverExternalBinding),
}

#[cfg(test)]
impl PhyTxIqCalibrationExternalBinding {
    #[cfg(test)]
    pub fn lower(action: PhyTxIqCalibrationAction) -> Result<Self, PhyTxIqExternalBindingError> {
        if let Ok(binding) = PhyTxIqMmioBinding::new(action) {
            return Ok(Self::Mmio(binding));
        }
        match action {
            PhyTxIqCalibrationAction::Loopback(action) => {
                PhyTxIqLoopbackExternalBinding::lower(action).map(Self::Loopback)
            }
            PhyTxIqCalibrationAction::ForcePbus(_) => {
                PhyTxIqPbusBinding::new(action).map(Self::Pbus)
            }
            PhyTxIqCalibrationAction::Environment(action) => {
                crate::tx::calibration::PhyTxCalibrationEnvironmentExternalBinding::lower(action)
                    .map(Self::Environment)
                    .map_err(|_| PhyTxIqExternalBindingError::UnsupportedAction)
            }
            PhyTxIqCalibrationAction::PowerAttenuation(action) => {
                crate::tx::calibration::PhyPowerAttenuationExternalBinding::lower(action)
                    .map(Self::PowerAttenuation)
                    .map_err(|_| PhyTxIqExternalBindingError::UnsupportedAction)
            }
            PhyTxIqCalibrationAction::Cover(action) => {
                PhyTxIqCoverExternalBinding::lower(action).map(Self::Cover)
            }
            PhyTxIqCalibrationAction::Complete(_) | PhyTxIqCalibrationAction::Failed(_) => {
                Err(PhyTxIqExternalBindingError::UnsupportedAction)
            }
            _ => Err(PhyTxIqExternalBindingError::UnsupportedAction),
        }
    }
}

#[derive(Debug, Eq, PartialEq)]
#[cfg(test)]
pub struct PhyTxIqInitI2cBinding {
    outer_action: PhyTxIqInitAction,
    transaction: crate::calibration::cold::PhyColdI2cTransaction,
}

#[cfg(test)]
impl PhyTxIqInitI2cBinding {
    #[cfg(test)]
    pub fn new(action: PhyTxIqInitAction) -> Result<Self, PhyTxIqExternalBindingError> {
        let request = match action {
            PhyTxIqInitAction::WriteI2c { address, value } => {
                crate::calibration::cold::PhyColdI2cRequest::write_byte(address, value)
            }
            PhyTxIqInitAction::ReadI2cMasked { field } => {
                crate::calibration::cold::PhyColdI2cRequest::read_field(field)
            }
            _ => return Err(PhyTxIqExternalBindingError::UnsupportedAction),
        };
        Ok(Self {
            outer_action: action,
            transaction: crate::calibration::cold::PhyColdI2cTransaction::new(request),
        })
    }

    #[cfg(test)]
    pub const fn action(&self) -> crate::calibration::cold::PhyColdI2cAction {
        self.transaction.action()
    }

    #[cfg(test)]
    pub fn start_target<P: oer_chips_esp32s31_hal::system::owner::SharedPhyAccess>(
        &mut self,
        platform: &mut P,
    ) -> Result<(), crate::calibration::cold::PhyColdI2cError> {
        self.transaction.start_target(platform)
    }

    #[cfg(test)]
    pub fn observe_target_edge<P: oer_chips_esp32s31_hal::system::owner::SharedPhyAccess>(
        &mut self,
        platform: &mut P,
    ) -> Result<
        crate::calibration::cold::PhyColdI2cObservation,
        crate::calibration::cold::PhyColdI2cError,
    > {
        self.transaction.observe_target_edge(platform)
    }

    #[cfg(test)]
    pub fn into_completion(self) -> Result<PhyTxIqInitCompletion, PhyTxIqExternalBindingError> {
        let crate::calibration::cold::PhyColdI2cAction::Complete(outcome) =
            self.transaction.action()
        else {
            return Err(PhyTxIqExternalBindingError::IncompleteTransaction);
        };
        match (self.outer_action, outcome) {
            (
                PhyTxIqInitAction::WriteI2c { address, value },
                crate::calibration::cold::PhyColdI2cOutcome::Written { address: completed },
            ) if completed == address => Ok(PhyTxIqInitCompletion::I2cWritten { address, value }),
            (
                PhyTxIqInitAction::ReadI2cMasked { field },
                crate::calibration::cold::PhyColdI2cOutcome::Read {
                    address: completed,
                    value,
                },
            ) if completed == field.address() => {
                Ok(PhyTxIqInitCompletion::I2cMaskedRead { field, value })
            }
            _ => Err(PhyTxIqExternalBindingError::UnexpectedOutcome),
        }
    }
}

/// Exhaustive lowering of every non-terminal `phy_txiq_cal_init` action.
#[derive(Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxIqInitExternalBinding {
    Rfpll(RfpllFrequencyRequest),
    I2c(PhyTxIqInitI2cBinding),
    Calibration(PhyTxIqCalibrationExternalBinding),
    /// The temperature read, whole: its driver runs
    /// [`crate::analog::temperature::temperature`].
    Temperature,
}

#[cfg(test)]
impl PhyTxIqInitExternalBinding {
    #[cfg(test)]
    pub fn lower(action: PhyTxIqInitAction) -> Result<Self, PhyTxIqExternalBindingError> {
        match action {
            PhyTxIqInitAction::Rfpll(request) => Ok(Self::Rfpll(request)),
            PhyTxIqInitAction::WriteI2c { .. } | PhyTxIqInitAction::ReadI2cMasked { .. } => {
                PhyTxIqInitI2cBinding::new(action).map(Self::I2c)
            }
            PhyTxIqInitAction::Calibration(action) => {
                PhyTxIqCalibrationExternalBinding::lower(action).map(Self::Calibration)
            }
            PhyTxIqInitAction::Temperature => Ok(Self::Temperature),
            PhyTxIqInitAction::Complete(_) | PhyTxIqInitAction::Failed(_) => {
                Err(PhyTxIqExternalBindingError::UnsupportedAction)
            }
        }
    }
}

#[cfg(test)]
mod tests;
