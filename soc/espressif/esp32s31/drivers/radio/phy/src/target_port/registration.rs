//! `register_chipv7_phy`, whole, as one procedure: its levels and the text
//! between them, in the vendor's order (SOURCE:
//! BLOB_LIBPHY_REGISTER_CHIPV7_PHY, Blobray `function-records`).
//!
//! The levels, outer to inner:
//! - [`ForceHeld`]: the common PHY control prepared and TX/RX forced;
//!   taken down by the hardware frequency control and the force's release.
//! - [`BbpllCalibrationEnd`]: the BBPLL calibration `phy_rf_init` enables;
//!   taken down by its disable.
//! - [`CalibrationClock`]: the calibration clock, on and off.
//!
//! On the way to its end the registration leaves each level as the vendor's
//! parent does: the clock after the baseband, the temperature read, the
//! BBPLL calibration after it, the final read, then the force's level. A
//! failure takes down the levels it is inside of, and none it did not
//! reach.

use oer_ip_espressif_fe_block::registers::frequency_control::HardwareFrequencyDisable as PhyFrequencyControl;
use oer_soc_espressif_esp32s31_hal::{
    analog_i2c::Host, radio::owner::CalibrationAccess, radio::phy::prelude,
    types::PhyBbpllCalibration, types::PhyWifiEnable,
};

use super::{PhyObserver, Timer};
use crate::{
    analog::pbus::{ForceTxRx, force_txrx},
    channel::ChannelRequest,
    fault::PhyFault,
    record::WaitSite,
    scope::{Level, within_waiting},
    state::PhyState,
    wait::poll::{BoundedPoll, Holds},
};

/// The poll of a busy I2C master after its reset pulse: a thousand samples, a
/// microsecond before each, and the registration gives up on it.
///
/// The count and the hold are ours. SOURCE: rev0 ROM `phy_i2c_master_reset`
/// (+0x3e..+0x46, +0x66..+0x6e) spins on the host's busy bit after the pulse with
/// no bound and no delay. The wake asks the same of the same masters within one observation
/// settle, 20 µs ([`super::radio_lifecycle`]'s `reset_wake_i2c_master`), for its stretch is
/// held off from the level's other work. No run measured how long a master stays busy, so
/// neither bound is a limit of the hardware's.
const MASTER_RESET: BoundedPoll =
    BoundedPoll::constant::<1_000>(crate::wait::SETTLE_ONE_MICRO, Holds::Before);

/// The final read's byte: the SDM's update enable, as the analog bus
/// routes it.
///
/// SOURCE: pinned libphy `register_chipv7_phy`: one `phy_i2c_readReg` of
/// it after `phy_bbpll_cal(0)`; nothing reads its value.
const FINAL_BYTE: crate::analog::i2c::Byte =
    routed_byte!(crate::analog::i2c::analog_i2c::sdm::update_enable::UPDATE_ENABLE.address());

/// The common PHY control prepared and TX/RX forced: set up by
/// `phy_force_txrx_off_new(1)` after the common control's preparation,
/// taken down by the hardware frequency control (`phy_en_hw_set_freq`) and
/// the force's release (`phy_force_txrx_off_new(0)`).
struct ForceHeld<'r, 't, T, R> {
    timer: &'t T,
    registers: &'r mut R,
}

impl<T, R> Level for ForceHeld<'_, '_, T, R>
where
    T: oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally,
    R: CalibrationAccess,
{
    type SetUpFault = core::convert::Infallible;
    type TakeDownFault = core::convert::Infallible;

    fn set_up(&mut self) -> Result<(), Self::SetUpFault> {
        oer_soc_espressif_esp32s31_hal::radio::phy::modem_baseband(self.registers)
            .set_wifi(PhyWifiEnable::Disabled);
        force_txrx::<_>(self.timer, self.registers, ForceTxRx::Hold);
        Ok(())
    }

    fn take_down(&mut self) -> Result<(), Self::TakeDownFault> {
        oer_soc_espressif_esp32s31_hal::radio::phy::front_end_frequency(self.registers)
            .set_hardware_control(PhyFrequencyControl::Hardware);
        force_txrx::<_>(self.timer, self.registers, ForceTxRx::Release);
        Ok(())
    }
}

/// The BBPLL calibration: enabled by `phy_rf_init`'s second write, in its
/// place in the vendor's order, so the set-up writes nothing; taken down
/// by `phy_bbpll_cal(0)`.
struct BbpllCalibrationEnd<'r, R> {
    registers: &'r mut R,
}

impl<R: CalibrationAccess> Level for BbpllCalibrationEnd<'_, R> {
    type SetUpFault = core::convert::Infallible;
    type TakeDownFault = core::convert::Infallible;

    fn set_up(&mut self) -> Result<(), Self::SetUpFault> {
        Ok(())
    }

    fn take_down(&mut self) -> Result<(), Self::TakeDownFault> {
        oer_soc_espressif_esp32s31_hal::radio::phy::analog_bus(self.registers)
            .set_bbpll_calibration(PhyBbpllCalibration::Disabled);
        Ok(())
    }
}

/// The calibration clock, on at its set-up and off at its take-down.
struct CalibrationClock<'r, R> {
    registers: &'r mut R,
}

impl<R: CalibrationAccess> Level for CalibrationClock<'_, R> {
    type SetUpFault = core::convert::Infallible;
    type TakeDownFault = core::convert::Infallible;

    fn set_up(&mut self) -> Result<(), Self::SetUpFault> {
        oer_soc_espressif_esp32s31_hal::radio::phy::front_end_clocks(self.registers)
            .enable_calibration_clock();
        Ok(())
    }

    fn take_down(&mut self) -> Result<(), Self::TakeDownFault> {
        oer_soc_espressif_esp32s31_hal::radio::phy::front_end_clocks(self.registers)
            .disable_calibration_clock();
        Ok(())
    }
}

/// The prelude inside the force's level: the frequency module's reset, the
/// hardware frequency control off and its 2 µs, each I2C master reset when
/// busy (`phy_i2c_master_reset`), which the record keeps: no command of this
/// registration has run yet.
///
/// # Errors
///
/// [`PhyFault`]: a master stayed busy; the record keeps its host and
/// [`WaitSite::RegistrationMasterReset`].
pub(super) fn before_calibration<T, R>(
    timer: &T,
    registers: &mut R,
    record: &mut crate::record::PhyRecord,
) -> Result<(), PhyFault>
where
    T: Timer + oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally,
    R: CalibrationAccess,
{
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_frequency(registers).reset_module();
    oer_soc_espressif_esp32s31_hal::radio::phy::front_end_frequency(registers)
        .set_hardware_control(PhyFrequencyControl::Software);
    crate::wait::settle::<_>(timer, crate::wait::SETTLE_TWO_MICROS);
    for host in [Host::Host0, Host::Host1] {
        if oer_soc_espressif_esp32s31_hal::radio::phy::analog_bus(registers).is_busy(host) {
            record.master_found_busy(WaitSite::RegistrationMasterReset, host);
            oer_soc_espressif_esp32s31_hal::radio::phy::analog_bus(registers)
                .pulse_master_reset(host);
            let Ok(sampled) = MASTER_RESET.run_held(
                |hold| crate::wait::settle::<_>(timer, hold),
                || {
                    let idle = !oer_soc_espressif_esp32s31_hal::radio::phy::analog_bus(registers)
                        .is_busy(host);
                    Ok::<_, core::convert::Infallible>(idle.then_some(()))
                },
            );
            if sampled.seen() == crate::wait::Seen::NotReady {
                record.exhausted(
                    WaitSite::RegistrationMasterReset,
                    crate::record::Transaction::MasterReset(host),
                );
                return Err(PhyFault);
            }
        }
    }
    Ok(())
}

/// `register_chipv7_phy`, whole, over `state`, tuning to `channel`. A
/// fault keeps its site in the record.
///
/// # Its stretch
///
/// One declared stretch: the registration gives its level up nowhere but
/// at its timer waits (the prelude's 2 µs and the master reset's samples,
/// the readiness retries longer than a short settle), so it holds off the
/// tasks of its level and of every level below it for its whole length.
///
/// - **Time:** 41 734 µs on the pair's receiver and 39 479 µs on its
///   sender (`register-micros`, the pair's run of `1d5010803`, leases
///   #2549–#2552; 42 720 and 40 185 at `fb6c39916`), its waits included.
/// - **Instructions:** the stretches' report gives roots, not procedures.
///   The radio level's root in rx-ring (`hart0-P2`, line 17) is at least
///   294 280 instructions at `1d5010803`, and its longest path enters the
///   registration twice (a turn's take-down and its cold start), so one
///   registration is a part of that figure the report does not separate.
/// - **What it holds off** in the pair's probes, whose radio's session runs it
///   on the application's level: the application's other tasks (the HIL console
///   and the watchdog's feeding task, every `RTC_WATCHDOG_FEED_PERIOD` = 1000 ms). Their one written deadline is the RTC watchdog's,
///   `RTC_WATCHDOG_BUDGET` = 9 000 ms: 43 ms is about 4 % of a feeding period
///   and 0.5 % of the budget. Nothing is cut for a deadline that has no need
///   (the owner's decision, 2026-12-13).
pub(super) async fn registration<T, R, O>(
    timer: &T,
    registers: &mut R,
    observer: &mut O,
    state: &mut PhyState,
    channel: ChannelRequest,
) -> Result<(), PhyFault>
where
    T: Timer + oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally,
    R: oer_soc_espressif_esp32s31_hal::radio::owner::SensorAccess + CalibrationAccess,
    O: PhyObserver,
{
    let held = ForceHeld::<T, R> { timer, registers };
    within_waiting(held, async |held: &mut ForceHeld<'_, '_, T, R>| {
        before_calibration::<T, R>(timer, held.registers, state.record_mut())?;
        state.begin_full_calibration(crate::PhyConfig::production());
        prelude::configure_fixed_xtal_40mhz(held.registers);
        within_waiting(
            BbpllCalibrationEnd {
                registers: &mut *held.registers,
            },
            async |bbpll: &mut BbpllCalibrationEnd<'_, R>| {
                within_waiting(
                    CalibrationClock {
                        registers: &mut *bbpll.registers,
                    },
                    async |clock: &mut CalibrationClock<'_, R>| {
                        super::rf_init::rf_init::<_, _>(timer, clock.registers, state).await?;
                        super::baseband::baseband::<_, _, _>(
                            timer,
                            clock.registers,
                            observer,
                            state,
                            channel,
                        )
                    },
                )
                .await?;
                let outcome = crate::analog::temperature::temperature(
                    timer,
                    bbpll.registers,
                    state.record_mut(),
                    WaitSite::RegistrationTemperature,
                )?;
                state.apply_register_temperature_outcome(outcome);
                Ok::<_, PhyFault>(())
            },
        )
        .await?;
        // The final read's value: nothing reads it, as nothing reads the
        // vendor's. One poll, an observation settle (20 µs at most).
        oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::read_byte(
            oer_soc_espressif_esp32s31_hal::radio::phy::registers::analog_master(held.registers),
            FINAL_BYTE,
            crate::wait::poll::observed(timer, crate::wait::Polled::BusCommand),
        )
        .map(|_| ())
        .map_err(|fault| {
            crate::analog::i2c::bus_fault(
                state.record_mut(),
                WaitSite::RegistrationFinalI2c,
                fault.address,
            )
        })
    })
    .await
}
