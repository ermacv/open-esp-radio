//! Event-driven ESP32-S31 PHY cold-initialization operations.
//!
//! Unique typed software state lives in [`crate::state::PhyState`]. This
//! module contains only the hardware-operation graph and its bound external
//! completions.

use crate::analog::{
    crystal_duty::XtalDutyCalibrationParameters,
    frequency::PhyChannelFrequencyInitRequest,
    i2c::{
        FilterDcapParameters, PhyRfInitParameterSnapshot, PhyRfInitPrefixAction,
        PhyRfInitPrefixCompletion, PhyRfInitPrefixOutcome, PhyRfInitPrefixRead,
        PhyRfInitPrefixTransition, PhyRfInitPrefixTransitionError,
    },
};

pub use crate::state::PhyState;

/// What the cold calibration measured and the wake and the diagnostic
/// snapshot read: the RC calibration, the I2C command memory's parameter
/// 0x18e and the three crystal duties. Made only here, from a completed
/// prefix, and written into the state's place, which the cold transition
/// is lent; every registration first writes [`ColdResults::UNMEASURED`]
/// there.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ColdResults {
    parameter: PhyRfInitParameterSnapshot,
    xtal_duty: [u8; 3],
}

impl ColdResults {
    /// The place's value before its registration's cold calibration: the
    /// vendor's initial data (all zero).
    pub(crate) const UNMEASURED: Self = Self {
        parameter: PhyRfInitParameterSnapshot::new(
            crate::analog::i2c::RcCalibration::UNMEASURED,
            0,
        ),
        xtal_duty: [0; 3],
    };

    /// Write the results of a prefix that ended initialized into `self`,
    /// the state's place; a prefix that ended otherwise writes nothing.
    const fn write(&mut self, outcome: &PhyRfInitPrefixOutcome) {
        if let PhyRfInitPrefixOutcome::ChannelFrequencyInitialized {
            parameter,
            xtal_duty,
            ..
        } = outcome
        {
            self.parameter = *parameter;
            self.xtal_duty = [
                xtal_duty.initial_duty,
                xtal_duty.low_frequency.best_candidate,
                xtal_duty.high_frequency.best_candidate,
            ];
        }
    }

    /// Results made of their parts, for the tests of their readers.
    #[cfg(test)]
    pub(crate) const fn of_parts(
        parameter: PhyRfInitParameterSnapshot,
        xtal_duty: [u8; 3],
    ) -> Self {
        Self {
            parameter,
            xtal_duty,
        }
    }

    /// The parameters the wake's I2C and frequency children take.
    pub const fn parameter(&self) -> PhyRfInitParameterSnapshot {
        self.parameter
    }

    /// The initial duty and the low and high passes' best candidates.
    pub const fn xtal_duty(&self) -> [u8; 3] {
        self.xtal_duty
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyColdLoweringError {
    UnsupportedAction,
    HardwareRestoreInvariant,
}

#[derive(Debug, Eq, PartialEq)]
pub struct PhyColdMmioBinding {
    outer_action: PhyRfInitPrefixAction,
}

impl PhyColdMmioBinding {
    pub fn new(outer_action: PhyRfInitPrefixAction) -> Result<Self, PhyColdLoweringError> {
        if lower_prefix_mmio_completion(outer_action).is_none() {
            return Err(PhyColdLoweringError::UnsupportedAction);
        }
        Ok(Self { outer_action })
    }

    pub fn into_completion(self) -> Result<PhyRfInitPrefixCompletion, PhyColdLoweringError> {
        lower_prefix_mmio_completion(self.outer_action)
            .ok_or(PhyColdLoweringError::UnsupportedAction)
    }

    /// Execute exactly one finite target MMIO transaction and consume its
    /// identity token.
    pub fn execute_target<R: oer_chips_esp32s31_hal::system::owner::SharedPhyAccess>(
        self,
        registers: &mut R,
        settle_temperature_reset: impl FnOnce(),
    ) -> Result<PhyRfInitPrefixCompletion, PhyColdLoweringError> {
        match self.outer_action {
            PhyRfInitPrefixAction::ConfigureFeBbClock => {
                registers.open_frontend_baseband_internal_clocks();
                oer_chips_esp32s31_hal::radio::phy::analog_i2c::enable_frontend_baseband_power(
                    registers,
                );
                return self.into_completion();
            }
            PhyRfInitPrefixAction::ConfigurePowerDetectorRegisters => {
                oer_chips_esp32s31_hal::radio::phy::power_detector::initialize_registers(registers)
                    .map_err(|_| PhyColdLoweringError::HardwareRestoreInvariant)?;
                return self.into_completion();
            }
            PhyRfInitPrefixAction::ConfigureTxPowerControlBackground => {
                oer_chips_esp32s31_hal::radio::phy::power_detector::configure_background(registers);
                return self.into_completion();
            }
            PhyRfInitPrefixAction::ConfigureTemperatureSensorRead => {
                oer_chips_esp32s31_hal::radio::phy::temperature::initialize(
                    registers,
                    settle_temperature_reset,
                )
                .map_err(|_| PhyColdLoweringError::HardwareRestoreInvariant)?;
                return self.into_completion();
            }
            PhyRfInitPrefixAction::ConfigureBbpllCalibration { calibration } => {
                oer_chips_esp32s31_hal::radio::phy::i2c::configure_bbpll_calibration(
                    registers,
                    calibration,
                );
                return self.into_completion();
            }
            PhyRfInitPrefixAction::ConfigureI2cClockSelection => {
                oer_chips_esp32s31_hal::radio::phy::i2c::configure_clock_selection(registers);
                return self.into_completion();
            }
            PhyRfInitPrefixAction::ConfigureI2cMasterRegisters => {
                oer_chips_esp32s31_hal::radio::phy::i2c::configure_master_registers(registers);
                return self.into_completion();
            }
            _ => {}
        }

        match self.outer_action {
            PhyRfInitPrefixAction::ConfigureFrontEndRegisters => {
                crate::hardware::configure_phy_front_end_registers(registers)
            }
            PhyRfInitPrefixAction::ConfigureI2cMasterCommandMemory { parameter } => {
                crate::analog::i2c::configure_i2c_master_command_memory(registers, parameter)
            }
            PhyRfInitPrefixAction::ConfigureFrontEndRegisterUpdate => {
                crate::hardware::configure_phy_front_end_update(registers)
            }
            _ => return Err(PhyColdLoweringError::UnsupportedAction),
        }
        self.into_completion()
    }
}

fn lower_prefix_mmio_completion(
    action: PhyRfInitPrefixAction,
) -> Option<PhyRfInitPrefixCompletion> {
    match action {
        PhyRfInitPrefixAction::ConfigureFeBbClock => {
            Some(PhyRfInitPrefixCompletion::FeBbClockConfigured)
        }
        PhyRfInitPrefixAction::ConfigureBbpllCalibration { .. } => {
            Some(PhyRfInitPrefixCompletion::BbpllCalibrationConfigured)
        }
        PhyRfInitPrefixAction::ConfigureI2cClockSelection => {
            Some(PhyRfInitPrefixCompletion::I2cClockSelectionConfigured)
        }
        PhyRfInitPrefixAction::ConfigureI2cMasterRegisters => {
            Some(PhyRfInitPrefixCompletion::I2cMasterRegistersConfigured)
        }
        PhyRfInitPrefixAction::ConfigurePowerDetectorRegisters => {
            Some(PhyRfInitPrefixCompletion::PowerDetectorRegistersConfigured)
        }
        PhyRfInitPrefixAction::ConfigureFrontEndRegisters => {
            Some(PhyRfInitPrefixCompletion::FrontEndRegistersConfigured)
        }
        PhyRfInitPrefixAction::ConfigureTemperatureSensorRead => {
            Some(PhyRfInitPrefixCompletion::TemperatureSensorReadConfigured)
        }
        PhyRfInitPrefixAction::ConfigureTxPowerControlBackground => {
            Some(PhyRfInitPrefixCompletion::TxPowerControlBackgroundConfigured)
        }
        PhyRfInitPrefixAction::ConfigureI2cMasterCommandMemory { .. } => {
            Some(PhyRfInitPrefixCompletion::I2cMasterCommandMemoryConfigured)
        }
        PhyRfInitPrefixAction::ConfigureFrontEndRegisterUpdate => {
            Some(PhyRfInitPrefixCompletion::FrontEndRegisterUpdateConfigured)
        }
        _ => None,
    }
}

/// One timer edge belonging to one exact RF-init action.
///
/// The value owns no timer implementation and cannot wake itself. The outer
/// Rust executor arms its timer from [`micros`](Self::micros), then consumes
/// this binding only when that timer reports expiry.
#[derive(Debug, Eq, PartialEq)]
pub struct PhyColdTimerBinding {
    outer_action: PhyRfInitPrefixAction,
    micros: u32,
}

impl PhyColdTimerBinding {
    pub fn new(outer_action: PhyRfInitPrefixAction) -> Result<Self, PhyColdLoweringError> {
        let micros = match outer_action {
            PhyRfInitPrefixAction::DelayMicros(micros) => micros,
            _ => return Err(PhyColdLoweringError::UnsupportedAction),
        };
        Ok(Self {
            outer_action,
            micros,
        })
    }

    #[cfg(test)]
    pub const fn outer_action(&self) -> PhyRfInitPrefixAction {
        self.outer_action
    }

    pub const fn micros(&self) -> u32 {
        self.micros
    }

    pub fn into_elapsed_completion(
        self,
    ) -> Result<PhyRfInitPrefixCompletion, PhyColdLoweringError> {
        match self.outer_action {
            PhyRfInitPrefixAction::DelayMicros(_) => Ok(PhyRfInitPrefixCompletion::DelayElapsed),
            _ => Err(PhyColdLoweringError::UnsupportedAction),
        }
    }
}

/// Exactly one lowered external operation owned by the cold-init executor.
///
/// Unsupported nested actions are rejected during construction; there is no
/// generic vendor callback or synchronous fallback variant.
#[derive(Debug, Eq, PartialEq)]
pub enum PhyColdExternalBinding {
    /// A configuration operation, whole: its driver runs
    /// [`crate::analog::i2c::i2c_configuration`] and gives the prefix
    /// [`PhyRfInitPrefixCompletion::I2cConfigured`].
    I2cConfiguration(oer_chips_esp32s31_hal::radio::phy::i2c::PhyI2cConfigurationOperation),
    /// The analog supply's opening, whole: its driver runs
    /// [`crate::analog::i2c::open_i2c_xpd`].
    OpenI2cXpd,
    /// The ADC rate, whole: its driver runs [`crate::analog::i2c::adc_rate`].
    AdcRate(oer_chips_esp32s31_hal::radio::phy::i2c::PhyAdcRate),
    /// The RC calibration, whole: its driver runs
    /// [`crate::analog::i2c::rc_calibration`].
    RcCalibration,
    /// The filter DCAP, whole: its driver runs
    /// [`crate::analog::i2c::filter_dcap`].
    FilterDcap(FilterDcapParameters),
    /// One read of the analog bus: its driver runs
    /// [`crate::analog::i2c::read_byte`] or [`crate::analog::i2c::read_field`].
    Read(PhyRfInitPrefixRead),
    /// The first initialization stage, whole: its driver runs
    /// [`crate::analog::i2c::i2c_init1`].
    I2cInit1(PhyRfInitParameterSnapshot),
    /// The charge pump calibration, whole: its driver runs
    /// [`crate::analog::i2c::rfpll_charge_pump`].
    RfpllChargePump,
    Mmio(PhyColdMmioBinding),
    /// The PBUS clear, whole: its driver runs
    /// [`crate::analog::pbus::pbus_clear`].
    PbusClear,
    /// The crystal-duty calibration, whole: its driver runs
    /// [`crate::analog::crystal_duty::crystal_duty`].
    CrystalDuty(XtalDutyCalibrationParameters),
    /// The channel frequency's initialization, whole: its driver runs
    /// [`crate::analog::frequency::channel_frequency_init`].
    ChannelFrequencyInit(PhyChannelFrequencyInitRequest),
    Timer(PhyColdTimerBinding),
}

impl PhyColdExternalBinding {
    pub fn lower(action: PhyRfInitPrefixAction) -> Result<Self, PhyColdLoweringError> {
        match action {
            PhyRfInitPrefixAction::PbusClear => return Ok(Self::PbusClear),
            PhyRfInitPrefixAction::I2cConfiguration(operation) => {
                return Ok(Self::I2cConfiguration(operation));
            }
            PhyRfInitPrefixAction::OpenI2cXpd => return Ok(Self::OpenI2cXpd),
            PhyRfInitPrefixAction::AdcRate(rate) => return Ok(Self::AdcRate(rate)),
            PhyRfInitPrefixAction::RcCalibration => return Ok(Self::RcCalibration),
            PhyRfInitPrefixAction::FilterDcap(parameters) => {
                return Ok(Self::FilterDcap(parameters));
            }
            PhyRfInitPrefixAction::Read(read) => return Ok(Self::Read(read)),
            PhyRfInitPrefixAction::I2cInit1(parameter) => return Ok(Self::I2cInit1(parameter)),
            PhyRfInitPrefixAction::RfpllChargePump => return Ok(Self::RfpllChargePump),
            PhyRfInitPrefixAction::XtalDuty(parameters) => {
                return Ok(Self::CrystalDuty(parameters));
            }
            PhyRfInitPrefixAction::ChannelFrequency(request) => {
                return Ok(Self::ChannelFrequencyInit(request));
            }
            _ => {}
        }
        if let Ok(binding) = PhyColdMmioBinding::new(action) {
            return Ok(Self::Mmio(binding));
        }
        if let Ok(binding) = PhyColdTimerBinding::new(action) {
            return Ok(Self::Timer(binding));
        }
        Err(PhyColdLoweringError::UnsupportedAction)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyColdLocalStep {
    /// Hardware, timer, or observation work must be completed externally.
    External(PhyRfInitPrefixAction),
    Complete(PhyRfInitPrefixOutcome),
}

/// Error from the single-owner composition around `phy_rf_init`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyColdTransitionError {
    WrongCompletion,
    AlreadyComplete,
}

impl From<PhyRfInitPrefixTransitionError> for PhyColdTransitionError {
    fn from(error: PhyRfInitPrefixTransitionError) -> Self {
        match error {
            PhyRfInitPrefixTransitionError::WrongCompletion => Self::WrongCompletion,
            PhyRfInitPrefixTransitionError::AlreadyComplete => Self::AlreadyComplete,
        }
    }
}

/// `phy_rf_init` transition over the PHY state each step is lent.
///
/// [`step_local`](Self::step_local) performs at most one finite state action.
/// It never loops, polls hardware, creates a waker, or retries a busy
/// transaction.  All non-local actions are returned verbatim to the target
/// executor and require one identity-bound external completion.
pub struct PhyRfColdInit {
    transition: PhyRfInitPrefixTransition,
}

impl PhyRfColdInit {
    pub const fn new() -> Self {
        Self {
            transition: PhyRfInitPrefixTransition::new(),
        }
    }

    pub fn step_local(&mut self, state: &mut PhyState) -> PhyColdLocalStep {
        match self.transition.action() {
            PhyRfInitPrefixAction::Complete(outcome) => {
                state.cold_results_mut().write(&outcome);
                PhyColdLocalStep::Complete(outcome)
            }
            external => PhyColdLocalStep::External(external),
        }
    }

    pub fn advance_external(
        &mut self,
        state: &mut PhyState,
        completion: PhyRfInitPrefixCompletion,
    ) -> Result<(), PhyColdTransitionError> {
        self.transition.advance(completion)?;
        if let PhyRfInitPrefixAction::Complete(outcome) = self.transition.action() {
            state.cold_results_mut().write(&outcome);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
