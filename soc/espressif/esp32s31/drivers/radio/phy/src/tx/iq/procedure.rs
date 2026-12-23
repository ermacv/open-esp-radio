//! The TX-IQ calibration as plain procedures over the lent registers:
//! `phy_txtone_linear_pwr`, `phy_txiq_get_mis_pwr`, `phy_txiq_cover`,
//! `phy_loopback_mode_en`, `phy_rfcal_txiq` and `phy_txiq_cal_init`, each
//! whole, each with its declared longest run.
//!
//! `phy_rfcal_txiq` runs in levels through [`within`], nested from the
//! outside in: the correction mode, then in the Initial form the first
//! tone path's control word and the TX calibration's environment, in the
//! Loopback form one level that holds the word and runs the debug mode,
//! the loopback and its gain forces in the vendor's order both ways.
//! Every level is taken down on every way out, in the reverse of its
//! set-up.

use oer_portable_time_contracts_settle::SettleCounter;
use oer_soc_espressif_esp32s31_hal::{
    radio::phy::baseband::TxIqToneControlFields,
    system::owner::{SharedPhyAccess, SharedPhyContext},
    types::{PhyClockPair, TxIqMismatchPolarity},
};

use super::{
    PhyTxIqCalibrationOutcome, PhyTxIqCalibrationRequest, PhyTxIqCalibrationVariant,
    PhyTxIqCoefficientKind, PhyTxIqCoverOutcome, PhyTxIqCoverRequest, PhyTxIqInitOutcome,
    PhyTxIqInitParameters, PhyTxIqMisPowerOutcome, PhyTxIqMisPowerRequest, TXIQ_COVER_ITERATIONS,
    loopback_gain_transaction, txiq_coefficient,
};
use crate::{
    analog::i2c::{Byte, RoutedField, analog_i2c},
    fault::PhyFault,
    record::{PhyRecord, WaitSite},
    scope::{Level, within},
    tx::{
        calibration::PhyPowerAttenuationRequest,
        power_detector::sar_signal_reference,
        sar::{ReadyPoll, ToneArm},
    },
    wait::WaitTally,
};

/// The two conversions a linear power's pass averages.
const TWO_SAMPLES: core::num::NonZeroU8 = match core::num::NonZeroU8::new(2) {
    Some(samples) => samples,
    None => panic!("two is not zero"),
};

/// The passes of one linear power.
const LINEAR_POWER_PASSES: u8 = 2;

/// The hold after each polarity's configuration. SOURCE: libphy
/// `phy_txiq_get_mis_pwr`, `ets_delay_us(2)` after each.
const POLARITY_SETTLE_MICROS: u64 = 2;

/// The loopback's seven gain forces (`phy_set_loopback_gain`).
const LOOPBACK_GAIN_FORCES: u8 = 7;

/// The power a calibration's attenuation search aims at. SOURCE: libphy
/// `phy_rfcal_txiq`'s call of `phy_get_power_atten`.
const TARGET_POWER: i16 = 0x40;

/// The tone selector of both phases. SOURCE: libphy `phy_txiq_cal_init`.
const SELECTOR: crate::hardware::ToneSelector = crate::hardware::ToneSelector::Calibration;

/// The second phase's attenuation below the first's. SOURCE: libphy
/// `phy_txiq_cal_init`.
const LOOPBACK_ATTENUATION_STEP: u8 = 0x28;

/// The frequency both phases calibrate at: 2 437 MHz, a frequency of the
/// table. SOURCE: libphy `phy_txiq_cal_init`'s
/// `phy_set_channel_rfpll_freq_new(0x985, …, 0)`, which for a frequency of
/// 2 400 to 2 484 MHz starts the table's switch
/// (`phy_set_chan_freq_sw_start`) and makes no capacitor search
/// (tasks/648 row 5).
const FREQUENCY: crate::analog::rfpll::TableFrequency =
    crate::analog::rfpll::table_frequency!(0x985);

/// The TX capacitance's byte both IQ calibrations write first.
pub(crate) const TX_CAP_BYTE: Byte = routed_byte!(analog_i2c::txrf::tx_capacitor_low::ADDRESS);
const DCODE_0_BYTE: Byte =
    routed_byte!(analog_i2c::rfpll::dcode_0_source_select::EXTERNAL_DCODE_0.address());
const DCODE_1_BYTE: Byte =
    routed_byte!(analog_i2c::rfpll::dcode_1_source_select::EXTERNAL_DCODE_1.address());
const DCODE_SOURCE: RoutedField<analog_i2c::rfpll::dcode_0_source_select::Dcode0SourceSelect> =
    routed_field!(analog_i2c::rfpll::dcode_0_source_select::DCODE_0_SOURCE_SELECT);
const EXTERNAL_DCODE_0: RoutedField =
    routed_field!(analog_i2c::rfpll::dcode_0_source_select::EXTERNAL_DCODE_0);
const EXTERNAL_DCODE_1: RoutedField =
    routed_field!(analog_i2c::rfpll::dcode_1_source_select::EXTERNAL_DCODE_1);
const INTERNAL_DCODE_0: RoutedField =
    routed_field!(analog_i2c::rfpll::internal_dcode_0::INTERNAL_DCODE_0);
const INTERNAL_DCODE_1: RoutedField =
    routed_field!(analog_i2c::rfpll::internal_dcode_1::INTERNAL_DCODE_1);

/// The longest [`tx_iq_linear_power`] spins: its two passes, two tone
/// conversions each.
#[cfg(test)]
pub(crate) const TX_IQ_LINEAR_POWER_BOUND: oer_portable_time_values::Duration =
    oer_portable_time_values::Duration::from_micros(
        LINEAR_POWER_PASSES as u64 * 2 * crate::tx::sar::TONE_CONVERSION_BOUND.as_micros(),
    );

/// The longest [`tx_iq_mis_power`] spins: each polarity's hold and linear
/// power.
#[cfg(test)]
pub(crate) const TX_IQ_MIS_POWER_BOUND: oer_portable_time_values::Duration =
    oer_portable_time_values::Duration::from_micros(
        2 * (POLARITY_SETTLE_MICROS + TX_IQ_LINEAR_POWER_BOUND.as_micros()),
    );

/// The longest [`tx_iq_cover`] spins: its iterations, two mismatch powers
/// each; the coefficients' writes are writes.
#[cfg(test)]
pub(crate) const TX_IQ_COVER_BOUND: oer_portable_time_values::Duration =
    oer_portable_time_values::Duration::from_micros(
        TXIQ_COVER_ITERATIONS as u64 * 2 * TX_IQ_MIS_POWER_BOUND.as_micros(),
    );

/// The longest [`tx_iq_loopback`] waits: its field write's waits.
#[cfg(test)]
pub(crate) const TX_IQ_LOOPBACK_BOUND: oer_portable_time_values::Duration =
    oer_portable_time_values::Duration::from_micros(
        crate::analog::i2c::FIELD_WRITE_WAITS * crate::wait::poll::OBSERVATION_MICROS,
    );

/// The longest [`tx_iq_calibration`] spins, its Loopback form's ends
/// beside its Initial form's: the longer entry (the Initial's with its DCO
/// points forced again), the exit, the loopback's two ends, the
/// attenuation's search and the cover.
#[cfg(test)]
pub(crate) const TX_IQ_CALIBRATION_BOUND: oer_portable_time_values::Duration = {
    let enter = crate::tx::calibration::ENTER_TX_CALIBRATION_BOUND.as_micros()
        + crate::tx::calibration::FORCE_DCO_BOUND.as_micros();
    let gain = LOOPBACK_GAIN_FORCES as u64 * crate::analog::pbus::FORCE_TEST_BOUND.as_micros();
    let entry = if enter > gain { enter } else { gain };
    oer_portable_time_values::Duration::from_micros(
        entry
            + crate::tx::calibration::EXIT_TX_CALIBRATION_BOUND.as_micros()
            + 2 * TX_IQ_LOOPBACK_BOUND.as_micros()
            + crate::tx::calibration::POWER_ATTENUATION_BOUND.as_micros()
            + TX_IQ_COVER_BOUND.as_micros(),
    )
};

/// The longest [`tx_iq_init`] spins: the frequency, three byte writes and
/// three field reads, both phases and the temperature between them.
#[cfg(test)]
pub(crate) const TX_IQ_INIT_BOUND: oer_portable_time_values::Duration =
    oer_portable_time_values::Duration::from_micros(
        crate::analog::rfpll::SET_FREQUENCY_BOUND.as_micros()
            + 6 * crate::analog::i2c::COMMAND_WAITS * crate::wait::poll::OBSERVATION_MICROS
            + 2 * TX_IQ_CALIBRATION_BOUND.as_micros()
            + crate::analog::temperature::TEMPERATURE_BOUND.as_micros(),
    );

/// `phy_txtone_linear_pwr`, whole: two passes of two tone conversions
/// each, their signal against the reference as a ratio `<< 10`, summed
/// with the vendor's 16-bit wrap.
///
/// # Errors
///
/// [`PhyFault`]: a conversion's poll never saw ready; the record
/// keeps `site`.
pub(crate) fn tx_iq_linear_power<K: SettleCounter + WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    reference_codes: [i16; 2],
    arm: ToneArm,
    record: &mut PhyRecord,
    site: WaitSite,
) -> Result<i16, PhyFault> {
    let mut power = 0_i16;
    for _ in 0..LINEAR_POWER_PASSES {
        let sample = crate::tx::sar::tone_sar::<K>(
            counter,
            registers,
            TWO_SAMPLES,
            ReadyPoll::Tone,
            arm,
            record,
            site,
        )?;
        let [signal, reference] = sar_signal_reference(sample, reference_codes);
        // SOURCE: libphy `phy_txtone_linear_pwr`, a zero reference read as
        // one. `None` is that zero reference: the quotient by one is the
        // dividend. The signal `<< 10` lies within 26 bits, so no quotient
        // wraps; the vendor keeps its low 16 bits.
        let dividend = i32::from(signal) << 10;
        let ratio = crate::calibration::math::low_i16(
            dividend
                .checked_div(i32::from(reference))
                .unwrap_or(dividend),
        );
        power = power.wrapping_add(ratio);
    }
    Ok(power)
}

/// `phy_txiq_get_mis_pwr`, whole: for each polarity its configuration, its
/// two microseconds and its linear power.
///
/// # Errors
///
/// [`PhyFault`]: a conversion's poll never saw ready; the record
/// keeps `site`.
pub(crate) fn tx_iq_mis_power<K: SettleCounter + WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    request: PhyTxIqMisPowerRequest,
    record: &mut PhyRecord,
    site: WaitSite,
) -> Result<PhyTxIqMisPowerOutcome, PhyFault> {
    let arm = crate::tx::calibration::TONE_ARM;
    // The head of `phy_txiq_get_mis_pwr`: both writes of the first
    // polarity, then its sample.
    registers.configure_txiq_mismatch_power_first(
        request.polarity,
        request.attenuation,
        request.selector.word(),
    );
    crate::wait::short_settle(counter, crate::wait::SETTLE_TWO_MICROS);
    let first = tx_iq_linear_power::<K>(
        counter,
        registers,
        request.reference_codes,
        arm,
        record,
        site,
    )?;
    // Then bits 27:24 alone for the second, and its sample.
    registers.configure_txiq_mismatch_power_second(request.polarity);
    crate::wait::short_settle(counter, crate::wait::SETTLE_TWO_MICROS);
    let second = tx_iq_linear_power::<K>(
        counter,
        registers,
        request.reference_codes,
        arm,
        record,
        site,
    )?;
    Ok(PhyTxIqMisPowerOutcome {
        power: [first, second],
    })
}

/// The gain's correction from the inverted polarity's mismatch powers.
/// SOURCE: libphy `phy_txiq_cover`, the minimum's zero read as one.
fn gain_delta([first, second]: [i16; 2]) -> i8 {
    // Two 16-bit powers' difference times 0x800 lies within 28 bits.
    let delta = i32::from(second)
        .wrapping_sub(i32::from(first))
        .wrapping_mul(0x800);
    // `None` is a zero minimum, which the vendor reads as one: the quotient
    // by one is the dividend.
    let quotient = delta
        .checked_div(i32::from(first.min(second)))
        .unwrap_or(delta);
    // The ROM's byte store of the rounded quotient.
    crate::calibration::math::low_i8(quotient.wrapping_add(0x10) >> 5)
}

/// The phase's correction from the normal polarity's mismatch powers.
/// SOURCE: libphy `phy_txiq_cover`, the 16-bit sum's zero read as one.
fn phase_delta([first, second]: [i16; 2]) -> i8 {
    // Two 16-bit powers' difference times 0x1000 lies within 29 bits.
    let delta = i32::from(first)
        .wrapping_sub(i32::from(second))
        .wrapping_mul(0x1000);
    // `None` is a zero 16-bit sum, which the vendor reads as one: the
    // quotient by one is the dividend.
    let quotient = delta
        .checked_div(i32::from(first.wrapping_add(second)))
        .unwrap_or(delta);
    // The ROM's byte store of the rounded quotient.
    crate::calibration::math::low_i8(quotient.wrapping_add(8) >> 4)
}

/// `phy_txiq_cover`, whole: seven iterations of the coefficients written,
/// the gain's mismatch power (the inverted polarity, 12 below the
/// request's attenuation) and the phase's (the normal polarity, at it).
/// The first three iterations move the coefficients by each correction;
/// the last four accumulate them and move by their rounded average at the
/// end. The final coefficients, bounded, are written last.
///
/// # Errors
///
/// [`PhyFault`]: a conversion's poll never saw ready; the record
/// keeps `site`.
pub(crate) fn tx_iq_cover<K: SettleCounter + WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    request: PhyTxIqCoverRequest,
    record: &mut PhyRecord,
    site: WaitSite,
) -> Result<PhyTxIqCoverOutcome, PhyFault> {
    let mismatch = |polarity, attenuation| PhyTxIqMisPowerRequest {
        polarity,
        attenuation,
        selector: request.selector,
        reference_codes: request.reference_codes,
    };
    let mut gain = 0_i8;
    let mut phase = 0_i8;
    let mut gain_sum = 0_i8;
    let mut phase_sum = 0_i8;
    for iteration in 0..TXIQ_COVER_ITERATIONS {
        gain = txiq_coefficient(i16::from(gain), PhyTxIqCoefficientKind::Gain);
        crate::hardware::configure_phy_txiq_coefficient(
            registers,
            PhyTxIqCoefficientKind::Gain,
            gain,
        );
        phase = txiq_coefficient(i16::from(phase), PhyTxIqCoefficientKind::Phase);
        crate::hardware::configure_phy_txiq_coefficient(
            registers,
            PhyTxIqCoefficientKind::Phase,
            phase,
        );
        let inverted = tx_iq_mis_power::<K>(
            counter,
            registers,
            mismatch(
                TxIqMismatchPolarity::Inverted,
                request.attenuation.saturating_sub(12),
            ),
            record,
            site,
        )?;
        let gain_correction = gain_delta(inverted.power);
        let normal = tx_iq_mis_power::<K>(
            counter,
            registers,
            mismatch(TxIqMismatchPolarity::Normal, request.attenuation),
            record,
            site,
        )?;
        let phase_correction = phase_delta(normal.power);
        if iteration < 3 {
            gain = gain.wrapping_sub(gain_correction);
            phase = phase.wrapping_sub(phase_correction);
        } else {
            gain_sum = gain_sum.wrapping_add(gain_correction);
            phase_sum = phase_sum.wrapping_add(phase_correction);
        }
    }
    gain = txiq_coefficient(
        i16::from(gain.wrapping_sub(gain_sum.wrapping_add(2) >> 2)),
        PhyTxIqCoefficientKind::Gain,
    );
    phase = txiq_coefficient(
        i16::from(phase.wrapping_sub(phase_sum.wrapping_add(2) >> 2)),
        PhyTxIqCoefficientKind::Phase,
    );
    crate::hardware::configure_phy_txiq_coefficient(registers, PhyTxIqCoefficientKind::Gain, gain);
    crate::hardware::configure_phy_txiq_coefficient(
        registers,
        PhyTxIqCoefficientKind::Phase,
        phase,
    );
    Ok(PhyTxIqCoverOutcome {
        gain,
        phase,
        iterations: TXIQ_COVER_ITERATIONS,
    })
}

/// `phy_loopback_mode_en`, whole: the loopback's enable as `state` names
/// it, then the TX and RX clock pairs in that state. Every write runs; the
/// answer is the field write's.
///
/// # Errors
///
/// [`PhyFault`]: the field write's wait ran out; the record
/// keeps its byte and `site`.
pub(crate) fn tx_iq_loopback<K: SettleCounter + WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    state: PhyClockPair,
    record: &mut PhyRecord,
    site: WaitSite,
) -> Result<(), PhyFault> {
    use analog_i2c::bbtop::tx_iq_loopback_enable::TX_IQ_LOOPBACK_ENABLE as ENABLE;
    let enable = match state {
        PhyClockPair::Enabled => routed!(ENABLE, 1),
        PhyClockPair::Disabled => routed!(ENABLE, 0),
    };
    let written = crate::analog::i2c::write_field(counter, registers, enable, record, site);
    oer_soc_espressif_esp32s31_hal::radio::phy::pbus::configure_tx_clock(registers, state);
    oer_soc_espressif_esp32s31_hal::radio::phy::pbus::configure_rx_clock(registers, state);
    written
}

/// The TX-IQ correction mode, a level run by [`within`]: its begin the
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
        // ROM `phy_rfcal_txiq`'s prefix.
        self.registers.begin_tx_iq_correction();
        Ok(())
    }

    fn take_down(&mut self) -> Result<(), Self::TakeDownFault> {
        // ROM `phy_rfcal_txiq`'s suffix.
        self.registers.end_tx_iq_correction();
        Ok(())
    }
}

/// The first tone path's control word as a calibration read it, written
/// back whole at the calibration's end; both forms' levels hold it.
///
/// DEBT ("Set up, take down": a value kept from before a set-up for its
/// take-down). The vendor reads the word after its environment's entry and
/// stores it back after the exit; here the read comes first, where the
/// level that holds it is made. What removes the read: the table of the
/// word's readers after the write-back, and a stand read of the word in
/// the calibration area, which together name the known value the
/// take-down writes.
#[derive(Clone, Copy)]
struct ToneWord(TxIqToneControlFields);

impl ToneWord {
    /// One read of the whole word, no write.
    fn read(registers: &impl SharedPhyAccess) -> Self {
        Self(
            oer_soc_espressif_esp32s31_hal::radio::phy::baseband::read_txiq_tone_control(registers),
        )
    }

    /// One write of the whole word as it was read.
    fn write_back(self, registers: &mut impl SharedPhyAccess) {
        oer_soc_espressif_esp32s31_hal::radio::phy::baseband::write_back_txiq_tone_control(
            registers, self.0,
        );
    }
}

/// The Initial form's tone word, a level run by [`within`]: made by the
/// word's read, which it holds; its set-up writes nothing; its take-down
/// writes the word back.
struct ToneWordLevel<'a, R> {
    registers: &'a mut R,
    record: &'a mut PhyRecord,
    word: ToneWord,
}

impl<'a, R: SharedPhyAccess> ToneWordLevel<'a, R> {
    fn read(registers: &'a mut R, record: &'a mut PhyRecord) -> Self {
        let word = ToneWord::read(registers);
        Self {
            registers,
            record,
            word,
        }
    }

    fn parts(&mut self) -> (&mut R, &mut PhyRecord) {
        (self.registers, self.record)
    }
}

impl<R: SharedPhyAccess> Level for ToneWordLevel<'_, R> {
    type SetUpFault = crate::fault::PhyFault;
    type TakeDownFault = core::convert::Infallible;

    fn set_up(&mut self) -> Result<(), Self::SetUpFault> {
        Ok(())
    }

    fn take_down(&mut self) -> Result<(), Self::TakeDownFault> {
        self.word.write_back(self.registers);
        Ok(())
    }
}

/// The Loopback form's environment, one level run by [`within`], made by
/// the tone word's read, which it holds. Its set-up is the vendor's in
/// order: PBUS in its debug mode, `phy_loopback_mode_en(1)`, the
/// loopback's seven gain forces (`phy_set_loopback_gain`). Its take-down
/// is the vendor's in order too: the TX calibration's exit
/// (`phy_txcal_work_mode`) whole, the tone word written back,
/// `phy_loopback_mode_en(0)`; every write runs and the first fault
/// answers. A set-up that fails in its middle is taken down whole, so
/// every way out ends in the work mode with the loopback off.
struct LoopbackForm<'a, K: ?Sized, R> {
    counter: &'a K,
    registers: &'a mut R,
    record: &'a mut PhyRecord,
    word: ToneWord,
}

impl<'a, K: ?Sized, R: SharedPhyAccess> LoopbackForm<'a, K, R> {
    fn read(counter: &'a K, registers: &'a mut R, record: &'a mut PhyRecord) -> Self {
        let word = ToneWord::read(registers);
        Self {
            counter,
            registers,
            record,
            word,
        }
    }

    fn parts(&mut self) -> (&mut R, &mut PhyRecord) {
        (self.registers, self.record)
    }
}

impl<K: SettleCounter + WaitTally + ?Sized, R: SharedPhyContext> Level for LoopbackForm<'_, K, R> {
    type SetUpFault = crate::fault::PhyFault;
    type TakeDownFault = crate::fault::PhyFault;

    fn set_up(&mut self) -> Result<(), Self::SetUpFault> {
        oer_soc_espressif_family_radio_phy::pbus::configure_debug_mode(
            &mut oer_soc_espressif_esp32s31_hal::radio::phy::pbus::port(self.registers),
        );
        tx_iq_loopback(
            self.counter,
            self.registers,
            PhyClockPair::Enabled,
            self.record,
            WaitSite::TxIqField,
        )?;
        for index in 0..LOOPBACK_GAIN_FORCES {
            crate::analog::pbus::force(
                self.counter,
                self.registers,
                loopback_gain_transaction(index),
                self.record,
                WaitSite::TxIq,
            )?;
        }
        Ok(())
    }

    fn take_down(&mut self) -> Result<(), Self::TakeDownFault> {
        let exit = crate::tx::calibration::exit_tx_calibration::<K>(
            self.counter,
            self.registers,
            self.record,
            WaitSite::TxIqEnvironment,
        );
        self.word.write_back(self.registers);
        let loopback = tx_iq_loopback(
            self.counter,
            self.registers,
            PhyClockPair::Disabled,
            self.record,
            WaitSite::TxIqField,
        );
        exit.and(loopback)
    }
}

/// What a calibration measured in its environment: the attenuation's
/// search, then the cover at the attenuation found.
fn measure<K: SettleCounter + WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    request: PhyTxIqCalibrationRequest,
    record: &mut PhyRecord,
) -> Result<PhyTxIqCalibrationOutcome, PhyFault> {
    let attenuation = crate::tx::calibration::power_attenuation::<K>(
        counter,
        registers,
        PhyPowerAttenuationRequest {
            tone_selector: request.selector,
            initial_attenuation: request.attenuation,
            target_power: TARGET_POWER,
            reference_codes: request.reference_codes,
        },
        record,
        WaitSite::TxIq,
    )?
    .attenuation;
    let cover = tx_iq_cover::<K>(
        counter,
        registers,
        PhyTxIqCoverRequest {
            attenuation,
            selector: request.selector,
            reference_codes: request.reference_codes,
        },
        record,
        WaitSite::TxIq,
    )?;
    let gain = txiq_coefficient(i16::from(cover.gain), PhyTxIqCoefficientKind::Gain);
    let phase = txiq_coefficient(i16::from(cover.phase), PhyTxIqCoefficientKind::Phase);
    Ok(PhyTxIqCalibrationOutcome {
        coefficient: super::txiq_word(gain, phase),
        gain,
        phase,
        attenuation,
    })
}

/// The environment of the request's form around [`measure`]: in the
/// Initial form the tone word's level and, inside it, the TX
/// calibration's; in the Loopback form its one level.
fn in_environment<K: SettleCounter + WaitTally + ?Sized, R: SharedPhyContext>(
    counter: &K,
    registers: &mut R,
    request: PhyTxIqCalibrationRequest,
    record: &mut PhyRecord,
) -> Result<PhyTxIqCalibrationOutcome, PhyFault> {
    match request.variant {
        PhyTxIqCalibrationVariant::Initial => {
            within(ToneWordLevel::read(registers, record), |tone| {
                let (registers, record) = tone.parts();
                within(
                    crate::tx::calibration::TxCalibration::<K, _>::new(
                        counter,
                        registers,
                        record,
                        request.environment,
                        WaitSite::TxIqEnvironment,
                    ),
                    |environment| {
                        let (registers, record) = environment.parts();
                        // SOURCE: libphy `phy_rfcal_txiq` calls
                        // `phy_pbus_set_dco` after `phy_txcal_debuge_mode_`
                        // in its Initial form (the vendor run's call marks).
                        // REDUNDANT: the four DCO force tests, made again
                        // with the codes the environment's entry forced
                        // last (`fe+0x884` = ffcb/ffc9, ffcf/ffcd,
                        // 1414b/14149, 13f4f/13f4d twice in a row;
                        // oer-notes/research/671-five-blocks-read-2026-12-13.md,
                        // E). On two boards the TX IQ comes out alike
                        // without them: 100 registrations of each form a
                        // board, in turns within one boot; the criterion,
                        // set before the run, was the loopback
                        // coefficient's lower field moving by less than
                        // 0.2 code, and it moved by +0.09 (s31-b) and
                        // -0.13 (s31-a), of standard errors 0.07 and 0.09
                        // (branch measure/714-caps-and-mark-17, radio-pair
                        // runs 1797941548801789338 and
                        // 1797941623370274047, 2026-12-22;
                        // oer-notes/research/714-session-2026-12-22.md, 3).
                        // Not known: an effect under that figure, other
                        // boards and temperatures (24 to 29 degrees here),
                        // and whether chance alone gave three of s31-a's
                        // registrations without the tests a coefficient
                        // whose upper field no other registration gave; so
                        // the tests stay.
                        crate::tx::calibration::force_dco(
                            counter,
                            registers,
                            request.environment,
                            record,
                            WaitSite::TxIq,
                        )?;
                        measure::<K>(counter, registers, request, record)
                    },
                )
            })
        }
        PhyTxIqCalibrationVariant::Loopback => within(
            LoopbackForm::<K, _>::read(counter, registers, record),
            |environment| {
                let (registers, record) = environment.parts();
                measure::<K>(counter, registers, request, record)
            },
        ),
    }
}

/// `phy_rfcal_txiq`, whole, in its levels (the module's head): the
/// correction mode; the tone word and the environment of the request's
/// form; inside them the attenuation's search at target 0x40 and the
/// cover. The outcome is the bounded coefficients, packed.
///
/// # Errors
///
/// - [`PhyFault`]: a force test of the environment ran out; the
///   record keeps its command and its site
///   ([`WaitSite::TxIqEnvironment`], or [`WaitSite::TxIq`] for
///   the loopback's gain).
/// - [`PhyFault`]: the loopback's field write ran out; the
///   record keeps its byte and [`WaitSite::TxIqField`].
/// - [`PhyFault`]: a conversion's poll never saw ready; the
///   record keeps [`WaitSite::TxIq`].
///
/// Every level set up is taken down first.
pub(crate) fn tx_iq_calibration<K: SettleCounter + WaitTally + ?Sized, R: SharedPhyContext>(
    counter: &K,
    registers: &mut R,
    request: PhyTxIqCalibrationRequest,
    record: &mut PhyRecord,
) -> Result<PhyTxIqCalibrationOutcome, PhyFault> {
    within(Correction { registers, record }, |correction| {
        let (registers, record) = correction.parts();
        in_environment::<K, R>(counter, registers, request, record)
    })
}

/// The two D-codes the RFPLL holds now: the codes of the source its
/// select names.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Dcodes {
    /// The codes of the selected source, six bits each.
    pub(crate) codes: [u8; 2],
}

/// The D-codes' three field reads of `phy_txiq_cal_init`: the source's select, then the selected source's
/// two codes.
///
/// # Errors
///
/// [`PhyFault`]: a read's wait ran out; the record keeps its
/// byte and `site`.
pub(crate) fn read_dcodes<K: SettleCounter + WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    record: &mut PhyRecord,
    site: WaitSite,
) -> Result<Dcodes, PhyFault> {
    use crate::analog::i2c::read_field;
    let (first, second) = if read_field(counter, registers, DCODE_SOURCE, record, site)?
        == analog_i2c::rfpll::dcode_0_source_select::Dcode0SourceSelect::External
            .code()
            .get()
    {
        (EXTERNAL_DCODE_0, EXTERNAL_DCODE_1)
    } else {
        (INTERNAL_DCODE_0, INTERNAL_DCODE_1)
    };
    let codes = [
        read_field(counter, registers, first, record, site)?,
        read_field(counter, registers, second, record, site)?,
    ];
    Ok(Dcodes { codes })
}

/// The external D-codes' two byte writes, each its code with the external
/// select bit: `phy_txiq_cal_init`'s and `phy_set_rx_gain_cal_iq_new`'s, when
/// both of channel six's codes are known.
///
/// # Errors
///
/// [`PhyFault`]: a write's wait ran out; the record keeps its
/// byte and `site`.
pub(crate) fn write_external_dcodes<K: SettleCounter + WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    [first, second]: [u8; 2],
    record: &mut PhyRecord,
    site: WaitSite,
) -> Result<(), PhyFault> {
    use crate::analog::i2c::write_byte;
    use analog_i2c::rfpll::{dcode_0_source_select as dcode_0, dcode_1_source_select as dcode_1};
    write_byte(
        counter,
        registers,
        DCODE_0_BYTE,
        dcode_0::DCODE_0_SOURCE_SELECT
            .place(dcode_0::Dcode0SourceSelect::External.code())
            .apply(dcode_0::EXTERNAL_DCODE_0.insert_truncated(0, first)),
        record,
        site,
    )?;
    write_byte(
        counter,
        registers,
        DCODE_1_BYTE,
        dcode_1::DCODE_1_SOURCE_SELECT
            .place(dcode_1::Dcode1SourceSelect::External.code())
            .apply(dcode_1::EXTERNAL_DCODE_1.insert_truncated(0, second)),
        record,
        site,
    )
}

/// `phy_txiq_cal_init`, whole: nothing when the parameters say the PHY is
/// already calibrated; otherwise the direct frequency 0x985, the TX
/// capacitance, channel six's D-codes when both are known, the D-codes'
/// source and both codes read back, the Initial phase at the initial
/// attenuation bounded to 0..=0x78, the temperature, and the Loopback
/// phase 0x28 below.
///
/// # Errors
///
/// [`PhyFault`] of the frequency (the record keeps
/// [`WaitSite::TxIqInitFrequency`]), of a bus byte (the record keeps
/// [`WaitSite::TxIqField`]), of a phase ([`tx_iq_calibration`]) or of the
/// temperature (the record keeps [`WaitSite::TxIqTemperature`]).
pub(crate) fn tx_iq_init<
    'a,
    K: SettleCounter + WaitTally + ?Sized,
    R: oer_soc_espressif_esp32s31_hal::system::owner::SensorAccess + SharedPhyContext,
>(
    counter: &K,
    registers: &mut R,
    parameters: &PhyTxIqInitParameters,
    place: &'a mut PhyTxIqInitOutcome,
    record: &mut PhyRecord,
) -> Result<super::TxIqWritten<'a>, PhyFault> {
    use crate::analog::i2c::write_byte;
    let site = WaitSite::TxIqField;
    let attenuation =
        crate::calibration::math::saturate_u8(i32::from(parameters.initial_attenuation), 0x78, 0);
    crate::analog::rfpll::set_table_frequency::<K>(
        counter,
        registers,
        FREQUENCY,
        record,
        WaitSite::TxIqInitFrequency,
    )?;
    let [_, _, capacitance, ..] = parameters.capacitance;
    write_byte(
        counter,
        registers,
        TX_CAP_BYTE,
        capacitance | 0xc0,
        record,
        site,
    )?;
    if parameters.channel_6_dcode.iter().all(|code| *code != 0) {
        write_external_dcodes(counter, registers, parameters.channel_6_dcode, record, site)?;
    }
    let Dcodes {
        codes: external_dcode,
    } = read_dcodes(counter, registers, record, site)?;
    let phase = |variant, attenuation| PhyTxIqCalibrationRequest {
        variant,
        environment: parameters.environment,
        attenuation,
        selector: SELECTOR,
        reference_codes: parameters.reference_codes,
    };
    let initial = tx_iq_calibration::<K, R>(
        counter,
        registers,
        phase(PhyTxIqCalibrationVariant::Initial, attenuation),
        record,
    )?;
    let temperature = crate::analog::temperature::temperature(
        counter,
        registers,
        record,
        WaitSite::TxIqTemperature,
    )?;
    let loopback = tx_iq_calibration::<K, R>(
        counter,
        registers,
        phase(
            PhyTxIqCalibrationVariant::Loopback,
            attenuation.saturating_sub(LOOPBACK_ATTENUATION_STEP),
        ),
        record,
    )?;
    *place = PhyTxIqInitOutcome {
        coefficient: [initial.coefficient, loopback.coefficient],
        external_dcode,
        temperature,
    };
    Ok(super::TxIqWritten::written(place))
}

// A settle the procedures spin lies within the spun limit.
const _: () = if (crate::wait::SPUN_SETTLE_MICROS as u64) < POLARITY_SETTLE_MICROS {
    panic!("the spun limit holds the polarity's two-microsecond settle");
};

#[cfg(test)]
mod tests {
    use super::{gain_delta, phase_delta};

    /// `phy_txiq_cover`'s corrections from a mismatch power's pair: the
    /// gain's `((b - a) * 0x800 / min + 0x10) >> 5` and the phase's
    /// `((a - b) * 0x1000 / (a + b) + 8) >> 4`, each divisor's zero one, the
    /// shifts arithmetic and the result's low byte kept.
    #[test]
    fn the_corrections_are_the_vendor_s_rounded_ratios() {
        for (pair, gain, phase) in [
            ([256, 288], 8, -15),
            ([288, 256], -8, 15),
            ([256, 256], 0, 0),
            // A zero minimum is one: (2048 + 16) >> 5 = 64; the phase's
            // (-4096 + 8) >> 4 = -256 keeps its low byte, 0.
            ([0, 1], 64, 0),
            // A zero sum is one: (8192 + 8) >> 4 = 512, its low byte 0; the
            // gain's (4096 + 16) >> 5 = 128 is -128 in its byte.
            ([1, -1], -128, 0),
            // The gain's rounding point: 15 + 0x10 is below 32, 16 + 0x10
            // is 32.
            ([2048, 2063], 0, -1),
            ([2048, 2064], 1, -1),
            // The phase's: 7 + 8 is below 16, 8 + 8 is 16.
            ([4103, 4089], 0, 0),
            ([4104, 4088], 0, 1),
            // The phase's sum is taken in 16 bits, as the vendor's: 36 000
            // wraps to -29 536, so 4000 * 0x1000 / -29 536 = -554 and
            // (-554 + 8) >> 4 = -35 (in 32 bits it would be 28). The gain's
            // (-4000 * 0x800 / 16 000 + 16) >> 5 = -16.
            ([20000, 16000], -16, -35),
        ] {
            assert_eq!(
                (gain_delta(pair), phase_delta(pair)),
                (gain, phase),
                "{pair:?}"
            );
        }
    }
}
