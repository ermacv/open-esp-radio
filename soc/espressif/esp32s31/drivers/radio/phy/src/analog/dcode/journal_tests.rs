//! The D-code and the clock generator's reset on the journal of register
//! accesses, over the analog master's model: the vendor's order of each
//! channel's switch, reset and reads, the codes read, the channel whose
//! frequency is not ready, the fault at each command, and the bounds.

use oer_portable_machine_model::{AsWritten, JournalLog};
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::JournalPlacement;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::RadioMemories;
use oer_soc_espressif_esp32s31_hal::radio::phy::registers::journal::with_sensed_hardware;
use oer_soc_espressif_esp32s31_hal::system::owner::SensedHardware;
use oer_soc_espressif_esp32s31_testing_models::analog_bus::AnalogMaster;
use oer_soc_espressif_esp32s31_testing_models::analog_bus::HostScript;
use oer_soc_espressif_esp32s31_testing_models::host_idle::HostIdle;
use oer_soc_espressif_esp32s31_testing_models::phy::devices::PhyDevices;
use oer_soc_espressif_esp32s31_testing_models::phy::frequency::FrequencyReadiness;
use oer_soc_espressif_esp32s31_testing_models::phy::frequency::FrequencySynthesizer;
use oer_soc_espressif_esp32s31_testing_models::phy::pbus::PbusScript;
use oer_soc_espressif_esp32s31_testing_models::phy::pbus::WifiBaseband;

use super::{DCODE_BOUND, PhyDcodeOutcome, RESET_CKGEN_BOUND, dcode, reset_ckgen};
use crate::{
    analog::{
        i2c::{Address, analog_i2c},
        rfpll::{
            FREQUENCY_READY, SET_TABLE_FREQUENCY_BOUND,
            journal_tests::{COMMAND_LONGEST, CountedSpace, OBSERVATION_BOUND, SAMPLE_PAST},
        },
    },
    fault::PhyFault,
    journal_runs::RunCounter,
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

/// The analog registers: each byte as [`byte`] gives it.
type Bytes = CountedSpace<fn(Address, u32) -> Option<u8>>;

/// The models of a run: the frequency ready as `ready` says, the analog
/// master's hosts as `script` says over [`byte`], PBUS idle, the baseband
/// enabled, every other word as written.
type Devices = PhyDevices<AsWritten, Bytes>;

fn devices(ready: FrequencyReadiness, script: HostScript) -> Devices {
    let mut devices: Devices = PhyDevices::with_analog(
        PbusScript::Idle(HostIdle::AtFirstRead),
        WifiBaseband::Enabled,
        AnalogMaster::new(script, CountedSpace::new(|address, _| byte(address))),
        AsWritten,
    );
    devices.fe.frequency = FrequencySynthesizer::with_readiness(0, ready);
    devices
}

/// The hosts idle at once.
const AT_ONCE: HostScript = HostScript::Idle(HostIdle::AtFirstRead);

struct Run {
    result: Result<PhyDcodeOutcome, PhyFault>,
    record: PhyRecord,
    micros: u32,
    log: JournalLog<Devices>,
}

impl Run {
    fn analog(&self) -> &AnalogMaster<Bytes> {
        &self.log.answers().analog
    }
}

fn run(devices: Devices) -> Run {
    let mut log = JournalLog::new(devices);
    let memories = RadioMemories::new(&mut log, 0);
    let mut record = PhyRecord::CLEAN;
    let result = {
        let log = &log;
        with_sensed_hardware(log, memories, |hardware| {
            dcode::<_>(&log, hardware, &mut record, WaitSite::BasebandDcode)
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

/// The commands of one channel: the reset's four field writes, each read
/// then written, and the two codes' reads.
const CHANNEL_COMMANDS: usize = 10;

type JournalHardware<'h, 'a> = SensedHardware<
    'h,
    JournalPlacement<'a, Devices, oer_portable_machine_model::Unmarked>,
    oer_soc_espressif_esp32s31_hal::radio::domain::WithCalibration,
>;

/// The bus's observation wait of a command, as an expectation writes it:
/// the vendor's busy poll, 20 µs.
const OBSERVATION: u64 = 20;

/// The vendor's D-code over [`byte`], each frequency ready at its first
/// sample, as the HAL's operations with literal values and the vendor's
/// delays.
///
/// SOURCE: rev0 ROM `phy_dcode_cal_init` at `0x2f82_b8da`: for channels 1,
/// 5, 10 and 14 (indices 12, 32, 57 and 84 from 2 400 MHz) the table
/// frequency (`phy_set_chan_freq_sw_start`: the switch started, 1 µs, the
/// clear, 10 µs; `phy_wait_freq_set_busy`: the ready read;
/// `phy_nrx_freq_set`: the NRX's MHz), `phy_reset_ckgen` (the two D-code
/// sources off, the clock generator's reset low then high), and the two
/// D-codes read.
fn vendor_dcode(counter: &RunCounter<'_, Devices>, hardware: &mut JournalHardware<'_, '_>) {
    use crate::journal_runs::{poll, settle};
    use analog_i2c::rfpll::{
        dcode_0_source_select::{DCODE_0_SOURCE_SELECT, Dcode0SourceSelect},
        dcode_1_source_select::{DCODE_1_SOURCE_SELECT, Dcode1SourceSelect},
        dcode_ckgen_reset::DCODE_CKGEN_RESET,
        internal_dcode_0::INTERNAL_DCODE_0,
        internal_dcode_1::INTERNAL_DCODE_1,
    };
    use oer_soc_espressif_esp32s31_hal::{
        radio::phy::frequency::clear_channel_switch,
        radio::phy::frequency::configure_nrx_frequency,
        radio::phy::frequency::sample_frequency_ready, radio::phy::frequency::start_channel_switch,
        radio::phy::registers::analog_master,
    };
    use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block as analog_bus;
    use oer_soc_espressif_esp32s31_ip_i2c_ana_mst_block::routed_field;
    for (label, index, mhz) in [
        ("channel 1", 12, 2_412),
        ("channel 5", 32, 2_432),
        ("channel 10", 57, 2_457),
        ("channel 14", 84, 2_484),
    ] {
        counter.label(label);
        start_channel_switch(
            hardware,
            oer_portable_values_bounded::Index::from_byte(index),
        );
        settle(counter, 1);
        clear_channel_switch(hardware);
        settle(counter, 10);
        let _ready = sample_frequency_ready(hardware);
        configure_nrx_frequency(hardware, mhz);
        let reset = routed_field(DCODE_CKGEN_RESET).expect("a host serves the block");
        for value in [
            routed_field(DCODE_0_SOURCE_SELECT)
                .expect("a host serves the block")
                .place(Dcode0SourceSelect::Internal.code()),
            routed_field(DCODE_1_SOURCE_SELECT)
                .expect("a host serves the block")
                .place(Dcode1SourceSelect::Internal.code()),
            reset.place(0).expect("one bit"),
            reset.place(1).expect("one bit"),
        ] {
            analog_bus::write_field(analog_master(hardware), value, poll(counter, OBSERVATION))
                .expect("the bus is idle");
        }
        for read in [INTERNAL_DCODE_0, INTERNAL_DCODE_1] {
            let _code = analog_bus::read_field(
                analog_master(hardware),
                routed_field(read).expect("a host serves the block"),
                poll(counter, OBSERVATION),
            )
            .expect("the bus is idle");
        }
    }
}

#[test]
fn the_dcode_s_order_is_the_vendor_s() {
    use oer_portable_machine_model::compare_runs_by;
    use oer_soc_espressif_esp32s31_testing_models::analog_bus::bus_view;
    fn journalled(
        log: &mut JournalLog<Devices>,
        body: impl FnOnce(&RunCounter<'_, Devices>, &mut JournalHardware<'_, '_>),
    ) {
        let memories = RadioMemories::new(log, 0);
        let log = &*log;
        let counter = RunCounter::new(log);
        with_sensed_hardware(log, memories, |hardware| body(&counter, hardware))
            .expect("each memory holds its block's window");
    }
    let difference = compare_runs_by(
        || devices(FrequencyReadiness::After(0), AT_ONCE),
        bus_view,
        |log| {
            journalled(log, |counter, hardware| {
                // The outcome is the next test's subject; here the order.
                let mut record = PhyRecord::CLEAN;
                let _outcome = dcode::<_>(counter, hardware, &mut record, WaitSite::BasebandDcode);
            })
        },
        |log| journalled(log, vendor_dcode),
    );
    assert_eq!(difference, None);
}

#[test]
fn each_channel_s_two_codes_are_their_six_bit_fields() {
    let run = run(devices(FrequencyReadiness::After(0), AT_ONCE));
    // The two bytes' six-bit fields, written out: 0b1110_1011 and
    // 0b0101_0110.
    let (low, high) = (0b10_1011, 0b01_0110);
    assert_eq!(
        run.result,
        Ok(PhyDcodeOutcome {
            codes: [low, high, low, high, low, high, low, high]
        })
    );
    assert_eq!(run.record, PhyRecord::CLEAN);
    assert_eq!(run.analog().commands(), 4 * CHANNEL_COMMANDS);
}

#[test]
fn the_dcode_ends_at_the_channel_whose_frequency_is_not_ready() {
    for channel in 0..4 {
        let run = run(devices(FrequencyReadiness::StuckFrom(channel), AT_ONCE));
        assert_eq!(run.result, Err(PhyFault), "{channel}");
        assert_eq!(
            run.record.last().map(|last| (last.site, last.transaction)),
            Some((WaitSite::BasebandDcode, Transaction::FrequencyReady)),
            "{channel}"
        );
        // The channels before it, whole.
        assert_eq!(
            run.analog().commands(),
            channel * CHANNEL_COMMANDS,
            "{channel}"
        );
    }
}

#[test]
fn the_dcode_stops_at_each_command_and_records_it() {
    // The question is the n-th command: the script names it by its ordinal.
    for command in 0..4 * CHANNEL_COMMANDS {
        let run = run(devices(
            FrequencyReadiness::After(0),
            HostScript::StuckFrom(command),
        ));
        assert_eq!(run.result, Err(PhyFault), "{command}");
        assert!(
            matches!(
                run.record.last().map(|last| (last.site, last.transaction)),
                Some((WaitSite::BasebandDcode, Transaction::AnalogBus(_)))
            ),
            "{command}"
        );
        assert_eq!(run.analog().commands(), command + 1, "{command}");
        assert_eq!(run.analog().busy_at_last_read(), Some(true), "{command}");
    }
}

#[test]
fn the_dcode_waits_at_most_its_bound() {
    // Each channel's frequency ready at its poll's last sample, over every
    // host answer: a run ends done, or at the command whose wait ran out
    // with its record.
    let mut done = 0;
    for idle in HostIdle::every_for(OBSERVATION_BOUND) {
        let run = run(devices(
            FrequencyReadiness::After(FREQUENCY_READY.samples() - 1),
            HostScript::Idle(idle),
        ));
        // A table's settles and samples a channel, and each wait of the bus,
        // past its limit by its last sample.
        let commands = run.analog().commands() as u64 * crate::analog::i2c::COMMAND_WAITS;
        let slack = (4 * (u64::from(FREQUENCY_READY.samples()) + 2) + commands) * SAMPLE_PAST;
        assert!(
            u64::from(run.micros) <= DCODE_BOUND.as_micros() + slack,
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
    // frequency's bound for each of the four switches the order test
    // holds, and a command's two waits a command.
    let run = run(devices(
        FrequencyReadiness::After(FREQUENCY_READY.samples() - 1),
        AT_ONCE,
    ));
    assert!(run.result.is_ok());
    let commands = run.analog().commands() as u64;
    assert_eq!(commands, 4 * CHANNEL_COMMANDS as u64);
    assert_eq!(
        4 * SET_TABLE_FREQUENCY_BOUND.as_micros() + commands * COMMAND_LONGEST,
        DCODE_BOUND.as_micros()
    );
}

/// What the reset alone ended in, as the wake runs it: its result, its
/// record, the microseconds its counter moved, and the commands the
/// master published.
struct Reset {
    result: Result<(), PhyFault>,
    record: PhyRecord,
    micros: u32,
    commands: usize,
}

fn reset(script: HostScript) -> Reset {
    let mut log = JournalLog::new(devices(FrequencyReadiness::After(0), script));
    let memories = RadioMemories::new(&mut log, 0);
    let mut record = PhyRecord::CLEAN;
    let result = {
        let log = &log;
        with_sensed_hardware(log, memories, |hardware| {
            reset_ckgen(&log, hardware, &mut record, WaitSite::WakeClockGenerator)
        })
        .expect("each memory holds its block's window")
    };
    Reset {
        result,
        record,
        micros: log.time().now(),
        commands: log.answers().analog.commands(),
    }
}

#[test]
fn the_clock_generator_reset_s_bound_is_its_commands_with_each_wait_at_its_longest() {
    let run = reset(AT_ONCE);
    assert_eq!((run.result, run.record), (Ok(()), PhyRecord::CLEAN));
    assert_eq!(
        run.commands as u64 * COMMAND_LONGEST,
        RESET_CKGEN_BOUND.as_micros()
    );
}

#[test]
fn the_clock_generator_reset_ends_done_or_at_the_command_that_ran_out() {
    for idle in HostIdle::every_for(OBSERVATION_BOUND) {
        let run = reset(HostScript::Idle(idle));
        // Two waits a command, each past its limit by its last sample.
        let waits = run.commands as u64 * crate::analog::i2c::COMMAND_WAITS;
        assert!(
            u64::from(run.micros) <= RESET_CKGEN_BOUND.as_micros() + waits * SAMPLE_PAST,
            "{idle:?}: {} µs",
            run.micros
        );
        match run.result {
            Ok(()) => {
                assert_eq!(run.record, PhyRecord::CLEAN, "{idle:?}");
                assert_eq!(run.commands, 8, "{idle:?}");
            }
            Err(fault) => {
                assert_eq!(fault, PhyFault, "{idle:?}");
                assert!(
                    matches!(
                        run.record.last().map(|last| (last.site, last.transaction)),
                        Some((WaitSite::WakeClockGenerator, Transaction::AnalogBus(_)))
                    ),
                    "{idle:?}"
                );
            }
        }
    }
    // The question is the n-th command: the script names it by its ordinal.
    for command in 0..8 {
        let run = reset(HostScript::StuckFrom(command));
        assert_eq!(run.result, Err(PhyFault), "{command}");
        assert_eq!(run.commands, command + 1, "{command}");
    }
}
