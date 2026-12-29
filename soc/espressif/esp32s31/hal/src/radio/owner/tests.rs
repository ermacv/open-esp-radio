//! What the chip gives its sensor over the journal: each operation's words, and the range's byte
//! on the analog bus. The order in which the sensor's driver asks for them is that driver's.

use std::vec::Vec;

use super::{SensedHardware, SensorAccess};
use crate::peripherals::temperature_sensor::{Code, Range, Reader, Sensor, SensorSupply, placed};
use crate::radio::phy::registers::journal::with_hardware_and_sensor;
use crate::radio::places::journal::JournalPlaces;
use oer_ip_espressif_fe_model::pbus::PbusScript;
use oer_ip_espressif_tsens_block::{RangeSince, Supplied, Supply};
use oer_ip_espressif_tsens_model::{SensorOutput, TemperatureSensor};
use oer_portable_machine_model::host_idle::HostIdle;
use oer_portable_machine_model::{JournalLog, Probe, Unmarked};
use oer_portable_time_contracts_settle::{Settle, SettleLimit};
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_model::{AnalogAsWritten, AnalogMaster, HostScript};
use oer_soc_espressif_esp32s31_ip_modem_syscon_model::WifiBaseband;
use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;
use oer_soc_espressif_esp32s31_testing_models::phy::devices::PhyDevices;
use oer_soc_espressif_esp32s31_testing_models::words;

type Devices = PhyDevices<FromFacts, AnalogAsWritten>;
type Log = JournalLog<Devices>;
type Stands<'l> = SensorSupply<JournalPlaces<'l, Devices, Unmarked>>;

/// The models, the analog bus's hosts and the sensor's output as asked.
fn log(hosts: HostIdle, output: SensorOutput) -> Log {
    let mut devices = PhyDevices::with_analog(
        PbusScript::Idle(HostIdle::AtFirstRead),
        WifiBaseband::Enabled,
        AnalogMaster::new(
            HostScript::Idle(hosts),
            AnalogAsWritten::behind_the_sensor_s_power_on(),
        ),
        FromFacts,
    );
    devices.temperature = TemperatureSensor::new(output);
    Log::new(devices)
}

/// What a store of the supply's left in its word.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Step {
    /// The analog side powered, and out of its reset.
    Side(bool, bool),
    /// The sensor's clock open, and its reset held.
    Sensor(bool, bool),
}

/// The stores of `run`, each by its word.
fn stores(run: impl for<'l> FnOnce(&mut Stands<'l>)) -> Vec<Step> {
    use oer_portable_machine_mmio::{Block, hook::Hooked};
    use oer_soc_espressif_esp32s31_pac::{
        dictionaries::Reset, instances, lp_peri_clkrst, lp_peri_clkrst::tsens_ctrl::LpTsensClkEn,
        pmu,
    };
    let log = log(HostIdle::AtFirstRead, SensorOutput::AsWritten);
    with_hardware_and_sensor(&log, |_hardware, _sensor, supply| run(supply));
    let told = log.told(&[
        |at| {
            let word = pmu::PmuSarI2c::<Hooked<'_, Probe, instances::Pmu>>::new(Block::hooked(at))
                .read_ana_peri_pwr_ctrl();
            Step::Side(word.xpd_perif_i2c(), word.rstb_perif_i2c())
        },
        |at| {
            let word =
                lp_peri_clkrst::LpPericlkrst::<Hooked<'_, Probe, instances::LpPericlkrst>>::new(
                    Block::hooked(at),
                )
                .read_tsens_ctrl();
            Step::Sensor(
                word.lp_tsens_clk_en() == LpTsensClkEn::Enabled,
                word.lp_tsens_rst_en() == Reset::Asserted,
            )
        },
    ]);
    told.into_iter().map(|(_, step)| step).collect()
}

/// The clock's end, then the analog side's.
const OFF: [Step; 3] = [
    Step::Sensor(false, false),
    Step::Side(false, true),
    Step::Side(false, false),
];

/// The analog side's reset is held across the settle, its power on before its reset's release; then
/// the sensor's clock, and its reset set and released. The
/// chip's reset leaves the side's power on; off, it has none, and goes on again by the same steps.
#[test]
fn the_supply_goes_on_and_off_in_one_order_from_the_reset_and_from_off() {
    const ON: u32 = words::SAR_POWERED | words::SAR_RESET_RELEASED;
    let mut settled = 0;
    let made = stores(|supply| {
        for _ in 0..2 {
            let on = supply.on(|| settled += 1);
            assert_eq!(on.supply().observe_power_word(), ON);
            drop(on);
            assert_eq!(supply.observe_power_word(), 0);
        }
    });
    assert_eq!(settled, 2);
    let on = |held| {
        [
            held,
            Step::Side(true, false),
            Step::Side(true, true),
            Step::Sensor(true, false),
            Step::Sensor(true, true),
            Step::Sensor(true, false),
        ]
    };
    assert_eq!(
        made,
        [
            &on(Step::Side(true, false))[..],
            &OFF,
            &on(Step::Side(false, false)),
            &OFF,
        ]
        .concat()
    );
}

#[test]
fn the_clock_alone_is_opened_and_its_end_is_the_whole_supply_s() {
    let made = stores(|supply| drop(supply.with_clock()));
    // The side's power is on and its reset held behind the chip's own.
    assert_eq!(
        made,
        [
            Step::Sensor(true, false),
            Step::Sensor(false, false),
            Step::Side(false, false),
            Step::Side(false, false),
        ]
    );
}

/// Each range is its own number, in its field.
#[test]
fn a_range_is_written_as_its_number() {
    for range in [
        Range::To125,
        Range::To100,
        Range::To80,
        Range::To50,
        Range::To20,
    ] {
        assert_eq!(placed(range).value(), range.dac(), "{range:?}");
    }
}

/// `run` over the registers with a powered sensor's reader: its answer, and what the reader was
/// told of the range.
fn sensed<R>(
    log: &mut Log,
    run: impl for<'l> FnOnce(
        &'l Log,
        &mut SensedHardware<
            '_,
            JournalPlaces<'l, Devices, Unmarked>,
            crate::radio::domain::WithCalibration,
        >,
    ) -> R,
) -> (R, RangeSince) {
    let log = &*log;
    let mut range = RangeSince::Stands;
    let answer = with_hardware_and_sensor(log, |hardware, sensor, _supply| {
        run(
            log,
            &mut SensedHardware::new(
                hardware,
                Reader::new(Sensor::new(sensor.opened(&())), &mut range),
            ),
        )
    });
    (answer, range)
}

/// The wait of one bus command.
fn command(log: &Log) -> Settle<'_, Log> {
    Settle::new(SettleLimit::constant::<20>(), log)
}

/// The bus's fault does not say whether the byte was written: the reader is told either way.
#[test]
fn a_range_s_write_is_told_whatever_became_of_it() {
    for (hosts, written) in [(HostIdle::AtFirstRead, true), (HostIdle::Never, false)] {
        let (answer, range) = sensed(&mut log(hosts, SensorOutput::AsWritten), |log, sensed| {
            sensed
                .write_temperature_range(Range::To50, command(log))
                .is_ok()
        });
        assert_eq!((answer, range), (written, RangeSince::Written));
    }
}

/// A reading tells nothing: the code and the DAC, which reads as it was written.
#[test]
fn the_code_and_the_range_are_read_and_nothing_is_told() {
    for code in [0, 0x5a, 0xff] {
        let mut log = log(HostIdle::AtFirstRead, SensorOutput::Code(code));
        let ((read, dac), range) = sensed(&mut log, |log, sensed| {
            (
                sensed.temperature_code(),
                sensed.read_temperature_dac(command(log)).ok(),
            )
        });
        assert_eq!(read, Code::new(code));
        assert_eq!(dac, Some(Range::BEHIND_POWER_ON.dac()));
        assert_eq!(range, RangeSince::Stands);
    }
}
