//! Chip-neutral modem clock accounting.
//!
//! Every radio module (Wi-Fi, the PHY, its calibration, ...) requests a
//! fixed set of modem clock dependencies. The accounting keeps which modules
//! are held, a place for each module, and derives every dependency's edge
//! from that: a dependency is on while a held module lists it. Both an
//! acquire and a release visit a module's dependencies from the lowest
//! vendor device to the highest. A module's acquire has the edges of its
//! dependencies that no other held module lists, its release the same. Whether a
//! module may be held or released now is not asked here and not answered: each hold is a guard of the
//! chip's, which holds its module as it is made and releases it at its end.
//!
//! The vendor keeps a count a dependency, and the analog-I2C master's in
//! another owner; a set of modules derives the same edges for every module
//! held once, which is what a set holds. The vendor's other exception,
//! keeping the Wi-Fi clock dependencies on while Wi-Fi is initialized
//! (`modem_clock_configure_wifi_status`), is not carried: Wi-Fi is
//! initialized only while its own module holds every one of those
//! dependencies.
//!
//! The facts are the vendor's: which module needs which clock, the devices'
//! order. The
//! accounting, its set and its edges, is this crate's own.
//!
//! SOURCE: ESP-IDF `4d59230ddff16327812782151ef0afef202dc6d7`,
//! `components/esp_hw_support/modem/modem_clock.c` (`config_wrapper`,
//! `modem_clock_device_control`), shared by every chip.
//! Each chip supplies its device order and module dependency sets, from its
//! `modem/port/<chip>/modem_clock_impl.c` and the device order of
//! `modem/include/modem/modem_clock_impl.h`, as a [`ModemClockTable`]
//! table, and performs each edge as a [`RegisterPort`].
//!
//! The modem's power state (the chip's ICG code and maps) is the edge of
//! "any holder": the set leaving empty publishes it, and the set reaching
//! empty withdraws it, writing known idle values. Nothing found before is
//! kept.
//!
//! The accounting cannot refuse: the set has a place for every module. This
//! crate performs no MMIO.

#![no_std]
#![forbid(unsafe_code)]

#[cfg(test)]
extern crate std;

use core::fmt;
use oer_portable_values_bounded::{Member, Set};

/// One chip's modem clock table: its radio modules, its dependencies in
/// the vendor device order (a member's place is its device's position,
/// proven when the chip's enum is declared), and what each module lists.
pub trait ModemClockTable: 'static {
    /// The chip's radio modules.
    type Module: Member + Eq + fmt::Debug;
    /// The chip's modem clock dependencies, lowest vendor device first.
    type Dependency: Member + Eq + fmt::Debug;

    /// The dependencies `module` lists.
    fn dependencies(module: Self::Module) -> Set<Self::Dependency>;
}

/// A chip's register atoms for the modem's edges. None can refuse.
pub trait RegisterPort<D: Member> {
    /// The proof that the modem's register bus is open, which the publication gives and the withdrawal takes.
    type Bus;
    /// Publish the active modem state and its clock maps before the first
    /// gate of anything opens.
    fn publish_power_state(&mut self) -> Self::Bus;
    /// Withdraw it after the last gate of everything closed: known idle
    /// values, nothing kept from before the publication.
    fn withdraw_power_state(&mut self, bus: Self::Bus);
    /// Open `dependency`'s clock.
    fn open(&mut self, dependency: D, bus: &Self::Bus);
    /// Close it.
    fn close(&mut self, dependency: D, bus: &Self::Bus);
}

/// The modules a chip's table holds, and beside them what the publication of the modem's power state gave: `B`, the
/// chip's proof that the modem's register bus is open.
pub enum ModemClocks<T: ModemClockTable, B> {
    /// No module is held, and the modem's power state is withdrawn.
    Idle,
    /// These modules are held.
    Held {
        /// The modules, one at least.
        modules: Set<T::Module>,
        /// The register bus is open.
        bus: B,
    },
}

impl<T: ModemClockTable, B> Default for ModemClocks<T, B> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: ModemClockTable, B> ModemClocks<T, B> {
    /// No module held.
    pub const fn new() -> Self {
        Self::Idle
    }

    /// The modules held.
    const fn modules(&self) -> Set<T::Module> {
        match self {
            Self::Idle => Set::EMPTY,
            Self::Held { modules, .. } => *modules,
        }
    }

    /// Whether `module` is held.
    pub fn holds(&self, module: T::Module) -> bool {
        self.modules().contains(module)
    }

    /// Whether a held module lists `dependency`: whether its edge is on.
    pub fn on(&self, dependency: T::Dependency) -> bool {
        Self::listed_by(self.modules()).contains(dependency)
    }

    /// The dependencies the modules of `modules` list.
    fn listed_by(modules: Set<T::Module>) -> Set<T::Dependency> {
        modules.members().fold(Set::EMPTY, |listed, module| {
            listed.union(T::dependencies(module))
        })
    }

    /// Hold `module` over `port`: the first hold of anything publishes the modem's power state, then
    /// each due edge is performed, lowest device first: those of the dependencies that it lists and no other held
    /// module does. The module is a guard's that is being made, so nobody holds it.
    pub fn acquire<P: RegisterPort<T::Dependency, Bus = B>>(
        &mut self,
        module: T::Module,
        port: &mut P,
    ) {
        let edges = T::dependencies(module).without(Self::listed_by(self.modules()));
        match self {
            Self::Idle => {
                let bus = port.publish_power_state();
                for dependency in edges.members() {
                    port.open(dependency, &bus);
                }
                *self = Self::Held {
                    modules: Set::of(module),
                    bus,
                };
            }
            Self::Held { modules, bus } => {
                for dependency in edges.members() {
                    port.open(dependency, bus);
                }
                *modules = modules.union(Set::of(module));
            }
        }
    }

    /// Release `module` over `port`: each due edge is performed, lowest device first: those of the
    /// dependencies that it lists and no module still held does. The last release of
    /// everything then withdraws the power state. The module is a guard's that ends, so it is held; with nothing
    /// held no edge is due.
    pub fn release<P: RegisterPort<T::Dependency, Bus = B>>(
        &mut self,
        module: T::Module,
        port: &mut P,
    ) {
        let rest = self.modules().without(Set::of(module));
        let edges = T::dependencies(module).without(Self::listed_by(rest));
        match core::mem::replace(self, Self::Idle) {
            Self::Idle => {}
            Self::Held { bus, .. } => {
                for dependency in edges.members() {
                    port.close(dependency, &bus);
                }
                if rest.is_empty() {
                    port.withdraw_power_state(bus);
                } else {
                    *self = Self::Held { modules: rest, bus };
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
