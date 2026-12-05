//! The frequency's four procedures on the journal of register accesses:
//! the memory words the table and the capacitor correction write, the
//! frequency publication cold and at the wake, and the channel frequency's
//! initialization with its record, its bound and the fault at each command.

use oer_chips_esp32s31_hal::radio::phy::registers::journal::{
    AnalogCommand, CountedHostAnswers, FrequencyMemoryWrite, HostAnswers, HostEnd, HostIdle,
    RadioMemories, last_channel_index, with_hardware,
};
use oer_tools_test_journal::{Access, Answers, JournalLog};
use std::vec::Vec;

use super::{
    CHANNEL_FREQUENCY_INIT_BOUND, FREQUENCY_I2C_BOUND, PHY_FREQUENCY_MEMORY_MODE,
    PHY_FREQUENCY_TABLE_ENTRY_COUNT, PHY_RF_FREQUENCY_MEMORY_WRITE_MODE,
    PhyChannelFrequencyInitOutcome, PhyChannelFrequencyInitRequest, PhyFrequencyCapCorrection,
    PhyFrequencyCapMemoryRequest, PhyFrequencyI2cOutcome, PhyFrequencyI2cRequest,
    PhyFrequencyTableOutcome, PhyFrequencyTableParameters, PhyFrequencyTableRequest, RecordWord,
    TableEntry, cap_memory, channel_frequency_init, frequency_i2c, frequency_i2c_descriptor,
    frequency_table, payload_bits, phy_frequency_cap_adjusted_word, phy_frequency_channel_index,
    phy_frequency_memory_record, read_word, record_address,
};
use crate::{
    RomShortDelay,
    analog::{
        i2c::{Address, analog_i2c},
        rfpll::{
            CAP_SEARCH_SAMPLES_PER_DIRECTION, LOCK_ATTEMPTS,
            journal_tests::{
                ATTEMPTS, CAP_SETTLE_LONGEST, COMMAND_LONGEST, Lock, SAMPLE_PAST, Synthesizer,
                longest, longest_waits, programmed,
            },
        },
    },
    fault::PhyFault,
    record::{PhyRecord, Transaction, WaitSite},
};

/// The memory writes `expected` names: each address, data word and mode.
fn words(writes: &[FrequencyMemoryWrite]) -> Vec<(u16, u32, u8)> {
    writes
        .iter()
        .map(|write| (write.address.get(), write.data, write.mode))
        .collect()
}

/// The table's 85 records, three words each, in their order.
fn table_words(request: PhyFrequencyTableRequest) -> Vec<(u16, u32, u8)> {
    let mut expected = Vec::new();
    let mut entry = Some(TableEntry::FIRST);
    while let Some(current) = entry {
        let record = phy_frequency_memory_record(request, current.index());
        let mut word = Some(RecordWord::CapAndSdm);
        while let Some(written) = word {
            expected.push((
                record_address(current, written).get(),
                payload_bits(record.word(written)),
                PHY_FREQUENCY_MEMORY_MODE,
            ));
            word = written.next();
        }
        entry = current.next();
    }
    expected
}

const TABLE: PhyFrequencyTableRequest = PhyFrequencyTableRequest {
    parameters: PhyFrequencyTableParameters {
        crystal_selector: 1,
        middle_xtal_duty: 0x1b,
        outer_xtal_duty: 0x24,
        sdm_register_six_upper: 0b1010_1000,
    },
    low_frequency_cap: 0x0a0,
    high_frequency_cap: 0x1f0,
};

#[test]
fn the_table_writes_the_three_words_of_each_of_its_eighty_five_records() {
    let mut log = JournalLog::new(HostAnswers::new(HostIdle::AtFirstRead, |_| None));
    let memories = RadioMemories::new(&mut log, 0);
    let outcome = with_hardware(&log, memories, |hardware| frequency_table(hardware, TABLE))
        .expect("each memory holds its block's window");
    assert_eq!(
        outcome,
        PhyFrequencyTableOutcome {
            entries_written: PHY_FREQUENCY_TABLE_ENTRY_COUNT,
            low_frequency_cap: TABLE.low_frequency_cap,
            high_frequency_cap: TABLE.high_frequency_cap,
        }
    );
    let accesses = log.accesses();
    let written = words(&FrequencyMemoryWrite::of(&accesses));
    assert_eq!(
        written.len(),
        3 * usize::from(PHY_FREQUENCY_TABLE_ENTRY_COUNT)
    );
    assert_eq!(written, table_words(TABLE));
    // No bus and no wait.
    assert!(AnalogCommand::of(&accesses).is_empty());
}

/// The capacitor correction over a memory whose every read finds `fill`.
fn corrected(fill: u32, delta: i16) -> (super::PhyFrequencyCapMemoryOutcome, Vec<Access>) {
    let mut log = JournalLog::new(HostAnswers::new(HostIdle::AtFirstRead, |_| None));
    let memories = RadioMemories::new(&mut log, fill);
    let request = PhyFrequencyCapMemoryRequest {
        correction: PhyFrequencyCapCorrection::from_delta(delta),
        current_channel: 6,
    };
    let outcome = with_hardware(&log, memories, |hardware| cap_memory(hardware, request))
        .expect("each memory holds its block's window");
    (outcome, log.accesses())
}

#[test]
fn the_capacitor_correction_writes_each_entry_corrected_within_nine_bits_and_restores_the_channel()
{
    for (fill, delta) in [(0x0000_0080, 5), (0x0000_0180, -2), (0x0000_01f0, 40)] {
        let (outcome, accesses) = corrected(fill, delta);
        let correction = PhyFrequencyCapCorrection::from_delta(delta);
        let adjusted = phy_frequency_cap_adjusted_word(read_word(fill), correction)
            .expect("these codes stay within nine bits");
        let mut expected = Vec::new();
        let mut entry = Some(TableEntry::FIRST);
        while let Some(current) = entry {
            expected.push((
                record_address(current, RecordWord::CapAndSdm).get(),
                adjusted.bits(),
                PHY_RF_FREQUENCY_MEMORY_WRITE_MODE,
            ));
            entry = current.next();
        }
        assert_eq!(
            words(&FrequencyMemoryWrite::of(&accesses)),
            expected,
            "{fill:#x} {delta}"
        );
        assert_eq!(outcome.entries_updated, PHY_FREQUENCY_TABLE_ENTRY_COUNT);
        assert_eq!(outcome.entries_out_of_range, 0);
        assert_eq!(outcome.correction, correction);
        assert_eq!(
            outcome.restored_frequency_index,
            phy_frequency_channel_index(6)
        );
        // The channel index restored after the last entry's write.
        assert_eq!(
            last_channel_index(&accesses),
            Some(phy_frequency_channel_index(6))
        );
        assert!(AnalogCommand::of(&accesses).is_empty());
    }
}

#[test]
fn an_entry_whose_corrected_code_leaves_nine_bits_is_not_written_and_is_counted() {
    for (fill, delta) in [(0x0000_0000, -5), (0x0000_01f0, 40 + 0x1ff)] {
        let correction = PhyFrequencyCapCorrection::from_delta(delta);
        assert_eq!(
            phy_frequency_cap_adjusted_word(read_word(fill), correction),
            None
        );
        let (outcome, accesses) = corrected(fill, delta);
        assert!(FrequencyMemoryWrite::of(&accesses).is_empty(), "{fill:#x}");
        assert_eq!(outcome.entries_updated, 0);
        assert_eq!(
            outcome.entries_out_of_range,
            PHY_FREQUENCY_TABLE_ENTRY_COUNT
        );
        // The channel index is restored either way.
        assert_eq!(
            outcome.restored_frequency_index,
            phy_frequency_channel_index(6)
        );
        assert_eq!(
            last_channel_index(&accesses),
            Some(phy_frequency_channel_index(6))
        );
    }
}

/// The publication's three snapshot bytes.
fn snapshot(address: Address) -> Option<u8> {
    use analog_i2c::{
        bbtop::shared_rx_gain_calibration_enable::SHARED_RX_GAIN_CALIBRATION_ENABLE,
        rfpll::capacitor_search_enable::CAPACITOR_SEARCH_ENABLE, sdm::update_enable::UPDATE_ENABLE,
    };
    if address == CAPACITOR_SEARCH_ENABLE.address() {
        Some(0x5a)
    } else if address == UPDATE_ENABLE.address() {
        Some(0x8f)
    } else if address == SHARED_RX_GAIN_CALIBRATION_ENABLE.address() {
        Some(0x10)
    } else {
        None
    }
}

struct Published {
    result: Result<PhyFrequencyI2cOutcome, PhyFault>,
    record: PhyRecord,
    micros: u32,
    accesses: Vec<Access>,
}

fn publish<A: Answers>(answers: A, request: PhyFrequencyI2cRequest) -> Published {
    let mut log = JournalLog::new(answers);
    let memories = RadioMemories::new(&mut log, 0);
    let counter = log.time();
    let mut record = PhyRecord::Clean;
    let result = with_hardware(&log, memories, |hardware| {
        frequency_i2c(
            counter,
            hardware,
            request,
            &mut record,
            WaitSite::WakeFrequencyI2c,
        )
    })
    .expect("each memory holds its block's window");
    Published {
        result,
        record,
        micros: counter.now(),
        accesses: log.accesses(),
    }
}

/// The publication's commands: the snapshot's field write, a read and a
/// write, and the three bytes' reads.
const PUBLICATION_COMMANDS: usize = 5;

#[test]
fn a_cold_publication_writes_the_command_memory_and_a_wake_s_does_not() {
    for bit in [false, true] {
        let cold = publish(
            HostAnswers::new(HostIdle::AtFirstRead, snapshot),
            PhyFrequencyI2cRequest::cold(bit),
        );
        let wake = publish(
            HostAnswers::new(HostIdle::AtFirstRead, snapshot),
            PhyFrequencyI2cRequest::retained_wake(bit),
        );
        let (cold_outcome, wake_outcome) = (
            cold.result.expect("cold done"),
            wake.result.expect("wake done"),
        );
        // The snapshot reads the bytes as the bus gives them, the search's
        // enable written first.
        assert_eq!(cold_outcome, wake_outcome, "{bit}");
        assert_eq!(cold_outcome.rfpll_register_0b, 0x5a);
        assert_eq!(cold_outcome.sdm_register_0, 0x8f);
        assert_eq!(cold_outcome.front_end_register_3, 0x10);
        for run in [&cold, &wake] {
            assert_eq!(HostEnd::of(&run.accesses).commands, PUBLICATION_COMMANDS);
            assert_eq!(run.record, PhyRecord::Clean);
        }
        // The cold publication writes each descriptor's copies from the
        // three bytes; the wake's writes none.
        let mut expected = Vec::new();
        for index in 0..11 {
            let descriptor = frequency_i2c_descriptor(
                index,
                cold_outcome.rfpll_register_0b,
                cold_outcome.sdm_register_0,
                cold_outcome.front_end_register_3,
                bit,
            );
            for copy in 0..descriptor.memory_write_count() {
                let (address, value, mode) = descriptor.memory_write(copy);
                expected.push((address.get(), payload_bits(value), mode));
            }
        }
        let written = words(&FrequencyMemoryWrite::of(&cold.accesses));
        assert_eq!(written, expected, "{bit}");
        // The command memory as the ROM's arithmetic gives it for these
        // three bytes: eleven descriptors, the last in three copies, the
        // parameter bit in the outer two.
        assert_eq!(written.len(), 13);
        assert_eq!(written[2], (9, 0x0087_0063, 7));
        assert_eq!(written[7], (12, 0x008f_0063, 7));
        assert_eq!(written[8], (15, 0x005a_0b62, 7));
        let outer = if bit { 0x0014_0367 } else { 0x0010_0367 };
        assert_eq!(
            written[10..],
            [(0, outer, 7), (3, 0x0010_0367, 7), (6, outer, 7)],
            "{bit}"
        );
        assert!(FrequencyMemoryWrite::of(&wake.accesses).is_empty(), "{bit}");
    }
}

#[test]
fn the_wake_s_publication_ends_done_or_at_the_command_that_ran_out_within_its_bound() {
    for bit in [false, true] {
        let request = PhyFrequencyI2cRequest::retained_wake(bit);
        for idle in HostIdle::every_for(oer_portable_time::Duration::from_micros(u64::from(
            ATTEMPTS,
        ))) {
            let run = publish(HostAnswers::new(idle, snapshot), request);
            // Two waits a command, each past its limit by its last sample.
            let commands =
                HostEnd::of(&run.accesses).commands as u64 * crate::analog::i2c::COMMAND_WAITS;
            assert!(
                u64::from(run.micros) <= FREQUENCY_I2C_BOUND.as_micros() + commands * SAMPLE_PAST,
                "{idle:?}: {} µs",
                run.micros
            );
            match run.result {
                Ok(_) => assert_eq!(run.record, PhyRecord::Clean, "{idle:?}"),
                Err(fault) => {
                    assert_eq!(fault, PhyFault::AnalogBus, "{idle:?}");
                    assert!(
                        matches!(
                            run.record.last().map(|last| (last.site, last.transaction)),
                            Some((WaitSite::WakeFrequencyI2c, Transaction::AnalogBus(_)))
                        ),
                        "{idle:?}"
                    );
                }
            }
        }
        for command in 0..PUBLICATION_COMMANDS {
            let run = publish(HostAnswers::stuck_from(command, snapshot), request);
            assert_eq!(
                run.result.map(|_| ()),
                Err(PhyFault::AnalogBus),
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
}

const CHANNEL_INIT: PhyChannelFrequencyInitRequest = PhyChannelFrequencyInitRequest {
    frequency_register_mode:
        oer_chips_esp32s31_hal::types::FrequencyRegisterMode::ParameterOverride,
    frequency_table_initialized: false,
    crystal_selector: 1,
    middle_xtal_duty: 0x1b,
    outer_xtal_duty: 0x24,
    front_end_parameter_bit: true,
};

struct Initialized {
    result: Result<PhyChannelFrequencyInitOutcome, PhyFault>,
    record: PhyRecord,
    micros: u32,
    accesses: Vec<Access>,
}

fn initialize<A: Answers>(answers: A, request: PhyChannelFrequencyInitRequest) -> Initialized {
    let mut log = JournalLog::new(answers);
    let memories = RadioMemories::new(&mut log, 0);
    let counter = log.time();
    let mut record = PhyRecord::Clean;
    let result = with_hardware(&log, memories, |hardware| {
        channel_frequency_init::<RomShortDelay, _>(counter, hardware, request, &mut record)
    })
    .expect("each memory holds its block's window");
    Initialized {
        result,
        record,
        micros: counter.now(),
        accesses: log.accesses(),
    }
}

#[test]
fn a_cold_initialization_calibrates_three_frequencies_and_publishes_the_table_from_the_outer_two() {
    let run = initialize(
        Synthesizer::SHORT.answers(HostIdle::AtFirstRead),
        CHANNEL_INIT,
    );
    let outcome = run.result.expect("done");
    let calibration = outcome
        .calibration
        .expect("a table not built is calibrated");
    assert!(outcome.table_is_initialized && !outcome.table_was_initialized);
    for point in [calibration.nominal, calibration.low, calibration.high] {
        assert!(point.lock_observed);
        assert_eq!(point.initial_cap, Synthesizer::SHORT.calibrated);
    }
    assert_eq!(run.record, PhyRecord::Clean);
    // The table from the low and high runs' capacitors, then the cold
    // publication's command memory.
    let table = PhyFrequencyTableRequest {
        parameters: PhyFrequencyTableParameters {
            crystal_selector: CHANNEL_INIT.crystal_selector,
            middle_xtal_duty: CHANNEL_INIT.middle_xtal_duty,
            outer_xtal_duty: CHANNEL_INIT.outer_xtal_duty,
            // These answers give the SDM byte the command's own data, zero.
            sdm_register_six_upper: 0,
        },
        low_frequency_cap: calibration.low.final_cap,
        high_frequency_cap: calibration.high.final_cap,
    };
    assert_eq!(
        calibration.table,
        PhyFrequencyTableOutcome {
            entries_written: PHY_FREQUENCY_TABLE_ENTRY_COUNT,
            low_frequency_cap: table.low_frequency_cap,
            high_frequency_cap: table.high_frequency_cap,
        }
    );
    let written = words(&FrequencyMemoryWrite::of(&run.accesses));
    let table_words = table_words(table);
    assert_eq!(written.get(..table_words.len()), Some(&table_words[..]));
    assert!(written.len() > table_words.len());
}

#[test]
fn the_table_takes_its_low_capacitor_from_the_low_run_and_its_high_from_the_high_run() {
    use analog_i2c::rfpll::calibrated_capacitor_low;
    let synthesizer = Synthesizer::SHORT;
    // Each read of the calibrated capacitor finds another code, so the
    // three runs end at three capacitors.
    let answers = CountedHostAnswers::new(HostIdle::AtFirstRead, move |address, earlier| {
        if address == calibrated_capacitor_low::ADDRESS {
            let step = u8::try_from(earlier).unwrap_or(u8::MAX);
            Some(0x20_u8.wrapping_add(0x30_u8.wrapping_mul(step)))
        } else {
            synthesizer.byte(address, earlier)
        }
    });
    let run = initialize(answers, CHANNEL_INIT);
    let calibration = run
        .result
        .expect("done")
        .calibration
        .expect("a table not built is calibrated");
    assert_ne!(calibration.low.final_cap, calibration.high.final_cap);
    assert_eq!(
        (
            calibration.table.low_frequency_cap,
            calibration.table.high_frequency_cap
        ),
        (calibration.low.final_cap, calibration.high.final_cap)
    );
    let table = PhyFrequencyTableRequest {
        parameters: PhyFrequencyTableParameters {
            crystal_selector: CHANNEL_INIT.crystal_selector,
            middle_xtal_duty: CHANNEL_INIT.middle_xtal_duty,
            outer_xtal_duty: CHANNEL_INIT.outer_xtal_duty,
            sdm_register_six_upper: 0,
        },
        low_frequency_cap: calibration.low.final_cap,
        high_frequency_cap: calibration.high.final_cap,
    };
    let written = words(&FrequencyMemoryWrite::of(&run.accesses));
    let table_words = table_words(table);
    assert_eq!(written.get(..table_words.len()), Some(&table_words[..]));
}

#[test]
fn a_publication_ends_with_the_number_addresses_cold_and_at_the_wake() {
    use oer_chips_esp32s31_hal::radio::phy::frequency::configure_i2c_number_addresses;
    for request in [
        PhyFrequencyI2cRequest::cold(false),
        PhyFrequencyI2cRequest::retained_wake(true),
    ] {
        let run = publish(
            HostAnswers::new(HostIdle::AtFirstRead, |_| Some(0b1010_0101)),
            request,
        );
        let outcome = run.result.expect("done");
        // The HAL's publication of the outcome's addresses, alone.
        let mut log = JournalLog::new(HostAnswers::new(HostIdle::AtFirstRead, |_| None));
        let memories = RadioMemories::new(&mut log, 0);
        with_hardware(&log, memories, |hardware| {
            configure_i2c_number_addresses(hardware, outcome.number_addresses);
        })
        .expect("each memory holds its block's window");
        let addresses = log.accesses();
        assert!(!addresses.is_empty());
        assert!(run.accesses.ends_with(&addresses), "{request:?}");
    }
}

#[test]
fn a_lock_not_seen_in_the_initialization_is_recorded_and_it_goes_on() {
    let run = initialize(
        Synthesizer {
            lock: Lock::Never,
            ..Synthesizer::SHORT
        }
        .answers(HostIdle::AtFirstRead),
        CHANNEL_INIT,
    );
    let calibration = run
        .result
        .expect("a lock not seen goes on")
        .calibration
        .expect("calibrated");
    for point in [calibration.nominal, calibration.low, calibration.high] {
        assert!(!point.lock_observed);
    }
    assert_eq!(
        run.record.last().map(|last| (last.site, last.transaction)),
        Some((WaitSite::ChannelFrequencyInit, Transaction::RfpllLock))
    );
}

#[test]
fn a_built_table_skips_the_calibration_and_publishes_alone() {
    let run = initialize(
        Synthesizer::SHORT.answers(HostIdle::AtFirstRead),
        PhyChannelFrequencyInitRequest {
            frequency_table_initialized: true,
            ..CHANNEL_INIT
        },
    );
    let outcome = run.result.expect("done");
    assert_eq!(outcome.calibration, None);
    assert!(outcome.table_was_initialized && outcome.table_is_initialized);
    assert_eq!(HostEnd::of(&run.accesses).commands, PUBLICATION_COMMANDS);
    assert_eq!(run.record, PhyRecord::Clean);
}

#[test]
fn the_initialization_stops_at_each_command_and_records_it() {
    let whole = initialize(
        Synthesizer::SHORT.answers(HostIdle::AtFirstRead),
        CHANNEL_INIT,
    );
    assert!(whole.result.is_ok());
    for command in 0..HostEnd::of(&whole.accesses).commands {
        let run = initialize(Synthesizer::SHORT.stuck_from(command), CHANNEL_INIT);
        assert_eq!(
            run.result.map(|_| ()),
            Err(PhyFault::AnalogBus),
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
        assert!(
            matches!(
                run.record.last().map(|last| (last.site, last.transaction)),
                Some((WaitSite::ChannelFrequencyInit, Transaction::AnalogBus(_)))
            ),
            "{command}"
        );
    }
}

#[test]
fn the_initialization_s_bound_is_its_longest_run_with_each_wait_at_its_longest() {
    let run = initialize(longest(HostIdle::AtFirstRead), CHANNEL_INIT);
    assert!(run.result.is_ok());
    // Three direct runs and the initialization's own commands. Its preset
    // of the capacitor (0xc8, the ninth bit off) is a code no settle
    // follows.
    let programmed = programmed(&AnalogCommand::of(&run.accesses));
    assert_eq!(programmed.first(), Some(&0x0c8));
    assert_eq!(
        longest_waits(&run.accesses, 3) - CAP_SETTLE_LONGEST,
        CHANNEL_FREQUENCY_INIT_BOUND.as_micros()
    );
}

#[test]
fn the_publication_s_bound_is_its_commands_with_each_wait_at_its_longest() {
    for request in [
        PhyFrequencyI2cRequest::cold(false),
        PhyFrequencyI2cRequest::retained_wake(true),
    ] {
        let run = publish(HostAnswers::new(HostIdle::AtFirstRead, snapshot), request);
        assert!(run.result.is_ok(), "{request:?}");
        assert_eq!(
            AnalogCommand::of(&run.accesses).len() as u64 * COMMAND_LONGEST,
            FREQUENCY_I2C_BOUND.as_micros(),
            "{request:?}"
        );
    }
}

#[test]
fn the_initialization_waits_at_most_its_bound() {
    // The longest runs: three direct runs with the lock never seen and both
    // directions to their bound, over every host answer; a run ends done, or
    // at the command whose wait ran out with its record.
    let settles =
        3 * (u64::from(LOCK_ATTEMPTS) + 2 * u64::from(CAP_SEARCH_SAMPLES_PER_DIRECTION) + 1);
    let mut done = 0;
    for idle in HostIdle::every_for(oer_portable_time::Duration::from_micros(u64::from(
        ATTEMPTS,
    ))) {
        let run = initialize(
            Synthesizer {
                lock: Lock::Never,
                calibrated: 100,
                statuses: &[],
                then: 3,
            }
            .answers(idle),
            CHANNEL_INIT,
        );
        let commands =
            HostEnd::of(&run.accesses).commands as u64 * crate::analog::i2c::COMMAND_WAITS;
        assert!(
            u64::from(run.micros)
                <= CHANNEL_FREQUENCY_INIT_BOUND.as_micros() + (settles + commands) * SAMPLE_PAST,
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
                        Some((WaitSite::ChannelFrequencyInit, Transaction::AnalogBus(_)))
                    ),
                    "{idle:?}"
                );
            }
        }
    }
    assert!(done > 1);
}
