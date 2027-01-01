//! Volatile words in memory shared with hardware.

#[cfg(target_pointer_width = "32")]
use core::cell::UnsafeCell;
#[cfg(not(target_pointer_width = "32"))]
use core::sync::atomic::{AtomicU32, Ordering};

/// A word in memory the hardware may change: volatile access only.
///
/// It is not `Sync`; its zero bytes are a valid value. It holds a `u32` alone, whose every bit
/// pattern is a value, so whatever the hardware wrote is read as one:
///
/// ```compile_fail,E0308
/// oer_portable_memory_dma::VolatileCell::new(true);
/// ```
#[cfg(target_pointer_width = "32")]
#[repr(transparent)]
#[derive(bytemuck::Zeroable)]
pub struct VolatileCell(UnsafeCell<u32>);

#[cfg(target_pointer_width = "32")]
#[expect(unsafe_code, reason = "the volatile accesses of a cell's own value")]
impl VolatileCell {
    /// A cell holding `value`.
    pub const fn new(value: u32) -> Self {
        Self(UnsafeCell::new(value))
    }

    /// One volatile read.
    #[inline(always)]
    #[optimize(speed)] pub fn get(&self) -> u32 {
        // SAFETY: the cell is not `Sync`, so no other thread accesses it;
        // the pointer is valid and aligned for as long as `self`.
        unsafe { self.0.get().read_volatile() }
    }

    /// One volatile write.
    #[inline(always)]
    #[optimize(speed)] pub fn set(&self, value: u32) {
        // SAFETY: as in `get`; `UnsafeCell` permits the write through `&self`
        // and no reference into the cell's value exists.
        unsafe { self.0.get().write_volatile(value) }
    }
}

/// A word that a model of the hardware may change: on a host, which has no other hardware, an
/// atomic, so that the model has the word by a shared reference of its own.
///
/// Its zero bytes are a valid value. It holds a `u32` alone, as on the chip:
///
/// ```compile_fail,E0308
/// oer_portable_memory_dma::VolatileCell::new(true);
/// ```
#[cfg(not(target_pointer_width = "32"))]
#[repr(transparent)]
#[derive(bytemuck::Zeroable)]
pub struct VolatileCell(AtomicU32);

#[cfg(not(target_pointer_width = "32"))]
impl VolatileCell {
    /// A cell holding `value`.
    pub const fn new(value: u32) -> Self {
        Self(AtomicU32::new(value))
    }

    /// One read.
    #[inline(always)]
    pub fn get(&self) -> u32 {
        // ORDERING: Relaxed: as the chip's volatile read, it orders nothing else.
        self.0.load(Ordering::Relaxed)
    }

    /// One write.
    #[inline(always)]
    pub fn set(&self, value: u32) {
        // ORDERING: Relaxed: as the chip's volatile write, it orders nothing else.
        self.0.store(value, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::VolatileCell;

    #[test]
    fn a_volatile_cell_holds_the_value_last_written() {
        let cell = VolatileCell::new(0);
        cell.set(0xdead_beef);
        assert_eq!(cell.get(), 0xdead_beef);
        let zero: VolatileCell = bytemuck::Zeroable::zeroed();
        assert_eq!(zero.get(), 0);
    }
}
