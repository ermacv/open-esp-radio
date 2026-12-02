//! A device's wait: the window a command draws on, given by value by the
//! transaction's caller and opened once by the transaction. Every device
//! whose transaction waits for its hardware (the analog bus, PBUS) takes one
//! a command; what the window is (a named settle on the PHY's counter, the
//! boot's bounded wait) is the caller's.
#![forbid(unsafe_code)]

use oer_portable_settle::{Settle, SettleCounter, Started, Unsettled};

/// A wait a transaction's caller gives by value for one of its commands,
/// which the transaction opens once: every wait of that command then draws
/// on its one window.
pub trait Wait {
    /// How the window ran out.
    type Exhausted;
    /// The opened window.
    type Window: Window<Exhausted = Self::Exhausted>;
    /// Open the window and lend it to `body`.
    fn open<R>(self, body: impl FnOnce(&mut Self::Window) -> R) -> R;
}

/// An opened window: the samples of a host's busy bit until it is idle, each
/// an attempt of the window.
pub trait Window {
    /// How the window ran out.
    type Exhausted;
    /// Sample until `idle`; a host busy at a transaction's start waits here.
    ///
    /// # Errors
    ///
    /// The window ran out before an idle sample.
    fn until_idle(&mut self, idle: impl FnMut() -> bool) -> Result<(), Self::Exhausted>;
    /// The first observation of a command just published, and the samples
    /// after it until `idle`.
    ///
    /// # Errors
    ///
    /// The window ran out before an idle sample.
    fn after_start(&mut self, idle: impl FnMut() -> bool) -> Result<(), Self::Exhausted>;
}

/// The PHY's wait: a named settle on the caller's counter.
impl<'counter, K: SettleCounter + ?Sized> Wait for Settle<'counter, K> {
    type Exhausted = Unsettled;
    type Window = Started<'counter, K>;
    fn open<R>(self, body: impl FnOnce(&mut Started<'counter, K>) -> R) -> R {
        self.begin(body)
    }
}

impl<K: SettleCounter + ?Sized> Window for Started<'_, K> {
    type Exhausted = Unsettled;
    fn until_idle(&mut self, mut idle: impl FnMut() -> bool) -> Result<(), Unsettled> {
        self.settle(|| idle().then_some(()))
    }
    /// A settle's attempt is a start with the first observation of its
    /// command: the observation runs in the start's attempt.
    ///
    /// SOURCE: the PHY's direct completion (`executor/wait/i2c.rs`), which
    /// always samples a published command once in the attempt that
    /// published it.
    fn after_start(&mut self, mut idle: impl FnMut() -> bool) -> Result<(), Unsettled> {
        if idle() {
            return Ok(());
        }
        self.until_idle(idle)
    }
}
