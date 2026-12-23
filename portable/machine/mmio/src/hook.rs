//! A placement whose loads and stores go to a hook its user supplies: a
//! test's record of register accesses over host memory stands behind it.
//!
//! A [`Hook`] names its memories by a value of its own and answers each
//! load and store of one; [`Block::hooked`] places a register block over a
//! memory of a hook. `mmio` keeps the placement sealed, so a register access
//! still reaches only this crate's placements; what is recorded, how a read
//! is answered and how two runs are compared is the hook's.

#![forbid(unsafe_code)]

use core::marker::PhantomData;

use crate::{Block, HostTooSmall, Placement, Registers, sealed};

/// Where a hooked placement's loads and stores go: memories and what its
/// user records of them. Every block over a hook reaches it by `&`, so a
/// hook keeps what changes in cells.
pub trait Hook {
    /// One memory of the hook, as its user names it.
    type Memory: Copy;
    /// The bytes `memory` holds.
    fn bytes(&self, memory: Self::Memory) -> usize;
    /// A word's load at byte `offset` of `memory`.
    fn load(&self, memory: Self::Memory, offset: usize) -> u32;
    /// A word's store at byte `offset` of `memory`.
    fn store(&self, memory: Self::Memory, offset: usize, value: u32);
    /// A byte register's load at byte `offset` of `memory`, zero-extended.
    fn load_byte(&self, memory: Self::Memory, offset: usize) -> u32;
    /// A byte register's store at byte `offset` of `memory`: the low byte
    /// of `value`.
    fn store_byte(&self, memory: Self::Memory, offset: usize, value: u32);
    /// A fence among the accesses, of no memory.
    fn fence(&self, fence: crate::Fence);
}

/// A register block's placement over one memory of a hook.
pub struct Hooked<'a, H: Hook> {
    hook: &'a H,
    memory: H::Memory,
    _local: PhantomData<*const ()>,
}

impl<'a, H: Hook> sealed::Sealed for Hooked<'a, H> {
    type Reading = HookedReading<'a, H>;

    fn load(&self, offset: usize) -> u32 {
        self.hook.load(self.memory, offset)
    }

    fn store(&self, offset: usize, value: u32) {
        self.hook.store(self.memory, offset, value);
    }

    fn load_byte(&self, offset: usize) -> u32 {
        self.hook.load_byte(self.memory, offset)
    }

    fn store_byte(&self, offset: usize, value: u32) {
        self.hook.store_byte(self.memory, offset, value);
    }

    fn order(&self, fence: crate::Fence) {
        self.hook.fence(fence);
    }

    fn duplicate(&self) -> Self {
        Self {
            hook: self.hook,
            memory: self.memory,
            _local: PhantomData,
        }
    }

    fn reading(self) -> HookedReading<'a, H> {
        HookedReading {
            hook: self.hook,
            memory: self.memory,
            _local: PhantomData,
        }
    }
}

impl<H: Hook> Placement for Hooked<'_, H> {}

/// The handle on a hook's memory a [`crate::Reader`] and a
/// [`crate::Copies`] keep.
pub struct HookedReading<'a, H: Hook> {
    hook: &'a H,
    memory: H::Memory,
    _local: PhantomData<*const ()>,
}

impl<H: Hook> Clone for HookedReading<'_, H> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<H: Hook> Copy for HookedReading<'_, H> {}

impl<H: Hook> sealed::Reading for HookedReading<'_, H> {
    fn load(&self, offset: usize) -> u32 {
        self.hook.load(self.memory, offset)
    }

    fn store(&self, offset: usize, value: u32) {
        self.hook.store(self.memory, offset, value);
    }

    fn load_byte(&self, offset: usize) -> u32 {
        self.hook.load_byte(self.memory, offset)
    }

    fn order(&self, fence: crate::Fence) {
        self.hook.fence(fence);
    }
}

impl<'a, H: Hook, R: Registers> Block<Hooked<'a, H>, R> {
    /// A block over `memory` of `hook`, which holds every word `R` lists.
    /// Other blocks may stand over the same memory.
    pub fn hooked(hook: &'a H, memory: H::Memory) -> Result<Self, HostTooSmall> {
        let required = const {
            if !(crate::ascending(R::WORDS)) {
                panic!("a block lists word-aligned words, strictly ascending");
            };
            if !(crate::bytes_apart(R::BYTES, R::WORDS)) {
                panic!("a block's bytes ascend and lie in no word it lists");
            };
            if !(crate::shared_bytes_apart::<R>()) {
                panic!("a block's observed shared bytes ascend and are none of its words or bytes");
            };
            if !(crate::observed_words_apart::<R>()) {
                panic!(
                    "a block's observed words ascend and are none of its words or its bytes' words"
                );
            };
            match crate::block_end::<R>() {
                Some(end) => end,
                None => panic!("a block's words lie inside the address space"),
            }
        };
        let available = hook.bytes(memory);
        if available < required {
            return Err(HostTooSmall {
                required,
                available,
            });
        }
        Ok(Self {
            place: Hooked {
                hook,
                memory,
                _local: PhantomData,
            },
            registers: PhantomData,
            sharing: PhantomData,
        })
    }
}

#[cfg(test)]
mod tests;
