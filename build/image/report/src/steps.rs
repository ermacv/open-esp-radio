//! The time each step of an image build took: each compile by cargo's own
//! figure, each link and the stack analysis after it, each check by its
//! name, the encoding and the writing of the reports and the record.
//!
//! The times are the record's alone: no text report prints them, and a
//! comparison of two records for equality leaves them out. Each step's time
//! is measured with a clock its caller passes ([`Clock`]); the build passes
//! the host's monotonic clock, a test its own.

use serde::{Deserialize, Serialize};
use std::time::Duration;

/// A clock: the time since an origin of its own.
pub type Clock<'c> = &'c (dyn Fn() -> Duration + Sync);

/// One step of the build and the time it took.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    pub name: String,
    pub took: Duration,
}

/// Steps measured one after another: each one's time is the clock's from
/// the end of the one before (or from the start) to its own end.
pub struct Laps<'c> {
    clock: Clock<'c>,
    last: Duration,
    steps: Vec<Step>,
}

impl<'c> Laps<'c> {
    /// Laps that start now, by `clock`.
    pub fn start(clock: Clock<'c>) -> Self {
        Self {
            last: clock(),
            clock,
            steps: Vec::new(),
        }
    }

    /// The step `name` ends now.
    pub fn lap(&mut self, name: impl Into<String>) {
        let now = (self.clock)();
        self.steps.push(Step {
            name: name.into(),
            took: now.saturating_sub(self.last),
        });
        self.last = now;
    }

    /// Steps measured elsewhere (a compile by cargo's figure, a link's by
    /// the image linker, the checks' by their own laps), taken as they were
    /// measured, in place of the time since the last lap: the next lap
    /// counts from now.
    pub fn extend(&mut self, steps: impl IntoIterator<Item = Step>) {
        self.steps.extend(steps);
        self.last = (self.clock)();
    }

    /// The steps so far, taken out; the laps go on from the last one.
    pub fn take(&mut self) -> Vec<Step> {
        std::mem::take(&mut self.steps)
    }

    /// The steps, in the order they ended.
    pub fn steps(self) -> Vec<Step> {
        self.steps
    }
}

/// The time cargo says a build took: the figure of its `Finished` line in
/// `lines` (its standard error), `12.34s` or `1m 02s`; none where it
/// printed none.
pub fn cargo_figure(lines: &[String]) -> Option<Duration> {
    let line = lines
        .iter()
        .rev()
        .map(|line| line.trim())
        .find(|line| line.starts_with("Finished "))?;
    let (_, figure) = line.rsplit_once(" in ")?;
    let figure = figure.trim();
    let (minutes, seconds) = match figure.split_once("m ") {
        Some((minutes, seconds)) => (minutes.parse::<u64>().ok()?, seconds),
        None => (0, figure),
    };
    let seconds = seconds.strip_suffix('s')?;
    let (whole, fraction) = seconds.split_once('.').unwrap_or((seconds, ""));
    let whole = whole.parse::<u64>().ok()?;
    // Cargo prints at most two decimals; more are read as given.
    let digits = u32::try_from(fraction.len()).ok()?;
    let fraction = if fraction.is_empty() {
        0
    } else {
        fraction.parse::<u64>().ok()?
    };
    let nanos = 10_u64
        .checked_pow(9_u32.checked_sub(digits)?)?
        .checked_mul(fraction)?;
    Duration::from_secs(minutes.checked_mul(60)?.checked_add(whole)?)
        .checked_add(Duration::from_nanos(nanos))
}

#[cfg(test)]
mod tests;
