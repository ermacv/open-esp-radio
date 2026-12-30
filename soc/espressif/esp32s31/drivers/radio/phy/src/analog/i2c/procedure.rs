//! The RF-init prefix's analog procedures, whole: the analog supply's
//! opening and its SDM poll, the writes of the lists of [`super::settings`], the ADC rate, the RC calibration and the charge pump
//! calibration. Each bus call is one transaction of the analog bus, each of
//! its waits an observation settle of its own; one that runs out writes the
//! record at the caller's site and ends the procedure with
//! [`PhyFault`].
//!
//! SOURCE: the pinned archive's `phy_open_i2c_xpd_new` over rev0 ROM
//! `phy_wait_i2c_sdm_stable`, `phy_adc_rate_set`, `phy_get_rc_dout`,
//! `phy_filter_dcap_set`, `phy_i2c_init1` and `phy_rfpll_chgp_cal`.

use crate::registers::access::SharedPhyAccess;
use analog_i2c::bbpll::rstb_div_adc::AdcRateConfiguration;
use oer_ip_espressif_fe_block::front_end::AdcRate as PhyAdcRate;
use oer_portable_time_contracts_clock::Timer;
use oer_portable_time_contracts_settle::{SettleCounter, SettleLimit};
use oer_portable_time_values::Duration;

use super::{
    Byte, ChargePumpByte, FieldValue, FilterCode, FilterCodes, PHY_I2C_SDM_STABLE_VALUE,
    PhyRfInitParameterSnapshot, RfpllChargePumpOutcome, RoutedField, analog_i2c, read_byte,
    read_field, settings, write_byte, write_field,
};
use crate::{
    fault::PhyFault,
    record::{PhyRecord, Transaction, WaitSite},
    wait::{
        Polled, WaitTally, delay,
        poll::{BoundedPoll, Holds},
    },
};

/// The SDM byte whose value says the analog supply has settled.
const SDM_SAMPLE: Byte = routed_byte!(analog_i2c::sdm::update_enable::UPDATE_ENABLE.address());

/// The SDM's poll: five hundred samples, each one byte read, an observation settle's
/// length held after each that is not stable. A run that never sees the value tries for
/// at least the holds, the vendor's bound in time.
///
/// SOURCE: rev0 ROM `phy_wait_i2c_sdm_stable` gives up once the MAC's
/// microsecond counter shows more than 9 999 µs since the pulse.
const SDM_POLL: BoundedPoll =
    BoundedPoll::constant::<500>(crate::wait::poll::OBSERVATION, Holds::After);
const _: () = {
    if SDM_POLL
        .longest()
        .is_shorter_than(Duration::from_micros(10_000))
    {
        panic!("a run that never sees the SDM stable tries at least the vendor's 9 999 µs");
    }
};

/// The vendor's delay between the pre-delay registers and the power.
const OPEN_I2C_DELAY: Duration = Duration::from_micros(100);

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
/// [`PhyFault`]: a sample's wait ran out; the record keeps its byte and `site`.
pub async fn open_i2c_xpd<T: Timer + SettleCounter + WaitTally + ?Sized>(
    timer: &T,
    registers: &mut impl SharedPhyAccess,
    record: &mut PhyRecord,
    site: WaitSite,
) -> Result<SdmStability, PhyFault> {
    super::configure_open_i2c_pre_delay(registers);
    // The vendor reads the power word here and writes its tie zero; ours
    // writes nothing, the tie being a write trigger: a stated difference of
    // the pair `cargo vendor-run pair open-i2c-xpd`.
    delay::<T>(timer, OPEN_I2C_DELAY).await;
    open_i2c_power::<T>(timer, registers, record, site)
}

/// `phy_open_i2c_xpd_new(false)`, whole: the power and its pulse, then the
/// SDM poll (rev0 ROM `phy_wait_i2c_sdm_stable`): [`SDM_POLL`], five hundred samples
/// at most, each a byte read, an observation settle's hold after each that
/// is not stable. A poll that never sees the value goes on, as the
/// vendor's does; the record keeps `site`.
///
/// # Its stretch
///
/// The longest stretch of the wake that opens it: 10 ms of the poll's 500
/// holds of 20 µs, each with its read, over what a wake takes with the value
/// seen, 373 µs at most as measured (HW_S31_PHY_STRETCHES_20261222). The
/// opening alone was not measured, nor the time of 500 reads. A read whose
/// wait runs out ends it.
///
/// # Errors
///
/// [`PhyFault`]: a sample's wait ran out; the record keeps its
/// byte and `site`.
pub fn open_i2c_power<K: SettleCounter + WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    record: &mut PhyRecord,
    site: WaitSite,
) -> Result<SdmStability, PhyFault> {
    // The vendor reads the power word before it writes the tie set, after
    // the RF circuits' power; ours writes the trigger without reading: a
    // stated difference of the pair `cargo vendor-run pair open-i2c-xpd`.
    let begun = crate::measure::begins(counter);
    let bound = crate::measure::take(crate::measure::ASK_BOUND);
    let mut reads = 0;
    super::configure_open_i2c_power(registers);
    let sampled = SDM_POLL.tallied(counter, Polled::SdmStable, || {
        let read = read_byte(counter, registers, SDM_SAMPLE, record, site)?;
        reads += 1;
        Ok::<_, PhyFault>((read == PHY_I2C_SDM_STABLE_VALUE && !bound).then_some(()))
    })?;
    let kind = if bound {
        crate::measure::set(crate::measure::BOUND_READS, reads);
        crate::measure::SUPPLY_BOUND
    } else {
        crate::measure::SUPPLY
    };
    crate::measure::ends(counter, kind, begun);
    let stability = match sampled.seen() {
        crate::wait::Seen::Ready => SdmStability::Stable,
        crate::wait::Seen::NotReady => SdmStability::NotSeen,
    };
    if stability == SdmStability::NotSeen {
        record.exhausted(site, Transaction::SdmStable);
    }
    Ok(stability)
}

/// The bytes of `settings` written whole in order, each one bus call.
///
/// # Errors
///
/// [`PhyFault`]: a write's wait ran out; the writes after it did not run,
/// and the record keeps its byte and `site`.
fn write_settings<K: SettleCounter + WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    settings: impl IntoIterator<Item = (Byte, u8)>,
    record: &mut PhyRecord,
    site: WaitSite,
) -> Result<(), PhyFault> {
    for (byte, value) in settings {
        write_byte(counter, registers, byte, value, record, site)?;
    }
    Ok(())
}

/// The two bias bytes ([`settings::BIAS`]).
///
/// # Errors
///
/// [`PhyFault`]: a write's wait ran out; the writes after it did not run,
/// and the record keeps its byte and `site`.
pub(crate) fn bias_registers<K: SettleCounter + WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    record: &mut PhyRecord,
    site: WaitSite,
) -> Result<(), PhyFault> {
    let bias = settings::BIAS
        .into_iter()
        .map(settings::Setting::<u8>::held);
    write_settings(counter, registers, bias, record, site)
}

/// The BBPLL's byte that carries the ADC's rate.
const ADC_RATE: RoutedField<AdcRateConfiguration> =
    routed_field!(analog_i2c::bbpll::rstb_div_adc::ADC_RATE_CONFIGURATION);

/// The BBPLL's calibration: the ADC's rate field cleared, its byte read and
/// dropped, as the vendor drops it.
///
/// # Errors
///
/// [`PhyFault`]: a write's wait ran out; the writes after it did not run,
/// and the record keeps its byte and `site`.
pub(crate) fn enable_bbpll_calibration<K: SettleCounter + WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    record: &mut PhyRecord,
    site: WaitSite,
) -> Result<(), PhyFault> {
    // The vendor clears the field: code 0, the model's `High`.
    const CLEARED: FieldValue = ADC_RATE.place(AdcRateConfiguration::High.code());
    write_field(counter, registers, CLEARED, record, site)?;
    read_byte(counter, registers, ADC_RATE.address(), record, site).map(|_| ())
}

/// The RC calibration's settings before it runs.
const RC_SETTINGS: [FieldValue; 3] = [
    routed!(analog_i2c::txrf::rc_configuration_0::RC_CONFIGURATION_0, 3),
    routed!(analog_i2c::txrf::rc_configuration_1::RC_CONFIGURATION_1, 1),
    routed!(
        analog_i2c::txrf::rc_calibration_enable::RC_CONFIGURATION_2,
        9
    ),
];

/// The RC calibration's settings, three fields.
///
/// # Errors
///
/// [`PhyFault`]: a write's wait ran out; the writes after it did not run,
/// and the record keeps its byte and `site`.
pub(crate) fn rc_calibration_settings<K: SettleCounter + WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    record: &mut PhyRecord,
    site: WaitSite,
) -> Result<(), PhyFault> {
    for value in RC_SETTINGS {
        write_field(counter, registers, value, record, site)?;
    }
    Ok(())
}

/// `phy_i2c_sar2_init_code`: the initial code's high field, then its low
/// byte.
///
/// # Errors
///
/// [`PhyFault`]: a write's wait ran out; the writes after it did not run,
/// and the record keeps its byte and `site`.
pub(crate) fn sar2_initialization<K: SettleCounter + WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    record: &mut PhyRecord,
    site: WaitSite,
) -> Result<(), PhyFault> {
    const HIGH: FieldValue = routed!(
        analog_i2c::saradc::adc_sar2_initial_code_high_addr::ADC_SAR2_INITIAL_CODE_HIGH_ADDR,
        0x05
    );
    write_field(counter, registers, HIGH, record, site)?;
    sar2_initial_code_low(counter, registers, record, site)
}

/// The low byte of the SAR2's initial code.
fn sar2_initial_code_low<K: SettleCounter + WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    record: &mut PhyRecord,
    site: WaitSite,
) -> Result<(), PhyFault> {
    const LOW: Byte = routed_byte!(analog_i2c::saradc::adc_sar2_initial_code_low_addr::ADDRESS);
    write_byte(counter, registers, LOW, 0x78, record, site)
}

/// The five analog fields that a registration begins from, each at one known value
/// ([`crate::target_port::known_values`]): RF closed, the TX IQ's loopback off, the RC calibration's
/// output path and its enable off, the low byte of the SAR2's initial code.
///
/// # Errors
///
/// [`PhyFault`]: a write's wait ran out; the writes after it did not run,
/// and the record keeps its byte and `site`.
pub(crate) fn known_analog_values<K: SettleCounter + WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    record: &mut PhyRecord,
    site: WaitSite,
) -> Result<(), PhyFault> {
    const CLOSE_CONTROL: Byte = routed_byte!(analog_i2c::bbtop::rf_close_control::ADDRESS);
    const LOOPBACK_OFF: FieldValue = routed!(
        analog_i2c::bbtop::tx_iq_loopback_enable::TX_IQ_LOOPBACK_ENABLE,
        0
    );
    write_byte(
        counter,
        registers,
        CLOSE_CONTROL,
        super::RF_CLOSED,
        record,
        site,
    )?;
    write_field(counter, registers, LOOPBACK_OFF, record, site)?;
    for value in RC_END {
        write_field(counter, registers, value, record, site)?;
    }
    sar2_initial_code_low(counter, registers, record, site)
}

/// The high field of the SAR2's initial code.
const SAR2_INITIAL_CODE: RoutedField = routed_field!(
    analog_i2c::saradc::adc_sar2_initial_code_high_addr::ADC_SAR2_INITIAL_CODE_HIGH_ADDR
);

/// The charge pump's value byte, the command memory's parameter 0x18e.
///
/// # Errors
///
/// [`PhyFault`]: a wait ran out; the record keeps its byte and
/// `site`.
pub(crate) fn read_charge_pump<K: SettleCounter + WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    record: &mut PhyRecord,
    site: WaitSite,
) -> Result<ChargePumpByte, PhyFault> {
    read_byte(counter, registers, CHARGE_PUMP_VALUE_BYTE, record, site).map(ChargePumpByte::read)
}

/// Whether the SAR2 has its initial code.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Sar2InitialCode {
    /// Its high field reads zero, which asks for [`sar2_initialization`].
    Unset,
    Set,
}

/// The SAR2's initial code, by its high field.
///
/// # Errors
///
/// [`PhyFault`]: a wait ran out; the record keeps its byte and
/// `site`.
pub(crate) fn read_sar2_initial_code<K: SettleCounter + WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    record: &mut PhyRecord,
    site: WaitSite,
) -> Result<Sar2InitialCode, PhyFault> {
    let code = read_field(counter, registers, SAR2_INITIAL_CODE, record, site)?;
    Ok(match code {
        0 => Sar2InitialCode::Unset,
        _ => Sar2InitialCode::Set,
    })
}

/// Rev0 ROM `phy_adc_rate_set`, whole: the rate's analog field, then its
/// two registers.
///
/// # Errors
///
/// [`PhyFault`]: the field's write ran out; the registers were
/// not written, and the record keeps its byte and `site`.
pub(crate) fn adc_rate<K: SettleCounter + WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    rate: PhyAdcRate,
    record: &mut PhyRecord,
    site: WaitSite,
) -> Result<(), PhyFault> {
    let code = match rate {
        PhyAdcRate::Low => AdcRateConfiguration::Low,
        PhyAdcRate::High => AdcRateConfiguration::High,
    };
    write_field(
        counter,
        registers,
        ADC_RATE.place(code.code()),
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
/// [`PhyFault`], as [`bias_registers`].
pub(crate) fn filter_dcap<K: SettleCounter + WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    parameters: super::FilterCodes,
    record: &mut PhyRecord,
    site: WaitSite,
) -> Result<(), PhyFault> {
    let filters = settings::FILTERS
        .into_iter()
        .map(|setting| setting.held(parameters));
    write_settings(counter, registers, filters, record, site)
}

/// `phy_i2c_init1`, whole: its twenty-six byte writes.
///
/// # Errors
///
/// [`PhyFault`], as [`bias_registers`].
pub(crate) fn i2c_init1<K: SettleCounter + WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    parameters: PhyRfInitParameterSnapshot,
    record: &mut PhyRecord,
    site: WaitSite,
) -> Result<(), PhyFault> {
    let stage = settings::STAGE_ONE
        .into_iter()
        .map(|setting| setting.held(parameters));
    write_settings(counter, registers, stage, record, site)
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
const RC_DELAY: Duration = Duration::from_micros(100);

/// The RC calibration's result as its field reads.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RcResult(u8);

impl RcResult {
    /// The result.
    pub const fn get(self) -> u8 {
        self.0
    }
}

/// The RC calibration's result and the five filter-DCAP codes it gives:
/// made only by [`rc_calibration`], so holding one is the proof that the
/// calibration ran. Six bytes, by value.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RcCalibration {
    result: RcResult,
    filter_dcap: FilterCodes,
}

impl RcCalibration {
    /// The place's value before a calibration: the vendor's initial data,
    /// all zero.
    pub(crate) const UNMEASURED: Self = Self {
        result: RcResult(0),
        filter_dcap: FilterCodes {
            primary_20: FilterCode::new(0),
            primary_40: FilterCode::new(0),
            auxiliary_36: FilterCode::new(0),
            auxiliary_40: FilterCode::new(0),
            auxiliary_32: FilterCode::new(0),
        },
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
    const fn from_result(result: RcResult) -> Self {
        // `phy_rc_cal_init`'s arrays as the divisors and bounds of each code:
        // the primary divisors 0x14 and 0x28 (times 10), the auxiliary
        // 0x24, 0x28 and 0x20 (times 104; its third, 0x16, feeds no code),
        // the bounds 0x28, 0x14, 0x1e and 0x14.
        const PRIMARY_20: i32 = 0x14 * 10;
        const PRIMARY_40: i32 = 0x28 * 10;
        const AUX_0: i32 = 0x24 * 104;
        const AUX_1: i32 = 0x28 * 104;
        const AUX_3: i32 = 0x20 * 104;
        const fn saturate(value: i32, upper: u8, lower: u8) -> FilterCode {
            FilterCode::new(if value < lower as i32 {
                lower
            } else if value > upper as i32 {
                upper
            } else {
                // Between the two byte bounds: its low byte is all of it.
                crate::calibration::math::low_u8(value)
            })
        }
        // The ROM's arithmetic is 32-bit and wraps; with a base of at most
        // 106 no step of it does.
        let bounded = if result.0 > 45 { 50 } else { result.0 };
        let base = (bounded as i32).wrapping_add(56);
        let primary = base.wrapping_mul(82);
        let auxiliary = base.wrapping_mul(0x334);
        Self {
            result,
            filter_dcap: FilterCodes {
                primary_20: saturate((primary / PRIMARY_20).wrapping_sub(8), 0x28, 2),
                primary_40: saturate((primary / PRIMARY_40).wrapping_sub(8), 0x14, 2),
                auxiliary_36: saturate((auxiliary / AUX_0).wrapping_sub(8), 0x1e, 0),
                auxiliary_40: saturate((auxiliary / AUX_1).wrapping_sub(8), 0x14, 0),
                auxiliary_32: saturate((auxiliary / AUX_3).wrapping_sub(8), 0x14, 0),
            },
        }
    }

    /// A calibration of `result`, for the tests of its readers.
    #[cfg(test)]
    pub(crate) const fn of(result: u8) -> Self {
        Self::from_result(RcResult(result))
    }

    /// A calibration whose codes are `filter_dcap`, for the tests of the
    /// codes' readers.
    #[cfg(test)]
    pub(crate) const fn with_filter_dcap(filter_dcap: FilterCodes) -> Self {
        Self {
            result: RcResult(0),
            filter_dcap,
        }
    }

    /// The RC calibration's raw result.
    pub const fn result(self) -> RcResult {
        self.result
    }

    /// The five filter-DCAP codes.
    pub const fn filter_dcap(self) -> FilterCodes {
        self.filter_dcap
    }
}

/// Rev0 ROM `phy_get_rc_dout`, whole: the start's four writes, the
/// vendor's 100 µs on `timer`, the result's read, the end's two writes,
/// and `phy_rc_cal`'s codes derived from the result.
///
/// # Errors
///
/// [`PhyFault`]: a wait ran out; the record keeps its byte and `site`.
pub(crate) async fn rc_calibration<T: Timer + SettleCounter + WaitTally + ?Sized>(
    timer: &T,
    registers: &mut impl SharedPhyAccess,
    record: &mut PhyRecord,
    site: WaitSite,
) -> Result<RcCalibration, PhyFault> {
    for value in RC_START {
        write_field(timer, registers, value, record, site)?;
    }
    delay::<T>(timer, RC_DELAY).await;
    rc_result(timer, registers, record, site).map(RcCalibration::from_result)
}

/// The RC calibration's tail: its result read, then the end's writes.
fn rc_result<K: SettleCounter + WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    record: &mut PhyRecord,
    site: WaitSite,
) -> Result<RcResult, PhyFault> {
    let result = read_field(counter, registers, RC_RESULT, record, site)?;
    for value in RC_END {
        write_field(counter, registers, value, record, site)?;
    }
    Ok(RcResult(result))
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

/// `phy_rfpll_chgp_cal`'s lock reads, a hundred at most, each after its
/// twenty microseconds.
const CHARGE_PUMP_POLL: BoundedPoll =
    BoundedPoll::constant::<100>(SettleLimit::constant::<20>(), Holds::Before);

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
    let adjusted = oer_portable_values_bounded::bits::U8::<8>::field_u16::<0>(if scaled > 0x1f {
        0x1f
    } else {
        scaled
    })
    .get();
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
/// [`PhyFault`]: a wait ran out; the record keeps its byte and
/// `site`.
pub(crate) fn rfpll_charge_pump<K: SettleCounter + WaitTally + ?Sized>(
    counter: &K,
    registers: &mut impl SharedPhyAccess,
    record: &mut PhyRecord,
    site: WaitSite,
) -> Result<RfpllChargePumpOutcome, PhyFault> {
    for value in CHARGE_PUMP_START {
        write_field(counter, registers, value, record, site)?;
    }
    let lock = CHARGE_PUMP_POLL
        .tallied(counter, Polled::ChargePumpLock, || {
            let lock = read_field(counter, registers, CHARGE_PUMP_LOCK, record, site)?;
            Ok::<_, PhyFault>((lock != 0).then_some(()))
        })?
        .seen();
    if lock == crate::wait::Seen::NotReady {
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
    let byte = read_charge_pump(counter, registers, record, site)?;
    Ok(RfpllChargePumpOutcome { byte, lock })
}
