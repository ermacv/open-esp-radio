//! The PSRAM's mapping and its witness: the last step of a chip's PSRAM
//! bring-up, which maps the PSRAM into its MMU window from its first page
//! and drops the window from the data cache.
//!
//! The bring-up itself (the PSRAM's supply and clock, its controller, its
//! mode registers and its density) is each chip's driver's (on the S31,
//! `oer-chips-esp32s31-drivers-psram`); it calls [`map`] last, and maps
//! its own failure into [`BootFailure`].
//!
//! [`map`] alone makes a [`MappedPsram`]: mapped, the window its owner's
//! type fixes ([`PsramMemory::WINDOW`]), the data cache invalidated over
//! it. A failure keeps the owner in [`PsramError`] and grants nothing.
//!
//! SOURCE: esp-hal 1f646c5 `esp-hal/src/psram/esp32s31.rs:136-187` (the
//! mapping after the density, then the cache's invalidation).

use oer_portable_clock::Clock;

use crate::{
    BootFailure,
    cache::{CacheGeometry, CacheSyncRegisters, invalidate_data},
    mmu::{self, MappedRange, MmuRegisters, MmuTarget, MmuWindow},
    wait::{BootDeadline, BootWait},
};

/// Why the PSRAM did not come up, as its density shows it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PsramFailure {
    /// MR2 holds a density code the boot does not know.
    UnsupportedDensity(u8),
    /// MR2's density differs from the board's PSRAM.
    DensityMismatch { found: u32 },
}

impl PsramFailure {
    /// The `reason=` word of the failure line.
    pub const fn reason(self) -> &'static str {
        match self {
            Self::UnsupportedDensity(_) => "psram-density-unknown",
            Self::DensityMismatch { .. } => "psram-density-mismatch",
        }
    }
}

/// The PSRAM MMU's owner, with the window its type fixes: a caller cannot
/// map the PSRAM at an address of its own.
pub trait PsramMemory: MmuRegisters {
    /// The PSRAM MMU's window.
    const WINDOW: MmuWindow;
}

/// A completed mapping together with its unique MMU owner. No register
/// borrow escapes while this affine witness exists.
#[derive(Debug, Eq, PartialEq)]
#[must_use = "consume the mapped owner to lend its region once"]
pub struct MappedPsram<R> {
    registers: R,
    mapped: MappedRange,
}

impl<R> MappedPsram<R> {
    /// Copyable observations grant no authority to lend memory.
    pub const fn mapped(&self) -> MappedRange {
        self.mapped
    }

    /// Consume the witness and return its exact owner and mapping. This
    /// destroys the witness; after a remap its owner must map again before
    /// another loan.
    pub fn into_parts(self) -> (R, MappedRange) {
        (self.registers, self.mapped)
    }
}

/// A failed mapping retains the MMU owner and grants no loan.
#[derive(Debug, Eq, PartialEq)]
pub struct PsramError<R> {
    registers: R,
    failure: BootFailure,
}

impl<R> PsramError<R> {
    pub const fn failure(&self) -> BootFailure {
        self.failure
    }

    /// Recover the same owner for diagnosis or an explicitly chosen retry.
    pub fn into_parts(self) -> (R, BootFailure) {
        (self.registers, self.failure)
    }
}

/// Map `size` bytes of PSRAM into the owner's window from its first page,
/// then invalidate the window's data cache lines through `sync`, the
/// cache's waits each one use of `wait` under `deadline`.
///
/// # Errors
///
/// The MMU refused the range or did not read back, or the cache's
/// invalidation did not end: the owner, kept, with the failure.
pub fn map<R, S, C>(
    mut registers: R,
    size: u32,
    sync: &mut S,
    cache: CacheGeometry<S::Map>,
    wait: BootWait,
    deadline: &BootDeadline<'_, C>,
) -> Result<MappedPsram<R>, PsramError<R>>
where
    R: PsramMemory,
    S: CacheSyncRegisters,
    C: Clock + ?Sized,
{
    match map_and_invalidate(&mut registers, size, sync, cache, wait, deadline) {
        Ok(mapped) => Ok(MappedPsram { registers, mapped }),
        Err(failure) => Err(PsramError { registers, failure }),
    }
}

fn map_and_invalidate<R, S, C>(
    registers: &mut R,
    size: u32,
    sync: &mut S,
    cache: CacheGeometry<S::Map>,
    wait: BootWait,
    deadline: &BootDeadline<'_, C>,
) -> Result<MappedRange, BootFailure>
where
    R: PsramMemory,
    S: CacheSyncRegisters,
    C: Clock + ?Sized,
{
    let window = R::WINDOW;
    let mapped = mmu::map(
        registers,
        window,
        MmuTarget::Psram,
        window.virtual_base,
        0,
        size,
    )?;
    invalidate_data(
        sync,
        cache,
        mapped.virtual_start,
        mapped.len,
        wait,
        deadline,
    )?;
    Ok(mapped)
}
