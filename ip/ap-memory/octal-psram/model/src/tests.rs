//! The die answers its commands as its facts say.

use oer_ip_ap_memory_octal_psram_block::commands;
use oer_portable_bus_contracts_command_port::{Data, Dummy};

use super::*;

const READ: u16 = commands::mode_register_read(0, Dummy::None).opcode.value();
const WRITE: u16 = commands::mode_register_write(0, 0).opcode.value();

#[test]
fn a_write_leaves_its_two_bytes_in_the_pair_and_a_read_answers_them() {
    let die = Die::new([0; REGISTERS]);
    assert_eq!(die.transact(WRITE, 4, &first(0x1234_5678)), None);
    assert_eq!(die.registers(), [0, 0, 0, 0, 0x78, 0x56, 0, 0, 0, 0]);
    assert_eq!(die.transact(READ, 4, &first(0)), Some(first(0x5678)));
    assert_eq!(
        die.transact(READ, 5, &first(0)),
        Some(first(0x0056)),
        "the pair after MR5"
    );
}

#[test]
fn a_command_the_die_does_not_have_changes_nothing() {
    let die = Die::new([7; REGISTERS]);
    assert_eq!(Command::of(0x0606), None);
    assert_eq!(die.transact(0x0606, 0, &first(0xffff)), None);
    assert_eq!(die.registers(), [7; REGISTERS]);
}

#[test]
fn a_pair_past_the_last_register_keeps_what_lies_inside() {
    let die = Die::new([0; REGISTERS]);
    assert_eq!(die.transact(WRITE, 9, &first(0xabcd)), None);
    assert_eq!(die.registers()[9], 0xcd);
    assert_eq!(die.transact(READ, 9, &first(0)), Some(first(0x00cd)));
    assert_eq!(die.transact(READ, 10, &first(0)), Some(first(0)));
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

/// The words of a transaction whose first is `word`.
fn first(word: u32) -> [u32; 16] {
    let mut words = [0; 16];
    words[0] = word;
    words
}

#[test]
fn the_memory_keeps_the_words_sent_and_answers_them() {
    let die = Die::new([0; REGISTERS]);
    let block = core::array::from_fn(|index| 0x100 + index as u32);
    assert_eq!(die.transact(0x8080, 0x40, &block), None);
    assert_eq!(die.transact(0x0000, 0x40, &[0; 16]), Some(block));
    let later = die.transact(0x0000, 0x44, &[0; 16]).expect("it answers");
    assert_eq!((later[0], later[14], later[15]), (0x101, 0x10f, 0));
    assert_eq!(die.registers(), [0; REGISTERS]);
}

#[test]
fn a_die_in_half_sleep_takes_no_command_until_its_select_is_held_low() {
    let die = Die::new([0; REGISTERS]);
    die.transact(0x8080, 0x40, &[7; 16]);
    die.transact(WRITE, 6, &first(0xf0));
    assert!(die.is_asleep());
    die.transact(WRITE, 4, &first(0x60));
    assert_eq!(die.transact(0x0000, 0x40, &[0; 16]), None);
    die.chip_select_held_low();
    assert!(!die.is_asleep());
    assert_eq!(die.registers()[4], 0);
    assert_eq!(
        die.transact(0x0000, 0x40, &[0; 16]),
        Some([7; 16]),
        "its content"
    );
}
