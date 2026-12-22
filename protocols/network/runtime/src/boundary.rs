//! What lies between the service and those who use it. Both are tasks of one
//! executor in every image: the network and whoever holds its sockets go to a
//! hart together, and an application on the other speaks with them by the
//! entry's channel. This is the one place that says so. An end that would leave
//! the executor does not build.

pub use oer_portable_memory_hand_over::one_executor::{Bell, Latest, Queue, Receiver, Sender};

/// Put `value` in the slot it has: each lane is as deep as what can enter it,
/// which stands at the lane.
pub(crate) fn put<T, const DEPTH: usize>(lane: &Sender<'_, T, DEPTH>, value: T) {
    // Not refused, by that count.
    if let Err(refused) = lane.try_send(value) {
        drop(refused);
    }
}
