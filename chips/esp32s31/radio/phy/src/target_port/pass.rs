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

use super::{
    PhyGrantProtectPort, PhyTargetObserver, TargetCompleter, TargetPhyParamTrackingError, Timer,
};
use crate::{
    executor::wait::PhyShortDelay,
    state::PhyState,
    tracking::parameters::{
        PhyParamTrackingOutcome, PhyParamTrackingPolicy, PhyParamTrackingRfpllTransition,
        PhyParamTrackingTxPowerTransition, PhyParamTrackingWifiI2cTransition,
    },
};
use oer_chips_esp32s31_hal::system::owner::{PhyInitializationAccess, SharedPhyAccess};

/// One pass over `state` under `policy`: what each child committed.
///
/// # Errors
///
/// The first child's failure, its site in the record; the children after
/// it do not run.
pub(crate) async fn pass<D, T, R, G, O>(
    timer: &T,
    registers: &mut R,
    grant: &mut G,
    observer: &mut O,
    state: &mut PhyState,
    policy: PhyParamTrackingPolicy,
) -> Result<PhyParamTrackingOutcome, TargetPhyParamTrackingError>
where
    D: PhyShortDelay,
    T: Timer
        + oer_portable_clock::Clock
        + oer_portable_settle::SettleCounter
        + crate::executor::wait::WaitTally,
    R: SharedPhyAccess + PhyInitializationAccess + crate::executor::step::Registers,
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
    if policy.rfpll_cap_tracking_enabled {
        outcome.rfpll_corrected = TargetCompleter::<D, T>::new(timer)
            .run_param_rfpll(
                PhyParamTrackingRfpllTransition::new(policy, state),
                registers,
                grant,
                observer,
            )
            .await?;
    }
    outcome.wifi_i2c_changed = crate::executor::step::wifi_i2c::run_param_wifi_i2c(
        timer,
        PhyParamTrackingWifiI2cTransition::new(state),
        registers,
    )
    .map_err(super::step::port_error)?;
    let (result, timing, gain) = crate::executor::step::power::run_param_tx_power::<D, _, _>(
        timer,
        PhyParamTrackingTxPowerTransition::new(policy.diagnostics, state),
        registers,
        O::OBSERVE_ENGINE_POLLS,
    )
    .await;
    if O::OBSERVE_ENGINE_POLLS {
        let operation = crate::tracking::observation::Operation::WifiPower;
        observer.engine_completed(operation, timing);
        observer.power_gain_completed(operation, gain);
    }
    outcome.tx_power.wifi = result.map_err(super::step::port_error)?;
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
    Ok(outcome)
}
