//! What an image has of its role's path, as its build records it.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::form::{Case, LeftOut, Path};

/// The path of an image.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Record {
    /// The functions that run for the role's frames, as its program has them.
    pub functions: usize,
    /// Of them those that the image has by their name, those of whose name it has several, those that another function
    /// holds, and those that lie in the SRAM already, for they must run without the cache.
    pub by_name: usize,
    pub of_several: usize,
    pub held: usize,
    pub strict: usize,
    /// The octets of code that ran in any case, and those among them whose function has a place.
    pub ran: u64,
    pub placed: u64,
    /// The same of each case by itself: an image shows a part of its role whole, or the two have grown apart.
    pub cases: Vec<OfCase>,
    /// What the path has in the SRAM: each function of the image, and its octets.
    pub sram: Vec<Placed>,
    /// The functions in the order of the path behind it, and their octets.
    pub in_order: usize,
    pub in_order_octets: u64,
    /// What has no place: each function of the path that the image does not show, and the octets of it that ran, the most
    /// first.
    pub missing: Vec<Placed>,
    /// The cases of the path that the image has no room for.
    #[serde(default)]
    pub left_out: Vec<LeftOut>,
}

/// What an image has of one case.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct OfCase {
    pub case: String,
    /// The octets of code that ran in it, and those among them whose function has a place.
    pub ran: u64,
    pub placed: u64,
}

impl OfCase {
    /// The share of what ran that has a place, in tenths of a percent, downwards.
    pub fn share(&self) -> u64 {
        share(self.placed, self.ran)
    }
}

fn share(placed: u64, ran: u64) -> u64 {
    placed.saturating_mul(1_000).checked_div(ran).unwrap_or(0)
}

/// A function and its octets.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Placed {
    pub function: String,
    pub octets: u64,
}

impl Record {
    /// The share of what ran that has a place, in tenths of a percent, downwards.
    pub fn share(&self) -> u64 {
        share(self.placed, self.ran)
    }

    /// The octets that the path has in the SRAM.
    pub fn sram_octets(&self) -> u64 {
        self.sram
            .iter()
            .fold(0, |sum, placed| sum.saturating_add(placed.octets))
    }
}

/// By each function of `path` the octets of it that ran in any of `cases`, which are its own.
pub fn ran(path: &Path, cases: &[Case]) -> Vec<u64> {
    let mut halfwords = BTreeSet::new();
    for run in cases.iter().flat_map(|case| case.goes.iter().flatten()) {
        halfwords.extend((run.begins / 2..run.ends / 2).map(|at| (run.function, at)));
    }
    let mut ran = vec![0_u64; path.functions.len()];
    for (function, _) in halfwords {
        if let Some(octets) = ran.get_mut(function) {
            *octets = octets.saturating_add(2);
        }
    }
    ran
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cache::Geometry;
    use crate::form::{Case, Function, Hart, Run};

    /// What runs twice, or in two cases, is the same octets.
    #[test]
    fn an_octet_that_ran_is_one_however_often_it_did() {
        let run = |function, begins, ends| Run {
            function,
            begins,
            ends,
            hart: Hart::Radio,
        };
        let case = |goes| Case {
            name: String::new(),
            frames: 1,
            goes,
        };
        let path = Path {
            elf: String::new(),
            cache: Geometry {
                line: 64,
                sets: 1,
                ways: 1,
                ahead_from: 64,
            },
            functions: vec![
                Function {
                    name: String::new(),
                    octets: 64,
                };
                3
            ],
            cases: vec![
                case(vec![vec![run(0, 0, 10), run(1, 4, 6), run(0, 4, 20)]; 2]),
                case(vec![vec![run(0, 18, 24)]]),
            ],
            left_out: Vec::new(),
        };
        assert_eq!(ran(&path, &path.cases), [24, 2, 0]);
        assert_eq!(ran(&path, &path.cases[1..]), [6, 0, 0]);
    }
}
