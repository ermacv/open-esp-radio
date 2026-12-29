//! The crystal-duty calibration, `phy_xtal_duty_cal_init(0)`, as one plain
//! procedure: two passes, each a set-up, a search of 24 candidates by the
//! received signal's power and the set-up's take-down.
//!
//! Reference: `libphy.a[phy_rx_cal.o]::phy_xtal_duty_cal`. The cold caller
//! passes `debug = 0`, so both vendor `phy_printf` branches are dead and are
//! absent here.

use oer_ip_espressif_fe_block::pbus::PhyClockPair;

use crate::{analog::rfpll::RfpllFrequencyRequest, fault::PhyFault, rx::signal_power::SignalPower};
use oer_ip_espressif_fe_block::{
    pbus::{ForceTest, PbusPoint},
    registers::pbus_command::{Path as PbusPath, Selector},
};

/// A crystal duty: the byte the analog bus takes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CrystalDuty(u8);

impl CrystalDuty {
    /// Before a calibration, the vendor's initial data.
    pub(crate) const ZERO: Self = Self(0);

    /// The byte.
    pub const fn get(self) -> u8 {
        self.0
    }

    /// The duty `duty`, for a test.
    #[cfg(test)]
    pub(crate) const fn of(duty: u8) -> Self {
        Self(duty)
    }

    /// The candidate `offset` above this first one.
    const fn above(self, offset: u8) -> Self {
        Self(self.0.wrapping_add(offset))
    }
}

/// The duties of the calibration: what the two passes found for the frequency table's bands.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CrystalDuties {
    /// The low pass's: the middle band's.
    pub middle: CrystalDuty,
    /// The high pass's: the other frequencies'.
    pub outer: CrystalDuty,
}

impl CrystalDuties {
    /// Before a calibration, the vendor's initial data.
    pub(crate) const ZERO: Self = Self {
        middle: CrystalDuty::ZERO,
        outer: CrystalDuty::ZERO,
    };

    /// MEASURE: middle, outer; the duty that stood there; then of each pass the least candidate searched, the
    /// greatest and how many there were.
    pub fn bytes(self) -> [u8; 9] {
        let [stood, a, b, c, d, e, f] = [0, 1, 2, 3, 4, 5, 6].map(|at: usize| {
            TRIAL.get(at).map_or(0, |word| {
                word.load(core::sync::atomic::Ordering::SeqCst) as u8
            })
        });
        [self.middle.0, self.outer.0, stood, a, b, c, d, e, f]
    }
}

/// The duty that every search begins at: what stands in the hardware behind a power cycle.
///
/// The vendor begins at what stands there, which is the outer duty that the calibration before it chose. The power has
/// several lows, and a window of 24 round a poor one holds no better, so each calibration stayed where
/// the last one ended: 12 warm registrations in a row chose 28 to 30 for the outer band, where the power is 2.5 dB above what the
/// first behind a power cycle chose, on the same curve (SOURCE:
/// HW_S31_CRYSTAL_DUTY_POWERS_20261229). From here each registration searches as the vendor's
/// first does: a stated difference of the pair `cargo vendor-run pair crystal-duty`.
const SEARCH_FROM: CrystalDuty = CrystalDuty(63);
/// MEASURE (762/3, not for a merge).
static TRIAL: [core::sync::atomic::AtomicU32; 7] =
    [const { core::sync::atomic::AtomicU32::new(0) }; 7];
fn trial(at: usize, value: u8) {
    if let Some(word) = TRIAL.get(at) {
        word.store(value.into(), core::sync::atomic::Ordering::SeqCst);
    }
}
/// The candidates a pass searches.
const CANDIDATE_COUNT: u8 = 24;
/// The first of them: a duty above 47 begins as many below itself.
///
/// SOURCE: libphy `phy_xtal_duty_cal`.
const FIRST_CANDIDATE: CrystalDuty = CrystalDuty(SEARCH_FROM.0 - CANDIDATE_COUNT);
const INITIAL_SAMPLE_COUNT: u8 = 4;
/// The samples' count as the divisor of their mean: a nonzero constant.
const SAMPLE_DIVISOR: i64 = INITIAL_SAMPLE_COUNT as i64;
const SIGNAL_POWER_WINDOW: crate::calibration::estimator::BinaryWindow =
    crate::calibration::estimator::BinaryWindow::constant::<12>();

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct XtalDutySearchOutcome {
    searched: (u8, u8, u8),
    pub best_candidate: CrystalDuty,
    pub best_filtered_power: SignalPower,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct XtalDutyCalibrationParameters {
    /// Middle-band duty restored after each measurement pass.
    pub restore_duty: CrystalDuty,
}

/// The cold calibration's first pass: it restores the middle duty the
/// vendor's state holds before any pass, its initial 0; the second pass
/// restores the first's best.
///
/// SOURCE: `phy_param[0x19f]`, 0 in the initial data
/// (BLOB_LIBPHY_PHY_PARAM_INITIAL_20261223); no build runs a crystal-duty
/// calibration before the cold one.
pub const FIRST_PASS: XtalDutyCalibrationParameters = XtalDutyCalibrationParameters {
    restore_duty: CrystalDuty::ZERO,
};

/// The set-up's: the receive path on but its last, then the loopback's.
///
/// SOURCE: libphy `phy_xtal_duty_cal`.
const PREPARE_FORCES: [ForceTest; 10] = {
    let [first, second, third, fourth, fifth, sixth, _] = crate::analog::pbus::RX_ON;
    [
        first,
        second,
        third,
        fourth,
        fifth,
        sixth,
        ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::Second), 0xf0),
        ForceTest::new(PbusPoint::new(Selector::Rfrx, PbusPath::First), 0x43),
        ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::First), 0x38),
        ForceTest::new(PbusPoint::new(Selector::Bb, PbusPath::First), 0x189),
    ]
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct XtalDutyPassOutcome {
    pub frequency: crate::analog::rfpll::SynthesizerFrequency,
    pub best_candidate: CrystalDuty,
    pub best_filtered_power: SignalPower,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct XtalDutyCalibrationOutcome {
    pub low_frequency: XtalDutyPassOutcome,
    pub high_frequency: XtalDutyPassOutcome,
}

impl XtalDutyCalibrationOutcome {
    /// The two duties found.
    pub(crate) const fn duties(self) -> CrystalDuties {
        CrystalDuties {
            middle: self.low_frequency.best_candidate,
            outer: self.high_frequency.best_candidate,
        }
    }
}

/// The candidate byte the search writes and the pass restores.
const DUTY: crate::analog::i2c::Byte =
    routed_byte!(crate::analog::i2c::analog_i2c::ulp_bod::xtal_duty_candidate::ADDRESS);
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
pub(crate) const CANDIDATE_SETTLE: oer_portable_time_contracts_settle::SettleLimit =
    oer_portable_time_contracts_settle::SettleLimit::constant::<20>();

/// The crystal-duty calibration, whole: pinned libphy
/// `phy_xtal_duty_cal_init(0)`, but for his read of the duty that stands there
/// ([`SEARCH_FROM`]). The path off, then the low pass and the high pass, the high pass restoring the low
/// pass's best candidate. The direct frequency's waits are written to the
/// record at [`crate::record::WaitSite::CrystalDutyFrequency`], every
/// other at `site`.
///
/// # Errors
///
/// The first fault of a bus command, a force test, the direct frequency,
/// the RX DCO's estimate or a measurement; the pass's take-down has run.
pub fn crystal_duty<
    K: oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl oer_soc_espressif_esp32s31_hal::system::owner::SharedPhyContext,
    parameter: XtalDutyCalibrationParameters,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<XtalDutyCalibrationOutcome, PhyFault> {
    let [low, high] = PASS_FREQUENCIES;
    let stood = crate::analog::i2c::read_field(
        counter,
        registers,
        routed_field!(
            crate::analog::i2c::analog_i2c::ulp_bod::xtal_duty_initial::XTAL_DUTY_INITIAL
        ),
        record,
        site,
    )?;
    trial(0, stood);
    crate::analog::i2c::write_field(counter, registers, PATH_OFF, record, site)?;
    let low_frequency = pass::<K>(counter, registers, low, parameter, record, site)?;
    let high_frequency = pass::<K>(
        counter,
        registers,
        high,
        XtalDutyCalibrationParameters {
            restore_duty: low_frequency.best_candidate,
        },
        record,
        site,
    )?;
    Ok(XtalDutyCalibrationOutcome {
        low_frequency,
        high_frequency,
    })
}

/// One pass of libphy `phy_xtal_duty_cal` at `frequency`: the path
/// off, the search's beginning ([`SEARCH_FROM`]), the direct frequency five codes below, the
/// set-up ([`Prepared`]), the search, the restored duty and the set-up's
/// take-down.
fn pass<K: oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl oer_soc_espressif_esp32s31_hal::system::owner::SharedPhyContext,
    frequency: crate::analog::rfpll::SynthesizerFrequency,
    parameter: XtalDutyCalibrationParameters,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<XtalDutyPassOutcome, PhyFault> {
    crate::analog::i2c::write_field(counter, registers, PATH_OFF, record, site)?;
    crate::analog::i2c::write_byte(counter, registers, DUTY, SEARCH_FROM.get(), record, site)?;
    crate::analog::rfpll::set_frequency::<K>(
        counter,
        registers,
        RfpllFrequencyRequest {
            frequency: frequency.channel_step_below(),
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
                    crate::rx::dc_offset::SearchedReceiveDcPair::UNSET,
                    record,
                    site,
                )
            },
        )?;
        let search = search::<K>(counter, registers, record, site)?;
        let (least, greatest, count) = search.searched;
        let at = if frequency == PASS_FREQUENCIES[0] {
            1
        } else {
            4
        };
        trial(at, least);
        trial(at + 1, greatest);
        trial(at + 2, count);
        crate::analog::i2c::write_byte(
            counter,
            registers,
            DUTY,
            parameter.restore_duty.get(),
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

/// The candidate search: each candidate written, its settle, then its
/// filtered power; the lowest power wins, the first of equals.
fn search<
    K: oer_portable_time_contracts_settle::SettleCounter + crate::wait::WaitTally + ?Sized,
>(
    counter: &K,
    registers: &mut impl oer_soc_espressif_esp32s31_hal::system::owner::SharedPhyContext,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<XtalDutySearchOutcome, PhyFault> {
    let first = FIRST_CANDIDATE;
    let mut best = XtalDutySearchOutcome {
        searched: (first.0, first.0, 1),
        best_candidate: first,
        best_filtered_power: candidate_power::<K>(counter, registers, first, record, site)?,
    };
    for offset in 1..CANDIDATE_COUNT {
        let candidate = first.above(offset);
        let (least, greatest, count) = best.searched;
        best.searched = (least.min(candidate.0), greatest.max(candidate.0), count + 1);
        let power = candidate_power::<K>(counter, registers, candidate, record, site)?;
        if power < best.best_filtered_power {
            best = XtalDutySearchOutcome {
                searched: best.searched,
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
    candidate: CrystalDuty,
    record: &mut crate::record::PhyRecord,
    site: crate::record::WaitSite,
) -> Result<SignalPower, PhyFault> {
    crate::analog::i2c::write_byte(counter, registers, DUTY, candidate.get(), record, site)?;
    crate::wait::short_settle(counter, CANDIDATE_SETTLE);
    let mut measure = |registers: &mut _| {
        crate::rx::signal_power::signal_power::<K>(
            counter,
            registers,
            SIGNAL_POWER_WINDOW,
            record,
            site,
        )
        .map(SignalPower::get)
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
    Ok(SignalPower::new(filtered / SAMPLE_DIVISOR))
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
        crate::hardware::start_phy_calibration_tone(
            self.registers,
            crate::hardware::ToneSelector::Calibration,
            crate::tx::calibration::ToneAttenuation::ZERO,
        );
        oer_soc_espressif_esp32s31_hal::radio::phy::pbus(self.registers)
            .set_rx_clock_pair(PhyClockPair::Enabled);
        oer_soc_espressif_esp32s31_hal::radio::phy::pbus(self.registers)
            .set_tx_clock_pair(PhyClockPair::Enabled);
        crate::analog::pbus::debug_mode(self.registers);
        for command in PREPARE_FORCES {
            crate::analog::pbus::force(
                self.counter,
                self.registers,
                command,
                self.record,
                self.site,
            )?;
        }
        Ok(())
    }

    /// Every write runs; the fault of the first force test that ran out,
    /// none when every one ended, each one that ran out in the record.
    fn take_down(&mut self) -> Result<(), Self::TakeDownFault> {
        crate::hardware::stop_phy_calibration_tone(
            self.registers,
            crate::hardware::ToneSelector::Calibration,
            crate::tx::calibration::ToneAttenuation::from_quarters(0x28),
        );
        oer_soc_espressif_esp32s31_hal::radio::phy::pbus(self.registers)
            .set_rx_clock_pair(PhyClockPair::Disabled);
        oer_soc_espressif_esp32s31_hal::radio::phy::pbus(self.registers)
            .set_tx_clock_pair(PhyClockPair::Disabled);
        let mut first = Ok(());
        for command in crate::analog::pbus::RX_OFF {
            if let Err(fault) = crate::analog::pbus::force(
                self.counter,
                self.registers,
                command,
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
