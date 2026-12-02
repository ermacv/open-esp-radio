//! Typed physical leaves, shared by production and validation owners.
use super::{
    Clock, ControlCommand, ForceTest, Hardware, PhyDcIqAction, PhyDcIqCompletion,
    PhyGainMemoryEntry, PhyShortDelay, RfpllFrequencyAction, RfpllFrequencyCompletion, RxError,
};

impl<R: oer_chips_esp32s31_hal::system::owner::SharedPhyContext> Hardware for R {
    #[inline]
    fn control<D: PhyShortDelay, K: oer_portable_settle::SettleCounter + ?Sized>(
        &mut self,
        counter: &K,
        command: ControlCommand,
    ) -> Result<(), RxError> {
        use oer_chips_esp32s31_hal::radio::phy::{agc, baseband, pbus, rx_dco};
        match command {
            ControlCommand::PrepareRoot | ControlCommand::PrepareCalibration => {
                rx_dco::prepare_control_restore(self).map_err(|_| RxError::Hardware)?
            }
            ControlCommand::RestoreRoot | ControlCommand::RestoreCalibration => {
                rx_dco::restore_control(self).map_err(|_| RxError::Hardware)?
            }
            ControlCommand::Registers(calibration) => {
                crate::hardware::configure_phy_rx_gain_dc_registers(self, calibration)
            }
            ControlCommand::Debug => oer_chips_family_radio_phy::pbus::configure_debug_mode(
                &mut oer_chips_esp32s31_hal::radio::phy::pbus::port(self),
            ),
            ControlCommand::RxClock(state) => pbus::configure_rx_clock(self, state),
            ControlCommand::TxClock(state) => pbus::configure_tx_clock(self, state),
            ControlCommand::WorkMode => {
                if oer_chips_family_radio_phy::pbus::configure_work_mode(
                    &mut oer_chips_esp32s31_hal::radio::phy::pbus::port(self),
                ) {
                    D::settle(counter, crate::executor::wait::SETTLE_ONE_MICRO);
                    agc::configure_pbus_work_mode_pulse(self);
                    D::settle(counter, crate::executor::wait::SETTLE_TWO_MICROS);
                    agc::clear_pbus_work_mode_pulse(self);
                }
            }
            ControlCommand::Limits(last) => agc::configure_rx_gain_limits(self, last),
            ControlCommand::IqCorrection => baseband::enable_iq_correction(self),
        }
        Ok(())
    }
    #[inline]
    fn pbus<C: Clock + oer_portable_settle::SettleCounter>(
        &mut self,
        clock: &C,
        command: ForceTest,
        record: &mut crate::record::PhyRecord,
    ) -> Result<bool, RxError> {
        // The program's input until the RX gain's own area: a window that
        // ran out is `false`, and the record keeps which.
        Ok(crate::analog::pbus::force(
            clock,
            self,
            command,
            record,
            crate::record::WaitSite::RxGain,
        )
        .is_ok())
    }
    #[inline]
    fn read_pbus(&mut self, point: crate::analog::pbus::PbusPoint) -> Result<u32, RxError> {
        Ok(u32::from(
            oer_chips_esp32s31_hal::radio::phy::pbus::read_result(self, point),
        ))
    }
    #[inline]
    fn entry(&mut self, command: PhyGainMemoryEntry) -> Result<(), RxError> {
        oer_chips_esp32s31_hal::radio::phy::memory::program_gain_memory_entry(self, command);
        Ok(())
    }
    #[inline]
    fn estimator<D: PhyShortDelay, K: oer_portable_settle::SettleCounter + ?Sized>(
        &mut self,
        counter: &K,
        command: PhyDcIqAction,
    ) -> Result<PhyDcIqCompletion, RxError> {
        use crate::calibration::estimator::PhyDcIqExternalBinding as B;
        match B::lower(command).map_err(|_| RxError::WrongCompletion)? {
            B::Mmio(binding) => binding
                .capture_target::<D, _>(counter, self)
                .map_err(port_error),
            B::Readiness(binding) => binding
                .capture_target::<D, _>(counter, self)
                .map_err(port_error),
            B::Timer(binding) => {
                settle::<D, _>(counter, binding.micros())?;
                Ok(binding.into_completion())
            }
        }
    }
    #[inline]
    fn frequency<D: PhyShortDelay, C: Clock + oer_portable_settle::SettleCounter>(
        &mut self,
        clock: &C,
        command: RfpllFrequencyAction,
    ) -> Result<RfpllFrequencyCompletion, RxError> {
        use crate::analog::rfpll::RfpllFrequencyExternalBinding as B;
        match B::lower(command).map_err(|_| RxError::WrongCompletion)? {
            B::Mmio(binding) => Ok(binding.execute_target(self)),
            B::Timer(binding) => {
                settle::<D, _>(clock, binding.micros())?;
                Ok(binding.into_completion())
            }
            B::I2c(_) => Err(RxError::WrongCompletion),
        }
    }
    #[inline]
    fn write_field<C: Clock + oer_portable_settle::SettleCounter>(
        &mut self,
        clock: &C,
        value: crate::analog::i2c::FieldValue,
        record: &mut crate::record::PhyRecord,
    ) -> Result<(), RxError> {
        crate::analog::i2c::write_field(
            clock,
            self,
            value,
            record,
            crate::record::WaitSite::RxProgramField,
        )
        .map_err(|_| RxError::TimedOut)
    }
}

fn settle<D: PhyShortDelay, K: oer_portable_settle::SettleCounter + ?Sized>(
    counter: &K,
    micros: u32,
) -> Result<(), RxError> {
    let limit =
        crate::executor::wait::short_limit::<D>(u64::from(micros)).ok_or(RxError::Capability)?;
    D::settle(counter, limit);
    Ok(())
}

fn port_error(error: crate::target_executor::PhyTargetPortError) -> RxError {
    use crate::target_executor::PhyTargetPortError as E;
    match error {
        E::HardwareEdgeTimedOut => RxError::TimedOut,
        E::HardwareCapabilityUnavailable => RxError::Capability,
        E::RfOperationLimit => RxError::OperationLimit,
        E::UnexpectedBinding => RxError::WrongCompletion,
        _ => RxError::Hardware,
    }
}
