//! The temperature read on the journal of register accesses: the DAC it
//! reads, primes and writes, the code it samples, the fault at each
//! command, the DAC outside the table, and its bound.

use std::vec::Vec;

use oer_chips_esp32s31_hal::radio::phy::registers::journal::{
    AnalogCommand, CountedHostAnswers, HostAnswers, HostEnd, HostIdle, RadioMemories, SensorCode,
    with_hardware,
};
use oer_tools_test_journal::{Access, Answers, JournalLog};

use super::{PhyTemperatureOutcome, TEMPERATURE_BOUND, temperature};
use crate::{
    analog::{
        i2c::{Address, analog_i2c},
        rfpll::journal_tests::{ATTEMPTS, COMMAND_LONGEST, SAMPLE_PAST},
    },
    fault::PhyFault,
    record::{PhyRecord, Transaction, WaitSite},
};
use oer_chips_esp32s31_hal::regions;

const SITE: WaitSite = WaitSite::ChannelTemperature;

/// What a read ended in: its result, its record, the microseconds its
/// counter moved, and its accesses.
struct Run {
    result: Result<PhyTemperatureOutcome, PhyFault>,
    record: PhyRecord,
    micros: u32,
    accesses: Vec<Access>,
}

impl Run {
    fn commands(&self) -> Vec<AnalogCommand> {
        AnalogCommand::of(&self.accesses)
    }

    /// The DACs the read wrote.
    fn written(&self) -> Vec<u8> {
        let field = analog_i2c::saradc::i2c_saradc_tsens_dac::I2C_SARADC_TSENS_DAC;
        self.commands()
            .iter()
            .filter(|command| command.address == field.address())
            .filter_map(|command| command.written)
            .map(|byte| field.extract(byte))
            .collect()
    }

    /// Whether the read sampled the sensor's code.
    fn sampled(&self) -> bool {
        self.accesses
            .iter()
            .any(|access| access.region == regions::LP_TSENS)
    }
}

fn read<A: Answers>(answers: A) -> Run {
    let mut log = JournalLog::new(answers);
    let memories = RadioMemories::new(&mut log, 0);
    let counter = log.time();
    let mut record = PhyRecord::Clean;
    let result = with_hardware(&log, memories, |hardware| {
        temperature(counter, hardware, &mut record, SITE)
    })
    .expect("each memory holds its block's window");
    Run {
        result,
        record,
        micros: counter.now(),
        accesses: log.accesses(),
    }
}

/// The DAC's byte as the bus reads it, with the DAC `dac`.
fn dac_byte(dac: u8) -> impl Fn(Address) -> Option<u8> + Copy {
    move |address| {
        let field = analog_i2c::saradc::i2c_saradc_tsens_dac::I2C_SARADC_TSENS_DAC;
        (address == field.address()).then(|| field.place(dac).expect("a DAC").apply(0))
    }
}

fn sensor(dac: u8, code: u8, idle: HostIdle) -> SensorCode<impl Answers + Clone> {
    SensorCode {
        code,
        rest: CountedHostAnswers::new(idle, move |address, _| dac_byte(dac)(address)),
    }
}

/// The outcome of a read that found the DAC its range names.
const fn outcome(temperature: i16, sensor_index: u8, next_dac: u8) -> PhyTemperatureOutcome {
    PhyTemperatureOutcome {
        temperature,
        sensor_index,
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
        (5, 79, 0),
        (7, 51, 1),
        (15, 23, 2),
        (11, -4, 3),
        (10, -32, 4),
    ] {
        let run = read(sensor(dac, 100, HostIdle::AtFirstRead));
        assert_eq!(run.result, Ok(outcome(temperature, index, dac)), "{dac}");
        assert_eq!(run.written(), [], "{dac}");
        assert!(run.sampled());
        assert_eq!(run.record, PhyRecord::Clean);
    }
}

#[test]
fn a_table_dac_selects_its_range_and_a_temperature_outside_it_writes_the_named_one() {
    for (dac, code, expected, written) in [
        // In its range: the DAC's read alone.
        (15, 100, outcome(23, 2, 15), &[][..]),
        (7, 200, outcome(95, 1, 7), &[]),
        // Out of its range above and below.
        (15, 255, outcome(91, 2, 7), &[7]),
        (15, 0, outcome(-20, 2, 11), &[11]),
        // Out of the first range above its top: the same DAC written again,
        // as the vendor's does.
        (5, 255, outcome(147, 0, 5), &[5]),
        // The reset DAC: primed to the first range's, then in and out of it.
        (0, 100, outcome(79, 0, 5), &[5]),
        (0, 0, outcome(35, 0, 15), &[5, 15]),
    ] {
        let run = read(sensor(dac, code, HostIdle::AtFirstRead));
        // The outcome names the DAC the read found, the reset one included.
        let expected = PhyTemperatureOutcome {
            found_dac: dac,
            ..expected
        };
        assert_eq!(run.result, Ok(expected), "{dac} {code}");
        assert_eq!(run.written(), written, "{dac} {code}");
        assert_eq!(run.commands().len(), 1 + 2 * written.len(), "{dac} {code}");
        assert!(run.sampled());
        assert_eq!(run.record, PhyRecord::Clean);
    }
}

#[test]
fn a_dac_outside_the_table_is_the_hardware_s_fault_and_nothing_is_sampled_or_written() {
    for dac in [1, 4, 6, 9, 12, 14] {
        let run = read(sensor(dac, 100, HostIdle::AtFirstRead));
        assert_eq!(run.result, Err(PhyFault::TemperatureDac), "{dac}");
        assert_eq!(run.commands().len(), 1);
        assert!(!run.sampled());
        assert_eq!(
            run.record.last().map(|last| (last.site, last.transaction)),
            Some((SITE, Transaction::TemperatureDac(dac)))
        );
    }
}

#[test]
fn the_read_stops_at_each_command_and_records_it() {
    for command in 0..5 {
        let run = read(SensorCode {
            code: 0,
            rest: HostAnswers::stuck_from(command, dac_byte(0)),
        });
        assert_eq!(run.result, Err(PhyFault::AnalogBus), "{command}");
        assert_eq!(
            HostEnd::of(&run.accesses),
            HostEnd {
                commands: command + 1,
                busy_at_last_read: Some(true)
            }
        );
        assert!(
            matches!(
                run.record.last().map(|last| (last.site, last.transaction)),
                Some((SITE, Transaction::AnalogBus(_)))
            ),
            "{command}"
        );
        // The code is sampled only after the DAC stands.
        assert_eq!(run.sampled(), command >= 3, "{command}");
    }
}

#[test]
fn the_read_s_bound_is_its_longest_run_each_wait_at_its_longest() {
    let longest = read(sensor(0, 0, HostIdle::AtFirstRead));
    assert_eq!(
        longest.commands().len() as u64 * COMMAND_LONGEST,
        TEMPERATURE_BOUND.as_micros()
    );
    for idle in HostIdle::every_for(oer_portable_time::Duration::from_micros(u64::from(
        ATTEMPTS,
    ))) {
        let run = read(sensor(0, 0, idle));
        let waits = run.commands().len() as u64 * crate::analog::i2c::COMMAND_WAITS;
        assert!(
            u64::from(run.micros) <= TEMPERATURE_BOUND.as_micros() + waits * SAMPLE_PAST,
            "{idle:?}: {} µs",
            run.micros
        );
    }
}
