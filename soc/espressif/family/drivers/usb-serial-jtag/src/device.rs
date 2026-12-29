//! The console's block as a device on the host's bus: compared with what is wanted, set up
//! where it differs, and taken down by the end of its guard.
//!
//! The set-up has one order. The device leaves the bus, and the host is given the time to see
//! it; then the block is reset, which puts the device back. A reset alone takes the address
//! that the host still uses, and gives a deaf console.

use oer_ip_espressif_usb_serial_jtag_block::{
    LEAVE, Placement, ShutPads, Standing, Wiring, registers::clocks,
};
use oer_portable_machine_mmio::{On as Opened, StandsOn};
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
    /// What shows that the block's bus clock is open. The chip alone makes one.
    type Open;
    /// The proof, where the bus clock is open now; writes nothing.
    fn found_open(&self) -> Option<Self::Open>;
    /// Compares both with what is wanted, the clocks on and the reset released: the proof where they
    /// stand so. Writes nothing.
    fn compare(&self) -> Option<Self::Open>;
    /// Opens the clocks, then releases the reset.
    fn open(&mut self) -> Self::Open;
    /// Sets the reset and releases it.
    fn reset(&mut self);
    /// Closes the clocks.
    fn close(&mut self);
}

/// A guard under which the block's bus clock is open.
pub trait KeepsOpen {
    type Open;
    fn open(&self) -> &Self::Open;
}

/// What puts the block on the host's bus: its pads, its clocks and its reset.
pub struct Device<P: Placement, C> {
    pads: ShutPads<P>,
    chip: C,
}

impl<P: Placement + StandsOn<clocks::Bus, C::Open>, C: ClocksAndReset> Device<P, C> {
    pub const fn new(pads: ShutPads<P>, chip: C) -> Self {
        Self { pads, chip }
    }

    /// The proof of the bus clock, where it is open now.
    pub(crate) fn found_open(&self) -> Option<C::Open> {
        self.chip.found_open()
    }

    fn pads<'c>(&'c mut self, open: &'c C::Open) -> Wiring<Opened<'c, P>> {
        Wiring::new(self.pads.opened(open))
    }

    /// How the block stands; writes nothing. Its own word is read behind an open clock and a
    /// released reset alone.
    pub fn compare(&mut self) -> Found {
        match self.as_wanted() {
            Some(_) => Found::AsWanted,
            None => Found::Differs,
        }
    }

    /// The proof of the clock of a block that stands as wanted.
    fn as_wanted(&mut self) -> Option<C::Open> {
        let open = self.chip.compare()?;
        match self.pads(&open).standing() {
            Standing::AsReset => Some(open),
            Standing::Other => None,
        }
    }
}

/// Set the block up, before an executor exists: `wait` holds for [`LEAVE`].
/// The block is reset whatever `wait` answers, so that a start that has no time left can still
/// say so.
///
/// # Errors
/// `wait`'s own.
pub fn set_up<P: Placement + StandsOn<clocks::Bus, C::Open>, C: ClocksAndReset, E>(
    device: &mut Device<P, C>,
    wait: impl FnOnce() -> Result<(), E>,
) -> Result<(), E> {
    let open = device.chip.open();
    device.pads(&open).leave();
    let waited = wait();
    device.chip.reset();
    waited
}

/// Have the device on the host's bus for as long as the guard lives. A block that stands as
/// wanted is taken at once, and `timer` is not asked. Another is set up, which waits on
/// `timer`; the guard is made before that, so a take let go in the middle ends in the
/// take-down.
///
/// SOURCE: the register evidence HW_S31_USB_BLOCK_RESET_20261225.
pub async fn on<'d, P, C: ClocksAndReset, T: Timer>(
    device: &'d mut Device<P, C>,
    timer: &T,
) -> On<'d, P, C>
where
    P: Placement + StandsOn<clocks::Bus, C::Open>,
{
    let (open, found) = match device.as_wanted() {
        Some(open) => (open, Found::AsWanted),
        None => (device.chip.open(), Found::Differs),
    };
    let on = On {
        device,
        open,
        found,
    };
    if found == Found::Differs {
        on.device.pads(&on.open).leave();
        timer.wait_until(timer.now().saturating_add(LEAVE)).await;
        on.device.chip.reset();
    }
    on
}

/// The device, on the host's bus. Its end takes it down: what uses the endpoint's registers
/// has ended before it.
#[must_use = "the device is on the host's bus for as long as its guard lives"]
pub struct On<'d, P: Placement + StandsOn<clocks::Bus, C::Open>, C: ClocksAndReset> {
    device: &'d mut Device<P, C>,
    open: C::Open,
    found: Found,
}

impl<P: Placement + StandsOn<clocks::Bus, C::Open>, C: ClocksAndReset> On<'_, P, C> {
    /// How the take found the block: one that differed was set up.
    pub const fn found(&self) -> Found {
        self.found
    }
}

impl<P: Placement + StandsOn<clocks::Bus, C::Open>, C: ClocksAndReset> KeepsOpen for On<'_, P, C> {
    type Open = C::Open;

    fn open(&self) -> &C::Open {
        &self.open
    }
}

impl<P: Placement + StandsOn<clocks::Bus, C::Open>, C: ClocksAndReset> Drop for On<'_, P, C> {
    fn drop(&mut self) {
        self.device.pads(&self.open).leave();
        self.device.chip.close();
    }
}
