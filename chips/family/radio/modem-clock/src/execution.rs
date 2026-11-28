//! Performing the accounting's edges over a chip's register port.

use super::{DependencySet, ModemClockCounts, ModemClockDependency, Released};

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
pub trait RegisterPort<D: ModemClockDependency> {
    type Device;
    type Clock;
    /// What the power state's publication found, for its write-back.
    type PowerState: Copy;

    fn action(dependency: D) -> Action<Self::Device, Self::Clock>;
    /// Publish the active modem state and its clock maps before the first
    /// gate of anything opens: what it found.
    fn publish_power_state(&mut self) -> Self::PowerState;
    /// Write back what the publication found, after the last gate of
    /// everything closed.
    fn withdraw_power_state(&mut self, found: Self::PowerState);
    fn enable_device(&mut self, device: Self::Device);
    fn disable_device(&mut self, device: Self::Device);
    fn acquire_clock(&mut self, clock: Self::Clock);
    fn release_clock(&mut self, clock: Self::Clock);
}

/// Count `dependencies` held once more, publishing the power state at the
/// first hold of anything, and perform each due edge, lowest device first.
pub fn acquire<D: ModemClockDependency, P: RegisterPort<D>>(
    counts: &mut ModemClockCounts<D, P::PowerState>,
    dependencies: DependencySet<D>,
    port: &mut P,
) {
    let edges = counts.acquire(dependencies, || port.publish_power_state());
    for dependency in edges.low_bit_first() {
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

/// Count `dependencies` held once less and perform each due edge, lowest
/// device first: a device closes before its source. The last release of
/// everything then writes the power state back.
pub fn release<D: ModemClockDependency, P: RegisterPort<D>>(
    counts: &mut ModemClockCounts<D, P::PowerState>,
    dependencies: DependencySet<D>,
    port: &mut P,
) {
    let (edges, released) = counts.release(dependencies);
    for dependency in edges.low_bit_first() {
        match P::action(dependency) {
            Action::Device(device) => port.disable_device(device),
            Action::Platform(clock) => port.release_clock(clock),
            Action::Source { clock, device } => {
                port.disable_device(device);
                port.release_clock(clock);
            }
        }
    }
    if let Released::Last(found) = released {
        port.withdraw_power_state(found);
    }
}

#[cfg(test)]
mod tests;
