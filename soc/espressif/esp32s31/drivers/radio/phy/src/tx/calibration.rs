//! Shared heap-free primitives for ESP32-S31 TX calibration.
//!
//! The first recovered child is complete rev0 ROM `phy_get_power_atten`,
//! size 278 bytes. Its six-iteration search used a blocking two-microsecond
//! delay and a synchronous SAR callback. Rust exposes both as one externally
//! completed operation per transition step.

use crate::analog::pbus::{PbusPath, PbusPoint, Selector};
use crate::{
    analog::{
        i2c::analog_i2c,
        pbus::ForceTest,
        rfpll::{TableFrequency, table_frequency},
    },
    calibration::estimator::phy_linear_to_db,
    fault::PhyFault,
    tx::power_detector::sar_signal_reference,
};
use oer_portable_values_bounded::Index;
use oer_soc_espressif_esp32s31_hal::types::PhyClockPair;

pub const PHY_POWER_ATTENUATION_MAX_ITERATIONS: u8 = 6;

/// The power detector's offset, added to every TX power reading.
///
/// SOURCE: pinned libphy `phy_init.o`, the initial `.data` of
/// `phy_param[14..15]` (u16) = 360, read by `phy_tx_pwctrl_init_cal_new`
/// (+0xba, passed to ROM `phy_rfcal_pwrctrl`) and `phy_tx_cap_init`; no
/// libphy store writes it, and the 22 vendor calibration blobs of tasks/601
/// hold 360 (oer-notes/research/620-step2-2026-12-07.md, section 1).
pub(crate) const POWER_OFFSET: i16 = 360;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyTxCalibrationParameters {
    pub dco: [u16; 4],
}

/// The forced value of the second transmit DCO point: the transmit path
/// above 0x1c0.
const TX_PATH_FORCE: u16 = crate::analog::pbus::TX_PATH as u16 + 0x1c0;

const fn tx_debug_pbus(index: u8, parameters: PhyTxCalibrationParameters) -> ForceTest {
    match index {
        0 => ForceTest::new(PbusPoint::new(Selector::Rfrx, PbusPath::First), 0x80),
        1 => ForceTest::new(PbusPoint::new(Selector::Rfrx, PbusPath::Second), 0),
        2 => ForceTest::new(PbusPoint::new(Selector::RftxA, PbusPath::Second), 0),
        3 => ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::First), 0x7c),
        4 => ForceTest::new(PbusPoint::new(Selector::DcoA, PbusPath::First), 0x100),
        5 => ForceTest::new(PbusPoint::new(Selector::DcoB, PbusPath::First), 0x100),
        6 => ForceTest::new(PbusPoint::new(Selector::DcoA, PbusPath::Second), 0x100),
        7 => ForceTest::new(PbusPoint::new(Selector::DcoB, PbusPath::Second), 0x100),
        8 => ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::Second), 0),
        9 => ForceTest::new(PbusPoint::new(Selector::RftxA, PbusPath::First), 0x0b),
        10 => ForceTest::new(
            PbusPoint::new(Selector::RftxB, PbusPath::First),
            TX_PATH_FORCE,
        ),
        11 => ForceTest::new(
            PbusPoint::new(Selector::DcoA, PbusPath::First),
            parameters.dco[0],
        ),
        12 => ForceTest::new(
            PbusPoint::new(Selector::DcoB, PbusPath::First),
            parameters.dco[1],
        ),
        13 => ForceTest::new(
            PbusPoint::new(Selector::DcoA, PbusPath::Second),
            parameters.dco[2],
        ),
        _ => ForceTest::new(
            PbusPoint::new(Selector::DcoB, PbusPath::Second),
            parameters.dco[3],
        ),
    }
}

const fn tx_work_pbus(index: u8) -> ForceTest {
    match index {
        0 => ForceTest::new(PbusPoint::new(Selector::RftxA, PbusPath::First), 0),
        1 => ForceTest::new(PbusPoint::new(Selector::RftxA, PbusPath::Second), 1),
        2 => ForceTest::new(PbusPoint::new(Selector::RftxB, PbusPath::First), 0),
        3 => ForceTest::new(PbusPoint::new(Selector::Rfrx, PbusPath::First), 0x40),
        4 => ForceTest::new(
            PbusPoint::new(Selector::Rfrx, PbusPath::Second),
            crate::analog::pbus::RX_PATH as u16,
        ),
        5 => ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::First), 0x189),
        _ => ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::Second), 0),
    }
}

pub fn phy_tx_power_db(sample: u16, reference_codes: [i16; 2]) -> i16 {
    let signal = sar_signal_reference(sample, reference_codes);
    // The ROM's halfword store of the difference.
    crate::calibration::math::low_i16(
        phy_linear_to_db(i32::from(signal[0]), 3)
            .wrapping_add(i32::from(POWER_OFFSET))
            .wrapping_sub(phy_linear_to_db(i32::from(signal[1]), 3)),
    )
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyPowerAttenuationRequest {
    pub tone_selector: crate::hardware::ToneSelector,
    pub initial_attenuation: u8,
    pub target_power: i16,
    pub reference_codes: [i16; 2],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyPowerAttenuationOutcome {
    pub attenuation: u8,
    pub iterations: u8,
}

/// The channels `phy_tx_cap_init` visits, each a table frequency.
const TX_CAP_CHANNELS: [TableFrequency; 3] = [
    table_frequency!(1),
    table_frequency!(6),
    table_frequency!(11),
];

/// The capacitances of all channels, in channel order.
const fn flat_capacitance(capacitance: [[u8; 2]; TX_CAP_CHANNELS.len()]) -> [u8; 6] {
    let [[a, b], [c, d], [e, f]] = capacitance;
    [a, b, c, d, e, f]
}

type TxCapBank = Index<2>;
type TxCapChannel = Index<{ TX_CAP_CHANNELS.len() }>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyTxCapSearchRequest {
    pub tone_selector: crate::hardware::ToneSelector,
    pub attenuation: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyTxCapSearchOutcome {
    pub capacitance: [u8; 2],
}

const fn tx_cap_field(bank: u8) -> crate::analog::i2c::Field {
    if bank == 0 {
        analog_i2c::txrf::tx_capacitor_low::TX_CAPACITOR_LOW
    } else {
        analog_i2c::txrf::tx_capacitor_low::TX_CAPACITOR_HIGH
    }
}

const fn tx_cap_max(bank: TxCapBank) -> TxCapCandidate {
    Index::clamped(if bank.get() == 0 { 7 } else { 13 })
}

/// A value of a capacitance field, four bits wide.
type TxCapCandidate = Index<16>;

type TxCapWrite = crate::analog::i2c::FieldValue;

/// The write of each value of each bank: all of them fit, at compile time.
const TX_CAP_WRITES: [[TxCapWrite; 16]; 2] = {
    // Each bank's sixteen places in turn, walked as slices; every place is
    // written, bank 0's zero fills them first.
    let filler =
        match oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::routed_field(tx_cap_field(0)) {
            Some(field) => match field.place(0) {
                Some(zero) => zero,
                None => panic!("zero fits every field"),
            },
            None => panic!("a host serves the capacitance's block"),
        };
    let mut banks = [[filler; 16]; 2];
    let mut rest: &mut [[TxCapWrite; 16]] = &mut banks;
    let mut bank = 0;
    while let [writes, later @ ..] = rest {
        let field =
            match oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::routed_field(tx_cap_field(bank))
            {
                Some(field) => field,
                None => panic!("a host serves the capacitance's block"),
            };
        let mut places: &mut [TxCapWrite] = writes;
        let mut value = 0;
        while let [place, more @ ..] = places {
            *place = match field.place(value) {
                Some(write) => write,
                None => panic!("every value of four bits fits its field"),
            };
            value += 1;
            places = more;
        }
        bank += 1;
        rest = later;
    }
    banks
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyTxCapParameters {
    pub environment: PhyTxCalibrationParameters,
    pub reference_codes: [i16; 2],
}

/// The attenuation the capacitance's first channel starts its search from.
///
/// SOURCE: `phy_param[24]`, 0x50 in the initial data, read by
/// `phy_tx_cap_init`'s attenuation (oer-notes/research/620-step2-2026-12-07.md).
pub(crate) const INITIAL_ATTENUATION: u8 = 0x50;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhyTxCapOutcome {
    pub capacitance: [u8; 6],
    pub attenuation: u8,
}

/// The longest [`enter_tx_calibration`] spins: its fifteen force tests,
/// each at its longest; the rest are writes.
#[cfg(test)]
pub(crate) const ENTER_TX_CALIBRATION_BOUND: oer_portable_time_values::Duration =
    oer_portable_time_values::Duration::from_micros(
        TX_DEBUG_PBUS_COUNT as u64 * crate::analog::pbus::FORCE_TEST_BOUND.as_micros(),
    );

/// The longest [`exit_tx_calibration`] spins: its seven force tests, each
/// at its longest, and the work mode's two settles.
#[cfg(test)]
pub(crate) const EXIT_TX_CALIBRATION_BOUND: oer_portable_time_values::Duration =
    oer_portable_time_values::Duration::from_micros(
        TX_WORK_PBUS_COUNT as u64 * crate::analog::pbus::FORCE_TEST_BOUND.as_micros() + 1 + 2,
    );

/// The force tests of the environment's entry ([`tx_debug_pbus`]).
const TX_DEBUG_PBUS_COUNT: u8 = 15;
/// The force tests of its exit ([`tx_work_pbus`]).
const TX_WORK_PBUS_COUNT: u8 = 7;

/// PBUS in its debug mode and the fifteen force tests of the TX
/// calibration's entry ([`tx_debug_pbus`]).
///
/// # Errors
///
/// [`PhyFault`]: a force test ran out; the tests after it do not
/// run and the record keeps its command and `site`.
pub(crate) fn enter_debug<
    K: oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl oer_soc_espressif_esp32s31_hal::system::owner::SharedPhyContext,
    parameters: PhyTxCalibrationParameters,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<(), PhyFault> {
    oer_soc_espressif_family_radio_phy::pbus::configure_debug_mode(
        &mut oer_soc_espressif_esp32s31_hal::radio::phy::pbus::port(registers),
    );
    for index in 0..TX_DEBUG_PBUS_COUNT {
        crate::analog::pbus::force(
            counter,
            registers,
            tx_debug_pbus(index, parameters),
            record,
            site,
        )?;
    }
    Ok(())
}

/// `phy_pbus_set_dco`: the four DCO points forced again with the
/// parameters' codes, the last four of the entry's force tests
/// ([`tx_debug_pbus`]).
///
/// # Errors
///
/// [`PhyFault`]: a force test ran out; the tests after it do not
/// run and the record keeps its command and `site`.
pub(crate) fn force_dco<
    K: oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl oer_soc_espressif_esp32s31_hal::system::owner::SharedPhyContext,
    parameters: PhyTxCalibrationParameters,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<(), PhyFault> {
    for index in TX_DEBUG_PBUS_COUNT - DCO_POINTS..TX_DEBUG_PBUS_COUNT {
        crate::analog::pbus::force(
            counter,
            registers,
            tx_debug_pbus(index, parameters),
            record,
            site,
        )?;
    }
    Ok(())
}

/// The DCO points [`force_dco`] forces.
const DCO_POINTS: u8 = 4;

/// The longest [`force_dco`] spins: its four force tests, each at its
/// longest.
#[cfg(test)]
pub(crate) const FORCE_DCO_BOUND: oer_portable_time_values::Duration =
    oer_portable_time_values::Duration::from_micros(
        DCO_POINTS as u64 * crate::analog::pbus::FORCE_TEST_BOUND.as_micros(),
    );

/// The calibration path on: the TX clock, the power detector and its
/// calibration mode.
pub(crate) fn calibration_path_on(
    registers: &mut impl oer_soc_espressif_esp32s31_hal::system::owner::SharedPhyContext,
) {
    use oer_soc_espressif_esp32s31_hal::radio::phy::{pbus, power_detector};
    pbus::configure_tx_clock(registers, PhyClockPair::Enabled);
    power_detector::configure_enabled(registers);
    power_detector::configure_calibration_mode(registers);
}

/// The calibration path off: the tone stopped, the TX clock off, then the
/// seven force tests of the exit ([`tx_work_pbus`]). Every write runs; the
/// answer is the first force test that ran out, `Ok` when every one ended,
/// each one that ran out in the record at `site`.
pub(crate) fn calibration_path_off<
    K: oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl oer_soc_espressif_esp32s31_hal::system::owner::SharedPhyContext,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<(), PhyFault> {
    crate::hardware::stop_phy_power_detector_tone(registers);
    oer_soc_espressif_esp32s31_hal::radio::phy::pbus::configure_tx_clock(
        registers,
        PhyClockPair::Disabled,
    );
    let mut first = Ok(());
    for index in 0..TX_WORK_PBUS_COUNT {
        let forced =
            crate::analog::pbus::force(counter, registers, tx_work_pbus(index), record, site);
        first = first.and(forced);
    }
    first
}

/// The TX calibration's environment entered, whole: [`enter_debug`], then
/// [`calibration_path_on`].
///
/// SOURCE: libphy `phy_tx_cal` family, the entry its leaves share
/// (`phy_tx_cap_init`, `phy_tx_pwctrl_init`, `phy_txdc_cal_pwdet_init`).
///
/// # Errors
///
/// [`PhyFault`]: a force test ran out; what follows it is not
/// written and the record keeps its command and `site`.
pub(crate) fn enter_tx_calibration<
    K: oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl oer_soc_espressif_esp32s31_hal::system::owner::SharedPhyContext,
    parameters: PhyTxCalibrationParameters,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<(), PhyFault> {
    enter_debug(counter, registers, parameters, record, site)?;
    calibration_path_on(registers);
    Ok(())
}

/// The TX calibration's environment left, whole: [`calibration_path_off`],
/// then PBUS back in its work mode with its pulse
/// ([`crate::analog::pbus::work_mode`]). Every write runs; the answer is
/// the path's.
pub(crate) fn exit_tx_calibration<
    K: oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl oer_soc_espressif_esp32s31_hal::system::owner::SharedPhyContext,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<(), PhyFault> {
    let first = calibration_path_off(counter, registers, record, site);
    crate::analog::pbus::work_mode::<K>(counter, registers);
    first
}

/// PBUS in its debug mode with the entry's force tests, a level run by
/// [`crate::scope::within`]: [`enter_debug`] its set-up, the work mode
/// with its pulse its take-down, which cannot fail.
pub(crate) struct PbusDebug<'a, K: ?Sized, R> {
    counter: &'a K,
    registers: &'a mut R,
    record: &'a mut crate::record::PhyRecord,
    parameters: PhyTxCalibrationParameters,
    site: crate::record::WaitSite,
}

impl<'a, K: ?Sized, R> PbusDebug<'a, K, R> {
    pub(crate) fn new(
        counter: &'a K,
        registers: &'a mut R,
        record: &'a mut crate::record::PhyRecord,
        parameters: PhyTxCalibrationParameters,
        site: crate::record::WaitSite,
    ) -> Self {
        Self {
            counter,
            registers,
            record,
            parameters,
            site,
        }
    }

    /// The registers and the record, lent to the level's body.
    pub(crate) fn parts(&mut self) -> (&mut R, &mut crate::record::PhyRecord) {
        (self.registers, self.record)
    }
}

impl<
    K: oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally + ?Sized,
    R: oer_soc_espressif_esp32s31_hal::system::owner::SharedPhyContext,
> crate::scope::Level for PbusDebug<'_, K, R>
{
    type SetUpFault = crate::fault::PhyFault;
    type TakeDownFault = core::convert::Infallible;

    fn set_up(&mut self) -> Result<(), Self::SetUpFault> {
        enter_debug(
            self.counter,
            self.registers,
            self.parameters,
            self.record,
            self.site,
        )
    }

    fn take_down(&mut self) -> Result<(), Self::TakeDownFault> {
        crate::analog::pbus::work_mode::<K>(self.counter, self.registers);
        Ok(())
    }
}

/// The calibration path, a level run by [`crate::scope::within`] inside
/// [`PbusDebug`]: [`calibration_path_on`] its set-up, which cannot fail,
/// [`calibration_path_off`] its take-down.
pub(crate) struct CalibrationPath<'a, K: ?Sized, R> {
    counter: &'a K,
    registers: &'a mut R,
    record: &'a mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
}

impl<'a, K: ?Sized, R> CalibrationPath<'a, K, R> {
    pub(crate) fn new(
        counter: &'a K,
        registers: &'a mut R,
        record: &'a mut crate::record::PhyRecord,
        site: crate::record::WaitSite,
    ) -> Self {
        Self {
            counter,
            registers,
            record,
            site,
        }
    }

    /// The registers and the record, lent to the level's body.
    pub(crate) fn parts(&mut self) -> (&mut R, &mut crate::record::PhyRecord) {
        (self.registers, self.record)
    }
}

impl<
    K: oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally + ?Sized,
    R: oer_soc_espressif_esp32s31_hal::system::owner::SharedPhyContext,
> crate::scope::Level for CalibrationPath<'_, K, R>
{
    type SetUpFault = crate::fault::PhyFault;
    type TakeDownFault = crate::fault::PhyFault;

    fn set_up(&mut self) -> Result<(), Self::SetUpFault> {
        calibration_path_on(self.registers);
        Ok(())
    }

    fn take_down(&mut self) -> Result<(), Self::TakeDownFault> {
        calibration_path_off(self.counter, self.registers, self.record, self.site)
    }
}

/// The TX calibration's environment, a level run by
/// [`crate::scope::within`]: [`enter_tx_calibration`] its set-up,
/// [`exit_tx_calibration`] its take-down, whose force tests are recorded
/// at the site its procedure names.
pub(crate) struct TxCalibration<'a, K: ?Sized, R> {
    counter: &'a K,
    registers: &'a mut R,
    record: &'a mut crate::record::PhyRecord,
    parameters: PhyTxCalibrationParameters,
    site: crate::record::WaitSite,
}

impl<'a, K: ?Sized, R> TxCalibration<'a, K, R> {
    pub(crate) fn new(
        counter: &'a K,
        registers: &'a mut R,
        record: &'a mut crate::record::PhyRecord,
        parameters: PhyTxCalibrationParameters,
        site: crate::record::WaitSite,
    ) -> Self {
        Self {
            counter,
            registers,
            record,
            parameters,
            site,
        }
    }

    /// The registers and the record, lent to the level's body.
    pub(crate) fn parts(&mut self) -> (&mut R, &mut crate::record::PhyRecord) {
        (self.registers, self.record)
    }
}

impl<
    K: oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally + ?Sized,
    R: oer_soc_espressif_esp32s31_hal::system::owner::SharedPhyContext,
> crate::scope::Level for TxCalibration<'_, K, R>
{
    type SetUpFault = crate::fault::PhyFault;
    type TakeDownFault = crate::fault::PhyFault;

    fn set_up(&mut self) -> Result<(), Self::SetUpFault> {
        enter_tx_calibration(
            self.counter,
            self.registers,
            self.parameters,
            self.record,
            self.site,
        )
    }

    fn take_down(&mut self) -> Result<(), Self::TakeDownFault> {
        exit_tx_calibration::<K>(self.counter, self.registers, self.record, self.site)
    }
}

/// The two tone conversions of an attenuation's or a point's measurement.
const TWO_SAMPLES: core::num::NonZeroU8 = match core::num::NonZeroU8::new(2) {
    Some(samples) => samples,
    None => panic!("two is not zero"),
};

/// The one tone conversion of a capacitance candidate.
const ONE_SAMPLE: core::num::NonZeroU8 = core::num::NonZeroU8::MIN;

/// The arm of every conversion of the TX calibration but the power
/// control point's.
///
/// SOURCE: `phy_param[0x1aa]`, the tone's clear after ready: 0 in the
/// initial data and written 0 after each TX power calibration
/// (oer-notes/research/622-step1-2026-12-07.md).
pub(crate) const TONE_ARM: crate::tx::sar::ToneArm = crate::tx::sar::ToneArm::Kept;

/// The longest [`power_attenuation`] spins: its iterations, each the
/// tone's 2 µs and two tone conversions; the tone's writes are writes.
#[cfg(test)]
pub(crate) const POWER_ATTENUATION_BOUND: oer_portable_time_values::Duration =
    oer_portable_time_values::Duration::from_micros(
        PHY_POWER_ATTENUATION_MAX_ITERATIONS as u64
            * (2 + 2 * crate::tx::sar::TONE_CONVERSION_BOUND.as_micros()),
    );

/// The tone's attenuation byte of an attenuation the search holds as 16
/// bits: its low byte. Below zero, which the back-off by 20 reaches from
/// below 20, the byte wraps as the vendor's does (19 − 20 → 0xff).
///
/// SOURCE: rev0 ROM `phy_get_power_atten` (0x2f82_b0c8): the back-off is a
/// 16-bit subtraction (`addi s9, t1, -20` at +0x88, then a sign extension
/// from bit 15), and the tone's argument is its low byte (`andi a2, s9,
/// 255` at +0x42, before `phy_start_tx_tone_step`).
pub(crate) const fn attenuation_byte(attenuation: i16) -> u8 {
    oer_portable_values_bounded::bits::U8::<8>::field_u16::<0>(attenuation.cast_unsigned()).get()
}

/// `phy_get_power_atten`, whole: up to
/// [`PHY_POWER_ATTENUATION_MAX_ITERATIONS`] of the tone at an attenuation
/// and two tone conversions, the attenuation moved by the measured power's
/// error until it lies within ±3; a move that leaves [0, 120] returns that
/// bound at once.
///
/// SOURCE: rev0 ROM `phy_get_power_atten`, size 278 bytes.
///
/// # Errors
///
/// [`PhyFault`]: a conversion's poll never saw ready; the
/// record keeps `site`.
pub(crate) fn power_attenuation<
    K: oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl oer_soc_espressif_esp32s31_hal::system::owner::SharedPhyAccess,
    request: PhyPowerAttenuationRequest,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<PhyPowerAttenuationOutcome, PhyFault> {
    let mut attenuation = i16::from(request.initial_attenuation);
    let mut previous_attenuation = 0_i16;
    let mut previous_power = 0_i16;
    let mut iteration = 0_u8;
    loop {
        crate::hardware::configure_phy_power_control_tone(
            registers,
            request.tone_selector,
            attenuation_byte(attenuation),
        );
        // SOURCE: libphy `phy_get_power_atten` (+0x114..+0x11a): the tone
        // step, then `ets_delay_us(2)`, then `phy_get_power_db`.
        crate::wait::short_settle(counter, crate::wait::SETTLE_TWO_MICROS);
        let sample = crate::tx::sar::tone_sar::<K>(
            counter,
            registers,
            TWO_SAMPLES,
            crate::tx::sar::ReadyPoll::Tone,
            crate::tx::sar::ToneArm::Kept,
            record,
            site,
        )?;
        let power = phy_tx_power_db(sample, request.reference_codes) >> 2;
        let error = power.wrapping_sub(request.target_power);
        if iteration != 0 && previous_attenuation < attenuation && previous_power < power {
            attenuation = previous_attenuation.wrapping_sub(20);
        }
        let output = attenuation;
        if (-3..=3).contains(&error) {
            return Ok(PhyPowerAttenuationOutcome {
                attenuation: attenuation_byte(output),
                iterations: iteration.wrapping_add(1),
            });
        }
        let delta = if error < 1 {
            error.wrapping_mul(3) / 4
        } else {
            error
        };
        let next = output.wrapping_add(delta);
        // SOURCE: rev0 ROM `phy_get_power_atten` +0xca..+0xd2 and
        // +0x10c..+0x116: a next attenuation below 0 returns 0, one above
        // 120 returns 120, at once (both jump to the epilogue at +0xda);
        // only one within [0, 120] is measured again.
        if !(0..=120).contains(&next) {
            return Ok(PhyPowerAttenuationOutcome {
                attenuation: attenuation_byte(if next < 0 { 0 } else { 120 }),
                iterations: iteration.wrapping_add(1),
            });
        }
        previous_attenuation = output;
        previous_power = power;
        attenuation = next;
        iteration = iteration.wrapping_add(1);
        if iteration == PHY_POWER_ATTENUATION_MAX_ITERATIONS {
            return Ok(PhyPowerAttenuationOutcome {
                attenuation: attenuation_byte(next),
                iterations: iteration,
            });
        }
    }
}

/// The candidates of the capacitance search, both banks: 8 and 14.
#[cfg(test)]
const TX_CAP_CANDIDATES: u64 = 8 + 14;

/// The longest one field write waits: its four observation settles.
#[cfg(test)]
const TX_CAP_FIELD_WRITE_MICROS: u64 =
    crate::analog::i2c::FIELD_WRITE_WAITS * crate::wait::poll::OBSERVATION_MICROS;

/// The longest [`tx_cap_search`] spins: each candidate's field write and
/// conversion, each bank's best written.
#[cfg(test)]
pub(crate) const TX_CAP_SEARCH_BOUND: oer_portable_time_values::Duration =
    oer_portable_time_values::Duration::from_micros(
        TX_CAP_CANDIDATES
            * (TX_CAP_FIELD_WRITE_MICROS + crate::tx::sar::TONE_CONVERSION_BOUND.as_micros())
            + 2 * TX_CAP_FIELD_WRITE_MICROS,
    );

/// The capacitance search of one channel, whole: the tone at the request's
/// attenuation; for each bank, every candidate from its largest down
/// written and measured by one tone conversion, the one of the largest
/// sample written last; then the tone stopped.
///
/// SOURCE: libphy `phy_tx_cap_init`'s search.
///
/// # Errors
///
/// [`PhyFault`]: a field write's wait ran out, the record keeps
/// its byte and [`crate::record::WaitSite::TxCapField`];
/// [`PhyFault`]: a conversion never saw ready, the record keeps
/// `site`. The tone is not stopped: the environment's take-down stops it.
pub(crate) fn tx_cap_search<
    K: oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl oer_soc_espressif_esp32s31_hal::system::owner::SharedPhyAccess,
    request: PhyTxCapSearchRequest,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<PhyTxCapSearchOutcome, PhyFault> {
    crate::hardware::configure_phy_power_control_tone(
        registers,
        request.tone_selector,
        request.attenuation,
    );
    let mut capacitance = [0_u8; 2];
    let mut bank = Some(TxCapBank::FIRST);
    while let Some(this) = bank {
        let writes = this.read(&TX_CAP_WRITES);
        let mut best = tx_cap_max(this);
        let mut best_sample = 0_u16;
        let mut candidate = Some(tx_cap_max(this));
        while let Some(value) = candidate {
            crate::analog::i2c::write_field(
                counter,
                registers,
                value.read(&writes),
                record,
                crate::record::WaitSite::TxCapField,
            )?;
            let sample = crate::tx::sar::tone_sar::<K>(
                counter,
                registers,
                ONE_SAMPLE,
                crate::tx::sar::ReadyPoll::Tone,
                TONE_ARM,
                record,
                site,
            )?;
            if sample > best_sample {
                best_sample = sample;
                best = value;
            }
            candidate = value.previous();
        }
        crate::analog::i2c::write_field(
            counter,
            registers,
            best.read(&writes),
            record,
            crate::record::WaitSite::TxCapField,
        )?;
        *this.slot(&mut capacitance) = best.to_u8();
        bank = this.next();
    }
    crate::hardware::stop_phy_power_detector_tone(registers);
    Ok(PhyTxCapSearchOutcome { capacitance })
}

/// `phy_tx_cap_init`, whole: in the TX calibration's environment
/// ([`TxCalibration`]), for each of channels 1, 6 and 11 its table
/// frequency, the capacitance's two fields set to their largest, on the
/// first channel the attenuation ([`power_attenuation`]), then the
/// channel's search ([`tx_cap_search`]).
///
/// # Errors
///
/// [`PhyFault`]: a force test of the environment ran out;
/// [`PhyFault`] or [`PhyFault`]: a channel's
/// table frequency or a field write; [`PhyFault`]: a conversion,
/// the record keeping `site`. The environment is left on every way out.
pub(crate) fn tx_cap<
    K: oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl oer_soc_espressif_esp32s31_hal::system::owner::SharedPhyContext,
    parameters: &PhyTxCapParameters,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<PhyTxCapOutcome, PhyFault> {
    crate::scope::within(
        TxCalibration::<K, _>::new(
            counter,
            registers,
            record,
            parameters.environment,
            crate::record::WaitSite::TxCapEnvironment,
        ),
        |environment| {
            let (registers, record) = environment.parts();
            let mut attenuation = INITIAL_ATTENUATION;
            let mut capacitance = [[0_u8; 2]; TX_CAP_CHANNELS.len()];
            let mut channel = Some(TxCapChannel::FIRST);
            while let Some(this) = channel {
                crate::analog::rfpll::set_table_frequency::<K>(
                    counter,
                    registers,
                    this.read(&TX_CAP_CHANNELS),
                    record,
                    crate::record::WaitSite::TxCapFrequency,
                )?;
                for largest in [
                    routed!(analog_i2c::txrf::tx_capacitor_low::TX_CAPACITOR_LOW, 7),
                    routed!(analog_i2c::txrf::tx_capacitor_low::TX_CAPACITOR_HIGH, 13),
                ] {
                    crate::analog::i2c::write_field(
                        counter,
                        registers,
                        largest,
                        record,
                        crate::record::WaitSite::TxCapField,
                    )?;
                }
                if this == TxCapChannel::FIRST {
                    attenuation = power_attenuation::<K>(
                        counter,
                        registers,
                        PhyPowerAttenuationRequest {
                            tone_selector: crate::hardware::ToneSelector::Calibration,
                            initial_attenuation: attenuation,
                            target_power: 0x28,
                            reference_codes: parameters.reference_codes,
                        },
                        record,
                        site,
                    )?
                    .attenuation;
                }
                *this.slot(&mut capacitance) = tx_cap_search::<K>(
                    counter,
                    registers,
                    PhyTxCapSearchRequest {
                        tone_selector: crate::hardware::ToneSelector::Calibration,
                        attenuation,
                    },
                    record,
                    site,
                )?
                .capacitance;
                channel = this.next();
            }
            Ok(PhyTxCapOutcome {
                capacitance: flat_capacitance(capacitance),
                attenuation,
            })
        },
    )
}

#[cfg(test)]
mod tests;
