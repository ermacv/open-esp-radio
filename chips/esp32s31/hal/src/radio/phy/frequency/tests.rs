//! The synthesizer's memory and channel operations on the journal of
//! register accesses, over its model: each operation against the PAC's
//! accessors with literal values, and what the model holds after it.

use oer_chips_esp32s31_pac::{Bits, layouts::PhyFrequencyMemoryRecordCapAndSdm};
use oer_tools_test_journal::{AsWritten, JournalLog, Unmarked, compare_runs};

use super::{
    FrequencyMemoryAddress, FrequencyMemoryPayload, clear_channel_switch, read_memory,
    read_memory_mode0, restore_channel_index, sample_frequency_ready, start_channel_switch,
    write_memory,
};
use crate::{
    phy_blocks, phy_blocks_mut,
    radio::{
        domain::PhyHardware,
        phy::{
            devices::{FrequencySynthesizer, MemoryWord, PbusScript, PhyDevices, WifiBaseband},
            registers::journal::{HostIdle, JournalPlacement, RadioMemories, with_hardware},
        },
    },
};

type Devices = PhyDevices<AsWritten>;
type Hardware<'h, 'a> = PhyHardware<'h, JournalPlacement<'a, Devices, Unmarked>>;

/// The models, the memory's addresses never written latching `unwritten`.
fn devices(unwritten: u32) -> Devices {
    let mut devices = PhyDevices::new(
        PbusScript::Idle(HostIdle::AtFirstRead),
        WifiBaseband::Enabled,
        AsWritten,
    );
    devices.fe.frequency = FrequencySynthesizer::new(unwritten);
    devices
}

fn on_journal<R>(log: &mut JournalLog<Devices>, run: impl FnOnce(&mut Hardware<'_, '_>) -> R) -> R {
    let memories = RadioMemories::new(log, 0);
    with_hardware(&*log, memories, run).expect("each memory holds its block's window")
}

fn same_accesses(
    unwritten: u32,
    operation: impl FnOnce(&mut Hardware<'_, '_>),
    expected: impl FnOnce(&mut Hardware<'_, '_>),
) {
    let difference = compare_runs(
        || devices(unwritten),
        |log| on_journal(log, operation),
        |log| on_journal(log, expected),
    );
    assert_eq!(difference, None);
}

/// Address 0x4a5: the low ten bits 0x0a5, the top bit set.
const ADDRESS: u16 = 0x4a5;

fn address() -> FrequencyMemoryAddress {
    FrequencyMemoryAddress::new(ADDRESS).expect("eleven bits")
}

fn word(bits: u32) -> FrequencyMemoryPayload {
    FrequencyMemoryPayload::CapAndSdm(PhyFrequencyMemoryRecordCapAndSdm::from_bits(bits))
}

/// The address's two fields, as the PAC's accessors write them.
fn select(hardware: &mut Hardware<'_, '_>) {
    phy_blocks_mut(hardware)
        .phy_frequency_channel_oracle
        .fe
        .modify_frequency_control(|w| {
            w.set_memory_address_low(Bits::constant::<0x0a5>())
                .set_memory_address_high(true);
        });
}

#[test]
fn a_memory_write_selects_the_address_writes_the_word_and_pulses() {
    same_accesses(
        0,
        |hardware| write_memory(hardware, address(), word(0x12_3456), 7),
        |hardware| {
            select(hardware);
            let fe = &mut phy_blocks_mut(hardware).phy_frequency_channel_oracle.fe;
            fe.write_frequency_memory_data(|w| {
                w.set_data_cap_and_sdm(PhyFrequencyMemoryRecordCapAndSdm::from_bits(0x12_3456))
                    .set_mode(7);
            });
            fe.modify_frequency_control(|w| {
                w.set_memory_write_pulse(true);
            });
            fe.modify_frequency_control(|w| {
                w.set_memory_write_pulse(false);
            });
        },
    );
}

#[test]
fn a_written_word_is_stored_at_its_address_with_its_mode() {
    let mut log = JournalLog::new(devices(0));
    on_journal(&mut log, |hardware| {
        write_memory(hardware, address(), word(0x12_3456), 7);
        let other = FrequencyMemoryAddress::new(0x0a5).expect("eleven bits");
        write_memory(hardware, other, word(0x00_0042), 3);
        // A second write of an address replaces its word.
        write_memory(hardware, other, word(0x00_0043), 3);
    });
    assert_eq!(
        log.answers().fe.frequency.words(),
        [
            (
                0x0a5,
                MemoryWord {
                    data: 0x43,
                    mode: 3
                }
            ),
            (
                ADDRESS,
                MemoryWord {
                    data: 0x12_3456,
                    mode: 7
                }
            ),
        ]
    );
}

#[test]
fn an_rf_read_selects_the_address_and_mode_pulses_and_reads_the_result() {
    same_accesses(
        0,
        |hardware| {
            read_memory(hardware, address());
        },
        |hardware| {
            select(hardware);
            let fe = &mut phy_blocks_mut(hardware).phy_frequency_channel_oracle.fe;
            fe.modify_i2c_number_control(|w| {
                w.set_memory_read_mode(Bits::constant::<2>());
            });
            fe.modify_frequency_memory_read_control(|w| {
                w.set_read_pulse(true);
            });
            fe.modify_frequency_memory_read_control(|w| {
                w.set_read_pulse(false);
            });
            fe.read_frequency_memory_read_result();
        },
    );
}

#[test]
fn an_rf_read_finds_the_word_stored_and_an_unwritten_address_the_memory_s_content() {
    let mut log = JournalLog::new(devices(0x00_0180));
    let (unwritten, stored) = on_journal(&mut log, |hardware| {
        let unwritten = read_memory(hardware, address()).bits();
        write_memory(hardware, address(), word(0x12_3456), 7);
        (unwritten, read_memory(hardware, address()).bits())
    });
    assert_eq!((unwritten, stored), (0x00_0180, 0x12_3456));
}

#[test]
fn a_mode_zero_read_selects_the_address_and_mode_pulses_and_reads_the_result() {
    same_accesses(
        0,
        |hardware| {
            read_memory_mode0(hardware, address());
        },
        |hardware| {
            select(hardware);
            let fe = &mut phy_blocks_mut(hardware).phy_frequency_channel_oracle.fe;
            fe.modify_i2c_number_control(|w| {
                w.set_memory_read_mode(Bits::constant::<0>());
            });
            fe.modify_frequency_memory_read_control(|w| {
                w.set_read_pulse(true);
            });
            fe.modify_frequency_memory_read_control(|w| {
                w.set_read_pulse(false);
            });
            fe.read_frequency_memory_read_result();
        },
    );
    // The model latches only the RF read: the mode-0 result reads as
    // written.
    let mut log = JournalLog::new(devices(0x00_0180));
    let read = on_journal(&mut log, |hardware| read_memory_mode0(hardware, address()));
    assert_eq!(read, 0);
}

#[test]
fn the_channel_index_is_restored_without_a_switch() {
    same_accesses(
        0,
        |hardware| restore_channel_index(hardware, 0x2c),
        |hardware| {
            phy_blocks_mut(hardware)
                .phy_frequency_channel_oracle
                .fe
                .modify_frequency_control(|w| {
                    w.set_channel_index(0x2c);
                });
        },
    );
    let mut log = JournalLog::new(devices(0));
    assert_eq!(log.answers().fe.frequency.channel_index(), None);
    on_journal(&mut log, |hardware| restore_channel_index(hardware, 0x2c));
    assert_eq!(log.answers().fe.frequency.channel_index(), Some(0x2c));
}

#[test]
fn a_switch_selects_its_index_pulses_and_its_clear_ends_the_pulse() {
    same_accesses(
        0,
        |hardware| {
            start_channel_switch(hardware, 0x31);
            clear_channel_switch(hardware);
        },
        |hardware| {
            let fe = &mut phy_blocks_mut(hardware).phy_frequency_channel_oracle.fe;
            fe.modify_frequency_control(|w| {
                w.set_channel_index(0x31);
            });
            fe.modify_frequency_control(|w| {
                w.set_channel_switch_pulse(true);
            });
            fe.modify_frequency_control(|w| {
                w.set_channel_switch_pulse(false);
            });
        },
    );
    let mut log = JournalLog::new(devices(0));
    on_journal(&mut log, |hardware| start_channel_switch(hardware, 0x31));
    assert_eq!(log.answers().fe.frequency.channel_index(), Some(0x31));
}

#[test]
fn the_ready_sample_is_one_read_of_the_status() {
    same_accesses(
        0,
        |hardware| {
            sample_frequency_ready(hardware);
        },
        |hardware| {
            phy_blocks(hardware)
                .phy_frequency_channel_oracle
                .fe
                .read_frequency_parameter_1_status();
        },
    );
}

/// The ready field reads not ready for the reads its readiness names after
/// a write of the control word, ready from then on; never ready, never;
/// unanswered, as written.
#[test]
fn the_frequency_reads_ready_as_its_readiness_says() {
    use crate::radio::phy::devices::FrequencyReadiness;
    for (readiness, expected) in [
        (FrequencyReadiness::After(0), [true, true, true]),
        (FrequencyReadiness::After(2), [false, false, true]),
        (FrequencyReadiness::Never, [false, false, false]),
        (FrequencyReadiness::Unanswered, [false, false, false]),
    ] {
        let mut d = devices(0);
        d.fe.frequency = FrequencySynthesizer::with_readiness(0, readiness);
        let mut log = JournalLog::new(d);
        let found = on_journal(&mut log, |hardware| {
            start_channel_switch(hardware, 0x31);
            // Reads before the switch's clear do not count after it.
            let _early = sample_frequency_ready(hardware);
            clear_channel_switch(hardware);
            [(); 3].map(|()| sample_frequency_ready(hardware))
        });
        assert_eq!(found, expected, "{readiness:?}");
    }
}

/// Stuck from a switch: ready at once after each switch before it, never
/// after it or any later one.
#[test]
fn the_frequency_sticks_from_the_switch_its_readiness_names() {
    use crate::radio::phy::devices::FrequencyReadiness;
    let mut d = devices(0);
    d.fe.frequency = FrequencySynthesizer::with_readiness(0, FrequencyReadiness::StuckFrom(1));
    let mut log = JournalLog::new(d);
    let found = on_journal(&mut log, |hardware| {
        [0x31, 0x32, 0x33].map(|index| {
            start_channel_switch(hardware, index);
            clear_channel_switch(hardware);
            sample_frequency_ready(hardware)
        })
    });
    assert_eq!(found, [true, false, false]);
}
