//! The PHY's request to the arbiter while it calibrates: timer five.

use oer_portable_machine_mmio::Placement;
use oer_portable_values_bounded::{Index, bits::U32};

use crate::registers::{GrantProtect, configuration::Parameter1};

/// A priority before the arbiter, the greater the stronger: four bits.
pub type Priority = Index<16>;

impl<P: Placement> GrantProtect<P> {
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
        self.modify_configuration5(|w| {
            w.set_parameter_1(Parameter1::PhyGrantProtect.into());
        });
        self.modify_configuration5(|w| {
            w.set_parameter_2(U32::from(priority));
        });
        self.modify_configuration5(|w| {
            w.set_primary_tick_image(U32::constant::<0>());
        });
        self.modify_secondary_target5(|w| {
            w.set_secondary_tick_image(U32::constant::<0>());
        });
        self.modify_disable_control5(|w| {
            w.clear_disable();
        });
        self.modify_enable_control5(|w| {
            w.set_enable();
        });
        Requested { timer: self }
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
