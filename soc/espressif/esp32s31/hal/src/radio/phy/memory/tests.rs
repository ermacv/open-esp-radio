//! The PBUS table's operations on the journal of register accesses, each
//! against the PAC's accessors with literal values on a second journal.

use oer_portable_machine_model::{AsWritten, JournalLog, Unmarked, compare_runs};
use oer_portable_values_bounded::Index;

use super::{
    PbusMemoryCommand, PbusMemoryGroupBoundary, ops::configure_pbus_memory_group_boundary,
    program_pbus_memory_entry, restore_pbus_memory_group_boundaries,
};
use crate::{
    phy_blocks_mut,
    radio::{
        domain::PhyHardware,
        phy::registers::journal::{JournalPlacement, RadioMemories, with_hardware},
    },
};

type Hardware<'h, 'a> = PhyHardware<
    'h,
    JournalPlacement<'a, AsWritten, Unmarked>,
    crate::radio::domain::WithCalibration,
>;

/// Run `run` on a PHY over `log`.
fn on_journal(log: &mut JournalLog<AsWritten>, run: impl FnOnce(&mut Hardware<'_, '_>)) {
    let memories = RadioMemories::new(log, 0);
    with_hardware(log, memories, run).expect("each memory holds its block's window");
}

/// `operation` and `expected`, each on a journal of its own, make the
/// same accesses in the same order.
fn same_accesses(
    operation: impl FnOnce(&mut Hardware<'_, '_>),
    expected: impl FnOnce(&mut Hardware<'_, '_>),
) {
    let difference = compare_runs(
        || AsWritten,
        |log| on_journal(log, operation),
        |log| on_journal(log, expected),
    );
    assert_eq!(difference, None);
}

fn boundary(group: u8, first: u8, last: u8) -> PbusMemoryGroupBoundary {
    PbusMemoryGroupBoundary::new(group, first, last).expect("a group of the twelve")
}

fn command(command: u16) -> PbusMemoryCommand {
    PbusMemoryCommand::new(command).expect("ten bits")
}

#[test]
fn a_group_boundary_takes_the_even_or_the_odd_half_of_its_pair_s_word() {
    // SOURCE: ROM_REV0_PHY_WRITE_PBUS_MEM: group 2k in the even half of
    // boundary word k, group 2k + 1 in its odd half, one read-modify-write.
    same_accesses(
        |hardware| {
            configure_pbus_memory_group_boundary(
                &mut phy_blocks_mut(hardware).phy_memory,
                boundary(6, 30, 37),
            )
        },
        |hardware| {
            phy_blocks_mut(hardware).phy_memory.modify_group_boundary(
                Index::new(3).expect("one of six words"),
                |w| {
                    w.set_even_group_first_entry(30)
                        .set_even_group_last_entry(37);
                },
            );
        },
    );
    same_accesses(
        |hardware| {
            configure_pbus_memory_group_boundary(
                &mut phy_blocks_mut(hardware).phy_memory,
                boundary(11, 59, 59),
            )
        },
        |hardware| {
            phy_blocks_mut(hardware).phy_memory.modify_group_boundary(
                Index::new(5).expect("one of six words"),
                |w| {
                    w.set_odd_group_first_entry(59).set_odd_group_last_entry(59);
                },
            );
        },
    );
}

#[test]
fn the_boundaries_restore_stores_six_whole_words_in_order_without_a_read() {
    // SOURCE: ROM_REV0_PHY_SET_PBUS_REG.
    let mut log = JournalLog::new(AsWritten);
    on_journal(&mut log, |hardware| {
        restore_pbus_memory_group_boundaries(hardware)
    });
    let stores: std::vec::Vec<_> = log
        .accesses()
        .iter()
        .map(|access| (access.offset.get(), access.direction, access.value))
        .collect();
    let write = oer_portable_machine_model::Direction::Write;
    assert_eq!(
        stores,
        [
            (0x854, write, 0x0c08_0700),
            (0x858, write, 0x1915_140d),
            (0x85c, write, 0x1d1d_1c1a),
            (0x860, write, 0x2a26_251e),
            (0x864, write, 0x3733_322b),
            (0x868, write, 0x3b3b_3a38),
        ]
    );
}

#[test]
fn an_entry_writes_its_boundary_then_its_data_then_its_command() {
    // SOURCE: ROM_REV0_PHY_WRITE_PBUS_MEM: on a group's first entry its
    // boundary, then `DATA_0`, then the ten-bit command, its index in the
    // low byte and the command bits 8 and 9 above it.
    let expected_entry = |hardware: &mut Hardware<'_, '_>, data: u32, index: u8, bit_8, bit_9| {
        let memory = &mut phy_blocks_mut(hardware).phy_memory;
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
            program_pbus_memory_entry(
                hardware,
                Some(boundary(1, 8, 12)),
                0x0004_01ff,
                command(0x208),
            );
        },
        |hardware| {
            phy_blocks_mut(hardware).phy_memory.modify_group_boundary(
                Index::new(0).expect("one of six words"),
                |w| {
                    w.set_odd_group_first_entry(8).set_odd_group_last_entry(12);
                },
            );
            expected_entry(hardware, 0x0004_01ff, 8, false, true);
        },
    );
    same_accesses(
        |hardware| program_pbus_memory_entry(hardware, None, 0x0054_01ff, command(0x13b)),
        |hardware| expected_entry(hardware, 0x0054_01ff, 0x3b, true, false),
    );
}

/// `operation` and `expected` make the same accesses over memory of no
/// bits and of every bit set.
fn same_over_fills(
    operation: impl Fn(&mut Hardware<'_, '_>),
    expected: impl Fn(&mut Hardware<'_, '_>),
) {
    for fill in [0, u32::MAX] {
        crate::radio::phy::on_journal::same_accesses(|| AsWritten, fill, &operation, &expected);
    }
}

/// The gain entry's three data words written whole, then one fresh read
/// of the command: its low field cleared, the index, the write bit.
fn gain_entry(hardware: &mut Hardware<'_, '_>, [data_0, data_1, data_2]: [u32; 3], index: u8) {
    let memory = &mut phy_blocks_mut(hardware).phy_memory;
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
    // SOURCE: ROM_REV0_PHY_WRITE_GAIN_MEM; the words are the transmit
    // encoder's packing of the fields below.
    same_over_fills(
        |hardware| {
            super::program_gain_memory_entry(
                hardware,
                super::PhyGainMemoryEntry::transmit(
                    super::TableMemoryIndex::new(0x33),
                    0x1ab,
                    0x2cd,
                    0x7e,
                    [0x101, 0x203, 0x305, 0x407],
                    0x1abc,
                ),
            );
        },
        |hardware| gain_entry(hardware, [0xc1c0_fabc, 0x90d7_0101, 0x003f_7f95], 0x33),
    );
}

#[test]
fn a_receive_gain_entry_writes_its_packed_words_then_its_command() {
    // SOURCE: ROM_REV0_PHY_WRITE_GAIN_MEM; the words are the receive
    // encoder's packing of the fields below.
    same_over_fills(
        |hardware| {
            super::program_gain_memory_entry(
                hardware,
                super::PhyGainMemoryEntry::generated_receive(
                    super::TableMemoryIndex::new(0x44),
                    [0x1f3, 0x0e1],
                    [0x55, 0x66],
                    0x1234,
                    0x0001_f8a7,
                    0x5,
                    0xc4,
                ),
            );
        },
        |hardware| gain_entry(hardware, [0x999c_3234, 0xa0ae_55f9, 0x0000_007f], 0x44),
    );
}

#[test]
fn a_receive_table_entry_writes_its_fixed_words_with_its_parameter_split_over_two() {
    // SOURCE: ROM_REV0_PHY_WRITE_GAIN_MEM: the parameter's low three bits
    // at the top of word 1, its high two bits at the bottom of word 2.
    same_over_fills(
        |hardware| {
            super::program_gain_memory_entry(
                hardware,
                super::PhyGainMemoryEntry::receive_table(super::TableMemoryIndex::new(0x21), 0xff),
            );
        },
        |hardware| gain_entry(hardware, [0x4020_0000, 0xe201_0080, 0x0000_00ff], 0x21),
    );
    same_over_fills(
        |hardware| {
            super::program_gain_memory_entry(
                hardware,
                super::PhyGainMemoryEntry::receive_table(super::TableMemoryIndex::new(0x5a), 0x00),
            );
        },
        |hardware| gain_entry(hardware, [0x4020_0000, 0x0201_0080, 0x0000_00fc], 0x5a),
    );
}

#[test]
fn each_packed_field_keeps_its_width_with_every_input_bit_set() {
    // SOURCE: ROM_REV0_PHY_WRITE_GAIN_MEM: each field is cut to its width
    // and the bits the encoders leave clear stay clear.
    let transmit = super::PhyGainMemoryEntry::transmit(
        super::TableMemoryIndex::new(0x01),
        u16::MAX,
        u16::MAX,
        u8::MAX,
        [u16::MAX; 4],
        u16::MAX,
    );
    let receive = super::PhyGainMemoryEntry::generated_receive(
        super::TableMemoryIndex::new(0x02),
        [u16::MAX; 2],
        [u16::MAX; 2],
        u16::MAX,
        u32::MAX,
        u8::MAX,
        u8::MAX,
    );
    same_over_fills(
        |hardware| {
            super::program_gain_memory_entry(hardware, transmit);
            super::program_gain_memory_entry(hardware, receive);
        },
        |hardware| {
            gain_entry(hardware, [0xffff_ffff, 0x93ff_ffff, 0x007f_ff9f], 0x01);
            gain_entry(hardware, [0xffff_ffff, 0xe7ff_ffff, 0x0000_00ff], 0x02);
        },
    );
}

#[test]
fn each_packed_field_alone_lands_in_its_own_bits() {
    // SOURCE: ROM_REV0_PHY_WRITE_GAIN_MEM: the fields overlap in the
    // words, so each input is set alone to see its own mask and shift.
    use super::PhyGainMemoryEntry as Entry;
    let none = [0; 4];
    let cases = [
        (
            Entry::generated_receive(
                super::TableMemoryIndex::new(1),
                [0; 2],
                [0; 2],
                0,
                u32::MAX,
                0,
                0,
            ),
            [0, 0x07fe_0000, 0xfc],
        ),
        (
            Entry::generated_receive(
                super::TableMemoryIndex::new(1),
                [0; 2],
                [0; 2],
                u16::MAX,
                0,
                0,
                0,
            ),
            [0x1fff, 0, 0],
        ),
        (
            Entry::transmit(super::TableMemoryIndex::new(1), 0, 0, 0, none, 0),
            [0, 0x1000_0000, 0x7f80],
        ),
        (
            Entry::transmit(super::TableMemoryIndex::new(1), u16::MAX, 0, 0, none, 0),
            [0, 0x9000_0000, 0x7f9f],
        ),
        (
            Entry::transmit(super::TableMemoryIndex::new(1), 0, u16::MAX, 0, none, 0),
            [0, 0x13fe_0000, 0x7f80],
        ),
        (
            Entry::transmit(
                super::TableMemoryIndex::new(1),
                0,
                0,
                0,
                [0, u16::MAX, 0, 0],
                0,
            ),
            [0x8000_0000, 0x1000_7fff, 0x7f80],
        ),
        (
            Entry::transmit(super::TableMemoryIndex::new(1), 0, 0, 0, none, u16::MAX),
            [0x1fff, 0x1000_0000, 0x7f80],
        ),
    ];
    let narrow = [
        (
            Entry::generated_receive(
                super::TableMemoryIndex::new(1),
                [0; 2],
                [0; 2],
                0,
                0x7000,
                0,
                0,
            ),
            [0, 0, 0x1c],
        ),
        (
            Entry::transmit(super::TableMemoryIndex::new(1), 0, 0x3f, 0, none, 0),
            [0, 0x13f0_0000, 0x7f80],
        ),
    ];
    for (entry, words) in cases.into_iter().chain(narrow) {
        same_over_fills(
            |hardware| super::program_gain_memory_entry(hardware, entry),
            |hardware| gain_entry(hardware, words, 0x01),
        );
    }
}

#[test]
fn a_tx_cfr_entry_writes_its_word_its_index_then_pulses_the_commit() {
    // SOURCE: BLOB_LIBPHY_PHY_SET_TX_CFR_MEM.
    same_over_fills(
        |hardware| {
            super::program_tx_cfr_entry(
                hardware,
                0xdead_beef,
                super::TableMemoryIndex::new(0x90).after(0x0c),
            )
        },
        |hardware| {
            let memory = &mut phy_blocks_mut(hardware).phy_memory;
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
    assert_eq!(super::TableMemoryIndex::new(0xfa).after(31).byte(), 0x19);
    assert_eq!(super::TableMemoryIndex::new(0xa0).after(0).byte(), 0xa0);
    assert_eq!(super::TableMemoryIndex::new(0xff).after(1).byte(), 0);
}

#[test]
fn the_table_base_index_is_one_read_of_its_field_and_reads_what_was_written() {
    same_over_fills(
        |hardware| {
            let _index = super::read_table_memory_base_index(hardware);
        },
        |hardware| {
            let _source = phy_blocks_mut(hardware)
                .phy_clock_oracle
                .fe
                .read_table_memory_index_source();
        },
    );
    let mut log = JournalLog::new(AsWritten);
    crate::radio::phy::on_journal::on_journal(&mut log, 0, |hardware| {
        phy_blocks_mut(hardware)
            .phy_clock_oracle
            .fe
            .modify_table_memory_index_source(|w| {
                w.set_base_index(0xa0);
            });
        assert_eq!(super::read_table_memory_base_index(hardware).byte(), 0xa0);
    });
}

#[test]
fn the_parameter_words_are_the_rom_s_fixed_images_with_the_parameter_ored_in() {
    // SOURCE: ROM_REV0_PHY_SET_PBUS_MEM: group 0's first word 0x0008_01ff
    // with the parameter at bit 9; group 8's third 0x0048_01ff with the
    // parameter at bit 12. The vendor run's journal writes 0x0048_11ff for
    // parameter 1.
    assert_eq!(super::pbus_memory_parameter_014_data(1), 0x0048_11ff);
    assert_eq!(super::pbus_memory_parameter_014_data(0), 0x0048_01ff);
    assert_eq!(
        super::pbus_memory_parameter_002_data(0xbf),
        0x0008_01ff | (0xbf << 9)
    );
}
