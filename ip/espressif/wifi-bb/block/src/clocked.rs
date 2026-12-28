//! The clock that the receive block asks for. Without it a load of that block holds the hart until a
//! watchdog (HW_S31_WIFI_BB_BRX_NEEDS_WIFI_APB_20261226), so its divisions have no operation of their
//! own: each is asked of a [`Clocked`], which a proof of the clock alone makes.

use oer_portable_machine_mmio::Placement;

use crate::registers::{LowRateReceiver, ReceiverAgc};

/// The clocks that the block asks for, by their roles in its facts.
pub mod clocks {
    /// Its register bus's.
    pub enum Bus {}
}

/// A placement whose clock of the role `R` runs as long as a value of `C` exists: the owner of the
/// clock's word makes one, and says here of which instance it is the proof.
///
/// The block switches no clock on and does not say that it is on.
pub trait ClockedBy<R, C>: Placement {}

/// A division `D` of the receive block, lent for as long as the proof of its clock is.
///
/// The division without the proof offers no operation:
///
/// ```compile_fail,E0599
/// use oer_ip_espressif_wifi_bb_block::registers::{Agc, ReceiverAgc};
/// use oer_portable_machine_mmio::Placement;
/// fn unclocked<P: Placement>(receiver: &mut ReceiverAgc<P>, agc: &mut Agc<P>) {
///     receiver.update(agc);
/// }
/// ```
pub struct Clocked<'c, D> {
    pub(crate) division: &'c mut D,
}

impl<P: Placement> ReceiverAgc<P> {
    /// The division with its bus clocked, as `_bus` shows. Nothing is written.
    pub const fn clocked<'c, C>(&'c mut self, _bus: &'c C) -> Clocked<'c, Self>
    where
        P: ClockedBy<clocks::Bus, C>,
    {
        Clocked { division: self }
    }
}

impl<P: Placement> LowRateReceiver<P> {
    /// The division with its bus clocked, as `_bus` shows. Nothing is written.
    pub const fn clocked<'c, C>(&'c mut self, _bus: &'c C) -> Clocked<'c, Self>
    where
        P: ClockedBy<clocks::Bus, C>,
    {
        Clocked { division: self }
    }
}
