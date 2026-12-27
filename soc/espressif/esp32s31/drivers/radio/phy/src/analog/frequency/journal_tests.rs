//! The frequency's four procedures on the journal of register accesses,
//! over the synthesizer's, the analog master's and the RFPLL's models: the
//! memory words the table and the capacitor correction leave, the
//! frequency publication cold and at the wake, and the channel frequency's
//! initialization with its record, its bound and the fault at each command.

use oer_portable_machine_mmio::LayoutWord;
use oer_portable_machine_model::{
    Access, AsWritten, JournalLog, Unmarked, compare_runs, compare_runs_by,
};
use oer_soc_espressif_esp32s31_hal::layouts::PhyFrequencyI2cCommandCommand;
use oer_soc_espressif_esp32s31_hal::layouts::PhyFrequencyMemoryRecordCapAndSdm;
use oer_soc_espressif_esp32s31_hal::layouts::PhyFrequencyMemoryRecordSdmHigh;
use oer_soc_espressif_esp32s31_hal::layouts::PhyFrequencyMemoryRecordXtalDuty;
use oer_soc_espressif_esp32s31_hal::radio::phy::frequency::FrequencyMemoryAddress;
use oer_soc_espressif_esp32s31_hal::radio::phy::frequency::FrequencyMemoryPayload;
use oer_soc_espressif_esp32s31_hal::radio::phy::frequency::PhyFrequencyI2cNumberAddresses;
use oer_soc_espressif_esp32s31_hal::radio::phy::frequency::configure_i2c_number_addresses;
use oer_soc_espressif_esp32s31_hal::radio::phy::frequency::write_memory;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::analog_master;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::JournalPlacement;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::RadioMemories;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::with_sensed_hardware;
use oer_soc_espressif_esp32s31_hal::system::owner::SensedHardware;
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block as analog_bus;
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::routed;
use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::routed_field;
use oer_soc_espressif_esp32s31_testing_models::analog_bus::AnalogAsWritten;
use oer_soc_espressif_esp32s31_testing_models::analog_bus::AnalogMaster;
use oer_soc_espressif_esp32s31_testing_models::analog_bus::AnalogSpace;
use oer_soc_espressif_esp32s31_testing_models::analog_bus::HostScript;
use oer_soc_espressif_esp32s31_testing_models::analog_bus::bus_view;
use oer_soc_espressif_esp32s31_testing_models::host_idle::HostIdle;
use oer_soc_espressif_esp32s31_testing_models::phy::devices::PhyDevices;
use oer_soc_espressif_esp32s31_testing_models::phy::frequency::FrequencySynthesizer;
use oer_soc_espressif_esp32s31_testing_models::phy::pbus::PbusScript;
use oer_soc_espressif_esp32s31_testing_models::phy::pbus::WifiBaseband;
use std::{collections::BTreeMap, vec::Vec};

use super::{
    CHANNEL_FREQUENCY_INIT_BOUND, FREQUENCY_I2C_BOUND, PHY_FREQUENCY_MEMORY_MODE,
    PHY_FREQUENCY_TABLE_ENTRY_COUNT, PHY_RF_FREQUENCY_MEMORY_WRITE_MODE,
    PhyChannelFrequencyInitOutcome, PhyChannelFrequencyInitRequest, PhyFrequencyCapCorrection,
    PhyFrequencyCapMemoryRequest, PhyFrequencyI2cOutcome, PhyFrequencyI2cRequest,
    PhyFrequencyTableOutcome, PhyFrequencyTableParameters, PhyFrequencyTableRequest, RecordWord,
    TableEntry, cap_memory, channel_frequency_init, frequency_i2c, frequency_i2c_descriptor,
    frequency_table, payload_bits, phy_frequency_cap_adjusted_word, phy_frequency_memory_record,
    read_word, record_address,
};
use crate::{
    analog::{
        i2c::{Address, analog_i2c},
        rfpll::{
            CAP_SEARCH_SAMPLES_PER_DIRECTION, LOCK_POLL,
            journal_tests::{
                CAP_SETTLE_LONGEST, COMMAND_LONGEST, CountedSpace, LONGEST, Lock,
                OBSERVATION_BOUND, SAMPLE_PAST, Synthesizer, bus_commands, longest_waits,
                programmed,
            },
        },
    },
    fault::PhyFault,
    journal_runs::{RunCounter, poll},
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
    devices.fe.frequency = FrequencySynthesizer::new(unwritten);
    devices
}

/// The models with the hosts idle at once over registers that read as
/// written.
fn idle(unwritten: u32) -> Devices<AnalogAsWritten> {
    devices(
        HostScript::Idle(HostIdle::AtFirstRead),
        AnalogAsWritten::behind_the_sensor_s_power_on(),
        unwritten,
    )
}

type Hardware<'h, 'a, S> = SensedHardware<
    'h,
    JournalPlacement<'a, Devices<S>, Unmarked>,
    oer_soc_espressif_esp32s31_hal::radio::domain::WithCalibration,
>;

fn on_journal<S: AnalogSpace, R>(
    log: &mut JournalLog<Devices<S>>,
    run: impl FnOnce(&mut Hardware<'_, '_, S>) -> R,
) -> R {
    let memories = RadioMemories::new(log, 0);
    with_sensed_hardware(&*log, memories, run).expect("each memory holds its block's window")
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
        let record = phy_frequency_memory_record(request, current);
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
    let written = stored(&log.answers().fe.frequency);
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
    let frequency = &log.answers().fe.frequency;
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
                        FrequencyMemoryPayload::CapAndSdm(cap_and_sdm(data(first))),
                        FrequencyMemoryPayload::SdmHigh(sdm_high(data(first + 3))),
                        FrequencyMemoryPayload::XtalDuty(xtal_duty(data(first + 6))),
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
        current: crate::analog::rfpll::table_frequency!(6),
    };
    let outcome = on_journal(&mut log, |hardware| cap_memory(hardware, request));
    (outcome, log)
}

#[test]
fn the_capacitor_correction_writes_each_entry_corrected_within_nine_bits_and_restores_the_channel()
{
    // The last read answers its whole result word with bits 31:24 and the SDM
    // byte set: the high byte lies in no field of the record, the SDM byte
    // is cleared, and the written word is the one of the capacitor's fields.
    for (fill, delta) in [
        (0x0000_0080, 5),
        (0x0000_0180, -2),
        (0x0000_01f0, 40),
        (0xffaa_0080, 5),
    ] {
        let (outcome, log) = corrected(fill, delta);
        let correction = PhyFrequencyCapCorrection::from_delta(delta);
        let adjusted = phy_frequency_cap_adjusted_word(read_word(fill & 0x0000_ffff), correction)
            .expect("these codes stay within nine bits");
        let mut expected = Vec::new();
        let mut entry = Some(TableEntry::FIRST);
        while let Some(current) = entry {
            expected.push((
                record_address(current, RecordWord::CapAndSdm).get(),
                adjusted.word(),
                PHY_RF_FREQUENCY_MEMORY_WRITE_MODE,
            ));
            entry = current.next();
        }
        let frequency = &log.answers().fe.frequency;
        assert_eq!(stored(frequency), expected, "{fill:#x} {delta}");
        assert_eq!(outcome.entries_updated, PHY_FREQUENCY_TABLE_ENTRY_COUNT);
        assert_eq!(outcome.entries_out_of_range, 0);
        assert_eq!(outcome.correction, correction);
        assert_eq!(
            outcome.restored_frequency_index,
            crate::analog::rfpll::table_frequency!(6).index()
        );
        // The channel index restored after the last entry's write.
        assert_eq!(
            frequency.channel_index(),
            Some(crate::analog::rfpll::table_frequency!(6).index().to_u8())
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
        let frequency = &log.answers().fe.frequency;
        assert!(frequency.words().is_empty(), "{fill:#x}");
        assert_eq!(outcome.entries_updated, 0);
        assert_eq!(
            outcome.entries_out_of_range,
            PHY_FREQUENCY_TABLE_ENTRY_COUNT
        );
        // The channel index is restored either way.
        assert_eq!(
            outcome.restored_frequency_index,
            crate::analog::rfpll::table_frequency!(6).index()
        );
        assert_eq!(
            frequency.channel_index(),
            Some(crate::analog::rfpll::table_frequency!(6).index().to_u8())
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
    let mut record = PhyRecord::CLEAN;
    let result = {
        let log = &log;
        with_sensed_hardware(log, memories, |hardware| {
            frequency_i2c(
                &log,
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
fn publication_words(outcome: PhyFrequencyI2cOutcome) -> Vec<(u16, u32, u8)> {
    let mut expected = Vec::new();
    for index in 0..11 {
        let descriptor = frequency_i2c_descriptor(
            index,
            outcome.rfpll_register_0b,
            outcome.sdm_register_0,
            outcome.front_end_register_3,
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
    {
        let cold = publish(publication(at_once), PhyFrequencyI2cRequest::cold());
        let wake = publish(
            publication(at_once),
            PhyFrequencyI2cRequest::retained_wake(),
        );
        let (cold_outcome, wake_outcome) = (
            cold.result.expect("cold done"),
            wake.result.expect("wake done"),
        );
        // The snapshot reads the bytes as the bus gives them, the search's
        // enable written first.
        assert_eq!(cold_outcome, wake_outcome);
        assert_eq!(cold_outcome.rfpll_register_0b, 0x5a);
        assert_eq!(cold_outcome.sdm_register_0, 0x8f);
        assert_eq!(cold_outcome.front_end_register_3, 0x10);
        for run in [&cold, &wake] {
            assert_eq!(run.analog().commands(), PUBLICATION_COMMANDS);
            assert_eq!(run.record, PhyRecord::CLEAN);
        }
        // The cold publication writes each descriptor's copies from the
        // three bytes; the wake's writes none.
        let expected = publication_words(cold_outcome);
        let frequency = &cold.log.answers().fe.frequency;
        assert_eq!(expected.len(), 13);
        assert_eq!(stored(frequency), by_address(&expected));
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
        // The shared RX gain calibration's enable, `phy_param[0x1af]` = 1.
        let outer = 0x0014_0367;
        assert_eq!(
            [at(0), at(3), at(6)],
            [
                Some((0, outer, 7)),
                Some((3, 0x0010_0367, 7)),
                Some((6, outer, 7))
            ]
        );
        assert!(wake.log.answers().fe.frequency.words().is_empty());
    }
}

#[test]
fn the_wake_s_publication_ends_done_or_at_the_command_that_ran_out_within_its_bound() {
    {
        let request = PhyFrequencyI2cRequest::retained_wake();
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
                Ok(_) => assert_eq!(run.record, PhyRecord::CLEAN, "{idle:?}"),
                Err(fault) => {
                    assert_eq!(fault, PhyFault, "{idle:?}");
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
            assert_eq!(run.result.map(|_| ()), Err(PhyFault), "{command}");
            assert_eq!(run.analog().commands(), command + 1, "{command}");
            assert_eq!(run.analog().busy_at_last_read(), Some(true), "{command}");
        }
    }
}

const CHANNEL_INIT: PhyChannelFrequencyInitRequest = PhyChannelFrequencyInitRequest {
    middle_xtal_duty: 0x1b,
    outer_xtal_duty: 0x24,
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
    let mut record = PhyRecord::CLEAN;
    let result = {
        let log = &log;
        with_sensed_hardware(log, memories, |hardware| {
            channel_frequency_init::<_>(&log, hardware, request, &mut record)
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
    let calibration = outcome.calibration;
    for point in [calibration.nominal, calibration.low, calibration.high] {
        assert!(point.lock_observed);
        assert_eq!(point.initial_cap, Synthesizer::SHORT.calibrated);
    }
    assert_eq!(run.record, PhyRecord::CLEAN);
    // The table from the low and high runs' capacitors, then the cold
    // publication's command memory.
    let table = PhyFrequencyTableRequest {
        parameters: PhyFrequencyTableParameters {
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
    writes.extend(publication_words(outcome.i2c));
    assert_eq!(stored(&run.log.answers().fe.frequency), by_address(&writes));
}

/// The table's capacitors are the calibrated capacitor read again after
/// each outer run, not the runs' selections: each read of the calibrated
/// capacitor finds another code (0x20, then 0x30 more each time, the
/// ninth bit set), so the runs' selections and the reads after them
/// differ. Reads 0, 1 and 3 open the three runs' searches; reads 2 and 4
/// follow the low and the high run.
///
/// SOURCE: libphy `phy_get_rf_freq_init` +0xb6 and +0xd4
/// (`phy_read_pll_cap` after each outer `phy_set_rfpll_freq_new`).
#[test]
fn the_table_takes_its_capacitors_read_again_after_the_low_and_the_high_run() {
    use analog_i2c::rfpll::calibrated_capacitor_low;
    let synthesizer = Synthesizer::SHORT;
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
    let calibration = outcome.calibration;
    let read_again = (0x100 | 0x80, 0x100 | 0xe0);
    assert_eq!(
        (
            calibration.table.low_frequency_cap,
            calibration.table.high_frequency_cap
        ),
        read_again
    );
    assert_ne!(
        (calibration.low.final_cap, calibration.high.final_cap),
        read_again,
        "the runs' selections are not what the table takes"
    );
    let table = PhyFrequencyTableRequest {
        parameters: PhyFrequencyTableParameters {
            middle_xtal_duty: CHANNEL_INIT.middle_xtal_duty,
            outer_xtal_duty: CHANNEL_INIT.outer_xtal_duty,
            sdm_register_six_upper: 0,
        },
        low_frequency_cap: read_again.0,
        high_frequency_cap: read_again.1,
    };
    let mut writes = table_words(table);
    writes.extend(publication_words(outcome.i2c));
    assert_eq!(stored(&run.log.answers().fe.frequency), by_address(&writes));
}

#[test]
fn a_publication_ends_with_the_number_addresses_cold_and_at_the_wake() {
    for request in [
        PhyFrequencyI2cRequest::cold(),
        PhyFrequencyI2cRequest::retained_wake(),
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
    let calibration = run.result.expect("a lock not seen goes on").calibration;
    for point in [calibration.nominal, calibration.low, calibration.high] {
        assert!(!point.lock_observed);
    }
    assert_eq!(
        run.record.last().map(|last| (last.site, last.transaction)),
        Some((WaitSite::ChannelFrequencyInit, Transaction::RfpllLock))
    );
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
        assert_eq!(run.result.map(|_| ()), Err(PhyFault), "{command}");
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
    // follows. Five reads of the status byte are no lock's: each run's
    // first read of the calibrated capacitor and the two read again after
    // the outer runs.
    let accesses = run.accesses();
    let programmed = programmed(&bus_commands(&accesses));
    assert_eq!(programmed.first(), Some(&0x0c8));
    assert_eq!(
        longest_waits(&accesses, 3 + 2) - CAP_SETTLE_LONGEST,
        CHANNEL_FREQUENCY_INIT_BOUND.as_micros()
    );
}

#[test]
fn the_publication_s_bound_is_its_commands_with_each_wait_at_its_longest() {
    for request in [
        PhyFrequencyI2cRequest::cold(),
        PhyFrequencyI2cRequest::retained_wake(),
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
        3 * (u64::from(LOCK_POLL.samples()) + 2 * u64::from(CAP_SEARCH_SAMPLES_PER_DIRECTION) + 1);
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
                assert_eq!(fault, PhyFault, "{idle:?}");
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

type JournalHardware<'h, 'a, S = Snapshot> = SensedHardware<
    'h,
    JournalPlacement<'a, Devices<S>, oer_portable_machine_model::Unmarked>,
    oer_soc_espressif_esp32s31_hal::radio::domain::WithCalibration,
>;

/// The bus's observation wait of a command, as an expectation writes it:
/// the vendor's busy poll, 20 µs.
const OBSERVATION: u64 = 20;

/// The vendor's cold publication over the snapshot's three bytes, the
/// parameter bit set (`phy_param[0x1af]` = 1), as the HAL's operations.
///
/// SOURCE: ROM_REV0_PHY_FREQUENCY_CHANNEL (`phy_freq_i2c_mem_write`: the
/// search's enable set, the three bytes read, the eleven descriptors'
/// command words written in their order, the last in three copies;
/// `phy_freq_i2c_num_addr`: the eleven number addresses).
fn vendor_publication<S: AnalogSpace>(
    counter: &RunCounter<'_, Devices<S>>,
    hardware: &mut JournalHardware<'_, '_, S>,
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
    let outer = 0x0014_0367;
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
            FrequencyMemoryPayload::I2cCommand(i2c_command(data)),
            mode,
        );
    }
    counter.label("phy_freq_i2c_num_addr: the number addresses");
    configure_i2c_number_addresses(
        hardware,
        PhyFrequencyI2cNumberAddresses::new([4, 5, 1, 6, 7, 8, 9, 2, 3, 10, 0].map(|address| {
            oer_portable_values_bounded::bits::U32::new(address).expect("five bits each")
        })),
    );
}

/// What a run does, given its counter and its hardware.
type JournalBody<'b, S> = dyn Fn(&RunCounter<'_, Devices<S>>, &mut JournalHardware<'_, '_, S>) + 'b;

/// Run `body` on a journal over `log`'s models.
fn journalled<S: AnalogSpace>(log: &mut JournalLog<Devices<S>>, body: &JournalBody<'_, S>) {
    let memories = RadioMemories::new(log, 0);
    let log = &*log;
    let counter = RunCounter::new(log);
    with_sensed_hardware(log, memories, |hardware| body(&counter, hardware))
        .expect("each memory holds its block's window");
}

#[test]
fn a_cold_publication_s_order_is_the_vendor_s() {
    {
        let difference = compare_runs_by(
            || publication(HostScript::Idle(HostIdle::AtFirstRead)),
            bus_view,
            |log| {
                journalled(log, &|counter, hardware| {
                    // The outcome is the other tests' subject; here the order.
                    let mut record = PhyRecord::CLEAN;
                    let _outcome = frequency_i2c(
                        counter,
                        hardware,
                        PhyFrequencyI2cRequest::cold(),
                        &mut record,
                        WaitSite::WakeFrequencyI2c,
                    );
                })
            },
            |log| {
                journalled(log, &|counter, hardware| {
                    vendor_publication(counter, hardware)
                })
            },
        );
        assert_eq!(difference, None);
    }
}

/// The RFPLL's short run's bytes, and the publication's three snapshot
/// bytes where it reads them.
fn cold_space() -> CountedSpace<impl Fn(Address, u32) -> Option<u8> + Copy> {
    CountedSpace::new(|address, earlier| {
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
/// 0x3f, then its high bit set; `phy_rfpll_set_freq` at 0x960 and the
/// calibrated capacitor read (`phy_read_pll_cap`), then at 0x9a0 and the
/// capacitor read again; the SDM's byte 6 read; `phy_freq_mem_init` from the low and the
/// high run's capacitors; `phy_freq_i2c_mem_write` and
/// `phy_freq_i2c_num_addr` cold).
fn vendor_cold_initialization<S: AnalogSpace>(
    counter: &RunCounter<'_, Devices<S>>,
    hardware: &mut JournalHardware<'_, '_, S>,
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
    use oer_soc_espressif_esp32s31_hal::radio::phy::frequency::{
        FrequencyMemoryPayload, initialize_registers,
    };
    let field = |field: analog_i2c::Field, value| {
        routed_field(field)
            .expect("a host serves the block")
            .place(value)
            .expect("within the field")
    };
    counter.label("phy_freq_reg_init(2, 4)");
    initialize_registers(hardware);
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
    let mut record = PhyRecord::CLEAN;
    let run = |code: u16, hardware: &mut JournalHardware<'_, '_, S>, record: &mut PhyRecord| {
        set_frequency::<_>(
            counter,
            hardware,
            RfpllFrequencyRequest {
                frequency: crate::analog::rfpll::SynthesizerFrequency::from_mhz(code),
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
    // `phy_read_pll_cap`: register 5, then register 7's two low bits.
    let read_cap = |hardware: &mut JournalHardware<'_, '_, S>| {
        let low = analog_bus::read_byte(
            analog_master(hardware),
            routed(analog_i2c::rfpll::calibrated_capacitor_low::ADDRESS)
                .expect("a host serves the block"),
            poll(counter, OBSERVATION),
        )
        .expect("the bus is idle");
        let high = analog_bus::read_field(
            analog_master(hardware),
            routed_field(analog_i2c::rfpll::lock_status::CALIBRATED_CAPACITOR_HIGH)
                .expect("a host serves the block"),
            poll(counter, OBSERVATION),
        )
        .expect("the bus is idle");
        u16::from_le_bytes([low, high])
    };
    counter.label("phy_rfpll_set_freq at 0x960");
    run(0x960, hardware, &mut record);
    counter.label("phy_read_pll_cap after 0x960");
    let low_frequency_cap = read_cap(hardware);
    counter.label("phy_rfpll_set_freq at 0x9a0");
    run(0x9a0, hardware, &mut record);
    counter.label("phy_read_pll_cap after 0x9a0");
    let high_frequency_cap = read_cap(hardware);
    counter.label("the SDM's byte 6 read");
    analog_bus::read_byte(
        analog_master(hardware),
        routed(LOW.address()).expect("a host serves the block"),
        poll(counter, OBSERVATION),
    )
    .expect("the bus is idle");
    counter.label("phy_freq_mem_init: the table");
    // The capacitors as read again after the outer runs; the SDM's byte
    // reads as written, zero.
    let table = PhyFrequencyTableRequest {
        parameters: PhyFrequencyTableParameters {
            middle_xtal_duty: 0x1b,
            outer_xtal_duty: 0x24,
            sdm_register_six_upper: 0,
        },
        low_frequency_cap,
        high_frequency_cap,
    };
    for (address, data, mode) in table_words(table) {
        write_memory(
            hardware,
            FrequencyMemoryAddress::new(address).expect("within the memory"),
            FrequencyMemoryPayload::CapAndSdm(cap_and_sdm(data)),
            mode,
        );
    }
    vendor_publication(counter, hardware);
}

// Not seen: range ↔ RFPLL on, ninth bit ↔ RFPLL off. Each pair is two fields of one byte already
// at their values (zero, then the nominal run's own set-up): either order writes the same bytes.
#[test]
fn a_cold_initialization_s_order_is_the_vendor_s() {
    let difference = compare_runs_by(
        || devices(HostScript::Idle(HostIdle::AtFirstRead), cold_space(), 0),
        bus_view,
        |log| {
            journalled(log, &|counter, hardware| {
                // The outcome is the other tests' subject; here the order.
                let mut record = PhyRecord::CLEAN;
                let _outcome =
                    channel_frequency_init::<_>(counter, hardware, CHANNEL_INIT, &mut record);
            })
        },
        |log| {
            journalled(log, &|counter, hardware| {
                vendor_cold_initialization(counter, hardware)
            })
        },
    );
    assert_eq!(difference, None);
}

/// A vendor table's word as its record kind, its bytes low first into the
/// kind's fields; the bytes no field holds are zero in every table word.
fn bytes(word: u32, fields: usize) -> [u8; 3] {
    let all = word.to_le_bytes();
    assert!(all[fields..].iter().all(|byte| *byte == 0), "{word:#x}");
    [all[0], all[1], all[2]]
}

fn cap_and_sdm(word: u32) -> PhyFrequencyMemoryRecordCapAndSdm {
    let [low, high, sdm] = bytes(word, 3);
    PhyFrequencyMemoryRecordCapAndSdm::ZERO
        .with_cap_low(low)
        .with_cap_high_byte(high)
        .with_sdm_low_byte(sdm)
}

fn sdm_high(word: u32) -> PhyFrequencyMemoryRecordSdmHigh {
    let [lower, upper, most] = bytes(word, 3);
    PhyFrequencyMemoryRecordSdmHigh::ZERO
        .with_lower_middle(lower)
        .with_upper_middle(upper)
        .with_most_significant(most)
}

fn xtal_duty(word: u32) -> PhyFrequencyMemoryRecordXtalDuty {
    let [value, ..] = bytes(word, 1);
    PhyFrequencyMemoryRecordXtalDuty::ZERO.with_value(value)
}

fn i2c_command(word: u32) -> PhyFrequencyI2cCommandCommand {
    let [block, register, data] = bytes(word, 3);
    PhyFrequencyI2cCommandCommand::ZERO
        .with_block(block)
        .with_register(register)
        .with_data(data)
}
