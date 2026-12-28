//! The accelerator's operations on the journal: the words each stores, as the vendor's layer
//! stores them.
//!
//! SOURCE: `ESP_IDF_4D80C1B2_S31_SHA_REG_H`, `sha_ll.h`.

use std::vec::Vec;

use oer_portable_machine_mmio::{Block, hook::Hooked};
use oer_portable_machine_model::{AsWritten, Direction, JournalLog, Region};
use oer_portable_values_address_space::Address;

use super::{
    Accelerator, BlockWords, State, StateWords,
    registers::{self, Engine, SIZE},
};

/// An operation of the accelerator over a journal.
type Operation = fn(&mut Accelerator<Hooked<'_, JournalLog<AsWritten>>>);

const REGION: Region = match Region::new("SHA", Address::new(0x1000), SIZE) {
    Some(region) => region,
    None => panic!("the block ends inside the address space"),
};

/// The words that `operation` stores over `fill`, each with its byte offset.
fn stores(
    fill: u32,
    operation: impl FnOnce(&mut Accelerator<Hooked<'_, JournalLog<AsWritten>>>),
) -> Vec<(usize, u32)> {
    let mut log = JournalLog::new(AsWritten);
    let memory = log.block(REGION, fill);
    operation(&mut Accelerator::new(Engine::new(
        Block::hooked(&log, memory).expect("the memory holds the block"),
    )));
    log.accesses()
        .into_iter()
        .filter(|access| access.direction == Direction::Write)
        .map(|access| {
            let offset = usize::try_from(access.offset.get()).expect("a small block");
            (offset, access.value)
        })
        .collect()
}

/// `words` one behind the other from `from`.
fn placed(from: usize, words: &[u32]) -> Vec<(usize, u32)> {
    words
        .iter()
        .enumerate()
        .map(|(index, word)| (from + 4 * index, *word))
        .collect()
}

const BLOCK: BlockWords = [
    0x0102_0304,
    0x0506_0708,
    0x090a_0b0c,
    0x0d0e_0f10,
    0x1112_1314,
    0x1516_1718,
    0x191a_1b1c,
    0x1d1e_1f20,
    0x2122_2324,
    0x2526_2728,
    0x292a_2b2c,
    0x2d2e_2f30,
    0x3132_3334,
    0x3536_3738,
    0x393a_3b3c,
    0x3d3e_3f40,
];
const STATE: StateWords = [
    0xa1a2_a3a4,
    0xb1b2_b3b4,
    0xc1c2_c3c4,
    0xd1d2_d3d4,
    0xe1e2_e3e4,
    0xf1f2_f3f4,
    0x5152_5354,
    0x6162_6364,
];

/// The interrupt's enable, and the accelerator's hold (`FREE` = 0), which the vendor's layer has
/// no function for: each by its field alone.
#[test]
fn what_the_typical_mode_does_without_is_off_by_a_field_each() {
    let fields: [(usize, Operation); 2] = [
        (registers::int_ena::OFFSET, |unit| unit.disable_interrupt()),
        (registers::free::OFFSET, |unit| unit.hold()),
    ];
    for (offset, off) in fields {
        assert_eq!(stores(0, off), [(offset, 0)]);
        assert_eq!(stores(u32::MAX, off), [(offset, !1)]);
    }
}

/// `sha_ll_set_mode`: `esp_sha_type`'s number.
#[test]
fn a_hash_is_the_vendor_s_number() {
    assert_eq!(
        stores(0, |unit| unit.sha1()),
        [(registers::mode::OFFSET, 0)]
    );
    assert_eq!(
        stores(0, |unit| unit.sha256()),
        [(registers::mode::OFFSET, 2)]
    );
}

/// `sha_ll_fill_text_block` and `sha_ll_write_digest`: a word at a time from the first.
#[test]
fn a_block_and_a_state_are_stored_from_their_first_word() {
    assert_eq!(
        stores(0, |unit| unit.write_block(&BLOCK)),
        placed(registers::m::OFFSET, &BLOCK)
    );
    assert_eq!(
        stores(0, |unit| unit.write_state(&STATE)),
        placed(registers::h::OFFSET, &STATE)
    );
    // The vendor's stores: no word is read for its own.
    let mut log = JournalLog::new(AsWritten);
    let memory = log.block(REGION, 0);
    let mut unit = Accelerator::new(Engine::new(
        Block::hooked(&log, memory).expect("the memory holds the block"),
    ));
    unit.write_block(&BLOCK);
    unit.write_state(&STATE);
    assert_eq!(log.accesses().len(), 16 + 8);
}

/// `sha_ll_start_block` and `sha_ll_continue_block`: a store of 1, whatever the word reads.
#[test]
fn a_start_is_one_store_of_its_trigger() {
    for fill in [0, u32::MAX] {
        assert_eq!(
            stores(fill, |unit| unit.start()),
            [(registers::start::OFFSET, 1)]
        );
        assert_eq!(
            stores(fill, |unit| unit.resume()),
            [(registers::r#continue::OFFSET, 1)]
        );
    }
}

/// `sha_ll_busy` and `sha_ll_read_digest`: the word alone, and the state's words from the first.
#[test]
fn the_work_s_state_and_the_hash_s_are_read_where_they_lie() {
    for (busy, expected) in [(0, State::Idle), (1, State::Busy)] {
        let mut log = JournalLog::new(|read: &oer_portable_machine_model::Read| {
            let offset = usize::try_from(read.offset.get()).expect("a small block");
            let word = |from: usize, words: &[u32]| {
                offset
                    .checked_sub(from)
                    .and_then(|at| words.get(at / 4).copied())
            };
            if offset == registers::busy::OFFSET {
                return busy;
            }
            word(registers::m::OFFSET, &BLOCK)
                .or_else(|| word(registers::h::OFFSET, &STATE))
                .unwrap_or(u32::MAX)
        });
        let memory = log.block(REGION, 0);
        let accelerator = Accelerator::new(Engine::new(
            Block::hooked(&log, memory).expect("the memory holds the block"),
        ));
        assert_eq!(accelerator.state(), expected);
        let mut state = StateWords::default();
        accelerator.read_state(&mut state);
        assert_eq!(state, STATE);
        assert_eq!(accelerator.read_block(), BLOCK);
        assert_eq!(log.accesses().len(), 1 + 8 + 16);
    }
}
