//! Chip-neutral modem clock accounting.
//!
//! Ported from ESP-IDF `7b9cc1ac79f865983f59bb8ff3ff43eb74ff1dbe`
//! `components/esp_hw_support/modem/modem_clock.c` (Copyright Espressif
//! Systems (Shanghai) Co Ltd, Apache-2.0) and modified by Vladislav
//! Ermachenkov; see `NOTICE`.
//!
//! Every radio module (Wi-Fi, the PHY, its calibration, ...) requests a
//! fixed set of modem clock dependencies. Each dependency has one count of
//! its holders. Both an acquire and a release visit a module's dependencies
//! from the lowest vendor device to the highest. A physical acquire edge is
//! due only when a count goes from zero to one, a release edge only when it
//! goes from one to zero. Two vendor exceptions are reproduced exactly:
//!
//! - a dependency that is not [refcounted](ModemClockDependency::refcounted)
//!   has its edge at every module acquire and release, because the vendor
//!   keeps that count in another owner (the analog-I2C master clock);
//! - while Wi-Fi is [initialized](WifiInitialization::Initialized), the
//!   dependencies [retained](ModemClockDependency::retained_while_wifi_initialized)
//!   for it keep their hardware enabled: their one-to-zero transitions have
//!   no edge, and a later zero-to-one transition enables them again.
//!
//! Source: ESP-IDF `components/esp_hw_support/modem/modem_clock.c`
//! (`config_wrapper`, `modem_clock_device_control`,
//! `modem_clock_configure_wifi_status`), shared by every chip. Each chip
//! supplies its device order and module dependency sets, from its
//! `modem/port/<chip>/modem_clock_impl.c` and the device order of
//! `modem/include/modem/modem_clock_impl.h`, as a [`ModemClockDependency`]
//! table, and performs each edge through [`execution`].
//!
//! The modem's power state (the chip's ICG code and maps) is the edge of
//! "any holder": the first hold of anything publishes it, and the last
//! release of everything writes back what that publication found.
//!
//! The accounting cannot refuse. A module's hold is its owner's token, one a
//! module, so a release always follows its acquire; the chip proves at
//! build time that no dependency has more holders than a count holds
//! ([`holders_fit`]). This crate performs no MMIO.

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

    /// Whether this accounting keeps the dependency's count for its edges.
    /// Otherwise the vendor keeps it in another owner and every request has
    /// its edge.
    fn refcounted(self) -> bool;

    /// Whether the hardware stays enabled while Wi-Fi is initialized.
    fn retained_while_wifi_initialized(self) -> bool;
}

/// Whether every one of `holders`' counts fits a dependency's count: the
/// chip's build-time bound, over the number of holders it computes for each
/// dependency.
pub const fn holders_fit(holders: &[u16]) -> bool {
    let mut rest = holders;
    while let Some((&count, tail)) = rest.split_first() {
        if count > u8::MAX as u16 {
            return false;
        }
        rest = tail;
    }
    true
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

    /// The members, lowest vendor device first.
    pub fn low_bit_first(self) -> impl Iterator<Item = D> {
        D::LOW_BIT_FIRST
            .iter()
            .copied()
            .filter(move |dependency| self.contains(*dependency))
    }
}

/// Whether Wi-Fi is initialized: `modem_clock_configure_wifi_status` after
/// `esp_wifi_init` and in `esp_wifi_deinit`.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum WifiInitialization {
    /// Not initialized: every last release has its edge.
    #[default]
    Uninitialized,
    /// Initialized: the retained dependencies stay enabled.
    Initialized,
}

/// Each dependency's holders, and whether Wi-Fi is initialized.
///
/// While any dependency has a holder, the counts keep what the first hold's
/// publication of the modem's power state found (`B`), for the last
/// release to write back: the edge of "any holder".
pub struct ModemClockCounts<D, B> {
    holding: Holding<B>,
    wifi: WifiInitialization,
    _dependency: PhantomData<fn() -> D>,
}

/// No holder, or the holders' counts and what the publication found.
#[derive(Clone, Copy)]
enum Holding<B> {
    Idle,
    Held {
        counts: [u8; DEPENDENCY_CAPACITY],
        found: B,
    },
}

/// What a release leaves: holders still, or none, with what the first
/// hold's publication found, to write back.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Released<B> {
    /// Some dependency still has a holder.
    Held,
    /// The last holder left: write `found` back.
    Last(B),
}

impl<D: ModemClockDependency, B: Copy> Default for ModemClockCounts<D, B> {
    fn default() -> Self {
        Self::new()
    }
}

impl<D: ModemClockDependency, B: Copy> ModemClockCounts<D, B> {
    /// No holder of any dependency, Wi-Fi not initialized.
    pub const fn new() -> Self {
        Self {
            holding: Holding::Idle,
            wifi: WifiInitialization::Uninitialized,
            _dependency: PhantomData,
        }
    }

    /// Record whether Wi-Fi is initialized.
    pub const fn set_wifi_initialized(&mut self, wifi: WifiInitialization) {
        self.wifi = wifi;
    }

    /// The holders of `dependency`.
    pub fn holders(&self, dependency: D) -> u8 {
        match &self.holding {
            Holding::Idle => 0,
            Holding::Held { counts, .. } => D::LOW_BIT_FIRST
                .iter()
                .zip(counts.iter())
                .find(|(listed, _)| **listed == dependency)
                .map_or(0, |(_, count)| *count),
        }
    }

    /// Count one more holder of each of `dependencies`: the dependencies
    /// whose acquire edge is due. The first hold of anything publishes the
    /// modem's power state first (`publish`, which returns what it found).
    pub fn acquire(
        &mut self,
        dependencies: DependencySet<D>,
        publish: impl FnOnce() -> B,
    ) -> DependencySet<D> {
        if let Holding::Idle = self.holding {
            self.holding = Holding::Held {
                counts: [0; DEPENDENCY_CAPACITY],
                found: publish(),
            };
        }
        let mut edges = DependencySet::EMPTY;
        if let Holding::Held { counts, .. } = &mut self.holding {
            for (&dependency, count) in D::LOW_BIT_FIRST.iter().zip(counts.iter_mut()) {
                if dependencies.contains(dependency) {
                    if !dependency.refcounted() || *count == 0 {
                        edges.insert(dependency);
                    }
                    // The chip's build-time bound (`holders_fit`) counts every
                    // module that lists this dependency, one hold a module: no
                    // wrap.
                    *count = count.wrapping_add(1);
                }
            }
        }
        edges
    }

    /// Count one holder fewer of each of `dependencies`, which its
    /// module's token proves held: the dependencies whose release edge is
    /// due, and whether that was the last holder of anything.
    pub fn release(&mut self, dependencies: DependencySet<D>) -> (DependencySet<D>, Released<B>) {
        let mut edges = DependencySet::EMPTY;
        let retain = self.wifi == WifiInitialization::Initialized;
        let Holding::Held { counts, found } = &mut self.holding else {
            // No holder: a release has no token to prove one.
            return (edges, Released::Held);
        };
        for (&dependency, count) in D::LOW_BIT_FIRST.iter().zip(counts.iter_mut()) {
            if dependencies.contains(dependency) {
                let last = !dependency.refcounted() || *count == 1;
                if last && !(retain && dependency.retained_while_wifi_initialized()) {
                    edges.insert(dependency);
                }
                // The module's token proves its acquire counted this
                // dependency: no wrap.
                *count = count.wrapping_sub(1);
            }
        }
        if counts.iter().all(|count| *count == 0) {
            let found = *found;
            self.holding = Holding::Idle;
            (edges, Released::Last(found))
        } else {
            (edges, Released::Held)
        }
    }
}

#[cfg(test)]
mod tests;
