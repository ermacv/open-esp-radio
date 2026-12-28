//! The accelerator's operations on the journal: each against the stores that the vendor's layer
//! makes, written out through the registers' accessors on a second journal, over zeros and over
//! ones. The vendor stores whole words where ours keep what their registers read: the two are the
//! same over zeros, and there the words stand as the vendor's numbers.
//!
//! SOURCE: ESP-IDF b30ad8ba, `esp_hal_security/esp32s31/include/hal/aes_ll.h`.

use std::vec::Vec;

use oer_portable_machine_mmio::{Block, hook::Hooked};
use oer_portable_machine_model::{
    AsWritten, Direction, JournalBlock, JournalLog, Region, compare_runs,
};
use oer_portable_values_address_space::Address;

use super::{
    Accelerator, DmaEnable, Engine, Free, Index, IntEna, Mode, PseudoEn, UseHardwareKey,
    registers::{self, SIZE},
};

type Log = JournalLog<AsWritten>;
type Words<'l> = Engine<Hooked<'l, Log>>;
/// An operation of the accelerator over a journal.
type Operation = fn(&mut Accelerator<Hooked<'_, Log>>);

const REGION: Region = match Region::new("AES", Address::new(0x1000), SIZE) {
    Some(region) => region,
    None => panic!("the block ends inside the address space"),
};

fn words(log: &Log, memory: JournalBlock) -> Words<'_> {
    Engine::new(Block::hooked(log, memory).expect("the memory holds the block"))
}

/// `operation` makes the accesses of `expected`, over zeros and over ones.
fn same(operation: impl Fn(&mut Accelerator<Hooked<'_, Log>>), expected: impl Fn(&mut Words<'_>)) {
    for fill in [0, u32::MAX] {
        let difference = compare_runs(
            || AsWritten,
            |log| {
                let memory = log.block(REGION, fill);
                operation(&mut Accelerator::new(words(log, memory)));
            },
            |log| {
                let memory = log.block(REGION, fill);
                expected(&mut words(log, memory));
            },
        );
        assert_eq!(difference, None, "over {fill:#x}");
    }
}

/// The words that `operation` stores over zeros, each with its byte offset.
fn stores(operation: impl FnOnce(&mut Accelerator<Hooked<'_, Log>>)) -> Vec<(usize, u32)> {
    let mut log = Log::new(AsWritten);
    let memory = log.block(REGION, 0);
    operation(&mut Accelerator::new(words(&log, memory)));
    log.accesses()
        .into_iter()
        .filter(|access| access.direction == Direction::Write)
        .map(|access| {
            let offset = usize::try_from(access.offset.get()).expect("a small block");
            (offset, access.value)
        })
        .collect()
}

/// `aes_ll_interrupt_enable`, `aes_ll_dma_enable` and `aes_ll_enable_pseudo_rounds`, each with
/// `false`; and the accelerator's hold, `FREE` = 0 (`TRM_S31_V01_AES`), which the vendor's layer
/// has no function for.
#[test]
fn what_the_typical_mode_does_without_is_off_by_a_field_each() {
    same(
        |unit| unit.disable_interrupt(),
        |words| {
            words.modify_int_ena(|word| {
                word.set_int_ena(IntEna::Disabled);
            });
        },
    );
    same(
        |unit| unit.disable_dma(),
        |words| {
            words.modify_dma_enable(|word| {
                word.set_dma_enable(DmaEnable::Typical);
            });
        },
    );
    same(
        |unit| unit.disable_pseudo_rounds(),
        |words| {
            words.modify_pseudo(|word| {
                word.set_pseudo_en(PseudoEn::Disabled);
            });
        },
    );
    same(
        |unit| unit.hold(),
        |words| {
            words.modify_free(|word| {
                word.set_free(Free::Held);
            });
        },
    );
    // Each code is the vendor's zero.
    let off: [Operation; 4] = [
        |unit| unit.disable_interrupt(),
        |unit| unit.disable_dma(),
        |unit| unit.disable_pseudo_rounds(),
        |unit| unit.hold(),
    ];
    for off in off {
        assert!(stores(off).iter().all(|(_, word)| *word == 0));
    }
}

/// `aes_ll_set_mode`: the key's octets by eight less two, 0 for a key of 128 bits, and 4 more to
/// decrypt. The key is the software's.
#[test]
fn a_direction_is_the_vendor_s_number_with_the_software_s_key() {
    let directions: [(Operation, Mode, u32); 2] = [
        (|unit| unit.encrypt128(), Mode::Encrypt128, 0),
        (|unit| unit.decrypt128(), Mode::Decrypt128, 4),
    ];
    for (operation, mode, number) in directions {
        same(operation, |words| {
            words.modify_mode(|word| {
                word.set_mode(mode)
                    .set_use_hardware_key(UseHardwareKey::Software);
            });
        });
        assert_eq!(stores(operation), [(registers::mode::OFFSET, number)]);
    }
}

/// `aes_ll_write_key` and `aes_ll_write_block`: a word at a time from the first, four octets on.
#[test]
fn a_key_and_a_block_are_stored_from_their_first_word() {
    const KEY: [u32; 8] = [
        0x0102_0304,
        0x0506_0708,
        0x090a_0b0c,
        0x0d0e_0f10,
        0x1112_1314,
        0x1516_1718,
        0x191a_1b1c,
        0x1d1e_1f20,
    ];
    const BLOCK: [u32; 4] = [0xa1a2_a3a4, 0xb1b2_b3b4, 0xc1c2_c3c4, 0xd1d2_d3d4];
    fn placed(from: usize, words: &[u32]) -> Vec<(usize, u32)> {
        words
            .iter()
            .enumerate()
            .map(|(index, word)| (from + 4 * index, *word))
            .collect()
    }
    same(
        |accelerator| accelerator.write_key(&KEY),
        |words| {
            for (index, value) in Index::every().zip(KEY) {
                words.modify_key(index, |word| {
                    word.set_data(value);
                });
            }
        },
    );
    assert_eq!(
        stores(|accelerator| accelerator.write_key(&KEY)),
        placed(registers::key::OFFSET, &KEY)
    );
    same(
        |accelerator| accelerator.write_block(&BLOCK),
        |words| {
            for (index, value) in Index::every().zip(BLOCK) {
                words.modify_text_in(index, |word| {
                    word.set_data(value);
                });
            }
        },
    );
    assert_eq!(
        stores(|accelerator| accelerator.write_block(&BLOCK)),
        placed(registers::text_in::OFFSET, &BLOCK)
    );
}

/// `aes_ll_start_transform`: a store of 1, whatever the word reads.
#[test]
fn a_start_is_one_store_of_its_trigger() {
    same(
        |unit| unit.start(),
        |words| {
            words.trigger_trigger_trigger();
        },
    );
    assert_eq!(
        stores(|unit| unit.start()),
        [(registers::trigger::OFFSET, 1)]
    );
}

/// `aes_ll_get_state` and `aes_ll_read_block`: the state's word alone, and the four words of the
/// answer from the first.
#[test]
fn the_state_and_the_block_are_read_where_they_lie() {
    let answer = [0xa1a2_a3a4, 0xb1b2_b3b4, 0xc1c2_c3c4, 0xd1d2_d3d4];
    let mut log = JournalLog::new(|read: &oer_portable_machine_model::Read| {
        let offset = usize::try_from(read.offset.get()).expect("a small block");
        if offset == registers::state::OFFSET {
            return 2;
        }
        offset
            .checked_sub(registers::text_out::OFFSET)
            .and_then(|at| answer.get(at / 4).copied())
            .unwrap_or(u32::MAX)
    });
    let memory = log.block(REGION, 0);
    let accelerator = Accelerator::new(Engine::new(
        Block::hooked(&log, memory).expect("the memory holds the block"),
    ));
    assert_eq!(accelerator.state().get(), 2);
    assert_eq!(accelerator.read_block(), answer);
    assert_eq!(log.accesses().len(), 5);
}
