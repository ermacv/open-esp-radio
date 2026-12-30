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
use oer_portable_machine_model::{
    Answers, BlockWords as DeviceWords, JournalLog, Read, RunInstant, Write, host_idle::HostIdle,
    offset,
};
use oer_portable_time_values::Duration;
use oer_portable_values_address_space::Offset;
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
    /// `WORK` until the block ends, as this says of a command, then `IDLE`.
    Ends(HostIdle),
    /// This code.
    Code(U32<2>),
}

/// A block that never ends.
const STUCK: Answer = Answer::Ends(HostIdle::NeverAfterCommand);

/// The longest that a block took on a board, rounded up: from the crystal, at the highest level of the
/// clock's protection. From the 240 MHz reference it is under a microsecond, which is [`QUICK`].
///
/// SOURCE(esp32s31): HW734_S31_CRYPTO_LEVELS_20261227 (3.1 us, and 0.4 to 0.7).
const LONGEST: Answer = Answer::Ends(HostIdle::AfterEachCommand(Duration::from_micros(4)));
const QUICK: Answer = Answer::Ends(HostIdle::AtFirstRead);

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

/// The accelerator in a chip. Its operands, its mode and its output are the block's words, which the journal
/// holds.
struct Chip {
    gate: Cell<Gate>,
    /// When the last block started; none before one and behind a reset.
    started: Cell<Option<RunInstant>>,
    starts: Cell<usize>,
    reads: Cell<usize>,
    answer: Cell<Answer>,
    /// What `STATE` answers before any start.
    before_start: Cell<U32<2>>,
    steps: RefCell<Vec<Step>>,
}

impl Chip {
    fn new(answer: Answer) -> Self {
        Self {
            gate: Cell::new(Gate::Off),
            started: Cell::new(None),
            starts: Cell::new(0),
            reads: Cell::new(0),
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

    /// The reset, over the words of `block`: each goes to what the facts say but the key's and the input's.
    /// Whether it erases those no record says, so they stay, and whoever leaves them there shows. A
    /// calculation ends.
    fn reset(&self, block: &mut DeviceWords<'_>) {
        assert_eq!(self.gate.get(), Gate::On, "a reset with no clock");
        self.started.set(None);
        for at in (0..SIZE).step_by(4) {
            let kept = element(at, key::OFFSET, key::COUNT)
                .or(element(at, text_in::OFFSET, text_in::COUNT))
                .is_some();
            if !kept {
                let at = Offset::of_usize(at).expect("inside the block");
                block.set(at, oer_ip_espressif_testing_words::AES.at_reset(at));
            }
        }
    }

    /// A block starts at `now`: its output lies in the words of `block` from here on, and nobody may read
    /// it before its end.
    fn calculate(&self, block: &mut DeviceWords<'_>, now: RunInstant) {
        self.starts.set(self.starts.get() + 1);
        self.started.set(Some(now));
        // The model reads the vendor's little-endian word interface independently of the
        // driver's packing helpers.
        let words = |offset: usize, count: usize| -> Vec<u8> {
            (0..count)
                .flat_map(|index| block.word(place(offset, index)).to_le_bytes())
                .collect()
        };
        let cipher = aes::Aes128::new(GenericArray::from_slice(&words(key::OFFSET, 4)));
        let mut text = GenericArray::clone_from_slice(&words(text_in::OFFSET, text_in::COUNT));
        match mode_of(block.word(offset!(mode::OFFSET))) {
            mode::Mode::Encrypt128 => cipher.encrypt_block(&mut text),
            mode::Mode::Decrypt128 => cipher.decrypt_block(&mut text),
            other => panic!("{other:?}"),
        }
        for (index, word) in text.chunks_exact(4).enumerate() {
            let word = u32::from_le_bytes(word.try_into().expect("four octets"));
            block.set(place(text_out::OFFSET, index), word);
        }
    }

    fn status(&self, now: RunInstant) -> U32<2> {
        self.step(Step::State);
        self.reads.set(self.reads.get() + 1);
        match (self.started.get(), self.answer.get()) {
            (None, _) => self.before_start.get(),
            (Some(_), Answer::Code(code)) => code,
            (at, Answer::Ends(ends)) if ends.idle(now, at) => IDLE,
            (Some(_), Answer::Ends(_)) => WORK,
        }
    }
}

/// The word of an array from `offset` at `index`.
fn place(offset: usize, index: usize) -> Offset {
    Offset::of_usize(offset + 4 * index).expect("inside the block")
}

/// The mode that `word` names.
fn mode_of(word: u32) -> mode::Mode {
    assert_eq!(word & mode::USE_HARDWARE_KEY_MASK, 0);
    let code = U32::new(word & mode::MODE_MASK).expect("the field's width");
    mode::Mode::from_bits(code).expect("a mode with a name")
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

    fn written(&self, block: &mut DeviceWords<'_>, write: &Write) {
        assert_eq!(self.gate.get(), Gate::On, "a store with no clock");
        let at = usize::try_from(write.offset.get()).unwrap();
        if element(at, key::OFFSET, key::COUNT).is_some() {
            return self.step(Step::Key);
        }
        if element(at, text_in::OFFSET, text_in::COUNT).is_some() {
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
            mode::OFFSET => self.step(Step::Mode(mode_of(write.word))),
            trigger::OFFSET => {
                self.step(Step::Start);
                self.calculate(block, write.now);
            }
            other => panic!("a store at {other:#x}"),
        }
    }

    fn read(&self, block: &mut DeviceWords<'_>, read: &Read) {
        assert_eq!(self.gate.get(), Gate::On, "a read with no clock");
        let at = usize::try_from(read.offset.get()).unwrap();
        if at == state_word::OFFSET {
            block.set(read.offset, self.status(read.now).get());
        }
        if element(at, text_out::OFFSET, text_out::COUNT).is_some() {
            let Answer::Ends(ends) = self.answer.get() else {
                panic!("the output of a block that did not end");
            };
            assert!(
                ends.idle(read.now, self.started.get()),
                "the output of a block that runs"
            );
            self.step(Step::Output);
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

/// `body` over an engine on `chip`, whose words hold ones before it: what no reset leaves, so that the
/// erasure shows. The engine's settles are counted on the journal's clock, a microsecond a sample.
fn over<T>(
    chip: Chip,
    body: impl for<'h, 'a> FnOnce(&'a Log, &mut AesBlocks<'h, Wired<'a>, &'a Log>) -> T,
) -> T {
    let log = JournalLog::new(chip);
    log.fill(u32::MAX);
    let mut registers = ShutEngine::new(Words::new(Registers::hooked(&log)));
    let mut engine = AesBlocks::new(&mut registers, Wired(Reset(&log)), &log);
    body(&log, &mut engine)
}

/// The RFC 3394 §4.1 unwrap, in place in its own buffer: whether it
/// answered the key data, or its refusal, and the buffer after it.
fn unwrapped<E: Aes128Engine>(engine: &mut E) -> (Result<bool, KeyUnwrapError<E::Stop>>, [u8; 24]) {
    let mut buffer = RFC3394_4_1_CIPHERTEXT;
    let outcome = unwrap(engine, &Aes128Key::copy_from(&RFC3394_4_1_KEK), &mut buffer)
        .map(|plaintext| *plaintext == RFC3394_4_1_KEY_DATA);
    (outcome, buffer)
}
fn assert_erased(log: &Log) {
    assert_eq!(log.answers().gate.get(), Gate::Off);
    for (offset, count) in [
        (key::OFFSET, key::COUNT),
        (text_in::OFFSET, text_in::COUNT),
        (text_out::OFFSET, text_out::COUNT),
    ] {
        for index in 0..count {
            let at = place(offset, index);
            let word = log.lend(Unit, |block| block.word(at));
            assert_eq!(word, 0, "{at:?}");
        }
    }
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
    over(Chip::new(LONGEST), |log, engine| {
        let chip = log.answers();
        conformance::key_unwrap_rfc3394(engine);
        conformance::key_unwrap_rfc3394(engine);
        assert_eq!(chip.starts.get(), 72);
        assert_erased(log);
    });
}

#[test]
fn a_block_waits_on_its_state_flag_and_the_key_is_erased_after_the_run() {
    over(Chip::new(LONGEST), |log, engine| {
        let chip = log.answers();
        assert_eq!(unwrapped(engine).0, Ok(true));
        assert_eq!(chip.starts.get(), 12);
        // The setup's read, then each block's two looks that find it working, a microsecond apart, and
        // the one that finds it idle.
        assert_eq!(chip.reads.get(), 1 + 12 * 3);
        assert_erased(log);
    });
}

#[test]
fn encryption_and_decryption_select_their_mode_and_agree_with_the_cipher() {
    over(Chip::new(QUICK), |log, engine| {
        engine
            .with_key(&kek(), |keyed| {
                let mut block = PLAIN;
                keyed.encrypt(&mut block).unwrap();
                assert_eq!(block, encrypted(PLAIN));
                keyed.decrypt(&mut block).unwrap();
                assert_eq!(block, PLAIN);
            })
            .unwrap();
        assert_erased(log);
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
            STUCK,
            AesStop::Timeout {
                observation: WORK.get(),
            },
        ),
        (
            Answer::Code(U32::constant::<3>()),
            AesStop::InvalidState { observation: 3 },
        ),
    ] {
        over(Chip::new(answer), |log, engine| {
            let chip = log.answers();
            engine
                .with_key(&kek(), |keyed| {
                    let mut block = PLAIN;
                    assert_eq!(keyed.decrypt(&mut block), Err(EngineStopped));
                    assert_eq!(block, [0; 16], "the failed block is erased");
                    if answer == STUCK {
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
            assert_erased(log);

            // The block still fails: the next key starts, and the block fails
            // again with its own error.
            let failed = engine.with_key(&kek(), |keyed| {
                assert_eq!(chip.take_steps()[0], Step::On);
                keyed.decrypt(&mut { PLAIN })
            });
            assert_eq!(failed, Ok(Err(EngineStopped)));

            // It answers idle: the next key runs a block.
            chip.answer.set(QUICK);
            let mut block = PLAIN;
            assert_eq!(
                engine.with_key(&kek(), |keyed| keyed.encrypt(&mut block)),
                Ok(Ok(()))
            );
            assert_eq!(block, encrypted(PLAIN));
            assert_erased(log);

            // Through the unwrap: every failed request gives its typed error.
            chip.answer.set(answer);
            for _ in 0..2 {
                let (outcome, buffer) = unwrapped(engine);
                assert_eq!(outcome, Err(KeyUnwrapError::Engine(EngineStopped)));
                assert_eq!(buffer, [0; 24], "a stopped unwrap clears its buffer");
                assert_erased(log);
            }
        });
    }
}

/// `STATE` not idle at a start refuses the key with its observation, runs nothing and
/// leaves the block stopped; the next key starts again.
#[test]
fn a_not_idle_accelerator_refuses_the_key_and_the_next_one_starts_again() {
    over(Chip::new(QUICK), |log, engine| {
        let chip = log.answers();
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
        assert_erased(log);

        chip.before_start.set(IDLE);
        assert_eq!(
            engine.with_key(&kek(), |keyed| keyed.encrypt(&mut { PLAIN })),
            Ok(Ok(()))
        );
        assert_eq!(chip.starts.get(), 1);
        assert_erased(log);
    });
}

/// A key clocks and resets the accelerator before its configuration
/// and checks `STATE` before it goes in; the end erases, then gates.
#[test]
fn a_key_goes_in_and_out_in_the_vendor_order() {
    over(Chip::new(QUICK), |log, engine| {
        let chip = log.answers();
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
    over(Chip::new(QUICK), |log, engine| {
        let chip = log.answers();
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
