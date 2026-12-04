//! Rust-owned ESP32-S31 TX power-control calibration.
//!
//! This module replaces the mandatory 154-byte archive root
//! `phy_tx_pwctrl_init`, its 396-byte archive child
//! `phy_tx_pwctrl_init_cal_new`, and the complete 462-byte ROM search
//! `phy_rfcal_pwrctrl`. Diagnostic formatting branches are intentionally
//! absent. Every tone/SAR measurement, RFPLL operation, PHY-I2C write, PBus
//! command and cleanup edge remains independently completed by the async
//! executor.

use crate::ordinal::Ordinal;
#[cfg(test)]
use crate::tx::calibration::{
    PhyToneSarAction, PhyToneSarCompletion, PhyToneSarFailure, PhyToneSarRequest,
    PhyToneSarTransition, PhyTxCalibrationEnvironment, PhyTxCalibrationEnvironmentAction,
    PhyTxCalibrationEnvironmentCompletion, PhyTxCalibrationEnvironmentFailure,
    PhyTxCalibrationEnvironmentTransition,
};
use crate::{
    analog::{
        i2c::{Address, analog_i2c},
        rfpll::{TableFrequency, table_frequency},
    },
    fault::PhyFault,
    tx::calibration::{PhyTxCalibrationParameters, phy_tx_power_db},
};

/// Number of signed quarter-unit targets consumed by the rev0 rate mapping.
pub const PHY_TX_TARGET_POWER_COUNT: usize = 18;

/// Calibrated PHY gain-table indices for one MAC rate.
///
/// These are signed table indices after division of the PHY quarter-unit
/// target by four. They are not dBm.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyTxTargetPowerPair {
    pub primary: i8,
    pub alternate: i8,
}

impl PhyTxTargetPowerPair {
    pub const ZERO: Self = Self {
        primary: 0,
        alternate: 0,
    };
}

/// Rust-owned replacement for the target-power part of `phy_get_max_pwr`.
///
/// SOURCE\[`ROM_REV0_PHY_GET_MAX_PWR`]: complete rev0 ROM
/// `phy_get_max_pwr` (0x2f82_49fe), `phy_get_target_pwr` (0x2f82_4976),
/// `phy_wifi_get_target_power` (0x2f82_70fa), and `phy_rate_to_index`
/// (0x2f82_491e), recovered from `esp32s31_rev0_rom.elf`.
///
/// The profile owns the vendor's `phy_param` inputs. It contains no pointer to
/// the cold state and never reads the vendor `phy_param` pointer cell or
/// `s_phy_get_max_pwr`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyTxTargetPowerProfile {
    maximum: i8,
    target: [i8; PHY_TX_TARGET_POWER_COUNT],
}

impl PhyTxTargetPowerProfile {
    pub(crate) const fn new(maximum: i8, target: [i8; PHY_TX_TARGET_POWER_COUNT]) -> Self {
        Self { maximum, target }
    }

    /// Apply the transmit-power ceiling expressed in quarter-dBm: the least of
    /// the regulatory domain's, the board's and the chip's limits.
    ///
    /// This is the source-owned equivalent of the limit installed by
    /// `esp_wifi_set_max_tx_power`: the PHY init-data ceiling and the runtime
    /// ceiling are both quarter-dBm values and the smaller one bounds every
    /// rate before `phy_get_max_pwr` converts it to the integer power code.
    ///
    /// SOURCE: `esp32s31_rev0_rom.elf::phy_get_target_pwr` clamps the
    /// signed per-rate target before `phy_get_max_pwr` arithmetic-shifts it by
    /// two; `libpp.a[hal_mac_tx.o]::hal_set_tx_pwr` publishes the
    /// resulting per-rate byte. The pinned ESP32-S31 vendor stack running on
    /// hardware confirms that a quarter-dBm limit of 20 produces table byte 5
    /// and `TX_Q0_POWER=0x0505_0005`.
    pub fn with_maximum_quarter_dbm(mut self, maximum_quarter_dbm: i8) -> Self {
        self.maximum = self.maximum.min(maximum_quarter_dbm);
        self
    }

    /// Produce the two calibrated indices returned by the ROM root for a rate.
    ///
    /// Codes 32..=40 map beyond the recovered 18-byte target array and are
    /// reserved by the current MAC tables. They fail closed to zero instead of
    /// indexing outside owned state as the ROM routine can.
    pub fn pair(&self, rate: u8) -> PhyTxTargetPowerPair {
        let Some(index) = rate_to_target_index(rate) else {
            return PhyTxTargetPowerPair::ZERO;
        };

        // The calibrated maximum, lowered by the regulatory ceiling
        // (`with_maximum_quarter_dbm`), bounds every signed target.
        let target = |target_index: usize| self.target[target_index].min(self.maximum);
        let primary = target(index);
        let alternate = if (6..=9).contains(&index) {
            target(index + 8)
        } else {
            primary
        };
        PhyTxTargetPowerPair {
            primary: primary >> 2,
            alternate: alternate >> 2,
        }
    }
}

/// Exact valid-index portion of ROM `phy_rate_to_index` at 0x2f82_491e.
const fn rate_to_target_index(rate: u8) -> Option<usize> {
    let index = match rate {
        0..=7 => ((rate >> 1) & 1) as usize,
        8 => 5,
        9 => 4,
        10 => 3,
        11 => 2,
        12 => 5,
        13 => 4,
        14 => 3,
        15 => 2,
        16..=23 => ((((rate as i8) >> 1) as u8 & 7) + 6) as usize,
        24..=31 => (rate - 14) as usize,
        41 | 42 => 0,
        _ => return None,
    };
    Some(index)
}

const TX_CAP_ADDRESS: Address = analog_i2c::txrf::tx_capacitor_low::ADDRESS;
const CHANNEL_CODES: [u16; 3] = [1, 6, 11];
/// The table frequency of each of [`CHANNEL_CODES`].
const CHANNEL_FREQUENCIES: [TableFrequency; CHANNEL_CODES.len()] = [
    table_frequency!(CHANNEL_CODES[0]),
    table_frequency!(CHANNEL_CODES[1]),
    table_frequency!(CHANNEL_CODES[2]),
];

type PointChannel = Ordinal<{ CHANNEL_CODES.len() }>;
const POWER_CONTROL_MAX_ITERATIONS: u8 = 10;

const fn average_measured_power(first: i16, second: i16) -> i16 {
    let average = first.wrapping_add(second).wrapping_add(4) >> 3;
    if average < 0 { 0 } else { average }
}

const fn tx_cap_value(capacitance: [u8; 6], channel_code: u16) -> u8 {
    let index = if channel_code <= 3 {
        0
    } else if channel_code <= 8 {
        2
    } else {
        4
    };
    capacitance[index] | 0xc0
}

/// Channel six's TX capacitance written, whole, as vendor
/// `phy_bt_tx_gain_init` does before its Bluetooth calibration children.
///
/// # Errors
///
/// [`PhyFault::AnalogBus`]: the write's bus wait ran out; the record keeps
/// [`crate::record::WaitSite::TxCalibrationField`].
pub(crate) fn bluetooth_tx_cap<
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyAccess,
    capacitance: [u8; 6],
    record: &mut crate::record::PhyRecord,
) -> Result<(), PhyFault> {
    crate::analog::i2c::write_byte(
        counter,
        registers,
        TX_CAP_BYTE,
        tx_cap_value(capacitance, 6),
        record,
        crate::record::WaitSite::TxCalibrationField,
    )
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyPowerControlPointRequest {
    pub identity: u8,
    pub target: i16,
    pub tone_selector: u16,
    pub base_attenuation: i16,
    pub initial_serial_error: i16,
    pub power_offset: i16,
    pub reference_codes: [i16; 2],
    pub clear_tone_after_ready: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyPowerControlPointOutcome {
    pub identity: u8,
    pub correction: i8,
    pub attenuation: u8,
    pub iterations: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyPowerControlPointAction {
    ConfigureTone {
        identity: u8,
        iteration: u8,
        selector: u16,
        attenuation: u8,
    },
    ToneSar(PhyToneSarAction),
    StopTone {
        identity: u8,
    },
    Complete(PhyPowerControlPointOutcome),
    Failed(PhyToneSarFailure),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[expect(
    clippy::enum_variant_names,
    reason = "each completion names the tone action it answers: ConfigureTone, ToneSar, StopTone"
)]
#[cfg(test)]
pub enum PhyPowerControlPointCompletion {
    ToneConfigured {
        identity: u8,
        iteration: u8,
        selector: u16,
        attenuation: u8,
    },
    ToneSar(PhyToneSarCompletion),
    ToneStopped {
        identity: u8,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyPowerControlPointTransitionError {
    WrongCompletion,
    AlreadyComplete,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
enum PointStep {
    ConfigureTone,
    Measure {
        phase: u8,
        transition: PhyToneSarTransition,
    },
    StopTone,
    Complete,
    Failed(PhyToneSarFailure),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub struct PhyPowerControlPointTransition {
    request: PhyPowerControlPointRequest,
    step: PointStep,
    iteration: u8,
    serial_error: i16,
    previous_error: i16,
    attenuation: u8,
    first_power: i16,
}

#[cfg(test)]
impl PhyPowerControlPointTransition {
    #[cfg(test)]
    pub const fn new(request: PhyPowerControlPointRequest) -> Self {
        Self {
            request,
            step: PointStep::ConfigureTone,
            iteration: 0,
            serial_error: request.initial_serial_error,
            previous_error: 2,
            attenuation: 0,
            first_power: 0,
        }
    }

    #[cfg(test)]
    const fn requested_attenuation(&self) -> u8 {
        crate::calibration::math::saturate_signed(
            self.request
                .base_attenuation
                .wrapping_add(self.serial_error) as i32,
            100,
            0,
        ) as u8
    }

    #[cfg(test)]
    const fn measurement_identity(&self, phase: u8) -> u8 {
        self.request
            .identity
            .wrapping_mul(32)
            .wrapping_add(self.iteration.wrapping_mul(2))
            .wrapping_add(phase)
    }

    #[cfg(test)]
    fn measurement(&self, phase: u8) -> PhyToneSarTransition {
        PhyToneSarTransition::new(PhyToneSarRequest {
            measurement: self.measurement_identity(phase),
            samples: 2,
            clear_tone_after_ready: self.request.clear_tone_after_ready,
        })
        .expect("two samples are nonzero")
    }

    #[cfg(test)]
    const fn outcome(&self) -> PhyPowerControlPointOutcome {
        // Complete ROM `phy_rfcal_pwrctrl` saturates only values below -24.
        // Wi-Fi's baseline 52 naturally caps the positive side at 48, while
        // Bluetooth's baseline 8 legitimately reaches 92.
        let raw_correction = self.attenuation as i16 - self.request.base_attenuation;
        let correction = if raw_correction < -24 {
            -24
        } else {
            raw_correction
        } as i8;
        PhyPowerControlPointOutcome {
            identity: self.request.identity,
            correction,
            attenuation: self.attenuation,
            iterations: self.iteration + 1,
        }
    }

    #[cfg(test)]
    pub const fn action(&self) -> PhyPowerControlPointAction {
        match self.step {
            PointStep::ConfigureTone => PhyPowerControlPointAction::ConfigureTone {
                identity: self.request.identity,
                iteration: self.iteration,
                selector: self.request.tone_selector,
                attenuation: self.requested_attenuation(),
            },
            PointStep::Measure { transition, .. } => {
                PhyPowerControlPointAction::ToneSar(transition.action())
            }
            PointStep::StopTone => PhyPowerControlPointAction::StopTone {
                identity: self.request.identity,
            },
            PointStep::Complete => PhyPowerControlPointAction::Complete(self.outcome()),
            PointStep::Failed(failure) => PhyPowerControlPointAction::Failed(failure),
        }
    }

    #[cfg(test)]
    fn finish_measurement(&mut self, second_power: i16) {
        let measured = average_measured_power(self.first_power, second_power);
        let error = crate::calibration::math::saturate_signed(
            i32::from(measured.wrapping_sub(self.request.target)),
            24,
            -24,
        ) as i16;
        let requested = self.requested_attenuation();
        self.attenuation = requested;

        let converged =
            (error == 0 && self.iteration != 0) || (error == -1 && self.previous_error == 1);
        let hit_limit = (requested == 0 && error < 0) || (requested == 100 && error > 0);
        if converged || hit_limit || self.iteration + 1 == POWER_CONTROL_MAX_ITERATIONS {
            self.step = PointStep::StopTone;
            return;
        }

        let mut serial = self.serial_error.wrapping_add(error);
        if !(-2..=2).contains(&error) {
            serial = serial.wrapping_sub(error >> 2);
        }
        self.serial_error = serial;
        self.previous_error = error;
        self.iteration += 1;
        self.step = PointStep::ConfigureTone;
    }

    #[cfg(test)]
    pub fn advance(
        &mut self,
        completion: PhyPowerControlPointCompletion,
    ) -> Result<(), PhyPowerControlPointTransitionError> {
        match (self.step, completion) {
            (
                PointStep::ConfigureTone,
                PhyPowerControlPointCompletion::ToneConfigured {
                    identity,
                    iteration,
                    selector,
                    attenuation,
                },
            ) if identity == self.request.identity
                && iteration == self.iteration
                && selector == self.request.tone_selector
                && attenuation == self.requested_attenuation() =>
            {
                self.attenuation = attenuation;
                self.step = PointStep::Measure {
                    phase: 0,
                    transition: self.measurement(0),
                };
            }
            (
                PointStep::Measure {
                    phase,
                    mut transition,
                },
                PhyPowerControlPointCompletion::ToneSar(completion),
            ) => {
                transition
                    .advance(completion)
                    .map_err(|_| PhyPowerControlPointTransitionError::WrongCompletion)?;
                match transition.action() {
                    PhyToneSarAction::Complete(outcome) => {
                        let power = phy_tx_power_db(
                            outcome.sample,
                            self.request.reference_codes,
                            self.request.power_offset,
                        );
                        if phase == 0 {
                            self.first_power = power;
                            self.step = PointStep::Measure {
                                phase: 1,
                                transition: self.measurement(1),
                            };
                        } else {
                            self.finish_measurement(power);
                        }
                    }
                    PhyToneSarAction::Failed(failure) => {
                        self.step = PointStep::Failed(failure);
                    }
                    _ => {
                        self.step = PointStep::Measure { phase, transition };
                    }
                }
            }
            (PointStep::StopTone, PhyPowerControlPointCompletion::ToneStopped { identity })
                if identity == self.request.identity =>
            {
                self.step = PointStep::Complete;
            }
            (PointStep::Complete | PointStep::Failed(_), _) => {
                return Err(PhyPowerControlPointTransitionError::AlreadyComplete);
            }
            _ => return Err(PhyPowerControlPointTransitionError::WrongCompletion),
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyTxPowerParameters {
    pub already_calibrated: bool,
    pub crystal_selector: u8,
    pub environment: PhyTxCalibrationParameters,
    pub capacitance: [u8; 6],
    pub target_adjustment: u8,
    pub power_offset: i16,
    pub initial_attenuation: u8,
    pub clear_tone_after_ready: bool,
    /// Existing SAR reference codes. Wi-Fi replaces these during its
    /// reference phase; Bluetooth consumes the values established earlier in
    /// the shared cold-calibration graph.
    pub reference_codes: [i16; 2],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyTxPowerOutcome {
    pub reference_codes: [i16; 2],
    pub power_curve: [i8; 3],
    pub point_corrections: [i8; 3],
    pub power_adjustment: i8,
    pub final_attenuation: u8,
    pub current_channel: u16,
    pub calibration_performed: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxPowerFailure {
    Environment(PhyTxCalibrationEnvironmentFailure),
    /// The point's table frequency; the record keeps
    /// [`crate::record::WaitSite::TxPowerFrequency`].
    Rfpll(PhyFault),
    ToneSar(PhyToneSarFailure),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxPowerAction {
    Environment(PhyTxCalibrationEnvironmentAction),
    /// The point's table frequency, whole: its driver runs
    /// [`crate::analog::rfpll::set_table_frequency`].
    Rfpll(TableFrequency),
    WriteI2c {
        address: Address,
        value: u8,
    },
    ConfigureTone {
        selector: u16,
        attenuation: u8,
        enabled: bool,
    },
    WriteReferenceControl {
        value: u16,
    },
    ToneSar(PhyToneSarAction),
    Point(PhyPowerControlPointAction),
    Complete(PhyTxPowerOutcome),
    Failed(PhyTxPowerFailure),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxPowerCompletion {
    Environment(PhyTxCalibrationEnvironmentCompletion),
    Rfpll(Result<(), PhyFault>),
    I2cWritten {
        address: Address,
        value: u8,
    },
    ToneConfigured {
        selector: u16,
        attenuation: u8,
        enabled: bool,
    },
    ReferenceControlWritten {
        value: u16,
    },
    ToneSar(PhyToneSarCompletion),
    Point(PhyPowerControlPointCompletion),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxPowerTransitionError {
    WrongCompletion,
    AlreadyComplete,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
enum TxPowerTerminal {
    Complete,
    Failed(PhyTxPowerFailure),
}

/// One of the two reference samples.
#[cfg(test)]
type ReferencePhase = Ordinal<2>;

/// The reference control word before a sample, or after the last one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
enum ReferenceControl {
    Sample(ReferencePhase),
    Last,
}

#[cfg(test)]
impl ReferenceControl {
    #[cfg(test)]
    const fn value(self) -> u16 {
        match self {
            Self::Sample(phase) if phase.get() == 0 => 0,
            Self::Sample(_) => 0x5555,
            Self::Last => 0xaaaa,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
enum TxPowerStep {
    Enter(PhyTxCalibrationEnvironmentTransition),
    Rfpll,
    TxCap,
    ReferenceTone,
    ReferenceControl {
        phase: ReferenceControl,
    },
    ReferenceSample {
        phase: ReferencePhase,
        transition: PhyToneSarTransition,
    },
    Point(PhyPowerControlPointTransition),
    Exit {
        terminal: TxPowerTerminal,
        transition: PhyTxCalibrationEnvironmentTransition,
    },
    Complete,
    Failed(PhyTxPowerFailure),
}

/// Which branch of `phy_tx_pwctrl_init_cal_new` runs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PhyTxPowerMode {
    /// Mode zero, `phy_tx_pwctrl_init`'s: in its own environment, the
    /// reference codes measured, the TX capacitance of each channel.
    Wifi,
    /// Mode one, `phy_bt_tx_pwctrl_init`'s: the parent owns the
    /// environment; channel six's capacitance once, the reference codes
    /// given.
    Bluetooth { tone_selector: u16 },
}

impl PhyTxPowerMode {
    const fn base_attenuation(self) -> i16 {
        match self {
            Self::Wifi => 52,
            Self::Bluetooth { .. } => 8,
        }
    }

    const fn tone_selector(self) -> u16 {
        match self {
            Self::Wifi => 0x80,
            Self::Bluetooth { tone_selector } => tone_selector,
        }
    }

    const fn adjustment_center(self) -> i16 {
        match self {
            Self::Wifi => 12,
            Self::Bluetooth { .. } => 10,
        }
    }

    const fn accepted_first_power(self) -> core::ops::RangeInclusive<i16> {
        match self {
            Self::Wifi => 0..=16,
            Self::Bluetooth { .. } => 0..=22,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub struct PhyTxPowerTransition {
    parameters: PhyTxPowerParameters,
    mode: PhyTxPowerMode,
    step: TxPowerStep,
    channel: PointChannel,
    reference_codes: [i16; 2],
    power_curve: [i8; 3],
    point_corrections: [i8; 3],
    power_adjustment: i8,
    attenuation: u8,
}

#[cfg(test)]
impl PhyTxPowerTransition {
    #[cfg(test)]
    pub const fn new(parameters: PhyTxPowerParameters) -> Self {
        Self::new_for_mode(parameters, PhyTxPowerMode::Wifi)
    }

    /// Construct the mode-one branch of archive
    /// `phy_tx_pwctrl_init_cal_new`, used by `phy_bt_tx_pwctrl_init`.
    #[cfg(test)]
    pub const fn new_bluetooth(parameters: PhyTxPowerParameters, tone_selector: u16) -> Self {
        Self::new_for_mode(parameters, PhyTxPowerMode::Bluetooth { tone_selector })
    }

    #[cfg(test)]
    const fn new_for_mode(parameters: PhyTxPowerParameters, mode: PhyTxPowerMode) -> Self {
        let step = if parameters.already_calibrated {
            TxPowerStep::Complete
        } else {
            match mode {
                PhyTxPowerMode::Wifi => TxPowerStep::Enter(
                    PhyTxCalibrationEnvironmentTransition::enter(parameters.environment),
                ),
                // The Bluetooth parent owns debug-mode entry. Its shared
                // child first applies the channel-six TX-cap row, then begins
                // the three-channel RFPLL search.
                PhyTxPowerMode::Bluetooth { .. } => TxPowerStep::TxCap,
            }
        };
        Self {
            parameters,
            mode,
            step,
            channel: Ordinal::FIRST,
            reference_codes: parameters.reference_codes,
            power_curve: [0; 3],
            point_corrections: [0; 3],
            power_adjustment: 0,
            attenuation: parameters.initial_attenuation,
        }
    }

    #[cfg(test)]
    const fn outcome(&self) -> PhyTxPowerOutcome {
        PhyTxPowerOutcome {
            reference_codes: self.reference_codes,
            power_curve: self.power_curve,
            point_corrections: self.point_corrections,
            power_adjustment: self.power_adjustment,
            final_attenuation: self.attenuation,
            // The Wi-Fi calibration publishes its final channel into the
            // shared PHY state. The vendor Bluetooth wrapper reuses the
            // three-channel calibration search without publishing that
            // implementation detail into the same field.
            current_channel: match (self.parameters.already_calibrated, self.mode) {
                (true, _) | (false, PhyTxPowerMode::Bluetooth { .. }) => 0,
                (false, PhyTxPowerMode::Wifi) => 11,
            },
            calibration_performed: !self.parameters.already_calibrated,
        }
    }

    #[cfg(test)]
    fn exit(&mut self, terminal: TxPowerTerminal) {
        self.step = match self.mode {
            PhyTxPowerMode::Wifi => TxPowerStep::Exit {
                terminal,
                transition: PhyTxCalibrationEnvironmentTransition::exit(
                    self.parameters.environment,
                ),
            },
            PhyTxPowerMode::Bluetooth { .. } => match terminal {
                TxPowerTerminal::Complete => TxPowerStep::Complete,
                TxPowerTerminal::Failed(failure) => TxPowerStep::Failed(failure),
            },
        };
    }

    #[cfg(test)]
    fn fail(&mut self, failure: PhyTxPowerFailure) {
        self.exit(TxPowerTerminal::Failed(failure));
    }

    #[cfg(test)]
    const fn frequency(&self) -> TableFrequency {
        self.channel.at(&CHANNEL_FREQUENCIES)
    }

    #[cfg(test)]
    const fn tx_cap_channel_code(&self) -> u16 {
        match self.mode {
            PhyTxPowerMode::Wifi => self.channel.at(&CHANNEL_CODES),
            PhyTxPowerMode::Bluetooth { .. } => 6,
        }
    }

    #[cfg(test)]
    fn reference_sample(&self, phase: u8) -> PhyToneSarTransition {
        PhyToneSarTransition::new(PhyToneSarRequest {
            measurement: 0x60 + phase,
            samples: 4,
            clear_tone_after_ready: self.parameters.clear_tone_after_ready,
        })
        .expect("four samples are nonzero")
    }

    #[cfg(test)]
    fn point(&self) -> PhyPowerControlPointTransition {
        let base_attenuation = self.mode.base_attenuation();
        PhyPowerControlPointTransition::new(PhyPowerControlPointRequest {
            identity: self.channel.get(),
            target: 56_i16.wrapping_sub(i16::from(self.parameters.target_adjustment)),
            tone_selector: self.mode.tone_selector(),
            base_attenuation,
            initial_serial_error: i16::from(self.attenuation).wrapping_sub(base_attenuation),
            power_offset: self.parameters.power_offset,
            reference_codes: self.reference_codes,
            // `phy_tx_pwctrl_init_cal_new` forces the vendor's
            // `phy_param[0x1aa] = 1` around all three point searches.
            clear_tone_after_ready: true,
        })
    }

    #[cfg(test)]
    fn finish_points(&mut self) {
        let first = i16::from(self.power_curve[0]);
        let adjustment = if !self.mode.accepted_first_power().contains(&first) {
            crate::calibration::math::saturate_signed(
                i32::from(first - self.mode.adjustment_center()),
                40,
                -40,
            ) as i8
        } else {
            0
        };
        self.power_adjustment = (56_i16
            .wrapping_sub(i16::from(self.parameters.target_adjustment))
            .wrapping_add(i16::from(adjustment))) as i8;
        if adjustment != 0 {
            let mut index = 0;
            while index != self.power_curve.len() {
                self.power_curve[index] = self.power_curve[index].wrapping_sub(adjustment);
                index += 1;
            }
        }
        self.exit(TxPowerTerminal::Complete);
    }

    #[cfg(test)]
    pub const fn action(&self) -> PhyTxPowerAction {
        match self.step {
            TxPowerStep::Enter(transition) | TxPowerStep::Exit { transition, .. } => {
                PhyTxPowerAction::Environment(transition.action())
            }
            TxPowerStep::Rfpll => PhyTxPowerAction::Rfpll(self.frequency()),
            TxPowerStep::TxCap => PhyTxPowerAction::WriteI2c {
                address: TX_CAP_ADDRESS,
                value: tx_cap_value(self.parameters.capacitance, self.tx_cap_channel_code()),
            },
            TxPowerStep::ReferenceTone => PhyTxPowerAction::ConfigureTone {
                selector: 0x80,
                attenuation: 0x50,
                enabled: true,
            },
            TxPowerStep::ReferenceControl { phase } => PhyTxPowerAction::WriteReferenceControl {
                value: phase.value(),
            },
            TxPowerStep::ReferenceSample { transition, .. } => {
                PhyTxPowerAction::ToneSar(transition.action())
            }
            TxPowerStep::Point(transition) => PhyTxPowerAction::Point(transition.action()),
            TxPowerStep::Complete => PhyTxPowerAction::Complete(self.outcome()),
            TxPowerStep::Failed(failure) => PhyTxPowerAction::Failed(failure),
        }
    }

    #[cfg(test)]
    pub fn advance(
        &mut self,
        completion: PhyTxPowerCompletion,
    ) -> Result<(), PhyTxPowerTransitionError> {
        match (self.step, completion) {
            (TxPowerStep::Enter(mut transition), PhyTxPowerCompletion::Environment(completion)) => {
                transition
                    .advance(completion)
                    .map_err(|_| PhyTxPowerTransitionError::WrongCompletion)?;
                match transition.action() {
                    PhyTxCalibrationEnvironmentAction::Complete(
                        PhyTxCalibrationEnvironment::Debug,
                    ) => self.step = TxPowerStep::Rfpll,
                    PhyTxCalibrationEnvironmentAction::Failed(failure) => {
                        self.fail(PhyTxPowerFailure::Environment(failure));
                    }
                    _ => self.step = TxPowerStep::Enter(transition),
                }
            }
            (TxPowerStep::Rfpll, PhyTxPowerCompletion::Rfpll(result)) => match result {
                Ok(()) => {
                    self.step = match self.mode {
                        PhyTxPowerMode::Wifi => TxPowerStep::TxCap,
                        PhyTxPowerMode::Bluetooth { .. } => TxPowerStep::Point(self.point()),
                    }
                }
                Err(fault) => self.fail(PhyTxPowerFailure::Rfpll(fault)),
            },
            (TxPowerStep::TxCap, PhyTxPowerCompletion::I2cWritten { address, value })
                if address == TX_CAP_ADDRESS
                    && value
                        == tx_cap_value(
                            self.parameters.capacitance,
                            self.tx_cap_channel_code(),
                        ) =>
            {
                self.step = match self.mode {
                    PhyTxPowerMode::Wifi if self.channel == Ordinal::FIRST => {
                        TxPowerStep::ReferenceTone
                    }
                    PhyTxPowerMode::Wifi => TxPowerStep::Point(self.point()),
                    PhyTxPowerMode::Bluetooth { .. } => TxPowerStep::Rfpll,
                };
            }
            (
                TxPowerStep::ReferenceTone,
                PhyTxPowerCompletion::ToneConfigured {
                    selector: 0x80,
                    attenuation: 0x50,
                    enabled: true,
                },
            ) => {
                self.step = TxPowerStep::ReferenceControl {
                    phase: ReferenceControl::Sample(Ordinal::FIRST),
                };
            }
            (
                TxPowerStep::ReferenceControl { phase },
                PhyTxPowerCompletion::ReferenceControlWritten { value },
            ) if value == phase.value() => {
                self.step = match phase {
                    ReferenceControl::Sample(phase) => TxPowerStep::ReferenceSample {
                        phase,
                        transition: self.reference_sample(phase.get()),
                    },
                    ReferenceControl::Last => TxPowerStep::Point(self.point()),
                };
            }
            (
                TxPowerStep::ReferenceSample {
                    phase,
                    mut transition,
                },
                PhyTxPowerCompletion::ToneSar(completion),
            ) => {
                transition
                    .advance(completion)
                    .map_err(|_| PhyTxPowerTransitionError::WrongCompletion)?;
                match transition.action() {
                    PhyToneSarAction::Complete(outcome) => {
                        *phase.slot(&mut self.reference_codes) = outcome.sample as i16;
                        self.step = TxPowerStep::ReferenceControl {
                            phase: phase
                                .next()
                                .map_or(ReferenceControl::Last, ReferenceControl::Sample),
                        };
                    }
                    PhyToneSarAction::Failed(failure) => {
                        self.fail(PhyTxPowerFailure::ToneSar(failure));
                    }
                    _ => {
                        self.step = TxPowerStep::ReferenceSample { phase, transition };
                    }
                }
            }
            (TxPowerStep::Point(mut transition), PhyTxPowerCompletion::Point(completion)) => {
                transition
                    .advance(completion)
                    .map_err(|_| PhyTxPowerTransitionError::WrongCompletion)?;
                match transition.action() {
                    PhyPowerControlPointAction::Complete(outcome) => {
                        *self.channel.slot(&mut self.point_corrections) = outcome.correction;
                        let point = if self.channel.get() == 1 {
                            outcome.correction.wrapping_add(2)
                        } else {
                            outcome.correction
                        };
                        *self.channel.slot(&mut self.power_curve) = point;
                        self.attenuation =
                            point.wrapping_add(self.mode.base_attenuation() as i8) as u8;
                        match self.channel.next() {
                            None => self.finish_points(),
                            Some(channel) => {
                                self.channel = channel;
                                self.step = TxPowerStep::Rfpll;
                            }
                        }
                    }
                    PhyPowerControlPointAction::Failed(failure) => {
                        self.fail(PhyTxPowerFailure::ToneSar(failure));
                    }
                    _ => self.step = TxPowerStep::Point(transition),
                }
            }
            (
                TxPowerStep::Exit {
                    terminal,
                    mut transition,
                },
                PhyTxPowerCompletion::Environment(completion),
            ) => {
                transition
                    .advance(completion)
                    .map_err(|_| PhyTxPowerTransitionError::WrongCompletion)?;
                match transition.action() {
                    PhyTxCalibrationEnvironmentAction::Complete(
                        PhyTxCalibrationEnvironment::Work,
                    ) => {
                        self.step = match terminal {
                            TxPowerTerminal::Complete => TxPowerStep::Complete,
                            TxPowerTerminal::Failed(failure) => TxPowerStep::Failed(failure),
                        };
                    }
                    PhyTxCalibrationEnvironmentAction::Failed(failure) => {
                        self.step = TxPowerStep::Failed(PhyTxPowerFailure::Environment(failure));
                    }
                    _ => {
                        self.step = TxPowerStep::Exit {
                            terminal,
                            transition,
                        };
                    }
                }
            }
            (TxPowerStep::Complete | TxPowerStep::Failed(_), _) => {
                return Err(PhyTxPowerTransitionError::AlreadyComplete);
            }
            _ => return Err(PhyTxPowerTransitionError::WrongCompletion),
        }
        Ok(())
    }
}

/// The SAR's reference control before each reference measurement and
/// after the last.
const REFERENCE_CONTROLS: [u16; 3] = [0, 0x5555, 0xaaaa];

/// The four tone conversions of a reference code.
const FOUR_SAMPLES: core::num::NonZeroU8 = match core::num::NonZeroU8::new(4) {
    Some(samples) => samples,
    None => panic!("four is not zero"),
};

/// The two tone conversions of each of a point's two measurements.
const TWO_SAMPLES: core::num::NonZeroU8 = match core::num::NonZeroU8::new(2) {
    Some(samples) => samples,
    None => panic!("two is not zero"),
};

/// The TX capacitance's byte, written whole.
const TX_CAP_BYTE: crate::analog::i2c::Byte = routed_byte!(TX_CAP_ADDRESS);

/// The attenuation a point asks for: its base and its serial error,
/// within 0 to 100.
const fn requested_attenuation(base_attenuation: i16, serial_error: i16) -> u8 {
    crate::calibration::math::saturate_signed(
        base_attenuation.wrapping_add(serial_error) as i32,
        100,
        0,
    ) as u8
}

/// The longest [`power_control_point`] spins: its iterations, each two
/// measurements of two tone conversions.
#[cfg(test)]
pub(crate) const POWER_CONTROL_POINT_BOUND: oer_portable_time::Duration =
    oer_portable_time::Duration::from_micros(
        POWER_CONTROL_MAX_ITERATIONS as u64 * 4 * crate::tx::sar::TONE_CONVERSION_BOUND.as_micros(),
    );

/// One point of `phy_rfcal_pwrctrl`, whole: up to ten iterations of the
/// tone at the requested attenuation and two measurements of two tone
/// conversions each, the serial error moved by the measured error until it
/// converges or the attenuation reaches its limit; then the tone stopped.
///
/// SOURCE: complete rev0 ROM `phy_rfcal_pwrctrl`, 462 bytes.
///
/// # Errors
///
/// [`PhyFault::SarReady`]: a conversion's poll never saw ready; the tone
/// is not stopped and the record keeps `site`.
pub(crate) fn power_control_point<
    D: crate::executor::wait::PhyShortDelay,
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyAccess,
    request: PhyPowerControlPointRequest,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<PhyPowerControlPointOutcome, PhyFault> {
    let arm = crate::tx::calibration::tone_arm(request.clear_tone_after_ready);
    let mut serial_error = request.initial_serial_error;
    let mut previous_error = 2_i16;
    let mut iteration = 0_u8;
    loop {
        let requested = requested_attenuation(request.base_attenuation, serial_error);
        crate::hardware::configure_phy_power_control_tone(
            registers,
            request.tone_selector,
            requested,
        );
        let mut powers = [0_i16; 2];
        for power in &mut powers {
            let sample = crate::tx::sar::tone_sar::<D, K>(
                counter,
                registers,
                TWO_SAMPLES,
                crate::tx::sar::ReadyPoll::Tone,
                arm,
                record,
                site,
            )?;
            *power = phy_tx_power_db(sample, request.reference_codes, request.power_offset);
        }
        let [first, second] = powers;
        let error = crate::calibration::math::saturate_signed(
            i32::from(average_measured_power(first, second).wrapping_sub(request.target)),
            24,
            -24,
        ) as i16;
        let converged = (error == 0 && iteration != 0) || (error == -1 && previous_error == 1);
        let hit_limit = (requested == 0 && error < 0) || (requested == 100 && error > 0);
        if converged || hit_limit || iteration.wrapping_add(1) == POWER_CONTROL_MAX_ITERATIONS {
            crate::hardware::stop_phy_power_detector_tone(registers);
            // Complete ROM `phy_rfcal_pwrctrl` saturates only values below
            // -24. Wi-Fi's baseline 52 naturally caps the positive side at
            // 48, while Bluetooth's baseline 8 legitimately reaches 92.
            let raw = i16::from(requested).wrapping_sub(request.base_attenuation);
            return Ok(PhyPowerControlPointOutcome {
                identity: request.identity,
                correction: raw.max(-24) as i8,
                attenuation: requested,
                iterations: iteration.wrapping_add(1),
            });
        }
        let mut serial = serial_error.wrapping_add(error);
        if !(-2..=2).contains(&error) {
            serial = serial.wrapping_sub(error >> 2);
        }
        serial_error = serial;
        previous_error = error;
        iteration = iteration.wrapping_add(1);
    }
}

/// The longest [`tx_power`]'s calibration spins: the environment's two
/// ends, each channel's table frequency, capacitance write and point, and
/// the two reference codes.
#[cfg(test)]
pub(crate) const TX_POWER_BOUND: oer_portable_time::Duration = {
    let byte_write =
        crate::analog::i2c::COMMAND_WAITS * crate::executor::wait::poll::OBSERVATION_MICROS;
    oer_portable_time::Duration::from_micros(
        crate::tx::calibration::ENTER_TX_CALIBRATION_BOUND.as_micros()
            + crate::tx::calibration::EXIT_TX_CALIBRATION_BOUND.as_micros()
            + CHANNEL_CODES.len() as u64
                * (crate::analog::rfpll::SET_TABLE_FREQUENCY_BOUND.as_micros()
                    + byte_write
                    + POWER_CONTROL_POINT_BOUND.as_micros())
            + 2 * 4 * crate::tx::sar::TONE_CONVERSION_BOUND.as_micros(),
    )
};

/// What the points of a calibration found so far.
struct Points {
    reference_codes: [i16; 2],
    power_curve: [i8; 3],
    point_corrections: [i8; 3],
    attenuation: u8,
}

/// `phy_tx_pwctrl_init`, whole: nothing when the parameters say the PHY is
/// already calibrated; otherwise `phy_tx_pwctrl_init_cal_new` in `mode`.
/// Wi-Fi in the TX calibration's environment
/// ([`crate::tx::calibration::TxCalibration`]): for each of channels 1, 6
/// and 11 its table frequency and its capacitance, on the first the two
/// reference codes, then its point ([`power_control_point`]). Bluetooth,
/// in its parent's environment: channel six's capacitance, then for each
/// channel its table frequency and its point. Then the power adjustment
/// from the first point.
///
/// # Errors
///
/// [`PhyFault::Pbus`]: a force test of the environment ran out;
/// [`PhyFault::FrequencyReady`] or [`PhyFault::AnalogBus`]: a table
/// frequency or the capacitance's write; [`PhyFault::SarReady`]: a
/// conversion, the record keeping `site`. The environment is left on
/// every way out.
pub(crate) fn tx_power<
    D: crate::executor::wait::PhyShortDelay,
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyContext,
    parameters: PhyTxPowerParameters,
    mode: PhyTxPowerMode,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<PhyTxPowerOutcome, PhyFault> {
    let points = if parameters.already_calibrated {
        Points {
            reference_codes: parameters.reference_codes,
            power_curve: [0; 3],
            point_corrections: [0; 3],
            attenuation: parameters.initial_attenuation,
        }
    } else {
        match mode {
            PhyTxPowerMode::Wifi => crate::scope::within(
                crate::tx::calibration::TxCalibration::<D, K, _>::new(
                    counter,
                    registers,
                    record,
                    parameters.environment,
                ),
                |environment| {
                    let (registers, record) = environment.parts();
                    calibrate::<D, K>(counter, registers, parameters, mode, record, site)
                },
            )?,
            PhyTxPowerMode::Bluetooth { .. } => {
                calibrate::<D, K>(counter, registers, parameters, mode, record, site)?
            }
        }
    };
    // The first point outside the mode's accepted range shifts every
    // point and the adjustment by its distance from the mode's centre.
    let (power_curve, power_adjustment) = if parameters.already_calibrated {
        (points.power_curve, 0)
    } else {
        let shift = shift_of(mode, points.power_curve[0]);
        (
            points.power_curve.map(|point| point.wrapping_sub(shift)),
            56_i16
                .wrapping_sub(i16::from(parameters.target_adjustment))
                .wrapping_add(i16::from(shift)) as i8,
        )
    };
    Ok(PhyTxPowerOutcome {
        reference_codes: points.reference_codes,
        power_curve,
        point_corrections: points.point_corrections,
        power_adjustment,
        final_attenuation: points.attenuation,
        // The Wi-Fi calibration publishes its final channel into the
        // shared PHY state. The vendor Bluetooth wrapper reuses the
        // three-channel calibration search without publishing that
        // implementation detail into the same field.
        current_channel: match (parameters.already_calibrated, mode) {
            (true, _) | (false, PhyTxPowerMode::Bluetooth { .. }) => 0,
            (false, PhyTxPowerMode::Wifi) => 11,
        },
        calibration_performed: !parameters.already_calibrated,
    })
}

/// The shift of every point when the first lies outside the mode's
/// accepted range: its distance from the mode's centre, within ±40.
fn shift_of(mode: PhyTxPowerMode, first: i8) -> i8 {
    let first = i16::from(first);
    if mode.accepted_first_power().contains(&first) {
        0
    } else {
        crate::calibration::math::saturate_signed(
            i32::from(first.wrapping_sub(mode.adjustment_center())),
            40,
            -40,
        ) as i8
    }
}

/// `phy_tx_pwctrl_init_cal_new`'s channels, in the environment its mode
/// names.
fn calibrate<
    D: crate::executor::wait::PhyShortDelay,
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyAccess,
    parameters: PhyTxPowerParameters,
    mode: PhyTxPowerMode,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<Points, PhyFault> {
    use crate::record::WaitSite;
    let mut points = Points {
        reference_codes: parameters.reference_codes,
        power_curve: [0; 3],
        point_corrections: [0; 3],
        attenuation: parameters.initial_attenuation,
    };
    if let PhyTxPowerMode::Bluetooth { .. } = mode {
        crate::analog::i2c::write_byte(
            counter,
            registers,
            TX_CAP_BYTE,
            tx_cap_value(parameters.capacitance, 6),
            record,
            WaitSite::TxCalibrationField,
        )?;
    }
    let mut channel = Some(PointChannel::FIRST);
    while let Some(this) = channel {
        crate::analog::rfpll::set_table_frequency::<D, K>(
            counter,
            registers,
            this.at(&CHANNEL_FREQUENCIES),
            record,
            WaitSite::TxPowerFrequency,
        )?;
        if mode == PhyTxPowerMode::Wifi {
            crate::analog::i2c::write_byte(
                counter,
                registers,
                TX_CAP_BYTE,
                tx_cap_value(parameters.capacitance, this.at(&CHANNEL_CODES)),
                record,
                WaitSite::TxCalibrationField,
            )?;
            if this == PointChannel::FIRST {
                points.reference_codes = reference_codes::<D, K>(
                    counter,
                    registers,
                    parameters.clear_tone_after_ready,
                    record,
                    site,
                )?;
            }
        }
        let base_attenuation = mode.base_attenuation();
        let outcome = power_control_point::<D, K>(
            counter,
            registers,
            PhyPowerControlPointRequest {
                identity: this.get(),
                target: 56_i16.wrapping_sub(i16::from(parameters.target_adjustment)),
                tone_selector: mode.tone_selector(),
                base_attenuation,
                initial_serial_error: i16::from(points.attenuation).wrapping_sub(base_attenuation),
                power_offset: parameters.power_offset,
                reference_codes: points.reference_codes,
                // `phy_tx_pwctrl_init_cal_new` forces the vendor's
                // `phy_param[0x1aa] = 1` around all three point searches.
                clear_tone_after_ready: true,
            },
            record,
            site,
        )?;
        *this.slot(&mut points.point_corrections) = outcome.correction;
        let point = if this.get() == 1 {
            outcome.correction.wrapping_add(2)
        } else {
            outcome.correction
        };
        *this.slot(&mut points.power_curve) = point;
        points.attenuation = point.wrapping_add(base_attenuation as i8) as u8;
        channel = this.next();
    }
    Ok(points)
}

/// The SAR's two reference codes: the reference tone, then for each code
/// its control written and four tone conversions; then the last control.
fn reference_codes<
    D: crate::executor::wait::PhyShortDelay,
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyAccess,
    clear_tone_after_ready: bool,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<[i16; 2], PhyFault> {
    use oer_chips_esp32s31_hal::radio::phy::power_detector::write_reference;
    let [first, second, last] = REFERENCE_CONTROLS;
    crate::hardware::configure_phy_power_control_tone(registers, 0x80, 0x50);
    let mut codes = [0_i16; 2];
    for (code, control) in codes.iter_mut().zip([first, second]) {
        write_reference(registers, control);
        *code = crate::tx::sar::tone_sar::<D, K>(
            counter,
            registers,
            FOUR_SAMPLES,
            crate::tx::sar::ReadyPoll::Tone,
            crate::tx::calibration::tone_arm(clear_tone_after_ready),
            record,
            site,
        )? as i16;
    }
    write_reference(registers, last);
    Ok(codes)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxPowerBindingError {
    NotDirectMmio,
}

/// The actions this binding admits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
enum PhyPowerControlPointMmioAction {
    ConfigureTone {
        identity: u8,
        iteration: u8,
        selector: u16,
        attenuation: u8,
    },
    StopTone {
        identity: u8,
    },
}

#[derive(Debug, Eq, PartialEq)]
#[cfg(test)]
pub struct PhyPowerControlPointMmioBinding {
    action: PhyPowerControlPointMmioAction,
}

#[cfg(test)]
impl PhyPowerControlPointMmioBinding {
    #[cfg(test)]
    pub fn new(action: PhyPowerControlPointAction) -> Result<Self, PhyTxPowerBindingError> {
        let action = match action {
            PhyPowerControlPointAction::ConfigureTone {
                identity,
                iteration,
                selector,
                attenuation,
            } => PhyPowerControlPointMmioAction::ConfigureTone {
                identity,
                iteration,
                selector,
                attenuation,
            },
            PhyPowerControlPointAction::StopTone { identity } => {
                PhyPowerControlPointMmioAction::StopTone { identity }
            }
            _ => return Err(PhyTxPowerBindingError::NotDirectMmio),
        };
        Ok(Self { action })
    }

    #[cfg(test)]
    pub fn execute_target(
        self,
        registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyAccess,
    ) -> PhyPowerControlPointCompletion {
        match self.action {
            PhyPowerControlPointMmioAction::ConfigureTone {
                identity,
                iteration,
                selector,
                attenuation,
            } => {
                crate::hardware::configure_phy_power_control_tone(registers, selector, attenuation);
                PhyPowerControlPointCompletion::ToneConfigured {
                    identity,
                    iteration,
                    selector,
                    attenuation,
                }
            }
            PhyPowerControlPointMmioAction::StopTone { identity } => {
                crate::hardware::stop_phy_power_detector_tone(registers);
                PhyPowerControlPointCompletion::ToneStopped { identity }
            }
        }
    }
}

/// The actions this binding admits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
enum PhyTxPowerMmioAction {
    ConfigureTone { selector: u16, attenuation: u8 },
    WriteReferenceControl { value: u16 },
}

#[derive(Debug, Eq, PartialEq)]
#[cfg(test)]
pub struct PhyTxPowerMmioBinding {
    action: PhyTxPowerMmioAction,
}

#[cfg(test)]
impl PhyTxPowerMmioBinding {
    #[cfg(test)]
    pub fn new(action: PhyTxPowerAction) -> Result<Self, PhyTxPowerBindingError> {
        let action = match action {
            PhyTxPowerAction::ConfigureTone {
                selector,
                attenuation,
                enabled: true,
            } => PhyTxPowerMmioAction::ConfigureTone {
                selector,
                attenuation,
            },
            PhyTxPowerAction::WriteReferenceControl { value } => {
                PhyTxPowerMmioAction::WriteReferenceControl { value }
            }
            _ => return Err(PhyTxPowerBindingError::NotDirectMmio),
        };
        Ok(Self { action })
    }

    #[cfg(test)]
    pub fn execute_target(
        self,
        registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyAccess,
    ) -> PhyTxPowerCompletion {
        match self.action {
            PhyTxPowerMmioAction::ConfigureTone {
                selector,
                attenuation,
            } => {
                crate::hardware::configure_phy_power_control_tone(registers, selector, attenuation);
                PhyTxPowerCompletion::ToneConfigured {
                    selector,
                    attenuation,
                    enabled: true,
                }
            }
            PhyTxPowerMmioAction::WriteReferenceControl { value } => {
                oer_chips_esp32s31_hal::radio::phy::power_detector::write_reference(
                    registers, value,
                );
                PhyTxPowerCompletion::ReferenceControlWritten { value }
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxPowerExternalBindingError {
    UnsupportedAction,
    IncompleteTransaction,
    UnexpectedOutcome,
}

#[derive(Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyPowerControlPointExternalBinding {
    Mmio(PhyPowerControlPointMmioBinding),
    ToneSar(crate::tx::calibration::PhyToneSarExternalBinding),
}

#[cfg(test)]
impl PhyPowerControlPointExternalBinding {
    #[cfg(test)]
    pub fn lower(
        action: PhyPowerControlPointAction,
    ) -> Result<Self, PhyTxPowerExternalBindingError> {
        match action {
            PhyPowerControlPointAction::ConfigureTone { .. }
            | PhyPowerControlPointAction::StopTone { .. } => {
                PhyPowerControlPointMmioBinding::new(action)
                    .map(Self::Mmio)
                    .map_err(|_| PhyTxPowerExternalBindingError::UnsupportedAction)
            }
            PhyPowerControlPointAction::ToneSar(action) => {
                crate::tx::calibration::PhyToneSarExternalBinding::lower(action)
                    .map(Self::ToneSar)
                    .map_err(|_| PhyTxPowerExternalBindingError::UnsupportedAction)
            }
            PhyPowerControlPointAction::Complete(_) | PhyPowerControlPointAction::Failed(_) => {
                Err(PhyTxPowerExternalBindingError::UnsupportedAction)
            }
        }
    }
}

#[derive(Debug, Eq, PartialEq)]
#[cfg(test)]
pub struct PhyTxPowerI2cBinding {
    address: Address,
    value: u8,
    transaction: crate::calibration::cold::PhyColdI2cTransaction,
}

#[cfg(test)]
impl PhyTxPowerI2cBinding {
    #[cfg(test)]
    pub fn new(action: PhyTxPowerAction) -> Result<Self, PhyTxPowerExternalBindingError> {
        let PhyTxPowerAction::WriteI2c { address, value } = action else {
            return Err(PhyTxPowerExternalBindingError::UnsupportedAction);
        };
        Ok(Self {
            address,
            value,
            transaction: crate::calibration::cold::PhyColdI2cTransaction::new(
                crate::calibration::cold::PhyColdI2cRequest::write_byte(address, value),
            ),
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
    pub fn into_completion(self) -> Result<PhyTxPowerCompletion, PhyTxPowerExternalBindingError> {
        match self.transaction.action() {
            crate::calibration::cold::PhyColdI2cAction::Complete(
                crate::calibration::cold::PhyColdI2cOutcome::Written { address },
            ) if address == self.address => Ok(PhyTxPowerCompletion::I2cWritten {
                address: self.address,
                value: self.value,
            }),
            crate::calibration::cold::PhyColdI2cAction::Complete(_) => {
                Err(PhyTxPowerExternalBindingError::UnexpectedOutcome)
            }
            _ => Err(PhyTxPowerExternalBindingError::IncompleteTransaction),
        }
    }
}

/// Exhaustive lowering of every non-terminal `phy_tx_pwctrl_init` action.
#[derive(Debug, Eq, PartialEq)]
#[cfg(test)]
pub enum PhyTxPowerExternalBinding {
    Environment(crate::tx::calibration::PhyTxCalibrationEnvironmentExternalBinding),
    Rfpll(TableFrequency),
    I2c(PhyTxPowerI2cBinding),
    Mmio(PhyTxPowerMmioBinding),
    ToneSar(crate::tx::calibration::PhyToneSarExternalBinding),
    Point(PhyPowerControlPointExternalBinding),
}

#[cfg(test)]
impl PhyTxPowerExternalBinding {
    #[cfg(test)]
    pub fn lower(action: PhyTxPowerAction) -> Result<Self, PhyTxPowerExternalBindingError> {
        match action {
            PhyTxPowerAction::Environment(action) => {
                crate::tx::calibration::PhyTxCalibrationEnvironmentExternalBinding::lower(action)
                    .map(Self::Environment)
                    .map_err(|_| PhyTxPowerExternalBindingError::UnsupportedAction)
            }
            PhyTxPowerAction::Rfpll(frequency) => Ok(Self::Rfpll(frequency)),
            PhyTxPowerAction::WriteI2c { .. } => PhyTxPowerI2cBinding::new(action).map(Self::I2c),
            PhyTxPowerAction::ConfigureTone { .. }
            | PhyTxPowerAction::WriteReferenceControl { .. } => PhyTxPowerMmioBinding::new(action)
                .map(Self::Mmio)
                .map_err(|_| PhyTxPowerExternalBindingError::UnsupportedAction),
            PhyTxPowerAction::ToneSar(action) => {
                crate::tx::calibration::PhyToneSarExternalBinding::lower(action)
                    .map(Self::ToneSar)
                    .map_err(|_| PhyTxPowerExternalBindingError::UnsupportedAction)
            }
            PhyTxPowerAction::Point(action) => {
                PhyPowerControlPointExternalBinding::lower(action).map(Self::Point)
            }
            PhyTxPowerAction::Complete(_) | PhyTxPowerAction::Failed(_) => {
                Err(PhyTxPowerExternalBindingError::UnsupportedAction)
            }
        }
    }
}

#[cfg(test)]
mod tests;
