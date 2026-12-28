//! Performing the accounting's edges over a chip's register port.

use super::{ModemClockTable, ModemClocks, Released};
use oer_portable_values_bounded::Member;

/// A chip's register atoms for the modem's edges. None can refuse.
pub trait RegisterPort<D: Member> {
    /// Publish the active modem state and its clock maps before the first
    /// gate of anything opens.
    fn publish_power_state(&mut self);
    /// Withdraw it after the last gate of everything closed: known idle
    /// values, nothing kept from before the publication.
    fn withdraw_power_state(&mut self);
    /// Open `dependency`'s clock.
    fn open(&mut self, dependency: D);
    /// Close it.
    fn close(&mut self, dependency: D);
}

/// Hold `module`, publishing the power state at the first hold of
/// anything, and perform each due edge, lowest device first.
pub fn acquire<T: ModemClockTable, P: RegisterPort<T::Dependency>>(
    clocks: &mut ModemClocks<T>,
    module: T::Module,
    port: &mut P,
) {
    let edges = clocks.acquire(module, || port.publish_power_state());
    for dependency in edges.members() {
        port.open(dependency);
    }
}

/// Release `module` and perform each due edge, lowest device first. The last release of
/// everything then withdraws the power state.
pub fn release<T: ModemClockTable, P: RegisterPort<T::Dependency>>(
    clocks: &mut ModemClocks<T>,
    module: T::Module,
    port: &mut P,
) {
    let (edges, last) = match clocks.release(module) {
        Released::NotHeld => return,
        Released::Held { edges } => (edges, false),
        Released::Last { edges } => (edges, true),
    };
    for dependency in edges.members() {
        port.close(dependency);
    }
    if last {
        port.withdraw_power_state();
    }
}

#[cfg(test)]
mod tests;
