//! The synthesizer's memory and channel operations on the journal of
//! register accesses, over its model: each operation against the PAC's
//! accessors with literal values, and what the model holds after it.

use oer_chips_esp32s31_pac::{Bits, layouts::PhyFrequencyMemoryRecordCapAndSdm};
use oer_tools_test_journal::{AsWritten, JournalLog, Unmarked, compare_runs};

use oer_portable_bounded::Index;

use super::{
    FrequencyMemoryAddress, FrequencyMemoryPayload, PhyFrequencyI2cNumberAddresses,
    capture_read_configuration, clear_channel_switch, configure_i2c_number_addresses,
    initialize_registers, observe, observe_software_frequency_boundary, ops::FrequencyRegisterMode,
    read_memory, read_memory_mode0, reset_module, restore_channel_index,
    restore_read_configuration, sample_frequency_ready, set_baseband_mode, set_hardware_control,
    start_channel_switch, write_memory,
};
use crate::system::owner::phy_pac;
use crate::types::{BasebandMode, PhyFrequencyControl};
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
    devices.frequency = FrequencySynthesizer::new(unwritten);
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
        log.answers().frequency.words(),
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
    assert_eq!(log.answers().frequency.channel_index(), None);
    on_journal(&mut log, |hardware| restore_channel_index(hardware, 0x2c));
    assert_eq!(log.answers().frequency.channel_index(), Some(0x2c));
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
    assert_eq!(log.answers().frequency.channel_index(), Some(0x31));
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

/// A pulse set in the control or the read control word, as the PAC's
/// accessors write it.
#[derive(Clone, Copy, Debug)]
enum Pulse {
    ChannelSwitch,
    MemoryWrite,
    Read,
}

fn set(hardware: &mut Hardware<'_, '_>, pulse: Pulse) {
    let fe = &mut phy_blocks_mut(hardware).phy_frequency_channel_oracle.fe;
    match pulse {
        Pulse::ChannelSwitch => fe.modify_frequency_control(|w| {
            w.set_channel_switch_pulse(true);
        }),
        Pulse::MemoryWrite => fe.modify_frequency_control(|w| {
            w.set_memory_write_pulse(true);
        }),
        Pulse::Read => fe.modify_frequency_memory_read_control(|w| {
            w.set_read_pulse(true);
        }),
    }
}

#[test]
fn a_read_configuration_is_captured_only_with_no_pulse_set() {
    let mut log = JournalLog::new(devices(0));
    assert!(on_journal(&mut log, |hardware| capture_read_configuration(hardware)).is_some());
    for pulse in [Pulse::ChannelSwitch, Pulse::MemoryWrite, Pulse::Read] {
        let mut log = JournalLog::new(devices(0));
        let captured = on_journal(&mut log, |hardware| {
            set(hardware, pulse);
            capture_read_configuration(hardware)
        });
        assert!(captured.is_none(), "{pulse:?}");
    }
}

#[test]
fn a_restore_gives_back_the_read_selection_and_the_ownership_captured() {
    let mut log = JournalLog::new(devices(0));
    let (before, after) = on_journal(&mut log, |hardware| {
        {
            let fe = &mut phy_blocks_mut(hardware).phy_frequency_channel_oracle.fe;
            fe.modify_frequency_control(|w| {
                w.set_memory_address_low(Bits::constant::<0x0a5>())
                    .set_memory_address_high(true)
                    .set_hardware_frequency_disable(PhyFrequencyControl::Software);
            });
            fe.modify_i2c_number_control(|w| {
                w.set_memory_read_mode(Bits::constant::<2>());
            });
        }
        let saved = capture_read_configuration(hardware).expect("no pulse set");
        // Another owner's read selects another address, mode and owner.
        {
            let fe = &mut phy_blocks_mut(hardware).phy_frequency_channel_oracle.fe;
            fe.modify_frequency_control(|w| {
                w.set_memory_address_low(Bits::constant::<0x013>())
                    .set_memory_address_high(false)
                    .set_hardware_frequency_disable(PhyFrequencyControl::Hardware);
            });
            fe.modify_i2c_number_control(|w| {
                w.set_memory_read_mode(Bits::constant::<0>());
            });
        }
        restore_read_configuration(hardware, saved);
        let fe = &phy_blocks(hardware).phy_frequency_channel_oracle.fe;
        let control = fe.read_frequency_control();
        let fields = |control: oer_chips_esp32s31_pac::fe::frequency_control::R| {
            (
                control.memory_address_low(),
                control.memory_address_high(),
                control.hardware_frequency_disable(),
            )
        };
        (
            (
                fields(control),
                fe.read_i2c_number_control().memory_read_mode(),
            ),
            (
                Bits::constant::<0x0a5>(),
                true,
                PhyFrequencyControl::Software,
            ),
        )
    });
    assert_eq!(before.0, after);
    assert_eq!(before.1, Bits::constant::<2>());
}

#[test]
fn an_observation_reads_the_control_and_the_parameter_word_apart() {
    let observed = |index: u8| {
        let mut log = JournalLog::new(devices(0));
        on_journal(&mut log, |hardware| {
            restore_channel_index(hardware, index);
            observe(hardware).expect("both words are in the image")
        })
    };
    let (one, two) = (observed(1), observed(2));
    // Only the control word changed between the two.
    assert_ne!(one.control_image, two.control_image);
    assert_eq!(one.parameter_image, two.parameter_image);
    assert_ne!(one.control_image, one.parameter_image);
    assert!(!one.high_address_or_reset);
    let mut log = JournalLog::new(devices(0x00_0180));
    let observation = on_journal(&mut log, |hardware| {
        reset_module(hardware);
        read_memory(hardware, address());
        observe(hardware).expect("both words are in the image")
    });
    assert!(observation.high_address_or_reset);
}

#[test]
fn a_module_reset_clears_then_sets_the_high_address_bit() {
    same_accesses(
        0,
        |hardware| reset_module(hardware),
        |hardware| {
            let fe = &mut phy_blocks_mut(hardware).phy_frequency_channel_oracle.fe;
            fe.modify_frequency_control(|w| {
                w.set_memory_address_high(false);
            });
            fe.modify_frequency_control(|w| {
                w.set_memory_address_high(true);
            });
        },
    );
}

#[test]
fn the_ownership_is_one_field_write() {
    for control in [PhyFrequencyControl::Hardware, PhyFrequencyControl::Software] {
        same_accesses(
            0,
            |hardware| set_hardware_control(hardware, control),
            |hardware| {
                phy_blocks_mut(hardware)
                    .phy_frequency_channel_oracle
                    .fe
                    .modify_frequency_control(|w| {
                        w.set_hardware_frequency_disable(control);
                    });
            },
        );
    }
}

#[test]
fn the_baseband_mode_is_one_field_write() {
    for mode in [BasebandMode::Idle, BasebandMode::Calibration] {
        same_accesses(
            0,
            |hardware| set_baseband_mode(hardware, mode),
            |hardware| {
                phy_blocks_mut(hardware)
                    .phy_frequency_channel_oracle
                    .fe
                    .modify_frequency_parameter_1_status(|w| {
                        w.set_baseband_mode(mode);
                    });
            },
        );
    }
}

#[test]
fn the_register_initialization_writes_its_mode_and_the_two_parameter_images() {
    // SOURCE: ROM_REV0_PHY_FREQUENCY_CHANNEL (`phy_freq_reg_init(2, 4)`: the
    // switch pulse cleared and hardware ownership, bit 30, the register mode
    // 0x20 with the parameter override or 0x42, the two parameter images).
    for (mode, code) in [
        (FrequencyRegisterMode::ParameterOverride, 0x20),
        (FrequencyRegisterMode::Default, 0x42),
    ] {
        same_accesses(
            0,
            |hardware| initialize_registers(hardware, mode),
            |hardware| {
                let fe = &mut phy_blocks_mut(hardware).phy_frequency_channel_oracle.fe;
                fe.modify_frequency_control(|w| {
                    w.set_channel_switch_pulse(false)
                        .set_hardware_frequency_disable(PhyFrequencyControl::Hardware);
                });
                fe.modify_frequency_control(|w| {
                    w.set_bit_30_opaque(true);
                });
                fe.modify_frequency_control(|w| {
                    w.set_bits_22_29_opaque(code);
                });
                fe.frequency_parameter_0();
                fe.frequency_parameter_1_initialization();
            },
        );
    }
}

#[test]
fn the_number_addresses_are_one_field_write_and_three_whole_words() {
    // SOURCE: ROM_REV0_PHY_FREQUENCY_CHANNEL (`phy_freq_i2c_num_addr`): the
    // first two addresses in the number control, the rest six to a word,
    // zero above them.
    let five = |value: u32| Bits::<5>::new(value).expect("five bits");
    same_accesses(
        0,
        |hardware| {
            configure_i2c_number_addresses(
                hardware,
                PhyFrequencyI2cNumberAddresses::new([4, 5, 1, 6, 7, 8, 9, 2, 3, 10, 0])
                    .expect("five bits each"),
            );
        },
        |hardware| {
            let fe = &mut phy_blocks_mut(hardware).phy_frequency_channel_oracle.fe;
            fe.modify_i2c_number_control(|w| {
                w.set_bits_8_12_opaque(five(4))
                    .set_bits_13_17_opaque(five(5));
            });
            for (index, words) in [
                (Index::constant::<0>(), [1, 6, 7, 8, 9, 2]),
                (Index::constant::<1>(), [3, 10, 0, 0, 0, 0]),
                (Index::constant::<2>(), [0; 6]),
            ] {
                let [f0, f1, f2, f3, f4, f5] = words.map(five);
                fe.write_i2c_number_word(index, |w| {
                    w.set_bits_0_4_opaque(f0)
                        .set_bits_5_9_opaque(f1)
                        .set_bits_10_14_opaque(f2)
                        .set_bits_15_19_opaque(f3)
                        .set_bits_20_24_opaque(f4)
                        .set_bits_25_29_opaque(f5);
                });
            }
        },
    );
}

#[test]
fn the_software_boundary_reads_the_local_time_and_the_number_control() {
    same_accesses(
        0,
        |hardware| observe_software_frequency_boundary(hardware),
        |hardware| {
            // The MAC local time's sample, an operation of its own device.
            phy_pac(hardware).sample_sdm_deadline_counter();
            phy_blocks(hardware)
                .phy_frequency_channel_oracle
                .fe
                .read_i2c_number_control();
        },
    );
}

#[test]
fn a_read_pulse_latches_before_its_clear() {
    // The result latches at the pulse's set: read before its clear.
    let mut log = JournalLog::new(devices(0x00_0180));
    let result = on_journal(&mut log, |hardware| {
        select(hardware);
        let fe = &mut phy_blocks_mut(hardware).phy_frequency_channel_oracle.fe;
        fe.modify_i2c_number_control(|w| {
            w.set_memory_read_mode(Bits::constant::<2>());
        });
        fe.modify_frequency_memory_read_control(|w| {
            w.set_read_pulse(true);
        });
        fe.read_frequency_memory_read_result()
            .value_cap_and_sdm()
            .bits()
    });
    assert_eq!(result, 0x00_0180);
}
