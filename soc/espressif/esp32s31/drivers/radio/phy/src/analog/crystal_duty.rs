//! The crystal-duty calibration, `phy_xtal_duty_cal_init(0)`, as one plain
//! procedure: two passes, each a set-up, a search of 24 candidates by the
//! received signal's power and the set-up's take-down.
//!
//! Reference: `libphy.a[phy_rx_cal.o]::phy_xtal_duty_cal`. The cold caller
//! passes `debug = 0`, so both vendor `phy_printf` branches are dead and are
//! absent here.

use oer_soc_espressif_esp32s31_hal::types::PhyClockPair;

use crate::{
    analog::pbus::{ForceTest, PbusPath, PbusPoint, Selector},
    analog::rfpll::RfpllFrequencyRequest,
    fault::PhyFault,
};

/// The candidates a pass searches.
const CANDIDATE_COUNT: u8 = 24;
const INITIAL_SAMPLE_COUNT: u8 = 4;
/// The samples' count as the divisor of their mean: a nonzero constant.
const SAMPLE_DIVISOR: i64 = INITIAL_SAMPLE_COUNT as i64;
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
}

/// The cold calibration's first pass: it restores the middle duty the
/// vendor's state holds before any pass, its initial 0; the second pass
/// restores the first's best.
///
/// SOURCE: `phy_param[0x19f]`, 0 in the initial data; no build runs a
/// crystal-duty calibration before the cold one
/// (oer-notes/research/622-step1-2026-12-07.md).
pub(crate) const FIRST_PASS: XtalDutyCalibrationParameters =
    XtalDutyCalibrationParameters { restore_duty: 0 };

const fn prepare_pbus_transaction(index: u8) -> ForceTest {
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
    pub frequency: crate::analog::rfpll::SynthesizerFrequency,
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
/// The low and the high pass's frequencies.
///
/// SOURCE: libphy `phy_rx_cal.o::phy_xtal_duty_cal_init`, its two calls.
const PASS_FREQUENCIES: [crate::analog::rfpll::SynthesizerFrequency; 2] = [
    crate::analog::rfpll::SynthesizerFrequency::from_mhz(0x988),
    crate::analog::rfpll::SynthesizerFrequency::from_mhz(0x9b0),
];
/// A candidate's settle after its write.
///
/// SOURCE: libphy `phy_rx_cal.o::phy_xtal_duty_cal`, `ets_delay_us(20)`.
pub(crate) const CANDIDATE_SETTLE_MICROS: u64 = 20;
const CANDIDATE_SETTLE: oer_portable_time_contracts_settle::SettleLimit =
    oer_portable_time_contracts_settle::SettleLimit::constant::<CANDIDATE_SETTLE_MICROS>();
/// The measurements one candidate takes at most: its four samples, and
/// two more for each that lies outside its bounds.
#[cfg(test)]
pub(crate) const CANDIDATE_MEASUREMENTS: u64 = 3 * INITIAL_SAMPLE_COUNT as u64;

/// The longest one pass spins: the path's write, the initial duty's
/// write, the direct frequency, the set-up's ten force tests and RX DCO,
/// each candidate's write, settle and measurements, the restored duty's
/// write, then the take-down's three force tests and two settles.
#[cfg(test)]
const PASS_BOUND: oer_portable_time_values::Duration =
    oer_portable_time_values::Duration::from_micros(
        (crate::analog::i2c::FIELD_WRITE_WAITS + 2 * crate::analog::i2c::COMMAND_WAITS)
            * crate::wait::poll::OBSERVATION_MICROS
            + crate::analog::rfpll::SET_FREQUENCY_BOUND.as_micros()
            + 13 * crate::analog::pbus::FORCE_TEST_BOUND.as_micros()
            + crate::rx::dc_offset::RX_DCO_BOUND.as_micros()
            + CANDIDATE_COUNT as u64
                * (crate::analog::i2c::COMMAND_WAITS * crate::wait::poll::OBSERVATION_MICROS
                    + CANDIDATE_SETTLE_MICROS
                    + CANDIDATE_MEASUREMENTS
                        * crate::rx::signal_power::SIGNAL_POWER_BOUND.as_micros())
            + 1
            + 2,
    );

/// The longest [`crystal_duty`] spins: the initial duty's read, the path's
/// write and both passes.
#[cfg(test)]
pub(crate) const CRYSTAL_DUTY_BOUND: oer_portable_time_values::Duration =
    oer_portable_time_values::Duration::from_micros(
        (crate::analog::i2c::COMMAND_WAITS + crate::analog::i2c::FIELD_WRITE_WAITS)
            * crate::wait::poll::OBSERVATION_MICROS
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
    K: oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl oer_soc_espressif_esp32s31_hal::system::owner::SharedPhyContext,
    parameter: XtalDutyCalibrationParameters,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<XtalDutyCalibrationOutcome, PhyFault> {
    let [low, high] = PASS_FREQUENCIES;
    let initial_duty =
        crate::analog::i2c::read_field(counter, registers, INITIAL_DUTY, record, site)?;
    crate::analog::i2c::write_field(counter, registers, PATH_OFF, record, site)?;
    let low_frequency = pass::<K>(
        counter,
        registers,
        low,
        initial_duty,
        parameter,
        record,
        site,
    )?;
    let high_frequency = pass::<K>(
        counter,
        registers,
        high,
        initial_duty,
        XtalDutyCalibrationParameters {
            restore_duty: low_frequency.best_candidate,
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

/// One pass of libphy `phy_xtal_duty_cal` at `frequency`: the path
/// off, the initial duty, the direct frequency five codes below, the
/// set-up ([`Prepared`]), the search, the restored duty and the set-up's
/// take-down.
fn pass<K: oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl oer_soc_espressif_esp32s31_hal::system::owner::SharedPhyContext,
    frequency: crate::analog::rfpll::SynthesizerFrequency,
    initial_duty: u8,
    parameter: XtalDutyCalibrationParameters,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<XtalDutyPassOutcome, PhyFault> {
    // The vendor's pass reads the RX DC offset's control word here to write
    // it back at its end; ours writes the known value.
    counter.departed(crate::wait::Departure::RxDcoControlSavedByCrystalDuty);
    crate::analog::i2c::write_field(counter, registers, PATH_OFF, record, site)?;
    crate::analog::i2c::write_byte(counter, registers, DUTY, initial_duty, record, site)?;
    crate::analog::rfpll::set_frequency::<K>(
        counter,
        registers,
        RfpllFrequencyRequest {
            frequency: frequency.below(5),
        },
        record,
        crate::record::WaitSite::CrystalDutyFrequency,
    )?;
    let prepared = Prepared::<K, _>::new(counter, registers, record, site);
    let search = crate::scope::within(prepared, |level| {
        let (registers, record) = level.parts();
        // The vendor's pass holds the RX DC offset's control cleared around
        // the calibration, which clears it again inside: two levels.
        crate::scope::within(
            crate::rx::dc_offset::ControlCleared::new(&mut *registers),
            |cleared| {
                crate::rx::dc_offset::rx_dco::<K>(
                    counter,
                    cleared.registers(),
                    crate::rx::dc_offset::XTAL_DUTY_CONFIGURATION,
                    record,
                    site,
                )
            },
        )?;
        let search = search::<K>(counter, registers, initial_duty, record, site)?;
        crate::analog::i2c::write_byte(
            counter,
            registers,
            DUTY,
            parameter.restore_duty,
            record,
            site,
        )?;
        Ok::<_, PhyFault>(search)
    })?;
    Ok(XtalDutyPassOutcome {
        frequency,
        best_candidate: search.best_candidate,
        best_filtered_power: search.best_filtered_power,
    })
}

/// The first of the 24 candidates around the initial duty.
const fn first_candidate(initial: u8) -> u8 {
    if initial <= 11 {
        initial
    } else if initial <= 47 {
        // Above 11 here: no wrap.
        initial.wrapping_sub(12)
    } else {
        // Above 47 here: no wrap.
        initial.wrapping_sub(24)
    }
}

/// The candidate search: each candidate written, its settle, then its
/// filtered power; the lowest power wins, the first of equals.
fn search<
    K: oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl oer_soc_espressif_esp32s31_hal::system::owner::SharedPhyContext,
    initial_duty: u8,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<XtalDutySearchOutcome, PhyFault> {
    let first = first_candidate(initial_duty);
    let mut best = XtalDutySearchOutcome {
        best_candidate: first,
        best_filtered_power: candidate_power::<K>(counter, registers, first, record, site)?,
    };
    for offset in 1..CANDIDATE_COUNT {
        let candidate = first.wrapping_add(offset);
        let power = candidate_power::<K>(counter, registers, candidate, record, site)?;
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
    K: oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl oer_soc_espressif_esp32s31_hal::system::owner::SharedPhyContext,
    candidate: u8,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<i64, PhyFault> {
    crate::analog::i2c::write_byte(counter, registers, DUTY, candidate, record, site)?;
    crate::wait::short_settle(counter, CANDIDATE_SETTLE);
    let mut measure = |registers: &mut _| {
        crate::rx::signal_power::signal_power::<K>(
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
    let mean = sum / SAMPLE_DIVISOR;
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
    Ok(filtered / SAMPLE_DIVISOR)
}

/// The pass's set-up as a level run by [`crate::scope::within`]: the tone
/// on, both PHY clocks on, PBUS in its debug mode and the ten prepare
/// force tests; its take-down the tone off, both clocks off, three restore
/// force tests and the work mode, of known values all.
pub(crate) struct Prepared<
    'a,
    K: oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally + ?Sized,
    R: oer_soc_espressif_esp32s31_hal::system::owner::SharedPhyContext,
> {
    counter: &'a K,
    registers: &'a mut R,
    record: &'a mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
}

impl<
    'a,
    K: oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally + ?Sized,
    R: oer_soc_espressif_esp32s31_hal::system::owner::SharedPhyContext,
> Prepared<'a, K, R>
{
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

    /// The registers and the record, lent to the pass's body.
    pub(crate) fn parts(&mut self) -> (&mut R, &mut crate::record::PhyRecord) {
        (self.registers, self.record)
    }
}

impl<
    K: oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally + ?Sized,
    R: oer_soc_espressif_esp32s31_hal::system::owner::SharedPhyContext,
> crate::scope::Level for Prepared<'_, K, R>
{
    /// The tone, the clocks and the debug mode, which cannot fail; then
    /// the ten force tests, the first that runs out the set-up's fault.
    type SetUpFault = crate::fault::PhyFault;
    type TakeDownFault = crate::fault::PhyFault;

    fn set_up(&mut self) -> Result<(), Self::SetUpFault> {
        use oer_soc_espressif_esp32s31_hal::radio::phy::pbus;
        crate::hardware::start_phy_calibration_tone(
            self.registers,
            crate::hardware::ToneSelector::Calibration,
            0,
        );
        pbus::configure_rx_clock(self.registers, PhyClockPair::Enabled);
        pbus::configure_tx_clock(self.registers, PhyClockPair::Enabled);
        oer_soc_espressif_family_radio_phy::pbus::configure_debug_mode(&mut pbus::port(
            self.registers,
        ));
        for index in 0..10 {
            crate::analog::pbus::force(
                self.counter,
                self.registers,
                prepare_pbus_transaction(index),
                self.record,
                self.site,
            )?;
        }
        Ok(())
    }

    /// Every write runs; the fault of the first force test that ran out,
    /// none when every one ended, each one that ran out in the record.
    fn take_down(&mut self) -> Result<(), Self::TakeDownFault> {
        use oer_soc_espressif_esp32s31_hal::radio::phy::pbus;
        crate::hardware::stop_phy_calibration_tone(
            self.registers,
            crate::hardware::ToneSelector::Calibration,
            0x28,
        );
        pbus::configure_rx_clock(self.registers, PhyClockPair::Disabled);
        pbus::configure_tx_clock(self.registers, PhyClockPair::Disabled);
        let mut first = Ok(());
        for index in 0..3 {
            if let Err(fault) = crate::analog::pbus::force(
                self.counter,
                self.registers,
                restore_pbus_transaction(index),
                self.record,
                self.site,
            ) {
                first = first.and(Err(fault));
            }
        }
        crate::analog::pbus::work_mode::<K>(self.counter, self.registers);
        first
    }
}

// A settle the procedures spin lies within the spun limit.
const _: () = if (crate::wait::SPUN_SETTLE_MICROS as u64) < CANDIDATE_SETTLE_MICROS {
    panic!("the spun limit holds a candidate's settle");
};
