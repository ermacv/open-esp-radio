//! `phy_param_track_tot` as one program: the RFPLL capacitance, the Wi-Fi
//! PHY-I2C band, the Wi-Fi TX power, the calibration tracking and the
//! temperature, in the vendor's order, each child's answer its part of the
//! pass's outcome.
//!
//! SOURCE: libphy `phy_param_track_tot`. Its critical section, entered
//! before the children and left after them, is the guard's domain here:
//! the pass holds the radio's registers and the grant whole, and it writes
//! no hardware of its own, so there is no level to take down and no
//! failure path of its own. A child's failure ends the pass with its error
//! after that child's own take-downs; the children after it do not run.

use super::{PhyGrantProtectPort, PhyTargetObserver, TargetPhyParamTrackingError};
use crate::{
    executor::wait::PhyShortDelay,
    state::PhyState,
    tracking::parameters::{PhyParamTrackingOutcome, PhyParamTrackingPolicy},
};
use oer_chips_esp32s31_hal::system::owner::{PhyInitializationAccess, SharedPhyAccess};

/// The light pass's longest stretch: the RFPLL's correction, the band's
/// two writes, the TX power and the temperature, each at its bound; no
/// calibration branch.
#[cfg(test)]
pub(crate) const PASS_LIGHT_STRETCH: oer_portable_time::Duration =
    oer_portable_time::Duration::from_micros(
        super::tracking::RFPLL_BOUND.as_micros()
            + crate::tracking::i2c::WIFI_I2C_BAND_BOUND.as_micros()
            + super::tracking::TX_POWER_TRACKING_BOUND.as_micros()
            + crate::analog::temperature::TEMPERATURE_BOUND.as_micros(),
    );

/// The pass's longest stretch with the common branch alone.
#[cfg(test)]
pub(crate) const PASS_COMMON_STRETCH: oer_portable_time::Duration =
    oer_portable_time::Duration::from_micros(
        PASS_LIGHT_STRETCH.as_micros() + super::tracking::COMMON_BRANCH_BOUND.as_micros(),
    );

/// The pass's longest stretch with the transmit branch alone.
#[cfg(test)]
pub(crate) const PASS_TRANSMIT_STRETCH: oer_portable_time::Duration =
    oer_portable_time::Duration::from_micros(
        PASS_LIGHT_STRETCH.as_micros() + super::tracking::TRANSMIT_BRANCH_BOUND.as_micros(),
    );

/// The pass's longest stretch, both branches due: the longest of all.
#[cfg(test)]
pub(crate) const PASS_LONGEST_STRETCH: oer_portable_time::Duration =
    oer_portable_time::Duration::from_micros(
        PASS_COMMON_STRETCH.as_micros() + super::tracking::TRANSMIT_BRANCH_BOUND.as_micros(),
    );

/// One pass over `state` under `policy`: what each child committed. Every
/// child is a plain function and no wait leaves through the timer, so the
/// pass is one too: its longest stretch is the whole pass,
/// [`PASS_LONGEST_STRETCH`] of settles and samples at their bounds with
/// both calibration branches due ([`PASS_LIGHT_STRETCH`] with none), held
/// by `journal_tests::tracking`'s stretch tests.
///
/// # Errors
///
/// The first child's failure, its site in the record; the children after
/// it do not run.
pub fn pass<D, T, R, G, O>(
    timer: &T,
    registers: &mut R,
    grant: &mut G,
    observer: &mut O,
    state: &mut PhyState,
    policy: PhyParamTrackingPolicy,
) -> Result<PhyParamTrackingOutcome, TargetPhyParamTrackingError>
where
    D: PhyShortDelay,
    T: oer_portable_clock::Clock
        + oer_portable_settle::SettleCounter
        + crate::executor::wait::WaitTally,
    R: SharedPhyAccess + PhyInitializationAccess,
    G: PhyGrantProtectPort,
    O: PhyTargetObserver,
{
    let mut outcome = PhyParamTrackingOutcome {
        tracking_inhibited: policy.tracking_inhibited,
        rfpll_corrected: false,
        wifi_i2c_changed: false,
        tx_power: crate::tracking::parameters::TxPowerProgress::default(),
        calibration: crate::tracking::parameters::CalibrationProgress::default(),
    };
    if policy.tracking_inhibited {
        return Ok(outcome);
    }
    let mark = |observer: &mut O, at: super::PassMark| {
        observer.pass_mark(at, oer_portable_settle::SettleCounter::sample(timer));
    };
    mark(observer, super::PassMark::Begin);
    if policy.rfpll_cap_tracking_enabled {
        outcome.rfpll_corrected = super::tracking::rfpll::<D, _, _, _>(
            timer,
            registers,
            grant,
            state,
            policy.rfpll_cap_tracking_threshold,
        )?;
    }
    mark(observer, super::PassMark::Rfpll);
    outcome.wifi_i2c_changed = crate::tracking::i2c::track(timer, registers, state)
        .map_err(|fault| TargetPhyParamTrackingError::Step(fault.into()))?;
    mark(observer, super::PassMark::WifiI2c);
    outcome.tx_power.wifi =
        super::tracking::tx_power::<D, _, _, _>(timer, registers, grant, state)?;
    mark(observer, super::PassMark::TxPower);
    if policy.calibration_tracking_enabled {
        outcome.calibration = super::tracking::calibration::<D, _, _, _, _>(
            timer,
            registers,
            grant,
            observer,
            state,
            policy.calibration_tracking_threshold,
        )
        .map_err(|stop| match stop {
            super::tracking::Stop::Failure(failure) => {
                TargetPhyParamTrackingError::Calibration(failure)
            }
            super::tracking::Stop::Port(error) => TargetPhyParamTrackingError::Step(error),
        })?;
    }
    let started = oer_portable_clock::Clock::now(timer).as_micros();
    let temperature = crate::analog::temperature::temperature(
        timer,
        registers,
        state.record_mut(),
        crate::record::WaitSite::TrackingTemperature,
    )
    .map_err(|error| TargetPhyParamTrackingError::Step(error.into()))?;
    state.apply_observed_temperature_outcome(
        temperature,
        Some(started),
        Some(oer_portable_clock::Clock::now(timer).as_micros()),
    );
    observer.temperature_completed(temperature);
    mark(observer, super::PassMark::Temperature);
    Ok(outcome)
}
