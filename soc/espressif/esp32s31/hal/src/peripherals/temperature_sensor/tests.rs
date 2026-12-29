//! What the chip gives its sensor over the journal: each operation's words, and the range's byte
//! on the analog bus. The order in which the sensor's driver asks for them is that driver's.

use std::vec::Vec;

use super::*;
use crate::radio::phy::registers::journal::{with_hardware_and_sensor, words};
use crate::radio::places::journal::JournalPlaces;
use crate::system::owner::{SensedHardware, SensorAccess};
use oer_ip_espressif_fe_model::pbus::PbusScript;
use oer_ip_espressif_tsens_block::RangeSince;
use oer_portable_machine_model::host_idle::HostIdle;
use oer_portable_machine_model::{Direction, JournalLog, Unmarked};
use oer_portable_time_contracts_settle::{Settle, SettleLimit};
use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;
use oer_soc_espressif_esp32s31_testing_models::phy::modem::WifiBaseband;
use oer_soc_espressif_esp32s31_testing_models::{
    analog_bus::{AnalogAsWritten, AnalogMaster, HostScript},
    phy::{
        devices::PhyDevices,
        temperature::{SensorOutput, TemperatureSensor},
    },
};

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

/// The stores of `run`, each by its word and its value.
fn stores(run: impl for<'l> FnOnce(&mut Stands<'l>)) -> Vec<(words::Word, u32)> {
    let log = log(HostIdle::AtFirstRead, SensorOutput::AsWritten);
    with_hardware_and_sensor(&log, |_hardware, _sensor, supply| run(supply));
    log.accesses()
        .into_iter()
        .filter(|access| access.direction == Direction::Write)
        .map(|access| {
            (
                words::Word {
                    region: access.region,
                    offset: access.offset,
                },
                access.value,
            )
        })
        .collect()
}

/// The analog side's reset is held across the settle, its power on before its reset's release. The
/// chip's reset leaves its power on; off, it has none, and goes on again by the same steps.
#[test]
fn the_analog_side_goes_on_behind_its_settle_from_the_reset_and_from_off() {
    const ON: u32 = words::SAR_POWERED | words::SAR_RESET_RELEASED;
    let mut settled = 0;
    let made = stores(|supply| {
        supply.power_side_on(|| settled += 1);
        assert_eq!(supply.observe_power_word(), ON);
        supply.power_side_off();
        assert_eq!(supply.observe_power_word(), 0);
        supply.power_side_on(|| settled += 1);
        assert_eq!(supply.observe_power_word(), ON);
    });
    assert_eq!(settled, 2);
    assert_eq!(
        made,
        [
            [words::SAR_POWERED, words::SAR_POWERED, ON].as_slice(),
            &[words::SAR_RESET_RELEASED, 0],
            &[0, words::SAR_POWERED, ON],
        ]
        .concat()
        .into_iter()
        .map(|word| (words::SAR_POWER_WORD, word))
        .collect::<Vec<_>>()
    );
}

#[test]
fn the_sensor_s_clock_and_reset_are_its_own_word_s() {
    let made = stores(|supply| {
        supply.open_clock();
        supply.pulse_reset();
        supply.close_clock();
    });
    assert_eq!(
        made,
        [
            words::SENSOR_CLOCK,
            words::SENSOR_CLOCK | words::SENSOR_RESET,
            words::SENSOR_CLOCK,
            0
        ]
        .map(|word| (words::SENSOR_CLOCK_RESET, word))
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
            &mut SensedHardware::new(hardware, Reader::new(sensor, &mut range)),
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
