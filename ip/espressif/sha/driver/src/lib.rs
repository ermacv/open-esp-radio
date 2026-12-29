#![no_std]
#![forbid(unsafe_code)]

//! Espressif's SHA accelerator in its Typical mode as an engine of SHA-1 and SHA-256
//! ([`oer_portable_crypto_contracts_engine::hash::HashEngine`]). No DMA, SHA ISR, allocation or
//! software fallback. Each block is started and waited for on the `BUSY` flag in place, within
//! the named settle [`BLOCK_SETTLE`] (`oer_portable_time_contracts_settle`); a block still
//! calculated at its end is a typed timeout. What the accelerator is switched on and off by
//! is its chip's, given as one [`Supply`]: the driver names no chip.
//! SOURCE(esp32s31): `TRM_S31_V02_SHA`, the Typical mode, for the sequence.

#[cfg(test)]
extern crate std;

use core::marker::PhantomData;

use oer_ip_espressif_sha_block::{Accelerator, ShutEngine, State, Supplied, Supply};
use oer_portable_crypto_contracts_engine::{
    block::EngineStopped,
    hash::{Hash, HashEngine, HashRun, Origin, Sha1, Sha256, within_a_block},
};
use oer_portable_machine_mmio::{On, Placement, ResetLine};
use oer_portable_time_contracts_settle::{Settle, SettleCounter, SettleLimit, settle};

/// The named settle of one block, from its start to `BUSY` reading idle.
///
/// SOURCE(esp32s31): `HW726_S31_SHA_20261228`: 0.8 us at the longest from the 240 MHz reference
/// at the clock's lowest protection level, and 7.4 us from the crystal at its highest. The settle
/// is the longest there is ([`SettleLimit::MAX`]).
pub const BLOCK_SETTLE: SettleLimit = SettleLimit::constant::<20>();

/// What the accelerator showed when it stopped a run: the driver's record, which its holder
/// reads ([`ShaBlocks::last_stop`]). The engine's callers see only [`EngineStopped`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ShaStop {
    /// A block was still calculated at the end of [`BLOCK_SETTLE`].
    Timeout,
}

/// The accelerator as one owner's engine, its settles counted on `counter`. Between two runs it
/// is off: its gate is closed and its memories are zeros. Nothing of a failure outlives the run that
/// met it: the next run starts the block as the first did. What the last stop observed
/// stays in the engine for its holder.
pub struct ShaBlocks<'h, S: Supply, K: SettleCounter> {
    parts: Parts<'h, S::Place, K>,
    supply: S,
}

/// What a run is given beside its supply, which it switches on.
struct Parts<'h, P: Placement, K> {
    registers: &'h mut ShutEngine<P>,
    counter: K,
    /// What the last stop observed; absent until the engine first stops.
    last_stop: Option<ShaStop>,
}

impl<'h, S: Supply, K: SettleCounter> ShaBlocks<'h, S, K> {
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
    pub const fn last_stop(&self) -> Option<ShaStop> {
        self.parts.last_stop
    }

    /// Lend it for a run by `H`: on from its reset, whose zeros are the run's first block.
    fn run<H: Select>(&mut self) -> Run<'_, 'h, S, K, H> {
        let mut run = Run {
            on: self.supply.on(),
            parts: &mut self.parts,
            stage: Stage::Hashing,
            hash: PhantomData,
        };
        let mut accelerator = run.accelerator();
        accelerator.disable_interrupt();
        accelerator.hold();
        H::select(&mut accelerator);
        run
    }
}

/// A hash that the accelerator has.
trait Select: Hash {
    fn select<P: Placement>(accelerator: &mut Accelerator<P>);
}

impl Select for Sha1 {
    fn select<P: Placement>(accelerator: &mut Accelerator<P>) {
        accelerator.sha1();
    }
}

impl Select for Sha256 {
    fn select<P: Placement>(accelerator: &mut Accelerator<P>) {
        accelerator.sha256();
    }
}

/// How far a run is. The block that met a stop returned it; the copy only answers the run's
/// later blocks, and ends with the run.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Stage {
    Hashing,
    /// A block did not end; the run touches nothing any more.
    Ended,
}

/// The engine, lent for a run by `H`. Its end is the block's reset, which leaves zeros in both of
/// its memories, and its gate closed.
pub struct Run<'a, 'h, S: Supply + 'a, K: SettleCounter, H> {
    parts: &'a mut Parts<'h, S::Place, K>,
    stage: Stage,
    hash: PhantomData<H>,
    /// The gate, which closes behind the end's reset.
    on: S::On<'a>,
}

impl<S: Supply, K: SettleCounter, H> Run<'_, '_, S, K, H> {
    /// The accelerator, whose gate is open as long as the run is.
    fn accelerator(&mut self) -> Accelerator<On<'_, S::Place>> {
        Accelerator::new(self.parts.registers.opened(self.on.clocked()))
    }

    fn write_first<const N: usize>(&mut self, first: &[u32; N]) {
        const { within_a_block::<N>() }
        match self.stage {
            Stage::Hashing => self.accelerator().write_block(first),
            Stage::Ended => {}
        }
    }

    fn block<const W: usize>(
        &mut self,
        origin: Origin<'_, [u32; W]>,
        state: &mut [u32; W],
    ) -> Result<(), EngineStopped> {
        match self.stage {
            Stage::Hashing => {}
            Stage::Ended => return Err(EngineStopped),
        }
        let mut accelerator = Accelerator::new(self.parts.registers.opened(self.on.clocked()));
        match origin {
            Origin::Initial => accelerator.start(),
            Origin::Given(from) => {
                accelerator.write_state(from);
                accelerator.resume();
            }
            Origin::InPlace => {
                accelerator.write_state(state);
                accelerator.resume();
            }
        }
        let settled = settle(Settle::new(BLOCK_SETTLE, &self.parts.counter), || {
            matches!(accelerator.state(), State::Idle).then_some(())
        });
        match settled {
            Ok(()) => {
                accelerator.read_state(state);
                Ok(())
            }
            Err(_unsettled) => {
                self.parts.last_stop = Some(ShaStop::Timeout);
                self.stage = Stage::Ended;
                Err(EngineStopped)
            }
        }
    }
}

impl<S: Supply, K: SettleCounter, H> Drop for Run<'_, '_, S, K, H> {
    fn drop(&mut self) {
        // The reset erases both memories (`HW726_S31_SHA_20261228`), and is the way out of a block
        // that did not end.
        let line = self.on.reset_line();
        line.assert();
        line.release();
    }
}

impl<S: Supply, K: SettleCounter> HashRun<Sha1> for Run<'_, '_, S, K, Sha1> {
    type Stop = EngineStopped;

    fn write<const N: usize>(&mut self, first: &[u32; N]) {
        self.write_first(first);
    }

    fn compress(
        &mut self,
        origin: Origin<'_, [u32; 5]>,
        state: &mut [u32; 5],
    ) -> Result<(), EngineStopped> {
        self.block(origin, state)
    }
}

impl<S: Supply, K: SettleCounter> HashRun<Sha256> for Run<'_, '_, S, K, Sha256> {
    type Stop = EngineStopped;

    fn write<const N: usize>(&mut self, first: &[u32; N]) {
        self.write_first(first);
    }

    fn compress(
        &mut self,
        origin: Origin<'_, [u32; 8]>,
        state: &mut [u32; 8],
    ) -> Result<(), EngineStopped> {
        self.block(origin, state)
    }
}

impl<'h, S: Supply, K: SettleCounter> HashEngine<Sha1> for ShaBlocks<'h, S, K> {
    type Stop = EngineStopped;
    type Run<'a>
        = Run<'a, 'h, S, K, Sha1>
    where
        Self: 'a;

    fn with_run<'a, T>(
        &'a mut self,
        body: impl FnOnce(&mut Self::Run<'a>) -> T,
    ) -> Result<T, EngineStopped> {
        Ok(body(&mut self.run()))
    }
}

impl<'h, S: Supply, K: SettleCounter> HashEngine<Sha256> for ShaBlocks<'h, S, K> {
    type Stop = EngineStopped;
    type Run<'a>
        = Run<'a, 'h, S, K, Sha256>
    where
        Self: 'a;

    fn with_run<'a, T>(
        &'a mut self,
        body: impl FnOnce(&mut Self::Run<'a>) -> T,
    ) -> Result<T, EngineStopped> {
        Ok(body(&mut self.run()))
    }
}

#[cfg(test)]
mod tests;
