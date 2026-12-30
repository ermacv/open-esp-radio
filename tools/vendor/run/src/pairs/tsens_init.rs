//! The pair of `phy_tsens_read_init`: the library's opening of the
//! temperature sensor's readout and its power, against ours
//! (`TemperatureSensor::power_on`, that of a wake), from the same models.
//!
//! The vendor's run links libphy's weak `phy_set_tsens_power`, which the
//! firmware never runs: ESP-IDF overrides it. What the vendor's firmware
//! does at that call is therefore not a step the interpreter executed; the
//! expectation writes it out from the override's source, as one named item
//! (`idf_tsens_power_on`).

use oer_analysis_journal_run::planes::{Mark, Time};
use oer_analysis_riscv_execute::Reg;
use oer_ip_espressif_fe_model::pbus::PbusScript;
use oer_ip_espressif_tsens_driver::TemperatureSensor;
use oer_ip_espressif_tsens_model::words as tsens;
use oer_portable_machine_model::host_idle::HostIdle;
use oer_portable_machine_model::{Direction, JournalLog, RawAccess, Region, RunDuration, Width};
use oer_portable_values_address_space::Offset;
use oer_soc_espressif_esp32s31_drivers_radio_phy::hooked::with_hardware_and_sensor;
use oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::SAR_I2C_RESET_SETTLE;
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_model::AnalogAsWritten;
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_model::AnalogMaster;
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_model::HostScript;
use oer_soc_espressif_esp32s31_ip_modem_syscon_model::WifiBaseband;
use oer_soc_espressif_esp32s31_testing_models::phy::devices::PhyDevices;
use oer_soc_espressif_esp32s31_testing_models::regions::lp_tsens;
use oer_soc_espressif_esp32s31_testing_models::words;

use super::left_out::{Gone, Place, left_out};
use super::{Devices, Pair, Start, Step};

/// The pair's one case: every word as the models' reset leaves it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Cold;

const CASES: [Cold; 1] = [Cold];

/// The pair.
pub const PAIR: Pair<Cold> = Pair {
    name: "tsens-read-init",
    vendor: "phy_tsens_read_init",
    ours: "oer_ip_espressif_tsens_driver::TemperatureSensor::power_on",
    start: Start::InLibrary,
    first: None,
    arguments,
    structures: None,
    pointers: &[],
    data: &[],
    stack: |_| super::Unwritten::Refused,
    answers: super::Answers::Left,
    cases: &CASES,
    starts: super::Starts::ZerosAndOnes,
    models,
    run_ours,
    answered: &[],
    differences: &[
        "phy_set_tsens_power is ESP-IDF's override, from its source",
        "the override's range write is the reading's",
        "the readout is not opened before the power-on",
        "in a whole run, it stands before the registration",
    ],
    expected: super::Expected::Start {
        pair: expected,
        in_run: expected,
    },
};

/// **Ours powers the sensor before the registration and not in it**: the sensor is a device of its
/// owner's, which holds it on over the PHY's operations (the owner's word, 2026-12-14).
pub const BEFORE_A_REGISTRATION: super::Before = super::Before {
    run: "register_chipv7_phy",
    place: "before the registration",
};

/// The pair of `phy_set_tsens_power(1)` by itself, which the vendor's wake calls: ours is the
/// power-on behind a switch-off.
pub const POWER: Pair<Cold> = Pair {
    name: "tsens-power",
    vendor: "phy_set_tsens_power",
    ours: "oer_ip_espressif_tsens_driver::TemperatureSensor::power_on",
    arguments: |_| vec![(Reg::A0, 1)],
    run_ours: run_our_power_on,
    differences: &[
        "phy_set_tsens_power is ESP-IDF's override, from its source",
        "the override's range write is the reading's",
        "in a whole run, that of a wake stands before the wake",
    ],
    expected: super::Expected::Start {
        pair: |fill, vendor| expected_power_on(fill, words::SENSOR_CLOCK, vendor),
        // The power-on of the registration before has pulsed the reset.
        in_run: |fill, vendor| {
            expected_power_on(fill, words::SENSOR_CLOCK | words::SENSOR_RESET, vendor)
        },
    },
    ..PAIR
};

/// **Ours powers the sensor before the wake and not in it**, as before a registration
/// ([`BEFORE_A_REGISTRATION`]): its owner switched it off behind the close of RF, and switches it on
/// again before it wakes RF.
pub const BEFORE_A_WAKE: super::Before = super::Before {
    run: "phy_wakeup_init",
    place: "before the wake",
};

/// The vendor's function takes no argument.
fn arguments(_case: Cold) -> Vec<(Reg, u32)> {
    Vec::new()
}

/// The models: the hosts idle, every word as written from zero.
fn models(_case: Cold) -> Devices {
    PhyDevices::with_analog(
        PbusScript::Idle(HostIdle::AtFirstRead),
        WifiBaseband::Enabled,
        AnalogMaster::new(
            HostScript::Idle(HostIdle::AtFirstRead),
            AnalogAsWritten::new(0),
        ),
        super::written(),
    )
}

/// Ours: the power-on, its settle on the counter. The
/// compared part ends where the power-on returns; the sensor's switch-off,
/// at the end of the powered guard's scope, follows it.
fn run_ours<'c>(
    _case: Cold,
    counter: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
) -> Result<super::Made, String> {
    with_hardware_and_sensor(log, |_hardware, sensor, supply| {
        // A program takes the sensor for off once, long before.
        let mut sensor = TemperatureSensor::take(sensor, supply);
        let begins = log.entries().len();
        let settle = || {
            oer_soc_espressif_esp32s31_drivers_radio_phy::wait::short_settle(
                counter,
                SAR_I2C_RESET_SETTLE,
            );
        };
        let _powered = sensor.power_on(settle, log);
        Ok(super::Made::accesses_from(log, begins))
    })
}

/// Ours: the power-on behind a switch-off, as [`run_ours`] makes that of a registration.
fn run_our_power_on<'c>(
    _case: Cold,
    counter: &crate::ours::Counting<'c, Devices>,
    log: &'c JournalLog<Devices, Mark>,
) -> Result<super::Made, String> {
    Ok(crate::registration::with_sensor_on_again(
        log,
        || crate::registration::settle_the_sensor(counter),
        // The switch-off, at the end of the powered guard's scope, follows it.
        |power_on, _hardware| super::Made::accesses_from(log, power_on),
    ))
}

/// The word of `region` at `offset` the steps say it holds: its last read
/// or write, `found` where they never reached it.
fn last_of(steps: &[Step], (region, offset): (Region, Offset), found: u32) -> u32 {
    steps
        .iter()
        .rev()
        .find_map(|step| match step {
            Step::Access(access) if access.region == region && access.offset == offset => {
                Some(access.value)
            }
            _ => None,
        })
        .unwrap_or(found)
}

/// A read-modify-write of `region` at `offset`, from `word`: the read of
/// `word`, then the write of `word` with `set` set and `clear` cleared; the
/// word becomes what was written.
fn modify(
    into: &mut Vec<Step>,
    word: &mut u32,
    (region, offset): (Region, Offset),
    set: u32,
    clear: u32,
) {
    let access = |direction, value| {
        Step::Access(RawAccess {
            region,
            offset,
            width: Width::Word,
            direction,
            value,
        })
    };
    into.push(access(Direction::Read, *word));
    *word = (*word | set) & !clear;
    into.push(access(Direction::Write, *word));
}

/// What ESP-IDF's override `phy_set_tsens_power(true)` writes, from the
/// words as `before` leaves them: `temperature_sensor_power_acquire`'s
/// first user. A word that `before` never reached began as `fill`, `clock_off` of the clock's word at zero.
///
/// SOURCE: ESP-IDF 4d59230ddff16327812782151ef0afef202dc6d7,
/// `components/esp_phy/src/phy_override.c` (`phy_set_tsens_power`),
/// `components/esp_hw_support/sar_tsens_ctrl.c`
/// (`temperature_sensor_power_acquire`),
/// `components/esp_hw_support/sar_periph_ctrl_common.c`
/// (`regi2c_saradc_enable`),
/// `components/esp_hal_regi2c/esp32s31/include/hal/regi2c_ctrl_ll.h`
/// (`regi2c_ctrl_ll_i2c_sar_periph_enable`: the SAR I2C's reset held, 1 µs,
/// its power, its reset released) and
/// `components/esp_hal_ana_conv/esp32s31/include/hal/temperature_sensor_ll.h`
/// (`temperature_sensor_ll_bus_clk_enable`, `_reset_module`, `_enable`).
/// Its last call, `temperature_sensor_hal_init`, writes the sensor's range
/// over the analog bus: not here (see [`expected`], 2).
fn idf_tsens_power_on(fill: u32, clock_off: u32, before: &[Step]) -> Vec<Step> {
    let place = |word: words::Word| (word.region, word.offset);
    let pmu = place(words::SAR_POWER_WORD);
    let clock = place(words::SENSOR_CLOCK_RESET);
    let sensor = (lp_tsens::REGION, tsens::CONTROL);
    // A sensor that its owner has switched off.
    let off = |bits: u32| fill & !bits;
    let mut sar = last_of(
        before,
        pmu,
        off(words::SAR_POWERED | words::SAR_RESET_RELEASED),
    );
    let mut clocking = last_of(before, clock, off(clock_off));
    let mut control = last_of(before, sensor, off(tsens::POWER));
    let mut steps = Vec::new();
    modify(&mut steps, &mut sar, pmu, 0, words::SAR_RESET_RELEASED);
    steps.push(Step::Time(Time::Hold(RunDuration::from_micros(1))));
    modify(&mut steps, &mut sar, pmu, words::SAR_POWERED, 0);
    modify(&mut steps, &mut sar, pmu, words::SAR_RESET_RELEASED, 0);
    modify(&mut steps, &mut clocking, clock, words::SENSOR_CLOCK, 0);
    modify(&mut steps, &mut clocking, clock, words::SENSOR_RESET, 0);
    modify(&mut steps, &mut clocking, clock, 0, words::SENSOR_RESET);
    modify(&mut steps, &mut control, sensor, tsens::POWER, 0);
    steps
}

/// How ours differs from the vendor's `phy_tsens_read_init`, computed from
/// the vendor's steps: the vendor's up to its call of `phy_set_tsens_power`,
/// which are not made, then [`idf_tsens_power_on`] in that call's place:
///
/// 1. **`phy_set_tsens_power` is ESP-IDF's override, from its source.** The
///    vendor's run executes libphy's weak leaf, which writes the sensor's
///    `POWER_UP` alone (its last read and write of `LP_TSENS.CTRL`); the
///    firmware links ESP-IDF's override instead. Those two steps are
///    dropped and the override's writes stand in their place, written out
///    from the source named at [`idf_tsens_power_on`], not executed.
/// 2. **The override's range write is the reading's.** The override ends
///    in `temperature_sensor_hal_init`, which writes the sensor's range
///    (`I2C_SARADC_TSENS_DAC`) over the analog bus; ours writes no range
///    here: every reading writes its range's DAC before its conversion (the
///    pair `tsens-temp-read`).
/// 3. **The readout is not opened before the power-on**, by the owner's word of 2026-12-29. The vendor's body
///    sets three bits of `LP_TSENS.CLK_CONF`, the first of them behind the sensor's shut clock, and opens that clock.
///    The first store is lost, and the reset inside the override's power-on clears the other two; it opens the clock
///    itself. So they leave nothing (SOURCE: HW_S31_TSENS_CLK_CONF_LOST_20261218), and the sensor reads the same without
///    them (SOURCE: HW_S31_TSENS_WITHOUT_THE_READOUT_S_OPENING_20261229).
///
/// Where ours powers the sensor is [`BEFORE_A_REGISTRATION`]'s.
fn expected(fill: u32, vendor: &[Step]) -> Vec<Step> {
    let mut expected = left_out(vendor, &READOUT_AND_LEAF);
    expected.extend(idf_tsens_power_on(fill, words::SENSOR_CLOCK, &expected));
    expected
}

/// The change of the word at `place` that sets `sets`.
const fn sets(place: Place, sets: u32) -> Gone {
    Gone::Change {
        place,
        clears: 0,
        sets,
    }
}

/// The weak leaf's one change.
pub(super) const LEAF: Gone = sets((lp_tsens::REGION, tsens::CONTROL), tsens::POWER);

/// The vendor's steps that ours leaves out: the readout's opening, whose second change opens the sensor's clock, and the
/// leaf ([`expected`], 3 and 1).
pub(super) const READOUT_AND_LEAF: [Gone; 5] = {
    use oer_ip_espressif_tsens_block::registers::clk_conf::{
        BIT_9_OPAQUE_MASK, BIT_23_OPAQUE_MASK, CLK_EN_MASK,
    };
    const READOUT: Place = (lp_tsens::REGION, tsens::READOUT);
    const CLOCK: Place = (
        words::SENSOR_CLOCK_RESET.region,
        words::SENSOR_CLOCK_RESET.offset,
    );
    [
        sets(READOUT, CLK_EN_MASK),
        sets(CLOCK, words::SENSOR_CLOCK),
        sets(READOUT, BIT_23_OPAQUE_MASK),
        sets(READOUT, BIT_9_OPAQUE_MASK),
        LEAF,
    ]
};

/// How ours differs from the vendor's `phy_set_tsens_power(1)`: [`idf_tsens_power_on`] in the place
/// of the weak leaf's read and write, by 1 and 2 of [`expected`]. The sensor is off as the override
/// begins, which the leaf, whose vendor's run never switched it off, does not show: the bit is taken
/// out of the word that it read.
///
/// Where ours powers the sensor is [`BEFORE_A_WAKE`]'s.
fn expected_power_on(fill: u32, clock_off: u32, vendor: &[Step]) -> Vec<Step> {
    let mut found = vendor.to_vec();
    for step in &mut found {
        if let Step::Access(access) = step {
            access.value &= !tsens::POWER;
        }
    }
    let mut expected = left_out(vendor, &[LEAF]);
    expected.extend(idf_tsens_power_on(fill, clock_off, &found));
    expected
}
