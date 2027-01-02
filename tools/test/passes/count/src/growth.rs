//! What grows: of a way that a program has counted at every point of its axes, the base, the price of one more along each
//! axis, and whether these say what was counted.

use std::collections::BTreeSet;

use oer_build_image_report::attention::{Kind, Row, State};

use crate::count::Case;
use crate::document::{Block, Column, Table, anchor};
use crate::report::{each, heads};

/// Where a case stands among those of its way.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Point {
    pub(crate) way: String,
    /// Each axis by its name, as `clients`, and the number of this case on it.
    pub(crate) at: Vec<(String, u64)>,
}

impl Point {
    /// As `8 clients, 32 frames`.
    fn says(&self) -> String {
        let at = self.at.iter().map(|(axis, at)| some(*at, axis));
        at.collect::<Vec<_>>().join(", ")
    }
}

/// The name of the case at `point`.
pub(crate) fn name(point: &Point) -> String {
    format!("{}: {}", point.way, point.says())
}

/// One of what `axis` counts.
fn one(axis: &str) -> &str {
    let one = axis.strip_suffix('s').unwrap_or(axis);
    // As `echoes`.
    match one.strip_suffix("oe") {
        Some(of) => axis.get(..of.len().saturating_add(1)).unwrap_or(one),
        None => one,
    }
}

/// `number` of what `axis` counts.
fn some(number: u64, axis: &str) -> String {
    let axis = if number == 1 { one(axis) } else { axis };
    format!("{number} {axis}")
}

/// The cases of one way, each with its point.
struct Way<'c> {
    name: &'c str,
    cases: Vec<(&'c Case, &'c Point)>,
}

/// The ways of `cases`, in their order.
fn ways(cases: &[Case]) -> Vec<Way<'_>> {
    let mut ways: Vec<Way<'_>> = Vec::new();
    for case in cases {
        let Some(point) = &case.point else { continue };
        match ways.iter_mut().find(|way| way.name == point.way) {
            Some(way) => way.cases.push((case, point)),
            None => ways.push(Way {
                name: &point.way,
                cases: vec![(case, point)],
            }),
        }
    }
    ways
}

/// Thousandths, in which a price is reckoned.
const PARTS: i128 = 1_000;
/// So many thousandths of a count may lie between it and what the prices say.
const FITS: i128 = 50;

/// What a way costs by its axes, in thousandths of an instruction: so that the squares of what lies between them and the counts
/// are the least.
#[derive(Debug, Eq, PartialEq)]
struct Prices {
    base: i128,
    /// Of one more along each axis.
    more: Vec<i128>,
    /// The case that they miss by the largest part of it: its place, the thousandths of it, and what they say of it.
    worst: (usize, i128, i128),
}

impl Way<'_> {
    /// The instructions of one go of `case`.
    fn goes(case: &Case) -> i128 {
        each(case.whole.instructions, case.goes).into()
    }

    fn axes(&self) -> Vec<&str> {
        let first = self.cases.first();
        first.map_or(Vec::new(), |(_, point)| {
            point.at.iter().map(|(axis, _)| axis.as_str()).collect()
        })
    }

    /// The numbers along the axis at `at`, from the least on.
    fn numbers(&self, at: usize) -> Vec<u64> {
        let numbers = self.cases.iter().filter_map(|(_, point)| point.at.get(at));
        let numbers: BTreeSet<u64> = numbers.map(|(_, number)| *number).collect();
        numbers.into_iter().collect()
    }

    /// The case at these numbers.
    fn at(&self, numbers: &[u64]) -> Option<&Case> {
        let is = |point: &Point| point.at.iter().map(|(_, at)| at).eq(numbers);
        let found = self.cases.iter().find(|(_, point)| is(point));
        found.map(|(case, _)| *case)
    }

    /// Its prices; none where a point is missing. On a whole grid the axes do not disturb each other, so the price along one
    /// is found as if there were no other.
    fn prices(&self) -> Option<Prices> {
        let axes = self.axes().len();
        let whole: usize = (0..axes).map(|at| self.numbers(at).len()).product();
        if self.cases.is_empty() || whole != self.cases.len() {
            return None;
        }
        let count = i128::try_from(self.cases.len()).ok()?;
        let total: i128 = self.cases.iter().map(|(case, _)| Self::goes(case)).sum();
        let number = |point: &Point, at: usize| {
            let number = point.at.get(at).map_or(0, |(_, number)| *number);
            i128::from(number)
        };
        let mut more = Vec::new();
        let mut base = total.checked_mul(PARTS)?;
        for at in 0..axes {
            let (mut sum, mut squares, mut product) = (0_i128, 0_i128, 0_i128);
            for (case, point) in &self.cases {
                let x = number(point, at);
                sum = sum.checked_add(x)?;
                squares = squares.checked_add(x.checked_mul(x)?)?;
                product = product.checked_add(x.checked_mul(Self::goes(case))?)?;
            }
            let over = count
                .checked_mul(squares)?
                .checked_sub(sum.checked_mul(sum)?)?;
            let rises = count
                .checked_mul(product)?
                .checked_sub(sum.checked_mul(total)?)?;
            // Of an axis with one number nothing is known.
            let price = rises
                .checked_mul(PARTS)?
                .checked_div(over)
                .unwrap_or_default();
            base = base.checked_sub(price.checked_mul(sum)?)?;
            more.push(price);
        }
        let base = base.checked_div(count)?;
        let mut worst = (0, 0, 0);
        for (place, (case, point)) in self.cases.iter().enumerate() {
            let says = more
                .iter()
                .enumerate()
                .try_fold(base, |says, (at, price)| {
                    says.checked_add(price.checked_mul(number(point, at))?)
                })?;
            let counted = Self::goes(case);
            let off = says.checked_sub(counted.checked_mul(PARTS)?)?.abs();
            let off = off.checked_div(counted.max(1))?;
            if off > worst.1 {
                worst = (place, off, says);
            }
        }
        Some(Prices { base, more, worst })
    }

    /// Whether its prices say what was counted.
    fn fits(&self, prices: &Prices) -> String {
        let (place, off, says) = prices.worst;
        let percent = |off: i128| format!("{}.{} %", off / 10, off % 10);
        match self.cases.get(place) {
            Some((case, point)) if off > FITS => format!(
                "**no**: {} cost {} a go, and the prices say {}",
                point.says(),
                Self::goes(case),
                rounded(says)
            ),
            _ => format!("within {}", percent(off)),
        }
    }

    /// What a frame costs by the numbers of its axes: the first downwards, the last to the right.
    fn curve(&self) -> Table {
        let axes = self.axes();
        let Some((across, down)) = axes.split_last() else {
            return Table::default();
        };
        let columns = self.numbers(down.len());
        let mut table = Table {
            heads: heads([("", Column::Text)]),
            rows: Vec::new(),
        };
        let names = columns.iter().map(|number| some(*number, across));
        table.heads.extend(names.map(|name| (name, Column::Number)));
        let rows = match down {
            [] => vec![None],
            [_, ..] => self.numbers(0).into_iter().map(Some).collect(),
        };
        for row in rows {
            let axis = down.first().copied().unwrap_or("");
            let mut cells = vec![row.map_or(String::new(), |number| some(number, axis))];
            cells.extend(columns.iter().map(|column| {
                let numbers: Vec<u64> = row.into_iter().chain([*column]).collect();
                let case = self.at(&numbers);
                case.map_or(String::new(), |case| {
                    each(case.whole.instructions, case.frames).to_string()
                })
            }));
            table.rows.push(cells);
        }
        table
    }
}

/// `price` in whole instructions.
fn rounded(price: i128) -> i128 {
    let half = if price < 0 { -PARTS / 2 } else { PARTS / 2 };
    price.saturating_add(half) / PARTS
}

/// What the ways of `now` cost by their axes, beside those of `before`.
pub(crate) fn blocks(now: &[Case], before: Option<&[Case]>) -> Vec<Block> {
    let ways_now = ways(now);
    if ways_now.is_empty() {
        return Vec::new();
    }
    let ways_before = before.map(ways);
    let mut table = Table {
        heads: heads([("way", Column::Text), ("what", Column::Text)]),
        rows: Vec::new(),
    };
    table.heads.extend(if before.is_some() {
        heads([("before", Column::Number), ("now", Column::Number)]).to_vec()
    } else {
        heads([("instructions", Column::Number)])
    });
    table
        .heads
        .extend(heads([("do they say it", Column::Text)]));
    let mut curves = Vec::new();
    for way in &ways_now {
        curves.push(Block::Folds(
            way.name.to_owned(),
            vec![Block::Table(way.curve())],
        ));
        let Some(prices) = way.prices() else {
            let mut row = vec![
                way.name.to_owned(),
                "not every point was counted".to_owned(),
            ];
            row.resize(table.heads.len(), String::new());
            table.rows.push(row);
            continue;
        };
        let was = ways_before.as_ref().and_then(|ways| {
            let was = ways.iter().find(|was| was.name == way.name)?;
            (was.axes() == way.axes()).then(|| was.prices()).flatten()
        });
        let mut row = |what: String, now: i128, was: Option<i128>, fits: String| {
            let mut row = vec![way.name.to_owned(), what];
            if before.is_some() {
                row.push(was.map_or(String::new(), |was| rounded(was).to_string()));
            }
            row.extend([rounded(now).to_string(), fits]);
            table.rows.push(row);
        };
        let fits = way.fits(&prices);
        row(
            "the base".to_owned(),
            prices.base,
            was.as_ref().map(|was| was.base),
            fits,
        );
        for (at, (axis, price)) in way.axes().iter().zip(&prices.more).enumerate() {
            let was = was.as_ref().and_then(|was| was.more.get(at)).copied();
            row(
                format!("one {} more", one(axis)),
                *price,
                was,
                String::new(),
            );
        }
    }
    let mut blocks = vec![
        Block::Says(format!(
            "What grows, by the go: a way is counted at every point of its axes, and the base and a price of one more along each are \
             those that lie the nearest to all of them. Where they miss a count by more than {} % of it, the way is no sum of them, \
             and its curve says more. The curves are by the frame.",
            FITS / 10
        )),
        Block::Table(table),
    ];
    if let Some(steepest) = calls(now).filter(|of| !of.rows.is_empty()) {
        let says: Vec<_> = steepest.rows.iter().map(|row| row.says.as_str()).collect();
        blocks.push(Block::Says(format!("The steepest: {}.", says.join("; "))));
    }
    if let Some(table) = alike(&ways_now) {
        blocks.push(Block::Says(
            "The same octets in another manner, by the frame: what a stream sends and hears beside them is in its price.".to_owned(),
        ));
        blocks.push(Block::Table(table));
    }
    blocks.extend(curves);
    blocks
}

/// What a frame costs in the ways of `cases` that do the same of the same octets each in its manner, side by side by how many go
/// together: those whose names differ behind an `as` alone, as `sent as datagrams` and `sent as a stream`.
fn alike(ways: &[Way<'_>]) -> Option<Table> {
    type Told<'w> = (&'w str, &'w str, &'w Way<'w>);
    let told: Vec<Told<'_>> = ways
        .iter()
        .filter(|way| way.axes().len() == 1)
        .filter_map(|way| {
            way.name
                .split_once(" as ")
                .map(|(what, how)| (what, how, way))
        })
        .collect();
    let mut manners: Vec<&str> = Vec::new();
    let mut whats: Vec<&str> = Vec::new();
    for (what, how, _) in &told {
        if told.iter().filter(|(other, ..)| other == what).count() < 2 {
            continue;
        }
        if !manners.contains(how) {
            manners.push(how);
        }
        if !whats.contains(what) {
            whats.push(what);
        }
    }
    let mut table = Table {
        heads: heads([
            ("the same octets", Column::Text),
            ("together", Column::Number),
        ]),
        rows: Vec::new(),
    };
    let names = manners
        .iter()
        .map(|how| (format!("as {how}"), Column::Number));
    table.heads.extend(names);
    for what in &whats {
        let of_it = || told.iter().filter(|(other, ..)| other == what);
        let numbers: BTreeSet<u64> = of_it().flat_map(|(_, _, way)| way.numbers(0)).collect();
        for number in numbers {
            let mut row = vec![(*what).to_owned(), number.to_string()];
            row.extend(manners.iter().map(|how| {
                let case = of_it()
                    .find(|(_, its, _)| its == how)
                    .and_then(|(_, _, way)| way.at(&[number]));
                case.map_or(String::new(), |case| {
                    each(case.whole.instructions, case.frames).to_string()
                })
            }));
            table.rows.push(row);
        }
    }
    (!whats.is_empty()).then_some(table)
}

/// A price of a way: the way with what it is the price of, before where it was there, and now.
pub(crate) type Price = (String, Option<u64>, u64);

/// The price of one more along each axis of the ways of `now`, in instructions a go, beside that of `before`.
pub(crate) fn prices(now: &[Case], before: Option<&[Case]>) -> Vec<Price> {
    let before = before.map(ways).unwrap_or_default();
    let whole = |price: &i128| u64::try_from(rounded(*price)).unwrap_or(0);
    let mut told = Vec::new();
    for way in ways(now) {
        let Some(prices) = way.prices() else { continue };
        let mut was = before.iter();
        let was = was.find(|was| was.name == way.name && was.axes() == way.axes());
        let was = was.and_then(Way::prices);
        for (at, (axis, price)) in way.axes().iter().zip(&prices.more).enumerate() {
            let was = was.as_ref().and_then(|was| was.more.get(at)).map(whole);
            let name = format!("{}, one {} more", way.name, one(axis));
            told.push((name, was, whole(price)));
        }
    }
    told
}

/// So many of the steepest call for attention.
const CALLS: usize = 5;

/// The ways of `cases` whose frame costs the most more as there are the most along an axis in place of the least, with the most
/// along the others.
pub(crate) fn calls(cases: &[Case]) -> Option<Kind> {
    let ways = ways(cases);
    if ways.is_empty() {
        return None;
    }
    let mut steepest = Vec::new();
    for way in &ways {
        let axes = way.axes();
        let numbers: Vec<Vec<u64>> = (0..axes.len()).map(|at| way.numbers(at)).collect();
        let most: Option<Vec<u64>> = numbers.iter().map(|of| of.last().copied()).collect();
        let Some(most) = most else { continue };
        for (at, axis) in axes.iter().enumerate() {
            let mut least = most.clone();
            let (Some(place), Some(from)) = (
                least.get_mut(at),
                numbers.get(at).and_then(|of| of.first()).copied(),
            ) else {
                continue;
            };
            let to = core::mem::replace(place, from);
            let cost = |numbers: &[u64]| {
                let case = way.at(numbers)?;
                Some(each(case.whole.instructions, case.frames))
            };
            let (Some(from_cost), Some(to_cost)) = (cost(&least), cost(&most)) else {
                continue;
            };
            let more = to_cost.saturating_sub(from_cost).saturating_mul(100);
            let Some(percent) = more.checked_div(from_cost).filter(|more| *more > 0) else {
                continue;
            };
            let others: Vec<_> = axes
                .iter()
                .zip(&most)
                .enumerate()
                .filter(|(other, _)| *other != at)
                .map(|(_, (axis, number))| some(*number, axis))
                .collect();
            let beside = match others.as_slice() {
                [] => String::new(),
                _ => format!(", with {}", others.join(", ")),
            };
            let says = format!(
                "{}: {to} {axis} in place of {from} cost {percent} % more a frame{beside}",
                way.name
            );
            steepest.push((percent, says, way.name));
        }
    }
    steepest.sort_by_key(|(percent, ..)| core::cmp::Reverse(*percent));
    let rows = steepest
        .into_iter()
        .take(CALLS)
        .map(|(percent, says, way)| {
            // Twice the price is a reason to look.
            let state = if percent < 100 {
                State::Told
            } else {
                State::Warn
            };
            Row::new(state, says, anchor(way))
        });
    Some(Kind {
        title: "What grows the steepest",
        none: "No frame costs more as there is more of anything.",
        rows: rows.collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::count::Of;

    /// Counted twice at each point of `clients` and `frames`, with `cost` a go.
    fn grid(clients: &[u64], frames: &[u64], cost: impl Fn(u64, u64) -> u64) -> Vec<Case> {
        let mut cases = Vec::new();
        for c in clients {
            for f in frames {
                let point = Point {
                    way: "sent".to_owned(),
                    at: vec![("clients".to_owned(), *c), ("frames".to_owned(), *f)],
                };
                cases.push(Case {
                    name: name(&point),
                    point: Some(point),
                    goes: 2,
                    frames: 2 * f,
                    whole: Of {
                        instructions: 2 * cost(*c, *f),
                        ..Of::default()
                    },
                    ..Case::default()
                });
            }
        }
        cases
    }

    const CLIENTS: [u64; 5] = [1, 2, 4, 8, 15];
    const FRAMES: [u64; 4] = [1, 4, 8, 32];

    /// A cost that is a base with a price a client and a price a frame is told as these, to the instruction.
    #[test]
    fn a_sum_of_a_base_and_two_prices_is_told_as_it_is() {
        let cases = grid(&CLIENTS, &FRAMES, |clients, frames| {
            7_000 + 250 * clients + 3_000 * frames
        });
        let found = ways(&cases);
        let prices = found[0].prices().unwrap();
        assert_eq!(rounded(prices.base), 7_000);
        let more: Vec<_> = prices.more.iter().map(|price| rounded(*price)).collect();
        assert_eq!(more, [250, 3_000]);
        assert!(found[0].fits(&prices).starts_with("within 0."));
    }

    /// A price stands beside what it was; a way that was not there has nothing beside it.
    #[test]
    fn a_price_is_told_beside_what_it_was() {
        let of = |frame| {
            grid(&CLIENTS, &FRAMES, move |clients, frames| {
                250 * clients + frame * frames
            })
        };
        let (client, frame) = ("sent, one client more", "sent, one frame more");
        let told = |was: [Option<u64>; 2]| {
            [
                (client.to_owned(), was[0], 250),
                (frame.to_owned(), was[1], 3_000),
            ]
        };
        let now = of(3_000);
        assert_eq!(
            prices(&now, Some(&of(2_000))),
            told([Some(250), Some(2_000)])
        );
        assert_eq!(prices(&now, Some(&[])), told([None, None]));
    }

    /// Where each client costs each frame something, no base and two prices say it, and the report says so with a point.
    #[test]
    fn a_way_that_is_no_sum_is_said_to_be_none() {
        let cases = grid(&CLIENTS, &FRAMES, |clients, frames| {
            5_000 + 1_000 * clients * frames
        });
        let found = ways(&cases);
        let fits = found[0].fits(&found[0].prices().unwrap());
        assert!(
            fits.starts_with("**no**: ") && fits.contains("client"),
            "{fits}"
        );
        let calls = calls(&cases).unwrap();
        // 485 000 a go for 37 000.
        assert_eq!(
            calls.rows[0].says,
            "sent: 15 clients in place of 1 cost 1211 % more a frame, with 32 frames"
        );
    }

    /// Two ways that differ behind `as` stand in one row by the number that goes together, one that was not counted with no number;
    /// a way with no other beside it has no row.
    #[test]
    fn two_manners_of_the_same_stand_side_by_side() {
        let case = |way: &str, axis: &str, at: u64, cost: u64| {
            let point = Point {
                way: way.to_owned(),
                at: vec![(axis.to_owned(), at)],
            };
            Case {
                name: name(&point),
                point: Some(point),
                goes: 1,
                frames: at,
                whole: Of {
                    instructions: cost,
                    ..Of::default()
                },
                ..Case::default()
            }
        };
        let cases = [
            case("sent as datagrams", "datagrams", 1, 30),
            case("sent as datagrams", "datagrams", 8, 80),
            case("sent as a stream", "segments", 8, 160),
            case("seen as it is", "datagrams", 1, 5),
        ];
        let table = alike(&ways(&cases)).unwrap();
        assert_eq!(table.heads[2].0, "as datagrams");
        assert_eq!(
            table.rows,
            [["sent", "1", "30", ""], ["sent", "8", "10", "20"]]
        );
        assert!(alike(&ways(&cases[3..])).is_none());
    }

    /// A point that did not come to its end leaves no price that looks like one of the whole.
    #[test]
    fn a_way_without_all_its_points_has_no_prices() {
        let mut cases = grid(&CLIENTS, &FRAMES, |_, frames| frames);
        cases.pop();
        assert_eq!(ways(&cases)[0].prices(), None);
        let blocks = blocks(&cases, None);
        let text = crate::document::markdown(&blocks);
        assert!(
            text.contains("| sent | not every point was counted |"),
            "{text}"
        );
    }

    /// The curve is by the frame, and beside another revision each price has its namesake's.
    #[test]
    fn the_prices_stand_beside_those_before() {
        let of = |client: u64| {
            grid(&[1, 2], &[1, 4], move |clients, frames| {
                1_000 + client * clients + 100 * frames
            })
        };
        let text = crate::document::markdown(&blocks(&of(30), Some(&of(20))));
        for row in [
            "| sent | the base | 1000 | 1000 | within 0.0 % |",
            "| sent | one client more | 20 | 30 |",
            "| sent | one frame more | 100 | 100 |",
            "| 2 clients | 1160 | 365 |",
        ] {
            assert!(text.contains(row), "{row}\n{text}");
        }
    }
}
