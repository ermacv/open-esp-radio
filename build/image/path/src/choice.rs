//! Where the functions of a path lie: in which order, and which of them in the SRAM.
//!
//! The order is that in which they first run. Of it those go into the SRAM that spare the most
//! lines of the cache an octet, until the octets are spent.

use crate::cache::{self, Through};
use crate::form::{Hart, Path};

/// What is chosen, by the places of the functions among the path's.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Choice {
    /// Those of the SRAM, in the order in which they first run.
    pub sram: Vec<usize>,
    /// The others, in that order.
    pub order: Vec<usize>,
}

/// How many harts run the path, each through a cache of its own.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Harts {
    One,
    Two,
}

impl Harts {
    const fn caches(self) -> &'static [Through] {
        match self {
            Self::One => &[Through::One],
            Self::Two => &[Through::Only(Hart::Radio), Through::Only(Hart::Other)],
        }
    }
}

/// The functions of `path` in the order in which they first run, behind the go that fills the cache.
pub fn first_run(path: &Path) -> Vec<usize> {
    let mut order = Vec::new();
    let mut seen = vec![false; path.functions.len()];
    let goes = path.cases.iter().flat_map(|case| {
        // A case with one go has nothing behind it.
        let first = usize::from(case.goes.len() > 1);
        case.goes.iter().skip(first)
    });
    for run in goes.flatten() {
        if let Some(seen) = seen.get_mut(run.function)
            && !*seen
        {
            *seen = true;
            order.push(run.function);
        }
    }
    order
}

/// Each function of `order` behind the one before it, and `None` for what is not in it.
fn laid(path: &Path, order: &[usize]) -> Vec<Option<u32>> {
    let mut places = vec![None; path.functions.len()];
    let mut at = 0_u32;
    for function in order {
        let octets = path.functions.get(*function).map_or(0, |of| of.octets);
        if let Some(place) = places.get_mut(*function) {
            *place = Some(at);
        }
        at = at.saturating_add(octets);
    }
    places
}

/// The share of a case that one line is, in parts of it: what makes a dear case weigh as much as a cheap one.
const WHOLE: u128 = 1 << 40;

/// By each function the lines that it fills with the functions at `places`, each case weighed by all that it fills there.
fn lines(path: &Path, harts: Harts, places: &[Option<u32>]) -> Vec<u128> {
    let mut gains = vec![0_u128; path.functions.len()];
    for case in &path.cases {
        let mut of = vec![0_u128; path.functions.len()];
        let mut all = 0_u128;
        for through in harts.caches() {
            let at = |function: usize| places.get(function).copied().flatten();
            let filled = cache::of(path.cache, case, *through, at, |function| {
                if let Some(count) = of.get_mut(function) {
                    *count = count.saturating_add(1);
                }
            });
            all = all.saturating_add(filled.lines.into());
        }
        let each = WHOLE.checked_div(all).unwrap_or(0);
        for (gain, lines) in gains.iter_mut().zip(of) {
            *gain = gain.saturating_add(lines.saturating_mul(each));
        }
    }
    gains
}

/// How many times the gains are looked at anew: what was chosen leaves room in the cache for the others.
const LOOKS: u32 = 6;

/// The places of `path`'s functions with `sram` octets for them in the SRAM. `octets` says of each how many it has in the
/// image; none of one that may not lie there.
pub fn choose(
    path: &Path,
    harts: Harts,
    sram: u32,
    octets: impl Fn(usize) -> Option<u32>,
) -> Choice {
    let order = first_run(path);
    let mut places = laid(path, &order);
    let mut left = sram;
    let mut taken = vec![false; path.functions.len()];
    loop {
        let gains = lines(path, harts, &places);
        let mut candidates: Vec<(u128, u32, usize)> = order
            .iter()
            .filter(|function| !taken.get(**function).copied().unwrap_or(true))
            .filter_map(|function| {
                let octets = octets(*function).filter(|octets| *octets != 0)?;
                let gain = gains.get(*function).copied().filter(|gain| *gain != 0)?;
                Some((gain, octets, *function))
            })
            .collect();
        // The most of a gain an octet first; of two alike the one that runs first.
        candidates.sort_by(|a, b| {
            let of = |gain: u128, by: u32| gain.saturating_mul(by.into());
            of(b.0, a.1).cmp(&of(a.0, b.1))
        });
        let mut added = 0_u32;
        for (_, octets, function) in candidates {
            if octets > left || added >= sram / LOOKS {
                continue;
            }
            left = left.saturating_sub(octets);
            added = added.saturating_add(octets);
            if let (Some(taken), Some(place)) = (taken.get_mut(function), places.get_mut(function))
            {
                *taken = true;
                *place = None;
            }
        }
        if added == 0 {
            break;
        }
    }
    let (sram, order) = order
        .into_iter()
        .partition(|function| taken.get(*function).copied().unwrap_or(false));
    Choice { sram, order }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cache::Geometry;
    use crate::form::{Case, Function, Run};

    /// A path of `functions`, by their octets, over a cache of two lines: each case runs its functions whole in their order.
    fn path(functions: &[u32], cases: &[&[usize]]) -> Path {
        let octets = |function: usize| functions.get(function).copied().unwrap_or(0);
        let cases = cases.iter().enumerate().map(|(at, runs)| Case {
            name: format!("case {at}"),
            frames: 1,
            goes: vec![
                runs.iter()
                    .map(|function| Run {
                        function: *function,
                        begins: 0,
                        ends: octets(*function),
                        hart: if *function == 9 {
                            Hart::Other
                        } else {
                            Hart::Radio
                        },
                    })
                    .collect();
                3
            ],
        });
        Path {
            elf: String::new(),
            cache: Geometry {
                line: 64,
                sets: 1,
                ways: 2,
                ahead_from: 64,
            },
            functions: functions
                .iter()
                .enumerate()
                .map(|(at, octets)| Function {
                    name: format!("f{at}"),
                    octets: *octets,
                })
                .collect(),
            cases: cases.collect(),
            left_out: Vec::new(),
        }
    }

    #[test]
    fn the_order_is_that_of_the_first_run_over_all_cases() {
        let path = path(&[64; 5], &[&[3, 1, 3], &[4, 1, 0]]);
        assert_eq!(first_run(&path), [3, 1, 4, 0]);
        let choice = choose(&path, Harts::One, 0, |_| Some(64));
        assert_eq!((choice.sram.len(), choice.order), (0, vec![3, 1, 4, 0]));
    }

    /// Three functions by turns through two lines: each go fills them all. The small one spares as many lines as a large one
    /// for fewer octets, and with it gone the other two stay.
    #[test]
    fn the_sram_has_what_spares_the_most_lines_an_octet() {
        let path = path(&[64, 64, 64], &[&[0, 1, 2]]);
        let image = |function: usize| {
            [Some(200), Some(50), Some(200)]
                .get(function)
                .copied()
                .flatten()
        };
        let choice = choose(&path, Harts::One, 256, image);
        assert_eq!(
            choice,
            Choice {
                sram: vec![1],
                order: vec![0, 2]
            }
        );
        // What may not lie there does not, and what has no room neither.
        let without = choose(&path, Harts::One, 256, |function| {
            image(function).filter(|_| function != 1)
        });
        assert_eq!(without.sram, [0]);
        assert!(choose(&path, Harts::One, 49, image).sram.is_empty());
    }

    /// Of a case that fills much and one that fills little each is worth the same.
    #[test]
    fn a_dear_case_does_not_outvote_a_cheap_one() {
        let path = path(&[64; 8], &[&[0, 1, 2, 3, 4], &[5, 6, 7]]);
        let choice = choose(&path, Harts::One, 64, |_| Some(64));
        assert_eq!(choice.sram, [5]);
    }

    /// What one hart has no room for two may have.
    #[test]
    fn each_hart_has_a_cache_of_its_own() {
        let mut functions = [64; 10];
        functions[9] = 64;
        let path = path(&functions, &[&[0, 1, 9]]);
        assert_eq!(choose(&path, Harts::One, 64, |_| Some(64)).sram.len(), 1);
        assert!(choose(&path, Harts::Two, 64, |_| Some(64)).sram.is_empty());
    }
}
