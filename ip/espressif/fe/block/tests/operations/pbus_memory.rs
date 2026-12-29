//! The operations of the memory of PBUS's tables on the journal of register accesses, each against
//! the accessors with literal values on a second journal.

use crate::on_journal;
use oer_ip_espressif_fe_block::iq_correction::IqCorrection;
use oer_ip_espressif_fe_block::pbus::PathValue;
use oer_ip_espressif_fe_block::pbus_memory::{
    DcCode, EncodedReceiveGain, MixerDigitalGain, PbusMemoryCommand, PbusMemoryGroupBoundary,
    PhyGainMemoryEntry, TableMemoryIndex, TransmitGain, pbus_memory_parameter_002_data,
    pbus_memory_parameter_014_data,
};
use oer_portable_machine_model::{JournalLog, OneBlock};
use oer_portable_values_bounded::Index;

type Hardware<'l> = on_journal::FrontEnd<'l, OneBlock>;

fn same_accesses(
    operation: impl FnOnce(&mut Hardware<'_>),
    expected: impl FnOnce(&mut Hardware<'_>),
) {
    on_journal::same(
        || OneBlock(&oer_ip_espressif_testing_words::FE),
        0,
        operation,
        expected,
    );
}

fn boundary(group: u8, first: u8, last: u8) -> PbusMemoryGroupBoundary {
    PbusMemoryGroupBoundary::new(
        Index::try_from_byte(group).expect("a group of the twelve"),
        Index::from_byte(first),
        Index::from_byte(last),
    )
}

fn command(command: u16) -> PbusMemoryCommand {
    PbusMemoryCommand::new(command).expect("ten bits")
}

/// The nine-bit codes `codes`.
fn codes<const N: usize>(codes: [u16; N]) -> [DcCode; N] {
    codes.map(|code| DcCode::new(code).expect("nine bits"))
}

/// The entry 1 of a receive gain whose DC points are zero.
fn receive(auxiliary: IqCorrection, encoded: u32) -> PhyGainMemoryEntry {
    PhyGainMemoryEntry::generated_receive(
        TableMemoryIndex::new(1),
        codes([0; 2]),
        codes([0; 2]),
        auxiliary,
        EncodedReceiveGain::new(encoded),
        MixerDigitalGain::constant::<0>(),
        PathValue::new(0),
    )
}

/// The entry 1 of a transmit gain with no digital correction.
fn transmit(radio: u16, baseband: u16, seed: [u16; 4], config: IqCorrection) -> PhyGainMemoryEntry {
    PhyGainMemoryEntry::transmit(
        TableMemoryIndex::new(1),
        TransmitGain {
            radio,
            baseband,
            digital: 0,
        },
        codes(seed),
        config,
    )
}

/// The correction whose word has every one of its thirteen bits set.
const EVERY_BIT: IqCorrection = IqCorrection::new(-1, -1);

#[test]
fn a_group_boundary_takes_the_even_or_the_odd_half_of_its_pair_s_word() {
    // SOURCE(esp32s31): ROM_REV0_PHY_WRITE_PBUS_MEM: group 2k in the even half of
    // boundary word k, group 2k + 1 in its odd half, one read-modify-write.
    same_accesses(
        |hardware| hardware.memory.set_group_boundary(boundary(6, 30, 37)),
        |hardware| {
            hardware
                .memory
                .modify_group_boundary(Index::new(3).expect("one of six words"), |w| {
                    w.set_even_group_first_entry(30)
                        .set_even_group_last_entry(37);
                });
        },
    );
    same_accesses(
        |hardware| hardware.memory.set_group_boundary(boundary(11, 59, 59)),
        |hardware| {
            hardware
                .memory
                .modify_group_boundary(Index::new(5).expect("one of six words"), |w| {
                    w.set_odd_group_first_entry(59).set_odd_group_last_entry(59);
                });
        },
    );
}

#[test]
fn an_entry_writes_its_boundary_then_its_data_then_its_command() {
    // SOURCE(esp32s31): ROM_REV0_PHY_WRITE_PBUS_MEM: on a group's first entry its
    // boundary, then `DATA_0`, then the ten-bit command, its index in the
    // low byte and the command bits 8 and 9 above it.
    let expected_entry = |hardware: &mut Hardware<'_>, data: u32, index: u8, bit_8, bit_9| {
        let memory = &mut hardware.memory;
        memory.write_data_0(|w| {
            w.set_value(data);
        });
        memory.modify_memory_command(|w| {
            w.set_memory_index(index)
                .assign_gain_write_or_pbus_command_bit_8(bit_8)
                .assign_pbus_command_bit_9(bit_9);
        });
    };
    same_accesses(
        |hardware| {
            hardware.memory.set_group_boundary(boundary(1, 8, 12));
            hardware.memory.write_entry(0x0004_01ff, command(0x208));
        },
        |hardware| {
            hardware
                .memory
                .modify_group_boundary(Index::new(0).expect("one of six words"), |w| {
                    w.set_odd_group_first_entry(8).set_odd_group_last_entry(12);
                });
            expected_entry(hardware, 0x0004_01ff, 8, false, true);
        },
    );
    same_accesses(
        |hardware| hardware.memory.write_entry(0x0054_01ff, command(0x13b)),
        |hardware| expected_entry(hardware, 0x0054_01ff, 0x3b, true, false),
    );
}

/// `operation` and `expected` make the same accesses over memory of no
/// bits and of every bit set.
fn same_over_fills(operation: impl Fn(&mut Hardware<'_>), expected: impl Fn(&mut Hardware<'_>)) {
    for fill in [0, u32::MAX] {
        on_journal::same(
            || OneBlock(&oer_ip_espressif_testing_words::FE),
            fill,
            &operation,
            &expected,
        );
    }
}

/// The gain entry's three data words written whole, then one fresh read
/// of the command: its low field cleared, the index, the write bit.
fn gain_entry(hardware: &mut Hardware<'_>, [data_0, data_1, data_2]: [u32; 3], index: u8) {
    let memory = &mut hardware.memory;
    memory.write_data_0(|w| {
        w.set_value(data_0);
    });
    memory.write_data_1(|w| {
        w.set_value(data_1);
    });
    memory.write_data_2(|w| {
        w.set_value(data_2);
    });
    memory.modify_memory_command(|w| {
        w.set_bits_0_10_opaque(oer_portable_values_bounded::bits::U32::constant::<0>())
            .set_memory_index(index)
            .set_gain_write_or_pbus_command_bit_8();
    });
}

#[test]
fn a_transmit_gain_entry_writes_its_packed_words_then_its_command() {
    // SOURCE(esp32s31): ROM_REV0_PHY_WRITE_GAIN_MEM; the words are the transmit
    // encoder's packing of the fields below.
    same_over_fills(
        |hardware| {
            hardware
                .memory
                .write_gain_entry(PhyGainMemoryEntry::transmit(
                    TableMemoryIndex::new(0x33),
                    TransmitGain {
                        radio: 0x1ab,
                        baseband: 0x2cd,
                        digital: 0x7e,
                    },
                    codes([0x101, 0x003, 0x105, 0x007]),
                    IqCorrection::new(-11, 60),
                ));
        },
        |hardware| gain_entry(hardware, [0xc140_fabc, 0x90d7_0101, 0x003f_7f95], 0x33),
    );
}

#[test]
fn a_receive_gain_entry_writes_its_packed_words_then_its_command() {
    // SOURCE(esp32s31): ROM_REV0_PHY_WRITE_GAIN_MEM; the words are the receive
    // encoder's packing of the fields below.
    same_over_fills(
        |hardware| {
            hardware
                .memory
                .write_gain_entry(PhyGainMemoryEntry::generated_receive(
                    TableMemoryIndex::new(0x44),
                    codes([0x1f3, 0x0e1]),
                    codes([0x55, 0x66]),
                    IqCorrection::new(-28, 52),
                    EncodedReceiveGain::new(0x0001_f8a7),
                    MixerDigitalGain::constant::<5>(),
                    PathValue::new(0xc4),
                ));
        },
        |hardware| gain_entry(hardware, [0x999c_3234, 0xa0ae_55f9, 0x0000_007f], 0x44),
    );
}

#[test]
fn a_receive_table_entry_writes_its_fixed_words_with_its_parameter_split_over_two() {
    // SOURCE(esp32s31): ROM_REV0_PHY_WRITE_GAIN_MEM: the parameter's low three bits
    // at the top of word 1, its high two bits at the bottom of word 2.
    same_over_fills(
        |hardware| {
            hardware
                .memory
                .write_gain_entry(PhyGainMemoryEntry::receive_table(
                    TableMemoryIndex::new(0x21),
                    PathValue::new(0xff),
                ));
        },
        |hardware| gain_entry(hardware, [0x4020_0000, 0xe201_0080, 0x0000_00ff], 0x21),
    );
    same_over_fills(
        |hardware| {
            hardware
                .memory
                .write_gain_entry(PhyGainMemoryEntry::receive_table(
                    TableMemoryIndex::new(0x5a),
                    PathValue::new(0x00),
                ));
        },
        |hardware| gain_entry(hardware, [0x4020_0000, 0x0201_0080, 0x0000_00fc], 0x5a),
    );
}

#[test]
fn each_packed_field_keeps_its_width_with_every_input_bit_set() {
    // SOURCE(esp32s31): ROM_REV0_PHY_WRITE_GAIN_MEM: each field is cut to its width
    // and the bits the encoders leave clear stay clear.
    let transmit = PhyGainMemoryEntry::transmit(
        TableMemoryIndex::new(0x01),
        TransmitGain {
            radio: u16::MAX,
            baseband: u16::MAX,
            digital: u8::MAX,
        },
        codes([0x1ff; 4]),
        EVERY_BIT,
    );
    let receive = PhyGainMemoryEntry::generated_receive(
        TableMemoryIndex::new(0x02),
        codes([0x1ff; 2]),
        codes([0x1ff; 2]),
        EVERY_BIT,
        EncodedReceiveGain::new(u32::MAX),
        MixerDigitalGain::constant::<7>(),
        PathValue::new(u8::MAX),
    );
    same_over_fills(
        |hardware| {
            hardware.memory.write_gain_entry(transmit);
            hardware.memory.write_gain_entry(receive);
        },
        |hardware| {
            gain_entry(hardware, [0xffff_ffff, 0x93ff_ffff, 0x007f_ff9f], 0x01);
            gain_entry(hardware, [0xffff_ffff, 0xe7ff_ffff, 0x0000_00ff], 0x02);
        },
    );
}

#[test]
fn each_packed_field_alone_lands_in_its_own_bits() {
    // SOURCE(esp32s31): ROM_REV0_PHY_WRITE_GAIN_MEM: the fields overlap in the
    // words, so each input is set alone to see its own mask and shift.
    const NONE: IqCorrection = IqCorrection::NONE;
    let none = [0; 4];
    let cases = [
        (receive(NONE, u32::MAX), [0, 0x07fe_0000, 0xfc]),
        (receive(EVERY_BIT, 0), [0x1fff, 0, 0]),
        (transmit(0, 0, none, NONE), [0, 0x1000_0000, 0x7f80]),
        (transmit(u16::MAX, 0, none, NONE), [0, 0x9000_0000, 0x7f9f]),
        (transmit(0, u16::MAX, none, NONE), [0, 0x13fe_0000, 0x7f80]),
        (
            transmit(0, 0, [0, 0x1ff, 0, 0], NONE),
            [0x8000_0000, 0x1000_00ff, 0x7f80],
        ),
        (
            transmit(0, 0, none, EVERY_BIT),
            [0x1fff, 0x1000_0000, 0x7f80],
        ),
    ];
    let narrow = [
        (receive(NONE, 0x7000), [0, 0, 0x1c]),
        (transmit(0, 0x3f, none, NONE), [0, 0x13f0_0000, 0x7f80]),
    ];
    for (entry, words) in cases.into_iter().chain(narrow) {
        same_over_fills(
            |hardware| hardware.memory.write_gain_entry(entry),
            |hardware| gain_entry(hardware, words, 0x01),
        );
    }
}

#[test]
fn a_tx_cfr_entry_writes_its_word_its_index_then_pulses_the_commit() {
    // SOURCE(esp32s31): BLOB_LIBPHY_PHY_SET_TX_CFR_MEM.
    same_over_fills(
        |hardware| {
            hardware.memory.write_tx_cfr_entry(
                0xdead_beef,
                TableMemoryIndex::new(0x90).after(Index::constant::<0x0c>()),
            )
        },
        |hardware| {
            let memory = &mut hardware.memory;
            memory.write_data_0(|w| {
                w.set_value(0xdead_beef);
            });
            memory.modify_memory_command(|w| {
                w.set_memory_index(0x9c);
            });
            memory.modify_memory_command(|w| {
                w.set_tx_cfr_commit();
            });
            memory.modify_memory_command(|w| {
                w.clear_tx_cfr_commit();
            });
        },
    );
}

#[test]
fn a_memory_index_wraps_in_its_byte() {
    assert_eq!(
        TableMemoryIndex::new(0xfa)
            .after(Index::constant::<31>())
            .byte(),
        0x19
    );
    assert_eq!(
        TableMemoryIndex::new(0xa0)
            .after(Index::constant::<0>())
            .byte(),
        0xa0
    );
    assert_eq!(
        TableMemoryIndex::new(0xff)
            .after(Index::constant::<1>())
            .byte(),
        0
    );
}

#[test]
fn the_table_base_index_is_one_read_of_its_field_and_reads_what_was_written() {
    same_over_fills(
        |hardware| {
            let _index = hardware.clocks.table_base_index();
        },
        |hardware| {
            let _source = hardware.clocks.read_table_memory_index_source();
        },
    );
    let mut log = JournalLog::new(OneBlock(&oer_ip_espressif_testing_words::FE));
    on_journal::on_journal(&mut log, 0, |hardware| {
        hardware.clocks.modify_table_memory_index_source(|w| {
            w.set_base_index(0xa0);
        });
        assert_eq!(hardware.clocks.table_base_index().byte(), 0xa0);
    });
}

#[test]
fn the_parameter_words_are_the_rom_s_fixed_images_with_the_parameter_ored_in() {
    // SOURCE(esp32s31): ROM_REV0_PHY_SET_PBUS_MEM: group 0's first word 0x0008_01ff
    // with the parameter at bit 9; group 8's third 0x0048_01ff with the
    // parameter at bit 12. The vendor run's journal writes 0x0048_11ff for
    // parameter 1.
    assert_eq!(
        pbus_memory_parameter_014_data(PathValue::new(1)),
        0x0048_11ff
    );
    assert_eq!(
        pbus_memory_parameter_014_data(PathValue::new(0)),
        0x0048_01ff
    );
    assert_eq!(
        pbus_memory_parameter_002_data(PathValue::new(0xbf)),
        0x0008_01ff | (0xbf << 9)
    );
}
