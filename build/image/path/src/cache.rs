//! A cache of code as a model: which lines a run of code fills.
//!
//! A set holds a line in each of its ways, and where it is full the line that came first goes,
//! whatever ran since. Where a stretch of code is left from behind a place of its last line, the
//! line behind it is filled too: the hart has asked for it by then.

use std::collections::VecDeque;

use serde::{Deserialize, Serialize};

use crate::form::{Case, Hart, Run};

/// What a cache is.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Geometry {
    /// The octets of a line, a power of two.
    pub line: u32,
    /// How many sets it has, a power of two.
    pub sets: u32,
    /// The lines of a set.
    pub ways: u32,
    /// The place in a line from which on the last octet of a stretch brings the next line too.
    pub ahead_from: u32,
}

/// The lines that the frames of a case filled.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Filled {
    pub lines: u64,
    pub frames: u64,
}

impl Filled {
    /// The lines of a frame, in hundredths.
    pub fn of_a_frame(self) -> Option<u64> {
        self.lines.checked_mul(100)?.checked_div(self.frames)
    }
}

/// The cache with what it holds.
pub struct Cache {
    geometry: Geometry,
    /// By the number of a set its lines, the one that came first in front.
    sets: Vec<VecDeque<u32>>,
}

impl Cache {
    /// An empty one.
    pub fn new(geometry: Geometry) -> Self {
        let sets = usize::try_from(geometry.sets).unwrap_or(0);
        Self {
            geometry,
            sets: vec![VecDeque::new(); sets],
        }
    }

    /// The line of this number is asked for; whether it was filled for that.
    fn asks(&mut self, line: u32) -> bool {
        let set = line.checked_rem(self.geometry.sets).unwrap_or(0);
        let ways = usize::try_from(self.geometry.ways).unwrap_or(0);
        let Some(set) = usize::try_from(set)
            .ok()
            .and_then(|set| self.sets.get_mut(set))
        else {
            return false;
        };
        if set.contains(&line) {
            return false;
        }
        set.push_back(line);
        if set.len() > ways {
            set.pop_front();
        }
        true
    }

    /// The code from the address `begins` to before `ends` runs; how many lines were filled, and by `filled` each of
    /// them, by its number, as it is.
    pub fn runs(&mut self, begins: u32, ends: u32, mut filled: impl FnMut(u32)) {
        let Some(last) = ends.checked_sub(1).filter(|last| *last >= begins) else {
            return;
        };
        let number = |at: u32| at.checked_div(self.geometry.line).unwrap_or(0);
        let (first, end) = (number(begins), number(last));
        let inside = last.checked_rem(self.geometry.line).unwrap_or(0);
        let ahead = (inside >= self.geometry.ahead_from).then(|| end.saturating_add(1));
        for line in (first..=end).chain(ahead) {
            if self.asks(line) {
                filled(line);
            }
        }
    }
}

/// Which harts' caches the code runs through.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Through {
    /// One hart runs all of it.
    One,
    /// The case is parted between two, each with a cache: this is the one of the two.
    Only(Hart),
}

/// The lines that `case` fills in a cache of `geometry` with each function where `at` says, and `filled` for each, by the
/// function that it was filled for. A function that `at` has no place for lies in no cached memory.
///
/// The first go fills the cache, and is not counted.
pub fn of(
    geometry: Geometry,
    case: &Case,
    through: Through,
    at: impl Fn(usize) -> Option<u32>,
    mut filled: impl FnMut(usize),
) -> Filled {
    let mut cache = Cache::new(geometry);
    let mut all = Filled::default();
    for (number, go) in case.goes.iter().enumerate() {
        let counts = number != 0;
        let here = |run: &&Run| match through {
            Through::One => true,
            Through::Only(hart) => run.hart == hart,
        };
        for run in go.iter().filter(here) {
            let Some(place) = at(run.function) else {
                continue;
            };
            let address = |offset: u32| place.saturating_add(offset);
            cache.runs(address(run.begins), address(run.ends), |_| {
                if counts {
                    all.lines = all.lines.saturating_add(1);
                    filled(run.function);
                }
            });
        }
        if counts {
            all.frames = all.frames.saturating_add(case.frames.into());
        }
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    const TWO_WAYS: Geometry = Geometry {
        line: 64,
        sets: 4,
        ways: 2,
        ahead_from: 56,
    };
    /// The octets of one way: what lies so far apart shares a set.
    const WAY: u32 = 64 * 4;

    fn filled(cache: &mut Cache, begins: u32, ends: u32) -> Vec<u32> {
        let mut lines = Vec::new();
        cache.runs(begins, ends, |line| lines.push(line));
        lines
    }

    /// Three lines of one set by turns: the one that came first goes, though another was asked for since.
    #[test]
    fn the_line_that_came_first_goes_whatever_ran_since() {
        let mut cache = Cache::new(TWO_WAYS);
        let [a, b, c] = [0, WAY, 2 * WAY];
        let mut asks = |at: u32| !filled(&mut cache, at, at + 4).is_empty();
        assert!(asks(a) && asks(b));
        assert!(!asks(a), "both are there");
        assert!(asks(c));
        assert!(asks(a), "it came first, and ran last");
        assert!(!asks(c));
    }

    #[test]
    fn a_stretch_that_ends_late_in_a_line_brings_the_next() {
        for (begins, ends, lines) in [
            (0, 4, vec![0]),
            (0, 56, vec![0]),
            (0, 57, vec![0, 1]),
            (60, 70, vec![0, 1]),
            (60, 128, vec![0, 1, 2]),
            (8, 8, vec![]),
        ] {
            let mut cache = Cache::new(TWO_WAYS);
            assert_eq!(
                filled(&mut cache, begins, ends),
                lines,
                "{begins} to {ends}"
            );
        }
    }

    fn run(function: usize, hart: Hart) -> Run {
        Run {
            function,
            begins: 0,
            ends: 4,
            hart,
        }
    }

    /// Three functions a way apart: on one hart each go fills them all, on two only the hart that runs more than it has
    /// ways, and a function out of the cache makes room for the others.
    #[test]
    fn a_case_is_counted_behind_its_first_go_by_the_hart_and_by_the_places() {
        use Hart::{Other, Radio};
        let go = vec![run(0, Radio), run(1, Radio), run(2, Other)];
        let case = Case {
            name: "three".into(),
            frames: 2,
            goes: vec![go; 3],
        };
        let apart = |function: usize| u32::try_from(function).ok()?.checked_mul(WAY);
        let of = |through, at: &dyn Fn(usize) -> Option<u32>| {
            let mut by = [0_u32; 3];
            let filled = of(TWO_WAYS, &case, through, at, |function| {
                if let Some(count) = by.get_mut(function) {
                    *count += 1;
                }
            });
            (filled.lines, by)
        };
        assert_eq!(of(Through::One, &apart), (6, [2, 2, 2]));
        assert_eq!(of(Through::Only(Radio), &apart), (0, [0; 3]));
        assert_eq!(of(Through::Only(Other), &apart), (0, [0; 3]));
        let without = |function: usize| apart(function).filter(|_| function != 1);
        assert_eq!(of(Through::One, &without), (0, [0; 3]));
        let counted = super::of(TWO_WAYS, &case, Through::One, apart, |_| {});
        assert_eq!((counted.frames, counted.of_a_frame()), (4, Some(150)));
    }

    #[test]
    fn nothing_counted_has_no_lines_of_a_frame() {
        assert_eq!(Filled::default().of_a_frame(), None);
    }
}
