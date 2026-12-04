#![no_std]
#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::disallowed_types,
        clippy::unreachable,
        clippy::arithmetic_side_effects,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]

//! Value-owned Typical AES as a synchronous AES-128 engine
//! ([`oer_portable_crypto::block::Aes128Engine`]). No DMA, AES ISR, allocation or
//! software fallback. Each block is written, started and waited for on the
//! `STATE` flag in place, within the named settle [`BLOCK_SETTLE`]
//! (`oer_portable_settle`); a block still working at its end is a typed
//! timeout.
//! SOURCE: TRM_S31_V01_AES §10.5.3 and ESP-IDF 4d80c1b2 aes_ll.h/aes_hal.c
//! for the sequence; neither states a block latency.

use oer_chips_esp32s31_hal::peripherals::aes::{
    AesState, AesStateField, BlockWords, KeyWords, Registers,
};
use oer_portable_crypto::{
    Aes128Key,
    block::{Aes128Engine, Block, BlockEngine, EngineStopped},
};
use oer_portable_settle::{Settle, SettleCounter, SettleLimit, settle};
use oer_portable_time::Duration;
use zeroize::Zeroize;

/// The named settle of one Typical block, from its start to `STATE`
/// reading idle.
///
/// SOURCE: the `esp32s31-aes-timing` probe (removed; last built at
/// 6ef20cfb2) on s31-c (leases #225 and #227,
/// 2026-11-02, 320.3 MHz CPU): the start to `STATE` reading idle, polled
/// back to back, took 270–279 cycles (0.87 µs) over 256 blocks. The settle
/// allows ten times that and stays under [`SettleLimit::MAX`].
pub const BLOCK_SETTLE: SettleLimit = match SettleLimit::new(Duration::from_micros(10)) {
    Some(limit) => limit,
    None => panic!("a block's settle lies within the longest a settle may wait"),
};

/// What the accelerator showed when it stopped an operation: the driver's
/// record, which its holder reads ([`AesBlocks::last_stop`]). The engine's
/// callers see only [`EngineStopped`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AesStop {
    /// A block was still working at the end of [`BLOCK_SETTLE`]; `STATE`
    /// last read `observation`.
    Timeout { observation: u32 },
    /// `STATE` read `observation`, outside the operation's domain.
    InvalidState { observation: u32 },
}

/// The accelerator as one owner's synchronous AES-128 engine, its settles
/// counted on `counter`. Nothing of a failure outlives the keyed run that met
/// it: the next `load` starts the block as the first did. What the last stop
/// observed stays in the engine for its holder.
pub struct AesBlocks<R: Registers, K: SettleCounter> {
    registers: R,
    counter: K,
    /// A key is in the accelerator: a keyed run is open, or one leaked
    /// without its drop, whose stop the next `load` or the engine's drop
    /// then performs.
    active: bool,
    /// What the last stop observed; absent until the engine first stops.
    last_stop: Option<AesStop>,
}

/// One keyed run: the direction the mode word holds, or the failure that
/// ended the run. The call that met the failure returned it; the copy only
/// answers the run's later calls, and ends with the run.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum KeyedRun {
    /// No block yet: the mode word is not written.
    Unset,
    /// The mode word holds this direction.
    Directed(Direction),
    /// A block failed; later blocks of this run answer the stop, touching
    /// nothing.
    Ended,
}

/// A block's direction, which the mode word selects.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Direction {
    Encrypt,
    Decrypt,
}

impl<R: Registers, K: SettleCounter> AesBlocks<R, K> {
    pub const fn new(registers: R, counter: K) -> Self {
        Self {
            registers,
            counter,
            active: false,
            last_stop: None,
        }
    }

    /// What the engine's last stop observed, if it ever stopped.
    pub const fn last_stop(&self) -> Option<AesStop> {
        self.last_stop
    }

    /// Record what a stop observed, and answer the stop.
    fn stop(&mut self, observed: AesStop) -> EngineStopped {
        self.last_stop = Some(observed);
        EngineStopped
    }

    /// Erase the key and the blocks and gate the clock.
    fn clear(&mut self) {
        if self.active {
            // SOURCE: aes_ll_reset_register and the AES register reset values.
            // No DMA ever reaches request storage. Reset restores the documented
            // output state; explicit writes erase all software key/input words.
            self.registers.assert_reset();
            self.registers.release_reset();
            self.registers.write_key(&KeyWords::default());
            self.registers.write_block(&BlockWords::default());
            self.registers.disable_clock();
            self.active = false;
        }
    }

    fn initialize(&mut self, key: &Aes128Key) -> Result<(), EngineStopped> {
        self.active = true;
        self.registers.enable_clock();
        self.registers.assert_reset();
        self.registers.release_reset();
        self.registers.release_parent_resets();
        self.registers.disable_interrupt();
        self.registers.disable_dma();
        self.registers.disable_pseudo_rounds();
        self.registers.hold();
        let observation = self.registers.state();
        if state(observation) != Some(AesState::Idle) {
            return Err(self.stop(AesStop::InvalidState {
                observation: observation.get(),
            }));
        }
        let mut block = to_words(key.as_bytes());
        let mut words = KeyWords::default();
        for (out, word) in words.iter_mut().zip(&block) {
            *out = *word;
        }
        block.zeroize();
        self.registers.write_key(&words);
        words.zeroize();
        Ok(())
    }
}

impl<R: Registers, K: SettleCounter> Drop for AesBlocks<R, K> {
    fn drop(&mut self) {
        self.clear();
    }
}

impl<R: Registers, K: SettleCounter> Aes128Engine for AesBlocks<R, K> {
    type Stop = EngineStopped;
    type Keyed<'a>
        = Keyed<'a, R, K>
    where
        Self: 'a;

    fn load(&mut self, key: &Aes128Key) -> Result<Keyed<'_, R, K>, EngineStopped> {
        if let Err(error) = self.initialize(key) {
            self.clear();
            return Err(error);
        }
        Ok(Keyed {
            engine: self,
            run: KeyedRun::Unset,
        })
    }
}

/// The engine with a key loaded, in the direction of its last block or
/// ended by a failed one. Dropping it is the stop: the block reset, the key
/// and block words erased, the clock gated.
pub struct Keyed<'a, R: Registers, K: SettleCounter> {
    engine: &'a mut AesBlocks<R, K>,
    run: KeyedRun,
}

impl<R: Registers, K: SettleCounter> Keyed<'_, R, K> {
    /// Select `direction` for the next block, writing the mode word only
    /// when it changes, or answer the run's failure.
    fn enter(&mut self, direction: Direction) -> Result<(), EngineStopped> {
        match self.run {
            KeyedRun::Ended => Err(EngineStopped),
            KeyedRun::Directed(current) if current == direction => Ok(()),
            KeyedRun::Unset | KeyedRun::Directed(_) => {
                match direction {
                    Direction::Encrypt => self.engine.registers.encrypt128(),
                    Direction::Decrypt => self.engine.registers.decrypt128(),
                }
                self.run = KeyedRun::Directed(direction);
                Ok(())
            }
        }
    }

    /// Run `block` in the selected direction; a failure ends the run and is
    /// returned by this call.
    fn block(&mut self, block: &mut Block) -> Result<(), EngineStopped> {
        let result = self.engine.run(block);
        if result.is_err() {
            self.run = KeyedRun::Ended;
        }
        result
    }
}

impl<R: Registers, K: SettleCounter> AesBlocks<R, K> {
    /// Write `block`, start it and wait for it on `STATE` within
    /// [`BLOCK_SETTLE`]; the output replaces `block`, or the block is erased
    /// and the failure returned.
    fn run(&mut self, block: &mut Block) -> Result<(), EngineStopped> {
        let engine = self;
        let mut words = to_words(block);
        engine.registers.write_block(&words);
        words.zeroize();
        engine.registers.start();
        let registers = &engine.registers;
        let mut observation = AesStateField::constant::<{ AesState::Work.bits() }>();
        let settled = settle(Settle::new(BLOCK_SETTLE, &engine.counter), || {
            observation = registers.state();
            (state(observation) != Some(AesState::Work)).then_some(())
        });
        let observed = match settled {
            Ok(()) if state(observation) == Some(AesState::Idle) => {
                let mut words = engine.registers.read_block();
                from_words(&words, block);
                words.zeroize();
                return Ok(());
            }
            Ok(()) => AesStop::InvalidState {
                observation: observation.get(),
            },
            Err(_unsettled) => AesStop::Timeout {
                observation: observation.get(),
            },
        };
        block.zeroize();
        Err(engine.stop(observed))
    }
}

impl<R: Registers, K: SettleCounter> BlockEngine for Keyed<'_, R, K> {
    type Stop = EngineStopped;

    fn encrypt(&mut self, block: &mut Block) -> Result<(), EngineStopped> {
        self.enter(Direction::Encrypt)?;
        self.block(block)
    }

    fn decrypt(&mut self, block: &mut Block) -> Result<(), EngineStopped> {
        self.enter(Direction::Decrypt)?;
        self.block(block)
    }
}

impl<R: Registers, K: SettleCounter> Drop for Keyed<'_, R, K> {
    fn drop(&mut self) {
        self.engine.clear();
    }
}

/// The name of an observed `STATE` code, if it has one.
const fn state(observation: AesStateField) -> Option<AesState> {
    AesState::from_bits(observation.get())
}

fn to_words(bytes: &[u8; 16]) -> BlockWords {
    let [a, b, c, d, e, f, g, h, i, j, k, l, m, n, o, p] = *bytes;
    [
        u32::from_le_bytes([a, b, c, d]),
        u32::from_le_bytes([e, f, g, h]),
        u32::from_le_bytes([i, j, k, l]),
        u32::from_le_bytes([m, n, o, p]),
    ]
}

fn from_words(words: &BlockWords, bytes: &mut Block) {
    for (out, byte) in bytes
        .iter_mut()
        .zip(words.iter().flat_map(|word| word.to_le_bytes()))
    {
        *out = byte;
    }
}

#[cfg(test)]
mod tests;
