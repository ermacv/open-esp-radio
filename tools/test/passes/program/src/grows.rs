//! What grows: a way that is counted at every point of two axes, how many there are of something, and how many frames go
//! together, by which it counts. `oer-tools-test-passes-count` reads the table from the ELF and tells the price of each.
//!
//! Each program of the passes includes this file.

/// The numbers that a way is counted at along one axis.
#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct Axis {
    /// A function of the axis' name, for its name alone.
    name: fn(),
    /// From the least on; noughts behind them.
    values: [u32; 8],
}

impl Axis {
    /// Those of `values` that an image with `most` places has room for, and `most` itself where it has no room for all.
    pub(crate) const fn of(name: fn(), most: usize, values: &[u32]) -> Self {
        let most = most as u32;
        let mut kept = [0; 8];
        let mut at = 0;
        while at < values.len() {
            if values[at] >= most {
                kept[at] = most;
                break;
            }
            kept[at] = values[at];
            at += 1;
        }
        Self { name, values: kept }
    }

    /// An axis that the way has not.
    #[allow(dead_code, reason = "a program's ways may have both")]
    pub(crate) const NONE: Self = Self {
        name: none,
        values: [0; 8],
    };

    /// How many points it has; one of an axis that there is not.
    #[allow(
        dead_code,
        reason = "a program whose cases are functions walks no points"
    )]
    const fn points(&self) -> usize {
        let mut points = 0;
        while points < self.values.len() && self.values[points] != 0 {
            points += 1;
        }
        if points == 0 { 1 } else { points }
    }
}

#[allow(dead_code, reason = "as above")]
#[inline(never)]
fn none() {
    core::hint::black_box("none");
}

/// A way, and its two axes.
#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct Grows {
    /// A function of its name. In a program whose cases are functions it is the way itself, called with the numbers of a point.
    pub(crate) name: fn(u32, u32),
    /// How many there are of something, and how many frames go together.
    pub(crate) axes: [Axis; 2],
}

/// The way and the numbers of the point `at` of all the points of `ways`, each way's by its first axis and then by its second.
#[allow(
    dead_code,
    reason = "a program whose cases are functions walks no points"
)]
pub(crate) fn point(ways: &[Grows], mut at: usize) -> Option<(usize, u32, u32)> {
    for (way, Grows { axes, .. }) in ways.iter().enumerate() {
        let [many, together] = axes;
        let points = many.points() * together.points();
        if at < points {
            let of = |axis: &Axis, at: usize| axis.values[at];
            return Some((
                way,
                of(many, at / together.points()),
                of(together, at % together.points()),
            ));
        }
        at -= points;
    }
    None
}
