//! The console's block as a device on the host's bus: compared with what is wanted, set up
//! where it differs, and taken down by the end of its guard.
//!
//! The set-up has one order. The device leaves the bus, and the host is given the time to see
//! it; then the block is reset, which puts the device back. A reset alone takes the address
//! that the host still uses, and gives a deaf console.

use oer_ip_espressif_usb_serial_jtag_block::{LEAVE, Placement, Standing, Wiring};
use oer_portable_time_contracts_clock::Timer;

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

/// What a chip gives the block: its clocks and its reset, which lie in words of the chip.
pub trait ClocksAndReset {
    /// Compares both with what is wanted, the clocks on and the reset released; writes nothing.
    fn compare(&self) -> Found;
    /// Opens the clocks, then releases the reset.
    fn open(&mut self);
    /// Sets the reset and releases it.
    fn reset(&mut self);
    /// Closes the clocks.
    fn close(&mut self);
}

/// What puts the block on the host's bus: its pads, its clocks and its reset.
pub struct Device<P: Placement, C> {
    pads: Wiring<P>,
    chip: C,
}

impl<P: Placement, C: ClocksAndReset> Device<P, C> {
    pub const fn new(pads: Wiring<P>, chip: C) -> Self {
        Self { pads, chip }
    }

    /// How the block stands; writes nothing. Its own word is read behind an open clock and a
    /// released reset alone.
    pub fn compare(&self) -> Found {
        match self.chip.compare() {
            Found::Differs => Found::Differs,
            Found::AsWanted => match self.pads.standing() {
                Standing::AsReset => Found::AsWanted,
                Standing::Other => Found::Differs,
            },
        }
    }

    /// SOURCE: the register evidence HW_S31_USB_BLOCK_RESET_20261225.
    fn leave(&mut self) {
        self.chip.open();
        self.pads.leave();
    }

    fn take_down(&mut self) {
        self.pads.leave();
        self.chip.close();
    }
}

/// Set the block up, before an executor exists: `wait` holds for [`LEAVE`].
/// The block is reset whatever `wait` answers, so that a start that has no time left can still
/// say so.
///
/// # Errors
/// `wait`'s own.
pub fn set_up<P: Placement, C: ClocksAndReset, E>(
    device: &mut Device<P, C>,
    wait: impl FnOnce() -> Result<(), E>,
) -> Result<(), E> {
    device.leave();
    let waited = wait();
    device.chip.reset();
    waited
}

/// Have the device on the host's bus for as long as the guard lives. A block that stands as
/// wanted is taken at once, and `timer` is not asked. Another is set up, which waits on
/// `timer`; the guard is made before that, so a take let go in the middle ends in the
/// take-down.
pub async fn on<'d, P: Placement, C: ClocksAndReset, T: Timer>(
    device: &'d mut Device<P, C>,
    timer: &T,
) -> On<'d, P, C> {
    let found = device.compare();
    let on = On { device, found };
    if found == Found::Differs {
        on.device.leave();
        timer.wait_until(timer.now().saturating_add(LEAVE)).await;
        on.device.chip.reset();
    }
    on
}

/// The device, on the host's bus. Its end takes it down: what uses the endpoint's registers
/// has ended before it.
#[must_use = "the device is on the host's bus for as long as its guard lives"]
pub struct On<'d, P: Placement, C: ClocksAndReset> {
    device: &'d mut Device<P, C>,
    found: Found,
}

impl<P: Placement, C: ClocksAndReset> On<'_, P, C> {
    /// How the take found the block: one that differed was set up.
    pub const fn found(&self) -> Found {
        self.found
    }
}

impl<P: Placement, C: ClocksAndReset> Drop for On<'_, P, C> {
    fn drop(&mut self) {
        self.device.take_down();
    }
}
