//! A trial's arithmetic, apart from the hardware: the expected cycle of a
//! target counted from the reference alarm, a cycle against another as a
//! signed offset, and the alarms a window saw.

use oer_hil_services_timer_facts::{self as service, Span};
use oer_portable_machine_riscv::HartCycles;
use oer_portable_values_bounded::Index;
use oer_portable_values_counter::{Reading, SignedTicks, Ticks};

/// Where the hart's cycle counter stood.
pub(crate) type Cycle = Reading<HartCycles>;
/// The boot's rate of it.
pub(crate) type Rate = service::Rate<HartCycles>;
/// A span of it.
pub(crate) type Cycles = Ticks<HartCycles>;

/// `span` as a distance on the wrapping counter: none where it is half the counter's width or
/// longer, since [`before`] would take what lies so far for what is past.
pub(crate) fn distance(span: Ticks<HartCycles, u64>) -> Option<Cycles> {
    span.narrow()
        .filter(|span| span.count() <= i32::MAX.cast_unsigned())
}

/// The cycle `span` after the reference alarm seen at `reference`, where it is a [`distance`].
pub(crate) fn expected(rate: Rate, reference: Cycle, span: Span) -> Option<Cycle> {
    Some(reference.after(distance(rate.cycles_of(span))?))
}

/// Whether `now` lies before `until` on the wrapping counter, the two less
/// than half its width apart.
pub(crate) fn before(now: Cycle, until: Cycle) -> bool {
    now.from(until) < SignedTicks::new(0)
}

/// The alarms one window saw: their count and the cycles of the first two.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Seen {
    pub(crate) count: u8,
    pub(crate) first: Option<Cycle>,
    pub(crate) second: Option<Cycle>,
}

impl Seen {
    pub(crate) const NONE: Self = Self {
        count: 0,
        first: None,
        second: None,
    };

    /// The window with one more alarm, seen at `cycle`.
    #[must_use]
    pub(crate) const fn with(self, cycle: Cycle) -> Self {
        Self {
            count: self.count.saturating_add(1),
            first: match self.first {
                Some(first) => Some(first),
                None => Some(cycle),
            },
            second: match (self.first, self.second) {
                (Some(_), None) => Some(cycle),
                (_, second) => second,
            },
        }
    }

    /// The tally's bin: no alarm, one, more than one.
    pub(crate) const fn bin(self) -> Index<3> {
        match self.count {
            0 => Index::constant::<0>(),
            1 => Index::constant::<1>(),
            _ => Index::constant::<2>(),
        }
    }
}

/// How a window's first two alarms lie against the `expected` cycle:
/// whether one came more than `tolerance` cycles early, and the deviation
/// of the first within `tolerance` of it.
pub(crate) fn classify(
    seen: Seen,
    expected: Cycle,
    tolerance: Cycles,
) -> (bool, Option<SignedTicks<HartCycles>>) {
    let tolerance = i64::from(tolerance.count());
    let deviations = [seen.first, seen.second]
        .into_iter()
        .flatten()
        .map(|cycle| cycle.from(expected));
    let mut early = false;
    let mut on_time = None;
    for deviation in deviations {
        let wide = i64::from(deviation.count());
        if wide < tolerance.saturating_neg() {
            early = true;
        } else if wide <= tolerance && on_time.is_none() {
            on_time = Some(deviation);
        } else {
            // A late deviation, or one after the first on time, changes neither.
        }
    }
    (early, on_time)
}

#[cfg(test)]
mod tests;
