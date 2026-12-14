//! Searches for the minimum of a measured curve, replayed on the host.
//!
//! A calibration moves a code word of two components and reads a power
//! that is least where the word is right. Each search here asks a
//! [`Measure`] for the power at the words it chooses and answers a word;
//! [`Counted`] counts what it asked. The searches:
//!
//! - [`step`]: the step scan, the reference. For each component in turn
//!   two prechecks narrow the steps up and down, a scan walks up and then
//!   down one code at a time until the power leaves the minimum's band,
//!   and the result is the middle of the band.
//! - [`parabola`]: three or five points about the start, the vertex of the
//!   parabola through them, refined once about the vertex at half the
//!   spacing.
//! - [`golden`]: a golden-section search over the step scan's reach.
//!
//! Each starts from a word: the bounds' middle, cold, or the last pass's
//! result, warm. [`synthetic`] gives quadratic curves with noise, and
//! [`compare`] runs every search over them many times. [`rx`] replays the
//! receive DC search from a board's record. The crate names no
//! chip and no source of the curves: a curve is what [`Measure`] answers.

#![forbid(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::unreachable,
        reason = "test code: what the in-tests options of clippy.toml do not cover"
    )
)]

pub mod board;
pub mod compare;
pub mod dense;
pub mod golden;
pub mod parabola;
pub mod record;
pub mod replay;
pub mod rx;
pub mod spacing;
pub mod step;
pub mod synthetic;

/// A code of one component: what a search moves.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Code(u16);

impl Code {
    pub const fn new(code: u16) -> Self {
        Self(code)
    }

    pub const fn get(self) -> u16 {
        self.0
    }
}

/// A reading of the power a search minimises, on the estimator's scale; a
/// reading's noise is on the same scale.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Reading(u16);

impl Reading {
    pub const fn new(reading: u16) -> Self {
        Self(reading)
    }

    pub const fn get(self) -> u16 {
        self.0
    }
}

/// A code word: its two components, searched one after the other.
pub type Word = [u16; 2];

/// One of a word's two components.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Component {
    First,
    Second,
}

impl Component {
    /// Both, in the order a search takes them.
    pub const BOTH: [Self; 2] = [Self::First, Self::Second];

    /// This component of `word`.
    pub const fn of(self, word: Word) -> u16 {
        let [first, second] = word;
        match self {
            Self::First => first,
            Self::Second => second,
        }
    }

    /// `word` with this component `value`.
    pub const fn with(self, word: Word, value: u16) -> Word {
        let [first, second] = word;
        match self {
            Self::First => [value, second],
            Self::Second => [first, value],
        }
    }
}

/// The power read at a word, as a search averages it, while the search
/// moves `component`.
pub trait Measure {
    fn measure(&mut self, component: Component, word: Word) -> u16;
}

/// A measurement that counts what is asked of it.
pub struct Counted<'m, M> {
    measure: &'m mut M,
    pub measurements: u32,
}

impl<'m, M: Measure> Counted<'m, M> {
    pub fn new(measure: &'m mut M) -> Self {
        Self {
            measure,
            measurements: 0,
        }
    }
}

impl<M: Measure> Measure for Counted<'_, M> {
    fn measure(&mut self, component: Component, word: Word) -> u16 {
        self.measurements = self.measurements.saturating_add(1);
        self.measure.measure(component, word)
    }
}

/// A search: the word it answers from a start, over `measure`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Search {
    /// The step scan ([`step::scan`]).
    Step,
    /// A parabola through `points` (3 or 5) points ([`parabola::search`]).
    Parabola { points: parabola::Points },
    /// A golden-section search over `reach` each way ([`golden::search`]).
    Golden { reach: u16 },
}

impl Search {
    /// The word this search answers from `start`.
    pub fn run(self, measure: &mut impl Measure, start: Word) -> Word {
        match self {
            Self::Step => step::scan(measure, start),
            Self::Parabola { points } => parabola::search(measure, start, points),
            Self::Golden { reach } => golden::search(measure, start, reach),
        }
    }
}
