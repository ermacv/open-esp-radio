//! Non-blocking ESP32-S31 PHY-I2C command encoding and RC-calibration plan.
//!
//! The rev0 ROM PHY-I2C leaves busy-wait on bit 25 of the host command
//! register. This module deliberately does not reproduce those loops. It
//! separates command publication from completion observation so an outer
//! Rust async owner can arrange a wakeup and inspect the register once.
//!
//! Reference: qualified ESP32-S31 rev0 ROM image.
//! The relevant complete ROM bodies are `phy_chip_i2c_readReg_org` at
//! `0x2f82_9ffa`, `phy_chip_i2c_writeReg` at `0x2f82_a30e`, and
//! `phy_get_rc_dout` at `0x2f82_61ac`. ESP32-S31 `libphy.a[phy_i2c.o]`
//! supplies the target-specific host configuration and read-mask callbacks
//! installed around those ROM leaves. Neither oracle is linked into the
//! firmware.

use crate::analog::{
    crystal_duty::{
        XtalDutyCalibrationAction, XtalDutyCalibrationCompletion, XtalDutyCalibrationOutcome,
        XtalDutyCalibrationParameters, XtalDutyCalibrationTransition,
    },
    frequency::{
        PhyChannelFrequencyInitControl, PhyChannelFrequencyInitOutcome,
        PhyChannelFrequencyInitRequest,
    },
    pbus::PhyPbusClearOutcome,
};
use oer_chips_esp32s31_hal::system::owner::SharedPhyAccess;
use oer_chips_esp32s31_hal::types::PhyBbpllCalibration;

use oer_chips_esp32s31_hal::radio::phy::i2c::PhyAdcRate;

use oer_chips_esp32s31_hal::radio::phy::i2c as hal_phy_i2c;
pub(crate) use oer_chips_esp32s31_hal::radio::phy::i2c::{Address, Field, analog_i2c};

mod procedure;
mod profile;
#[cfg(test)]
pub(crate) mod today;

pub use procedure::SdmStability;
#[cfg(test)]
pub(crate) use procedure::{
    CHARGE_PUMP_BOUND, OPEN_I2C_POWER_BOUND, RC_CALIBRATION_BOUND, configuration_bound,
};
pub(crate) use procedure::{
    adc_rate, filter_dcap, i2c_configuration, i2c_init1, open_i2c_power, open_i2c_xpd, prefix_read,
    rc_calibration, rfpll_charge_pump,
};

pub(crate) const PHY_I2C_SDM_STABLE_VALUE: u8 = 0x5b;

/// Program the complete PHY-I2C command RAM from Rust-owned cold state.
///
/// The shared-PHY capability is borrowed from the active protocol lifecycle,
/// making exclusive ownership explicit for the complete finite 45-store
/// transaction without depending on a Wi-Fi radio owner.
///
/// Basis: complete
/// `libphy.a[phy_i2c.o]::phy_i2c_master_cmd_mem_init`; destinations come from
/// the SVD-generated 45-element command-RAM array.
pub fn configure_i2c_master_command_memory(
    registers: &mut impl SharedPhyAccess,
    parameter: PhyRfInitParameterSnapshot,
) {
    hal_phy_i2c::configure_command_memory(registers, parameter.pac_command_memory_inputs());
}

/// Execute the current-vendor 22-pair retained-wake analog initialization.
pub async fn configure_i2c_initialization_stage_two(
    registers: &mut impl SharedPhyAccess,
    parameter: PhyRfInitParameterSnapshot,
    maximum_observations: u32,
    wait: impl AsyncFnMut() -> Result<(), crate::executor::wait::PhyWaitRefused>,
) -> Result<
    (),
    oer_chips_family_radio_phy::i2c::PhyI2cInitializationStageTwoError<
        crate::executor::wait::PhyWaitRefused,
    >,
> {
    oer_chips_family_radio_phy::i2c::configure_initialization_stage_two(
        &mut hal_phy_i2c::parallel_port(registers),
        |index| parameter.initialization_stage_two_pair(index),
        maximum_observations,
        wait,
    )
    .await
}

/// Execute the finite register prefix which precedes the vendor
/// `ets_delay_us(100)` call in `phy_open_i2c_xpd_new(true)`.
///
/// This leaf deliberately stops before the delay and delegates to the
/// family PHY driver over shared-PHY atoms. Basis: complete pinned `libphy.a[phy_reg.o]` sequence at
/// offsets `0x2e..0x4e`; field identities remain private to the custom PAC.
pub fn configure_open_i2c_pre_delay(registers: &mut impl SharedPhyAccess) {
    oer_chips_family_radio_phy::analog_i2c::prepare_open_i2c_pre_delay(
        &mut oer_chips_esp32s31_hal::radio::phy::analog_i2c::power_port(registers),
    );
}

/// Execute the finite common register suffix of `phy_open_i2c_xpd_new`.
///
/// The family driver preserves the conditional PMU reset edge. Basis:
/// complete pinned `libphy.a[phy_reg.o]::phy_open_i2c_xpd_new`; PMU field
/// identities remain private to the custom PAC.
pub fn configure_open_i2c_power_and_pulse(registers: &mut impl SharedPhyAccess) {
    oer_chips_family_radio_phy::analog_i2c::complete_open_i2c_power_and_reset(
        &mut oer_chips_esp32s31_hal::radio::phy::analog_i2c::power_port(registers),
    );
}

/// A field the PHY writes on its routed byte, and the value written.
pub(crate) type FieldValue = oer_chips_family_registers_analog_i2c::FieldValue<
    oer_chips_esp32s31_hal::peripherals::analog_bus::Request,
>;

/// The waits of one command on the bus, an observation settle each: an idle
/// host before its start and its completion.
#[cfg(test)]
pub(crate) const COMMAND_WAITS: u64 = 2;

/// The waits of a field write (`write_field` below): its read's two and its
/// write's two.
#[cfg(test)]
pub(crate) const FIELD_WRITE_WAITS: u64 = 2 * COMMAND_WAITS;

/// `phy_i2c_writeReg_Mask`: the bus's field write, one transaction of two
/// commands, every other lane of the byte kept; each of its four waits an
/// observation settle of its own. Each value is a const item (`routed!`).
///
/// # Errors
///
/// A wait ran out: the record keeps the byte it stopped at and `site`.
pub(crate) fn write_field<
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    value: FieldValue,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<(), crate::fault::PhyFault> {
    oer_chips_esp32s31_hal::peripherals::analog_bus::write_field(
        oer_chips_esp32s31_hal::radio::phy::registers::analog_master(registers),
        value,
        crate::executor::wait::poll::observed(counter, crate::executor::wait::Polled::BusCommand),
    )
    .map_err(|fault| bus_fault(record, site, fault.address))
}

/// A byte the PHY reads or writes on the analog bus, routed (`routed_byte!`).
pub(crate) type Byte = oer_chips_esp32s31_hal::peripherals::analog_bus::Request;

/// A field the PHY reads on its routed byte (`routed_field!`).
pub(crate) type RoutedField = oer_chips_family_registers_analog_i2c::AnalogField<Byte>;

/// The bus's fault at `site`, written to `record`.
fn bus_fault(
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
    address: Address,
) -> crate::fault::PhyFault {
    record.exhausted(site, crate::record::Transaction::AnalogBus(address));
    crate::fault::PhyFault::AnalogBus
}

/// `phy_chip_i2c_readReg`: the bus's byte read, one transaction, each of its
/// two waits an observation settle of its own.
///
/// # Errors
///
/// A wait ran out: the record keeps the byte and `site`.
pub(crate) fn read_byte<
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    byte: Byte,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<u8, crate::fault::PhyFault> {
    oer_chips_esp32s31_hal::peripherals::analog_bus::read_byte(
        oer_chips_esp32s31_hal::radio::phy::registers::analog_master(registers),
        byte,
        crate::executor::wait::poll::observed(counter, crate::executor::wait::Polled::BusCommand),
    )
    .map_err(|fault| bus_fault(record, site, fault.address))
}

/// `phy_chip_i2c_writeReg`: the bus's byte write, one transaction, each of its
/// two waits an observation settle of its own.
///
/// # Errors
///
/// A wait ran out: the record keeps the byte and `site`.
pub(crate) fn write_byte<
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    byte: Byte,
    value: u8,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<(), crate::fault::PhyFault> {
    oer_chips_esp32s31_hal::peripherals::analog_bus::write_byte(
        oer_chips_esp32s31_hal::radio::phy::registers::analog_master(registers),
        byte,
        value,
        crate::executor::wait::poll::observed(counter, crate::executor::wait::Polled::BusCommand),
    )
    .map_err(|fault| bus_fault(record, site, fault.address))
}

/// `phy_i2c_readReg_Mask`: the bus's field read, one transaction, each of its
/// two waits an observation settle of its own.
///
/// # Errors
///
/// A wait ran out: the record keeps the byte and `site`.
pub(crate) fn read_field<
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    field: RoutedField,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<u8, crate::fault::PhyFault> {
    oer_chips_esp32s31_hal::peripherals::analog_bus::read_field(
        oer_chips_esp32s31_hal::radio::phy::registers::analog_master(registers),
        field,
        crate::executor::wait::poll::observed(counter, crate::executor::wait::Polled::BusCommand),
    )
    .map_err(|fault| bus_fault(record, site, fault.address))
}

/// Five explicit parameter bytes consumed by ROM `phy_filter_dcap_set`.
///
/// Offset-based names are deliberate: the electrical meaning of these
/// vendor parameter fields has not yet been established. Bytes `0xe9` and
/// `0xea` are the two primary RC-derived codes of
/// the RC-calibration state, for divisors 20 and 40; `phy_filter_dcap_set` writes the first to
/// block-0x67 registers 0x04, 0x05, 0x0c and 0x0d and the second to 0x06,
/// 0x07, 0x0e and 0x0f.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FilterDcapParameters {
    parameter_e9: u8,
    parameter_ea: u8,
    parameter_ed: u8,
    parameter_ee: u8,
    parameter_f0: u8,
}

impl FilterDcapParameters {
    pub const fn new(
        parameter_e9: u8,
        parameter_ea: u8,
        parameter_ed: u8,
        parameter_ee: u8,
        parameter_f0: u8,
    ) -> Self {
        Self {
            parameter_e9,
            parameter_ea,
            parameter_ed,
            parameter_ee,
            parameter_f0,
        }
    }

    pub(crate) const fn pac_inputs(
        self,
    ) -> oer_chips_esp32s31_hal::radio::phy::i2c::PhyFilterDcapInputs {
        oer_chips_esp32s31_hal::radio::phy::i2c::PhyFilterDcapInputs::new(
            self.parameter_e9,
            self.parameter_ea,
            self.parameter_ed,
            self.parameter_ee,
            self.parameter_f0,
        )
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyRfInitParameterSnapshot {
    filter_dcap: FilterDcapParameters,
    parameter_18e: u8,
}

impl PhyRfInitParameterSnapshot {
    pub const fn new(filter_dcap: FilterDcapParameters, parameter_18e: u8) -> Self {
        Self {
            filter_dcap,
            parameter_18e,
        }
    }

    pub const fn filter_dcap(self) -> FilterDcapParameters {
        self.filter_dcap
    }

    pub const fn parameter_18e(self) -> u8 {
        self.parameter_18e
    }

    pub const fn with_parameter_18e(self, parameter_18e: u8) -> Self {
        Self {
            filter_dcap: self.filter_dcap,
            parameter_18e,
        }
    }

    pub(crate) const fn pac_initialization_stage_one_inputs(
        self,
    ) -> oer_chips_esp32s31_hal::radio::phy::i2c::PhyI2cInitializationStageOneInputs {
        oer_chips_esp32s31_hal::radio::phy::i2c::PhyI2cInitializationStageOneInputs::new(
            self.parameter_18e,
            self.filter_dcap.parameter_ee,
        )
    }

    const fn pac_command_memory_inputs(self) -> hal_phy_i2c::PhyI2cCommandMemoryInputs {
        hal_phy_i2c::PhyI2cCommandMemoryInputs::new(
            self.parameter_18e,
            self.filter_dcap.parameter_e9,
            self.filter_dcap.parameter_ea,
            self.filter_dcap.parameter_ed,
            self.filter_dcap.parameter_ee,
            self.filter_dcap.parameter_f0,
        )
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RfpllChargePumpOutcome {
    pub parameter_18e: u8,
    pub lock_observed: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyRfInitPrefixOutcome {
    ChannelFrequencyInitialized {
        parameter: PhyRfInitParameterSnapshot,
        rfpll_lock_observed: bool,
        sar2_reinitialized: bool,
        xtal_duty: XtalDutyCalibrationOutcome,
        channel_frequency: PhyChannelFrequencyInitOutcome,
    },
    /// The channel frequency's initialization; the record keeps
    /// [`crate::record::WaitSite::ChannelFrequencyInit`].
    ChannelFrequencyInitializationFailed(crate::fault::PhyFault),
    XtalDutyCalibrationFailed(crate::analog::crystal_duty::XtalDutyFailure),
    /// A procedure of the prefix's analog area ended in its fault; the
    /// record keeps its site.
    AnalogFailed(crate::fault::PhyFault),
    /// A force test of the PBUS clear ran out; the record keeps which.
    PbusForceTestTimedOut,
}

/// One of the prefix's reads of the analog bus.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyRfInitPrefixRead {
    /// The charge pump's value byte, the command memory's parameter 0x18e.
    Parameter18e,
    /// The SAR2's initial code, whose zero asks for the SAR2's
    /// initialization.
    Sar2InitialCode,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyRfInitPrefixAction {
    ConfigureFeBbClock,
    ConfigureBbpllCalibration {
        calibration: PhyBbpllCalibration,
    },
    /// A configuration operation, whole: its driver runs
    /// [`i2c_configuration`].
    I2cConfiguration(hal_phy_i2c::PhyI2cConfigurationOperation),
    /// The analog supply's opening, whole: its driver runs
    /// [`open_i2c_xpd`].
    OpenI2cXpd,
    /// The PBUS clear, whole: its driver runs
    /// [`crate::analog::pbus::pbus_clear`].
    PbusClear,
    ConfigureI2cClockSelection,
    /// The ADC rate, whole: its driver runs [`adc_rate`].
    AdcRate(PhyAdcRate),
    ConfigureI2cMasterRegisters,
    ConfigurePowerDetectorRegisters,
    ConfigureFrontEndRegisters,
    ConfigureTemperatureSensorRead,
    ConfigureTxPowerControlBackground,
    InspectRcCalibrationState,
    /// The RC calibration, whole: its driver runs [`rc_calibration`].
    RcCalibration,
    /// The RC calibration's result applied to the PHY's state.
    ApplyRcCalibration(u8),
    CaptureFilterDcapParameters,
    /// The filter DCAP, whole: its driver runs [`filter_dcap`].
    FilterDcap(FilterDcapParameters),
    /// A read of the analog bus: its driver runs [`read_byte`] or
    /// [`read_field`].
    Read(PhyRfInitPrefixRead),
    /// The first initialization stage, whole: its driver runs
    /// [`i2c_init1`].
    I2cInit1(PhyRfInitParameterSnapshot),
    /// The charge pump calibration, whole: its driver runs
    /// [`rfpll_charge_pump`].
    RfpllChargePump,
    ConfigureI2cMasterCommandMemory {
        parameter: PhyRfInitParameterSnapshot,
    },
    CaptureXtalDutyParameters,
    XtalDuty(XtalDutyCalibrationAction),
    ConfigureFrontEndRegisterUpdate,
    CaptureChannelFrequencyControl,
    /// The channel frequency's initialization, whole: its driver runs
    /// [`crate::analog::frequency::channel_frequency_init`].
    ChannelFrequency(PhyChannelFrequencyInitRequest),
    DelayMicros(u32),
    Complete(PhyRfInitPrefixOutcome),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyRfInitPrefixCompletion {
    FeBbClockConfigured,
    BbpllCalibrationConfigured,
    I2cConfigured(Result<(), crate::fault::PhyFault>),
    OpenI2cXpd(Result<SdmStability, crate::fault::PhyFault>),
    PbusClear(PhyPbusClearOutcome),
    I2cClockSelectionConfigured,
    AdcRate(Result<(), crate::fault::PhyFault>),
    I2cMasterRegistersConfigured,
    PowerDetectorRegistersConfigured,
    FrontEndRegistersConfigured,
    TemperatureSensorReadConfigured,
    TxPowerControlBackgroundConfigured,
    RcCalibrationStateInspected { already_complete: bool },
    RcCalibration(Result<u8, crate::fault::PhyFault>),
    RcCalibrationApplied,
    FilterDcapParametersCaptured(FilterDcapParameters),
    FilterDcap(Result<(), crate::fault::PhyFault>),
    Read(Result<u8, crate::fault::PhyFault>),
    I2cInit1(Result<(), crate::fault::PhyFault>),
    RfpllChargePump(Result<RfpllChargePumpOutcome, crate::fault::PhyFault>),
    I2cMasterCommandMemoryConfigured,
    XtalDutyParametersCaptured(XtalDutyCalibrationParameters),
    XtalDuty(XtalDutyCalibrationCompletion),
    FrontEndRegisterUpdateConfigured,
    ChannelFrequencyControlCaptured(PhyChannelFrequencyInitControl),
    ChannelFrequency(Result<PhyChannelFrequencyInitOutcome, crate::fault::PhyFault>),
    DelayElapsed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyRfInitPrefixTransitionError {
    WrongCompletion,
    AlreadyComplete,
}

/// The cold prefix's configuration operations, in its order.
const BIAS_REGISTERS: hal_phy_i2c::PhyI2cConfigurationOperation =
    hal_phy_i2c::PhyI2cConfigurationOperation::BiasRegisters;
const BBPLL_CALIBRATION: hal_phy_i2c::PhyI2cConfigurationOperation =
    hal_phy_i2c::PhyI2cConfigurationOperation::EnableBbpllCalibration;
const RC_CALIBRATION_SETTINGS: hal_phy_i2c::PhyI2cConfigurationOperation =
    hal_phy_i2c::PhyI2cConfigurationOperation::RcCalibrationSettings;
const SAR2_INITIALIZATION: hal_phy_i2c::PhyI2cConfigurationOperation =
    hal_phy_i2c::PhyI2cConfigurationOperation::Sar2Initialization;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PhyRfInitPrefixStep {
    FeBbClock,
    BbpllCalibration,
    BiasRegisters,
    OpenI2cXpd,
    PostI2cDelay,
    PbusClear,
    I2cClockSelection,
    I2cBbpll,
    AdcRate,
    I2cMasterRegisters,
    PowerDetectorRegisters,
    FrontEndRegisters,
    TemperatureSensorRead,
    TxPowerControlBackground,
    RcCalibrationSettings,
    RcCalibrationState,
    RcCalibration,
    RcCalibrationResult(u8),
    FilterDcapParameters,
    FilterDcap(FilterDcapParameters),
    Parameter18eRead {
        filter_dcap: FilterDcapParameters,
    },
    I2cInit1 {
        parameter: PhyRfInitParameterSnapshot,
    },
    RfpllChargePump {
        parameter: PhyRfInitParameterSnapshot,
    },
    I2cMasterCommandMemory {
        parameter: PhyRfInitParameterSnapshot,
        rfpll_lock_observed: bool,
    },
    Sar2InitialCodeRead {
        parameter: PhyRfInitParameterSnapshot,
        rfpll_lock_observed: bool,
    },
    Sar2Configuration {
        parameter: PhyRfInitParameterSnapshot,
        rfpll_lock_observed: bool,
    },
    XtalDutyParameters {
        parameter: PhyRfInitParameterSnapshot,
        rfpll_lock_observed: bool,
        sar2_reinitialized: bool,
    },
    XtalDuty {
        transition: XtalDutyCalibrationTransition,
        xtal_parameters: XtalDutyCalibrationParameters,
        parameter: PhyRfInitParameterSnapshot,
        rfpll_lock_observed: bool,
        sar2_reinitialized: bool,
    },
    FrontEndRegisterUpdate {
        parameter: PhyRfInitParameterSnapshot,
        rfpll_lock_observed: bool,
        sar2_reinitialized: bool,
    },
    ChannelFrequencyControl {
        xtal_parameters: XtalDutyCalibrationParameters,
        parameter: PhyRfInitParameterSnapshot,
        rfpll_lock_observed: bool,
        sar2_reinitialized: bool,
        xtal_duty: XtalDutyCalibrationOutcome,
    },
    ChannelFrequency {
        request: PhyChannelFrequencyInitRequest,
        parameter: PhyRfInitParameterSnapshot,
        rfpll_lock_observed: bool,
        sar2_reinitialized: bool,
        xtal_duty: XtalDutyCalibrationOutcome,
    },
    Complete(PhyRfInitPrefixOutcome),
}

/// The step after an analog procedure: `next` when it ended done, the
/// prefix's failure when it ended in its fault.
const fn after(
    result: Result<(), crate::fault::PhyFault>,
    next: PhyRfInitPrefixStep,
) -> PhyRfInitPrefixStep {
    match result {
        Ok(()) => next,
        Err(fault) => PhyRfInitPrefixStep::Complete(PhyRfInitPrefixOutcome::AnalogFailed(fault)),
    }
}

/// Event-driven composition of operations one through twenty-five in the complete
/// pinned `libphy.a[phy_init.o]::phy_rf_init` body.
///
/// Each analog procedure is one action whose driver runs it whole; the MMIO
/// steps, the state's captures and the 10-microsecond interval are actions
/// of their own. No transition is caused by polling this value.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyRfInitPrefixTransition {
    step: PhyRfInitPrefixStep,
}

impl PhyRfInitPrefixTransition {
    pub const fn new() -> Self {
        Self {
            step: PhyRfInitPrefixStep::FeBbClock,
        }
    }

    pub const fn action(self) -> PhyRfInitPrefixAction {
        match self.step {
            PhyRfInitPrefixStep::FeBbClock => PhyRfInitPrefixAction::ConfigureFeBbClock,
            PhyRfInitPrefixStep::BbpllCalibration => {
                PhyRfInitPrefixAction::ConfigureBbpllCalibration {
                    calibration: PhyBbpllCalibration::Enabled,
                }
            }
            PhyRfInitPrefixStep::BiasRegisters => {
                PhyRfInitPrefixAction::I2cConfiguration(BIAS_REGISTERS)
            }
            PhyRfInitPrefixStep::OpenI2cXpd => PhyRfInitPrefixAction::OpenI2cXpd,
            PhyRfInitPrefixStep::PostI2cDelay => PhyRfInitPrefixAction::DelayMicros(10),
            PhyRfInitPrefixStep::PbusClear => PhyRfInitPrefixAction::PbusClear,
            PhyRfInitPrefixStep::I2cClockSelection => {
                PhyRfInitPrefixAction::ConfigureI2cClockSelection
            }
            PhyRfInitPrefixStep::I2cBbpll => {
                PhyRfInitPrefixAction::I2cConfiguration(BBPLL_CALIBRATION)
            }
            PhyRfInitPrefixStep::AdcRate => PhyRfInitPrefixAction::AdcRate(PhyAdcRate::High),
            PhyRfInitPrefixStep::I2cMasterRegisters => {
                PhyRfInitPrefixAction::ConfigureI2cMasterRegisters
            }
            PhyRfInitPrefixStep::PowerDetectorRegisters => {
                PhyRfInitPrefixAction::ConfigurePowerDetectorRegisters
            }
            PhyRfInitPrefixStep::FrontEndRegisters => {
                PhyRfInitPrefixAction::ConfigureFrontEndRegisters
            }
            PhyRfInitPrefixStep::TemperatureSensorRead => {
                PhyRfInitPrefixAction::ConfigureTemperatureSensorRead
            }
            PhyRfInitPrefixStep::TxPowerControlBackground => {
                PhyRfInitPrefixAction::ConfigureTxPowerControlBackground
            }
            PhyRfInitPrefixStep::RcCalibrationSettings => {
                PhyRfInitPrefixAction::I2cConfiguration(RC_CALIBRATION_SETTINGS)
            }
            PhyRfInitPrefixStep::RcCalibrationState => {
                PhyRfInitPrefixAction::InspectRcCalibrationState
            }
            PhyRfInitPrefixStep::RcCalibration => PhyRfInitPrefixAction::RcCalibration,
            PhyRfInitPrefixStep::RcCalibrationResult(result) => {
                PhyRfInitPrefixAction::ApplyRcCalibration(result)
            }
            PhyRfInitPrefixStep::FilterDcapParameters => {
                PhyRfInitPrefixAction::CaptureFilterDcapParameters
            }
            PhyRfInitPrefixStep::FilterDcap(parameters) => {
                PhyRfInitPrefixAction::FilterDcap(parameters)
            }
            PhyRfInitPrefixStep::Parameter18eRead { .. } => {
                PhyRfInitPrefixAction::Read(PhyRfInitPrefixRead::Parameter18e)
            }
            PhyRfInitPrefixStep::I2cInit1 { parameter } => {
                PhyRfInitPrefixAction::I2cInit1(parameter)
            }
            PhyRfInitPrefixStep::RfpllChargePump { .. } => PhyRfInitPrefixAction::RfpllChargePump,
            PhyRfInitPrefixStep::I2cMasterCommandMemory { parameter, .. } => {
                PhyRfInitPrefixAction::ConfigureI2cMasterCommandMemory { parameter }
            }
            PhyRfInitPrefixStep::Sar2InitialCodeRead { .. } => {
                PhyRfInitPrefixAction::Read(PhyRfInitPrefixRead::Sar2InitialCode)
            }
            PhyRfInitPrefixStep::Sar2Configuration { .. } => {
                PhyRfInitPrefixAction::I2cConfiguration(SAR2_INITIALIZATION)
            }
            PhyRfInitPrefixStep::XtalDutyParameters { .. } => {
                PhyRfInitPrefixAction::CaptureXtalDutyParameters
            }
            PhyRfInitPrefixStep::XtalDuty { transition, .. } => match transition.action() {
                XtalDutyCalibrationAction::Complete(_) => {
                    PhyRfInitPrefixAction::CaptureChannelFrequencyControl
                }
                XtalDutyCalibrationAction::Failed(failure) => PhyRfInitPrefixAction::Complete(
                    PhyRfInitPrefixOutcome::XtalDutyCalibrationFailed(failure),
                ),
                action => PhyRfInitPrefixAction::XtalDuty(action),
            },
            PhyRfInitPrefixStep::FrontEndRegisterUpdate { .. } => {
                PhyRfInitPrefixAction::ConfigureFrontEndRegisterUpdate
            }
            PhyRfInitPrefixStep::ChannelFrequencyControl { .. } => {
                PhyRfInitPrefixAction::CaptureChannelFrequencyControl
            }
            PhyRfInitPrefixStep::ChannelFrequency { request, .. } => {
                PhyRfInitPrefixAction::ChannelFrequency(request)
            }
            PhyRfInitPrefixStep::Complete(outcome) => PhyRfInitPrefixAction::Complete(outcome),
        }
    }

    pub fn advance(
        &mut self,
        completion: PhyRfInitPrefixCompletion,
    ) -> Result<(), PhyRfInitPrefixTransitionError> {
        use PhyRfInitPrefixCompletion as Done;
        use PhyRfInitPrefixStep as Step;
        self.step = match (self.step, completion) {
            (Step::FeBbClock, Done::FeBbClockConfigured) => Step::BbpllCalibration,
            (Step::BbpllCalibration, Done::BbpllCalibrationConfigured) => Step::BiasRegisters,
            (Step::BiasRegisters, Done::I2cConfigured(result)) => after(result, Step::OpenI2cXpd),
            // Both ends of the SDM's poll go on, as the vendor's does; the
            // record keeps a poll that did not see the value.
            (Step::OpenI2cXpd, Done::OpenI2cXpd(result)) => {
                after(result.map(|_| ()), Step::PostI2cDelay)
            }
            (Step::PostI2cDelay, Done::DelayElapsed) => Step::PbusClear,
            (Step::PbusClear, Done::PbusClear(outcome)) => match outcome {
                PhyPbusClearOutcome::Cleared => Step::I2cClockSelection,
                PhyPbusClearOutcome::ForceTestTimedOut => {
                    Step::Complete(PhyRfInitPrefixOutcome::PbusForceTestTimedOut)
                }
            },
            (Step::I2cClockSelection, Done::I2cClockSelectionConfigured) => Step::I2cBbpll,
            (Step::I2cBbpll, Done::I2cConfigured(result)) => after(result, Step::AdcRate),
            (Step::AdcRate, Done::AdcRate(result)) => after(result, Step::I2cMasterRegisters),
            (Step::I2cMasterRegisters, Done::I2cMasterRegistersConfigured) => {
                Step::PowerDetectorRegisters
            }
            (Step::PowerDetectorRegisters, Done::PowerDetectorRegistersConfigured) => {
                Step::FrontEndRegisters
            }
            (Step::FrontEndRegisters, Done::FrontEndRegistersConfigured) => {
                Step::TemperatureSensorRead
            }
            (Step::TemperatureSensorRead, Done::TemperatureSensorReadConfigured) => {
                Step::TxPowerControlBackground
            }
            (Step::TxPowerControlBackground, Done::TxPowerControlBackgroundConfigured) => {
                Step::RcCalibrationSettings
            }
            (Step::RcCalibrationSettings, Done::I2cConfigured(result)) => {
                after(result, Step::RcCalibrationState)
            }
            (Step::RcCalibrationState, Done::RcCalibrationStateInspected { already_complete }) => {
                if already_complete {
                    Step::FilterDcapParameters
                } else {
                    Step::RcCalibration
                }
            }
            (Step::RcCalibration, Done::RcCalibration(result)) => match result {
                Ok(result) => Step::RcCalibrationResult(result),
                Err(fault) => Step::Complete(PhyRfInitPrefixOutcome::AnalogFailed(fault)),
            },
            (Step::RcCalibrationResult(_), Done::RcCalibrationApplied) => {
                Step::FilterDcapParameters
            }
            (Step::FilterDcapParameters, Done::FilterDcapParametersCaptured(parameters)) => {
                Step::FilterDcap(parameters)
            }
            (Step::FilterDcap(filter_dcap), Done::FilterDcap(result)) => {
                after(result, Step::Parameter18eRead { filter_dcap })
            }
            (Step::Parameter18eRead { filter_dcap }, Done::Read(result)) => match result {
                Ok(value) => Step::I2cInit1 {
                    parameter: PhyRfInitParameterSnapshot::new(filter_dcap, value),
                },
                Err(fault) => Step::Complete(PhyRfInitPrefixOutcome::AnalogFailed(fault)),
            },
            (Step::I2cInit1 { parameter }, Done::I2cInit1(result)) => {
                after(result, Step::RfpllChargePump { parameter })
            }
            (Step::RfpllChargePump { parameter }, Done::RfpllChargePump(result)) => match result {
                Ok(outcome) => Step::I2cMasterCommandMemory {
                    parameter: parameter.with_parameter_18e(outcome.parameter_18e),
                    rfpll_lock_observed: outcome.lock_observed,
                },
                Err(fault) => Step::Complete(PhyRfInitPrefixOutcome::AnalogFailed(fault)),
            },
            (
                Step::I2cMasterCommandMemory {
                    parameter,
                    rfpll_lock_observed,
                },
                Done::I2cMasterCommandMemoryConfigured,
            ) => Step::Sar2InitialCodeRead {
                parameter,
                rfpll_lock_observed,
            },
            (
                Step::Sar2InitialCodeRead {
                    parameter,
                    rfpll_lock_observed,
                },
                Done::Read(result),
            ) => match result {
                Ok(0) => Step::Sar2Configuration {
                    parameter,
                    rfpll_lock_observed,
                },
                Ok(_) => Step::FrontEndRegisterUpdate {
                    parameter,
                    rfpll_lock_observed,
                    sar2_reinitialized: false,
                },
                Err(fault) => Step::Complete(PhyRfInitPrefixOutcome::AnalogFailed(fault)),
            },
            (
                Step::Sar2Configuration {
                    parameter,
                    rfpll_lock_observed,
                },
                Done::I2cConfigured(result),
            ) => after(
                result,
                Step::FrontEndRegisterUpdate {
                    parameter,
                    rfpll_lock_observed,
                    sar2_reinitialized: true,
                },
            ),
            (
                Step::XtalDutyParameters {
                    parameter,
                    rfpll_lock_observed,
                    sar2_reinitialized,
                },
                Done::XtalDutyParametersCaptured(xtal_parameters),
            ) => Step::XtalDuty {
                transition: XtalDutyCalibrationTransition::new(xtal_parameters),
                xtal_parameters,
                parameter,
                rfpll_lock_observed,
                sar2_reinitialized,
            },
            (
                Step::XtalDuty {
                    mut transition,
                    xtal_parameters,
                    parameter,
                    rfpll_lock_observed,
                    sar2_reinitialized,
                },
                Done::XtalDuty(completion),
            ) => {
                transition
                    .advance(completion)
                    .map_err(|_| PhyRfInitPrefixTransitionError::WrongCompletion)?;
                match transition.action() {
                    XtalDutyCalibrationAction::Complete(xtal_duty) => {
                        Step::ChannelFrequencyControl {
                            xtal_parameters,
                            parameter,
                            rfpll_lock_observed,
                            sar2_reinitialized,
                            xtal_duty,
                        }
                    }
                    XtalDutyCalibrationAction::Failed(failure) => {
                        Step::Complete(PhyRfInitPrefixOutcome::XtalDutyCalibrationFailed(failure))
                    }
                    _ => Step::XtalDuty {
                        transition,
                        xtal_parameters,
                        parameter,
                        rfpll_lock_observed,
                        sar2_reinitialized,
                    },
                }
            }
            (
                Step::FrontEndRegisterUpdate {
                    parameter,
                    rfpll_lock_observed,
                    sar2_reinitialized,
                },
                Done::FrontEndRegisterUpdateConfigured,
            ) => Step::XtalDutyParameters {
                parameter,
                rfpll_lock_observed,
                sar2_reinitialized,
            },
            (
                Step::ChannelFrequencyControl {
                    xtal_parameters,
                    parameter,
                    rfpll_lock_observed,
                    sar2_reinitialized,
                    xtal_duty,
                },
                Done::ChannelFrequencyControlCaptured(control),
            ) => Step::ChannelFrequency {
                request: PhyChannelFrequencyInitRequest {
                    frequency_register_mode: control.frequency_register_mode,
                    frequency_table_initialized: control.frequency_table_initialized,
                    crystal_selector: xtal_parameters.rf_frequency_offset_base,
                    middle_xtal_duty: xtal_duty.low_frequency.best_candidate,
                    outer_xtal_duty: xtal_duty.high_frequency.best_candidate,
                    front_end_parameter_bit: control.front_end_parameter_bit,
                },
                parameter,
                rfpll_lock_observed,
                sar2_reinitialized,
                xtal_duty,
            },
            (
                Step::ChannelFrequency {
                    parameter,
                    rfpll_lock_observed,
                    sar2_reinitialized,
                    xtal_duty,
                    ..
                },
                Done::ChannelFrequency(result),
            ) => Step::Complete(match result {
                Ok(channel_frequency) => PhyRfInitPrefixOutcome::ChannelFrequencyInitialized {
                    parameter,
                    rfpll_lock_observed,
                    sar2_reinitialized,
                    xtal_duty,
                    channel_frequency,
                },
                Err(fault) => PhyRfInitPrefixOutcome::ChannelFrequencyInitializationFailed(fault),
            }),
            (Step::Complete(_), _) => {
                return Err(PhyRfInitPrefixTransitionError::AlreadyComplete);
            }
            _ => return Err(PhyRfInitPrefixTransitionError::WrongCompletion),
        };
        Ok(())
    }
}

impl Default for PhyRfInitPrefixTransition {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests;
