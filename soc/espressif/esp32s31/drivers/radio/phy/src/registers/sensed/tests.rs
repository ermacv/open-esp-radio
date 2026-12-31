//! The sensor beside the PHY's registers over the journal: its code, and the range's byte on the analog bus.

use super::{SensedHardware, SensorAccess, placed};
use crate::hooked::with_hardware_and_sensor;
use oer_ip_espressif_fe_model::pbus::PbusScript;
use oer_ip_espressif_i2c_ana_mst_model::{AnalogAsWritten, HostScript};
use oer_ip_espressif_tsens_block::RangeSince;
use oer_ip_espressif_tsens_model::{SensorOutput, TemperatureSensor};
use oer_portable_machine_model::JournalPlaces;
use oer_portable_machine_model::host_idle::HostIdle;
use oer_portable_machine_model::{JournalLog, Unmarked};
use oer_portable_time_contracts_settle::{Settle, SettleLimit};
use oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::{
    Code, Range, Reader, Sensor,
};
use oer_soc_espressif_esp32s31_ip_modem_syscon_model::WifiBaseband;
use oer_soc_espressif_esp32s31_testing_models::analog::AnalogMaster;
use oer_soc_espressif_esp32s31_testing_models::facts::FromFacts;
use oer_soc_espressif_esp32s31_testing_models::phy::devices::PhyDevices;

type Devices = PhyDevices<FromFacts, AnalogAsWritten>;
type Log = JournalLog<Devices>;

/// The models, the analog bus's hosts and the sensor's output as asked.
fn log(hosts: HostIdle, output: SensorOutput) -> Log {
    let mut devices = PhyDevices::with_analog(
        PbusScript::Idle(HostIdle::AtFirstRead),
        WifiBaseband::Enabled,
        AnalogMaster::new(
            HostScript::Idle(hosts),
            oer_soc_espressif_esp32s31_testing_models::analog::behind_the_sensor_s_power_on(),
        ),
        FromFacts,
    );
    devices.temperature = TemperatureSensor::new(output);
    Log::new(devices)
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
            oer_soc_espressif_esp32s31_drivers_radio_clocks::WithCalibration,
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
