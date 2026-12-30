//! The console's interrupt: what its handler tells the endpoint. The handler's registers and its end of that lie in the
//! interrupt table entry's part, which the router moves where only the handler reaches it.

use oer_ip_espressif_usb_serial_jtag_block::{Event, Handler, Placement};
use oer_portable_memory_hand_over::{QueueNotify, WakingLatch, WakingRaise, WakingTake};
use oer_portable_values_bounded::Set;

#[cfg(test)]
mod tests;

/// What the console's handler tells its endpoint, in its one place, which the handler reaches. `N` tells the endpoint's
/// task.
pub type Events<N> = WakingLatch<Set<Event>, N>;
/// The handler's end of [`Events`].
pub type Raises<'a, N> = WakingRaise<'a, Set<Event>, N>;
/// The endpoint's.
pub type Hears<'a, N> = WakingTake<'a, Set<Event>, N>;

/// The handler's work over the part its entry holds: take the pending
/// events, acknowledging exactly those, and tell them.
#[inline(always)]
pub fn service<P: Placement, N: QueueNotify>(handler: &mut Handler<P>, raises: &Raises<'_, N>) {
    let events = handler.take_events();
    if !events.is_empty() {
        raises.raise(events);
    }
}
