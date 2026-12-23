//! The die answers its commands as its facts say.

use oer_ip_ap_memory_octal_psram_block::commands;
use oer_portable_bus_contracts_command_port::{Data, Dummy};

use super::*;

const READ: u16 = commands::mode_register_read(0, Dummy::None).opcode.value();
const WRITE: u16 = commands::mode_register_write(0, 0).opcode.value();

#[test]
fn a_write_leaves_its_two_bytes_in_the_pair_and_a_read_answers_them() {
    let die = Die::new([0; REGISTERS]);
    assert_eq!(die.transact(WRITE, 4, 0x1234_5678), None);
    assert_eq!(die.registers(), [0, 0, 0, 0, 0x78, 0x56, 0, 0, 0, 0]);
    assert_eq!(die.transact(READ, 4, 0), Some(0x5678));
    assert_eq!(die.transact(READ, 5, 0), Some(0x0056), "the pair after MR5");
}

#[test]
fn a_command_the_die_does_not_have_changes_nothing() {
    let die = Die::new([7; REGISTERS]);
    assert_eq!(Command::of(0x0606), None);
    assert_eq!(die.transact(0x0606, 0, 0xffff), None);
    assert_eq!(die.registers(), [7; REGISTERS]);
}

#[test]
fn a_pair_past_the_last_register_keeps_what_lies_inside() {
    let die = Die::new([0; REGISTERS]);
    assert_eq!(die.transact(WRITE, 9, 0xabcd), None);
    assert_eq!(die.registers()[9], 0xcd);
    assert_eq!(die.transact(READ, 9, 0), Some(0x00cd));
    assert_eq!(die.transact(READ, 10, 0), Some(0));
}

#[test]
fn the_commands_are_told_by_the_opcodes_the_device_builds() {
    assert_eq!(Command::of(READ), Some(Command::ModeRegisterRead));
    assert_eq!(Command::of(WRITE), Some(Command::ModeRegisterWrite));
    assert!(matches!(
        commands::mode_register_read(0, Dummy::None).data,
        Data::In { .. }
    ));
}
