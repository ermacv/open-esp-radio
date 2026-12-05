//! The PBUS table's operations on the journal of register accesses, each
//! against the PAC's accessors with literal values on a second journal.

use oer_portable_bounded::Index;
use oer_tools_test_journal::{AsWritten, JournalLog, Unmarked, compare_runs};

use super::{
    PbusMemoryCommand, PbusMemoryGroupBoundary, configure_pbus_memory_group_boundary,
    program_pbus_memory_entry,
};
use crate::{
    phy_blocks_mut,
    radio::{
        domain::PhyHardware,
        phy::registers::journal::{JournalPlacement, RadioMemories, with_hardware},
    },
};

type Hardware<'h, 'a> = PhyHardware<'h, JournalPlacement<'a, AsWritten, Unmarked>>;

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
        |hardware| configure_pbus_memory_group_boundary(hardware, boundary(6, 30, 37)),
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
        |hardware| configure_pbus_memory_group_boundary(hardware, boundary(11, 59, 59)),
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
                .set_gain_write_or_pbus_command_bit_8(bit_8)
                .set_pbus_command_bit_9(bit_9);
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
