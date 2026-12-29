//! A placement whose loads and stores go to a hook its user supplies: a
//! test's record of register accesses over host memory stands behind it.
//!
//! A hooked place names its instance in its type, as a device's does, so a
//! block cannot stand over another instance's memory by a mistake of its test.
//! A [`Hook`] has one memory an instance, which it names by a value of its own,
//! and answers each load and store of one; [`Block::hooked`] places a register
//! block over the instance's. `mmio` keeps the placement sealed, so a register access
//! still reaches only this crate's placements; what is recorded, how a read
//! is answered and how two runs are compared is the hook's.

#![forbid(unsafe_code)]

use core::marker::PhantomData;

use crate::{Block, Instance, Placement, Registers, sealed};

/// Where a hooked placement's loads and stores go: memories and what its
/// user records of them. Every block over a hook reaches it by `&`, so a
/// hook keeps what changes in cells.
pub trait Hook {
    /// One memory of the hook, as its user names it.
    type Memory: Copy;
    /// The one memory of the instance `I`, of [`Instance::BYTES`] bytes: the same at each call.
    fn memory<I: Instance>(&self) -> Self::Memory;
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

/// A register block's placement over a hook's memory of the instance `I`.
pub struct Hooked<'a, H: Hook, I: Instance> {
    hook: &'a H,
    memory: H::Memory,
    _local: PhantomData<*const ()>,
    _instance: PhantomData<fn() -> I>,
}

impl<'a, H: Hook, I: Instance> sealed::Sealed for Hooked<'a, H, I> {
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
            _instance: PhantomData,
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

impl<H: Hook, I: Instance> Placement for Hooked<'_, H, I> {}

/// The places over one hook: each instance over the hook's memory of it.
pub struct HookedPlaces<'a, H: Hook>(PhantomData<&'a H>);

impl<'a, H: Hook> crate::Places for HookedPlaces<'a, H> {
    type At<I: Instance> = Hooked<'a, H, I>;
}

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

impl<'a, H: Hook, I: Instance, R: Registers> Block<Hooked<'a, H, I>, R> {
    /// [`Block::hooked`] over `_instance`, said as a value where nothing else says it.
    pub fn hooked_at(hook: &'a H, _instance: I) -> Self {
        Self::hooked(hook)
    }

    /// A block over the memory that `hook` has of the instance `I`.
    /// Other blocks may stand over the same memory. One that lists a word outside the instance's window does not
    /// build.
    pub fn hooked(hook: &'a H) -> Self {
        const {
            if !(crate::ascending(R::WORDS)) {
                panic!("a block lists word-aligned words, strictly ascending");
            };
            if !(crate::bytes_apart(R::BYTES, R::WORDS)) {
                panic!("a block's bytes ascend and lie in no word it lists");
            };
            if !(crate::shared_bytes_apart::<R>()) {
                panic!("a block's observed shared bytes ascend and are none of its words or bytes");
            };
            match crate::block_end::<R>() {
                Some(end) if end <= I::BYTES.next_multiple_of(4) => {}
                Some(_) => panic!("a block's words lie inside its instance's window"),
                None => panic!("a block's words lie inside the address space"),
            }
        };
        Self {
            place: Hooked {
                hook,
                memory: hook.memory::<I>(),
                _local: PhantomData,
                _instance: PhantomData,
            },
            registers: PhantomData,
            sharing: PhantomData,
        }
    }
}

#[cfg(test)]
mod tests;
