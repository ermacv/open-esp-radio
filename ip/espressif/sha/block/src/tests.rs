//! The accelerator's operations on the journal: the words each stores, as the vendor's layer
//! stores them.
//!
//! SOURCE: `ESP_IDF_4D80C1B2_S31_SHA_REG_H`, `sha_ll.h`.

use std::vec::Vec;

use oer_portable_machine_mmio::{Block, hook::Hooked};
use oer_portable_machine_model::{JournalLog, OneBlock, Probe, compare_runs};
use oer_portable_values_bounded::Index;

use super::{
    Accelerator, BlockWords, State, StateWords,
    registers::{self, Engine, SIZE, free::Free, h, int_ena::IntEna, m},
};

/// An operation of the accelerator over a journal.
type Operation = fn(&mut Accelerator<Hooked<'_, JournalLog<OneBlock>, Unit>>);

/// The tests' instance of the block.
pub(crate) struct Unit;
impl oer_portable_machine_mmio::Instance for Unit {
    const BASE: usize = 0x1000;
    const BYTES: usize = SIZE;
}

type Log = JournalLog<OneBlock>;
type Words<'l> = Engine<Hooked<'l, Log, Unit>>;

fn words(log: &Log) -> Words<'_> {
    Engine::new(Block::hooked_at(log, Unit))
}

/// `operation` makes the accesses of `expected`, over zeros and over ones.
fn same(
    operation: impl Fn(&mut Accelerator<Hooked<'_, Log, Unit>>),
    expected: impl Fn(&mut Words<'_>),
) {
    for fill in [0, u32::MAX] {
        let difference = compare_runs(
            || OneBlock(&oer_ip_espressif_testing_words::SHA),
            |log| {
                log.fill(fill);
                operation(&mut Accelerator::new(words(log)));
            },
            |log| {
                log.fill(fill);
                expected(&mut words(log));
            },
        );
        assert_eq!(difference, None, "over {fill:#x}");
    }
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
    same(
        |unit| unit.disable_interrupt(),
        |words| {
            words.modify_int_ena(|word| {
                word.set_int_ena(IntEna::Disabled);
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
}

/// `sha_ll_set_mode`: `esp_sha_type`'s number.
#[test]
fn a_hash_is_the_vendor_s_number() {
    let hashes: [(Operation, u32); 2] = [(|unit| unit.sha1(), 0), (|unit| unit.sha256(), 2)];
    for (hash, number) in hashes {
        let log = JournalLog::new(OneBlock(&oer_ip_espressif_testing_words::SHA));
        log.fill(0);
        hash(&mut Accelerator::new(words(&log)));
        let mode = |at: &Probe| {
            let words: Engine<Hooked<'_, Probe, Unit>> = Engine::new(Block::hooked_at(at, Unit));
            words.read_mode().mode().get()
        };
        let told: Vec<_> = log
            .told(&[&mode])
            .into_iter()
            .map(|(_, mode)| mode)
            .collect();
        assert_eq!(told, [number]);
    }
}

/// `sha_ll_fill_text_block` and `sha_ll_write_digest`: a word at a time from the first, none read for
/// its own.
#[test]
fn a_block_and_a_state_are_stored_from_their_first_word() {
    same(
        |unit| unit.write_block(&BLOCK),
        |words| {
            for (index, data) in Index::every().zip(BLOCK) {
                words.store_m(index, m::Whole { data });
            }
        },
    );
    same(
        |unit| unit.write_state(&STATE),
        |words| {
            for (index, data) in Index::every().zip(STATE) {
                words.store_h(index, h::Whole { data });
            }
        },
    );
}

/// `sha_ll_start_block` and `sha_ll_continue_block`: a store of 1, whatever the word reads.
#[test]
fn a_start_is_one_store_of_its_trigger() {
    same(|unit| unit.start(), |words| words.trigger_start_start());
    same(
        |unit| unit.resume(),
        |words| words.trigger_continue_continue(),
    );
}

/// `sha_ll_busy` and `sha_ll_read_digest`: the word alone, and the state's words from the first.
#[test]
fn the_work_s_state_and_the_hash_s_are_read_where_they_lie() {
    for (busy, expected) in [(0, State::Idle), (1, State::Busy)] {
        let log = JournalLog::new(|read: &oer_portable_machine_model::Read| {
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
        let accelerator = Accelerator::new(Engine::new(Block::hooked_at(&log, Unit)));
        assert_eq!(accelerator.state(), expected);
        let mut state = StateWords::default();
        accelerator.read_state(&mut state);
        assert_eq!(state, STATE);
        assert_eq!(accelerator.read_block(), BLOCK);
        assert_eq!(log.accesses().len(), 1 + 8 + 16);
    }
}
