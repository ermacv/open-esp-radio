//! Chip-neutral modem clock accounting.
//!
//! Ported from ESP-IDF `7b9cc1ac79f865983f59bb8ff3ff43eb74ff1dbe`
//! `components/esp_hw_support/modem/modem_clock.c` (Copyright Espressif
//! Systems (Shanghai) Co Ltd, Apache-2.0) and modified by Vladislav
//! Ermachenkov; see `NOTICE`.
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
//! Source: ESP-IDF `components/esp_hw_support/modem/modem_clock.c`
//! (`config_wrapper`, `modem_clock_device_control`), shared by every chip.
//! Each chip supplies its device order and module dependency sets, from its
//! `modem/port/<chip>/modem_clock_impl.c` and the device order of
//! `modem/include/modem/modem_clock_impl.h`, as a [`ModemClockDependency`]
//! table and a [`ModemClockModule`] list, and performs each edge through
//! [`execution`].
//!
//! The modem's power state (the chip's ICG code and maps) is the edge of
//! "any holder": the set leaving empty publishes it, and the set reaching
//! empty writes back what that publication found.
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
        clippy::arithmetic_side_effects
    )
)]

#[cfg(test)]
extern crate std;

/// Physical execution over a chip register port.
pub mod execution;

use core::{fmt, marker::PhantomData};

/// Most dependencies one chip table may name.
pub const DEPENDENCY_CAPACITY: usize = 32;

/// A bit position within the fixed dependency capacity.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DependencyIndex(u8);

impl DependencyIndex {
    /// A fixed position checked when this constructor is monomorphized.
    ///
    /// ```compile_fail
    /// use oer_chips_family_radio_modem_clock::DependencyIndex;
    /// let _ = DependencyIndex::constant::<32>();
    /// ```
    pub const fn constant<const INDEX: u8>() -> Self {
        const {
            if (INDEX as usize) >= DEPENDENCY_CAPACITY {
                panic!("dependency index exceeds capacity")
            }
        }
        Self(INDEX)
    }

    pub const fn get(self) -> usize {
        self.0 as usize
    }

    const fn bit(self) -> u32 {
        1 << self.0
    }
}

/// One chip's modem clock dependencies, in the vendor device order.
///
/// The chip proves at build time that every `index` equals its position in
/// [`Self::LOW_BIT_FIRST`].
pub trait ModemClockDependency: Copy + Eq + fmt::Debug + 'static {
    /// Every dependency, lowest vendor device first; at most
    /// [`DEPENDENCY_CAPACITY`].
    const LOW_BIT_FIRST: &'static [Self];

    /// Position of `self` in [`Self::LOW_BIT_FIRST`].
    fn index(self) -> DependencyIndex;
}

/// One module's dependency membership. No raw mask crosses the crate
/// boundary.
pub struct DependencySet<D> {
    mask: u32,
    _dependency: PhantomData<fn() -> D>,
}

impl<D> Clone for DependencySet<D> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<D> Copy for DependencySet<D> {}

impl<D> PartialEq for DependencySet<D> {
    fn eq(&self, other: &Self) -> bool {
        self.mask == other.mask
    }
}

impl<D> Eq for DependencySet<D> {}

impl<D: ModemClockDependency> fmt::Debug for DependencySet<D> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_set().entries(self.low_bit_first()).finish()
    }
}

impl<D: ModemClockDependency> DependencySet<D> {
    const EMPTY: Self = Self {
        mask: 0,
        _dependency: PhantomData,
    };

    /// The set of `dependencies`.
    pub fn of(dependencies: &[D]) -> Self {
        Self::of_iter(dependencies.iter().copied())
    }

    /// A set from chip profile values mapped into the dependency port.
    pub fn of_iter(dependencies: impl IntoIterator<Item = D>) -> Self {
        let mut set = Self::EMPTY;
        for dependency in dependencies {
            set.insert(dependency);
        }
        set
    }

    pub fn contains(self, dependency: D) -> bool {
        self.mask & dependency.index().bit() != 0
    }

    fn insert(&mut self, dependency: D) {
        self.mask |= dependency.index().bit();
    }

    const fn union(self, other: Self) -> Self {
        Self {
            mask: self.mask | other.mask,
            _dependency: PhantomData,
        }
    }

    const fn without(self, other: Self) -> Self {
        Self {
            mask: self.mask & !other.mask,
            _dependency: PhantomData,
        }
    }

    /// The members, lowest vendor device first.
    pub fn low_bit_first(self) -> impl Iterator<Item = D> {
        D::LOW_BIT_FIRST
            .iter()
            .copied()
            .filter(move |dependency| self.contains(*dependency))
    }
}

/// Most modules one chip list may name.
pub const MODULE_CAPACITY: usize = 32;

/// A bit position within the fixed module capacity.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ModuleIndex(u8);

impl ModuleIndex {
    /// A fixed position checked when this constructor is monomorphized.
    ///
    /// ```compile_fail
    /// use oer_chips_family_radio_modem_clock::ModuleIndex;
    /// let _ = ModuleIndex::constant::<32>();
    /// ```
    pub const fn constant<const INDEX: u8>() -> Self {
        const {
            if (INDEX as usize) >= MODULE_CAPACITY {
                panic!("module index exceeds capacity")
            }
        }
        Self(INDEX)
    }

    pub const fn get(self) -> usize {
        self.0 as usize
    }

    const fn bit(self) -> u32 {
        1 << self.0
    }
}

/// One chip's radio modules, each with its dependency set.
///
/// The chip proves at build time that every `index` equals its position in
/// [`Self::ALL`].
pub trait ModemClockModule: Copy + Eq + fmt::Debug + 'static {
    /// The chip's dependency table.
    type Dependency: ModemClockDependency;
    /// Every module; at most [`MODULE_CAPACITY`].
    const ALL: &'static [Self];
    /// Position of `self` in [`Self::ALL`].
    fn index(self) -> ModuleIndex;
    /// The module's dependencies.
    fn dependencies(self) -> DependencySet<Self::Dependency>;
}

/// The held modules, a place for each, never empty, and what the
/// publication of the modem's power state found when the set left empty.
#[derive(Clone, Copy)]
struct Held<B> {
    modules: u32,
    found: B,
}

/// The modules each of a chip's radio modules holds, and the edge of "any
/// holder".
///
/// While any module is held, the accounting keeps what the first hold's
/// publication of the modem's power state found (`B`), for the last
/// release to write back.
pub struct ModemClocks<M, B> {
    held: Holding<B>,
    _module: PhantomData<fn() -> M>,
}

/// No module held, or the held ones and what the publication found.
#[derive(Clone, Copy)]
enum Holding<B> {
    Idle,
    Held(Held<B>),
}

impl<M: ModemClockModule, B: Copy> Default for ModemClocks<M, B> {
    fn default() -> Self {
        Self::new()
    }
}

impl<M: ModemClockModule, B: Copy> ModemClocks<M, B> {
    /// No module held.
    pub const fn new() -> Self {
        Self {
            held: Holding::Idle,
            _module: PhantomData,
        }
    }

    const fn modules(&self) -> u32 {
        match self.held {
            Holding::Idle => 0,
            Holding::Held(Held { modules, .. }) => modules,
        }
    }

    /// Whether `module` is held.
    pub fn holds(&self, module: M) -> bool {
        self.modules() & module.index().bit() != 0
    }

    /// Whether a held module lists `dependency`: whether its edge is on.
    pub fn on(&self, dependency: M::Dependency) -> bool {
        self.listed_by(self.modules()).contains(dependency)
    }

    /// The dependencies the modules of `modules` list.
    fn listed_by(&self, modules: u32) -> DependencySet<M::Dependency> {
        M::ALL
            .iter()
            .filter(|module| modules & module.index().bit() != 0)
            .fold(DependencySet::EMPTY, |listed, module| {
                listed.union(module.dependencies())
            })
    }

    /// Hold `module`: the dependencies whose acquire edge is due, those it
    /// lists that no other held module lists. The first hold of anything
    /// publishes the modem's power state first (`publish`, which returns what
    /// it found). A module already held changes nothing and has no edge.
    pub fn acquire(
        &mut self,
        module: M,
        publish: impl FnOnce() -> B,
    ) -> DependencySet<M::Dependency> {
        let bit = module.index().bit();
        let (modules, found) = match self.held {
            Holding::Held(Held { modules, .. }) if modules & bit != 0 => {
                return DependencySet::EMPTY;
            }
            Holding::Held(Held { modules, found }) => (modules, found),
            Holding::Idle => (0, publish()),
        };
        let edges = module.dependencies().without(self.listed_by(modules));
        self.held = Holding::Held(Held {
            modules: modules | bit,
            found,
        });
        edges
    }

    /// Release `module`: the dependencies whose release edge is due, those
    /// it lists that no module still held lists, and, when it was the last
    /// held module, what the first hold's publication found, to write back.
    /// A module not held changes nothing and has no edge.
    pub fn release(&mut self, module: M) -> (DependencySet<M::Dependency>, Option<B>) {
        let bit = module.index().bit();
        let Holding::Held(Held { modules, found }) = self.held else {
            return (DependencySet::EMPTY, None);
        };
        if modules & bit == 0 {
            return (DependencySet::EMPTY, None);
        }
        let rest = modules & !bit;
        let edges = module.dependencies().without(self.listed_by(rest));
        if rest == 0 {
            self.held = Holding::Idle;
            (edges, Some(found))
        } else {
            self.held = Holding::Held(Held {
                modules: rest,
                found,
            });
            (edges, None)
        }
    }
}

#[cfg(test)]
mod tests;
