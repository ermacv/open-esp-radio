//! What the cases cost by the revisions of `main`: the points, what moved between two of them, and the search for the merge
//! that moved it.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::Result;
use crate::count::Case;
use crate::renamed;
use crate::report::each;

/// A merge of `main`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct Merge {
    pub(crate) revision: String,
    /// How many merges lead to it, itself among them: the order of two, and whether they are neighbors.
    pub(crate) number: u64,
    /// Its time, in seconds of Unix, and its day as `2027-01-01`.
    pub(crate) time: u64,
    pub(crate) day: String,
    pub(crate) subject: String,
}

/// What a case cost, by the frame.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct Cost {
    pub(crate) program: String,
    /// The number of the way of counting: two of one number compare.
    pub(crate) counting: u32,
    pub(crate) instructions: u64,
    /// By whose they are.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) owners: BTreeMap<String, u64>,
    pub(crate) lines: u64,
}

impl Cost {
    pub(crate) fn of(case: &Case) -> Self {
        let owners = case.words.owners.iter().zip(&case.owners);
        let owners = owners.map(|(owner, of)| (owner.name.clone(), each(*of, case.frames)));
        Self {
            program: case.program.clone(),
            counting: case.words.counting(),
            instructions: each(case.whole.instructions, case.frames),
            owners: owners.collect(),
            lines: each(case.whole.lines, case.goes),
        }
    }
}

/// What the count of a revision came to.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Outcome {
    /// Its cases, and of those that did not come to their end why.
    Counted {
        cases: BTreeMap<String, Cost>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        failed: Vec<String>,
    },
    /// It could not be built or read, and why: no number stands for it.
    Missing(String),
}

/// A revision that was counted: a line of the file.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct Point {
    #[serde(flatten)]
    pub(crate) merge: Merge,
    pub(crate) outcome: Outcome,
}

impl Point {
    /// Its cases; none of one that is missing.
    pub(crate) const fn cases(&self) -> Option<&BTreeMap<String, Cost>> {
        match &self.outcome {
            Outcome::Counted { cases, .. } => Some(cases),
            Outcome::Missing(_) => None,
        }
    }
}

/// A case that costs otherwise behind than before.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Moved<'p> {
    pub(crate) case: &'p str,
    pub(crate) from: u64,
    pub(crate) to: u64,
}

impl Moved<'_> {
    /// By how many thousandths of what it cost.
    pub(crate) fn thousandths(&self) -> i128 {
        let more = i128::from(self.to).saturating_sub(i128::from(self.from));
        more.saturating_mul(1_000)
            .checked_div(i128::from(self.from))
            .unwrap_or(0)
    }
}

/// From so many thousandths on a case has moved.
pub(crate) const MOVED: i128 = 10;

/// The cases that moved between `before` and `behind`, those by the most first. A case that is counted in another way in one of the
/// two, or is not in it, has not moved.
pub(crate) fn moved<'p>(before: &'p Point, behind: &'p Point) -> Vec<Moved<'p>> {
    let (Some(from), Some(to)) = (before.cases(), behind.cases()) else {
        return Vec::new();
    };
    let mut moved: Vec<_> = to
        .iter()
        .filter_map(|(case, to)| {
            let from = from.get(case).filter(|from| from.counting == to.counting)?;
            let moved = Moved {
                case,
                from: from.instructions,
                to: to.instructions,
            };
            (moved.thousandths().abs() >= MOVED).then_some(moved)
        })
        .collect();
    moved.sort_by_key(|of| (core::cmp::Reverse(of.thousandths().abs()), of.case));
    moved
}

/// The cases of `now` that moved beside those of `before` and are counted in the same way, each with its two numbers.
pub(crate) fn moved_alike(before: &[Case], now: &[Case]) -> Vec<String> {
    let of = |cases: &[Case]| Point {
        merge: Merge {
            revision: String::new(),
            number: 0,
            time: 0,
            day: String::new(),
            subject: String::new(),
        },
        outcome: Outcome::Counted {
            cases: cases
                .iter()
                .map(|case| (case.name.clone(), Cost::of(case)))
                .collect(),
            failed: Vec::new(),
        },
    };
    let (before, now) = (of(before), of(now));
    let moved = moved(&before, &now).into_iter();
    moved
        .map(|of| format!("{} {} to {}", of.case, of.from, of.to))
        .collect()
}

/// The points by the order of their merges.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct History(BTreeMap<u64, Point>);

impl History {
    /// Those of `text`, a line each.
    ///
    /// # Errors
    ///
    /// A line is none.
    pub(crate) fn read(text: &str) -> Result<Self> {
        let mut history = Self::default();
        for (at, line) in (1_u32..).zip(text.lines()) {
            let point =
                serde_json::from_str(line).map_err(|error| format!("line {at}: {error}"))?;
            history.add(point);
        }
        Ok(history)
    }

    /// As it is read, in the order of the merges.
    ///
    /// # Errors
    ///
    /// None that a point has.
    pub(crate) fn written(&self) -> Result<String> {
        let mut text = String::new();
        for point in self.points() {
            text.push_str(&serde_json::to_string(point)?);
            text.push('\n');
        }
        Ok(text)
    }

    /// `point`, in place of the one that its merge had, its cases by the names that they have now.
    pub(crate) fn add(&mut self, mut point: Point) {
        if let Outcome::Counted { cases, .. } = &mut point.outcome {
            let named = core::mem::take(cases).into_iter();
            *cases = named
                .map(|(name, cost)| (renamed::now(&name), cost))
                .collect();
        }
        self.0.insert(point.merge.number, point);
    }

    pub(crate) fn get(&self, number: u64) -> Option<&Point> {
        self.0.get(&number)
    }

    pub(crate) fn points(&self) -> impl DoubleEndedIterator<Item = &Point> {
        self.0.values()
    }

    /// The points that have cases, in their order.
    pub(crate) fn counted(&self) -> impl DoubleEndedIterator<Item = &Point> {
        self.points().filter(|point| point.cases().is_some())
    }

    /// The last point with cases before the merge `number`.
    pub(crate) fn before(&self, number: u64) -> Option<&Point> {
        let before = self.0.range(..number).rev().map(|(_, point)| point);
        let mut counted = before.filter(|point| point.cases().is_some());
        counted.next()
    }
}

/// Count merges between those of `from` and `to`, two points of `history`, until for each case that moved the merge is found that
/// moved it, or `most` were counted; `merges` are those of `main`. Each half that moved is halved again, that where a case moved by
/// the most first. What comes back by another merge between is seen by nobody.
///
/// # Errors
///
/// `counts` has one: a merge that cannot be counted is a point without cases, and none.
pub(crate) fn search(
    history: &mut History,
    (from, to): (u64, u64),
    merges: &[Merge],
    most: usize,
    mut counts: impl FnMut(&Merge) -> Result<Point>,
) -> Result<usize> {
    let mut spans = vec![(from, to)];
    let mut counted = 0_usize;
    while counted < most {
        // The widest move of those that have a merge between them which was not counted yet.
        let next = spans.iter().enumerate().filter_map(|(at, (from, to))| {
            let (before, behind) = (history.get(*from)?, history.get(*to)?);
            let by = moved(before, behind).first()?.thousandths().abs();
            let middle = from.saturating_add(to.saturating_sub(*from) / 2);
            let between = merges.iter().filter(|merge| {
                (from.saturating_add(1)..*to).contains(&merge.number)
                    && history.get(merge.number).is_none()
            });
            let merge =
                between.min_by_key(|merge| (merge.number.abs_diff(middle), merge.number))?;
            Some((by, core::cmp::Reverse(at), merge))
        });
        let Some((_, at, merge)) = next.max_by_key(|(by, at, _)| (*by, *at)) else {
            break;
        };
        let point = counts(merge)?;
        counted = counted.saturating_add(1);
        if point.cases().is_some() {
            let (from, to) = spans.remove(at.0);
            spans.extend([(from, merge.number), (merge.number, to)]);
        }
        history.add(point);
    }
    Ok(counted)
}

/// Where a case moved: between two points that have none with cases between them.
pub(crate) struct Found<'h> {
    pub(crate) before: &'h Point,
    pub(crate) behind: &'h Point,
    pub(crate) moved: Vec<Moved<'h>>,
}

impl Found<'_> {
    /// Whether one merge alone lies between them: it is the one that moved it.
    pub(crate) const fn is_one(&self) -> bool {
        self.behind.merge.number == self.before.merge.number.saturating_add(1)
    }
}

/// All that moved in `history`, the newest first.
pub(crate) fn found(history: &History) -> Vec<Found<'_>> {
    let points: Vec<_> = history.counted().collect();
    let pairs = points.windows(2).filter_map(|pair| {
        let [before, behind] = pair else { return None };
        let moved = moved(before, behind);
        (!moved.is_empty()).then_some(Found {
            before,
            behind,
            moved,
        })
    });
    let mut found: Vec<_> = pairs.collect();
    found.reverse();
    found
}

/// Seconds of a day.
pub(crate) const DAY: u64 = 86_400;

/// Who crept: a case that is dearer by so many thousandths than so many days before, and no one merge made it so.
pub(crate) const CREPT: (i128, u64) = (30, 30);

/// The cases that crept up to the last point, the dearest first: what each merge of them added is less than is searched for.
pub(crate) fn crept(history: &History) -> Vec<(Moved<'_>, &Point)> {
    let (least, days) = CREPT;
    let Some(last) = history.counted().next_back() else {
        return Vec::new();
    };
    let since = last.merge.time.saturating_sub(days.saturating_mul(DAY));
    let found = found(history);
    let mut crept: Vec<_> = last
        .cases()
        .into_iter()
        .flatten()
        .filter_map(|(case, to)| {
            let (point, from) = history
                .counted()
                .filter(|point| point.merge.time >= since)
                .find_map(|point| Some((point, point.cases()?.get(case)?)))
                .filter(|(_, from)| from.counting == to.counting)?;
            let moved = Moved {
                case,
                from: from.instructions,
                to: to.instructions,
            };
            let has_a_name = found.iter().any(|found| {
                found.behind.merge.number > point.merge.number
                    && found
                        .moved
                        .iter()
                        .any(|of| of.case == case && of.to > of.from)
            });
            (moved.thousandths() >= least && !has_a_name).then_some((moved, point))
        })
        .collect();
    crept.sort_by_key(|(moved, _)| core::cmp::Reverse(moved.thousandths()));
    crept
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn merge(number: u64) -> Merge {
        Merge {
            revision: format!("{number:09}{:031}", 0),
            number,
            time: number * DAY / 10,
            day: format!("day {}", number / 10),
            subject: format!("feat: the merge {number} (#{number})"),
        }
    }

    /// The point of the merge `number` whose cases cost so much, in the way of counting `counting`.
    pub(crate) fn point(number: u64, counting: u32, cases: &[(&str, u64)]) -> Point {
        let cases = cases.iter().map(|(case, instructions)| {
            let cost = Cost {
                program: "a-program".to_owned(),
                counting,
                instructions: *instructions,
                ..Cost::default()
            };
            ((*case).to_owned(), cost)
        });
        Point {
            merge: merge(number),
            outcome: Outcome::Counted {
                cases: cases.collect(),
                failed: Vec::new(),
            },
        }
    }

    pub(crate) fn missing(number: u64, why: &str) -> Point {
        Point {
            merge: merge(number),
            outcome: Outcome::Missing(why.to_owned()),
        }
    }

    /// What a case costs behind each merge, by the steps that single merges add.
    fn cost(base: u64, steps: &[(u64, i64)], number: u64) -> u64 {
        let steps = steps.iter().filter(|(at, _)| *at <= number);
        steps.fold(base, |cost, (_, more)| cost.strict_add_signed(*more))
    }

    /// The search from 1 to 90 over a case with these steps, with no cases of the merges in `broken`: the history, the merges
    /// that it names, and how many it counted.
    fn searched(steps: &[(u64, i64)], broken: &[u64], most: usize) -> (History, Vec<u64>, usize) {
        let of = |number| point(number, 1, &[("sent", cost(10_000, steps, number))]);
        let mut history = History::default();
        history.add(of(1));
        history.add(of(90));
        let merges: Vec<_> = (1..=90).map(merge).collect();
        let counted = search(&mut history, (1, 90), &merges, most, |merge| {
            Ok(if broken.contains(&merge.number) {
                missing(merge.number, "it does not build")
            } else {
                of(merge.number)
            })
        });
        let counted = counted.unwrap();
        let named = found(&history);
        let named = named.iter().filter(|found| found.is_one());
        let named = named.map(|found| found.behind.merge.number).collect();
        (history, named, counted)
    }

    #[test]
    fn one_merge_of_ninety_is_found_by_seven_counts() {
        for at in [2, 45, 46, 90] {
            let (_, named, counted) = searched(&[(at, 500)], &[], 12);
            assert_eq!(named, [at]);
            assert!(counted <= 7, "{counted}");
        }
    }

    /// Each half that moved is halved, so two merges are found, and dearer and cheaper alike.
    #[test]
    fn several_merges_are_all_found_while_counts_are_left() {
        let (_, named, counted) = searched(&[(20, 500), (70, -900)], &[], 14);
        assert_eq!(named, [70, 20]);
        assert!(counted <= 14);
        // Without enough of them what is left is said to lie between two.
        let (history, named, counted) = searched(&[(20, 500), (70, -900)], &[], 7);
        assert_eq!(counted, 7);
        assert!(named.len() < 2, "{named:?}");
        assert!(found(&history).iter().any(|found| !found.is_one()));
    }

    /// Two that undo each other leave both ends alike, and nothing is searched for.
    #[test]
    fn two_merges_that_undo_each_other_are_not_seen() {
        let (_, named, counted) = searched(&[(20, 500), (70, -500)], &[], 12);
        assert_eq!((named.len(), counted), (0, 0));
    }

    /// A merge that cannot be counted is passed by for its neighbor and has no number, and none beside it is blamed for it.
    #[test]
    fn a_merge_without_a_count_is_told_and_not_guessed() {
        let (history, named, _) = searched(&[(46, 500)], &[45, 44], 12);
        assert_eq!(named, [] as [u64; 0]);
        assert!(history.get(45).is_some_and(|point| point.cases().is_none()));
        let found = found(&history);
        let between = (found[0].before.merge.number, found[0].behind.merge.number);
        assert_eq!(between, (43, 46));
    }

    /// Numbers that were counted in two ways are on no one line.
    #[test]
    fn another_way_of_counting_has_moved_nothing() {
        let (before, behind) = (point(1, 1, &[("sent", 100)]), point(2, 2, &[("sent", 900)]));
        assert!(moved(&before, &behind).is_empty());
        let behind = point(2, 1, &[("sent", 900), ("new", 5)]);
        assert_eq!(moved(&before, &behind).len(), 1);
    }

    /// What no one merge moved by a hundredth is told by the month.
    #[test]
    fn a_case_that_creeps_is_told() {
        let mut history = History::default();
        for number in 1..=20 {
            history.add(point(
                number,
                1,
                &[("sent", 10_000 + 50 * number), ("still", 10_000)],
            ));
        }
        assert!(found(&history).is_empty());
        let (moved, since) = &crept(&history)[0];
        assert_eq!(
            (moved.case, moved.to, since.merge.number),
            ("sent", 11_000, 1)
        );
        assert_eq!(crept(&history).len(), 1);
    }

    /// A point that was counted under a case's old name lies on the line of the new one.
    #[test]
    fn a_case_with_another_name_keeps_its_line() {
        let mut history = History::default();
        history.add(point(
            1,
            1,
            &[("station nothing", 1_000), ("port nothing", 50)],
        ));
        history.add(point(
            2,
            1,
            &[("station, nothing", 1_200), ("port nothing", 50)],
        ));
        let (before, behind) = (history.get(1).unwrap(), history.get(2).unwrap());
        let moved = moved(before, behind);
        assert_eq!(moved.len(), 1);
        let one = &moved[0];
        assert_eq!(
            (one.case, one.from, one.to),
            ("station, nothing", 1_000, 1_200)
        );
    }

    #[test]
    fn the_points_are_written_as_they_are_read() {
        let mut history = History::default();
        history.add(missing(3, "why"));
        history.add(point(2, 1, &[("sent", 100)]));
        let text = history.written().unwrap();
        assert_eq!(text.lines().count(), 2);
        assert_eq!(History::read(&text).unwrap(), history);
        assert!(History::read("{}\n").is_err());
    }
}
