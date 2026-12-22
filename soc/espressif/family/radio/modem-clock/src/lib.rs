//! Chip-neutral modem clock accounting.
//!
//! Every radio module (Wi-Fi, the PHY, its calibration, ...) requests a
//! fixed set of modem clock dependencies. The accounting keeps which modules
//! are held, a place for each module, and derives every dependency's edge
//! from that: a dependency is on while a held module lists it. Both an
//! acquire and a release visit a module's dependencies from the lowest
//! vendor device to the highest. A module's acquire has the edges of its
//! dependencies that no other held module lists, its release the same; an
//! acquire of a held module and a release of one not held change nothing.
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
//! order, and that a source opens before its gate and closes after it. The
//! accounting, its set and its edges, is this crate's own.
//!
//! SOURCE: ESP-IDF `4d59230ddff16327812782151ef0afef202dc6d7`,
//! `components/esp_hw_support/modem/modem_clock.c` (`config_wrapper`,
//! `modem_clock_device_control`), shared by every chip.
//! Each chip supplies its device order and module dependency sets, from its
//! `modem/port/<chip>/modem_clock_impl.c` and the device order of
//! `modem/include/modem/modem_clock_impl.h`, as a [`ModemClockTable`]
//! table, and performs each edge through [`execution`].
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
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        clippy::disallowed_macros,
        clippy::arithmetic_side_effects,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]

#[cfg(test)]
extern crate std;

/// Physical execution over a chip register port.
pub mod execution;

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

/// The modules a chip's table holds, and the edge of "any holder": the set
/// empty when none is held.
pub struct ModemClocks<T: ModemClockTable> {
    modules: Set<T::Module>,
}

/// What a release did.
#[derive(Eq, PartialEq)]
pub enum Released<D> {
    /// The module was not held: nothing changed.
    NotHeld,
    /// Released, other modules still held: the dependencies whose release
    /// edge is due.
    Held { edges: Set<D> },
    /// Released, the last held module: its due edges, then the withdrawal
    /// of the modem's power state.
    Last { edges: Set<D> },
}

impl<D> Clone for Released<D> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<D> Copy for Released<D> {}

impl<D: Member + fmt::Debug> fmt::Debug for Released<D> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotHeld => formatter.write_str("NotHeld"),
            Self::Held { edges } => formatter
                .debug_struct("Held")
                .field("edges", edges)
                .finish(),
            Self::Last { edges } => formatter
                .debug_struct("Last")
                .field("edges", edges)
                .finish(),
        }
    }
}

impl<T: ModemClockTable> fmt::Debug for ModemClocks<T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ModemClocks")
            .field("modules", &self.modules)
            .finish()
    }
}

impl<T: ModemClockTable> Default for ModemClocks<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: ModemClockTable> ModemClocks<T> {
    /// No module held.
    pub const fn new() -> Self {
        Self {
            modules: Set::EMPTY,
        }
    }

    /// Whether `module` is held.
    pub fn holds(&self, module: T::Module) -> bool {
        self.modules.contains(module)
    }

    /// Whether a held module lists `dependency`: whether its edge is on.
    pub fn on(&self, dependency: T::Dependency) -> bool {
        Self::listed_by(self.modules).contains(dependency)
    }

    /// The dependencies the modules of `modules` list.
    fn listed_by(modules: Set<T::Module>) -> Set<T::Dependency> {
        modules.members().fold(Set::EMPTY, |listed, module| {
            listed.union(T::dependencies(module))
        })
    }

    /// Hold `module`: the dependencies whose acquire edge is due, those it
    /// lists that no other held module lists. The first hold of anything
    /// publishes the modem's power state first (`publish`). A module
    /// already held changes nothing and has no edge.
    pub fn acquire(&mut self, module: T::Module, publish: impl FnOnce()) -> Set<T::Dependency> {
        if self.modules.is_empty() {
            publish();
        }
        let edges = T::dependencies(module).without(Self::listed_by(self.modules));
        self.modules = self.modules.union(Set::of(module));
        edges
    }

    /// Release `module`: the dependencies whose release edge is due, those
    /// it lists that no module still held lists, and whether it was the
    /// last held module.
    pub fn release(&mut self, module: T::Module) -> Released<T::Dependency> {
        if !self.modules.contains(module) {
            return Released::NotHeld;
        }
        let rest = self.modules.without(Set::of(module));
        let edges = T::dependencies(module).without(Self::listed_by(rest));
        self.modules = rest;
        if rest.is_empty() {
            Released::Last { edges }
        } else {
            Released::Held { edges }
        }
    }
}

#[cfg(test)]
mod tests;
