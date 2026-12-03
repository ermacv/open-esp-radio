//! The crystal-duty calibration, `phy_xtal_duty_cal_init(0)`, as one plain
//! procedure: two passes, each a set-up, a search of 24 candidates by the
//! received signal's power and the set-up's take-down.
//!
//! Reference: `libphy.a[phy_rx_cal.o]::phy_xtal_duty_cal`. The cold caller
//! passes `debug = 0`, so both vendor `phy_printf` branches are dead and are
//! absent here.

use oer_chips_esp32s31_hal::types::PhyClockPair;

use crate::{
    analog::pbus::{ForceTest, PbusPath, PbusPoint, Selector},
    analog::rfpll::RfpllFrequencyRequest,
    fault::PhyFault,
    rx::dc_offset::PhyRxDcoRequest,
};

/// The candidates a pass searches.
const CANDIDATE_COUNT: u8 = 24;
const INITIAL_SAMPLE_COUNT: u8 = 4;
const SIGNAL_POWER_SHIFT: u8 = 12;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct XtalDutySearchOutcome {
    pub best_candidate: u8,
    pub best_filtered_power: i64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct XtalDutyCalibrationParameters {
    /// Middle-band duty restored after each measurement pass.
    pub restore_duty: u8,
    /// `phy_param[0x4f]`, passed to the RFPLL frequency calculation.
    pub rf_frequency_offset_base: u8,
    /// Byte two of the parameter image published through the rev0 ROM
    /// `phy_param_rom` pointer cell at `0x2f07_fc40`.
    ///
    /// ROM `phy_pbus_xpd_rx_on` forwards this value to PBus selector zero,
    /// path two. Its electrical meaning is not yet evidenced, so the name
    /// deliberately describes the observed use rather than guessing.
    pub pbus_rx_path_value: u8,
}

const fn prepare_pbus_transaction(index: u8, pbus_rx_path_value: u8) -> ForceTest {
    match index {
        0 => ForceTest::new(PbusPoint::new(Selector::RftxA, PbusPath::First), 0),
        1 => ForceTest::new(PbusPoint::new(Selector::RftxA, PbusPath::Second), 1),
        2 => ForceTest::new(PbusPoint::new(Selector::RftxB, PbusPath::First), 0),
        3 => ForceTest::new(PbusPoint::new(Selector::Rfrx, PbusPath::First), 0x40),
        4 => ForceTest::new(
            PbusPoint::new(Selector::Rfrx, PbusPath::Second),
            pbus_rx_path_value as u16,
        ),
        5 => ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::First), 0x189),
        6 => ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::Second), 0xf0),
        7 => ForceTest::new(PbusPoint::new(Selector::Rfrx, PbusPath::First), 0x43),
        8 => ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::First), 0x38),
        _ => ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::First), 0x189),
    }
}

const fn restore_pbus_transaction(index: u8) -> ForceTest {
    match index {
        0 => ForceTest::new(PbusPoint::new(Selector::Rfrx, PbusPath::First), 0),
        1 => ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::First), 0),
        _ => ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::Second), 0),
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct XtalDutyPassOutcome {
    pub frequency_code: u16,
    pub best_candidate: u8,
    pub best_filtered_power: i64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct XtalDutyCalibrationOutcome {
    pub initial_duty: u8,
    pub low_frequency: XtalDutyPassOutcome,
    pub high_frequency: XtalDutyPassOutcome,
}

/// The candidate byte the search writes and the pass restores.
const DUTY: crate::analog::i2c::Byte =
    routed_byte!(crate::analog::i2c::analog_i2c::ulp_bod::xtal_duty_candidate::ADDRESS);
/// The initial duty the wrapper reads.
const INITIAL_DUTY: crate::analog::i2c::RoutedField =
    routed_field!(crate::analog::i2c::analog_i2c::ulp_bod::xtal_duty_initial::XTAL_DUTY_INITIAL);
/// The calibration path off, written before each pass and by the wrapper.
const PATH_OFF: crate::analog::i2c::FieldValue = routed!(
    crate::analog::i2c::analog_i2c::ulp_bod::xtal_duty_calibration_path_enable::XTAL_DUTY_CALIBRATION_PATH_ENABLE,
    0
);
/// The low and the high pass's frequency codes.
///
/// SOURCE: libphy `phy_rx_cal.o::phy_xtal_duty_cal_init`, its two calls.
const PASS_FREQUENCIES: [u16; 2] = [0x988, 0x9b0];
/// A candidate's settle after its write.
///
/// SOURCE: libphy `phy_rx_cal.o::phy_xtal_duty_cal`, `ets_delay_us(20)`.
const CANDIDATE_SETTLE_MICROS: u64 = 20;
const CANDIDATE_SETTLE: oer_portable_settle::SettleLimit =
    match oer_portable_settle::SettleLimit::new(oer_portable_time::Duration::from_micros(
        CANDIDATE_SETTLE_MICROS,
    )) {
        Some(limit) => limit,
        None => panic!("a candidate's settle lies within the longest a settle may wait"),
    };
/// The measurements one candidate takes at most: its four samples, and
/// two more for each that lies outside its bounds.
#[cfg(test)]
pub(crate) const CANDIDATE_MEASUREMENTS: u64 = 3 * INITIAL_SAMPLE_COUNT as u64;

/// The longest one pass spins: the path's write, the initial duty's
/// write, the direct frequency, the set-up's ten force tests and RX DCO,
/// each candidate's write, settle and measurements, the restored duty's
/// write, then the take-down's three force tests and two settles.
#[cfg(test)]
const PASS_BOUND: oer_portable_time::Duration = oer_portable_time::Duration::from_micros(
    (crate::analog::i2c::FIELD_WRITE_WAITS + 2 * crate::analog::i2c::COMMAND_WAITS)
        * crate::executor::wait::poll::OBSERVATION_MICROS
        + crate::analog::rfpll::SET_FREQUENCY_BOUND.as_micros()
        + 13 * crate::analog::pbus::FORCE_TEST_BOUND.as_micros()
        + crate::rx::dc_offset::RX_DCO_BOUND.as_micros()
        + CANDIDATE_COUNT as u64
            * (crate::analog::i2c::COMMAND_WAITS * crate::executor::wait::poll::OBSERVATION_MICROS
                + CANDIDATE_SETTLE_MICROS
                + CANDIDATE_MEASUREMENTS * crate::rx::signal_power::SIGNAL_POWER_BOUND.as_micros())
        + 1
        + 2,
);

/// The longest [`crystal_duty`] spins: the initial duty's read, the path's
/// write and both passes.
#[cfg(test)]
pub(crate) const CRYSTAL_DUTY_BOUND: oer_portable_time::Duration =
    oer_portable_time::Duration::from_micros(
        (crate::analog::i2c::COMMAND_WAITS + crate::analog::i2c::FIELD_WRITE_WAITS)
            * crate::executor::wait::poll::OBSERVATION_MICROS
            + 2 * PASS_BOUND.as_micros(),
    );

/// The crystal-duty calibration, whole: pinned libphy
/// `phy_xtal_duty_cal_init(0)`. The initial duty's read, the path off,
/// then the low pass and the high pass, the high pass restoring the low
/// pass's best candidate. The direct frequency's waits are written to the
/// record at [`crate::record::WaitSite::CrystalDutyFrequency`], every
/// other at `site`.
///
/// # Errors
///
/// The first fault of a bus command, a force test, the direct frequency,
/// the RX DCO's estimate or a measurement; the pass's take-down has run.
pub(crate) fn crystal_duty<
    D: crate::executor::wait::PhyShortDelay,
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyContext,
    parameter: XtalDutyCalibrationParameters,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<XtalDutyCalibrationOutcome, PhyFault> {
    let [low, high] = PASS_FREQUENCIES;
    let initial_duty =
        crate::analog::i2c::read_field(counter, registers, INITIAL_DUTY, record, site)?;
    crate::analog::i2c::write_field(counter, registers, PATH_OFF, record, site)?;
    let low_frequency = pass::<D, K>(
        counter,
        registers,
        low,
        initial_duty,
        parameter,
        record,
        site,
    )?;
    let high_frequency = pass::<D, K>(
        counter,
        registers,
        high,
        initial_duty,
        XtalDutyCalibrationParameters {
            restore_duty: low_frequency.best_candidate,
            ..parameter
        },
        record,
        site,
    )?;
    Ok(XtalDutyCalibrationOutcome {
        initial_duty,
        low_frequency,
        high_frequency,
    })
}

/// One pass of libphy `phy_xtal_duty_cal` at `frequency_code`: the path
/// off, the initial duty, the direct frequency five codes below, the
/// set-up ([`Prepared`]), the search, the restored duty and the set-up's
/// take-down.
fn pass<
    D: crate::executor::wait::PhyShortDelay,
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyContext,
    frequency_code: u16,
    initial_duty: u8,
    parameter: XtalDutyCalibrationParameters,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<XtalDutyPassOutcome, PhyFault> {
    crate::analog::i2c::write_field(counter, registers, PATH_OFF, record, site)?;
    crate::analog::i2c::write_byte(counter, registers, DUTY, initial_duty, record, site)?;
    crate::analog::rfpll::set_frequency::<D, K>(
        counter,
        registers,
        RfpllFrequencyRequest {
            crystal_selector: parameter.rf_frequency_offset_base,
            frequency_code: frequency_code.wrapping_sub(5),
            offset: 0,
        },
        record,
        crate::record::WaitSite::CrystalDutyFrequency,
    )?;
    let mut level = Prepared::<D, K, _>::open(counter, registers, record, site);
    let (registers, record) = level.parts();
    for index in 0..10 {
        crate::analog::pbus::force(
            counter,
            registers,
            prepare_pbus_transaction(index, parameter.pbus_rx_path_value),
            record,
            site,
        )?;
    }
    // The vendor's pass holds the RX DC offset's control cleared around
    // the calibration, which clears it again inside: the slot's two levels.
    let mut cleared = crate::rx::dc_offset::ControlCleared::open(registers, record, site)?;
    let (inner, inner_record) = cleared.parts();
    crate::rx::dc_offset::rx_dco::<D, K>(
        counter,
        inner,
        PhyRxDcoRequest::XTAL_DUTY.configuration,
        inner_record,
        site,
    )?;
    cleared.end()?;
    let search = search::<D, K>(counter, registers, initial_duty, record, site)?;
    crate::analog::i2c::write_byte(
        counter,
        registers,
        DUTY,
        parameter.restore_duty,
        record,
        site,
    )?;
    level.end()?;
    Ok(XtalDutyPassOutcome {
        frequency_code,
        best_candidate: search.best_candidate,
        best_filtered_power: search.best_filtered_power,
    })
}

/// The first of the 24 candidates around the initial duty.
const fn first_candidate(initial: u8) -> u8 {
    if initial <= 11 {
        initial
    } else if initial <= 47 {
        initial - 12
    } else {
        initial - 24
    }
}

/// The candidate search: each candidate written, its settle, then its
/// filtered power; the lowest power wins, the first of equals.
fn search<
    D: crate::executor::wait::PhyShortDelay,
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyContext,
    initial_duty: u8,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<XtalDutySearchOutcome, PhyFault> {
    const {
        if (D::MAX_MICROS as u64) < CANDIDATE_SETTLE_MICROS {
            panic!("the backend completes a candidate's settle");
        }
    }
    let first = first_candidate(initial_duty);
    let mut best = XtalDutySearchOutcome {
        best_candidate: first,
        best_filtered_power: candidate_power::<D, K>(counter, registers, first, record, site)?,
    };
    for offset in 1..CANDIDATE_COUNT {
        let candidate = first.wrapping_add(offset);
        let power = candidate_power::<D, K>(counter, registers, candidate, record, site)?;
        if power < best.best_filtered_power {
            best = XtalDutySearchOutcome {
                best_candidate: candidate,
                best_filtered_power: power,
            };
        }
    }
    Ok(best)
}

/// One candidate's filtered power: its write, its settle, four samples,
/// and each sample outside two thirds to three halves of their mean
/// measured again, twice at most, the last measurement kept.
fn candidate_power<
    D: crate::executor::wait::PhyShortDelay,
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl oer_chips_esp32s31_hal::system::owner::SharedPhyContext,
    candidate: u8,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<i64, PhyFault> {
    crate::analog::i2c::write_byte(counter, registers, DUTY, candidate, record, site)?;
    D::settle(counter, CANDIDATE_SETTLE);
    let mut measure = |registers: &mut _| {
        crate::rx::signal_power::signal_power::<D, K>(
            counter,
            registers,
            SIGNAL_POWER_SHIFT,
            record,
            site,
        )
    };
    let mut samples = [0_i64; INITIAL_SAMPLE_COUNT as usize];
    for sample in &mut samples {
        *sample = measure(registers)?;
    }
    let sum = samples
        .iter()
        .fold(0_i64, |sum, sample| sum.wrapping_add(*sample));
    let mean = sum / i64::from(INITIAL_SAMPLE_COUNT);
    let (lower, upper) = (mean.wrapping_mul(2) / 3, mean.wrapping_mul(3) / 2);
    let outlier = |value: i64| value < lower || value > upper;
    let mut filtered = 0_i64;
    for sample in samples {
        let kept = if outlier(sample) {
            let again = measure(registers)?;
            if outlier(again) {
                measure(registers)?
            } else {
                again
            }
        } else {
            sample
        };
        filtered = filtered.wrapping_add(kept);
    }
    Ok(filtered / i64::from(INITIAL_SAMPLE_COUNT))
}

/// The pass's set-up as a level: the tone on, both PHY clocks on and PBUS
/// in its debug mode, made by those writes. Its destructor is the pass's
/// take-down on every way out; [`Prepared::end`] is the same take-down on
/// the success arm, answering its fault.
struct Prepared<
    'a,
    D: crate::executor::wait::PhyShortDelay,
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
    R: oer_chips_esp32s31_hal::system::owner::SharedPhyContext,
> {
    counter: &'a K,
    registers: &'a mut R,
    record: &'a mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
    /// The take-down still owed. The one `Option` "A state is a sum"
    /// admits: [`Prepared::end`] gives the owed take-down away through
    /// `&mut self`, so that the destructor does not run it twice.
    owed: Option<Owed>,
    delay: core::marker::PhantomData<fn() -> D>,
}

/// A take-down owed, held by [`Prepared`] alone.
struct Owed(());

impl<
    'a,
    D: crate::executor::wait::PhyShortDelay,
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
    R: oer_chips_esp32s31_hal::system::owner::SharedPhyContext,
> Prepared<'a, D, K, R>
{
    fn open(
        counter: &'a K,
        registers: &'a mut R,
        record: &'a mut crate::record::PhyRecord,
        site: crate::record::WaitSite,
    ) -> Self {
        use oer_chips_esp32s31_hal::radio::phy::pbus;
        crate::hardware::configure_phy_calibration_tone(registers, true, 0x80, 0);
        pbus::configure_rx_clock(registers, PhyClockPair::Enabled);
        pbus::configure_tx_clock(registers, PhyClockPair::Enabled);
        oer_chips_family_radio_phy::pbus::configure_debug_mode(&mut pbus::port(registers));
        Self {
            counter,
            registers,
            record,
            site,
            owed: Some(Owed(())),
            delay: core::marker::PhantomData,
        }
    }

    /// The registers and the record, lent to the pass's body.
    fn parts(&mut self) -> (&mut R, &mut crate::record::PhyRecord) {
        (self.registers, self.record)
    }

    /// The take-down, once: the tone off, both clocks off, three force
    /// tests and the work mode. Every write runs; whether every force test
    /// ended, each one that ran out in the record.
    fn take_down(&mut self) -> bool {
        use oer_chips_esp32s31_hal::radio::phy::pbus;
        if self.owed.take().is_none() {
            return true;
        }
        crate::hardware::configure_phy_calibration_tone(self.registers, false, 0x80, 0x28);
        pbus::configure_rx_clock(self.registers, PhyClockPair::Disabled);
        pbus::configure_tx_clock(self.registers, PhyClockPair::Disabled);
        let mut ended = true;
        for index in 0..3 {
            ended &= crate::analog::pbus::force(
                self.counter,
                self.registers,
                restore_pbus_transaction(index),
                self.record,
                self.site,
            )
            .is_ok();
        }
        crate::analog::pbus::work_mode::<D, K>(self.counter, self.registers);
        ended
    }

    /// The take-down on the success arm: a force test that ran out is
    /// the pass's fault.
    fn end(mut self) -> Result<(), PhyFault> {
        if self.take_down() {
            Ok(())
        } else {
            Err(PhyFault::Pbus)
        }
    }
}

impl<
    D: crate::executor::wait::PhyShortDelay,
    K: oer_portable_settle::SettleCounter + crate::executor::wait::WaitTally + ?Sized,
    R: oer_chips_esp32s31_hal::system::owner::SharedPhyContext,
> Drop for Prepared<'_, D, K, R>
{
    fn drop(&mut self) {
        // The last resort, on a way out that carries its own fault: a
        // force test that ran out is in the record, and nobody is left
        // to answer.
        self.take_down();
    }
}

#[cfg(test)]
pub(crate) mod today;
