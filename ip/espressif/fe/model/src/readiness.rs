//! When a measurement of the front end reads ready, for the devices whose word says so: the
//! synthesizer behind a switch, the estimator, the power detector's converter and the measurement of
//! the transmitter's DC offset.

use core::cell::Cell;

use oer_portable_machine_model::{RunInstant, host_idle::HostIdle};
use oer_portable_time_values::Duration;

/// When a measurement reads ready, by the run's time since it began. A device's module says which
/// lengths are known of it; any other is made up for a test.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Readiness {
    /// At its first read, whenever that comes.
    AtFirstRead,
    /// From this long after its beginning on.
    After(Duration),
    /// At its first read for the measurements before this one, counted from 0, and never from it on.
    StuckFrom(u32),
    /// Never: every read finds it busy.
    Never,
    /// Behind this many reads that find it busy, whatever the time. For two runs that wait in loops of
    /// two words, whose reads stand in the record one by one: they are alike where each makes as many. A
    /// loop of one word is a wait in the record, and its device takes a time.
    BusyReads(u32),
}

/// The measurements that a device began.
#[derive(Debug, Default)]
pub(crate) struct Begun {
    /// When the last one began; none before the first.
    at: Cell<Option<RunInstant>>,
    count: Cell<u32>,
    /// The looks at the last one.
    looks: Cell<u32>,
}

impl Begun {
    pub(crate) const fn none() -> Self {
        Self {
            at: Cell::new(None),
            count: Cell::new(0),
            looks: Cell::new(0),
        }
    }

    /// One more, at `now`.
    pub(crate) fn begin(&self, now: RunInstant) {
        self.at.set(Some(now));
        self.count.set(self.count.get().saturating_add(1));
        self.looks.set(0);
    }

    pub(crate) fn count(&self) -> u32 {
        self.count.get()
    }

    /// Whether a read at `now` finds the last one ready, by `readiness`. None begun: not ready.
    pub(crate) fn is_ready(&self, readiness: Readiness, now: RunInstant) -> bool {
        self.at
            .get()
            .is_some_and(|at| self.is_ready_since(readiness, now, at))
    }

    /// The same of what began at `at`, the run's own beginning where none was seen to begin.
    fn is_ready_since(&self, readiness: Readiness, now: RunInstant, at: RunInstant) -> bool {
        let earlier = self.looks.get();
        self.looks.set(earlier.saturating_add(1));
        match readiness {
            Readiness::AtFirstRead => true,
            Readiness::After(length) => HostIdle::AfterEachCommand(length).idle(now, Some(at)),
            Readiness::StuckFrom(stuck) => self.count.get() <= stuck,
            Readiness::Never => false,
            Readiness::BusyReads(busy) => earlier >= busy,
        }
    }

    /// [`Self::is_ready`] of a device that runs before the run does: what it has not begun in the run
    /// began with it.
    pub(crate) fn is_ready_or_was(&self, readiness: Readiness, now: RunInstant) -> bool {
        self.is_ready_since(readiness, now, self.at.get().unwrap_or(RunInstant::EPOCH))
    }
}
