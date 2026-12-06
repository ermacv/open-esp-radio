//! The frequency's four procedures on the journal of register accesses,
//! over the synthesizer's, the analog master's and the RFPLL's models: the
//! memory words the table and the capacitor correction leave, the
//! frequency publication cold and at the wake, and the channel frequency's
//! initialization with its record, its bound and the fault at each command.

use oer_chips_esp32s31_hal::{
    layouts::{
        PhyFrequencyI2cCommandCommand, PhyFrequencyMemoryRecordCapAndSdm,
        PhyFrequencyMemoryRecordSdmHigh, PhyFrequencyMemoryRecordXtalDuty,
    },
    peripherals::analog_bus::{self, model::bus_view, routed, routed_field},
    radio::{
        domain::PhyHardware,
        phy::{
            devices::{
                AnalogAsWritten, AnalogMaster, AnalogSpace, FrequencySynthesizer, HostScript,
                PbusScript, PhyDevices, WifiBaseband,
            },
            frequency::{
                FrequencyMemoryAddress, FrequencyMemoryPayload, PhyFrequencyI2cNumberAddresses,
                configure_i2c_number_addresses, write_memory,
            },
            registers::{
                analog_master,
                journal::{
                    AnalogCommand, HostIdle, JournalPlacement, RadioMemories, with_hardware,
                },
            },
        },
    },
};
use oer_tools_test_journal::{
    Access, AsWritten, JournalLog, Unmarked, compare_runs, compare_runs_by,
};
use std::{collections::BTreeMap, vec::Vec};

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
                CAP_SETTLE_LONGEST, COMMAND_LONGEST, CountedSpace, LONGEST, Lock,
                OBSERVATION_BOUND, SAMPLE_PAST, Synthesizer, longest_waits, programmed,
            },
        },
    },
    fault::PhyFault,
    journal_runs::{Mark, Marking, poll},
    record::{PhyRecord, Transaction, WaitSite},
};

/// The models of a run: the analog master as `script` says over `space`,
/// the synthesizer's memory latching `unwritten` where nothing was stored.
type Devices<S> = PhyDevices<AsWritten, S>;

fn devices<S: AnalogSpace>(script: HostScript, space: S, unwritten: u32) -> Devices<S> {
    let mut devices = PhyDevices::with_analog(
        PbusScript::Idle(HostIdle::AtFirstRead),
        WifiBaseband::Enabled,
        AnalogMaster::new(script, space),
        AsWritten,
    );
    devices.frequency = FrequencySynthesizer::new(unwritten);
    devices
}

/// The models with the hosts idle at once over registers that read as
/// written.
fn idle(unwritten: u32) -> Devices<AnalogAsWritten> {
    devices(
        HostScript::Idle(HostIdle::AtFirstRead),
        AnalogAsWritten::new(0),
        unwritten,
    )
}

type Hardware<'h, 'a, S> = PhyHardware<'h, JournalPlacement<'a, Devices<S>, Unmarked>>;

fn on_journal<S: AnalogSpace, R>(
    log: &mut JournalLog<Devices<S>>,
    run: impl FnOnce(&mut Hardware<'_, '_, S>) -> R,
) -> R {
    let memories = RadioMemories::new(log, 0);
    with_hardware(&*log, memories, run).expect("each memory holds its block's window")
}

/// The words the synthesizer's memory holds: each address, data word and
/// mode, by address.
fn stored(frequency: &FrequencySynthesizer) -> Vec<(u16, u32, u8)> {
    frequency
        .words()
        .into_iter()
        .map(|(address, word)| (address, word.data, word.mode))
        .collect()
}

/// `writes` as a memory holds them: by address, the last write of each.
fn by_address(writes: &[(u16, u32, u8)]) -> Vec<(u16, u32, u8)> {
    let memory: BTreeMap<u16, (u32, u8)> = writes
        .iter()
        .map(|&(address, data, mode)| (address, (data, mode)))
        .collect();
    memory
        .into_iter()
        .map(|(address, (data, mode))| (address, data, mode))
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
fn the_table_stores_the_three_words_of_each_of_its_eighty_five_records() {
    let mut log = JournalLog::new(idle(0));
    let outcome = on_journal(&mut log, |hardware| frequency_table(hardware, TABLE));
    assert_eq!(
        outcome,
        PhyFrequencyTableOutcome {
            entries_written: PHY_FREQUENCY_TABLE_ENTRY_COUNT,
            low_frequency_cap: TABLE.low_frequency_cap,
            high_frequency_cap: TABLE.high_frequency_cap,
        }
    );
    let written = stored(&log.answers().frequency);
    assert_eq!(
        written.len(),
        3 * usize::from(PHY_FREQUENCY_TABLE_ENTRY_COUNT)
    );
    assert_eq!(written, by_address(&table_words(TABLE)));
    // No bus and no wait.
    assert_eq!(log.answers().analog.commands(), 0);
}

#[test]
fn the_table_writes_each_record_s_three_words_entry_by_entry() {
    // The words as the memory holds them after the procedure: their
    // content is the test above's; here they only fill the expectation.
    let mut log = JournalLog::new(idle(0));
    on_journal(&mut log, |hardware| frequency_table(hardware, TABLE));
    let frequency = &log.answers().frequency;
    let data = |address: u16| {
        frequency
            .word(address)
            .expect("the procedure stored the word")
            .data
    };
    let difference = compare_runs(
        || idle(0),
        |log| {
            on_journal(log, |hardware| {
                frequency_table(hardware, TABLE);
            })
        },
        |log| {
            on_journal(log, |hardware| {
                // SOURCE: ROM_REV0_PHY_FREQUENCY_CHANNEL
                // (`phy_get_rf_freq_init`, `phy_get_freq_mem_addr`): entries
                // 0 to 84, each record's capacitor and SDM low word, SDM high
                // word and crystal-duty word at 0x20 + 7 × entry + 3 × word,
                // mode 7.
                for entry in 0..85_u16 {
                    let first = 0x20 + 7 * entry;
                    let words = [
                        FrequencyMemoryPayload::CapAndSdm(
                            PhyFrequencyMemoryRecordCapAndSdm::from_bits(data(first)),
                        ),
                        FrequencyMemoryPayload::SdmHigh(
                            PhyFrequencyMemoryRecordSdmHigh::from_bits(data(first + 3)),
                        ),
                        FrequencyMemoryPayload::XtalDuty(
                            PhyFrequencyMemoryRecordXtalDuty::from_bits(data(first + 6)),
                        ),
                    ];
                    for (word, payload) in (0..3_u16).zip(words) {
                        let address = FrequencyMemoryAddress::new(first + 3 * word)
                            .expect("within the memory");
                        write_memory(hardware, address, payload, 7);
                    }
                }
            })
        },
    );
    assert_eq!(difference, None);
}

/// The capacitor correction over a memory whose every word reads `fill`.
fn corrected(
    fill: u32,
    delta: i16,
) -> (
    super::PhyFrequencyCapMemoryOutcome,
    JournalLog<Devices<AnalogAsWritten>>,
) {
    let mut log = JournalLog::new(idle(fill));
    let request = PhyFrequencyCapMemoryRequest {
        correction: PhyFrequencyCapCorrection::from_delta(delta),
        current_channel: 6,
    };
    let outcome = on_journal(&mut log, |hardware| cap_memory(hardware, request));
    (outcome, log)
}

#[test]
fn the_capacitor_correction_writes_each_entry_corrected_within_nine_bits_and_restores_the_channel()
{
    for (fill, delta) in [(0x0000_0080, 5), (0x0000_0180, -2), (0x0000_01f0, 40)] {
        let (outcome, log) = corrected(fill, delta);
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
        let frequency = &log.answers().frequency;
        assert_eq!(stored(frequency), expected, "{fill:#x} {delta}");
        assert_eq!(outcome.entries_updated, PHY_FREQUENCY_TABLE_ENTRY_COUNT);
        assert_eq!(outcome.entries_out_of_range, 0);
        assert_eq!(outcome.correction, correction);
        assert_eq!(
            outcome.restored_frequency_index,
            phy_frequency_channel_index(6)
        );
        // The channel index restored after the last entry's write.
        assert_eq!(
            frequency.channel_index(),
            Some(phy_frequency_channel_index(6))
        );
        assert_eq!(log.answers().analog.commands(), 0);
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
        let (outcome, log) = corrected(fill, delta);
        let frequency = &log.answers().frequency;
        assert!(frequency.words().is_empty(), "{fill:#x}");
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
            frequency.channel_index(),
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

/// The analog registers the publication reads: the snapshot's bytes.
type Snapshot = CountedSpace<fn(Address, u32) -> Option<u8>>;

fn snapshot_space() -> Snapshot {
    CountedSpace::new(|address, _| snapshot(address))
}

/// The models of a publication whose hosts are as `script` says.
fn publication(script: HostScript) -> Devices<Snapshot> {
    devices(script, snapshot_space(), 0)
}

struct Published<S: AnalogSpace> {
    result: Result<PhyFrequencyI2cOutcome, PhyFault>,
    record: PhyRecord,
    micros: u32,
    log: JournalLog<Devices<S>>,
}

impl<S: AnalogSpace> Published<S> {
    fn analog(&self) -> &AnalogMaster<S> {
        &self.log.answers().analog
    }
}

fn publish<S: AnalogSpace>(devices: Devices<S>, request: PhyFrequencyI2cRequest) -> Published<S> {
    let mut log = JournalLog::new(devices);
    let memories = RadioMemories::new(&mut log, 0);
    let mut record = PhyRecord::Clean;
    let result = {
        let log = &log;
        with_hardware(log, memories, |hardware| {
            frequency_i2c(
                log.time(),
                hardware,
                request,
                &mut record,
                WaitSite::WakeFrequencyI2c,
            )
        })
        .expect("each memory holds its block's window")
    };
    Published {
        result,
        record,
        micros: log.time().now(),
        log,
    }
}

/// The publication's commands: the snapshot's field write, a read and a
/// write, and the three bytes' reads.
const PUBLICATION_COMMANDS: usize = 5;

/// The command memory's words a cold publication of `outcome` writes, in
/// their order.
fn publication_words(outcome: PhyFrequencyI2cOutcome, bit: bool) -> Vec<(u16, u32, u8)> {
    let mut expected = Vec::new();
    for index in 0..11 {
        let descriptor = frequency_i2c_descriptor(
            index,
            outcome.rfpll_register_0b,
            outcome.sdm_register_0,
            outcome.front_end_register_3,
            bit,
        );
        for copy in 0..descriptor.memory_write_count() {
            let (address, value, mode) = descriptor.memory_write(copy);
            expected.push((address.get(), payload_bits(value), mode));
        }
    }
    expected
}

#[test]
fn a_cold_publication_writes_the_command_memory_and_a_wake_s_does_not() {
    let at_once = HostScript::Idle(HostIdle::AtFirstRead);
    for bit in [false, true] {
        let cold = publish(publication(at_once), PhyFrequencyI2cRequest::cold(bit));
        let wake = publish(
            publication(at_once),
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
            assert_eq!(run.analog().commands(), PUBLICATION_COMMANDS);
            assert_eq!(run.record, PhyRecord::Clean);
        }
        // The cold publication writes each descriptor's copies from the
        // three bytes; the wake's writes none.
        let expected = publication_words(cold_outcome, bit);
        let frequency = &cold.log.answers().frequency;
        assert_eq!(expected.len(), 13);
        assert_eq!(stored(frequency), by_address(&expected), "{bit}");
        // The command memory as the ROM's arithmetic gives it for these
        // three bytes: eleven descriptors, the last in three copies, the
        // parameter bit in the outer two.
        let at = |address: u16| {
            frequency
                .word(address)
                .map(|word| (address, word.data, word.mode))
        };
        assert_eq!(at(9), Some((9, 0x0087_0063, 7)));
        assert_eq!(at(12), Some((12, 0x008f_0063, 7)));
        assert_eq!(at(15), Some((15, 0x005a_0b62, 7)));
        let outer = if bit { 0x0014_0367 } else { 0x0010_0367 };
        assert_eq!(
            [at(0), at(3), at(6)],
            [
                Some((0, outer, 7)),
                Some((3, 0x0010_0367, 7)),
                Some((6, outer, 7))
            ],
            "{bit}"
        );
        assert!(wake.log.answers().frequency.words().is_empty(), "{bit}");
    }
}

#[test]
fn the_wake_s_publication_ends_done_or_at_the_command_that_ran_out_within_its_bound() {
    for bit in [false, true] {
        let request = PhyFrequencyI2cRequest::retained_wake(bit);
        for idle in HostIdle::every_for(OBSERVATION_BOUND) {
            let run = publish(publication(HostScript::Idle(idle)), request);
            // Two waits a command, each past its limit by its last sample.
            let commands = run.analog().commands() as u64 * crate::analog::i2c::COMMAND_WAITS;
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
        // The question is the n-th command: the script names it by its
        // ordinal.
        for command in 0..PUBLICATION_COMMANDS {
            let run = publish(publication(HostScript::StuckFrom(command)), request);
            assert_eq!(
                run.result.map(|_| ()),
                Err(PhyFault::AnalogBus),
                "{command}"
            );
            assert_eq!(run.analog().commands(), command + 1, "{command}");
            assert_eq!(run.analog().busy_at_last_read(), Some(true), "{command}");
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

struct Initialized<S: AnalogSpace> {
    result: Result<PhyChannelFrequencyInitOutcome, PhyFault>,
    record: PhyRecord,
    micros: u32,
    log: JournalLog<Devices<S>>,
}

impl<S: AnalogSpace> Initialized<S> {
    fn analog(&self) -> &AnalogMaster<S> {
        &self.log.answers().analog
    }

    fn accesses(&self) -> Vec<Access> {
        self.log.accesses()
    }
}

fn initialize<S: AnalogSpace>(
    devices: Devices<S>,
    request: PhyChannelFrequencyInitRequest,
) -> Initialized<S> {
    let mut log = JournalLog::new(devices);
    let memories = RadioMemories::new(&mut log, 0);
    let mut record = PhyRecord::Clean;
    let result = {
        let log = &log;
        with_hardware(log, memories, |hardware| {
            channel_frequency_init::<RomShortDelay, _>(log.time(), hardware, request, &mut record)
        })
        .expect("each memory holds its block's window")
    };
    Initialized {
        result,
        record,
        micros: log.time().now(),
        log,
    }
}

/// The models of an initialization over the RFPLL's `synthesizer`, its
/// hosts as `script` says.
fn synthesized(
    synthesizer: Synthesizer,
    script: HostScript,
) -> Devices<CountedSpace<impl Fn(Address, u32) -> Option<u8> + Copy>> {
    devices(script, synthesizer.space(), 0)
}

#[test]
fn a_cold_initialization_calibrates_three_frequencies_and_publishes_the_table_from_the_outer_two() {
    let run = initialize(
        synthesized(Synthesizer::SHORT, HostScript::Idle(HostIdle::AtFirstRead)),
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
    // The memory holds the table's words, then the cold publication's
    // command words where they fall on the table's.
    let mut writes = table_words(table);
    writes.extend(publication_words(
        outcome.i2c,
        CHANNEL_INIT.front_end_parameter_bit,
    ));
    assert_eq!(stored(&run.log.answers().frequency), by_address(&writes));
}

#[test]
fn the_table_takes_its_low_capacitor_from_the_low_run_and_its_high_from_the_high_run() {
    use analog_i2c::rfpll::calibrated_capacitor_low;
    let synthesizer = Synthesizer::SHORT;
    // Each read of the calibrated capacitor finds another code, so the
    // three runs end at three capacitors.
    let space = CountedSpace::new(move |address, earlier| {
        if address == calibrated_capacitor_low::ADDRESS {
            let step = u8::try_from(earlier).unwrap_or(u8::MAX);
            Some(0x20_u8.wrapping_add(0x30_u8.wrapping_mul(step)))
        } else {
            synthesizer.byte(address, earlier)
        }
    });
    let run = initialize(
        devices(HostScript::Idle(HostIdle::AtFirstRead), space, 0),
        CHANNEL_INIT,
    );
    let outcome = run.result.expect("done");
    let calibration = outcome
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
    let mut writes = table_words(table);
    writes.extend(publication_words(
        outcome.i2c,
        CHANNEL_INIT.front_end_parameter_bit,
    ));
    assert_eq!(stored(&run.log.answers().frequency), by_address(&writes));
}

#[test]
fn a_publication_ends_with_the_number_addresses_cold_and_at_the_wake() {
    for request in [
        PhyFrequencyI2cRequest::cold(false),
        PhyFrequencyI2cRequest::retained_wake(true),
    ] {
        let run = publish(
            devices(
                HostScript::Idle(HostIdle::AtFirstRead),
                AnalogAsWritten::new(0b1010_0101),
                0,
            ),
            request,
        );
        let outcome = run.result.expect("done");
        // The HAL's publication of the outcome's addresses, alone.
        let mut log = JournalLog::new(idle(0));
        on_journal(&mut log, |hardware| {
            configure_i2c_number_addresses(hardware, outcome.number_addresses);
        });
        let addresses = log.accesses();
        assert!(!addresses.is_empty());
        assert!(run.log.accesses().ends_with(&addresses), "{request:?}");
    }
}

#[test]
fn a_lock_not_seen_in_the_initialization_is_recorded_and_it_goes_on() {
    let run = initialize(
        synthesized(
            Synthesizer {
                lock: Lock::Never,
                ..Synthesizer::SHORT
            },
            HostScript::Idle(HostIdle::AtFirstRead),
        ),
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
        synthesized(Synthesizer::SHORT, HostScript::Idle(HostIdle::AtFirstRead)),
        PhyChannelFrequencyInitRequest {
            frequency_table_initialized: true,
            ..CHANNEL_INIT
        },
    );
    let outcome = run.result.expect("done");
    assert_eq!(outcome.calibration, None);
    assert!(outcome.table_was_initialized && outcome.table_is_initialized);
    assert_eq!(run.analog().commands(), PUBLICATION_COMMANDS);
    assert_eq!(run.record, PhyRecord::Clean);
}

#[test]
fn the_initialization_stops_at_each_command_and_records_it() {
    let whole = initialize(
        synthesized(Synthesizer::SHORT, HostScript::Idle(HostIdle::AtFirstRead)),
        CHANNEL_INIT,
    );
    assert!(whole.result.is_ok());
    // The question is the n-th command: the script names it by its ordinal.
    for command in 0..whole.analog().commands() {
        let run = initialize(
            synthesized(Synthesizer::SHORT, HostScript::StuckFrom(command)),
            CHANNEL_INIT,
        );
        assert_eq!(
            run.result.map(|_| ()),
            Err(PhyFault::AnalogBus),
            "{command}"
        );
        assert_eq!(run.analog().commands(), command + 1, "{command}");
        assert_eq!(run.analog().busy_at_last_read(), Some(true), "{command}");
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
    let run = initialize(
        synthesized(LONGEST, HostScript::Idle(HostIdle::AtFirstRead)),
        CHANNEL_INIT,
    );
    assert!(run.result.is_ok());
    // Three direct runs and the initialization's own commands. Its preset
    // of the capacitor (0xc8, the ninth bit off) is a code no settle
    // follows.
    let accesses = run.accesses();
    let programmed = programmed(&AnalogCommand::of(&accesses));
    assert_eq!(programmed.first(), Some(&0x0c8));
    assert_eq!(
        longest_waits(&accesses, 3) - CAP_SETTLE_LONGEST,
        CHANNEL_FREQUENCY_INIT_BOUND.as_micros()
    );
}

#[test]
fn the_publication_s_bound_is_its_commands_with_each_wait_at_its_longest() {
    for request in [
        PhyFrequencyI2cRequest::cold(false),
        PhyFrequencyI2cRequest::retained_wake(true),
    ] {
        let run = publish(
            publication(HostScript::Idle(HostIdle::AtFirstRead)),
            request,
        );
        assert!(run.result.is_ok(), "{request:?}");
        assert_eq!(
            run.analog().commands() as u64 * COMMAND_LONGEST,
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
    for idle in HostIdle::every_for(OBSERVATION_BOUND) {
        let run = initialize(synthesized(LONGEST, HostScript::Idle(idle)), CHANNEL_INIT);
        let commands = run.analog().commands() as u64 * crate::analog::i2c::COMMAND_WAITS;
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

type MarkedHardware<'h, 'a, S = Snapshot> = PhyHardware<'h, JournalPlacement<'a, Devices<S>, Mark>>;

/// The bus's observation wait of a command, as an expectation writes it:
/// the vendor's busy poll, 20 µs.
const OBSERVATION: u64 = 20;

/// The vendor's cold publication over the snapshot's three bytes, the
/// parameter bit `bit`, as the HAL's operations.
///
/// SOURCE: ROM_REV0_PHY_FREQUENCY_CHANNEL (`phy_freq_i2c_mem_write`: the
/// search's enable set, the three bytes read, the eleven descriptors'
/// command words written in their order, the last in three copies;
/// `phy_freq_i2c_num_addr`: the eleven number addresses).
fn vendor_publication<S: AnalogSpace>(
    counter: &Marking<'_, Devices<S>>,
    hardware: &mut MarkedHardware<'_, '_, S>,
    bit: bool,
) {
    use analog_i2c::{
        bbtop::shared_rx_gain_calibration_enable::SHARED_RX_GAIN_CALIBRATION_ENABLE,
        rfpll::capacitor_search_enable::CAPACITOR_SEARCH_ENABLE, sdm::update_enable::UPDATE_ENABLE,
    };
    let search = routed_field(CAPACITOR_SEARCH_ENABLE).expect("a host serves the block");
    counter.label("phy_freq_i2c_mem_write: the search's enable set");
    analog_bus::write_field(
        analog_master(hardware),
        search.place(1).expect("one bit"),
        poll(counter, OBSERVATION),
    )
    .expect("the bus is idle");
    for (label, address) in [
        (
            "the RFPLL's byte 0x0b read",
            CAPACITOR_SEARCH_ENABLE.address(),
        ),
        ("the SDM's byte 0 read", UPDATE_ENABLE.address()),
        (
            "the front end's byte 3 read",
            SHARED_RX_GAIN_CALIBRATION_ENABLE.address(),
        ),
    ] {
        counter.label(label);
        analog_bus::read_byte(
            analog_master(hardware),
            routed(address).expect("a host serves the block"),
            poll(counter, OBSERVATION),
        )
        .expect("the bus is idle");
    }
    let outer = if bit { 0x0014_0367 } else { 0x0010_0367 };
    counter.label("the descriptors' command words");
    for (address, data, mode) in [
        (18, 0x0000_0162, 3),
        (20, 0x0000_0262, 3),
        (9, 0x0087_0063, 7),
        (22, 0x0000_0663, 3),
        (24, 0x0000_0563, 3),
        (26, 0x0000_0463, 3),
        (28, 0x0000_0363, 3),
        (12, 0x008f_0063, 7),
        (15, 0x005a_0b62, 7),
        (30, 0x0000_0a61, 3),
        (0, outer, 7),
        (3, 0x0010_0367, 7),
        (6, outer, 7),
    ] {
        write_memory(
            hardware,
            FrequencyMemoryAddress::new(address).expect("within the memory"),
            FrequencyMemoryPayload::I2cCommand(PhyFrequencyI2cCommandCommand::from_bits(data)),
            mode,
        );
    }
    counter.label("phy_freq_i2c_num_addr: the number addresses");
    configure_i2c_number_addresses(
        hardware,
        PhyFrequencyI2cNumberAddresses::new([4, 5, 1, 6, 7, 8, 9, 2, 3, 10, 0])
            .expect("five bits each"),
    );
}

/// What a marked run does, given its counter and its hardware.
type MarkedBody<'b, S> = dyn Fn(&Marking<'_, Devices<S>>, &mut MarkedHardware<'_, '_, S>) + 'b;

/// Run `body` on a marked journal over `log`'s models.
fn marked<S: AnalogSpace>(log: &mut JournalLog<Devices<S>, Mark>, body: &MarkedBody<'_, S>) {
    let memories = RadioMemories::new(log, 0);
    let log = &*log;
    let counter = Marking::new(log);
    with_hardware(log, memories, |hardware| body(&counter, hardware))
        .expect("each memory holds its block's window");
}

#[test]
fn a_cold_publication_s_order_is_the_vendor_s() {
    for bit in [false, true] {
        let difference = compare_runs_by(
            || publication(HostScript::Idle(HostIdle::AtFirstRead)),
            bus_view,
            |log| {
                marked(log, &|counter, hardware| {
                    // The outcome is the other tests' subject; here the order.
                    let mut record = PhyRecord::Clean;
                    let _outcome = frequency_i2c(
                        counter,
                        hardware,
                        PhyFrequencyI2cRequest::cold(bit),
                        &mut record,
                        WaitSite::WakeFrequencyI2c,
                    );
                })
            },
            |log| {
                marked(log, &|counter, hardware| {
                    vendor_publication(counter, hardware, bit)
                })
            },
        );
        assert_eq!(difference, None, "{bit}");
    }
}

/// The RFPLL's short run's bytes, the publication's three snapshot bytes
/// where it reads them, and the capacitor's high byte reading zero (made
/// up for a test). Over a byte that holds what was written, the two
/// initial-configuration writes after the nominal run put the same byte on
/// the bus in either order: the nominal run's own set-up left both fields
/// at their values already. Read as zero, each write carries its field
/// alone, so their order shows.
fn cold_space() -> CountedSpace<impl Fn(Address, u32) -> Option<u8> + Copy> {
    use analog_i2c::rfpll::capacitor_high::CAPACITOR_HIGH;
    CountedSpace::new(|address, earlier| {
        if address == CAPACITOR_HIGH.address() {
            return Some(0);
        }
        snapshot(address).or_else(|| Synthesizer::SHORT.byte(address, earlier))
    })
}

/// The vendor's cold channel frequency initialization over [`cold_space`],
/// as the HAL's operations and the RFPLL's direct runs at their literal
/// codes.
///
/// SOURCE: ROM_REV0_PHY_FREQUENCY_CHANNEL (`phy_set_chan_freq_hw_init(2,
/// 4)`: `phy_freq_reg_init(2, 4)`; the RFPLL's capacitor low byte 0xc8,
/// its ninth bit and the initial configuration's high bit cleared;
/// `phy_rfpll_set_freq` at 0x985; the initial configuration's low field
/// 0x3f, then its high bit set; `phy_rfpll_set_freq` at 0x960, then at
/// 0x9a0; the SDM's byte 6 read; `phy_freq_mem_init` from the low and the
/// high run's capacitors; `phy_freq_i2c_mem_write` and
/// `phy_freq_i2c_num_addr` cold).
fn vendor_cold_initialization<S: AnalogSpace>(
    counter: &Marking<'_, Devices<S>>,
    hardware: &mut MarkedHardware<'_, '_, S>,
) {
    use crate::analog::rfpll::{RfpllFrequencyRequest, set_frequency};
    use analog_i2c::{
        rfpll::{
            capacitor_high::{
                CAPACITOR_HIGH, INITIAL_CONFIGURATION_HIGH, INITIAL_CONFIGURATION_LOW,
            },
            capacitor_low,
        },
        sdm::low::LOW,
    };
    use oer_chips_esp32s31_hal::{
        layouts::PhyFrequencyMemoryRecordCapAndSdm,
        radio::phy::frequency::{FrequencyMemoryPayload, initialize_registers},
        types::FrequencyRegisterMode,
    };
    let field = |field, value| {
        routed_field(field)
            .expect("a host serves the block")
            .place(value)
            .expect("within the field")
    };
    counter.label("phy_freq_reg_init(2, 4)");
    initialize_registers(hardware, FrequencyRegisterMode::ParameterOverride);
    counter.label("the capacitor's low byte 0xc8");
    analog_bus::write_byte(
        analog_master(hardware),
        routed(capacitor_low::ADDRESS).expect("a host serves the block"),
        0xc8,
        poll(counter, OBSERVATION),
    )
    .expect("the bus is idle");
    for (label, written, value) in [
        ("the capacitor's ninth bit cleared", CAPACITOR_HIGH, 0),
        (
            "the initial configuration's high bit cleared",
            INITIAL_CONFIGURATION_HIGH,
            0,
        ),
    ] {
        counter.label(label);
        analog_bus::write_field(
            analog_master(hardware),
            field(written, value),
            poll(counter, OBSERVATION),
        )
        .expect("the bus is idle");
    }
    let mut record = PhyRecord::Clean;
    let run = |code: u16, hardware: &mut MarkedHardware<'_, '_, S>, record: &mut PhyRecord| {
        set_frequency::<RomShortDelay, _>(
            counter,
            hardware,
            RfpllFrequencyRequest {
                crystal_selector: 1,
                frequency_code: code,
                offset: 0,
            },
            record,
            WaitSite::ChannelFrequencyInit,
        )
        .expect("the short run ends done");
    };
    counter.label("phy_rfpll_set_freq at 0x985");
    run(0x985, hardware, &mut record);
    for (label, written, value) in [
        (
            "the initial configuration's low field 0x3f",
            INITIAL_CONFIGURATION_LOW,
            0x3f,
        ),
        (
            "the initial configuration's high bit set",
            INITIAL_CONFIGURATION_HIGH,
            1,
        ),
    ] {
        counter.label(label);
        analog_bus::write_field(
            analog_master(hardware),
            field(written, value),
            poll(counter, OBSERVATION),
        )
        .expect("the bus is idle");
    }
    counter.label("phy_rfpll_set_freq at 0x960");
    run(0x960, hardware, &mut record);
    counter.label("phy_rfpll_set_freq at 0x9a0");
    run(0x9a0, hardware, &mut record);
    counter.label("the SDM's byte 6 read");
    analog_bus::read_byte(
        analog_master(hardware),
        routed(LOW.address()).expect("a host serves the block"),
        poll(counter, OBSERVATION),
    )
    .expect("the bus is idle");
    counter.label("phy_freq_mem_init: the table");
    // The short run ends at its initial code at each of the three points;
    // the SDM's byte reads as written, zero.
    let table = PhyFrequencyTableRequest {
        parameters: PhyFrequencyTableParameters {
            crystal_selector: 1,
            middle_xtal_duty: 0x1b,
            outer_xtal_duty: 0x24,
            sdm_register_six_upper: 0,
        },
        low_frequency_cap: 0x1fe,
        high_frequency_cap: 0x1fe,
    };
    for (address, data, mode) in table_words(table) {
        write_memory(
            hardware,
            FrequencyMemoryAddress::new(address).expect("within the memory"),
            FrequencyMemoryPayload::CapAndSdm(PhyFrequencyMemoryRecordCapAndSdm::from_bits(data)),
            mode,
        );
    }
    vendor_publication(counter, hardware, true);
}

#[test]
fn a_cold_initialization_s_order_is_the_vendor_s() {
    let difference = compare_runs_by(
        || devices(HostScript::Idle(HostIdle::AtFirstRead), cold_space(), 0),
        bus_view,
        |log| {
            marked(log, &|counter, hardware| {
                // The outcome is the other tests' subject; here the order.
                let mut record = PhyRecord::Clean;
                let _outcome = channel_frequency_init::<RomShortDelay, _>(
                    counter,
                    hardware,
                    CHANNEL_INIT,
                    &mut record,
                );
            })
        },
        |log| {
            marked(log, &|counter, hardware| {
                vendor_cold_initialization(counter, hardware)
            })
        },
    );
    assert_eq!(difference, None);
}
