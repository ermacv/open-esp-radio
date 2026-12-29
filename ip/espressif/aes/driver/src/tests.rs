//! The engine over a journal of the block's words, the block answered by a model whose cipher is
//! RustCrypto's: what a run answers, what it leaves, and what stops it.

use super::*;
use aes::cipher::{BlockDecrypt, BlockEncrypt, KeyInit, generic_array::GenericArray};
use core::cell::{Cell, RefCell};
use oer_ip_espressif_aes_block::registers::{
    Engine as Words, SIZE, dma_enable, free, int_ena, key, mode, pseudo, resets,
    state as state_word, text_in, text_out, trigger,
};
use oer_portable_crypto_modes::{
    conformance::{self, RFC3394_4_1_CIPHERTEXT, RFC3394_4_1_KEK, RFC3394_4_1_KEY_DATA},
    rfc3394::{KeyUnwrapError, unwrap},
};
use oer_portable_machine_mmio::{Block as Registers, hook::Hooked};
use oer_portable_machine_model::{Answers, BlockWords as DeviceWords, JournalLog, Read, Write};
use std::vec::Vec;

/// The `STATE` codes the model answers, by their generated names.
const IDLE: U32<2> = State::Idle.bits();
const WORK: U32<2> = State::Work.bits();

/// The model's clock gate.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Gate {
    Off,
    On,
}

/// What `STATE` answers after a start.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Answer {
    /// `WORK` for `busy_reads` reads, then `IDLE`.
    Normal,
    /// `WORK` for ever.
    Stuck,
    /// This code.
    Code(U32<2>),
}

/// What reached the accelerator, words of one operation as one step.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Step {
    On,
    Reset,
    Off,
    InterruptOff,
    DmaOff,
    PseudoOff,
    Hold,
    State,
    Key,
    Input,
    Mode(mode::Mode),
    Start,
    Output,
}

/// The accelerator in a chip.
struct Chip {
    gate: Cell<Gate>,
    key: Cell<KeyWords>,
    input: Cell<BlockWords>,
    output: Cell<BlockWords>,
    mode: Cell<mode::Mode>,
    started: Cell<bool>,
    starts: Cell<usize>,
    reads: Cell<usize>,
    /// `STATE` reads after a start that still answer `WORK`.
    busy_reads: usize,
    busy_left: Cell<usize>,
    answer: Cell<Answer>,
    /// What `STATE` answers before any start.
    before_start: Cell<U32<2>>,
    steps: RefCell<Vec<Step>>,
}

impl Chip {
    fn new(answer: Answer, busy_reads: usize) -> Self {
        Self {
            gate: Cell::new(Gate::Off),
            // What no reset leaves: the erasure shows.
            key: Cell::new([!0; 8]),
            input: Cell::new([!0; 4]),
            output: Cell::new([!0; 4]),
            mode: Cell::new(mode::Mode::Decrypt128),
            started: Cell::new(false),
            starts: Cell::new(0),
            reads: Cell::new(0),
            busy_reads,
            busy_left: Cell::new(0),
            answer: Cell::new(answer),
            before_start: Cell::new(IDLE),
            steps: RefCell::new(Vec::new()),
        }
    }

    /// One more step, unless the last one goes on.
    fn step(&self, step: Step) {
        let mut steps = self.steps.borrow_mut();
        if steps.last() != Some(&step) || step == Step::State {
            steps.push(step);
        }
    }

    fn take_steps(&self) -> Vec<Step> {
        self.steps.take()
    }

    /// The reset: it erases the output, which no store can, and ends a calculation. The key and
    /// the input stay, so that whoever leaves them there shows.
    fn reset(&self) {
        assert_eq!(self.gate.get(), Gate::On, "a reset with no clock");
        self.output.set([0; 4]);
        self.started.set(false);
    }

    fn calculate(&self) {
        self.starts.set(self.starts.get() + 1);
        self.started.set(true);
        self.busy_left.set(self.busy_reads);
        // The model reads the vendor's little-endian word interface independently of the
        // driver's packing helpers.
        let octets = |words: &[u32]| -> Vec<u8> {
            words.iter().flat_map(|word| word.to_le_bytes()).collect()
        };
        let cipher = aes::Aes128::new(GenericArray::from_slice(&octets(&self.key.get()[..4])));
        let mut block = GenericArray::clone_from_slice(&octets(&self.input.get()));
        match self.mode.get() {
            mode::Mode::Encrypt128 => cipher.encrypt_block(&mut block),
            mode::Mode::Decrypt128 => cipher.decrypt_block(&mut block),
            other => panic!("{other:?}"),
        }
        self.output.set(core::array::from_fn(|index| {
            u32::from_le_bytes(block[index * 4..index * 4 + 4].try_into().unwrap())
        }));
    }

    fn status(&self) -> U32<2> {
        self.step(Step::State);
        self.reads.set(self.reads.get() + 1);
        if !self.started.get() {
            return self.before_start.get();
        }
        match self.answer.get() {
            Answer::Code(code) => code,
            Answer::Stuck => WORK,
            Answer::Normal => match self.busy_left.get().checked_sub(1) {
                Some(left) => {
                    self.busy_left.set(left);
                    WORK
                }
                None => IDLE,
            },
        }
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
        Some(&oer_ip_espressif_testing_words::AES)
    }

    fn written(&self, _: &mut DeviceWords<'_>, write: &Write) {
        assert_eq!(self.gate.get(), Gate::On, "a store with no clock");
        let at = usize::try_from(write.offset.get()).unwrap();
        if let Some(index) = element(at, key::OFFSET, key::COUNT) {
            let mut words = self.key.get();
            words[index] = write.word;
            self.key.set(words);
            return self.step(Step::Key);
        }
        if let Some(index) = element(at, text_in::OFFSET, text_in::COUNT) {
            let mut words = self.input.get();
            words[index] = write.word;
            self.input.set(words);
            return self.step(Step::Input);
        }
        match at {
            int_ena::OFFSET => {
                assert_eq!(write.word & int_ena::INT_ENA_MASK, 0);
                self.step(Step::InterruptOff);
            }
            dma_enable::OFFSET => {
                assert_eq!(write.word & dma_enable::DMA_ENABLE_MASK, 0);
                self.step(Step::DmaOff);
            }
            pseudo::OFFSET => {
                assert_eq!(write.word & pseudo::PSEUDO_EN_MASK, 0);
                self.step(Step::PseudoOff);
            }
            free::OFFSET => {
                assert_eq!(write.word & free::FREE_MASK, 0);
                self.step(Step::Hold);
            }
            mode::OFFSET => {
                assert_eq!(write.word & mode::USE_HARDWARE_KEY_MASK, 0);
                let code = U32::new(write.word & mode::MODE_MASK).unwrap();
                let mode = mode::Mode::from_bits(code).expect("a mode with a name");
                self.mode.set(mode);
                self.step(Step::Mode(mode));
            }
            trigger::OFFSET => {
                self.step(Step::Start);
                self.calculate();
            }
            other => panic!("a store at {other:#x}"),
        }
    }

    fn read(&self, block: &mut DeviceWords<'_>, read: &Read) {
        assert_eq!(self.gate.get(), Gate::On, "a read with no clock");
        let at = usize::try_from(read.offset.get()).unwrap();
        if at == state_word::OFFSET {
            block.set(read.offset, self.status().get());
        }
        if let Some(index) = element(at, text_out::OFFSET, text_out::COUNT) {
            self.step(Step::Output);
            block.set(read.offset, self.output.get()[index]);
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

/// `body` over an engine on `chip`.
fn over<T>(
    chip: Chip,
    body: impl for<'h, 'a> FnOnce(&Chip, &mut AesBlocks<'h, Wired<'a>, Ticking>) -> T,
) -> T {
    let log = JournalLog::new(chip);
    let mut registers = ShutEngine::new(Words::new(Registers::hooked(&log)));
    let mut engine = AesBlocks::new(&mut registers, Wired(Reset(&log)), Ticking::default());
    body(log.answers(), &mut engine)
}

/// A counter of one cycle a microsecond that advances one at every sample,
/// so a settle on a stuck port ends.
#[derive(Default)]
struct Ticking(core::cell::Cell<u32>);
impl SettleCounter for Ticking {
    type Counter = Self;
    fn cycles(&self, limit: SettleLimit) -> oer_portable_values_counter::Ticks<Self::Counter> {
        oer_portable_values_counter::Ticks::new(limit.micros())
    }
    fn sample(&self) -> oer_portable_values_counter::Reading<Self::Counter> {
        let now = self.0.get() + 1;
        self.0.set(now);
        oer_portable_values_counter::Reading::new(now)
    }
}

/// The RFC 3394 §4.1 unwrap, in place in its own buffer: whether it
/// answered the key data, or its refusal, and the buffer after it.
fn unwrapped<E: Aes128Engine>(engine: &mut E) -> (Result<bool, KeyUnwrapError<E::Stop>>, [u8; 24]) {
    let mut buffer = RFC3394_4_1_CIPHERTEXT;
    let outcome = unwrap(engine, &Aes128Key::copy_from(&RFC3394_4_1_KEK), &mut buffer)
        .map(|plaintext| *plaintext == RFC3394_4_1_KEY_DATA);
    (outcome, buffer)
}
fn assert_erased(chip: &Chip) {
    assert_eq!(chip.gate.get(), Gate::Off);
    assert_eq!(chip.key.get(), [0; 8]);
    assert_eq!(chip.input.get(), [0; 4]);
    assert_eq!(chip.output.get(), [0; 4]);
}

/// The stop: the block reset, the key and block words erased, the clock gated.
const STOP: [Step; 4] = [Step::Reset, Step::Key, Step::Input, Step::Off];

const PLAIN: Block = *b"0123456789abcdef";

fn kek() -> Aes128Key {
    Aes128Key::copy_from(&RFC3394_4_1_KEK)
}

fn encrypted(plain: Block) -> Block {
    let mut block = GenericArray::from(plain);
    aes::Aes128::new(GenericArray::from_slice(&RFC3394_4_1_KEK)).encrypt_block(&mut block);
    block.into()
}

#[test]
fn the_engine_passes_the_shared_rfc3394_conformance() {
    over(Chip::new(Answer::Normal, 2), |chip, engine| {
        conformance::key_unwrap_rfc3394(engine);
        conformance::key_unwrap_rfc3394(engine);
        assert_eq!(chip.starts.get(), 72);
        assert_erased(chip);
    });
}

#[test]
fn a_block_waits_on_its_state_flag_and_the_key_is_erased_after_the_run() {
    over(Chip::new(Answer::Normal, 3), |chip, engine| {
        assert_eq!(unwrapped(engine).0, Ok(true));
        assert_eq!(chip.starts.get(), 12);
        // The setup's read, then each block's three busy reads and its idle one.
        assert_eq!(chip.reads.get(), 1 + 12 * 4);
        assert_erased(chip);
    });
}

#[test]
fn encryption_and_decryption_select_their_mode_and_agree_with_the_cipher() {
    over(Chip::new(Answer::Normal, 0), |chip, engine| {
        engine
            .with_key(&kek(), |keyed| {
                let mut block = PLAIN;
                keyed.encrypt(&mut block).unwrap();
                assert_eq!(block, encrypted(PLAIN));
                keyed.decrypt(&mut block).unwrap();
                assert_eq!(block, PLAIN);
            })
            .unwrap();
        assert_erased(chip);
    });
}

/// A block that times out or ends in another state returns its typed error
/// and erases the block; it ends its run, whose later blocks answer the same
/// error and touch nothing; the run's end is the whole stop; and the next key
/// starts the accelerator again, failing again while the block does and
/// running a block once it answers idle.
#[test]
fn a_failed_block_ends_its_run_and_the_next_key_starts_again() {
    for (answer, observed) in [
        (
            Answer::Stuck,
            AesStop::Timeout {
                observation: WORK.get(),
            },
        ),
        (
            Answer::Code(U32::constant::<3>()),
            AesStop::InvalidState { observation: 3 },
        ),
    ] {
        over(Chip::new(answer, 0), |chip, engine| {
            engine
                .with_key(&kek(), |keyed| {
                    let mut block = PLAIN;
                    assert_eq!(keyed.decrypt(&mut block), Err(EngineStopped));
                    assert_eq!(block, [0; 16], "the failed block is erased");
                    if answer == Answer::Stuck {
                        // One microsecond per counter sample: the setup's read, then one
                        // attempt per microsecond of the settle and the last one after
                        // its end.
                        assert_eq!(
                            chip.reads.get() as u64,
                            1 + BLOCK_SETTLE.limit().as_micros(),
                            "the wait ends at its settle"
                        );
                    }
                    chip.take_steps();
                    let mut later = PLAIN;
                    assert_eq!(keyed.decrypt(&mut later), Err(EngineStopped));
                    assert_eq!(keyed.encrypt(&mut later), Err(EngineStopped));
                    assert_eq!(later, PLAIN, "a later block is not touched");
                    assert_eq!(chip.take_steps(), [], "nor is the hardware");
                })
                .expect("an idle accelerator");
            assert_eq!(
                engine.last_stop(),
                Some(observed),
                "the driver keeps what the stop observed"
            );
            assert_eq!(chip.take_steps(), STOP);
            assert_erased(chip);

            // The block still fails: the next key starts, and the block fails
            // again with its own error.
            let failed = engine.with_key(&kek(), |keyed| {
                assert_eq!(chip.take_steps()[0], Step::On);
                keyed.decrypt(&mut { PLAIN })
            });
            assert_eq!(failed, Ok(Err(EngineStopped)));

            // It answers idle: the next key runs a block.
            chip.answer.set(Answer::Normal);
            let mut block = PLAIN;
            assert_eq!(
                engine.with_key(&kek(), |keyed| keyed.encrypt(&mut block)),
                Ok(Ok(()))
            );
            assert_eq!(block, encrypted(PLAIN));
            assert_erased(chip);

            // Through the unwrap: every failed request gives its typed error.
            chip.answer.set(answer);
            for _ in 0..2 {
                let (outcome, buffer) = unwrapped(engine);
                assert_eq!(outcome, Err(KeyUnwrapError::Engine(EngineStopped)));
                assert_eq!(buffer, [0; 24], "a stopped unwrap clears its buffer");
                assert_erased(chip);
            }
        });
    }
}

/// `STATE` not idle at a start refuses the key with its observation, runs nothing and
/// leaves the block stopped; the next key starts again.
#[test]
fn a_not_idle_accelerator_refuses_the_key_and_the_next_one_starts_again() {
    over(Chip::new(Answer::Normal, 0), |chip, engine| {
        chip.before_start.set(WORK);
        let refused = engine.with_key(&kek(), |_| panic!("no key, no run"));
        assert_eq!(refused, Err::<(), _>(EngineStopped));
        assert_eq!(
            engine.last_stop(),
            Some(AesStop::InvalidState {
                observation: WORK.get()
            })
        );
        let steps = chip.take_steps();
        let (start, stop) = steps.split_at(steps.len() - STOP.len());
        assert_eq!(stop, STOP, "the start is stopped");
        assert!(
            !start.contains(&Step::Key),
            "no key reaches the accelerator before the stop"
        );
        assert_eq!(chip.starts.get(), 0);
        assert_erased(chip);

        chip.before_start.set(IDLE);
        assert_eq!(
            engine.with_key(&kek(), |keyed| keyed.encrypt(&mut { PLAIN })),
            Ok(Ok(()))
        );
        assert_eq!(chip.starts.get(), 1);
        assert_erased(chip);
    });
}

/// A key clocks and resets the accelerator before its configuration
/// and checks `STATE` before it goes in; the end erases, then gates.
#[test]
fn a_key_goes_in_and_out_in_the_vendor_order() {
    over(Chip::new(Answer::Normal, 0), |chip, engine| {
        let inside = engine.with_key(&kek(), |_| chip.take_steps());
        assert_eq!(
            inside.unwrap(),
            [
                Step::On,
                Step::InterruptOff,
                Step::DmaOff,
                Step::PseudoOff,
                Step::Hold,
                Step::State,
                Step::Key,
            ]
        );
        assert_eq!(chip.take_steps(), STOP);
    });
}

/// A run writes the mode word once a direction: blocks in one direction
/// write it once, and each change of direction writes it once more.
#[test]
fn the_mode_word_is_written_once_a_direction() {
    over(Chip::new(Answer::Normal, 0), |chip, engine| {
        engine
            .with_key(&kek(), |keyed| {
                let mut block = PLAIN;
                for _ in 0..3 {
                    keyed.encrypt(&mut block).expect("the block runs");
                }
                for _ in 0..2 {
                    keyed.decrypt(&mut block).expect("the block runs");
                }
                keyed.encrypt(&mut block).expect("the block runs");
            })
            .unwrap();
        let modes: Vec<Step> = chip
            .take_steps()
            .into_iter()
            .filter(|step| matches!(step, Step::Mode(_)))
            .collect();
        assert_eq!(
            modes,
            [
                Step::Mode(mode::Mode::Encrypt128),
                Step::Mode(mode::Mode::Decrypt128),
                Step::Mode(mode::Mode::Encrypt128),
            ]
        );
        assert_eq!(chip.starts.get(), 6);
    });
}
