//! Performing the accounting's edges over a chip's register port.

use super::{ModemClockTable, ModemClocks, Released};
use oer_portable_values_bounded::Member;

/// The chip profile binds a dependency to one physical action.
pub enum Action<Device, Clock> {
    Device(Device),
    Platform(Clock),
    /// Acquire upstream before opening the device; close it before release.
    Source {
        clock: Clock,
        device: Device,
    },
}

/// A chip's register atoms and platform clocks for the modem's edges. None
/// can refuse.
pub trait RegisterPort<D: Member> {
    type Device;
    type Clock;

    fn action(dependency: D) -> Action<Self::Device, Self::Clock>;
    /// Publish the active modem state and its clock maps before the first
    /// gate of anything opens.
    fn publish_power_state(&mut self);
    /// Withdraw it after the last gate of everything closed: known idle
    /// values, nothing kept from before the publication.
    fn withdraw_power_state(&mut self);
    fn enable_device(&mut self, device: Self::Device);
    fn disable_device(&mut self, device: Self::Device);
    fn acquire_clock(&mut self, clock: Self::Clock);
    fn release_clock(&mut self, clock: Self::Clock);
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
        match P::action(dependency) {
            Action::Device(device) => port.enable_device(device),
            Action::Platform(clock) => port.acquire_clock(clock),
            Action::Source { clock, device } => {
                port.acquire_clock(clock);
                port.enable_device(device);
            }
        }
    }
}

/// Release `module` and perform each due edge, lowest device first: a
/// device closes before its source. The last release of everything then
/// withdraws the power state.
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
        match P::action(dependency) {
            Action::Device(device) => port.disable_device(device),
            Action::Platform(clock) => port.release_clock(clock),
            Action::Source { clock, device } => {
                port.disable_device(device);
                port.release_clock(clock);
            }
        }
    }
    if last {
        port.withdraw_power_state();
    }
}

#[cfg(test)]
mod tests;
