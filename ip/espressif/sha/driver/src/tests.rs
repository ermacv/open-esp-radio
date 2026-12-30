//! The engine over a journal of the block's words, the block answered by a model whose
//! compressions are RustCrypto's: what a run answers, what it leaves, and what stops it.

use super::*;
use core::cell::{Cell, RefCell};
use oer_ip_espressif_sha_block::registers::{
    Engine as Words, SIZE, busy, r#continue, free, h, int_ena, m, mode, resets, start,
};
use oer_portable_crypto_modes::conformance;
use oer_portable_machine_mmio::{Block as Registers, hook::Hooked};
use oer_portable_machine_model::{
    Answers, BlockWords, JournalLog, Read, RunInstant, Write, host_idle::HostIdle, offset,
};
use oer_portable_time_values::Duration;
use oer_portable_values_address_space::Offset;
use std::vec::Vec;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Gate {
    Off,
    On,
}

/// The longest that a block took on a board, rounded up: SHA-1 from the crystal, at the highest level of the
/// clock's protection; and from the 240 MHz reference at the lowest.
///
/// SOURCE(esp32s31): HW726_S31_SHA_20261228 (7.4 and 0.8 us; the first read behind each start saw it busy).
const LONGEST: HostIdle = HostIdle::AfterEachCommand(Duration::from_micros(8));
const USUAL: HostIdle = HostIdle::AfterEachCommand(Duration::from_micros(1));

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

/// The accelerator in a chip. Its block, its state and its mode are the block's words, which the journal
/// holds.
struct Chip {
    gate: Cell<Gate>,
    /// How a calculation ends.
    ends: HostIdle,
    /// When the last one started; none before one and behind a reset.
    started: Cell<Option<RunInstant>>,
    steps: RefCell<Vec<Step>>,
}

impl Chip {
    fn new(ends: HostIdle) -> Self {
        Self {
            gate: Cell::new(Gate::Off),
            ends,
            started: Cell::new(None),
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

    /// The reset, over the words of `block`: each goes to what the facts say, both memories to zeros
    /// (`HW726_S31_SHA_20261228`), and a calculation ends.
    fn reset(&self, block: &mut BlockWords<'_>) {
        assert_eq!(self.gate.get(), Gate::On, "a reset with no clock");
        self.started.set(None);
        for at in (0..SIZE).step_by(4) {
            let at = Offset::of_usize(at).expect("inside the block");
            block.set(at, oer_ip_espressif_testing_words::SHA.at_reset(at));
        }
    }

    fn is_busy(&self, now: RunInstant) -> bool {
        !self.ends.idle(now, self.started.get())
    }

    /// A block starts at `now`: its state lies in the words of `block` from here on, and nobody may read it
    /// before its end. The words are octets, the first the least significant: read apart from the driver.
    fn calculate(&self, block: &mut BlockWords<'_>, now: RunInstant, from: From) {
        assert!(!self.is_busy(now), "a start while it calculates");
        self.started.set(Some(now));
        let from = match from {
            From::Initial => None,
            From::State => Some(core::array::from_fn(|index| {
                block.word(place(h::OFFSET, index))
            })),
        };
        let mode = block.word(offset!(mode::OFFSET));
        let octets: Vec<u8> = (0..16)
            .flat_map(|index| block.word(place(m::OFFSET, index)).to_le_bytes())
            .collect();
        let octets: [u8; 64] = octets.try_into().unwrap();
        let from = from.map(|words: [u32; 8]| words.map(u32::swap_bytes));
        let mut state = [0; 8];
        match mode {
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
                sha1::compress(&mut words, &[octets.into()]);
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
                sha2::compress256(&mut state, &[octets.into()]);
            }
            other => panic!("the hash {other}"),
        }
        for (index, word) in state.into_iter().enumerate() {
            block.set(place(h::OFFSET, index), word.swap_bytes());
        }
    }
}

/// What a block goes on from.
#[derive(Clone, Copy)]
enum From {
    /// The hash's own state.
    Initial,
    /// The one in the state's words.
    State,
}

/// The word of an array from `offset` at `index`.
fn place(offset: usize, index: usize) -> Offset {
    Offset::of_usize(offset + 4 * index).expect("inside the block")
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

    fn written(&self, block: &mut BlockWords<'_>, write: &Write) {
        assert_eq!(self.gate.get(), Gate::On, "a store with no clock");
        let at = usize::try_from(write.offset.get()).unwrap();
        if element(at, m::OFFSET, 16).is_some() {
            return self.step(Step::Block(1));
        }
        if element(at, h::OFFSET, 8).is_some() {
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
            mode::OFFSET => self.step(Step::Mode(write.word)),
            start::OFFSET => {
                self.step(Step::Start);
                self.calculate(block, write.now, From::Initial);
            }
            r#continue::OFFSET => {
                self.step(Step::Continue);
                self.calculate(block, write.now, From::State);
            }
            other => panic!("a store at {other:#x}"),
        }
    }

    fn read(&self, block: &mut BlockWords<'_>, read: &Read) {
        assert_eq!(self.gate.get(), Gate::On, "a read with no clock");
        let at = usize::try_from(read.offset.get()).unwrap();
        if at == busy::OFFSET {
            return block.set(read.offset, u32::from(self.is_busy(read.now)));
        }
        if element(at, h::OFFSET, 8).is_some() {
            assert!(
                !self.is_busy(read.now),
                "the state of a calculation that runs"
            );
            return self.step(Step::Read(1));
        }
        assert!(
            [mode::OFFSET, int_ena::OFFSET, free::OFFSET].contains(&at),
            "a read at {at:#x}"
        );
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
        self.0.lend(Unit, |block| chip.reset(block));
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
        self.0.0.lend(Unit, |block| chip.reset(block));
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

/// `body` over an engine on a chip whose calculations end as `ends` says, whose words hold ones before it:
/// what another owner left, so that a run that took it shows. The engine's settles are counted on the
/// journal's clock, a microsecond a sample.
fn over<T>(
    ends: HostIdle,
    body: impl for<'h, 'a> FnOnce(&'a Log, &mut ShaBlocks<'h, Wired<'a>, &'a Log>) -> T,
) -> T {
    let log = JournalLog::new(Chip::new(ends));
    log.fill(u32::MAX);
    let mut registers = ShutEngine::new(Words::new(Registers::hooked(&log)));
    let mut engine = ShaBlocks::new(&mut registers, Wired(Reset(&log)), &log);
    body(&log, &mut engine)
}

fn assert_erased(log: &Log) {
    assert_eq!(log.answers().gate.get(), Gate::Off);
    for (offset, count) in [(m::OFFSET, 16), (h::OFFSET, 8)] {
        for index in 0..count {
            let at = place(offset, index);
            let word = log.lend(Unit, |block| block.word(at));
            assert_eq!(word, 0, "{at:?}");
        }
    }
}

#[test]
fn it_passes_the_conformance_cases_and_leaves_nothing() {
    for ends in [USUAL, LONGEST] {
        over(ends, |log, engine| {
            conformance::hashes(engine);
            assert_eq!(engine.last_stop(), None);
            assert_erased(log);
        });
    }
}

/// A run sets the block up once, stores what it is told and no more, and its end is the reset
/// and the gate.
#[test]
fn a_run_stores_what_it_is_told_between_its_set_up_and_its_reset() {
    over(USUAL, |log, engine| {
        let chip = log.answers();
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
        assert_erased(log);
    });
}

/// A run's first block is zeros whatever another owner left, and what is not written stays from
/// one block to the next.
#[test]
fn a_block_is_zeros_at_first_and_keeps_what_is_not_written() {
    over(USUAL, |_, engine| {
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
    over(HostIdle::NeverAfterCommand, |log, engine| {
        let chip = log.answers();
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
            assert_erased(log);
        }
    });
}
