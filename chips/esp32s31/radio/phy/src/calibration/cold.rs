//! Event-driven ESP32-S31 PHY cold-initialization operations.
//!
//! Unique typed software state lives in [`crate::state::PhyState`]. This
//! module contains only the hardware-operation graph and its bound external
//! completions.

use crate::analog::{
    crystal_duty::XtalDutyCalibrationParameters,
    frequency::PhyChannelFrequencyInitRequest,
    i2c::{
        Address, Field, FilterDcapParameters, PhyRfInitParameterSnapshot, PhyRfInitPrefixAction,
        PhyRfInitPrefixCompletion, PhyRfInitPrefixOutcome, PhyRfInitPrefixRead,
        PhyRfInitPrefixTransition, PhyRfInitPrefixTransitionError,
    },
};
use crate::serial::PhyI2cError;

pub use crate::state::{PhyRegisterTemperatureControl, PhyState};

/// What the cold calibration measured and the wake and the diagnostic
/// snapshot read: the RC calibration, the I2C command memory's parameter
/// 0x18e and the three crystal duties. Made only here, from a completed
/// prefix, and written whole into the state's place; every registration
/// first writes [`ColdResults::UNMEASURED`] there.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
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

    /// The results of a prefix that ended initialized; none of another.
    const fn of(outcome: PhyRfInitPrefixOutcome) -> Option<Self> {
        match outcome {
            PhyRfInitPrefixOutcome::ChannelFrequencyInitialized {
                parameter,
                xtal_duty,
                ..
            } => Some(Self {
                parameter,
                xtal_duty: [
                    xtal_duty.initial_duty,
                    xtal_duty.low_frequency.best_candidate,
                    xtal_duty.high_frequency.best_candidate,
                ],
            }),
            _ => None,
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
use oer_chips_esp32s31_hal::radio::phy::i2c::Placed;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyColdI2cRequest {
    ReadByte { address: Address },
    ReadField { field: Field },
    WriteByte { address: Address, value: u8 },
    WriteField { value: Placed },
}

impl PhyColdI2cRequest {
    pub const fn read_byte(address: Address) -> Self {
        Self::ReadByte { address }
    }

    pub const fn read_field(field: Field) -> Self {
        Self::ReadField { field }
    }

    pub const fn write_byte(address: Address, value: u8) -> Self {
        Self::WriteByte { address, value }
    }

    pub const fn write_field(value: Placed) -> Self {
        Self::WriteField { value }
    }

    pub const fn address(self) -> Address {
        match self {
            Self::ReadByte { address } | Self::WriteByte { address, .. } => address,
            Self::ReadField { field } => field.address(),
            Self::WriteField { value } => value.address(),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyColdI2cAction {
    StartRead { address: Address },
    AwaitReadCompletionEdge { address: Address },
    StartWrite { address: Address, value: u8 },
    AwaitWriteCompletionEdge { address: Address },
    Complete(PhyColdI2cOutcome),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyColdI2cOutcome {
    Read { address: Address, value: u8 },
    Written { address: Address },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyColdI2cObservation {
    /// The externally delivered edge arrived before the peripheral completed.
    ///
    /// The transaction remains unchanged and does not arrange another wake.
    /// Only a new hardware edge or an outer deadline may call the observation
    /// method again.
    StillPending,
    EdgeConsumed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyColdI2cError {
    BusyAtStart,
    UnroutedAddress,
    WrongEdge,
    AlreadyComplete,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PhyColdI2cPhase {
    StartRead,
    AwaitRead,
    StartWrite(u8),
    AwaitWrite,
    Complete(PhyColdI2cOutcome),
}

/// One nonblocking PHY-I2C transaction, including masked read/modify/write.
///
/// Start and completion are different states.  Observing `Busy` after an
/// externally delivered edge leaves the state at `Await*` and returns
/// [`PhyColdI2cObservation::StillPending`]; it does not spin, retry, register a
/// waker, or request an executor poll.  A separate owner must provide either a
/// later hardware edge or a deadline.
#[derive(Debug, Eq, PartialEq)]
pub struct PhyColdI2cTransaction {
    request: PhyColdI2cRequest,
    phase: PhyColdI2cPhase,
}

impl PhyColdI2cTransaction {
    pub const fn new(request: PhyColdI2cRequest) -> Self {
        let phase = match request {
            PhyColdI2cRequest::ReadByte { .. }
            | PhyColdI2cRequest::ReadField { .. }
            | PhyColdI2cRequest::WriteField { .. } => PhyColdI2cPhase::StartRead,
            PhyColdI2cRequest::WriteByte { value, .. } => PhyColdI2cPhase::StartWrite(value),
        };
        Self { request, phase }
    }

    #[inline]
    pub const fn action(&self) -> PhyColdI2cAction {
        let address = self.request.address();
        match self.phase {
            PhyColdI2cPhase::StartRead => PhyColdI2cAction::StartRead { address },
            PhyColdI2cPhase::AwaitRead => PhyColdI2cAction::AwaitReadCompletionEdge { address },
            PhyColdI2cPhase::StartWrite(value) => PhyColdI2cAction::StartWrite { address, value },
            PhyColdI2cPhase::AwaitWrite => PhyColdI2cAction::AwaitWriteCompletionEdge { address },
            PhyColdI2cPhase::Complete(outcome) => PhyColdI2cAction::Complete(outcome),
        }
    }

    pub fn read_started(&mut self) -> Result<(), PhyColdI2cError> {
        if self.phase != PhyColdI2cPhase::StartRead {
            return Err(self.phase_error());
        }
        self.phase = PhyColdI2cPhase::AwaitRead;
        Ok(())
    }

    pub fn write_started(&mut self) -> Result<(), PhyColdI2cError> {
        if !matches!(self.phase, PhyColdI2cPhase::StartWrite(_)) {
            return Err(self.phase_error());
        }
        self.phase = PhyColdI2cPhase::AwaitWrite;
        Ok(())
    }

    pub fn observe_read_result(
        &mut self,
        result: Result<u8, PhyI2cError>,
    ) -> Result<PhyColdI2cObservation, PhyColdI2cError> {
        if self.phase != PhyColdI2cPhase::AwaitRead {
            return Err(self.phase_error());
        }
        let value = match result {
            Ok(value) => value,
            Err(PhyI2cError::Busy) => return Ok(PhyColdI2cObservation::StillPending),
            Err(PhyI2cError::UnroutedAddress) => return Err(PhyColdI2cError::UnroutedAddress),
        };

        let address = self.request.address();
        self.phase = match self.request {
            PhyColdI2cRequest::ReadByte { .. } => {
                PhyColdI2cPhase::Complete(PhyColdI2cOutcome::Read { address, value })
            }
            PhyColdI2cRequest::ReadField { field } => {
                PhyColdI2cPhase::Complete(PhyColdI2cOutcome::Read {
                    address,
                    value: field.extract(value),
                })
            }
            PhyColdI2cRequest::WriteField { value: field_value } => {
                PhyColdI2cPhase::StartWrite(field_value.apply(value))
            }
            PhyColdI2cRequest::WriteByte { .. } => return Err(PhyColdI2cError::WrongEdge),
        };
        Ok(PhyColdI2cObservation::EdgeConsumed)
    }

    pub fn observe_write_result(
        &mut self,
        result: Result<(), PhyI2cError>,
    ) -> Result<PhyColdI2cObservation, PhyColdI2cError> {
        if self.phase != PhyColdI2cPhase::AwaitWrite {
            return Err(self.phase_error());
        }
        match result {
            Ok(()) => {
                self.phase = PhyColdI2cPhase::Complete(PhyColdI2cOutcome::Written {
                    address: self.request.address(),
                });
                Ok(PhyColdI2cObservation::EdgeConsumed)
            }
            Err(PhyI2cError::Busy) => Ok(PhyColdI2cObservation::StillPending),
            Err(PhyI2cError::UnroutedAddress) => Err(PhyColdI2cError::UnroutedAddress),
        }
    }

    pub fn start_target<P: oer_chips_esp32s31_hal::system::owner::SharedPhyAccess>(
        &mut self,
        platform: &mut P,
    ) -> Result<(), PhyColdI2cError> {
        match self.action() {
            PhyColdI2cAction::StartRead { address } => {
                crate::serial::try_start_read(platform, address).map_err(|error| match error {
                    PhyI2cError::Busy => PhyColdI2cError::BusyAtStart,
                    PhyI2cError::UnroutedAddress => PhyColdI2cError::UnroutedAddress,
                })?;
                self.read_started()
            }
            PhyColdI2cAction::StartWrite { address, value } => {
                crate::serial::try_start_write(platform, address, value).map_err(|error| {
                    match error {
                        PhyI2cError::Busy => PhyColdI2cError::BusyAtStart,
                        PhyI2cError::UnroutedAddress => PhyColdI2cError::UnroutedAddress,
                    }
                })?;
                self.write_started()
            }
            PhyColdI2cAction::Complete(_) => Err(PhyColdI2cError::AlreadyComplete),
            _ => Err(PhyColdI2cError::WrongEdge),
        }
    }

    /// Consume exactly one independently delivered target completion edge.
    pub fn observe_target_edge<P: oer_chips_esp32s31_hal::system::owner::SharedPhyAccess>(
        &mut self,
        platform: &P,
    ) -> Result<PhyColdI2cObservation, PhyColdI2cError> {
        match self.action() {
            PhyColdI2cAction::AwaitReadCompletionEdge { address } => {
                self.observe_read_result(crate::serial::try_finish_read(platform, address))
            }
            PhyColdI2cAction::AwaitWriteCompletionEdge { address } => {
                self.observe_write_result(crate::serial::try_finish_write(platform, address))
            }
            PhyColdI2cAction::Complete(_) => Err(PhyColdI2cError::AlreadyComplete),
            _ => Err(PhyColdI2cError::WrongEdge),
        }
    }

    const fn phase_error(&self) -> PhyColdI2cError {
        if matches!(self.phase, PhyColdI2cPhase::Complete(_)) {
            PhyColdI2cError::AlreadyComplete
        } else {
            PhyColdI2cError::WrongEdge
        }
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

    pub const fn outer_action(&self) -> PhyRfInitPrefixAction {
        self.outer_action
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
                if let Some(results) = ColdResults::of(outcome) {
                    state.write_cold_results(results);
                }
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
        if let PhyRfInitPrefixAction::Complete(outcome) = self.transition.action()
            && let Some(results) = ColdResults::of(outcome)
        {
            state.write_cold_results(results);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
