#![no_std]
#![forbid(unsafe_code)]

//! Espressif's AES accelerator in its Typical mode as a synchronous AES-128 engine
//! ([`oer_portable_crypto_contracts_engine::block::Aes128Engine`]). No DMA, AES ISR, allocation or
//! software fallback. Each block is written, started and waited for on the
//! `STATE` flag in place, within the named settle [`BLOCK_SETTLE`]
//! (`oer_portable_time_contracts_settle`); a block still working at its end is a typed
//! timeout. What the accelerator is switched on and off by is its chip's, given as one
//! [`Supply`]: the driver names no chip.
//! SOURCE(esp32s31): TRM_S31_V01_AES §10.5.3 and ESP-IDF 4d80c1b2 aes_ll.h/aes_hal.c
//! for the sequence; neither states a block latency.

#[cfg(test)]
extern crate std;

use oer_ip_espressif_aes_block::{
    Accelerator, BlockWords, KeyWords, ShutEngine, State, Supplied, Supply,
};
use oer_portable_crypto_contracts_engine::{
    Aes128Key,
    block::{Aes128Engine, Block, BlockEngine, EngineStopped},
};
use oer_portable_machine_mmio::{On, Placement, ResetLine};
use oer_portable_time_contracts_settle::{Settle, SettleCounter, SettleLimit, settle};
use oer_portable_values_bounded::bits::U32;
use zeroize::Zeroize;

/// The named settle of one Typical block, from its start to `STATE`
/// reading idle.
///
/// SOURCE(esp32s31): the `esp32s31-aes-timing` probe (removed; last built at
/// 6ef20cfb2) on s31-c (leases #225 and #227,
/// 2026-11-02, 320.3 MHz CPU): the start to `STATE` reading idle, polled
/// back to back, took 270–279 cycles (0.87 µs) over 256 blocks. The settle
/// allows ten times that and stays under [`SettleLimit::MAX`]. At the highest protection level of
/// the crypto blocks' clock a block took up to 3.1 µs from the crystal
/// (HW734_S31_CRYPTO_LEVELS_20261227).
pub const BLOCK_SETTLE: SettleLimit = SettleLimit::constant::<10>();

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
/// counted on `counter`. Between two keys it is off: its gate is closed and it holds none.
/// Nothing of a failure outlives the keyed run that met it: the next key starts the block as the
/// first did. What the last stop observed stays in the engine for its holder.
pub struct AesBlocks<'h, S: Supply, K: SettleCounter> {
    parts: Parts<'h, S::Place, K>,
    supply: S,
}

/// What a key is given beside its supply, which it switches on.
struct Parts<'h, P: Placement, K> {
    registers: &'h mut ShutEngine<P>,
    counter: K,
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

impl<'h, S: Supply, K: SettleCounter> AesBlocks<'h, S, K> {
    /// The engine over the accelerator's registers and what its chip gives. Nothing is written.
    pub const fn new(registers: &'h mut ShutEngine<S::Place>, supply: S, counter: K) -> Self {
        Self {
            parts: Parts {
                registers,
                counter,
                last_stop: None,
            },
            supply,
        }
    }

    /// What the engine's last stop observed, if it ever stopped.
    pub const fn last_stop(&self) -> Option<AesStop> {
        self.parts.last_stop
    }
}

impl<'h, S: Supply, K: SettleCounter> Aes128Engine for AesBlocks<'h, S, K> {
    type Stop = EngineStopped;
    type Keyed<'a>
        = Keyed<'a, 'h, S, K>
    where
        Self: 'a;

    fn with_key<'a, T>(
        &'a mut self,
        key: &Aes128Key,
        body: impl FnOnce(&mut Keyed<'a, 'h, S, K>) -> T,
    ) -> Result<T, EngineStopped> {
        // The accelerator is reset at each key, though its owner alone has
        // it: the reset erases the output words, which no store can (they are
        // read-only, TRM_S31_V01_AES), and it is the way out of a block that
        // did not end.
        //
        // From here on every way out is the stop: a key that is refused, the body's end.
        let mut keyed = Keyed {
            on: self.supply.on(),
            parts: &mut self.parts,
            run: KeyedRun::Unset,
        };
        keyed.initialize(key)?;
        Ok(body(&mut keyed))
    }
}

/// The engine with its key, in the direction of its last block or
/// ended by a failed one. Its end, which only [`AesBlocks`] reaches, is the stop: the block
/// reset, the key and block words erased, the clock gated.
pub struct Keyed<'a, 'h, S: Supply + 'a, K: SettleCounter> {
    parts: &'a mut Parts<'h, S::Place, K>,
    run: KeyedRun,
    /// The gate, which closes behind the stop's writes.
    on: S::On<'a>,
}

impl<S: Supply, K: SettleCounter> Keyed<'_, '_, S, K> {
    /// The accelerator, whose gate is open as long as the key stands.
    fn accelerator(&mut self) -> Accelerator<On<'_, S::Place>> {
        Accelerator::new(self.parts.registers.opened(self.on.clocked()))
    }

    /// Record what a stop observed, and answer the stop.
    fn stop(&mut self, observed: AesStop) -> EngineStopped {
        self.parts.last_stop = Some(observed);
        EngineStopped
    }

    fn initialize(&mut self, key: &Aes128Key) -> Result<(), EngineStopped> {
        let mut accelerator = self.accelerator();
        accelerator.disable_interrupt();
        accelerator.disable_dma();
        accelerator.disable_pseudo_rounds();
        accelerator.hold();
        let observation = accelerator.state();
        if state(observation) != Some(State::Idle) {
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
        accelerator.write_key(&words);
        words.zeroize();
        Ok(())
    }

    /// Select `direction` for the next block, writing the mode word only
    /// when it changes, or answer the run's failure.
    fn enter(&mut self, direction: Direction) -> Result<(), EngineStopped> {
        match self.run {
            KeyedRun::Ended => Err(EngineStopped),
            KeyedRun::Directed(current) if current == direction => Ok(()),
            KeyedRun::Unset | KeyedRun::Directed(_) => {
                match direction {
                    Direction::Encrypt => self.accelerator().encrypt128(),
                    Direction::Decrypt => self.accelerator().decrypt128(),
                }
                self.run = KeyedRun::Directed(direction);
                Ok(())
            }
        }
    }

    /// Run `block` in the selected direction; a failure ends the run and is
    /// returned by this call.
    fn block(&mut self, block: &mut Block) -> Result<(), EngineStopped> {
        let result = self.run(block);
        if result.is_err() {
            self.run = KeyedRun::Ended;
        }
        result
    }

    /// Write `block`, start it and wait for it on `STATE` within
    /// [`BLOCK_SETTLE`]; the output replaces `block`, or the block is erased
    /// and the failure returned.
    fn run(&mut self, block: &mut Block) -> Result<(), EngineStopped> {
        let mut words = to_words(block);
        let mut accelerator = Accelerator::new(self.parts.registers.opened(self.on.clocked()));
        accelerator.write_block(&words);
        words.zeroize();
        accelerator.start();
        let mut observation = State::Work.bits();
        let settled = settle(Settle::new(BLOCK_SETTLE, &self.parts.counter), || {
            observation = accelerator.state();
            (state(observation) != Some(State::Work)).then_some(())
        });
        let observed = match settled {
            Ok(()) if state(observation) == Some(State::Idle) => {
                let mut words = accelerator.read_block();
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
        Err(self.stop(observed))
    }
}

impl<S: Supply, K: SettleCounter> BlockEngine for Keyed<'_, '_, S, K> {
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

impl<S: Supply, K: SettleCounter> Drop for Keyed<'_, '_, S, K> {
    /// Erase the key and the blocks. The gate closes behind it, with its guard.
    fn drop(&mut self) {
        // SOURCE(esp32s31): aes_ll_reset_register and the AES register reset values.
        // No DMA ever reaches request storage. Reset restores the documented
        // output state; explicit writes erase all software key/input words.
        let line = self.on.reset_line();
        line.assert();
        line.release();
        let mut accelerator = self.accelerator();
        accelerator.write_key(&KeyWords::default());
        accelerator.write_block(&BlockWords::default());
    }
}

/// The name of an observed `STATE` code, if it has one.
const fn state(observation: U32<2>) -> Option<State> {
    State::from_bits(observation)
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
