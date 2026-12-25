//! The temperature read on the journal of register accesses, over the
//! analog master's and the sensor's models: each order against the
//! vendor's, written out as HAL operations on a second journal; the DAC it
//! leaves, read from the analog model; the fault at each command, the DAC
//! outside the table and the bound, read from the models and the record.

use oer_soc_espressif_esp32s31_hal::system::owner::SensedHardware;
use std::vec::Vec;

use oer_portable_machine_model::{AsWritten, JournalLog, compare_runs_by};
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::analog_master;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::JournalPlacement;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::RadioMemories;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::with_sensed_hardware;
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block as analog_bus;
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::routed_field;
use oer_soc_espressif_esp32s31_testing_models::analog_bus::AnalogAsWritten;
use oer_soc_espressif_esp32s31_testing_models::analog_bus::AnalogMaster;
use oer_soc_espressif_esp32s31_testing_models::analog_bus::HostScript;
use oer_soc_espressif_esp32s31_testing_models::analog_bus::bus_view;
use oer_soc_espressif_esp32s31_testing_models::host_idle::HostIdle;
use oer_soc_espressif_esp32s31_testing_models::phy::devices::PhyDevices;
use oer_soc_espressif_esp32s31_testing_models::phy::pbus::PbusScript;
use oer_soc_espressif_esp32s31_testing_models::phy::pbus::WifiBaseband;
use oer_soc_espressif_esp32s31_testing_models::phy::temperature::SensorOutput;
use oer_soc_espressif_esp32s31_testing_models::phy::temperature::TemperatureSensor;

use super::{TEMPERATURE_BOUND, temperature};
use crate::PhyTemperatureOutcome;
use crate::{
    analog::{
        i2c::{COMMAND_WAITS, analog_i2c},
        rfpll::journal_tests::{COMMAND_LONGEST, OBSERVATION_BOUND, SAMPLE_PAST},
    },
    fault::PhyFault,
    journal_runs::{RunCounter, poll},
    record::{PhyRecord, Transaction, WaitSite},
};

const SITE: WaitSite = WaitSite::ChannelTemperature;

/// The sensor's DAC field.
const DAC: analog_i2c::Field = analog_i2c::saradc::i2c_saradc_tsens_dac::I2C_SARADC_TSENS_DAC;

/// The models of a run.
type Devices = PhyDevices<AsWritten, AnalogAsWritten>;

/// The models: the analog master as `script` says over registers that read
/// the DAC `dac` until written, the sensor reading `code`; PBUS idle and the
/// baseband enabled, which the read does not reach.
fn devices(script: HostScript, dac: u8, code: u8) -> Devices {
    let mut devices = PhyDevices::with_analog(
        PbusScript::Idle(HostIdle::AtFirstRead),
        WifiBaseband::Enabled,
        AnalogMaster::new(script, AnalogAsWritten::new(dac_byte(dac))),
        AsWritten,
    );
    devices.temperature = TemperatureSensor::new(SensorOutput::Code(code));
    devices
}

/// The models with the hosts idle at once.
fn idle(dac: u8, code: u8) -> Devices {
    devices(HostScript::Idle(HostIdle::AtFirstRead), dac, code)
}

/// The DAC's register as the bus reads it, holding `dac`.
fn dac_byte(dac: u8) -> u8 {
    DAC.place(dac).expect("a DAC").apply(0)
}

/// What a read ended in: its result, its record, the microseconds its
/// counter moved, and its journal with the models after it.
struct Run {
    result: Result<PhyTemperatureOutcome, PhyFault>,
    record: PhyRecord,
    micros: u32,
    log: JournalLog<Devices>,
}

impl Run {
    fn analog(&self) -> &AnalogMaster<AnalogAsWritten> {
        &self.log.answers().analog
    }

    /// The DAC the read left in its register; none if it wrote none.
    fn dac_written(&self) -> Option<u8> {
        self.analog()
            .space()
            .byte(DAC.address())
            .map(|byte| DAC.extract(byte))
    }

    fn last_wait(&self) -> Option<(WaitSite, Transaction)> {
        self.record.last().map(|last| (last.site, last.transaction))
    }
}

fn read(devices: Devices) -> Run {
    let mut log = JournalLog::new(devices);
    let memories = RadioMemories::new(&mut log, 0);
    let mut record = PhyRecord::CLEAN;
    let result = {
        let log = &log;
        with_sensed_hardware(log, memories, |hardware| {
            temperature(&log, hardware, &mut record, SITE)
        })
        .expect("each memory holds its block's window")
    };
    Run {
        result,
        record,
        micros: log.time().now(),
        log,
    }
}

type Hardware<'h, 'a> =
    SensedHardware<'h, JournalPlacement<'a, Devices, oer_portable_machine_model::Unmarked>>;

/// One step of the vendor's read, as an expectation writes it.
#[derive(Clone, Copy, Debug)]
enum Step {
    /// The DAC's field read.
    ReadDac,
    /// This DAC's field write.
    WriteDac(u8),
    /// The sensor's code read.
    ReadCode,
}

/// The bus's observation wait of a command, as an expectation writes it:
/// the vendor's busy poll, 20 µs.
const OBSERVATION: u64 = 20;

/// `steps` as the HAL's operations, to the first that the bus refuses.
fn vendor(counter: &RunCounter<'_, Devices>, hardware: &mut Hardware<'_, '_>, steps: &[Step]) {
    let field = routed_field(DAC).expect("a host serves the block");
    for &step in steps {
        let done = match step {
            Step::ReadDac => {
                counter.label("phy_tsens_temp_read: the DAC's read");
                analog_bus::read_field(analog_master(hardware), field, poll(counter, OBSERVATION))
                    .is_ok()
            }
            Step::WriteDac(dac) => {
                counter.label("phy_tsens_dac_cal: the range's DAC written");
                analog_bus::write_field(
                    analog_master(hardware),
                    field.place(dac).expect("a DAC"),
                    poll(counter, OBSERVATION),
                )
                .is_ok()
            }
            Step::ReadCode => {
                counter.label("phy_tsens_temp_read_local: the code's read");
                oer_soc_espressif_esp32s31_hal::system::owner::SensorAccess::temperature_code(
                    hardware,
                );
                true
            }
        };
        if !done {
            return;
        }
    }
}

/// The read and the vendor's `steps`, each on a journal of its own over
/// fresh models of `make`, make the same bus commands, direct accesses,
/// settles and waits in the same order.
fn same_order(make: impl Fn() -> Devices, steps: &[Step]) {
    let journalled =
        |log: &mut JournalLog<Devices>,
         body: &dyn Fn(&RunCounter<'_, Devices>, &mut Hardware<'_, '_>)| {
            let memories = RadioMemories::new(log, 0);
            let log = &*log;
            let counter = RunCounter::new(log);
            with_sensed_hardware(log, memories, |hardware| body(&counter, hardware))
                .expect("each memory holds its block's window");
        };
    assert_eq!(
        compare_runs_by(
            make,
            bus_view,
            |log| {
                journalled(log, &|counter, hardware| {
                    // The result is the other tests' subject; here the order.
                    let mut record = PhyRecord::CLEAN;
                    let _result = temperature(counter, hardware, &mut record, SITE);
                })
            },
            |log| journalled(log, &|counter, hardware| vendor(counter, hardware, steps)),
        ),
        None,
        "{steps:?}"
    );
}

/// The outcome of a read that found the DAC its range names.
const fn outcome(
    temperature: i16,
    sensor_range: oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::Range,
    next_dac: u8,
) -> PhyTemperatureOutcome {
    PhyTemperatureOutcome {
        temperature,
        sensor_range,
        next_dac,
        found_dac: next_dac,
    }
}

/// One read in each range, its temperature inside it: the code's
/// temperature moves with the range's offset (`phy_code_to_temp`: the
/// code times 44, the offset times −2 788, less 2 052, over 100), so an
/// offset changed by one changes the outcome.
#[test]
fn a_read_in_each_range_applies_that_range_s_offset() {
    for (dac, temperature, index) in [
        (
            5,
            79,
            oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::Range::To125,
        ),
        (
            7,
            51,
            oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::Range::To100,
        ),
        (
            15,
            23,
            oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::Range::To80,
        ),
        (
            11,
            -4,
            oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::Range::To50,
        ),
        (
            10,
            -32,
            oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::Range::To20,
        ),
    ] {
        let run = read(idle(dac, 100));
        assert_eq!(run.result, Ok(outcome(temperature, index, dac)), "{dac}");
        assert_eq!(run.dac_written(), None, "{dac}");
        assert_eq!(run.record, PhyRecord::CLEAN);
        same_order(|| idle(dac, 100), &[Step::ReadDac, Step::ReadCode]);
    }
}

#[test]
fn a_table_dac_selects_its_range_and_a_temperature_outside_it_writes_the_named_one() {
    for (dac, code, expected, primed, after) in [
        // In its range: the DAC's read alone.
        (
            15,
            100,
            outcome(
                23,
                oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::Range::To80,
                15,
            ),
            None,
            None,
        ),
        (
            7,
            200,
            outcome(
                95,
                oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::Range::To100,
                7,
            ),
            None,
            None,
        ),
        // Out of its range above and below.
        (
            15,
            255,
            outcome(
                91,
                oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::Range::To80,
                7,
            ),
            None,
            Some(7),
        ),
        (
            15,
            0,
            outcome(
                -20,
                oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::Range::To80,
                11,
            ),
            None,
            Some(11),
        ),
        // Out of the first range above its top: the same DAC written again,
        // as the vendor's does.
        (
            5,
            255,
            outcome(
                147,
                oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::Range::To125,
                5,
            ),
            None,
            Some(5),
        ),
        // The reset DAC: primed to the first range's, then in and out of it.
        (
            0,
            100,
            outcome(
                79,
                oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::Range::To125,
                5,
            ),
            Some(5),
            None,
        ),
        (
            0,
            0,
            outcome(
                35,
                oer_soc_espressif_esp32s31_hal::peripherals::temperature_sensor::Range::To125,
                15,
            ),
            Some(5),
            Some(15),
        ),
    ] {
        let run = read(idle(dac, code));
        // The outcome names the DAC the read found, the reset one included.
        let expected = PhyTemperatureOutcome {
            found_dac: dac,
            ..expected
        };
        assert_eq!(run.result, Ok(expected), "{dac} {code}");
        assert_eq!(run.dac_written(), after.or(primed), "{dac} {code}");
        assert_eq!(run.record, PhyRecord::CLEAN);
        let steps: Vec<Step> = [Some(Step::ReadDac), primed.map(Step::WriteDac)]
            .into_iter()
            .chain([Some(Step::ReadCode), after.map(Step::WriteDac)])
            .flatten()
            .collect();
        same_order(|| idle(dac, code), &steps);
    }
}

#[test]
fn a_dac_outside_the_table_is_the_hardware_s_fault_and_nothing_is_sampled_or_written() {
    for dac in [1, 4, 6, 9, 12, 14] {
        let run = read(idle(dac, 100));
        assert_eq!(run.result, Err(PhyFault), "{dac}");
        assert_eq!(run.analog().commands(), 1);
        assert_eq!(run.dac_written(), None);
        assert_eq!(
            run.last_wait(),
            Some((SITE, Transaction::TemperatureDac(dac)))
        );
        same_order(|| idle(dac, 100), &[Step::ReadDac]);
    }
}

#[test]
fn the_read_stops_at_each_command_and_records_it() {
    // The reset DAC and a code below the first range: every command of the
    // read, the DAC's read, the prime's two and the range's two.
    let steps = [
        Step::ReadDac,
        Step::WriteDac(5),
        Step::ReadCode,
        Step::WriteDac(15),
    ];
    for command in 0..5 {
        let stuck = || devices(HostScript::StuckFrom(command), 0, 0);
        let run = read(stuck());
        assert_eq!(run.result, Err(PhyFault), "{command}");
        assert_eq!(run.analog().commands(), command + 1);
        assert_eq!(run.analog().busy_at_last_read(), Some(true));
        assert!(
            matches!(run.last_wait(), Some((SITE, Transaction::AnalogBus(_)))),
            "{command}"
        );
        // The code is sampled only after the DAC stands: the vendor's steps
        // to the refused one.
        same_order(stuck, &steps);
    }
}

#[test]
fn the_read_s_bound_is_its_longest_run_each_wait_at_its_longest() {
    let longest = read(idle(0, 0));
    assert_eq!(
        longest.analog().commands() as u64 * COMMAND_LONGEST,
        TEMPERATURE_BOUND.as_micros()
    );
    for idle in HostIdle::every_for(OBSERVATION_BOUND) {
        let run = read(devices(HostScript::Idle(idle), 0, 0));
        let waits = run.analog().commands() as u64 * COMMAND_WAITS;
        assert!(
            u64::from(run.micros) <= TEMPERATURE_BOUND.as_micros() + waits * SAMPLE_PAST,
            "{idle:?}: {} µs",
            run.micros
        );
    }
}
