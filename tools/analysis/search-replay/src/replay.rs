//! Searches replayed over a record's scans.
//!
//! - [`check`]: the step scan replayed in the record's order. Each
//!   measurement it asks must be the record's next point of its
//!   component, and it must ask every point; its answer is then the
//!   reference's result on that scan. This is the program's check: a
//!   model of the scan that asked another code would replay another
//!   search.
//! - [`Lookup`]: any search answered by the record: at a recorded code the
//!   mean of its readings, elsewhere the parabola fitted to the
//!   component's recorded points by least squares, counted as modelled.
//!   The step scan measures nothing nearer its start than its first steps,
//!   so a search that probes there is answered by the model.
//! - [`noise`]: the spread of one reading, from the codes the record read
//!   twice within a scan.

use std::collections::BTreeMap;

use crate::record::Scan;
use crate::{Code, Component, Measure, Reading, Word, step};

/// Where the step scan replayed in the record's order left it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Mismatch {
    pub component: Component,
    /// The index of the component's point.
    pub at: usize,
    /// The code the scan asked there; `None` where it asked no more.
    pub asked: Option<u16>,
    /// The code the record holds there; `None` where it holds no more.
    pub recorded: Option<u16>,
}

/// The step scan's result on `scan`, replayed in its order.
///
/// # Errors
///
/// [`Mismatch`]: the scan asked a code the record does not hold next, or
/// fewer or more points than it holds.
pub fn check(scan: &Scan) -> Result<Word, Mismatch> {
    let start = scan.start().ok_or(Mismatch {
        component: Component::First,
        at: 0,
        asked: None,
        recorded: None,
    })?;
    let mut sequence = Sequence {
        scan,
        next: [0, 0],
        mismatch: None,
    };
    let result = step::scan(&mut sequence, start);
    if let Some(mismatch) = sequence.mismatch {
        return Err(mismatch);
    }
    for component in Component::BOTH {
        let at = sequence.at(component);
        if let Some(&(recorded, _)) = scan.of(component).get(at) {
            return Err(Mismatch {
                component,
                at,
                asked: None,
                recorded: Some(recorded),
            });
        }
    }
    Ok(result)
}

/// A scan answered in its record's order.
struct Sequence<'s> {
    scan: &'s Scan,
    next: [usize; 2],
    mismatch: Option<Mismatch>,
}

impl Sequence<'_> {
    fn at(&self, component: Component) -> usize {
        let [first, second] = self.next;
        match component {
            Component::First => first,
            Component::Second => second,
        }
    }
}

impl Measure for Sequence<'_> {
    fn measure(&mut self, component: Component, word: Word) -> u16 {
        let at = self.at(component);
        let asked = component.of(word);
        let recorded = self.scan.of(component).get(at).copied();
        let [first, second] = &mut self.next;
        let next = match component {
            Component::First => first,
            Component::Second => second,
        };
        *next = next.saturating_add(1);
        match recorded {
            Some((code, sar)) if code == asked => sar,
            _ => {
                self.mismatch.get_or_insert(Mismatch {
                    component,
                    at,
                    asked: Some(asked),
                    recorded: recorded.map(|(code, _)| code),
                });
                0
            }
        }
    }
}

/// A component's recorded curve: the mean reading at each code read, and
/// the parabola fitted to them.
#[derive(Clone, Debug)]
pub struct Curve {
    readings: BTreeMap<u16, u16>,
    fit: Option<Parabola>,
}

/// `y = (a x^2 + b x + c) / d` for `x` the code less `origin`.
#[derive(Clone, Copy, Debug)]
struct Parabola {
    origin: i128,
    a: i128,
    b: i128,
    c: i128,
    d: i128,
}

impl Curve {
    /// The curve of `points`, each a code and its reading.
    pub fn of(points: &[(u16, u16)]) -> Self {
        let mut sums: BTreeMap<u16, (u32, u32)> = BTreeMap::new();
        for &(code, sar) in points {
            let (total, count) = sums.entry(code).or_default();
            *total = total.saturating_add(u32::from(sar));
            *count = count.saturating_add(1);
        }
        let readings: BTreeMap<u16, u16> = sums
            .into_iter()
            .map(|(code, (total, count))| {
                let mean = total
                    .saturating_add(count / 2)
                    .checked_div(count)
                    .unwrap_or_default();
                (code, u16::try_from(mean).unwrap_or(u16::MAX))
            })
            .collect();
        let fit = Parabola::through(&readings);
        Self { readings, fit }
    }

    /// The reading at `code`, and whether the model gave it.
    pub fn at(&self, code: Code) -> (Reading, Answer) {
        if let Some(&reading) = self.readings.get(&code.get()) {
            return (Reading::new(reading), Answer::Recorded);
        }
        match self.fit {
            Some(fit) => (Reading::new(fit.at(code.get())), Answer::Modelled),
            None => (Reading::new(u16::MAX), Answer::Modelled),
        }
    }

    /// The fitted parabola's value at `code`, in tenths of a reading,
    /// rounded; none without a fit.
    pub fn fitted_tenths(&self, code: Code) -> Option<i64> {
        self.fit.and_then(|fit| fit.at_tenths(code.get()))
    }

    /// Where the fitted parabola is least, in tenths of a code, rounded, if
    /// it opens upward.
    pub fn least_tenths(&self) -> Option<i64> {
        let fit = self.fit?;
        if fit.a == 0 || (fit.a > 0) != (fit.d > 0) {
            return None;
        }
        let offset = divide_rounded(fit.b.checked_neg()?.checked_mul(10)?, fit.a.checked_mul(2)?)?;
        i64::try_from(fit.origin.checked_mul(10)?.checked_add(offset)?).ok()
    }

    /// The code where the fitted parabola is least, if it opens upward.
    pub fn least(&self) -> Option<u16> {
        self.fit.and_then(Parabola::least)
    }
}

/// Where an answer came from.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Answer {
    Recorded,
    Modelled,
}

impl Parabola {
    /// The least-squares parabola through `readings`; none where they do
    /// not determine one.
    fn through(readings: &BTreeMap<u16, u16>) -> Option<Self> {
        let origin = i128::from(*readings.keys().next()?);
        let mut s = [0_i128; 5];
        let mut t = [0_i128; 3];
        for (&code, &reading) in readings {
            let x = i128::from(code).checked_sub(origin)?;
            let y = i128::from(reading);
            let mut power = 1_i128;
            for (index, sum) in s.iter_mut().enumerate() {
                *sum = sum.checked_add(power)?;
                if let Some(term) = t.get_mut(index) {
                    *term = term.checked_add(power.checked_mul(y)?)?;
                }
                power = power.checked_mul(x)?;
            }
        }
        let [s0, s1, s2, s3, s4] = s;
        let [t0, t1, t2] = t;
        let det = |m: [[i128; 3]; 3]| -> Option<i128> {
            let [[a, b, c], [d, e, f], [g, h, i]] = m;
            let first = a.checked_mul(e.checked_mul(i)?.checked_sub(f.checked_mul(h)?)?)?;
            let second = b.checked_mul(d.checked_mul(i)?.checked_sub(f.checked_mul(g)?)?)?;
            let third = c.checked_mul(d.checked_mul(h)?.checked_sub(e.checked_mul(g)?)?)?;
            first.checked_sub(second)?.checked_add(third)
        };
        let d = det([[s4, s3, s2], [s3, s2, s1], [s2, s1, s0]])?;
        if d == 0 {
            return None;
        }
        let a = det([[t2, s3, s2], [t1, s2, s1], [t0, s1, s0]])?;
        let b = det([[s4, t2, s2], [s3, t1, s1], [s2, t0, s0]])?;
        let c = det([[s4, s3, t2], [s3, s2, t1], [s2, s1, t0]])?;
        Some(Self { origin, a, b, c, d })
    }

    /// The parabola's value at `code`, rounded, within a reading's range.
    fn at(self, code: u16) -> u16 {
        let value = (|| {
            let x = i128::from(code).checked_sub(self.origin)?;
            let numerator = self
                .a
                .checked_mul(x.checked_mul(x)?)?
                .checked_add(self.b.checked_mul(x)?)?
                .checked_add(self.c)?;
            divide_rounded(numerator, self.d)
        })();
        value.map_or(u16::MAX, |value| {
            u16::try_from(value.max(0)).unwrap_or(u16::MAX)
        })
    }

    /// The parabola's value at `code` in tenths, rounded.
    fn at_tenths(self, code: u16) -> Option<i64> {
        let x = i128::from(code).checked_sub(self.origin)?;
        let numerator = self
            .a
            .checked_mul(x.checked_mul(x)?)?
            .checked_add(self.b.checked_mul(x)?)?
            .checked_add(self.c)?
            .checked_mul(10)?;
        i64::try_from(divide_rounded(numerator, self.d)?).ok()
    }

    /// The code at the vertex, rounded, where the parabola opens upward.
    fn least(self) -> Option<u16> {
        // a / d > 0: the same sign.
        if self.a == 0 || (self.a > 0) != (self.d > 0) {
            return None;
        }
        let offset = divide_rounded(self.b.checked_neg()?, self.a.checked_mul(2)?)?;
        u16::try_from(self.origin.checked_add(offset)?).ok()
    }
}

/// `numerator / denominator` rounded to the nearest, halves up.
fn divide_rounded(numerator: i128, denominator: i128) -> Option<i128> {
    let (numerator, denominator) = if denominator < 0 {
        (numerator.checked_neg()?, denominator.checked_neg()?)
    } else {
        (numerator, denominator)
    };
    // floor((2 n + d) / 2 d), d > 0.
    numerator
        .checked_mul(2)?
        .checked_add(denominator)?
        .checked_div_euclid(denominator.checked_mul(2)?)
}

/// A scan's two curves answering any search, with noise of `noise`
/// (the sum of three draws in `-noise..=noise`) on each reading.
pub struct Lookup<'c> {
    curves: &'c [Curve; 2],
    noise: Reading,
    state: u64,
    /// The answers the model gave.
    pub modelled: u32,
}

impl<'c> Lookup<'c> {
    pub fn new(curves: &'c [Curve; 2], noise: Reading, seed: u64) -> Self {
        Self {
            curves,
            noise,
            state: seed.max(1),
            modelled: 0,
        }
    }

    fn draw(&mut self) -> i64 {
        self.state ^= self.state << 13;
        self.state ^= self.state >> 7;
        self.state ^= self.state << 17;
        let span = u64::from(self.noise.get())
            .saturating_mul(2)
            .saturating_add(1);
        i64::try_from(self.state.checked_rem(span).unwrap_or_default())
            .unwrap_or_default()
            .saturating_sub(i64::from(self.noise.get()))
    }
}

impl Measure for Lookup<'_> {
    fn measure(&mut self, component: Component, word: Word) -> u16 {
        let [first, second] = self.curves;
        let curve = match component {
            Component::First => first,
            Component::Second => second,
        };
        let (reading, answer) = curve.at(Code::new(component.of(word)));
        if answer == Answer::Modelled {
            self.modelled = self.modelled.saturating_add(1);
        }
        let noise: i64 = (0..3).map(|_| self.draw()).sum();
        u16::try_from(i64::from(reading.get()).saturating_add(noise).max(0)).unwrap_or(u16::MAX)
    }
}

/// The spread of one reading: the root mean square of the differences
/// between two readings of one code within a scan's component, over the
/// square root of two, rounded; `None` without a code read twice.
pub fn noise(scans: &[Scan]) -> Option<Reading> {
    let mut squares = 0_u64;
    let mut pairs = 0_u64;
    for scan in scans {
        for component in Component::BOTH {
            let mut first: BTreeMap<u16, u16> = BTreeMap::new();
            for &(code, sar) in scan.of(component) {
                if let Some(&earlier) = first.get(&code) {
                    squares = squares.saturating_add(u64::from(earlier.abs_diff(sar)).pow(2));
                    pairs = pairs.saturating_add(1);
                } else {
                    first.insert(code, sar);
                }
            }
        }
    }
    // sqrt(squares / pairs / 2).
    let variance = squares.checked_div(pairs.checked_mul(2)?)?;
    u16::try_from(variance.isqrt()).ok().map(Reading::new)
}

#[cfg(test)]
mod tests;
