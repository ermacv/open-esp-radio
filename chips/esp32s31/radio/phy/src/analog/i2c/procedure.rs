//! The RF-init prefix's analog procedures, whole: the analog supply's
//! opening and its SDM poll, the configuration operations over the HAL's
//! command tables, the ADC rate, the RC calibration and the charge pump
//! calibration. Each bus call is one transaction of the analog bus, each of
//! its waits an observation settle of its own; one that runs out writes the
//! record at the caller's site and ends the procedure with
//! [`PhyFault::AnalogBus`].
//!
//! SOURCE: the pinned archive's `phy_open_i2c_xpd_new` over rev0 ROM
//! `phy_wait_i2c_sdm_stable`, `phy_adc_rate_set`, `phy_get_rc_dout`,
//! `phy_filter_dcap_set`, `phy_i2c_init1` and `phy_rfpll_chgp_cal`.

use oer_chips_esp32s31_hal::{
    radio::phy::i2c::{PhyAdcRate, PhyI2cConfigurationOperation, RoutedCommand},
    system::owner::SharedPhyAccess,
};
use oer_portable_clock::Timer;
use oer_portable_settle::{SettleCounter, SettleLimit};
#[cfg(test)]
use oer_portable_time::Duration;

use super::{
    Byte, FieldValue, FilterDcapParameters, PHY_I2C_SDM_STABLE_VALUE, PhyRfInitParameterSnapshot,
    RfpllChargePumpOutcome, RoutedField, analog_i2c, read_byte, read_field, write_byte,
    write_field,
};
use crate::{
    executor::wait::{
        Kind, PhyShortDelay, PhyWaitRefused, Polled, WaitTally, delay,
        poll::{poll_ended, poll_started},
    },
    fault::PhyFault,
    record::{PhyRecord, Transaction, WaitSite},
};

/// The SDM byte whose value says the analog supply has settled.
const SDM_SAMPLE: Byte = routed_byte!(analog_i2c::sdm::update_enable::UPDATE_ENABLE.address());

/// The SDM poll's samples, each one byte read: a hold follows every sample
/// that is not stable, so a run that never sees the value tries for at
/// least `SDM_SAMPLES` holds, the vendor's bound in time.
///
/// SOURCE: rev0 ROM `phy_wait_i2c_sdm_stable` gives up once the MAC's
/// microsecond counter shows more than 9 999 µs since the pulse.
pub(crate) const SDM_SAMPLES: u32 = 500;
/// The hold after an unstable sample: the observation settle's length.
const SDM_HOLD_MICROS: u64 = crate::executor::wait::poll::OBSERVATION_MICROS;
const SDM_HOLD: SettleLimit = oer_portable_settle::SettleLimit::constant::<SDM_HOLD_MICROS>();
const _: () = {
    if (SDM_SAMPLES as u64) * SDM_HOLD_MICROS < 10_000 {
        panic!("a run that never sees the SDM stable tries at least the vendor's 9 999 µs");
    }
};

/// The longest the SDM poll spins: every sample a byte read's two waits
/// and its hold. It is the longest stretch of the prefix's opening and of
/// the retained wake's, held off from the level's other work.
#[cfg(test)]
pub(crate) const OPEN_I2C_POWER_BOUND: Duration = Duration::from_micros(
    SDM_SAMPLES as u64
        * (SDM_HOLD_MICROS
            + super::COMMAND_WAITS * crate::executor::wait::poll::OBSERVATION_MICROS),
);

/// The vendor's delay between the pre-delay registers and the power.
const OPEN_I2C_DELAY_MICROS: u64 = 100;

/// The SDM poll's two ends, both outcomes: the vendor's poll returns
/// silently either way and the prefix goes on.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SdmStability {
    /// A sample showed the stable value.
    Stable,
    /// No sample of the poll showed it; the record keeps the site.
    NotSeen,
}

/// `phy_open_i2c_xpd_new(true)`, whole: the pre-delay registers, the
/// vendor's 100 µs on `timer`, then [`open_i2c_power`].
///
/// # Errors
///
/// The outer error: the timer refused the delay, and nothing after the
/// pre-delay registers ran. The inner: [`PhyFault::AnalogBus`], a sample's
/// wait ran out; the record keeps its byte and `site`.
pub(crate) async fn open_i2c_xpd<
    D: PhyShortDelay,
    T: Timer + SettleCounter + WaitTally + ?Sized,
>(
    timer: &T,
    registers: &mut impl SharedPhyAccess,
    record: &mut PhyRecord,
    site: WaitSite,
) -> Result<Result<SdmStability, PhyFault>, PhyWaitRefused> {
    super::configure_open_i2c_pre_delay(registers);
    // The vendor reads the power word here and writes its tie zero; ours
    // writes nothing, the tie being a write trigger: a stated difference of
    // the pair `cargo vendor-run pair open-i2c-xpd`.
    delay::<D, T>(timer, Kind::Settle, OPEN_I2C_DELAY_MICROS).await?;
    Ok(open_i2c_power::<D, T>(timer, registers, record, site))
}

/// `phy_open_i2c_xpd_new(false)`, whole: the power and its pulse, then the
/// SDM poll (rev0 ROM `phy_wait_i2c_sdm_stable`): [`SDM_SAMPLES`] samples
/// at most, each a byte read, an observation settle's hold after each that
/// is not stable. A poll that never sees the value goes on, as the
/// vendor's does; the record keeps `site`.
///
/// # Errors
///
/// [`PhyFault::AnalogBus`]: a sample's wait ran out; the record keeps its
/// byte and `site`.
pub(crate) fn open_i2c_power<D: PhyShortDelay, K: SettleCounter + WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    record: &mut PhyRecord,
    site: WaitSite,
) -> Result<SdmStability, PhyFault> {
    const {
        if (D::MAX_MICROS as u64) < SDM_HOLD_MICROS {
            panic!("the backend completes the SDM poll's hold");
        }
    }
    // The vendor reads the power word before it writes the tie set, after
    // the RF circuits' power; ours writes the trigger without reading: a
    // stated difference of the pair `cargo vendor-run pair open-i2c-xpd`.
    super::configure_open_i2c_power(registers);
    let started = poll_started(counter);
    let mut reads = 0_u32;
    let mut stability = SdmStability::NotSeen;
    for _ in 0..SDM_SAMPLES {
        reads = reads.saturating_add(1);
        if read_byte(counter, registers, SDM_SAMPLE, record, site)? == PHY_I2C_SDM_STABLE_VALUE {
            stability = SdmStability::Stable;
            break;
        }
        D::settle(counter, SDM_HOLD);
    }
    poll_ended(
        counter,
        Polled::SdmStable,
        started,
        reads,
        stability == SdmStability::Stable,
    );
    if stability == SdmStability::NotSeen {
        record.exhausted(site, Transaction::SdmStable);
    }
    Ok(stability)
}

/// One configuration operation of the HAL's tables, whole: its commands in
/// order, each one bus call. A read's byte is dropped, as the vendor's
/// leaf drops it.
///
/// Each operation runs its own loop over its own commands: one loop over
/// every operation's commands keeps the operation's branch in a register
/// across the bus calls, an indirect jump the image's stack analysis
/// cannot bound.
///
/// # Errors
///
/// [`PhyFault::AnalogBus`]: a command's wait ran out; the commands after it
/// did not run, and the record keeps its byte and `site`.
pub(crate) fn i2c_configuration<K: SettleCounter + WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    operation: PhyI2cConfigurationOperation,
    record: &mut PhyRecord,
    site: WaitSite,
) -> Result<(), PhyFault> {
    use PhyI2cConfigurationOperation as Operation;
    let mut bus = Bus {
        counter,
        registers,
        record,
        site,
    };
    match operation {
        Operation::ConfigureAdcRate(rate) => {
            bus.commands(|index| Operation::ConfigureAdcRate(rate).command(index))
        }
        Operation::BiasRegisters => bus.commands(|index| Operation::BiasRegisters.command(index)),
        Operation::EnableBbpllCalibration => {
            bus.commands(|index| Operation::EnableBbpllCalibration.command(index))
        }
        Operation::FilterDcap(inputs) => {
            bus.commands(|index| Operation::FilterDcap(inputs).command(index))
        }
        Operation::InitializationStageOne(inputs) => {
            bus.commands(|index| Operation::InitializationStageOne(inputs).command(index))
        }
        Operation::RcCalibrationSettings => {
            bus.commands(|index| Operation::RcCalibrationSettings.command(index))
        }
        Operation::Sar2Initialization => {
            bus.commands(|index| Operation::Sar2Initialization.command(index))
        }
    }
}

/// What a configuration operation's commands are run with.
struct Bus<'a, K: ?Sized, R> {
    counter: &'a K,
    registers: &'a mut R,
    record: &'a mut PhyRecord,
    site: WaitSite,
}

impl<K: SettleCounter + WaitTally + ?Sized, R: SharedPhyAccess> Bus<'_, K, R> {
    /// The commands `command` names in order, each one bus call, to the
    /// first `None`.
    fn commands(&mut self, command: impl Fn(u8) -> Option<RoutedCommand>) -> Result<(), PhyFault> {
        let mut index = 0_u8;
        while let Some(command) = command(index) {
            match command {
                RoutedCommand::Read(byte) => {
                    read_byte(self.counter, self.registers, byte, self.record, self.site)?;
                }
                RoutedCommand::Write(byte, value) => {
                    write_byte(
                        self.counter,
                        self.registers,
                        byte,
                        value,
                        self.record,
                        self.site,
                    )?;
                }
                RoutedCommand::Modify(value) => {
                    write_field(self.counter, self.registers, value, self.record, self.site)?;
                }
            }
            index = index.saturating_add(1);
        }
        Ok(())
    }
}

/// The longest a configuration operation waits: a byte's command two
/// observation settles, a field's write four.
#[cfg(test)]
pub(crate) const fn configuration_bound(operation: PhyI2cConfigurationOperation) -> Duration {
    let mut waits = 0_u64;
    let mut index = 0_u8;
    while let Some(command) = operation.command(index) {
        waits += match command {
            RoutedCommand::Read(_) | RoutedCommand::Write(..) => super::COMMAND_WAITS,
            RoutedCommand::Modify(_) => super::FIELD_WRITE_WAITS,
        };
        index += 1;
    }
    Duration::from_micros(waits * crate::executor::wait::poll::OBSERVATION_MICROS)
}

/// The SAR2's initial code, whose zero asks for the SAR2's initialization.
const SAR2_INITIAL_CODE: RoutedField = routed_field!(
    analog_i2c::saradc::adc_sar2_initial_code_high_addr::ADC_SAR2_INITIAL_CODE_HIGH_ADDR
);

/// The charge pump's value byte, the command memory's parameter 0x18e.
///
/// # Errors
///
/// [`PhyFault::AnalogBus`]: a wait ran out; the record keeps its byte and
/// `site`.
pub(crate) fn read_parameter_18e<K: SettleCounter + WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    record: &mut PhyRecord,
    site: WaitSite,
) -> Result<u8, PhyFault> {
    read_byte(counter, registers, CHARGE_PUMP_VALUE_BYTE, record, site)
}

/// The SAR2's initial code, whose zero asks for the SAR2's initialization.
///
/// # Errors
///
/// [`PhyFault::AnalogBus`]: a wait ran out; the record keeps its byte and
/// `site`.
pub(crate) fn read_sar2_initial_code<K: SettleCounter + WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    record: &mut PhyRecord,
    site: WaitSite,
) -> Result<u8, PhyFault> {
    read_field(counter, registers, SAR2_INITIAL_CODE, record, site)
}

/// Rev0 ROM `phy_adc_rate_set`, whole: the rate's analog field, then its
/// two registers.
///
/// # Errors
///
/// [`PhyFault::AnalogBus`]: the field's write ran out; the registers were
/// not written, and the record keeps its byte and `site`.
pub(crate) fn adc_rate<K: SettleCounter + WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    rate: PhyAdcRate,
    record: &mut PhyRecord,
    site: WaitSite,
) -> Result<(), PhyFault> {
    i2c_configuration(
        counter,
        registers,
        PhyI2cConfigurationOperation::ConfigureAdcRate(rate),
        record,
        site,
    )?;
    crate::hardware::configure_phy_adc_rate(registers, rate);
    Ok(())
}

/// Rev0 ROM `phy_filter_dcap_set`, whole: its eighteen byte writes.
///
/// # Errors
///
/// [`PhyFault::AnalogBus`], as [`i2c_configuration`].
pub(crate) fn filter_dcap<K: SettleCounter + WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    parameters: super::FilterDcapParameters,
    record: &mut PhyRecord,
    site: WaitSite,
) -> Result<(), PhyFault> {
    i2c_configuration(
        counter,
        registers,
        PhyI2cConfigurationOperation::FilterDcap(parameters.pac_inputs()),
        record,
        site,
    )
}

/// `phy_i2c_init1`, whole: its twenty-six byte writes.
///
/// # Errors
///
/// [`PhyFault::AnalogBus`], as [`i2c_configuration`].
pub(crate) fn i2c_init1<K: SettleCounter + WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    parameters: PhyRfInitParameterSnapshot,
    record: &mut PhyRecord,
    site: WaitSite,
) -> Result<(), PhyFault> {
    i2c_configuration(
        counter,
        registers,
        PhyI2cConfigurationOperation::InitializationStageOne(
            parameters.pac_initialization_stage_one_inputs(),
        ),
        record,
        site,
    )
}

/// The RC calibration's writes before its delay, in the vendor's order:
/// the dout path, the enable, then the pulse's two edges.
const RC_START: [FieldValue; 4] = [
    routed!(
        analog_i2c::ulp_bod::rc_calibration_dout_path_enable::RC_CALIBRATION_DOUT_PATH_ENABLE,
        1
    ),
    // ROM `phy_get_rc_dout` asserts the RC-calibration enable before the
    // pulse: with it clear the result register stays zero.
    routed!(
        analog_i2c::txrf::rc_calibration_enable::RC_CALIBRATION_ENABLE,
        1
    ),
    routed!(
        analog_i2c::txrf::rc_calibration_enable::RC_CALIBRATION_PULSE,
        0
    ),
    routed!(
        analog_i2c::txrf::rc_calibration_enable::RC_CALIBRATION_PULSE,
        1
    ),
];
const RC_RESULT: RoutedField =
    routed_field!(analog_i2c::txrf::rc_calibration_result::RC_CALIBRATION_RESULT);
/// The RC calibration's writes after its result: the dout path, then the
/// enable.
const RC_END: [FieldValue; 2] = [
    routed!(
        analog_i2c::ulp_bod::rc_calibration_dout_path_enable::RC_CALIBRATION_DOUT_PATH_ENABLE,
        0
    ),
    routed!(
        analog_i2c::txrf::rc_calibration_enable::RC_CALIBRATION_ENABLE,
        0
    ),
];
/// The vendor's delay between the pulse and the result.
const RC_DELAY_MICROS: u64 = 100;

/// The longest the RC calibration spins: its six field writes and its read.
#[cfg(test)]
pub(crate) const RC_CALIBRATION_BOUND: Duration = Duration::from_micros(
    (6 * super::FIELD_WRITE_WAITS + super::COMMAND_WAITS)
        * crate::executor::wait::poll::OBSERVATION_MICROS,
);

/// The RC calibration's result and the five filter-DCAP codes it gives:
/// made only by [`rc_calibration`], so holding one is the proof that the
/// calibration ran. Six bytes, by value.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RcCalibration {
    result: u8,
    filter_dcap: FilterDcapParameters,
}

impl RcCalibration {
    /// The place's value before a calibration: the vendor's initial data,
    /// all zero.
    pub(crate) const UNMEASURED: Self = Self {
        result: 0,
        filter_dcap: FilterDcapParameters::new(0, 0, 0, 0, 0),
    };

    /// Derive the five filter-DCAP codes from one RC-calibration result.
    ///
    /// SOURCE(esp32s31): rev0 ROM `phy_rc_cal` computes each code as
    /// `82 * (result + 56) / (10 * divisor) - 8` (the auxiliary codes as
    /// `0x334 * (result + 56) / (104 * divisor) - 8`) and saturates it, after
    /// bounding a result above 45 to 50. `libphy.a[phy_init.o]::phy_rc_cal_init`
    /// passes the divisor, bound and auxiliary byte arrays retained below.
    /// The two primary divisors are 20 and 40, equal to the 20 and 40 MHz
    /// Wi-Fi channel widths, and a code falls as its divisor rises; these
    /// bodies do not establish the bandwidth each code produces.
    const fn from_result(result: u8) -> Self {
        // `phy_rc_cal_init`'s arrays as the divisors and bounds of each code:
        // the primary divisors 0x14 and 0x28 (times 10), the auxiliary
        // 0x24, 0x28 and 0x20 (times 104; its third, 0x16, feeds no code),
        // the bounds 0x28, 0x14, 0x1e and 0x14.
        const PRIMARY_20: i32 = 0x14 * 10;
        const PRIMARY_40: i32 = 0x28 * 10;
        const AUX_0: i32 = 0x24 * 104;
        const AUX_1: i32 = 0x28 * 104;
        const AUX_3: i32 = 0x20 * 104;
        const fn saturate(value: i32, upper: u8, lower: u8) -> u8 {
            if value < lower as i32 {
                lower
            } else if value > upper as i32 {
                upper
            } else {
                value as u8
            }
        }
        // The ROM's arithmetic is 32-bit and wraps; with a base of at most
        // 106 no step of it does.
        let bounded = if result > 45 { 50 } else { result };
        let base = (bounded as i32).wrapping_add(56);
        let primary = base.wrapping_mul(82);
        let auxiliary = base.wrapping_mul(0x334);
        let codes = [
            saturate((primary / PRIMARY_20).wrapping_sub(8), 0x28, 2),
            saturate((primary / PRIMARY_40).wrapping_sub(8), 0x14, 2),
            saturate((auxiliary / AUX_0).wrapping_sub(8), 0x1e, 0),
            saturate((auxiliary / AUX_1).wrapping_sub(8), 0x14, 0),
            saturate((auxiliary / AUX_3).wrapping_sub(8), 0x14, 0),
        ];
        let [c0, c1, c2, c3, c4] = codes;
        Self {
            result,
            filter_dcap: FilterDcapParameters::new(c0, c1, c2, c3, c4),
        }
    }

    /// A calibration of `result`, for the tests of its readers.
    #[cfg(test)]
    pub(crate) const fn of(result: u8) -> Self {
        Self::from_result(result)
    }

    /// A calibration whose codes are `filter_dcap`, for the tests of the
    /// codes' readers.
    #[cfg(test)]
    pub(crate) const fn with_filter_dcap(filter_dcap: FilterDcapParameters) -> Self {
        Self {
            result: 0,
            filter_dcap,
        }
    }

    /// The RC calibration's raw result.
    pub const fn result(self) -> u8 {
        self.result
    }

    /// The five filter-DCAP codes.
    pub const fn filter_dcap(self) -> FilterDcapParameters {
        self.filter_dcap
    }
}

/// Rev0 ROM `phy_get_rc_dout`, whole: the start's four writes, the
/// vendor's 100 µs on `timer`, the result's read, the end's two writes,
/// and `phy_rc_cal`'s codes derived from the result.
///
/// # Errors
///
/// The outer error: the timer refused the delay, after the start's writes.
/// The inner: [`PhyFault::AnalogBus`], a wait ran out; the record keeps its
/// byte and `site`.
pub(crate) async fn rc_calibration<
    D: PhyShortDelay,
    T: Timer + SettleCounter + WaitTally + ?Sized,
>(
    timer: &T,
    registers: &mut impl SharedPhyAccess,
    record: &mut PhyRecord,
    site: WaitSite,
) -> Result<Result<RcCalibration, PhyFault>, PhyWaitRefused> {
    for value in RC_START {
        if let Err(fault) = write_field(timer, registers, value, record, site) {
            return Ok(Err(fault));
        }
    }
    delay::<D, T>(timer, Kind::Settle, RC_DELAY_MICROS).await?;
    Ok(rc_result(timer, registers, record, site).map(RcCalibration::from_result))
}

/// The RC calibration's tail: its result read, then the end's writes.
fn rc_result<K: SettleCounter + WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    record: &mut PhyRecord,
    site: WaitSite,
) -> Result<u8, PhyFault> {
    let result = read_field(counter, registers, RC_RESULT, record, site)?;
    for value in RC_END {
        write_field(counter, registers, value, record, site)?;
    }
    Ok(result)
}

/// The charge pump calibration's start: its enable cleared, then the
/// pulse's two edges.
const CHARGE_PUMP_START: [FieldValue; 3] = [
    routed!(
        analog_i2c::rfpll::charge_pump_calibration_enable::CHARGE_PUMP_CALIBRATION_ENABLE,
        0
    ),
    routed!(
        analog_i2c::rfpll::charge_pump_calibration_enable::CHARGE_PUMP_CALIBRATION_PULSE,
        0
    ),
    routed!(
        analog_i2c::rfpll::charge_pump_calibration_enable::CHARGE_PUMP_CALIBRATION_PULSE,
        1
    ),
];
const CHARGE_PUMP_LOCK: RoutedField =
    routed_field!(analog_i2c::rfpll::charge_pump_lock_status::CHARGE_PUMP_LOCK_STATUS);
const CHARGE_PUMP_RESULT: RoutedField =
    routed_field!(analog_i2c::rfpll::charge_pump_lock_status::CHARGE_PUMP_RESULT);
const CHARGE_PUMP_ENABLE: FieldValue = routed!(
    analog_i2c::rfpll::charge_pump_calibration_enable::CHARGE_PUMP_CALIBRATION_ENABLE,
    1
);
const CHARGE_PUMP_VALUE: RoutedField =
    routed_field!(analog_i2c::rfpll::charge_pump_calibration_enable::CHARGE_PUMP_VALUE);
const CHARGE_PUMP_VALUE_BYTE: Byte =
    routed_byte!(analog_i2c::rfpll::charge_pump_calibration_enable::CHARGE_PUMP_VALUE.address());

/// `phy_rfpll_chgp_cal`'s lock reads, each after its settle.
pub(crate) const CHARGE_PUMP_LOCK_ATTEMPTS: u32 = 100;
/// `phy_rfpll_chgp_cal`'s delay before each lock read.
const CHARGE_PUMP_SETTLE_MICROS: u64 = 20;
const CHARGE_PUMP_SETTLE: SettleLimit =
    oer_portable_settle::SettleLimit::constant::<CHARGE_PUMP_SETTLE_MICROS>();

/// The longest the charge pump calibration spins: every lock settle, and
/// every wait of the bus: the start's three field writes, the lock reads,
/// the result's read, the enable's and the value's field writes and the
/// final byte read.
#[cfg(test)]
pub(crate) const CHARGE_PUMP_BOUND: Duration = Duration::from_micros(
    CHARGE_PUMP_LOCK_ATTEMPTS as u64 * CHARGE_PUMP_SETTLE_MICROS
        + ((3 + 2) * super::FIELD_WRITE_WAITS
            + (CHARGE_PUMP_LOCK_ATTEMPTS as u64 + 2) * super::COMMAND_WAITS)
            * crate::executor::wait::poll::OBSERVATION_MICROS,
);

/// The charge pump's value from the calibration's result: `v · 7 / 6 + 9`,
/// at most the field's `0x1f`.
const fn adjusted_charge_pump(result: u8) -> FieldValue {
    // The value is at most 0x1f and the field is bits 4:0 of its byte: the
    // byte is the field's value in place.
    const {
        let (msb, lsb) =
            analog_i2c::rfpll::charge_pump_calibration_enable::CHARGE_PUMP_VALUE.bit_range();
        if msb != 4 || lsb != 0 {
            panic!("the adjusted charge-pump value fills its five-bit field");
        }
    };
    // The ROM's 16-bit arithmetic: at most 255 · 7 / 6 + 9, no wrap.
    let scaled = ((result as u16).wrapping_mul(7) / 6).wrapping_add(9);
    let adjusted = if scaled > 0x1f { 0x1f } else { scaled as u8 };
    CHARGE_PUMP_VALUE.value_in(adjusted)
}

/// Rev0 ROM `phy_rfpll_chgp_cal`, whole: the start's writes, the lock poll
/// (100 × 20 µs), the result's read, the adjusted value written behind its
/// enable, and the value's byte read back, the parameter the command memory
/// takes. A lock not seen goes on, as the vendor's does after its print:
/// the outcome says so, and the record keeps `site`.
///
/// # Errors
///
/// [`PhyFault::AnalogBus`]: a wait ran out; the record keeps its byte and
/// `site`.
pub(crate) fn rfpll_charge_pump<D: PhyShortDelay, K: SettleCounter + WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    record: &mut PhyRecord,
    site: WaitSite,
) -> Result<RfpllChargePumpOutcome, PhyFault> {
    const {
        if (D::MAX_MICROS as u64) < CHARGE_PUMP_SETTLE_MICROS {
            panic!("the backend completes the charge pump's twenty-microsecond settle");
        }
    }
    for value in CHARGE_PUMP_START {
        write_field(counter, registers, value, record, site)?;
    }
    let started = poll_started(counter);
    let mut reads = 0_u32;
    let mut lock_observed = false;
    for _ in 0..CHARGE_PUMP_LOCK_ATTEMPTS {
        D::settle(counter, CHARGE_PUMP_SETTLE);
        reads = reads.saturating_add(1);
        if read_field(counter, registers, CHARGE_PUMP_LOCK, record, site)? != 0 {
            lock_observed = true;
            break;
        }
    }
    poll_ended(
        counter,
        Polled::ChargePumpLock,
        started,
        reads,
        lock_observed,
    );
    if !lock_observed {
        record.exhausted(site, Transaction::ChargePumpLock);
    }
    let result = read_field(counter, registers, CHARGE_PUMP_RESULT, record, site)?;
    write_field(counter, registers, CHARGE_PUMP_ENABLE, record, site)?;
    write_field(
        counter,
        registers,
        adjusted_charge_pump(result),
        record,
        site,
    )?;
    let parameter_18e = read_byte(counter, registers, CHARGE_PUMP_VALUE_BYTE, record, site)?;
    Ok(RfpllChargePumpOutcome {
        parameter_18e,
        lock_observed,
    })
}

/// Which call of the vendor's `phy_open_i2c_xpd_new` a caller makes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OpenI2c {
    /// `phy_open_i2c_xpd_new(true)`, the registration's: the pre-delay
    /// registers, the 100 µs, then the power.
    WithDelay,
    /// `phy_open_i2c_xpd_new(false)`, the wake's: the power alone.
    PowerOnly,
}

/// `phy_open_i2c_xpd_new` over the HAL, its record `state`'s: the opening
/// a comparison pairs with the vendor's function.
///
/// # Errors
///
/// The outer error: the timer refused the delay. The inner: a sample's
/// wait ran out; the record keeps its byte.
pub async fn open_i2c_xpd_with_hal<
    D: PhyShortDelay,
    T: Timer + SettleCounter + WaitTally + ?Sized,
>(
    timer: &T,
    registers: &mut impl SharedPhyAccess,
    state: &mut crate::PhyState,
    call: OpenI2c,
) -> Result<Result<SdmStability, PhyFault>, PhyWaitRefused> {
    let record = state.record_mut();
    match call {
        OpenI2c::WithDelay => {
            open_i2c_xpd::<D, T>(timer, registers, record, WaitSite::ColdOpenI2c).await
        }
        OpenI2c::PowerOnly => Ok(open_i2c_power::<D, T>(
            timer,
            registers,
            record,
            WaitSite::WakeOpenI2c,
        )),
    }
}
