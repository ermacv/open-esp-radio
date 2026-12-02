//! A device's wait: one wait of the hardware, given by value by the
//! transaction's caller. Every device whose transaction waits for its
//! hardware (the analog bus, PBUS) takes one and uses a copy of it for each
//! of its waits, the wait before a command's start and the wait for its
//! completion; what the wait is (a named settle on the PHY's counter, the
//! boot's bounded wait) is the caller's.
#![forbid(unsafe_code)]

use oer_portable_settle::{Settle, SettleCounter, Unsettled, settle};

/// A wait of the hardware, used once: its limit is counted from its own
/// start, its first sample, so what ran before it (an earlier command, a
/// preemption of any length) is not counted against it. A transaction uses
/// a copy for each of its waits.
pub trait Wait: Copy {
    /// How the wait ran out.
    type Exhausted;
    /// Sample until `idle`: the first sample is the wait's first attempt,
    /// and a sample taken once the limit was seen is its last.
    ///
    /// # Errors
    ///
    /// A sample taken at least the limit after the wait's start found the
    /// hardware busy.
    fn until_idle(self, idle: impl FnMut() -> bool) -> Result<(), Self::Exhausted>;
}

/// The PHY's wait: a named settle on the caller's counter.
impl<K: SettleCounter + ?Sized> Wait for Settle<'_, K> {
    type Exhausted = Unsettled;
    fn until_idle(self, mut idle: impl FnMut() -> bool) -> Result<(), Unsettled> {
        settle(self, || idle().then_some(()))
    }
}

#[cfg(test)]
pub(crate) mod tests;
