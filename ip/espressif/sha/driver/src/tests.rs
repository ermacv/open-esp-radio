//! The engine over a journal of the block's words, the block answered by a model whose
//! compressions are RustCrypto's: what a run answers, what it leaves, and what stops it.

use super::*;
use core::cell::{Cell, RefCell};
use oer_ip_espressif_sha_block::registers::{
    Engine as Words, SIZE, busy, r#continue, free, h, int_ena, m, mode, resets, start,
};
use oer_portable_crypto_modes::conformance;
use oer_portable_machine_mmio::{Block as Registers, hook::Hooked};
use oer_portable_machine_model::{Answers, BlockWords, JournalLog, Read, Write};
use std::vec::Vec;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Gate {
    Off,
    On,
}

/// What `BUSY` answers after a start.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Answer {
    /// Busy for so many reads.
    Busy(usize),
    /// Busy for ever.
    Stuck,
}

/// What reached the accelerator, words of one operation as one step with their number.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Step {
    On,
    Reset,
    Off,
    InterruptOff,
    Hold,
    Mode(u32),
    Block(usize),
    State(usize),
    Start,
    Continue,
    Read(usize),
}

/// The accelerator in a chip.
struct Chip {
    gate: Cell<Gate>,
    block: Cell<[u32; 16]>,
    state: Cell<[u32; 8]>,
    mode: Cell<u32>,
    answer: Answer,
    busy_left: Cell<usize>,
    steps: RefCell<Vec<Step>>,
}

impl Chip {
    fn new(answer: Answer) -> Self {
        Self {
            gate: Cell::new(Gate::Off),
            // What another owner left: a run that took it shows.
            block: Cell::new([!0; 16]),
            state: Cell::new([!0; 8]),
            mode: Cell::new(!0),
            answer,
            busy_left: Cell::new(0),
            steps: RefCell::new(Vec::new()),
        }
    }

    fn step(&self, step: Step) {
        let mut steps = self.steps.borrow_mut();
        match (steps.last_mut(), step) {
            (Some(Step::Block(count)), Step::Block(more))
            | (Some(Step::State(count)), Step::State(more))
            | (Some(Step::Read(count)), Step::Read(more)) => *count += more,
            _ => steps.push(step),
        }
    }

    /// The reset leaves zeros in both memories and ends a calculation
    /// (`HW726_S31_SHA_20261228`).
    fn reset(&self) {
        assert_eq!(self.gate.get(), Gate::On, "a reset with no clock");
        self.block.set([0; 16]);
        self.state.set([0; 8]);
        self.busy_left.set(0);
    }

    fn is_busy(&self) -> bool {
        self.busy_left.get() > 0
    }

    /// The words are octets, the first the least significant: read apart from the driver.
    fn calculate(&self, from: Option<[u32; 8]>) {
        assert!(!self.is_busy(), "a start while it calculates");
        self.busy_left.set(match self.answer {
            Answer::Busy(reads) => reads,
            Answer::Stuck => usize::MAX,
        });
        let block: Vec<u8> = self
            .block
            .get()
            .iter()
            .flat_map(|word| word.to_le_bytes())
            .collect();
        let block: [u8; 64] = block.try_into().unwrap();
        let from = from.map(|words| words.map(u32::swap_bytes));
        let mut state = [0; 8];
        match self.mode.get() {
            0 => {
                let mut words = from.map_or(
                    [
                        0x6745_2301,
                        0xefcd_ab89,
                        0x98ba_dcfe,
                        0x1032_5476,
                        0xc3d2_e1f0,
                    ],
                    |words| *words.first_chunk().unwrap(),
                );
                sha1::compress(&mut words, &[block.into()]);
                state[..5].copy_from_slice(&words);
            }
            2 => {
                state = from.unwrap_or([
                    0x6a09_e667,
                    0xbb67_ae85,
                    0x3c6e_f372,
                    0xa54f_f53a,
                    0x510e_527f,
                    0x9b05_688c,
                    0x1f83_d9ab,
                    0x5be0_cd19,
                ]);
                sha2::compress256(&mut state, &[block.into()]);
            }
            other => panic!("the hash {other}"),
        }
        self.state.set(state.map(u32::swap_bytes));
    }
}

/// The element of the array of `count` words from `offset` that `at` is.
fn element(at: usize, offset: usize, count: usize) -> Option<usize> {
    at.checked_sub(offset)
        .map(|at| at / 4)
        .filter(|at| *at < count)
}

impl Answers for Chip {
    fn facts(
        &self,
        _: oer_portable_machine_model::Region,
    ) -> Option<&'static oer_portable_machine_model::BlockFacts> {
        Some(&oer_ip_espressif_testing_words::SHA)
    }

    fn written(&self, _: &mut BlockWords<'_>, write: &Write) {
        assert_eq!(self.gate.get(), Gate::On, "a store with no clock");
        let at = usize::try_from(write.offset.get()).unwrap();
        if let Some(index) = element(at, m::OFFSET, 16) {
            let mut words = self.block.get();
            words[index] = write.word;
            self.block.set(words);
            return self.step(Step::Block(1));
        }
        if let Some(index) = element(at, h::OFFSET, 8) {
            let mut words = self.state.get();
            words[index] = write.word;
            self.state.set(words);
            return self.step(Step::State(1));
        }
        match at {
            int_ena::OFFSET => {
                assert_eq!(write.word & int_ena::INT_ENA_MASK, 0);
                self.step(Step::InterruptOff);
            }
            free::OFFSET => {
                assert_eq!(write.word & free::FREE_MASK, 0);
                self.step(Step::Hold);
            }
            mode::OFFSET => {
                self.mode.set(write.word);
                self.step(Step::Mode(write.word));
            }
            start::OFFSET => {
                self.step(Step::Start);
                self.calculate(None);
            }
            r#continue::OFFSET => {
                self.step(Step::Continue);
                self.calculate(Some(self.state.get()));
            }
            other => panic!("a store at {other:#x}"),
        }
    }

    fn read(&self, block: &mut BlockWords<'_>, read: &Read) {
        assert_eq!(self.gate.get(), Gate::On, "a read with no clock");
        let at = usize::try_from(read.offset.get()).unwrap();
        if at == busy::OFFSET {
            let busy = self.is_busy();
            if self.answer != Answer::Stuck {
                self.busy_left.set(self.busy_left.get().saturating_sub(1));
            }
            return block.set(read.offset, u32::from(busy));
        }
        if let Some(index) = element(at, h::OFFSET, 8) {
            assert!(!self.is_busy(), "the state of a calculation that runs");
            self.step(Step::Read(1));
            return block.set(read.offset, self.state.get()[index]);
        }
        match at {
            // The reset's values: the hash is SHA-1, nothing is enabled or held.
            mode::OFFSET | int_ena::OFFSET | free::OFFSET => block.set(read.offset, 0),
            other => panic!("a read at {other:#x}"),
        }
    }
}

type Log = JournalLog<Chip>;

/// What the chip feeds the accelerator with.
struct Wired<'a>(Reset<'a>);

/// The line that holds the accelerator in its reset.
struct Reset<'a>(&'a Log);

impl ResetLine<resets::Block> for Reset<'_> {
    fn assert(&self) {
        let chip = self.0.answers();
        chip.reset();
        chip.step(Step::Reset);
    }

    fn release(&self) {}
}

impl<'a> Supply for Wired<'a> {
    type Place = Hooked<'a, Log, Unit>;
    type Reset = Reset<'a>;
    type Clocked = ();
    type On<'s>
        = Fed<'s, 'a>
    where
        Self: 's;

    fn on(&mut self) -> Fed<'_, 'a> {
        let chip = self.0.0.answers();
        chip.gate.set(Gate::On);
        chip.step(Step::On);
        chip.reset();
        Fed(&self.0)
    }
}

/// The accelerator with its gate open.
struct Fed<'s, 'a>(&'s Reset<'a>);

impl<'a> Supplied for Fed<'_, 'a> {
    type Reset = Reset<'a>;
    type Clocked = ();

    fn reset_line(&self) -> &Reset<'a> {
        self.0
    }

    fn clocked(&self) -> &() {
        &()
    }
}

impl Drop for Fed<'_, '_> {
    fn drop(&mut self) {
        let chip = self.0.0.answers();
        chip.gate.set(Gate::Off);
        chip.step(Step::Off);
    }
}

/// The tests' instance of the block.
pub(crate) struct Unit;
impl oer_portable_machine_mmio::Instance for Unit {
    const BASE: usize = 0x1000;
    const BYTES: usize = SIZE;
}

/// `body` over an engine on a chip that answers `answer`.
fn over<T>(
    answer: Answer,
    body: impl for<'h, 'a> FnOnce(&Chip, &mut ShaBlocks<'h, Wired<'a>, Ticking>) -> T,
) -> T {
    let log = JournalLog::new(Chip::new(answer));
    let mut registers = ShutEngine::new(Words::new(Registers::hooked(&log)));
    let mut engine = ShaBlocks::new(&mut registers, Wired(Reset(&log)), Ticking::default());
    body(log.answers(), &mut engine)
}

/// A counter of one cycle a microsecond that advances one at every sample, so a settle on a
/// stuck block ends.
#[derive(Default)]
struct Ticking(Cell<u32>);
impl SettleCounter for Ticking {
    type Counter = Self;
    fn cycles(&self, limit: SettleLimit) -> oer_portable_values_counter::Ticks<Self> {
        oer_portable_values_counter::Ticks::new(limit.micros())
    }
    fn sample(&self) -> oer_portable_values_counter::Reading<Self> {
        let now = self.0.get() + 1;
        self.0.set(now);
        oer_portable_values_counter::Reading::new(now)
    }
}

fn assert_erased(chip: &Chip) {
    assert_eq!(chip.gate.get(), Gate::Off);
    assert_eq!((chip.block.get(), chip.state.get()), ([0; 16], [0; 8]));
}

#[test]
fn it_passes_the_conformance_cases_and_leaves_nothing() {
    for reads in [0, 1, 5] {
        over(Answer::Busy(reads), |chip, engine| {
            conformance::hashes(engine);
            assert_eq!(engine.last_stop(), None);
            assert_erased(chip);
        });
    }
}

/// A run sets the block up once, stores what it is told and no more, and its end is the reset
/// and the gate.
#[test]
fn a_run_stores_what_it_is_told_between_its_set_up_and_its_reset() {
    over(Answer::Busy(1), |chip, engine| {
        HashEngine::<Sha1>::with_run(engine, |run| {
            let mut state = [0; 5];
            run.write(&[1; 16]);
            run.compress(Origin::Initial, &mut state).unwrap();
            run.write(&[2; 5]);
            run.compress(Origin::Given(&[3; 5]), &mut state).unwrap();
            run.compress(Origin::InPlace, &mut state).unwrap();
        })
        .unwrap();
        assert_eq!(
            chip.steps.take(),
            [
                Step::On,
                Step::InterruptOff,
                Step::Hold,
                Step::Mode(0),
                Step::Block(16),
                Step::Start,
                Step::Read(5),
                Step::Block(5),
                Step::State(5),
                Step::Continue,
                Step::Read(5),
                Step::State(5),
                Step::Continue,
                Step::Read(5),
                Step::Reset,
                Step::Off,
            ]
        );
        assert_erased(chip);
    });
}

/// A run's first block is zeros whatever another owner left, and what is not written stays from
/// one block to the next.
#[test]
fn a_block_is_zeros_at_first_and_keeps_what_is_not_written() {
    over(Answer::Busy(0), |_, engine| {
        let mut hash = |firsts: &[&[u32; 2]]| {
            let mut state = [0; 8];
            HashEngine::<Sha256>::with_run(engine, |run| {
                for first in firsts {
                    run.write(first);
                    run.compress(Origin::Initial, &mut state).unwrap();
                }
            })
            .unwrap();
            state
        };
        let once = hash(&[&[5, 6]]);
        assert_eq!(hash(&[&[7, 8], &[5, 6]]), once);
        HashEngine::<Sha256>::with_run(engine, |run| {
            let mut whole = [0; 16];
            whole[..2].copy_from_slice(&[5, 6]);
            let mut state = [0; 8];
            run.write(&whole);
            run.compress(Origin::Initial, &mut state).unwrap();
            assert_eq!(state, once);
        })
        .unwrap();
    });
}

/// A block that does not end stops the run: its state is not touched, later blocks reach no
/// word, and the next run begins as the first did.
#[test]
fn a_block_that_does_not_end_stops_its_run_alone() {
    over(Answer::Stuck, |chip, engine| {
        for _ in 0..2 {
            chip.steps.take();
            HashEngine::<Sha1>::with_run(engine, |run| {
                let mut state = [9; 5];
                run.write(&[1; 16]);
                assert_eq!(
                    run.compress(Origin::Initial, &mut state),
                    Err(EngineStopped)
                );
                run.write(&[2; 5]);
                assert_eq!(
                    run.compress(Origin::InPlace, &mut state),
                    Err(EngineStopped)
                );
                assert_eq!(state, [9; 5]);
            })
            .unwrap();
            assert_eq!(engine.last_stop(), Some(ShaStop::Timeout));
            assert_eq!(
                chip.steps.take(),
                [
                    Step::On,
                    Step::InterruptOff,
                    Step::Hold,
                    Step::Mode(0),
                    Step::Block(16),
                    Step::Start,
                    Step::Reset,
                    Step::Off,
                ]
            );
            assert_erased(chip);
        }
    });
}
