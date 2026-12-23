//! Diagnostics for a reader on the service's own executor.
//!
//! A turn, and a pass of the wait, hands its whole count over before the service
//! next lets another task run. So whatever that task reads is complete, and an
//! ordinary call reads it: no question waits for a turn, which a service with
//! nothing to do would not take. Neither end leaves the executor.

use core::cell::Cell;

use super::{Diagnosis, Diagnostics, Reading};

/// The clock of an image's counts: a type, so that a static can name the
/// service that reads it.
pub trait ReadingClock {
    /// Its count now.
    fn reading(&mut self) -> Reading;
}

/// Whether something counts.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Counting {
    #[default]
    Off,
    On,
}

/// An image's counts of its network service, off until its reader says on.
#[derive(Default)]
pub struct Counters {
    counting: Cell<Counting>,
    counted: Cell<Diagnosis>,
}

impl Counters {
    /// Off, with nothing counted.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            counting: Cell::new(Counting::Off),
            counted: Cell::new(Diagnosis::NONE),
        }
    }

    /// What the service counts with ([`Service::with_diagnostics`]), reading
    /// `clock` while on, and what the image reads.
    ///
    /// [`Service::with_diagnostics`]: crate::Service::with_diagnostics
    ///
    /// Neither leaves the executor of both:
    ///
    /// ```compile_fail,E0277
    /// fn leaves<T: Send>(_: T) {}
    /// let mut counters = oer_protocols_network_runtime::Counters::new();
    /// struct Still;
    /// impl oer_protocols_network_runtime::ReadingClock for Still {
    ///     fn reading(&mut self) -> oer_protocols_network_runtime::Reading {
    ///         oer_protocols_network_runtime::Reading::new(0)
    ///     }
    /// }
    /// let (_counts, reader) = counters.split(Still);
    /// leaves(reader);
    /// ```
    pub fn split<C: ReadingClock>(&mut self, clock: C) -> (Counts<'_, C>, CountsReader<'_>) {
        let counters = &*self;
        (Counts { counters, clock }, CountsReader { counters })
    }
}

/// The service's end of [`Counters`], with the image's clock.
pub struct Counts<'a, C> {
    counters: &'a Counters,
    clock: C,
}

impl<C: ReadingClock> Diagnostics for Counts<'_, C> {
    fn on(&mut self) -> bool {
        self.counters.counting.get() == Counting::On
    }

    fn clock(&mut self) -> Reading {
        self.clock.reading()
    }

    fn add(&mut self, counted: &Diagnosis) {
        let mut all = self.counters.counted.get();
        all.accumulate(counted);
        self.counters.counted.set(all);
    }
}

/// The image's end of [`Counters`].
pub struct CountsReader<'a> {
    counters: &'a Counters,
}

impl CountsReader<'_> {
    /// Count or not, from the service's next turn or pass on. What was counted
    /// stays until it is taken.
    pub fn switch(&self, to: Counting) {
        self.counters.counting.set(to);
    }

    /// What was counted since this was last taken: whole turns and passes.
    #[must_use = "what is taken is counted no more"]
    pub fn take(&self) -> Diagnosis {
        self.counters.counted.replace(Diagnosis::NONE)
    }
}
