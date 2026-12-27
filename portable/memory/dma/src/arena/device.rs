//! A buffer as the hardware has it, for a model of the hardware in a test.
//!
//! The product says by types who holds a buffer, and says it of the CPU alone. A model is the second
//! party, so in tests a place keeps beside its bytes who has each buffer ([`Holders`]), and a
//! [`Device`] asks before it touches one. So a buffer that is taken back from hardware which still
//! writes there is seen.

use core::{
    hint::spin_loop,
    sync::atomic::{AtomicU32, Ordering},
};

use oer_portable_values_bounded::Index;

use super::{Arena, ArenaPlace, Brand, MAX_BUFFERS, buffer_offset};
use crate::dma_address::DmaWindowAddress;

/// The CPU has the buffer: a claim leaves it so.
const HELD: u32 = 0;
/// The hardware has it.
const LENT: u32 = 1;
/// The hardware has it, and a [`Device`] is at its bytes.
const IN_USE: u32 = 2;
/// The hardware has it, and the CPU reads it where it lies: this, and one more a reader.
const READ: u32 = 3;

/// Who has each buffer of a place. [`Arena::lend`], [`Arena::reclaim`] and [`Arena::inspect`] change
/// it, and a [`Device`] for as long as it is at a buffer's bytes; nothing else does.
#[derive(bytemuck::Zeroable)]
#[repr(transparent)]
pub(super) struct Holders([AtomicU32; MAX_BUFFERS]);

impl Holders {
    fn of(&self, index: u16) -> &AtomicU32 {
        // A buffer's index is below its brand's count, and that at most the table's.
        Index::residue(usize::from(index)).entry(&self.0)
    }

    /// The CPU lends the buffer.
    pub(super) fn lend(&self, index: u16) {
        // ORDERING: Release: a device that finds the buffer lent sees what its holder wrote there.
        self.of(index).store(LENT, Ordering::Release);
    }

    /// The CPU has the buffer back, behind the end of a device's access.
    pub(super) fn reclaim(&self, index: u16) {
        self.change(index, |now| (now != IN_USE).then_some(HELD));
    }

    /// The CPU reads the buffer where it lies, from here to [`Self::read`].
    pub(super) fn reads(&self, index: u16) {
        self.change(index, |now| match now {
            IN_USE => None,
            LENT => Some(READ),
            // Held, against the word of whoever made the proof; or one reader more.
            HELD => Some(HELD),
            readers => Some(readers.wrapping_add(1)),
        });
    }

    /// One reader has done.
    pub(super) fn read(&self, index: u16) {
        self.change(index, |now| match now {
            HELD | LENT | IN_USE => Some(now),
            READ => Some(LENT),
            readers => Some(readers.wrapping_sub(1)),
        });
    }

    /// The buffer's word goes to what `next` says of it, once it says something: a device's access,
    /// which is one copy, is waited for.
    fn change(&self, index: u16, next: impl Fn(u32) -> Option<u32>) {
        // ORDERING: AcqRel and Acquire: what a device wrote before it let the buffer go is seen, and
        // a device that comes later sees that the CPU has done.
        while self
            .of(index)
            .try_update(Ordering::AcqRel, Ordering::Acquire, &next)
            .is_err()
        {
            spin_loop();
        }
    }

    /// `access` made while the buffer is a device's, if it is lent and nobody reads it.
    fn lent<R>(&self, index: u16, access: impl FnOnce() -> R) -> Result<R, Refused> {
        let word = self.of(index);
        loop {
            // ORDERING: Acquire: what the CPU wrote before it lent the buffer is seen. A refusal
            // reads nothing by it.
            match word.compare_exchange(LENT, IN_USE, Ordering::Acquire, Ordering::Relaxed) {
                Ok(_) => break,
                Err(IN_USE) => spin_loop(),
                Err(_) => return Err(Refused::NotLent),
            }
        }
        let done = access();
        // ORDERING: Release: whoever has the buffer next sees what was written.
        word.store(LENT, Ordering::Release);
        Ok(done)
    }
}

/// Why the hardware's access was not made.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Refused {
    /// The bytes do not lie in one buffer of the place.
    Outside,
    /// The CPU has the buffer, or reads it where it lies.
    NotLent,
}

/// The hardware's way to the buffers that are lent to it, by the addresses that it was given
/// ([`Arena::device`]).
pub struct Device<B: Brand, const BYTES: usize>(Arena<B, BYTES>);

impl<B: Brand, const BYTES: usize> Clone for Device<B, BYTES> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<B: Brand, const BYTES: usize> Copy for Device<B, BYTES> {}

impl<B: Brand, const BYTES: usize> Device<B, BYTES> {
    pub(super) const fn of(arena: Arena<B, BYTES>) -> Self {
        Self(arena)
    }

    /// The hardware writes `bytes` from `at` on.
    ///
    /// # Errors
    ///
    /// [`Refused`]; nothing is written.
    pub fn write(&self, at: DmaWindowAddress<B::Window>, bytes: &[u8]) -> Result<(), Refused> {
        self.copy(at, Way::Write(bytes))
    }

    /// The hardware reads what lies from `at` on into `bytes`.
    ///
    /// # Errors
    ///
    /// [`Refused`]; `bytes` stays as it is.
    pub fn read(&self, at: DmaWindowAddress<B::Window>, bytes: &mut [u8]) -> Result<(), Refused> {
        self.copy(at, Way::Read(bytes))
    }

    fn copy(&self, at: DmaWindowAddress<B::Window>, way: Way<'_>) -> Result<(), Refused> {
        let place: &'static ArenaPlace<B, BYTES> = self.0.place;
        let octets = match &way {
            Way::Write(bytes) => bytes.len(),
            Way::Read(bytes) => bytes.len(),
        };
        let first = self.0.at.address().get();
        let inside = at.get().checked_sub(first).ok_or(Refused::Outside)?;
        let (buffer, within) = (inside / B::SIZE as u32, inside as usize % B::SIZE);
        if buffer as usize >= B::COUNT || octets > B::SIZE - within {
            return Err(Refused::Outside);
        }
        let buffer = buffer as u16;
        let start = buffer_offset::<B>(buffer) as usize + within;
        let there = place.bytes.get().cast::<u8>().wrapping_add(start);
        place.holders.lent(buffer, || {
            let (from, to) = match way {
                Way::Write(bytes) => (bytes.as_ptr(), there),
                Way::Read(bytes) => (there.cast_const(), bytes.as_mut_ptr()),
            };
            #[expect(
                unsafe_code,
                reason = "a lent buffer's bytes, as the hardware has them"
            )]
            // SAFETY: the `octets` bytes at `there` lie in the buffer `buffer < COUNT`, in the
            // place (`claim`'s geometry), which is `'static`. The buffer is lent, by its word: a
            // lent buffer has no `Handle`, so no slice of the CPU's; nobody reads it where it lies,
            // which `inspect` says in the same word. Until this returns the word is `IN_USE`, and
            // `reclaim`, `inspect` and another device wait for its end. The other bytes are a
            // slice of the caller's, of the same length, which is no slice of a lent buffer.
            unsafe {
                core::ptr::copy_nonoverlapping(from, to, octets);
            }
        })
    }
}

/// Which way a copy goes.
enum Way<'b> {
    /// Into the buffer.
    Write(&'b [u8]),
    /// Out of it.
    Read(&'b mut [u8]),
}
