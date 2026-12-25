//! The console's block as a device on the host's bus: compared with what is wanted, set up
//! where it differs, and taken down by the end of its guard.
//!
//! The set-up has one order. The device leaves the bus, and the host is given the time to see
//! it; then the block is reset, which puts the device back. A reset alone takes the address
//! that the host still uses, and gives a deaf console.

use oer_portable_time_contracts_clock::Timer;
use oer_portable_time_values::Duration;

#[cfg(test)]
mod tests;

/// How the block stands against what is wanted: what its reset leaves, with its clocks on. The
/// events' enables are not compared: they are a step of the endpoint's start.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Found {
    /// Every compared word as wanted: a take writes nothing, and the host's session lives.
    AsWanted,
    /// Another word: a take runs the one set-up, and the host finds the device anew.
    Differs,
}

/// What puts the block on the host's bus: its pads, its clocks and its reset.
pub trait DeviceRegisters {
    /// How long the device is off the bus for the host to see that it left.
    const LEAVE: Duration;
    /// Compares the block with what is wanted; writes nothing.
    fn compare(&self) -> Found;
    /// Opens the block's clocks, releases its reset, and takes the device off the bus.
    fn leave(&mut self);
    /// Resets the block, whose device is on the bus from then on. Every event is masked.
    fn reset(&mut self);
    /// Takes the device off the bus and closes the block's clocks.
    fn take_down(&mut self);
}

/// Set the block up, before an executor exists: `wait` holds for [`DeviceRegisters::LEAVE`].
/// The block is reset whatever `wait` answers, so that a start that has no time left can still
/// say so.
///
/// # Errors
/// `wait`'s own.
pub fn set_up<D: DeviceRegisters, E>(
    device: &mut D,
    wait: impl FnOnce() -> Result<(), E>,
) -> Result<(), E> {
    device.leave();
    let waited = wait();
    device.reset();
    waited
}

/// Have the device on the host's bus for as long as the guard lives. A block that stands as
/// wanted is taken at once, and `timer` is not asked. Another is set up, which waits on
/// `timer`; the guard is made before that, so a take let go in the middle ends in the
/// take-down.
pub async fn on<'d, D: DeviceRegisters, T: Timer>(device: &'d mut D, timer: &T) -> On<'d, D> {
    let found = device.compare();
    let on = On { device, found };
    if found == Found::Differs {
        on.device.leave();
        timer.wait_until(timer.now().saturating_add(D::LEAVE)).await;
        on.device.reset();
    }
    on
}

/// The device, on the host's bus. Its end takes it down: what uses the endpoint's registers
/// has ended before it.
#[must_use = "the device is on the host's bus for as long as its guard lives"]
pub struct On<'d, D: DeviceRegisters> {
    device: &'d mut D,
    found: Found,
}

impl<D: DeviceRegisters> On<'_, D> {
    /// How the take found the block: one that differed was set up.
    pub const fn found(&self) -> Found {
        self.found
    }
}

impl<D: DeviceRegisters> Drop for On<'_, D> {
    fn drop(&mut self) {
        self.device.take_down();
    }
}
