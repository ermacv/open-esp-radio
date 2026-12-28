//! The PHY's request to the arbiter while it calibrates: timer five.

use oer_portable_machine_mmio::{ClockedBy, Placement};
use oer_portable_values_bounded::{Index, bits::U32};

use crate::registers::{GrantProtect, configuration::Parameter1};

/// The clocks that the block asks for, by their roles in its facts.
pub mod clocks {
    /// The block's own.
    pub enum Function {}
}

/// A priority before the arbiter, the greater the stronger: four bits.
pub type Priority = Index<16>;

impl<P: Placement> GrantProtect<P> {
    /// The timer with its block clocked, as `_clock` shows. Nothing is written.
    ///
    /// The timer without the proof takes no request:
    ///
    /// ```compile_fail,E0599
    /// use oer_ip_espressif_coex_block::{grant_protect::Priority, registers::GrantProtect};
    /// use oer_portable_machine_mmio::Placement;
    /// fn unclocked<P: Placement>(timer: &mut GrantProtect<P>) {
    ///     let _requested = timer.request(Priority::constant::<15>());
    /// }
    /// ```
    pub const fn clocked<'c, C>(&'c mut self, _clock: &'c C) -> Clocked<'c, P>
    where
        P: ClockedBy<clocks::Function, C>,
    {
        Clocked { timer: self }
    }
}

/// The PHY's timer, lent for as long as the proof of its clock is.
pub struct Clocked<'c, P: Placement> {
    timer: &'c mut GrantProtect<P>,
}

impl<P: Placement> Clocked<'_, P> {
    /// Ask the arbiter for the air at `priority` from now on; the guard's end withdraws it. The
    /// arbiter decides by priority and answers nothing: no grant follows from it, and it does not
    /// prove that another radio stopped.
    ///
    /// The guard borrows the timer, so a request does not nest.
    ///
    /// Each edge is a read-modify-write of its own, in the vendor's order. Both targets are zero, as
    /// his call's two times are, which are zero ticks at any rate of the timer: no clock is asked.
    ///
    /// SOURCE(esp32s31): BLOB_LIBCOEX_PHY_GRANT_PROTECT (`coex_core_request(2, 48, 0, 0)`),
    /// BLOB_LIBCOEX_HW_TIMER.
    pub fn request(&mut self, priority: Priority) -> Requested<'_, P> {
        self.timer.modify_configuration5(|w| {
            w.set_parameter_1(Parameter1::PhyGrantProtect.into());
        });
        self.timer.modify_configuration5(|w| {
            w.set_parameter_2(U32::from(priority));
        });
        self.timer.modify_configuration5(|w| {
            w.set_primary_tick_image(U32::constant::<0>());
        });
        self.timer.modify_secondary_target5(|w| {
            w.set_secondary_tick_image(U32::constant::<0>());
        });
        self.timer.modify_disable_control5(|w| {
            w.clear_disable();
        });
        self.timer.modify_enable_control5(|w| {
            w.set_enable();
        });
        Requested { timer: self.timer }
    }
}

/// The request stands: its end withdraws it.
#[must_use = "letting the guard go withdraws the request"]
pub struct Requested<'r, P: Placement> {
    timer: &'r mut GrantProtect<P>,
}

impl<P: Placement> Drop for Requested<'_, P> {
    /// SOURCE(esp32s31): BLOB_LIBCOEX_PHY_GRANT_PROTECT (`coex_core_release(2, 48)`),
    /// BLOB_LIBCOEX_HW_TIMER.
    fn drop(&mut self) {
        self.timer.modify_enable_control5(|w| {
            w.clear_enable();
        });
        self.timer.modify_disable_control5(|w| {
            w.set_disable();
        });
    }
}
