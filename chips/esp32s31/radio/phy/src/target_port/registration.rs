//! `register_chipv7_phy`, whole, as one procedure: its levels and the text
//! between them, in the vendor's order (SOURCE: pinned libphy
//! `register_chipv7_phy`, Blobray `function-records`;
//! oer-notes/research/671-registration-path-table-2026-12-13.md, table 1
//! and section 4).
//!
//! The levels, outer to inner:
//! - [`ForceHeld`]: the common PHY control prepared and TX/RX forced;
//!   taken down by the hardware frequency control and the force's release.
//! - [`BbpllCalibration`]: the BBPLL calibration `phy_rf_init` enables;
//!   taken down by its disable.
//! - [`CalibrationClock`]: the calibration clock, on and off.
//!
//! On the way to its end the registration leaves each level as the vendor's
//! parent does: the clock after the baseband, the temperature read, the
//! BBPLL calibration after it, the final read, then the force's level. A
//! failure takes down the levels it is inside of, and none it did not
//! reach.

use core::marker::PhantomData;

use oer_chips_esp32s31_hal::{
    radio::phy::{frequency, i2c, i2c::Host, prelude},
    system::owner::PhyInitializationAccess,
    types::{PhyBbpllCalibration, PhyFrequencyControl},
};

use super::{PhyTargetObserver, PhyTargetPortError, TargetCompleter, Timer};
use crate::{
    analog::pbus::{ForceTxRx, force_txrx},
    channel::ChannelRequest,
    executor::wait::{Kind, PhyShortDelay, delay},
    fault::PhyFault,
    record::WaitSite,
    scope::{Level, within_waiting},
    state::PhyState,
};

/// The samples of a busy I2C master after its reset pulse, each 1 µs
/// apart, before the registration gives up on it.
///
/// SOURCE: pinned libphy `phy_i2c_master_reset`: up to 1 000 polls of the
/// host's busy bit after the pulse.
pub const PHY_REGISTER_I2C_RESET_SAMPLE_LIMIT: u16 = 1_000;

/// The final read's byte: the SDM's update enable, as the analog bus
/// routes it.
///
/// SOURCE: pinned libphy `register_chipv7_phy`: one `phy_i2c_readReg` of
/// it after `phy_bbpll_cal(0)`; nothing reads its value.
const FINAL_BYTE: crate::analog::i2c::Byte =
    routed_byte!(crate::analog::i2c::analog_i2c::sdm::update_enable::UPDATE_ENABLE.address());

/// Why a registration did not complete: the radio's failure, its site in
/// the record where it has one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyRegisterFailure {
    /// The I2C master `host` stayed busy through
    /// [`PHY_REGISTER_I2C_RESET_SAMPLE_LIMIT`] samples after its reset.
    I2cMasterResetTimedOut { host: Host },
    /// `phy_rf_init`'s procedure; the record keeps the fault's site.
    Rf(PhyFault),
    /// The baseband's program.
    Baseband(crate::calibration::baseband::PhyBbInitFailure),
    /// The temperature read; the record keeps
    /// [`WaitSite::RegistrationTemperature`].
    Temperature(PhyFault),
    /// The final read's wait ran out.
    FinalI2cDeadlineExceeded,
}

/// Why a registration did not complete: the radio's failure, or the
/// port's (a refused wait, a HAL invariant).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhyRegisterFailed {
    Radio(PhyRegisterFailure),
    Port(PhyTargetPortError),
}

/// The common PHY control prepared and TX/RX forced: set up by
/// `phy_force_txrx_off_new(1)` after the common control's preparation,
/// taken down by the hardware frequency control (`phy_en_hw_set_freq`) and
/// the force's release (`phy_force_txrx_off_new(0)`).
struct ForceHeld<'r, 't, D, T, R> {
    timer: &'t T,
    registers: &'r mut R,
    delay: PhantomData<D>,
}

impl<D, T, R> Level for ForceHeld<'_, '_, D, T, R>
where
    D: PhyShortDelay,
    T: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally,
    R: PhyInitializationAccess,
{
    type Fault = core::convert::Infallible;

    fn set_up(&mut self) -> Result<(), Self::Fault> {
        frequency::prepare_common_phy_control(self.registers);
        force_txrx::<D, _>(self.timer, self.registers, ForceTxRx::Hold);
        Ok(())
    }

    fn take_down(&mut self) -> Option<Self::Fault> {
        frequency::set_hardware_control(self.registers, PhyFrequencyControl::Hardware);
        force_txrx::<D, _>(self.timer, self.registers, ForceTxRx::Release);
        None
    }
}

/// The BBPLL calibration: enabled by `phy_rf_init`'s second write, in its
/// place in the vendor's order, so the set-up writes nothing; taken down
/// by `phy_bbpll_cal(0)`.
struct BbpllCalibration<'r, R> {
    registers: &'r mut R,
}

impl<R: PhyInitializationAccess> Level for BbpllCalibration<'_, R> {
    type Fault = core::convert::Infallible;

    fn set_up(&mut self) -> Result<(), Self::Fault> {
        Ok(())
    }

    fn take_down(&mut self) -> Option<Self::Fault> {
        i2c::configure_bbpll_calibration(self.registers, PhyBbpllCalibration::Disabled);
        None
    }
}

/// The calibration clock, on at its set-up and off at its take-down.
struct CalibrationClock<'r, R> {
    registers: &'r mut R,
}

impl<R: PhyInitializationAccess> Level for CalibrationClock<'_, R> {
    type Fault = core::convert::Infallible;

    fn set_up(&mut self) -> Result<(), Self::Fault> {
        crate::hardware::set_phy_register_calibration_clock(self.registers, true);
        Ok(())
    }

    fn take_down(&mut self) -> Option<Self::Fault> {
        crate::hardware::set_phy_register_calibration_clock(self.registers, false);
        None
    }
}

/// The prelude inside the force's level: the frequency module's reset, the
/// hardware frequency control off and its 2 µs, each I2C master reset when
/// busy (`phy_i2c_master_reset`). The master that stays busy, if one does.
pub(super) async fn before_calibration<D, T, R>(
    timer: &T,
    registers: &mut R,
) -> Result<Result<(), Host>, PhyTargetPortError>
where
    D: PhyShortDelay,
    T: Timer + oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally,
    R: PhyInitializationAccess,
{
    frequency::reset_module(registers);
    frequency::set_hardware_control(registers, PhyFrequencyControl::Software);
    delay::<D, _>(timer, Kind::Settle, 2).await?;
    for host in [Host::Host0, Host::Host1] {
        if i2c::sample_master_reset_busy(registers, host) {
            i2c::pulse_master_reset(registers, host);
            let mut idle = false;
            for _ in 0..PHY_REGISTER_I2C_RESET_SAMPLE_LIMIT {
                delay::<D, _>(timer, Kind::Settle, 1).await?;
                if !i2c::sample_master_reset_busy(registers, host) {
                    idle = true;
                    break;
                }
            }
            if !idle {
                return Ok(Err(host));
            }
        }
    }
    Ok(Ok(()))
}

/// `register_chipv7_phy`, whole, over `state`, tuning to `channel`. The
/// radio's failure is the inner answer, with its site in the record; the
/// port's the outer.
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
/// - **What it holds off** in the pair's probes: the application's
///   executor (the HIL console and the watchdog's feeding task, every
///   `RTC_WATCHDOG_FEED_PERIOD_MS` = 1 000 ms) and the executor's pend
///   line (P1). Their one written deadline is the RTC watchdog's,
///   `RTC_WATCHDOG_BUDGET_MS` = 9 000 ms: 43 ms is about 4 % of a feeding
///   period and 0.5 % of the budget. Nothing is cut for a deadline that
///   has no need (the owner's decision, tasks/671, 2026-12-13); the points
///   between the vendor's families are listed for step 13 in
///   oer-notes/research/671-yields-2026-12-13.md.
pub(super) async fn registration<D, T, R, O>(
    completer: &TargetCompleter<'_, D, T>,
    registers: &mut R,
    observer: &mut O,
    state: &mut PhyState,
    channel: ChannelRequest,
) -> Result<Result<(), PhyRegisterFailure>, PhyTargetPortError>
where
    D: PhyShortDelay,
    T: Timer + oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally,
    R: oer_chips_esp32s31_hal::system::owner::SensorAccess + PhyInitializationAccess,
    O: PhyTargetObserver,
{
    let timer = completer.timer;
    let held = ForceHeld::<D, T, R> {
        timer,
        registers,
        delay: PhantomData,
    };
    within_waiting(held, async |held: &mut ForceHeld<'_, '_, D, T, R>| {
        if let Err(host) = before_calibration::<D, T, R>(timer, held.registers).await? {
            return Ok(Err(PhyRegisterFailure::I2cMasterResetTimedOut { host }));
        }
        state.begin_full_calibration(crate::PhyConfig::production());
        prelude::configure_fixed_xtal_40mhz(held.registers);
        let calibrated = within_waiting(
            BbpllCalibration {
                registers: &mut *held.registers,
            },
            async |bbpll: &mut BbpllCalibration<'_, R>| {
                let clocked = within_waiting(
                    CalibrationClock {
                        registers: &mut *bbpll.registers,
                    },
                    async |clock: &mut CalibrationClock<'_, R>| {
                        if let Err(fault) =
                            super::rf_init::rf_init(completer, clock.registers, state).await?
                        {
                            return Ok(Err(PhyRegisterFailure::Rf(fault)));
                        }
                        if let Err(failure) = super::baseband::baseband(
                            completer,
                            clock.registers,
                            observer,
                            state,
                            channel,
                        )
                        .await?
                        {
                            return Ok(Err(PhyRegisterFailure::Baseband(failure)));
                        }
                        Ok::<_, PhyTargetPortError>(Ok(()))
                    },
                )
                .await?;
                if clocked.is_err() {
                    return Ok(clocked);
                }
                match crate::analog::temperature::temperature(
                    timer,
                    bbpll.registers,
                    state.record_mut(),
                    WaitSite::RegistrationTemperature,
                ) {
                    Ok(outcome) => state.apply_register_temperature_outcome(outcome),
                    Err(fault) => return Ok(Err(PhyRegisterFailure::Temperature(fault))),
                }
                Ok::<_, PhyTargetPortError>(Ok(()))
            },
        )
        .await?;
        if calibrated.is_err() {
            return Ok(calibrated);
        }
        // The final read's value: nothing reads it, as nothing reads the
        // vendor's. One poll, an observation settle (20 µs at most).
        if oer_chips_esp32s31_hal::peripherals::analog_bus::read_byte(
            oer_chips_esp32s31_hal::radio::phy::registers::analog_master(held.registers),
            FINAL_BYTE,
            crate::executor::wait::poll::observed(timer, crate::executor::wait::Polled::BusCommand),
        )
        .is_err()
        {
            return Ok(Err(PhyRegisterFailure::FinalI2cDeadlineExceeded));
        }
        Ok::<_, PhyTargetPortError>(Ok(()))
    })
    .await
}
