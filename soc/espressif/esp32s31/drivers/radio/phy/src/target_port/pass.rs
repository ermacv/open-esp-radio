//! `phy_param_track_tot` as one program: the RFPLL capacitance, the Wi-Fi
//! PHY-I2C band, the Wi-Fi TX power and the calibration tracking, in the
//! vendor's order, each run as the pass's decision names it, each child's
//! answer its part of the pass's outcome. The vendor's last child, the
//! temperature, is the measurement the decision was made on, made before
//! the pass (`crate::measure_temperature`; the owner's word, 2026-12-14).
//!
//! SOURCE: libphy `phy_param_track_tot`. Its critical section, entered
//! before the children and left after them, is the guard's domain here:
//! the pass holds the radio's registers and the grant whole, and it writes
//! no hardware of its own, so there is no level to take down and no
//! failure path of its own. A child's failure ends the pass with its error
//! after that child's own take-downs; the children after it do not run.

use super::{PhyGrantProtectPort, PhyObserver};
use crate::registers::access::{SharedPhyAccess, SharedPhyContext, WifiBusAccess};
use crate::{
    state::PhyState,
    tracking::{decision::Decided, parameters::PhyParamTrackingOutcome},
};

/// The pass's measurement: the sensor read once, the value written
/// into `state` (the temperature the children read), given as the [`Measured`] the decision
/// is made on. The vendor's last child of `phy_param_track_tot`, here before
/// the pass.
///
/// # Errors
///
/// The reading's: its wait ran out, its site in the record.
pub fn measure<T, R, O>(
    timer: &T,
    registers: &mut R,
    state: &mut PhyState,
    observer: &mut O,
) -> Result<crate::tracking::decision::Measured, super::PhyFault>
where
    T: oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally,
    R: crate::registers::SensorAccess + SharedPhyAccess,
    O: PhyObserver,
{
    let temperature = crate::analog::temperature::temperature(
        timer,
        registers,
        state.record_mut(),
        crate::record::WaitSite::TrackingTemperature,
    )?;
    state.apply_temperature_outcome(temperature);
    observer.temperature_completed(temperature);
    Ok(crate::tracking::decision::Measured::new(
        temperature.temperature,
    ))
}

/// One pass over `state` as `decided` names it: what each child committed. Every
/// child is a plain function and no wait leaves through the timer, so the
/// pass is one too, and its longest stretch is the whole pass.
///
/// - **With a calibration branch due**, 8.1 ms on a quiet channel, the most
///   measured (HW_S31_PHY_STRETCHES_20261230). Under a source that goes on where it
///   calibrates the receiver's gain alone took up to 26.4 ms (HW_S31_BUSY_BEFORE_THE_GAIN_20261229). One poll
///   at its bound comes on top, the longest a pass has: the estimator's 10 000 holds of 1 µs
///   ([`crate::calibration::estimator`]). A poll of a pass that runs out ends
///   it, so no second one follows. So 45 ms at the most: the three together, worked out and not
///   seen, the other branches taken as long as on a quiet channel.
/// - **With none**, 563 µs, the most measured with the RFPLL's and the power's branches,
///   and 5 µs without them (the same record). It has no poll but the analog bus's and the
///   PBUS's observations of 20 µs each, and one of those that runs out ends it.
///
/// It holds off the tasks of its caller's level and of those below.
///
/// **What it costs a station's stream**: the radio is deaf meanwhile, and nobody tells the access point. With a calibration each
/// 97 ms none of 67 926 datagrams at 20 Mbit/s was lost and none waited longer than 33 ms; at all that the link carries a tenth
/// less came. A calibration is due where the temperature is 30 degrees from the last one's, so it is not made an absence.
/// SOURCE(esp32s31): `HW_S31_A_STREAM_BESIDE_CALIBRATIONS_20261231`.
///
/// # Errors
///
/// The first child's failure, its site in the record; the children after
/// it do not run.
pub fn pass<T, R, G, O>(
    timer: &T,
    registers: &mut R,
    grant: &mut G,
    observer: &mut O,
    state: &mut PhyState,
    channel: crate::channel::ChannelRequest,
    decided: Decided,
) -> Result<PhyParamTrackingOutcome, crate::fault::PhyFault>
where
    T: oer_portable_time_contracts_clock::Clock
        + oer_portable_time_contracts_settle::SettleCounter
        + crate::wait::WaitTally,
    R: crate::registers::SensorAccess + SharedPhyAccess + SharedPhyContext + WifiBusAccess,
    G: PhyGrantProtectPort,
    O: PhyObserver,
{
    let decision = decided.decision();
    let rfpll_corrected =
        super::tracking::rfpll::<_, _, _>(timer, registers, grant, state, channel, decision.rfpll)?;
    let wifi_i2c_changed = crate::tracking::i2c::track(timer, registers, state)?;
    let wifi = super::tracking::tx_power::<_, _, _>(
        timer,
        registers,
        grant,
        state,
        channel,
        decision.tx_power,
    );
    let calibration = super::tracking::calibration::<_, _, _, _>(
        timer,
        registers,
        grant,
        observer,
        state,
        channel,
        decided.calibration(),
    )?;
    Ok(PhyParamTrackingOutcome {
        rfpll_corrected,
        wifi_i2c_changed,
        tx_power: crate::tracking::parameters::TxPowerProgress { wifi },
        calibration,
    })
}
