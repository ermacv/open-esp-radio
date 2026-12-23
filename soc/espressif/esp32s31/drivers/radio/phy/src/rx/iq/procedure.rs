//! The RX-IQ calibration as plain procedures over the lent registers:
//! the estimator's two reads (`phy_iq_est_enable`, `phy_rxiq_get_mis` and
//! the total power, `phy_iq_est_disable`), `phy_rxiq_cover_mg_mp`,
//! `phy_rfcal_rxiq`, `phy_get_rfcal_rxiq_data`, `phy_set_rx_gain_cal_iq_new`
//! and `phy_rxiq_cal_init`, each whole, each with its declared longest run.
//!
//! The two calibration tones and the root's two set-ups (its status, PBUS in
//! its debug mode with the receive path forced on and the loopback, as
//! one level; the correction mode) are levels run by [`within`]: every
//! one is taken down on every way out, in the reverse of its set-up.

use oer_portable_time_contracts_settle::SettleCounter;
use oer_soc_espressif_esp32s31_hal::{
    system::owner::{SharedPhyAccess, SharedPhyContext},
    types::PhyClockPair,
};

use super::{
    PhyRxIqCoefficientKind, PhyRxIqCoverOutcome, PhyRxIqCoverRequest, PhyRxIqDataOutcome,
    PhyRxIqDataRequest, PhyRxIqGainOutcome, PhyRxIqGainParameters, PhyRxIqInitParameters,
    PhyRxIqMismatchSnapshot, PhyRxIqRfCalibrationOutcome, PhyRxIqRfCalibrationRequest, ROOT_TX_OFF,
    bounded_rxiq_coefficient, convert_rxiq_coefficient, decode_txiq_coefficient,
    loopback_gain_transaction, rxiq_mismatch, tone_pbus_transaction,
};
use crate::{
    fault::PhyFault,
    record::{PhyRecord, Transaction, WaitSite},
    scope::{Level, within},
    tx::iq::{PhyTxIqCoefficientKind, tx_iq_loopback},
    wait::WaitTally,
};

/// The cover's passes. SOURCE: libphy `phy_rxiq_cover_mg_mp`.
const COVER_PASSES: u8 = 2;

/// The mismatch's exponent of the RF calibration. SOURCE: libphy
/// `phy_get_rfcal_rxiq_data`'s call of `phy_rfcal_rxiq`.
const RF_EXPONENT: u8 = 14;

/// The RF calibration's attempts at most. SOURCE: libphy
/// `phy_get_rfcal_rxiq_data`.
const DATA_ATTEMPTS: u8 = 4;

/// The gain search's passes at most. SOURCE: libphy
/// `phy_set_rx_gain_cal_iq_new`.
const GAIN_PASSES: u8 = 2;

/// The gain search's tone selector, both passes. SOURCE: libphy
/// `phy_set_rx_gain_cal_iq_new`.
const SELECTOR: crate::hardware::ToneSelector = crate::hardware::ToneSelector::Calibration;

/// The total power's estimator control. SOURCE: libphy
/// `phy_set_rx_gain_cal_iq_new`.
const POWER_CONTROL: u16 = 0x3ff;

/// The frequency both phases calibrate at: 2 437 MHz, a frequency of the
/// table. SOURCE: libphy `phy_rxiq_cal_init`'s
/// `phy_set_channel_rfpll_freq_new(0x985, …, 0)`, which for a frequency of
/// 2 400 to 2 484 MHz starts the table's switch
/// (`phy_set_chan_freq_sw_start`) and makes no capacitor search
/// (tasks/648 row 5).
const FREQUENCY: crate::analog::rfpll::TableFrequency =
    crate::analog::rfpll::table_frequency!(0x985);

/// The longest one estimate spins: the estimator's two settles and its
/// readiness poll.
#[cfg(test)]
pub(crate) const RX_IQ_ESTIMATE_BOUND: oer_portable_time_values::Duration =
    crate::calibration::estimator::DC_IQ_BOUND;

/// The longest [`rx_iq_cover`] spins: an estimate a pass.
#[cfg(test)]
pub(crate) const RX_IQ_COVER_BOUND: oer_portable_time_values::Duration =
    oer_portable_time_values::Duration::from_micros(
        COVER_PASSES as u64 * RX_IQ_ESTIMATE_BOUND.as_micros(),
    );

/// The longest [`rx_iq_rf_calibration`] spins: its cover.
#[cfg(test)]
pub(crate) const RX_IQ_RF_CALIBRATION_BOUND: oer_portable_time_values::Duration = RX_IQ_COVER_BOUND;

/// The longest [`rx_iq_data`] spins: every attempt's RF calibration.
#[cfg(test)]
pub(crate) const RX_IQ_DATA_BOUND: oer_portable_time_values::Duration =
    oer_portable_time_values::Duration::from_micros(
        DATA_ATTEMPTS as u64 * RX_IQ_RF_CALIBRATION_BOUND.as_micros(),
    );

/// The longest [`rx_iq_gain`] spins: each pass's nine forces, its DC
/// offset and its power estimate; the first's two D-code writes; the
/// data.
#[cfg(test)]
pub(crate) const RX_IQ_GAIN_BOUND: oer_portable_time_values::Duration =
    oer_portable_time_values::Duration::from_micros(
        GAIN_PASSES as u64
            * (9 * crate::analog::pbus::FORCE_TEST_BOUND.as_micros()
                + crate::rx::dc_offset::RX_DCO_BOUND.as_micros()
                + RX_IQ_ESTIMATE_BOUND.as_micros())
            + 2 * crate::analog::i2c::COMMAND_WAITS * crate::wait::poll::OBSERVATION_MICROS
            + RX_IQ_DATA_BOUND.as_micros(),
    );

/// The longest [`rx_iq_init`] spins: the frequency, the capacitance's
/// write, the root's twelve forces, the loopback's two ends, the gain and
/// the work mode's two settles.
#[cfg(test)]
pub(crate) const RX_IQ_INIT_BOUND: oer_portable_time_values::Duration =
    oer_portable_time_values::Duration::from_micros(
        crate::analog::rfpll::SET_FREQUENCY_BOUND.as_micros()
            + crate::analog::i2c::COMMAND_WAITS * crate::wait::poll::OBSERVATION_MICROS
            + (crate::rx::gain_calibration::RX_ON.len() + ROOT_TX_OFF.len()) as u64
                * crate::analog::pbus::FORCE_TEST_BOUND.as_micros()
            + 2 * crate::tx::iq::TX_IQ_LOOPBACK_BOUND.as_micros()
            + RX_IQ_GAIN_BOUND.as_micros()
            + 3,
    );

/// One estimate, whole: the estimator's start with `control`, its
/// readiness poll, `read` when it is ready, then its disable, which runs
/// after a poll that ran out too.
///
/// # Errors
///
/// [`PhyFault`]: the poll never saw ready; the estimator
/// is disabled and the record keeps `site`.
fn rx_iq_estimate<K: SettleCounter + WaitTally + ?Sized, R, T>(
    counter: &K,
    registers: &mut R,
    control: u16,
    read: impl FnOnce(&mut R) -> T,
    record: &mut PhyRecord,
    site: WaitSite,
) -> Result<T, PhyFault>
where
    R: SharedPhyAccess,
{
    use crate::calibration::estimator::{await_ready, disable, enable};
    enable::<K>(counter, registers, control);
    let readiness = await_ready::<K>(counter, registers);
    let value = (readiness.ready == crate::wait::Seen::Ready).then(|| read(registers));
    disable::<K>(counter, registers);
    value.ok_or_else(|| {
        record.exhausted(site, Transaction::EstimatorReady);
        PhyFault
    })
}

/// The total power's estimate, `>> 7` as the vendor keeps it.
///
/// # Errors
///
/// As [`rx_iq_estimate`].
pub(crate) fn rx_iq_total_power<K: SettleCounter + WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    control: u16,
    record: &mut PhyRecord,
    site: WaitSite,
) -> Result<i32, PhyFault> {
    rx_iq_estimate::<K, _, _>(
        counter,
        registers,
        control,
        |registers| {
            oer_soc_espressif_esp32s31_hal::radio::phy::iq_estimator::read_total_power(registers)
                >> 7
        },
        record,
        site,
    )
}

/// The mismatch's estimate (`phy_rxiq_get_mis`) at `exponent`: its gain
/// and phase corrections.
///
/// # Errors
///
/// As [`rx_iq_estimate`].
pub(crate) fn rx_iq_mismatch<K: SettleCounter + WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    control: u16,
    exponent: u8,
    record: &mut PhyRecord,
    site: WaitSite,
) -> Result<[i8; 2], PhyFault> {
    rx_iq_estimate::<K, _, _>(
        counter,
        registers,
        control,
        |registers| {
            let snapshot =
                oer_soc_espressif_esp32s31_hal::radio::phy::iq_estimator::read_rxiq_mismatch(
                    registers,
                );
            rxiq_mismatch(
                exponent,
                PhyRxIqMismatchSnapshot {
                    sum_i: snapshot.sum_i,
                    difference_i: snapshot.difference_i,
                    difference_q: snapshot.difference_q,
                    sum_q: snapshot.sum_q,
                },
            )
        },
        record,
        site,
    )
}

/// The cover's coefficients, bounded and written: the gain, then the
/// phase. The answer is what was written.
fn write_coefficients(registers: &mut impl SharedPhyAccess, gain: i8, phase: i8) -> (i8, i8) {
    let gain = bounded_rxiq_coefficient(gain, PhyRxIqCoefficientKind::Gain);
    let phase = bounded_rxiq_coefficient(phase, PhyRxIqCoefficientKind::Phase);
    crate::hardware::configure_phy_rxiq_coefficient(registers, PhyRxIqCoefficientKind::Gain, gain);
    crate::hardware::configure_phy_rxiq_coefficient(
        registers,
        PhyRxIqCoefficientKind::Phase,
        phase,
    );
    (gain, phase)
}

/// `phy_rxiq_cover_mg_mp`, whole: two passes of the bounded coefficients
/// written and the mismatch measured at the request's exponent, the gain
/// moved by its correction and the phase against its own; the final
/// bounded coefficients written last.
///
/// # Errors
///
/// As [`rx_iq_mismatch`].
pub(crate) fn rx_iq_cover<K: SettleCounter + WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    request: PhyRxIqCoverRequest,
    record: &mut PhyRecord,
    site: WaitSite,
) -> Result<PhyRxIqCoverOutcome, PhyFault> {
    // SOURCE: libphy `phy_rxiq_cover_mg_mp`, `1 << exponent` in 16 bits.
    let control = (1_u32.wrapping_shl(u32::from(request.exponent & 0x1f)) & 0xffff) as u16;
    let mut gain = 0_i8;
    let mut phase = 0_i8;
    for _ in 0..COVER_PASSES {
        (gain, phase) = write_coefficients(registers, gain, phase);
        let [gain_correction, phase_correction] =
            rx_iq_mismatch::<K>(counter, registers, control, request.exponent, record, site)?;
        gain = gain.wrapping_add(gain_correction);
        phase = phase.wrapping_sub(phase_correction);
    }
    let (gain, phase) = write_coefficients(registers, gain, phase);
    Ok(PhyRxIqCoverOutcome { gain, phase })
}

/// The gain search's tone, a level run by [`within`]: libphy
/// `phy_start_tx_tone_step_new(1, …)` its set-up (which clears the TX gain
/// compensation), `phy_stop_tx_tone_new` its take-down (both paths off,
/// the compensation left cleared). SOURCE: libphy
/// `phy_set_rx_gain_cal_iq_new` +0x100 and +0x180. The compensation's next
/// writer is the registration's `ConfigureI2cTxRate`
/// (`phy_i2c_txrate_init`'s `phy_txgain_comp_pacfg_new(1)`), as the
/// vendor's.
struct SearchTone<'a, R> {
    registers: &'a mut R,
    record: &'a mut PhyRecord,
    attenuation: u8,
}

impl<R> SearchTone<'_, R> {
    fn parts(&mut self) -> (&mut R, &mut PhyRecord) {
        (self.registers, self.record)
    }
}

impl<R: SharedPhyAccess> Level for SearchTone<'_, R> {
    type SetUpFault = crate::fault::PhyFault;
    type TakeDownFault = core::convert::Infallible;

    fn set_up(&mut self) -> Result<(), Self::SetUpFault> {
        crate::hardware::start_phy_calibration_tone(self.registers, SELECTOR, self.attenuation);
        Ok(())
    }

    fn take_down(&mut self) -> Result<(), Self::TakeDownFault> {
        crate::hardware::stop_phy_calibration_tone_paths(self.registers);
        Ok(())
    }
}

/// The RF calibration's tone, a level run by [`within`]: ROM
/// `phy_start_tx_tone_step(1, …)` its set-up (the DAC scale's two fields
/// zero, the TX gain compensation cleared), ROM `phy_stop_tx_tone(1)` its
/// take-down (both paths off, the DAC scale's fields 0xff, the
/// compensation left cleared). SOURCE: ROM `phy_rfcal_rxiq` +0x3a and
/// +0x50. The compensation's next writer is the registration's
/// `ConfigureI2cTxRate` (`phy_i2c_txrate_init`'s
/// `phy_txgain_comp_pacfg_new(1)`), as the vendor's.
struct RfTone<'a, R> {
    registers: &'a mut R,
    record: &'a mut PhyRecord,
    selector: crate::hardware::ToneSelector,
    attenuation: u8,
}

impl<R> RfTone<'_, R> {
    fn parts(&mut self) -> (&mut R, &mut PhyRecord) {
        (self.registers, self.record)
    }
}

impl<R: SharedPhyAccess> Level for RfTone<'_, R> {
    type SetUpFault = crate::fault::PhyFault;
    type TakeDownFault = core::convert::Infallible;

    fn set_up(&mut self) -> Result<(), Self::SetUpFault> {
        crate::hardware::configure_phy_power_control_tone(
            self.registers,
            self.selector,
            self.attenuation,
        );
        Ok(())
    }

    fn take_down(&mut self) -> Result<(), Self::TakeDownFault> {
        crate::hardware::stop_phy_power_detector_tone(self.registers);
        Ok(())
    }
}

/// `phy_rfcal_rxiq`, whole: the calibration mode, then the cover inside
/// the tone.
///
/// # Errors
///
/// As [`rx_iq_cover`]; the tone is off first.
pub(crate) fn rx_iq_rf_calibration<K: SettleCounter + WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    request: PhyRxIqRfCalibrationRequest,
    record: &mut PhyRecord,
    site: WaitSite,
) -> Result<PhyRxIqRfCalibrationOutcome, PhyFault> {
    crate::hardware::configure_phy_rxiq_calibration_mode(registers);
    let cover = within(
        RfTone {
            registers,
            record,
            selector: request.selector,
            attenuation: request.attenuation,
        },
        |tone| {
            let (registers, record) = tone.parts();
            rx_iq_cover::<K>(
                counter,
                registers,
                PhyRxIqCoverRequest {
                    exponent: request.exponent,
                },
                record,
                site,
            )
        },
    )?;
    Ok(PhyRxIqRfCalibrationOutcome {
        request,
        coefficient: [cover.gain, cover.phase],
    })
}

/// A data outcome: the bounded coefficients, packed gain over phase.
const fn data_outcome(
    gain: i8,
    phase: i8,
    attempts: u8,
    converged: crate::rx::gain_calibration::Convergence,
) -> PhyRxIqDataOutcome {
    let gain = bounded_rxiq_coefficient(gain, PhyRxIqCoefficientKind::Gain);
    let phase = bounded_rxiq_coefficient(phase, PhyRxIqCoefficientKind::Phase);
    PhyRxIqDataOutcome {
        coefficient: ((gain.cast_unsigned() as u16) << 8) | phase.cast_unsigned() as u16,
        gain,
        phase,
        attempts,
        converged,
    }
}

/// Two coefficients within one of each other.
fn near(previous: i8, current: i8) -> bool {
    i16::from(previous)
        .wrapping_sub(i16::from(current))
        .wrapping_abs()
        < 2
}

/// The rounded mean of two coefficients.
fn mean(first: i8, second: i8) -> i8 {
    // Two bytes and one, halved: a byte again.
    crate::calibration::math::low_i8(
        i32::from(first)
            .wrapping_add(i32::from(second))
            .wrapping_add(1)
            >> 1,
    )
}

/// `phy_get_rfcal_rxiq_data`, whole: up to four RF calibrations at
/// exponent 14; two in a row within one of each other end it with their
/// rounded mean, converged; otherwise the four's rounded mean, not
/// converged.
///
/// # Errors
///
/// As [`rx_iq_rf_calibration`].
pub(crate) fn rx_iq_data<K: SettleCounter + WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    request: PhyRxIqDataRequest,
    record: &mut PhyRecord,
    site: WaitSite,
) -> Result<PhyRxIqDataOutcome, PhyFault> {
    let mut previous = [0_i8; 2];
    let mut sum = [0_i16; 2];
    for attempt in 0..DATA_ATTEMPTS {
        let [gain, phase] = rx_iq_rf_calibration::<K>(
            counter,
            registers,
            PhyRxIqRfCalibrationRequest {
                selector: request.selector,
                attenuation: request.attenuation,
                exponent: RF_EXPONENT,
            },
            record,
            site,
        )?
        .coefficient;
        if attempt != 0 && near(previous[0], gain) && near(previous[1], phase) {
            return Ok(data_outcome(
                mean(gain, previous[0]),
                mean(phase, previous[1]),
                attempt.wrapping_add(1),
                crate::rx::gain_calibration::Convergence::Converged,
            ));
        }
        previous = [gain, phase];
        sum = [
            sum[0].wrapping_add(i16::from(gain)),
            sum[1].wrapping_add(i16::from(phase)),
        ];
    }
    Ok(data_outcome(
        // The ROM's byte stores of the rounded means of four.
        crate::calibration::math::low_i8(i32::from(sum[0].wrapping_add(2) >> 2)),
        crate::calibration::math::low_i8(i32::from(sum[1].wrapping_add(2) >> 2)),
        DATA_ATTEMPTS,
        crate::rx::gain_calibration::Convergence::Limited,
    ))
}

/// The search's power inside the window the data is taken in. SOURCE:
/// libphy `phy_set_rx_gain_cal_iq_new`.
const fn power_in_window(power: i32) -> bool {
    power > 0x0fff && power <= 0x2_0000
}

/// `phy_set_rx_gain_cal_iq_new(0, …)`, whole: the loopback's seven gain
/// forces, channel six's D-codes when both are known, the loopback TX-IQ
/// word written as it is, the RX DC offset; then up to two measurements,
/// each the tone's two forces and the total power inside the tone. A power
/// inside the window takes the data at once; a power above it drops the
/// baseband gain, or once it is zero raises the attenuation by 0x18 up to
/// 0x78; a power below it lowers the attenuation by 0x18. After each
/// measurement outside the window, the second's too, the loopback's gains
/// and the RX DC offset are set again; then the data, at the attenuation
/// so reached.
///
/// # Errors
///
/// [`PhyFault`] of a force (the record keeps [`WaitSite::RxIqGain`]), of
/// a bus byte (the same site), of the DC offset (the record keeps
/// [`WaitSite::RxDcOffset`]) or of an estimate (the record keeps
/// [`WaitSite::RxIqGain`]); the tone is off first.
pub(crate) fn rx_iq_gain<K: SettleCounter + WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    parameters: PhyRxIqGainParameters,
    record: &mut PhyRecord,
) -> Result<PhyRxIqGainOutcome, PhyFault> {
    let site = WaitSite::RxIqGain;
    let mut attenuation = 0x30_u8;
    let mut baseband_gain = 0x20_u8;
    let mut dco_configuration = [0x0100_0100, 0];
    // The set-up, once: the loopback's gains, channel six's D-codes when
    // both are known, the loopback TX-IQ word, the RX DC offset.
    for index in 0..7 {
        crate::analog::pbus::force(
            counter,
            registers,
            loopback_gain_transaction(index, baseband_gain),
            record,
            site,
        )?;
    }
    if parameters.channel_6_dcode.iter().all(|code| *code != 0) {
        crate::tx::iq::write_external_dcodes(
            counter,
            registers,
            parameters.channel_6_dcode,
            record,
            site,
        )?;
    }
    // SOURCE: libphy `phy_set_rx_gain_cal_iq_new` +0xa8
    // `phy_set_lb_txiq_new`: the loopback word decoded and written
    // as it is, no D-code read.
    let [gain, phase] = decode_txiq_coefficient(parameters.loopback_tx_iq);
    crate::hardware::configure_phy_txiq_coefficient(registers, PhyTxIqCoefficientKind::Gain, gain);
    crate::hardware::configure_phy_txiq_coefficient(
        registers,
        PhyTxIqCoefficientKind::Phase,
        phase,
    );
    dco_configuration = crate::rx::dc_offset::rx_dco::<K>(
        counter,
        registers,
        dco_configuration,
        record,
        WaitSite::RxDcOffset,
    )?
    .configuration;
    // Up to two measurements; after each outside the window the gain or
    // the attenuation moves and the loopback's gains and the RX DC offset
    // are set again, the second's too, before the data. SOURCE: libphy
    // `phy_set_rx_gain_cal_iq_new` +0x188..+0x1e0 (the adjustment, then
    // `phy_set_loopback_gain` and `phy_pbus_rx_dco_cal`, then the pass
    // count `s9`).
    for _ in 0..GAIN_PASSES {
        for index in 0..2 {
            crate::analog::pbus::force(
                counter,
                registers,
                tone_pbus_transaction(index),
                record,
                site,
            )?;
        }
        let power = within(
            SearchTone {
                registers: &mut *registers,
                record: &mut *record,
                attenuation,
            },
            |tone| {
                let (registers, record) = tone.parts();
                rx_iq_total_power::<K>(counter, registers, POWER_CONTROL, record, site)
            },
        )?;
        if power_in_window(power) {
            break;
        }
        if power > 0x2_0000 {
            if baseband_gain != 0 {
                baseband_gain = 0;
            } else {
                attenuation = attenuation.saturating_add(0x18).min(0x78);
            }
        } else {
            attenuation = attenuation.saturating_sub(0x18);
        }
        for index in 0..7 {
            crate::analog::pbus::force(
                counter,
                registers,
                loopback_gain_transaction(index, baseband_gain),
                record,
                site,
            )?;
        }
        dco_configuration = crate::rx::dc_offset::rx_dco::<K>(
            counter,
            registers,
            dco_configuration,
            record,
            WaitSite::RxDcOffset,
        )?
        .configuration;
    }
    let data = rx_iq_data::<K>(
        counter,
        registers,
        PhyRxIqDataRequest {
            selector: SELECTOR,
            attenuation,
        },
        record,
        site,
    )?;
    Ok(PhyRxIqGainOutcome {
        coefficient: data.coefficient,
        attenuation,
        baseband_gain,
        dco_configuration,
        rf_attempts: data.attempts,
    })
}

/// The root's receive path and loopback, one level run by [`within`].
/// Its set-up in the vendor's order: the root's status (which forces the
/// RX clock pair on), PBUS in its debug mode, the seven forces that turn
/// the receive path on, the loopback enabled. Its take-down in the
/// vendor's order: the loopback disabled (which turns both clock pairs
/// off), the five forces that turn the transmit path off, PBUS in its work
/// mode; every write runs past a fault, as the vendor's TX-off forces do,
/// and the first fault answers. A set-up that fails in its middle is taken
/// down whole, so every way out ends with the pairs off in the work mode.
struct ReceivePath<'a, K: ?Sized, R> {
    counter: &'a K,
    registers: &'a mut R,
    record: &'a mut PhyRecord,
}

impl<K: ?Sized, R> ReceivePath<'_, K, R> {
    fn parts(&mut self) -> (&mut R, &mut PhyRecord) {
        (self.registers, self.record)
    }
}

impl<K: SettleCounter + WaitTally + ?Sized, R: SharedPhyContext> Level for ReceivePath<'_, K, R> {
    type SetUpFault = crate::fault::PhyFault;
    type TakeDownFault = crate::fault::PhyFault;

    fn set_up(&mut self) -> Result<(), Self::SetUpFault> {
        oer_soc_espressif_esp32s31_hal::radio::phy::baseband::configure_rxiq_root_status(
            self.registers,
        );
        oer_soc_espressif_family_radio_phy::pbus::configure_debug_mode(
            &mut oer_soc_espressif_esp32s31_hal::radio::phy::pbus::port(self.registers),
        );
        for command in crate::rx::gain_calibration::RX_ON {
            crate::analog::pbus::force(
                self.counter,
                self.registers,
                command,
                self.record,
                WaitSite::RxIqInit,
            )?;
        }
        tx_iq_loopback(
            self.counter,
            self.registers,
            PhyClockPair::Enabled,
            self.record,
            WaitSite::RxIqLoopback,
        )
    }

    fn take_down(&mut self) -> Result<(), Self::TakeDownFault> {
        let mut fault = tx_iq_loopback(
            self.counter,
            self.registers,
            PhyClockPair::Disabled,
            self.record,
            WaitSite::RxIqLoopback,
        );
        for command in ROOT_TX_OFF {
            // SOURCE: libphy `phy_rxiq_cal_init` goes on past a force that
            // ran out; every force runs, the first fault is the answer.
            let forced = crate::analog::pbus::force(
                self.counter,
                self.registers,
                command,
                self.record,
                WaitSite::RxIqInit,
            );
            fault = fault.and(forced);
        }
        crate::analog::pbus::work_mode::<K>(self.counter, self.registers);
        fault
    }
}

/// The root's correction mode, a level run by [`within`]: its begin the
/// set-up, its end the take-down; neither fails.
struct Correction<'a, R> {
    registers: &'a mut R,
    record: &'a mut PhyRecord,
}

impl<R> Correction<'_, R> {
    fn parts(&mut self) -> (&mut R, &mut PhyRecord) {
        (self.registers, self.record)
    }
}

impl<R: SharedPhyAccess> Level for Correction<'_, R> {
    type SetUpFault = crate::fault::PhyFault;
    type TakeDownFault = core::convert::Infallible;

    fn set_up(&mut self) -> Result<(), Self::SetUpFault> {
        oer_soc_espressif_esp32s31_hal::radio::phy::baseband::begin_rxiq_root_correction(
            self.registers,
        );
        Ok(())
    }

    fn take_down(&mut self) -> Result<(), Self::TakeDownFault> {
        oer_soc_espressif_esp32s31_hal::radio::phy::baseband::end_rxiq_root_correction(
            self.registers,
        );
        Ok(())
    }
}

/// `phy_rxiq_cal_init(0, …, 0)`, whole: the direct frequency 0x985, the TX
/// capacitance; then its two levels (the receive path with the root's
/// status and the loopback, the correction mode, from the outside in) around
/// the gain search with channel six published; the search's coefficient,
/// converted. The vendor's three other coefficients are zero in every run
/// (zero at the start, converted to zero, written by nothing else), and
/// no reader takes them: the result is the one coefficient.
///
/// # Errors
///
/// [`PhyFault`] of the frequency (the record keeps
/// [`WaitSite::RxIqInitFrequency`]), of the capacitance's byte (the record
/// keeps [`WaitSite::RxIqInit`]), of a level's set-up or of the gain
/// ([`rx_iq_gain`]); every level set up is taken down first.
pub(crate) fn rx_iq_init<K: SettleCounter + WaitTally + ?Sized, R: SharedPhyContext>(
    counter: &K,
    registers: &mut R,
    parameters: &PhyRxIqInitParameters,
    record: &mut PhyRecord,
) -> Result<u16, PhyFault> {
    crate::analog::rfpll::set_table_frequency::<K>(
        counter,
        registers,
        FREQUENCY,
        record,
        WaitSite::RxIqInitFrequency,
    )?;
    let [_, _, capacitance, ..] = parameters.capacitance;
    crate::analog::i2c::write_byte(
        counter,
        registers,
        crate::tx::iq::TX_CAP_BYTE,
        capacitance | 0xc0,
        record,
        WaitSite::RxIqInit,
    )?;
    let receive_path = ReceivePath::<K, R> {
        counter,
        registers,
        record,
    };
    let gain = within(receive_path, |receive_path| {
        let (registers, record) = receive_path.parts();
        within(Correction { registers, record }, |correction| {
            let (registers, record) = correction.parts();
            rx_iq_gain::<K>(
                counter,
                registers,
                PhyRxIqGainParameters {
                    channel_6_dcode: parameters.channel_6_dcode,
                    loopback_tx_iq: parameters.loopback_tx_iq,
                },
                record,
            )
        })
    })?;
    Ok(convert_rxiq_coefficient(gain.coefficient))
}
