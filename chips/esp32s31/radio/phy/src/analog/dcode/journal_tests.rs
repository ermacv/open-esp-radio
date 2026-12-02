//! The D-code and the clock generator's reset on the journal of register
//! accesses: the commands each channel makes, the codes read, the channel
//! whose frequency is not ready, the fault at each command, and the bounds.

use oer_chips_esp32s31_hal::radio::phy::registers::journal::{
    AnalogCommand, FrequencyAnswers, FrequencyReady, HostAnswers, HostEnd, HostIdle, RadioMemories,
    channel_switches, with_hardware,
};
use oer_portable_mmio::journal::{Access, Answers, JournalLog};
use oer_portable_time_virtual::VirtualCounter;
use std::vec::Vec;

use super::{DCODE_BOUND, PhyDcodeOutcome, RESET_CKGEN_BOUND, dcode, reset_ckgen};
use crate::{
    RomShortDelay,
    analog::{
        i2c::{Address, analog_i2c},
        rfpll::{
            FREQUENCY_READY_SAMPLES, SET_TABLE_FREQUENCY_BOUND,
            journal_tests::{ATTEMPTS, COMMAND_LONGEST, SAMPLE_PAST},
        },
    },
    fault::PhyFault,
    record::{PhyRecord, Transaction, WaitSite},
};

/// The D-code bytes: each code read in its own six-bit field.
fn byte(address: Address) -> Option<u8> {
    Some(match address {
        address if address == analog_i2c::rfpll::internal_dcode_0::ADDRESS => 0b1110_1011,
        address if address == analog_i2c::rfpll::internal_dcode_1::ADDRESS => 0b0101_0110,
        _ => 0b1010_0101,
    })
}

struct Run {
    result: Result<PhyDcodeOutcome, PhyFault>,
    record: PhyRecord,
    micros: u32,
    accesses: Vec<Access>,
}

fn run<A: Answers>(answers: A) -> Run {
    let mut log = JournalLog::new(answers);
    let memories = RadioMemories::new(&mut log, 0);
    let counter = VirtualCounter::new(0, 1);
    let mut record = PhyRecord::Clean;
    let result = with_hardware(&log, memories, |hardware| {
        dcode::<RomShortDelay, _>(&counter, hardware, &mut record, WaitSite::BasebandDcode)
    })
    .expect("each memory holds its block's window");
    Run {
        result,
        record,
        micros: counter.now(),
        accesses: log.accesses(),
    }
}

fn ready<A>(ready: FrequencyReady, rest: A) -> FrequencyAnswers<A> {
    FrequencyAnswers { ready, rest }
}

/// The commands of one channel: the reset's four field writes, each read
/// then written, and the two codes' reads.
const CHANNEL_COMMANDS: usize = 10;

#[test]
fn each_channel_resets_the_clock_generator_and_reads_its_two_codes() {
    use analog_i2c::rfpll::{
        dcode_0_source_select::DCODE_0_SOURCE_SELECT, dcode_1_source_select::DCODE_1_SOURCE_SELECT,
        dcode_ckgen_reset::DCODE_CKGEN_RESET, internal_dcode_0, internal_dcode_1,
    };
    let run = run(ready(
        FrequencyReady::After(0),
        HostAnswers::new(HostIdle::AtFirstRead, byte),
    ));
    let low = internal_dcode_0::INTERNAL_DCODE_0.extract(0b1110_1011);
    let high = internal_dcode_1::INTERNAL_DCODE_1.extract(0b0101_0110);
    assert!(low <= 0x3f && high <= 0x3f);
    assert_eq!(
        run.result,
        Ok(PhyDcodeOutcome {
            codes: [low, high, low, high, low, high, low, high]
        })
    );
    assert_eq!(run.record, PhyRecord::Clean);
    // Channels 1, 5, 10 and 14: their indices are MHz offsets from 2400.
    assert_eq!(channel_switches(&run.accesses), [12, 32, 57, 84]);
    let commands = AnalogCommand::of(&run.accesses);
    assert_eq!(commands.len(), 4 * CHANNEL_COMMANDS);
    // Each channel: both sources off, the reset pulsed low then high, each
    // a read of its byte and the write of its field; then the two reads.
    let written = |field: oer_chips_esp32s31_hal::radio::phy::i2c::Field, value| {
        move |command: &AnalogCommand| {
            command.address == field.address()
                && command.written.map(|byte| field.extract(byte)) == Some(value)
        }
    };
    let read = |address: Address| {
        move |command: &AnalogCommand| command.address == address && command.written.is_none()
    };
    for channel in commands.chunks(CHANNEL_COMMANDS) {
        let [
            source_0_read,
            source_0,
            source_1_read,
            source_1,
            reset_low_read,
            reset_low,
            reset_high_read,
            reset_high,
            code_0,
            code_1,
        ] = channel
        else {
            panic!("ten commands a channel: {channel:?}");
        };
        assert!(read(DCODE_0_SOURCE_SELECT.address())(source_0_read));
        assert!(written(DCODE_0_SOURCE_SELECT, 0)(source_0));
        assert!(read(DCODE_1_SOURCE_SELECT.address())(source_1_read));
        assert!(written(DCODE_1_SOURCE_SELECT, 0)(source_1));
        assert!(read(DCODE_CKGEN_RESET.address())(reset_low_read));
        assert!(written(DCODE_CKGEN_RESET, 0)(reset_low));
        assert!(read(DCODE_CKGEN_RESET.address())(reset_high_read));
        assert!(written(DCODE_CKGEN_RESET, 1)(reset_high));
        assert!(read(internal_dcode_0::ADDRESS)(code_0));
        assert!(read(internal_dcode_1::ADDRESS)(code_1));
    }
}

#[test]
fn the_dcode_ends_at_the_channel_whose_frequency_is_not_ready() {
    for channel in 0..4 {
        let run = run(ready(
            FrequencyReady::StuckFrom(channel),
            HostAnswers::new(HostIdle::AtFirstRead, byte),
        ));
        assert_eq!(run.result, Err(PhyFault::FrequencyReady), "{channel}");
        assert_eq!(
            run.record.last().map(|last| (last.site, last.transaction)),
            Some((WaitSite::BasebandDcode, Transaction::FrequencyReady)),
            "{channel}"
        );
        // The channels before it, whole.
        assert_eq!(
            HostEnd::of(&run.accesses).commands,
            channel * CHANNEL_COMMANDS,
            "{channel}"
        );
    }
}

#[test]
fn the_dcode_stops_at_each_command_and_records_it() {
    let answers = |rest| ready(FrequencyReady::After(0), rest);
    for command in 0..4 * CHANNEL_COMMANDS {
        let run = run(answers(HostAnswers::stuck_from(command, byte)));
        assert_eq!(run.result, Err(PhyFault::AnalogBus), "{command}");
        assert!(
            matches!(
                run.record.last().map(|last| (last.site, last.transaction)),
                Some((WaitSite::BasebandDcode, Transaction::AnalogBus(_)))
            ),
            "{command}"
        );
        assert_eq!(
            HostEnd::of(&run.accesses),
            HostEnd {
                commands: command + 1,
                busy_at_last_read: Some(true)
            },
            "{command}"
        );
    }
}

#[test]
fn the_dcode_waits_at_most_its_bound() {
    // Each channel's frequency ready at its poll's last sample, over every
    // host answer: a run ends done, or at the command whose wait ran out
    // with its record.
    let mut done = 0;
    for idle in HostIdle::every_for(ATTEMPTS) {
        let run = run(ready(
            FrequencyReady::After(FREQUENCY_READY_SAMPLES - 1),
            HostAnswers::new(idle, byte),
        ));
        // A table's settles and samples a channel, and each wait of the bus,
        // past its limit by its last sample.
        let commands =
            HostEnd::of(&run.accesses).commands as u64 * crate::analog::i2c::COMMAND_WAITS;
        let slack = (4 * (u64::from(FREQUENCY_READY_SAMPLES) + 2) + commands) * SAMPLE_PAST;
        assert!(
            u64::from(run.micros) <= DCODE_BOUND.as_micros() + slack,
            "{idle:?}: {} µs",
            run.micros
        );
        match run.result {
            Ok(_) => done += 1,
            Err(fault) => {
                assert_eq!(fault, PhyFault::AnalogBus, "{idle:?}");
                assert!(
                    matches!(
                        run.record.last().map(|last| (last.site, last.transaction)),
                        Some((WaitSite::BasebandDcode, Transaction::AnalogBus(_)))
                    ),
                    "{idle:?}"
                );
            }
        }
    }
    assert!(done > 1);
}

#[test]
fn the_dcode_s_bound_is_its_longest_run_with_each_wait_at_its_longest() {
    // Each channel's frequency ready at its poll's last sample: a table
    // frequency's bound a switch, and a command's two waits a command.
    let run = run(ready(
        FrequencyReady::After(FREQUENCY_READY_SAMPLES - 1),
        HostAnswers::new(HostIdle::AtFirstRead, byte),
    ));
    assert!(run.result.is_ok());
    let switches = channel_switches(&run.accesses).len() as u64;
    let commands = AnalogCommand::of(&run.accesses).len() as u64;
    assert_eq!((switches, commands), (4, 4 * CHANNEL_COMMANDS as u64));
    assert_eq!(
        switches * SET_TABLE_FREQUENCY_BOUND.as_micros() + commands * COMMAND_LONGEST,
        DCODE_BOUND.as_micros()
    );
}

#[test]
fn the_clock_generator_reset_s_bound_is_its_commands_with_each_wait_at_its_longest() {
    let (result, record, _, end) = reset(HostAnswers::new(HostIdle::AtFirstRead, byte));
    assert_eq!((result, record), (Ok(()), PhyRecord::Clean));
    assert_eq!(
        end.commands as u64 * COMMAND_LONGEST,
        RESET_CKGEN_BOUND.as_micros()
    );
}

/// The reset alone, as the wake runs it: its result, its record, the
/// microseconds its counter moved, and where it left the hosts.
fn reset<A: Answers>(answers: A) -> (Result<(), PhyFault>, PhyRecord, u32, HostEnd) {
    let mut log = JournalLog::new(answers);
    let memories = RadioMemories::new(&mut log, 0);
    let counter = VirtualCounter::new(0, 1);
    let mut record = PhyRecord::Clean;
    let result = with_hardware(&log, memories, |hardware| {
        reset_ckgen(
            &counter,
            hardware,
            &mut record,
            WaitSite::WakeClockGenerator,
        )
    })
    .expect("each memory holds its block's window");
    (result, record, counter.now(), HostEnd::of(&log.accesses()))
}

#[test]
fn the_clock_generator_reset_ends_done_or_at_the_command_that_ran_out() {
    for idle in HostIdle::every_for(ATTEMPTS) {
        let (result, record, micros, end) = reset(HostAnswers::new(idle, byte));
        // Two waits a command, each past its limit by its last sample.
        let waits = end.commands as u64 * crate::analog::i2c::COMMAND_WAITS;
        assert!(
            u64::from(micros) <= RESET_CKGEN_BOUND.as_micros() + waits * SAMPLE_PAST,
            "{idle:?}: {micros} µs"
        );
        match result {
            Ok(()) => {
                assert_eq!(record, PhyRecord::Clean, "{idle:?}");
                assert_eq!(end.commands, 8, "{idle:?}");
            }
            Err(fault) => {
                assert_eq!(fault, PhyFault::AnalogBus, "{idle:?}");
                assert!(
                    matches!(
                        record.last().map(|last| (last.site, last.transaction)),
                        Some((WaitSite::WakeClockGenerator, Transaction::AnalogBus(_)))
                    ),
                    "{idle:?}"
                );
            }
        }
    }
    for command in 0..8 {
        let (result, _, _, end) = reset(HostAnswers::stuck_from(command, byte));
        assert_eq!(result, Err(PhyFault::AnalogBus), "{command}");
        assert_eq!(end.commands, command + 1, "{command}");
    }
}
