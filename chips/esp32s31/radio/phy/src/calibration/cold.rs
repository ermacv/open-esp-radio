//! Event-driven ESP32-S31 PHY cold-initialization operations.
//!
//! Unique typed software state lives in [`crate::state::PhyState`]. This
//! module contains only the hardware-operation graph and its bound external
//! completions.

use crate::serial::PhyI2cError;
use crate::{
    analog::{
        crystal_duty::{
            XtalDutyCalibrationAction, XtalDutyCalibrationCompletion, XtalDutyPassAction,
            XtalDutyPassCompletion, XtalDutyPrepareAction, XtalDutyPrepareCompletion,
            XtalDutyRestoreAction, XtalDutyRestoreCompletion, XtalDutySearchAction,
            XtalDutySearchCompletion,
        },
        frequency::PhyChannelFrequencyInitRequest,
        i2c::{
            Address, Field, FilterDcapParameters, PhyRfInitParameterSnapshot,
            PhyRfInitPrefixAction, PhyRfInitPrefixCompletion, PhyRfInitPrefixOutcome,
            PhyRfInitPrefixRead, PhyRfInitPrefixTransition, PhyRfInitPrefixTransitionError,
        },
        pbus::ForceTest,
        rfpll::RfpllFrequencyRequest,
    },
    calibration::estimator::{
        PhyDcIqAccumulatorSnapshot, PhyDcIqAction, PhyDcIqCompletion, PhyDcIqEstimateRequest,
        PhyDcIqReadinessSnapshot,
    },
    rx::{
        dc_offset::{PhyRxDcoAction, PhyRxDcoCompletion},
        signal_power::{
            PhySignalPowerAccumulatorSnapshot, PhySignalPowerAction, PhySignalPowerCompletion,
            PhySignalPowerRequest,
        },
    },
};

pub use crate::state::{PhyRegisterTemperatureControl, PhyState};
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
    IncompleteTransaction,
    UnexpectedOutcome,
    HardwareRestoreInvariant,
}

/// Identity-bound lowering of one RF-init action to one PHY-I2C transaction.
///
/// The original action remains part of the binding until the transaction is
/// complete. This prevents a completion from being reused for a later action
/// which happens to address the same PHY-I2C register.
#[derive(Debug, Eq, PartialEq)]
pub struct PhyColdI2cBinding {
    outer_action: PhyRfInitPrefixAction,
    transaction: PhyColdI2cTransaction,
}

impl PhyColdI2cBinding {
    pub fn new(outer_action: PhyRfInitPrefixAction) -> Result<Self, PhyColdLoweringError> {
        let request = lower_prefix_i2c_request(outer_action)
            .ok_or(PhyColdLoweringError::UnsupportedAction)?;
        Ok(Self {
            outer_action,
            transaction: PhyColdI2cTransaction::new(request),
        })
    }

    pub const fn action(&self) -> PhyColdI2cAction {
        self.transaction.action()
    }

    #[cfg(test)]
    pub fn read_started(&mut self) -> Result<(), PhyColdI2cError> {
        self.transaction.read_started()
    }

    #[cfg(test)]
    pub fn write_started(&mut self) -> Result<(), PhyColdI2cError> {
        self.transaction.write_started()
    }

    #[cfg(test)]
    pub fn observe_read_result(
        &mut self,
        result: Result<u8, PhyI2cError>,
    ) -> Result<PhyColdI2cObservation, PhyColdI2cError> {
        self.transaction.observe_read_result(result)
    }

    #[cfg(test)]
    pub fn observe_write_result(
        &mut self,
        result: Result<(), PhyI2cError>,
    ) -> Result<PhyColdI2cObservation, PhyColdI2cError> {
        self.transaction.observe_write_result(result)
    }

    pub fn start_target<P: oer_chips_esp32s31_hal::system::owner::SharedPhyAccess>(
        &mut self,
        platform: &mut P,
    ) -> Result<(), PhyColdI2cError> {
        self.transaction.start_target(platform)
    }

    pub fn observe_target_edge<P: oer_chips_esp32s31_hal::system::owner::SharedPhyAccess>(
        &mut self,
        platform: &mut P,
    ) -> Result<PhyColdI2cObservation, PhyColdI2cError> {
        self.transaction.observe_target_edge(platform)
    }

    pub fn into_completion(self) -> Result<PhyRfInitPrefixCompletion, PhyColdLoweringError> {
        let PhyColdI2cAction::Complete(outcome) = self.transaction.action() else {
            return Err(PhyColdLoweringError::IncompleteTransaction);
        };
        lower_prefix_i2c_completion(self.outer_action, outcome)
            .ok_or(PhyColdLoweringError::UnexpectedOutcome)
    }
}

fn lower_prefix_i2c_request(action: PhyRfInitPrefixAction) -> Option<PhyColdI2cRequest> {
    match action {
        PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
            XtalDutyPassAction::WriteByte { address, value },
        )) => Some(PhyColdI2cRequest::write_byte(address, value)),
        PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
            XtalDutyPassAction::Search(XtalDutySearchAction::WriteCandidate { address, candidate }),
        )) => Some(PhyColdI2cRequest::write_byte(address, candidate)),
        PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::DisableCalibrationPath {
            value,
        })
        | PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
            XtalDutyPassAction::WriteMasked { value },
        )) => Some(PhyColdI2cRequest::write_field(value)),
        PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::ReadInitialDuty { field }) => {
            Some(PhyColdI2cRequest::read_field(field))
        }
        _ => None,
    }
}

fn lower_prefix_i2c_completion(
    action: PhyRfInitPrefixAction,
    outcome: PhyColdI2cOutcome,
) -> Option<PhyRfInitPrefixCompletion> {
    match (action, outcome) {
        (
            PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::ReadInitialDuty { field }),
            PhyColdI2cOutcome::Read {
                address: completed,
                value,
            },
        ) if field.address() == completed => Some(PhyRfInitPrefixCompletion::XtalDuty(
            XtalDutyCalibrationCompletion::InitialDutyRead { field, value },
        )),
        (
            PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::DisableCalibrationPath {
                value,
            }),
            PhyColdI2cOutcome::Written { address: completed },
        ) if value.address() == completed => Some(PhyRfInitPrefixCompletion::XtalDuty(
            XtalDutyCalibrationCompletion::CalibrationPathDisabled {
                field: value.field(),
            },
        )),
        (
            PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
                XtalDutyPassAction::WriteMasked { value, .. },
            )),
            PhyColdI2cOutcome::Written { address: completed },
        ) if value.address() == completed => Some(PhyRfInitPrefixCompletion::XtalDuty(
            XtalDutyCalibrationCompletion::Pass(XtalDutyPassCompletion::MaskedWrite {
                field: value.field(),
            }),
        )),
        (
            PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
                XtalDutyPassAction::WriteByte { address, .. },
            )),
            PhyColdI2cOutcome::Written { address: completed },
        ) if address == completed => Some(PhyRfInitPrefixCompletion::XtalDuty(
            XtalDutyCalibrationCompletion::Pass(XtalDutyPassCompletion::ByteWrite { address }),
        )),
        (
            PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
                XtalDutyPassAction::Search(XtalDutySearchAction::WriteCandidate {
                    address,
                    candidate,
                }),
            )),
            PhyColdI2cOutcome::Written { address: completed },
        ) if address == completed => Some(PhyRfInitPrefixCompletion::XtalDuty(
            XtalDutyCalibrationCompletion::Pass(XtalDutyPassCompletion::Search(
                XtalDutySearchCompletion::CandidateWritten { address, candidate },
            )),
        )),
        _ => None,
    }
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
            PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
                XtalDutyPassAction::Prepare(XtalDutyPrepareAction::ConfigureCalibrationTone {
                    enabled,
                    selector,
                    step,
                }),
            )) => {
                crate::hardware::configure_phy_calibration_tone(registers, enabled, selector, step)
            }
            PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
                XtalDutyPassAction::Prepare(XtalDutyPrepareAction::ConfigureRxClock { state }),
            )) => oer_chips_esp32s31_hal::radio::phy::pbus::configure_rx_clock(registers, state),
            PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
                XtalDutyPassAction::Prepare(XtalDutyPrepareAction::ConfigureTxClock { state }),
            )) => oer_chips_esp32s31_hal::radio::phy::pbus::configure_tx_clock(registers, state),
            PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
                XtalDutyPassAction::Prepare(XtalDutyPrepareAction::ConfigurePbusDebugMode),
            )) => oer_chips_family_radio_phy::pbus::configure_debug_mode(
                &mut oer_chips_esp32s31_hal::radio::phy::pbus::port(registers),
            ),
            PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
                XtalDutyPassAction::Prepare(XtalDutyPrepareAction::PrepareRxDcoControlRestore),
            ))
            | PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
                XtalDutyPassAction::Prepare(XtalDutyPrepareAction::RxDco(
                    PhyRxDcoAction::PrepareRxDcoControlRestore,
                )),
            )) => oer_chips_esp32s31_hal::radio::phy::rx_dco::prepare_control_restore(registers)
                .map_err(|_| PhyColdLoweringError::HardwareRestoreInvariant)?,
            PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
                XtalDutyPassAction::Prepare(XtalDutyPrepareAction::RestoreRxDcoControl),
            ))
            | PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
                XtalDutyPassAction::Prepare(XtalDutyPrepareAction::RxDco(
                    PhyRxDcoAction::RestoreRxDcoControl,
                )),
            )) => oer_chips_esp32s31_hal::radio::phy::rx_dco::restore_control(registers)
                .map_err(|_| PhyColdLoweringError::HardwareRestoreInvariant)?,
            PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
                XtalDutyPassAction::Prepare(XtalDutyPrepareAction::RxDco(PhyRxDcoAction::DcIq(
                    PhyDcIqAction::Configure(request),
                ))),
            )) => crate::calibration::estimator::configure_target(registers, request.control),
            PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
                XtalDutyPassAction::Prepare(XtalDutyPrepareAction::RxDco(PhyRxDcoAction::DcIq(
                    PhyDcIqAction::SetEnable { enable, .. },
                ))),
            ))
            | PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
                XtalDutyPassAction::Search(XtalDutySearchAction::SignalPower(
                    PhySignalPowerAction::SetEstimatorEnable { enable, .. },
                )),
            )) => crate::calibration::estimator::set_enable_target(registers, enable),
            PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
                XtalDutyPassAction::Search(XtalDutySearchAction::SignalPower(
                    PhySignalPowerAction::ConfigureClock { clock, state, .. },
                )),
            )) => match clock {
                crate::rx::signal_power::PhySignalPowerClock::Tx => {
                    oer_chips_esp32s31_hal::radio::phy::pbus::configure_tx_clock(registers, state)
                }
                crate::rx::signal_power::PhySignalPowerClock::Rx => {
                    oer_chips_esp32s31_hal::radio::phy::pbus::configure_rx_clock(registers, state)
                }
            },
            PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
                XtalDutyPassAction::Search(XtalDutySearchAction::SignalPower(
                    PhySignalPowerAction::ConfigureEstimator { control, .. },
                )),
            )) => crate::calibration::estimator::configure_target(registers, control),
            PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
                XtalDutyPassAction::Restore(XtalDutyRestoreAction::ConfigureCalibrationTone {
                    enabled,
                    selector,
                    step,
                }),
            )) => {
                crate::hardware::configure_phy_calibration_tone(registers, enabled, selector, step)
            }
            PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
                XtalDutyPassAction::Restore(XtalDutyRestoreAction::ConfigureRxClock { state }),
            )) => oer_chips_esp32s31_hal::radio::phy::pbus::configure_rx_clock(registers, state),
            PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
                XtalDutyPassAction::Restore(XtalDutyRestoreAction::ConfigureTxClock { state }),
            )) => oer_chips_esp32s31_hal::radio::phy::pbus::configure_tx_clock(registers, state),
            PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
                XtalDutyPassAction::Restore(XtalDutyRestoreAction::ConfigurePbusWorkModePulse),
            )) => {
                oer_chips_esp32s31_hal::radio::phy::agc::configure_pbus_work_mode_pulse(registers)
            }
            PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
                XtalDutyPassAction::Restore(XtalDutyRestoreAction::ClearPbusWorkModePulse),
            )) => oer_chips_esp32s31_hal::radio::phy::agc::clear_pbus_work_mode_pulse(registers),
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
        PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
            XtalDutyPassAction::Prepare(XtalDutyPrepareAction::ConfigureCalibrationTone {
                enabled,
                selector,
                step,
            }),
        )) => Some(PhyRfInitPrefixCompletion::XtalDuty(
            XtalDutyCalibrationCompletion::Pass(XtalDutyPassCompletion::Prepare(
                XtalDutyPrepareCompletion::CalibrationToneConfigured {
                    enabled,
                    selector,
                    step,
                },
            )),
        )),
        PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
            XtalDutyPassAction::Prepare(XtalDutyPrepareAction::ConfigureRxClock { state }),
        )) => Some(PhyRfInitPrefixCompletion::XtalDuty(
            XtalDutyCalibrationCompletion::Pass(XtalDutyPassCompletion::Prepare(
                XtalDutyPrepareCompletion::RxClockConfigured { state },
            )),
        )),
        PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
            XtalDutyPassAction::Prepare(XtalDutyPrepareAction::ConfigureTxClock { state }),
        )) => Some(PhyRfInitPrefixCompletion::XtalDuty(
            XtalDutyCalibrationCompletion::Pass(XtalDutyPassCompletion::Prepare(
                XtalDutyPrepareCompletion::TxClockConfigured { state },
            )),
        )),
        PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
            XtalDutyPassAction::Prepare(XtalDutyPrepareAction::ConfigurePbusDebugMode),
        )) => Some(PhyRfInitPrefixCompletion::XtalDuty(
            XtalDutyCalibrationCompletion::Pass(XtalDutyPassCompletion::Prepare(
                XtalDutyPrepareCompletion::PbusDebugModeConfigured,
            )),
        )),
        PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
            XtalDutyPassAction::Prepare(XtalDutyPrepareAction::PrepareRxDcoControlRestore),
        )) => Some(PhyRfInitPrefixCompletion::XtalDuty(
            XtalDutyCalibrationCompletion::Pass(XtalDutyPassCompletion::Prepare(
                XtalDutyPrepareCompletion::RxDcoControlRestorePrepared,
            )),
        )),
        PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
            XtalDutyPassAction::Prepare(XtalDutyPrepareAction::RxDco(
                PhyRxDcoAction::PrepareRxDcoControlRestore,
            )),
        )) => Some(PhyRfInitPrefixCompletion::XtalDuty(
            XtalDutyCalibrationCompletion::Pass(XtalDutyPassCompletion::Prepare(
                XtalDutyPrepareCompletion::RxDco(PhyRxDcoCompletion::RxDcoControlRestorePrepared),
            )),
        )),
        PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
            XtalDutyPassAction::Prepare(XtalDutyPrepareAction::RestoreRxDcoControl),
        )) => Some(PhyRfInitPrefixCompletion::XtalDuty(
            XtalDutyCalibrationCompletion::Pass(XtalDutyPassCompletion::Prepare(
                XtalDutyPrepareCompletion::RxDcoControlRestored,
            )),
        )),
        PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
            XtalDutyPassAction::Prepare(XtalDutyPrepareAction::RxDco(
                PhyRxDcoAction::RestoreRxDcoControl,
            )),
        )) => Some(PhyRfInitPrefixCompletion::XtalDuty(
            XtalDutyCalibrationCompletion::Pass(XtalDutyPassCompletion::Prepare(
                XtalDutyPrepareCompletion::RxDco(PhyRxDcoCompletion::RxDcoControlRestored),
            )),
        )),
        PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
            XtalDutyPassAction::Prepare(XtalDutyPrepareAction::RxDco(PhyRxDcoAction::DcIq(
                PhyDcIqAction::Configure(request),
            ))),
        )) => Some(PhyRfInitPrefixCompletion::XtalDuty(
            XtalDutyCalibrationCompletion::Pass(XtalDutyPassCompletion::Prepare(
                XtalDutyPrepareCompletion::RxDco(PhyRxDcoCompletion::DcIq(
                    PhyDcIqCompletion::Configured(request),
                )),
            )),
        )),
        PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
            XtalDutyPassAction::Prepare(XtalDutyPrepareAction::RxDco(PhyRxDcoAction::DcIq(
                PhyDcIqAction::SetEnable { request, enable },
            ))),
        )) => Some(PhyRfInitPrefixCompletion::XtalDuty(
            XtalDutyCalibrationCompletion::Pass(XtalDutyPassCompletion::Prepare(
                XtalDutyPrepareCompletion::RxDco(PhyRxDcoCompletion::DcIq(
                    PhyDcIqCompletion::EnableSet { request, enable },
                )),
            )),
        )),
        PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
            XtalDutyPassAction::Search(XtalDutySearchAction::SignalPower(
                PhySignalPowerAction::ConfigureClock {
                    request,
                    clock,
                    state,
                },
            )),
        )) => Some(PhyRfInitPrefixCompletion::XtalDuty(
            XtalDutyCalibrationCompletion::Pass(XtalDutyPassCompletion::Search(
                XtalDutySearchCompletion::SignalPower(PhySignalPowerCompletion::ClockConfigured {
                    request,
                    clock,
                    state,
                }),
            )),
        )),
        PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
            XtalDutyPassAction::Search(XtalDutySearchAction::SignalPower(
                PhySignalPowerAction::SetEstimatorEnable { request, enable },
            )),
        )) => Some(PhyRfInitPrefixCompletion::XtalDuty(
            XtalDutyCalibrationCompletion::Pass(XtalDutyPassCompletion::Search(
                XtalDutySearchCompletion::SignalPower(
                    PhySignalPowerCompletion::EstimatorEnableSet { request, enable },
                ),
            )),
        )),
        PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
            XtalDutyPassAction::Search(XtalDutySearchAction::SignalPower(
                PhySignalPowerAction::ConfigureEstimator { request, control },
            )),
        )) => Some(PhyRfInitPrefixCompletion::XtalDuty(
            XtalDutyCalibrationCompletion::Pass(XtalDutyPassCompletion::Search(
                XtalDutySearchCompletion::SignalPower(
                    PhySignalPowerCompletion::EstimatorConfigured { request, control },
                ),
            )),
        )),
        PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
            XtalDutyPassAction::Restore(XtalDutyRestoreAction::ConfigureCalibrationTone {
                enabled,
                selector,
                step,
            }),
        )) => Some(PhyRfInitPrefixCompletion::XtalDuty(
            XtalDutyCalibrationCompletion::Pass(XtalDutyPassCompletion::Restore(
                XtalDutyRestoreCompletion::CalibrationToneConfigured {
                    enabled,
                    selector,
                    step,
                },
            )),
        )),
        PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
            XtalDutyPassAction::Restore(XtalDutyRestoreAction::ConfigureRxClock { state }),
        )) => Some(PhyRfInitPrefixCompletion::XtalDuty(
            XtalDutyCalibrationCompletion::Pass(XtalDutyPassCompletion::Restore(
                XtalDutyRestoreCompletion::RxClockConfigured { state },
            )),
        )),
        PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
            XtalDutyPassAction::Restore(XtalDutyRestoreAction::ConfigureTxClock { state }),
        )) => Some(PhyRfInitPrefixCompletion::XtalDuty(
            XtalDutyCalibrationCompletion::Pass(XtalDutyPassCompletion::Restore(
                XtalDutyRestoreCompletion::TxClockConfigured { state },
            )),
        )),
        PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
            XtalDutyPassAction::Restore(XtalDutyRestoreAction::ConfigurePbusWorkModePulse),
        )) => Some(PhyRfInitPrefixCompletion::XtalDuty(
            XtalDutyCalibrationCompletion::Pass(XtalDutyPassCompletion::Restore(
                XtalDutyRestoreCompletion::PbusWorkModePulseConfigured,
            )),
        )),
        PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
            XtalDutyPassAction::Restore(XtalDutyRestoreAction::ClearPbusWorkModePulse),
        )) => Some(PhyRfInitPrefixCompletion::XtalDuty(
            XtalDutyCalibrationCompletion::Pass(XtalDutyPassCompletion::Restore(
                XtalDutyRestoreCompletion::PbusWorkModePulseCleared,
            )),
        )),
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
            PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
                XtalDutyPassAction::Prepare(XtalDutyPrepareAction::RxDco(
                    PhyRxDcoAction::DelayMicros { micros, .. },
                )),
            ))
            | PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
                XtalDutyPassAction::Prepare(XtalDutyPrepareAction::RxDco(PhyRxDcoAction::DcIq(
                    PhyDcIqAction::DelayMicros { micros, .. },
                ))),
            ))
            | PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
                XtalDutyPassAction::Search(XtalDutySearchAction::DelayMicros { micros, .. }),
            ))
            | PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
                XtalDutyPassAction::Search(XtalDutySearchAction::SignalPower(
                    PhySignalPowerAction::DelayMicros { micros, .. },
                )),
            ))
            | PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
                XtalDutyPassAction::Restore(XtalDutyRestoreAction::DelayMicros(micros)),
            )) => micros,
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
            PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
                XtalDutyPassAction::Prepare(XtalDutyPrepareAction::RxDco(
                    PhyRxDcoAction::DelayMicros { iteration, micros },
                )),
            )) => Ok(PhyRfInitPrefixCompletion::XtalDuty(
                XtalDutyCalibrationCompletion::Pass(XtalDutyPassCompletion::Prepare(
                    XtalDutyPrepareCompletion::RxDco(PhyRxDcoCompletion::DelayElapsed {
                        iteration,
                        micros,
                    }),
                )),
            )),
            PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
                XtalDutyPassAction::Prepare(XtalDutyPrepareAction::RxDco(PhyRxDcoAction::DcIq(
                    PhyDcIqAction::DelayMicros {
                        request,
                        phase,
                        micros,
                    },
                ))),
            )) => Ok(PhyRfInitPrefixCompletion::XtalDuty(
                XtalDutyCalibrationCompletion::Pass(XtalDutyPassCompletion::Prepare(
                    XtalDutyPrepareCompletion::RxDco(PhyRxDcoCompletion::DcIq(
                        PhyDcIqCompletion::DelayElapsed {
                            request,
                            phase,
                            micros,
                        },
                    )),
                )),
            )),
            PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
                XtalDutyPassAction::Search(XtalDutySearchAction::DelayMicros { candidate, .. }),
            )) => Ok(PhyRfInitPrefixCompletion::XtalDuty(
                XtalDutyCalibrationCompletion::Pass(XtalDutyPassCompletion::Search(
                    XtalDutySearchCompletion::DelayElapsed { candidate },
                )),
            )),
            PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
                XtalDutyPassAction::Search(XtalDutySearchAction::SignalPower(
                    PhySignalPowerAction::DelayMicros {
                        request,
                        phase,
                        micros,
                    },
                )),
            )) => Ok(PhyRfInitPrefixCompletion::XtalDuty(
                XtalDutyCalibrationCompletion::Pass(XtalDutyPassCompletion::Search(
                    XtalDutySearchCompletion::SignalPower(PhySignalPowerCompletion::DelayElapsed {
                        request,
                        phase,
                        micros,
                    }),
                )),
            )),
            PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
                XtalDutyPassAction::Restore(XtalDutyRestoreAction::DelayMicros(micros)),
            )) => Ok(PhyRfInitPrefixCompletion::XtalDuty(
                XtalDutyCalibrationCompletion::Pass(XtalDutyPassCompletion::Restore(
                    XtalDutyRestoreCompletion::DelayElapsed { micros },
                )),
            )),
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
    I2c(PhyColdI2cBinding),
    Mmio(PhyColdMmioBinding),
    Observation(PhyColdObservationBinding),
    Pbus(PhyColdPbusBinding),
    /// The PBUS clear, whole: its driver runs
    /// [`crate::analog::pbus::pbus_clear`].
    PbusClear,
    /// The crystal duty's direct frequency, whole: its driver runs
    /// [`crate::analog::rfpll::set_frequency`] and gives the prefix
    /// [`PhyColdExternalBinding::crystal_duty_frequency`].
    CrystalDutyFrequency(RfpllFrequencyRequest),
    /// The channel frequency's initialization, whole: its driver runs
    /// [`crate::analog::frequency::channel_frequency_init`].
    ChannelFrequencyInit(PhyChannelFrequencyInitRequest),
    Timer(PhyColdTimerBinding),
}

impl PhyColdExternalBinding {
    /// The prefix's input from the crystal duty's direct frequency.
    pub const fn crystal_duty_frequency(
        result: Result<crate::analog::rfpll::RfpllFrequencyOutcome, crate::fault::PhyFault>,
    ) -> PhyRfInitPrefixCompletion {
        PhyRfInitPrefixCompletion::XtalDuty(XtalDutyCalibrationCompletion::Pass(
            XtalDutyPassCompletion::Prepare(XtalDutyPrepareCompletion::Rfpll(result)),
        ))
    }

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
            PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
                XtalDutyPassAction::Prepare(XtalDutyPrepareAction::Rfpll(request)),
            )) => return Ok(Self::CrystalDutyFrequency(request)),
            PhyRfInitPrefixAction::ChannelFrequency(request) => {
                return Ok(Self::ChannelFrequencyInit(request));
            }
            _ => {}
        }
        if let Ok(binding) = PhyColdI2cBinding::new(action) {
            return Ok(Self::I2c(binding));
        }
        if let Ok(binding) = PhyColdMmioBinding::new(action) {
            return Ok(Self::Mmio(binding));
        }
        if let Ok(binding) = PhyColdPbusBinding::new(action) {
            return Ok(Self::Pbus(binding));
        }
        if let Ok(binding) = PhyColdObservationBinding::new(action) {
            return Ok(Self::Observation(binding));
        }
        if let Ok(binding) = PhyColdTimerBinding::new(action) {
            return Ok(Self::Timer(binding));
        }
        Err(PhyColdLoweringError::UnsupportedAction)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyColdObservationRequest {
    ConfigurePbusWorkMode,
    ReadRxDcoPbus(crate::analog::pbus::PbusPoint),
    ObserveDcIqReadiness {
        request: PhyDcIqEstimateRequest,
        readiness_activity_edges: u16,
        readiness_samples: u16,
    },
    ReadDcIqAccumulators(PhyDcIqEstimateRequest),
    ObserveSignalPowerReadiness {
        request: PhySignalPowerRequest,
        readiness_activity_edges: u16,
        readiness_samples: u16,
    },
    ReadSignalPowerAccumulators(PhySignalPowerRequest),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyColdObservationResult {
    PbusWorkMode {
        settle_required: bool,
    },
    RxDcoPbusRead {
        point: crate::analog::pbus::PbusPoint,
        value: u32,
    },
    DcIqReadiness {
        request: PhyDcIqEstimateRequest,
        snapshot: PhyDcIqReadinessSnapshot,
    },
    DcIqAccumulators {
        request: PhyDcIqEstimateRequest,
        snapshot: PhyDcIqAccumulatorSnapshot,
    },
    SignalPowerReadiness {
        request: PhySignalPowerRequest,
        snapshot: PhyDcIqReadinessSnapshot,
    },
    SignalPowerAccumulators {
        request: PhySignalPowerRequest,
        snapshot: PhySignalPowerAccumulatorSnapshot,
    },
}

/// One finite MMIO operation whose sampled value is part of the completion.
///
/// This is separate from [`PhyColdMmioBinding`] so a dynamic register sample
/// cannot be fabricated by constructing a fixed completion. Consuming the
/// binding returns the observation to exactly the parent action that requested
/// it.
#[derive(Debug, Eq, PartialEq)]
pub struct PhyColdObservationBinding {
    outer_action: PhyRfInitPrefixAction,
    request: PhyColdObservationRequest,
}

impl PhyColdObservationBinding {
    pub fn new(outer_action: PhyRfInitPrefixAction) -> Result<Self, PhyColdLoweringError> {
        let request = match outer_action {
            PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
                XtalDutyPassAction::Restore(XtalDutyRestoreAction::ConfigurePbusWorkMode),
            )) => PhyColdObservationRequest::ConfigurePbusWorkMode,
            PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
                XtalDutyPassAction::Prepare(XtalDutyPrepareAction::RxDco(
                    PhyRxDcoAction::ReadPbus(point),
                )),
            )) if point == crate::analog::pbus::BB_SECOND => {
                PhyColdObservationRequest::ReadRxDcoPbus(point)
            }
            PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
                XtalDutyPassAction::Prepare(XtalDutyPrepareAction::RxDco(PhyRxDcoAction::DcIq(
                    PhyDcIqAction::AwaitReadinessEdge {
                        request,
                        readiness_activity_edges,
                        readiness_samples,
                    },
                ))),
            )) => PhyColdObservationRequest::ObserveDcIqReadiness {
                request,
                readiness_activity_edges,
                readiness_samples,
            },
            PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
                XtalDutyPassAction::Prepare(XtalDutyPrepareAction::RxDco(PhyRxDcoAction::DcIq(
                    PhyDcIqAction::ReadAccumulators(request),
                ))),
            )) => PhyColdObservationRequest::ReadDcIqAccumulators(request),
            PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
                XtalDutyPassAction::Search(XtalDutySearchAction::SignalPower(
                    PhySignalPowerAction::AwaitReadinessEdge {
                        request,
                        readiness_activity_edges,
                        readiness_samples,
                    },
                )),
            )) => PhyColdObservationRequest::ObserveSignalPowerReadiness {
                request,
                readiness_activity_edges,
                readiness_samples,
            },
            PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
                XtalDutyPassAction::Search(XtalDutySearchAction::SignalPower(
                    PhySignalPowerAction::ReadAccumulators(request),
                )),
            )) => PhyColdObservationRequest::ReadSignalPowerAccumulators(request),
            _ => return Err(PhyColdLoweringError::UnsupportedAction),
        };
        Ok(Self {
            outer_action,
            request,
        })
    }

    pub const fn outer_action(&self) -> PhyRfInitPrefixAction {
        self.outer_action
    }

    pub const fn request(&self) -> PhyColdObservationRequest {
        self.request
    }

    pub fn into_completion(
        self,
        result: PhyColdObservationResult,
    ) -> Result<PhyRfInitPrefixCompletion, PhyColdLoweringError> {
        match (self.outer_action, result) {
            (
                PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
                    XtalDutyPassAction::Restore(XtalDutyRestoreAction::ConfigurePbusWorkMode),
                )),
                PhyColdObservationResult::PbusWorkMode { settle_required },
            ) => Ok(PhyRfInitPrefixCompletion::XtalDuty(
                XtalDutyCalibrationCompletion::Pass(XtalDutyPassCompletion::Restore(
                    XtalDutyRestoreCompletion::PbusWorkModeConfigured { settle_required },
                )),
            )),
            (
                PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
                    XtalDutyPassAction::Prepare(XtalDutyPrepareAction::RxDco(
                        PhyRxDcoAction::ReadPbus(point),
                    )),
                )),
                PhyColdObservationResult::RxDcoPbusRead {
                    point: completed,
                    value,
                },
            ) if point == completed => Ok(PhyRfInitPrefixCompletion::XtalDuty(
                XtalDutyCalibrationCompletion::Pass(XtalDutyPassCompletion::Prepare(
                    XtalDutyPrepareCompletion::RxDco(PhyRxDcoCompletion::PbusRead { point, value }),
                )),
            )),
            (
                PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
                    XtalDutyPassAction::Prepare(XtalDutyPrepareAction::RxDco(
                        PhyRxDcoAction::DcIq(PhyDcIqAction::AwaitReadinessEdge { request, .. }),
                    )),
                )),
                PhyColdObservationResult::DcIqReadiness {
                    request: completed,
                    snapshot,
                },
            ) if request == completed => Ok(PhyRfInitPrefixCompletion::XtalDuty(
                XtalDutyCalibrationCompletion::Pass(XtalDutyPassCompletion::Prepare(
                    XtalDutyPrepareCompletion::RxDco(PhyRxDcoCompletion::DcIq(
                        PhyDcIqCompletion::ReadinessObserved { request, snapshot },
                    )),
                )),
            )),
            (
                PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
                    XtalDutyPassAction::Prepare(XtalDutyPrepareAction::RxDco(
                        PhyRxDcoAction::DcIq(PhyDcIqAction::ReadAccumulators(request)),
                    )),
                )),
                PhyColdObservationResult::DcIqAccumulators {
                    request: completed,
                    snapshot,
                },
            ) if request == completed => Ok(PhyRfInitPrefixCompletion::XtalDuty(
                XtalDutyCalibrationCompletion::Pass(XtalDutyPassCompletion::Prepare(
                    XtalDutyPrepareCompletion::RxDco(PhyRxDcoCompletion::DcIq(
                        PhyDcIqCompletion::AccumulatorsRead { request, snapshot },
                    )),
                )),
            )),
            (
                PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
                    XtalDutyPassAction::Search(XtalDutySearchAction::SignalPower(
                        PhySignalPowerAction::AwaitReadinessEdge { request, .. },
                    )),
                )),
                PhyColdObservationResult::SignalPowerReadiness {
                    request: completed,
                    snapshot,
                },
            ) if request == completed => Ok(PhyRfInitPrefixCompletion::XtalDuty(
                XtalDutyCalibrationCompletion::Pass(XtalDutyPassCompletion::Search(
                    XtalDutySearchCompletion::SignalPower(
                        PhySignalPowerCompletion::ReadinessObserved { request, snapshot },
                    ),
                )),
            )),
            (
                PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
                    XtalDutyPassAction::Search(XtalDutySearchAction::SignalPower(
                        PhySignalPowerAction::ReadAccumulators(request),
                    )),
                )),
                PhyColdObservationResult::SignalPowerAccumulators {
                    request: completed,
                    snapshot,
                },
            ) if request == completed => Ok(PhyRfInitPrefixCompletion::XtalDuty(
                XtalDutyCalibrationCompletion::Pass(XtalDutyPassCompletion::Search(
                    XtalDutySearchCompletion::SignalPower(
                        PhySignalPowerCompletion::AccumulatorsRead { request, snapshot },
                    ),
                )),
            )),
            _ => Err(PhyColdLoweringError::UnexpectedOutcome),
        }
    }

    /// Consume an independently owned Rust deadline for a readiness action.
    ///
    /// Ordinary sampled observations cannot fabricate a timeout. Conversely,
    /// only the two readiness actions accept this completion; fixed MMIO
    /// samples and the open-I2C deadline fail closed.
    pub fn into_timeout_completion(
        self,
    ) -> Result<PhyRfInitPrefixCompletion, PhyColdLoweringError> {
        match self.outer_action {
            PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
                XtalDutyPassAction::Prepare(XtalDutyPrepareAction::RxDco(PhyRxDcoAction::DcIq(
                    PhyDcIqAction::AwaitReadinessEdge { request, .. },
                ))),
            )) => Ok(PhyRfInitPrefixCompletion::XtalDuty(
                XtalDutyCalibrationCompletion::Pass(XtalDutyPassCompletion::Prepare(
                    XtalDutyPrepareCompletion::RxDco(PhyRxDcoCompletion::DcIq(
                        PhyDcIqCompletion::ReadinessTimedOut(request),
                    )),
                )),
            )),
            PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
                XtalDutyPassAction::Search(XtalDutySearchAction::SignalPower(
                    PhySignalPowerAction::AwaitReadinessEdge { request, .. },
                )),
            )) => Ok(PhyRfInitPrefixCompletion::XtalDuty(
                XtalDutyCalibrationCompletion::Pass(XtalDutyPassCompletion::Search(
                    XtalDutySearchCompletion::SignalPower(
                        PhySignalPowerCompletion::ReadinessTimedOut(request),
                    ),
                )),
            )),
            _ => Err(PhyColdLoweringError::UnsupportedAction),
        }
    }

    pub fn execute_target<R: oer_chips_esp32s31_hal::system::owner::SharedPhyContext>(
        self,
        registers: &mut R,
    ) -> Result<PhyRfInitPrefixCompletion, PhyColdLoweringError> {
        match self.request {
            PhyColdObservationRequest::ConfigurePbusWorkMode => {
                let settle_required = oer_chips_family_radio_phy::pbus::configure_work_mode(
                    &mut oer_chips_esp32s31_hal::radio::phy::pbus::port(registers),
                );
                self.into_completion(PhyColdObservationResult::PbusWorkMode { settle_required })
            }
            PhyColdObservationRequest::ReadRxDcoPbus(point) => {
                let value = u32::from(oer_chips_esp32s31_hal::radio::phy::pbus::read_result(
                    registers, point,
                ));
                self.into_completion(PhyColdObservationResult::RxDcoPbusRead { point, value })
            }
            PhyColdObservationRequest::ObserveDcIqReadiness { request, .. } => {
                let snapshot = crate::calibration::estimator::sample_readiness_target(registers);
                self.into_completion(PhyColdObservationResult::DcIqReadiness { request, snapshot })
            }
            PhyColdObservationRequest::ReadDcIqAccumulators(request) => {
                let snapshot = crate::calibration::estimator::read_accumulators_target(registers);
                self.into_completion(PhyColdObservationResult::DcIqAccumulators {
                    request,
                    snapshot,
                })
            }
            PhyColdObservationRequest::ObserveSignalPowerReadiness { request, .. } => {
                let snapshot = crate::calibration::estimator::sample_readiness_target(registers);
                self.into_completion(PhyColdObservationResult::SignalPowerReadiness {
                    request,
                    snapshot,
                })
            }
            PhyColdObservationRequest::ReadSignalPowerAccumulators(request) => {
                let snapshot =
                    oer_chips_esp32s31_hal::radio::phy::iq_estimator::read_signal_power(registers);
                self.into_completion(PhyColdObservationResult::SignalPowerAccumulators {
                    request,
                    snapshot: crate::rx::signal_power::PhySignalPowerAccumulatorSnapshot {
                        sum_i: snapshot.sum_i,
                        difference_i: snapshot.difference_i,
                        difference_q: snapshot.difference_q,
                        sum_q: snapshot.sum_q,
                    },
                })
            }
        }
    }
}

/// The force test of one crystal-duty action: its command, and the
/// parent's two inputs, done or its wait run out.
#[derive(Debug, Eq, PartialEq)]
pub struct PhyColdPbusBinding {
    outer_action: PhyRfInitPrefixAction,
    transaction: ForceTest,
}

impl PhyColdPbusBinding {
    pub fn new(outer_action: PhyRfInitPrefixAction) -> Result<Self, PhyColdLoweringError> {
        let transaction = match outer_action {
            PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
                XtalDutyPassAction::Prepare(XtalDutyPrepareAction::ForcePbus(transaction)),
            ))
            | PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
                XtalDutyPassAction::Prepare(XtalDutyPrepareAction::RxDco(
                    PhyRxDcoAction::ForcePbus(transaction),
                )),
            ))
            | PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
                XtalDutyPassAction::Restore(XtalDutyRestoreAction::ForcePbus(transaction)),
            )) => transaction,
            _ => return Err(PhyColdLoweringError::UnsupportedAction),
        };
        Ok(Self {
            outer_action,
            transaction,
        })
    }
}

impl crate::analog::pbus::ParentForceTest for PhyColdPbusBinding {
    type Completion = Result<PhyRfInitPrefixCompletion, PhyColdLoweringError>;

    fn command(&self) -> ForceTest {
        self.transaction
    }

    fn completed(self) -> Self::Completion {
        match self.outer_action {
            PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
                XtalDutyPassAction::Prepare(XtalDutyPrepareAction::ForcePbus(transaction)),
            )) if transaction == self.transaction => Ok(PhyRfInitPrefixCompletion::XtalDuty(
                XtalDutyCalibrationCompletion::Pass(XtalDutyPassCompletion::Prepare(
                    XtalDutyPrepareCompletion::PbusForceCompleted(transaction),
                )),
            )),
            PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
                XtalDutyPassAction::Prepare(XtalDutyPrepareAction::RxDco(
                    PhyRxDcoAction::ForcePbus(transaction),
                )),
            )) if transaction == self.transaction => Ok(PhyRfInitPrefixCompletion::XtalDuty(
                XtalDutyCalibrationCompletion::Pass(XtalDutyPassCompletion::Prepare(
                    XtalDutyPrepareCompletion::RxDco(PhyRxDcoCompletion::PbusForceCompleted(
                        transaction,
                    )),
                )),
            )),
            PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
                XtalDutyPassAction::Restore(XtalDutyRestoreAction::ForcePbus(transaction)),
            )) if transaction == self.transaction => Ok(PhyRfInitPrefixCompletion::XtalDuty(
                XtalDutyCalibrationCompletion::Pass(XtalDutyPassCompletion::Restore(
                    XtalDutyRestoreCompletion::PbusForceCompleted(transaction),
                )),
            )),
            _ => Err(PhyColdLoweringError::UnexpectedOutcome),
        }
    }

    fn timed_out(self) -> Self::Completion {
        match self.outer_action {
            PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
                XtalDutyPassAction::Prepare(XtalDutyPrepareAction::ForcePbus(transaction)),
            )) if transaction == self.transaction => Ok(PhyRfInitPrefixCompletion::XtalDuty(
                XtalDutyCalibrationCompletion::Pass(XtalDutyPassCompletion::Prepare(
                    XtalDutyPrepareCompletion::PbusForceTimedOut(transaction),
                )),
            )),
            PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
                XtalDutyPassAction::Prepare(XtalDutyPrepareAction::RxDco(
                    PhyRxDcoAction::ForcePbus(transaction),
                )),
            )) if transaction == self.transaction => Ok(PhyRfInitPrefixCompletion::XtalDuty(
                XtalDutyCalibrationCompletion::Pass(XtalDutyPassCompletion::Prepare(
                    XtalDutyPrepareCompletion::RxDco(PhyRxDcoCompletion::PbusForceTimedOut(
                        transaction,
                    )),
                )),
            )),
            PhyRfInitPrefixAction::XtalDuty(XtalDutyCalibrationAction::Pass(
                XtalDutyPassAction::Restore(XtalDutyRestoreAction::ForcePbus(transaction)),
            )) if transaction == self.transaction => Ok(PhyRfInitPrefixCompletion::XtalDuty(
                XtalDutyCalibrationCompletion::Pass(XtalDutyPassCompletion::Restore(
                    XtalDutyRestoreCompletion::PbusForceTimedOut(transaction),
                )),
            )),
            _ => Err(PhyColdLoweringError::UnexpectedOutcome),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyColdLocalStep {
    /// One finite state-only action was applied.  The caller may consume
    /// another bounded action in the same executor dispatch or yield.
    StateAdvanced,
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

    pub fn step_local(
        &mut self,
        state: &mut PhyState,
    ) -> Result<PhyColdLocalStep, PhyColdTransitionError> {
        let action = self.transition.action();
        let completion = match action {
            PhyRfInitPrefixAction::InspectRcCalibrationState => {
                PhyRfInitPrefixCompletion::RcCalibrationStateInspected {
                    already_complete: state.rc_calibration_complete(),
                }
            }
            PhyRfInitPrefixAction::ApplyRcCalibration(result) => {
                state.apply_rc_calibration(result);
                PhyRfInitPrefixCompletion::RcCalibrationApplied
            }
            PhyRfInitPrefixAction::CaptureFilterDcapParameters => {
                PhyRfInitPrefixCompletion::FilterDcapParametersCaptured(
                    state.filter_dcap_parameters(),
                )
            }
            PhyRfInitPrefixAction::CaptureXtalDutyParameters => {
                PhyRfInitPrefixCompletion::XtalDutyParametersCaptured(state.xtal_duty_parameters())
            }
            PhyRfInitPrefixAction::CaptureChannelFrequencyControl => {
                PhyRfInitPrefixCompletion::ChannelFrequencyControlCaptured(
                    state.channel_frequency_control(),
                )
            }
            PhyRfInitPrefixAction::Complete(outcome) => {
                state.synchronize_success(outcome);
                return Ok(PhyColdLocalStep::Complete(outcome));
            }
            external => return Ok(PhyColdLocalStep::External(external)),
        };

        self.transition.advance(completion)?;
        Ok(PhyColdLocalStep::StateAdvanced)
    }

    pub fn advance_external(
        &mut self,
        state: &mut PhyState,
        completion: PhyRfInitPrefixCompletion,
    ) -> Result<(), PhyColdTransitionError> {
        self.transition.advance(completion)?;
        if let PhyRfInitPrefixAction::Complete(outcome) = self.transition.action() {
            state.synchronize_success(outcome);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
