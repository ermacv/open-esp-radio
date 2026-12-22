//! The service's switchable diagnostics (docs/architecture.md, "Switchable
//! network-core diagnostics"): what the hot path's work was, counted only
//! while an image's [`Diagnostics`] says it is on, and switched at runtime.
//!
//! A service without diagnostics has `()`, whose [`Diagnostics::ENABLED`] is
//! `false`: no point asks it anything, and the points leave no code. With
//! one, each turn, and each pass of the wait that takes returns, asks
//! [`Diagnostics::on`] once; off, that is all it costs, beside the checks of
//! that answer at each point. On, the turn counts into its own [`Diagnosis`]
//! on the task's stack, reads the diagnostics' clock at each stage's end, and
//! hands the whole count over once at its end. Nothing the service or the
//! core decides reads any of it.

use core::cell::Cell;
use core::marker::PhantomData;

use oer_protocols_network_core::Count;

/// A reading of the diagnostics' own clock. Its unit is the clock's, which
/// its image chooses (a hart's cycles, for one): it is no instant of the
/// service's clock and none of a second.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Reading(u64);

impl Reading {
    /// The clock's `count`, which may wrap.
    pub const fn new(count: u64) -> Self {
        Self(count)
    }

    /// The span from `earlier` to this.
    #[must_use]
    pub const fn since(self, earlier: Self) -> Ticks {
        Ticks(self.0.wrapping_sub(earlier.0))
    }
}

/// A span of the diagnostics' own clock, in its unit. Sums of it wrap.
#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd)]
pub struct Ticks(u64);

impl Ticks {
    /// `count` of the clock's units.
    pub const fn new(count: u64) -> Self {
        Self(count)
    }

    /// The units, for a record that carries them.
    pub const fn count(self) -> u64 {
        self.0
    }

    /// This span and `more`.
    #[must_use]
    pub const fn plus(self, more: Self) -> Self {
        Self(self.0.wrapping_add(more.0))
    }
}

/// An image's diagnostics of its network service.
pub trait Diagnostics {
    /// Whether these can ever be on; a service asks nothing of ones that
    /// cannot.
    const ENABLED: bool = true;

    /// Whether to count the turn, or the pass of the wait, about to begin:
    /// the one check an off diagnostics costs a turn.
    fn on(&mut self) -> bool;

    /// The diagnostics' own clock. Read only while on: at a turn's start and
    /// at each of its stages' ends, and around a pass's return servicing.
    fn clock(&mut self) -> Reading;

    /// What one turn, or one pass of the wait, counted while on.
    fn add(&mut self, counted: &Diagnosis);
}

/// The diagnostics that count nothing.
impl Diagnostics for () {
    const ENABLED: bool = false;

    #[inline(always)]
    fn on(&mut self) -> bool {
        false
    }

    #[inline(always)]
    fn clock(&mut self) -> Reading {
        Reading::new(0)
    }

    #[inline(always)]
    fn add(&mut self, _counted: &Diagnosis) {}
}

/// The main stages of a turn, in order, and the wait's return servicing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum Stage {
    /// From the turn's start: the port's link, the core's tick and the
    /// sockets' commands.
    Intake,
    /// The returns taken as one batch, and blocks given to waiting sockets.
    Returns,
    /// Received frames taken in.
    Receive,
    /// The port's notices taken.
    Notices,
    /// The producer's offers, and publishing.
    Publish,
    /// Eviction, the delivery of results and datagrams, and the turn's end.
    Settle,
    /// A pass of the wait taking returns, with no turn.
    Waiting,
}

/// The number of [`Stage`]s.
pub const STAGES: usize = Stage::Waiting as usize + 1;

/// What the hot path did while the diagnostics were on. Each count wraps.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Diagnosis {
    /// Turns counted: the stages' time is theirs.
    pub turns: u32,
    /// Running places the readiness walks visited, ready or not.
    pub walked: u32,
    /// Ends the sockets' and the producer's ended chains told.
    pub told: u32,
    /// Return servicing that took something, in turns and passes of the
    /// wait: its batches, the blocks they brought home, and the receive
    /// loans they gave back to the pool's account.
    pub return_batches: u32,
    pub blocks_returned: u32,
    pub credits_restored: u32,
    /// Lending refusals for want of credit (`NotLent::NoCredit`), and summed
    /// over them the receive loans out of the pool's account at the
    /// refusal, and the lent buffers back with their port whose loans the
    /// service had not yet taken back, read right after the refusal's frame.
    pub no_credit: u32,
    pub no_credit_loans: u32,
    pub no_credit_unreturned: u32,
    /// Frames the core built whole in the port's slot.
    pub materialised: u32,
    /// The diagnostics' clock spent in each [`Stage`].
    pub stage_ticks: [Ticks; STAGES],
}

impl Diagnosis {
    /// Add `other`'s counts to these, each wrapping.
    pub fn accumulate(&mut self, other: &Self) {
        let Self {
            turns,
            walked,
            told,
            return_batches,
            blocks_returned,
            credits_restored,
            no_credit,
            no_credit_loans,
            no_credit_unreturned,
            materialised,
            stage_ticks,
        } = self;
        for (count, more) in [
            (turns, other.turns),
            (walked, other.walked),
            (told, other.told),
            (return_batches, other.return_batches),
            (blocks_returned, other.blocks_returned),
            (credits_restored, other.credits_restored),
            (no_credit, other.no_credit),
            (no_credit_loans, other.no_credit_loans),
            (no_credit_unreturned, other.no_credit_unreturned),
            (materialised, other.materialised),
        ] {
            *count = count.wrapping_add(more);
        }
        for (ticks, more) in stage_ticks.iter_mut().zip(other.stage_ticks) {
            *ticks = ticks.plus(more);
        }
    }

    /// The clock spent in `stage`.
    #[must_use]
    pub fn ticks(&self, stage: Stage) -> Ticks {
        self.stage_ticks
            .get(usize::from(stage as u8))
            .copied()
            .unwrap_or(Ticks::new(0))
    }
}

/// Whether a tally counts.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Counting {
    Off,
    On,
}

/// What the core counts of a turn or a pass, while it is on.
pub(crate) struct Steps<D> {
    on: bool,
    walked: Cell<u32>,
    told: Cell<u32>,
    materialised: Cell<u32>,
    no_credit: Cell<u32>,
    loans: Cell<u32>,
    /// Refusals for want of credit whose unreturned loans are not yet read.
    unread: Cell<u32>,
    diagnostics: PhantomData<fn() -> D>,
}

fn bump(cell: &Cell<u32>, by: u32) {
    cell.set(cell.get().wrapping_add(by));
}

impl<D: Diagnostics> Count for Steps<D> {
    const ENABLED: bool = D::ENABLED;

    #[inline(always)]
    fn on(&self) -> bool {
        self.on
    }

    fn walked(&self) {
        bump(&self.walked, 1);
    }

    fn told(&self) {
        bump(&self.told, 1);
    }

    fn materialised(&self) {
        bump(&self.materialised, 1);
    }

    fn no_credit(&self, loans: usize) {
        bump(&self.no_credit, 1);
        bump(&self.unread, 1);
        bump(&self.loans, u32::try_from(loans).unwrap_or(u32::MAX));
    }
}

/// One turn's or one pass's count, on the network task's stack.
pub(crate) struct Tally<D> {
    steps: Steps<D>,
    counts: Diagnosis,
    /// The clock at the last stage's end.
    last: Reading,
}

impl<D: Diagnostics> Tally<D> {
    const fn new(counting: Counting, last: Reading) -> Self {
        Self {
            steps: Steps {
                on: matches!(counting, Counting::On),
                walked: Cell::new(0),
                told: Cell::new(0),
                materialised: Cell::new(0),
                no_credit: Cell::new(0),
                loans: Cell::new(0),
                unread: Cell::new(0),
                diagnostics: PhantomData,
            },
            counts: Diagnosis {
                turns: 0,
                walked: 0,
                told: 0,
                return_batches: 0,
                blocks_returned: 0,
                credits_restored: 0,
                no_credit: 0,
                no_credit_loans: 0,
                no_credit_unreturned: 0,
                materialised: 0,
                stage_ticks: [Ticks::new(0); STAGES],
            },
            last,
        }
    }

    /// A tally that counts nothing, where no turn or pass counts.
    pub(crate) const fn off() -> Self {
        Self::new(Counting::Off, Reading::new(0))
    }

    /// The tally of a pass that may count, as `diagnostics` say now: a
    /// turn's or a wait's pass's.
    #[inline(always)]
    pub(crate) fn begin(diagnostics: &mut D) -> Self {
        if D::ENABLED && diagnostics.on() {
            Self::new(Counting::On, diagnostics.clock())
        } else {
            Self::off()
        }
    }

    /// The tally of a turn, which counts the turn itself.
    #[inline(always)]
    pub(crate) fn turn(diagnostics: &mut D) -> Self {
        let mut tally = Self::begin(diagnostics);
        tally.note(|counts| counts.turns = 1);
        tally
    }

    /// Whether it counts.
    #[inline(always)]
    pub(crate) const fn on(&self) -> bool {
        D::ENABLED && self.steps.on
    }

    /// What the core counts into.
    #[inline(always)]
    pub(crate) const fn steps(&self) -> &Steps<D> {
        &self.steps
    }

    /// Count with `note`, while on.
    #[inline(always)]
    pub(crate) fn note(&mut self, note: impl FnOnce(&mut Diagnosis)) {
        if self.on() {
            note(&mut self.counts);
        }
    }

    /// The refusals for want of credit since the last read, with the lent
    /// buffers back but not yet taken back that `unreturned` reads, once for
    /// all of them.
    #[inline(always)]
    pub(crate) fn read_unreturned(&mut self, unreturned: impl FnOnce() -> u32) {
        if self.on() {
            let unread = self.steps.unread.replace(0);
            if unread != 0 {
                let more = unreturned().saturating_mul(unread);
                self.counts.no_credit_unreturned =
                    self.counts.no_credit_unreturned.wrapping_add(more);
            }
        }
    }

    /// `stage` ended now, by `diagnostics`' clock.
    #[inline(always)]
    pub(crate) fn stage(&mut self, stage: Stage, diagnostics: &mut D) {
        if self.on() {
            let now = diagnostics.clock();
            if let Some(ticks) = self.counts.stage_ticks.get_mut(usize::from(stage as u8)) {
                *ticks = ticks.plus(now.since(self.last));
            }
            self.last = now;
        }
    }

    /// Hand what it counted to `diagnostics`, while on.
    #[inline(always)]
    pub(crate) fn end(self, diagnostics: &mut D) {
        if self.on() {
            let Self {
                steps, mut counts, ..
            } = self;
            counts.walked = steps.walked.get();
            counts.told = steps.told.get();
            counts.materialised = steps.materialised.get();
            counts.no_credit = steps.no_credit.get();
            counts.no_credit_loans = steps.loans.get();
            diagnostics.add(&counts);
        }
    }
}
