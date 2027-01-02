//! The report: what the counts say, as blocks that are written as Markdown or as a page.

use std::collections::{BTreeMap, BTreeSet};

use oer_build_image_report::attention::{Kind, Row, State};
use oer_build_image_report::page;

use crate::calls::Branch;
use crate::copies::{Copies, Moved, largest, total};
use crate::count::{Case, Of};
use crate::document::{Block, Column, Table, anchor, html, markdown};
use crate::growth;
use crate::never::Functions;
use crate::programs::Bus;
use crate::words::{MOST_OWNERS, Most, Words, last};

/// The functions of each list on the page.
const PAGE_FUNCTIONS: usize = 60;

pub(crate) fn heads<const N: usize>(heads: [(&str, Column); N]) -> Vec<(String, Column)> {
    heads
        .into_iter()
        .map(|(head, column)| (head.to_owned(), column))
        .collect()
}

/// `cases` by what they are told by, each as they stand.
fn subjects(cases: &[Case]) -> Vec<(&Words, Vec<&Case>)> {
    let mut subjects: Vec<(&Words, Vec<&Case>)> = Vec::new();
    for case in cases {
        match subjects
            .iter_mut()
            .find(|(words, _)| **words == *case.words)
        {
            Some((_, of)) => of.push(case),
            None => subjects.push((&case.words, vec![case])),
        }
    }
    subjects
}

/// Beside what a case may cost what it does, where its subject has such a condition; nothing where no case is under one.
fn conditions((words, cases): &(&Words, Vec<&Case>)) -> Vec<Block> {
    let Some(condition) = &words.condition else {
        return Vec::new();
    };
    let mut rows = Vec::new();
    for case in cases {
        let under = |most: &&Most| case.name.starts_with(&most.cases);
        let Some(most) = condition.most.iter().find(under) else {
            continue;
        };
        let instructions = each(case.whole.instructions, case.frames);
        let mut row = vec![case.name.clone()];
        row.extend(condition.prices.iter().map(|price| {
            let cycles = instructions.saturating_mul(price.hundredths) / 100;
            cycles.to_string()
        }));
        row.push(most.cycles.to_string());
        rows.push(row);
    }
    if rows.is_empty() {
        return Vec::new();
    }
    let mut table = Table {
        heads: heads([("case", Column::Text)]),
        rows,
    };
    let prices = condition.prices.iter();
    table
        .heads
        .extend(prices.map(|price| (price.name.clone(), Column::Number)));
    table.heads.extend(heads([("may cost", Column::Number)]));
    vec![Block::Says(condition.says.clone()), Block::Table(table)]
}

/// `total` over `count`, to the nearest.
pub(crate) fn each(total: u64, count: u64) -> u64 {
    total
        .saturating_add(count / 2)
        .checked_div(count)
        .unwrap_or(0)
}

/// `now` beside `before`: the two and the difference; `now` alone without another checkout.
fn beside(now: u64, before: Option<u64>) -> Vec<String> {
    let Some(before) = before else {
        return vec![now.to_string()];
    };
    let more = i128::from(now).saturating_sub(i128::from(before));
    let part = match more.saturating_mul(100).checked_div(i128::from(before)) {
        Some(part) => format!("{part:+} %"),
        None => String::from("new"),
    };
    let difference = match more {
        0 => String::new(),
        _ => format!("{more:+} ({part})"),
    };
    vec![before.to_string(), now.to_string(), difference]
}

/// The heads of [`beside`]'s cells, `alone` that of the one where nothing is compared.
fn compared(is_compared: bool, before: &str, alone: &str) -> Vec<(String, Column)> {
    if is_compared {
        heads([
            (before, Column::Number),
            ("now", Column::Number),
            ("", Column::Difference),
        ])
    } else {
        heads([(alone, Column::Number)])
    }
}

/// `count` over `frames`, in hundredths.
fn hundredths(count: u64, frames: u64) -> String {
    let of = each(count.saturating_mul(100), frames);
    format!("{}.{:02}", of / 100, of % 100)
}

/// What each case copies a frame, the program's state apart from the frames' octets.
fn copied(now: &[Case], before: Option<&[Case]>) -> [Block; 2] {
    let mut table = Table {
        heads: heads([("case", Column::Text)]),
        rows: Vec::new(),
    };
    table
        .heads
        .extend(compared(before.is_some(), "state, before", "state, octets"));
    table.heads.extend(heads([
        ("copies", Column::Number),
        ("the frames', octets", Column::Number),
        ("copies", Column::Number),
    ]));
    for case in now {
        let of = |copies: &Copies, frames, moved| {
            let (octets, times) = total(copies, moved);
            (each(octets, frames), hundredths(times, frames))
        };
        let (state, times) = of(&case.copies, case.frames, Moved::State);
        let (frame, of_frame) = of(&case.copies, case.frames, Moved::Frame);
        let was = before.map(|before| {
            before
                .iter()
                .find(|was| was.name == case.name)
                .map_or(0, |was| of(&was.copies, was.frames, Moved::State).0)
        });
        let mut row = vec![case.name.clone()];
        row.extend(beside(state, was));
        row.extend([times, frame.to_string(), of_frame]);
        table.rows.push(row);
    }
    [
        Block::Says(
            "What is copied a frame by calls of `memcpy` and `memmove`. State is a value of the program's that moves; the \
             frames' are octets copied as a slice, the headers written into them too. A copy that the compiler makes in place \
             is not among them. Who asked for each stands in the case."
                .to_owned(),
        ),
        Block::Table(table),
    ]
}

/// Who copied in a case, `most` of each kind, those that move the most first.
fn copiers(case: &Case, most: usize) -> Vec<Block> {
    let mut blocks = Vec::new();
    for (moved, title) in [
        (Moved::State, "State that is copied"),
        (Moved::Frame, "Octets of frames that are copied"),
    ] {
        let rows = largest(&case.copies, moved);
        if rows.is_empty() {
            continue;
        }
        blocks.push(Block::Says(format!(
            "{title}, by who asked for it, a frame."
        )));
        let rows = rows.into_iter().take(most).map(|(copy, copied)| {
            vec![
                copy.by.clone(),
                copy.octets.to_string(),
                hundredths(copied.times, case.frames),
                each(copied.times.saturating_mul(copy.octets.into()), case.frames).to_string(),
                each(copied.instructions, case.frames).to_string(),
            ]
        });
        blocks.push(Block::Table(Table {
            heads: heads([
                ("who", Column::Text),
                ("octets of one", Column::Number),
                ("copies", Column::Number),
                ("octets", Column::Number),
                ("instructions", Column::Number),
            ]),
            rows: rows.collect(),
        }));
    }
    blocks
}

fn functions(
    (now, goes, frames): (&BTreeMap<String, Of>, u64, u64),
    before: Option<(&BTreeMap<String, Of>, u64)>,
    most: usize,
) -> Table {
    let names: BTreeSet<&String> = now
        .keys()
        .chain(before.iter().flat_map(|(before, _)| before.keys()))
        .collect();
    let mut rows: Vec<(u64, Option<u64>, &String)> = names
        .into_iter()
        .map(|name| {
            let of = |of: &BTreeMap<String, Of>, frames| {
                of.get(name).map_or(0, |of| each(of.instructions, frames))
            };
            let before = before.map(|(before, frames)| of(before, frames));
            (of(now, frames), before, name)
        })
        .collect();
    rows.sort_by_key(|(now, before, _)| core::cmp::Reverse((*now).max(before.unwrap_or(0))));
    let sized = now.values().any(|of| of.octets != 0);
    let mut table = Table {
        heads: heads([("function", Column::Text)]),
        rows: Vec::new(),
    };
    table
        .heads
        .extend(compared(before.is_some(), "before", "instructions"));
    table.heads.extend(heads([("lines", Column::Number)]));
    if sized {
        table.heads.extend(heads([("octets", Column::Number)]));
    }
    for (instructions, before, name) in rows.into_iter().take(most) {
        let of = now.get(name).cloned().unwrap_or_default();
        let mut row = vec![format!("`{name}`")];
        row.extend(beside(instructions, before));
        row.push(each(of.lines, goes).to_string());
        if sized {
            row.push(of.octets.to_string());
        }
        table.rows.push(row);
    }
    table
}

/// The instructions a frame of `case` by whose they are, in the order of its owners.
fn parts(case: &Case) -> Vec<u64> {
    let owners = case.owners.iter();
    owners.map(|of| each(*of, case.frames)).collect()
}

/// The cases of a subject whose program has a chip's devices behind its bus, by whose the instructions are, with their events and accesses.
fn over_devices((words, cases): &(&Words, Vec<&Case>)) -> Vec<Block> {
    let over = |case: &&&Case| case.bus == Some(Bus::Devices);
    if words.owners.is_empty() || !cases.iter().any(|case| over(&case)) {
        return Vec::new();
    }
    let rows = cases.iter().filter(over).map(|case| {
        let a_frame = |count: u64| hundredths(count, case.frames);
        let mut row = vec![case.name.clone()];
        row.extend(parts(case).iter().map(u64::to_string));
        row.extend(case.events.iter().copied().map(a_frame));
        row.extend(case.accesses.map(a_frame));
        row
    });
    let rows = rows.collect();
    let mut table = Table {
        heads: heads([("case", Column::Text)]),
        rows,
    };
    let owners = words.owners.iter().map(|owner| &owner.name);
    let names = owners.chain(&words.events);
    table
        .heads
        .extend(names.map(|name| (name.clone(), Column::Number)));
    table.heads.extend(heads([
        ("loads", Column::Number),
        ("stores", Column::Number),
    ]));
    vec![
        Block::Says(
            "Of them, over a chip's devices: the instructions by whose they are, what the program told of, and the \
             accesses of registers. Such an access waits for a bus, and is given no price here."
                .to_owned(),
        ),
        Block::Table(table),
    ]
}

/// The case of `name` among `before`.
fn named<'c>(before: Option<&'c [Case]>, name: &str) -> Option<&'c Case> {
    before.and_then(|before| before.iter().find(|case| case.name == name))
}

/// Of so many parts of a case one is the least that a branch of its own is drawn for.
const LEAST: u64 = 100;

/// The colours of the owners, in their order.
const COLOURS: [&str; MOST_OWNERS] = ["s1", "s2", "s3", "s4", "s5"];

/// What a branch is compared with.
#[derive(Clone, Copy)]
enum Before<'c> {
    /// Nothing is compared.
    Alone,
    /// The other revision has not these calls.
    New,
    /// The branch of the same calls in the other revision's case.
    Same(&'c Case, &'c Branch),
}

impl<'c> Before<'c> {
    /// The same for the function of `branch`, which this one called.
    fn under(self, branch: &Branch) -> Self {
        let Self::Same(was, parent) = self else {
            return self;
        };
        let mut under = parent.under.iter().filter_map(|at| was.tree.get(*at));
        let same = under.find(|under| under.name == branch.name);
        same.map_or(Self::New, |same| Self::Same(was, same))
    }

    /// Its instructions, and the frames that they are of.
    const fn whole(self) -> (u64, u64) {
        match self {
            Self::Alone | Self::New => (0, 1),
            Self::Same(was, branch) => (branch.whole, was.frames),
        }
    }

    /// `whole` of `frames` by the frame, if something is compared.
    fn told(self, (whole, frames): (u64, u64)) -> Option<u64> {
        match self {
            Self::Alone => None,
            Self::New | Self::Same(..) => Some(each(whole, frames)),
        }
    }
}

/// The tree of the calls of `case`, beside that `before`; the small ones of each branch are one.
fn branches(case: &Case, before: Before<'_>) -> Vec<page::Branch> {
    let (Some(mut top), mut before) = (case.tree.get(0), before) else {
        return Vec::new();
    };
    // What set the case up and waits for its end has no more than a thousandth of it beside the one that it called.
    while let Some(next) = top.under.first().and_then(|at| case.tree.get(*at))
        && top.whole.saturating_sub(next.whole) <= case.whole.instructions / 1_000
        && !next.under.is_empty()
        && next.own <= case.whole.instructions / 1_000
    {
        before = before.under(next);
        top = next;
    }
    let mut drawn = under(case, top, before);
    let above = case.tree.get(0).map_or(0, |all| all.whole);
    let above = each(above.saturating_sub(top.whole), case.frames);
    if above != 0 {
        drawn.push(small("what called them".to_owned(), above, None));
    }
    drawn
}

/// A branch of what has no colour.
fn small(name: String, whole: u64, before: Option<u64>) -> page::Branch {
    page::Branch {
        full: name.clone(),
        name,
        class: "free",
        whole,
        own: whole,
        before,
        ..page::Branch::default()
    }
}

/// The branches that `of` has under it.
fn under(case: &Case, of: &Branch, before: Before<'_>) -> Vec<page::Branch> {
    let least = (case.whole.instructions / LEAST).max(1);
    let (_, frames_before) = before.whole();
    let mut drawn = Vec::new();
    let (mut rest, mut rest_before, mut others) = (0_u64, 0_u64, 0_u64);
    let mut named = BTreeSet::new();
    for branch in of.under.iter().filter_map(|at| case.tree.get(*at)) {
        named.insert(branch.name.as_str());
        let was = before.under(branch);
        if branch.whole < least {
            rest = rest.saturating_add(branch.whole);
            rest_before = rest_before.saturating_add(was.whole().0);
            others = others.saturating_add(1);
            continue;
        }
        drawn.push(page::Branch {
            name: last_two(&branch.name),
            full: branch.name.clone(),
            class: COLOURS.get(branch.owner).copied().unwrap_or("s1"),
            whole: each(branch.whole, case.frames),
            own: each(branch.own, case.frames),
            says: match branch.calls {
                0 => "inlined".to_owned(),
                calls => format!("{} calls", hundredths(calls, case.frames)),
            },
            before: was.told(was.whole()),
            under: under(case, branch, was),
        });
    }
    let rest = each(rest, case.frames);
    let rest_before = before.told((rest_before, frames_before));
    // Of less than half an instruction a frame nothing is said.
    if others != 0 && (rest, rest_before.unwrap_or(0)) != (0, 0) {
        let name = match others {
            1 => "a small one".to_owned(),
            _ => format!("{others} small ones"),
        };
        drawn.push(small(name, rest, rest_before));
    }
    // One that is called no more is a branch of nothing now.
    if let Before::Same(was, parent) = before {
        let gone = parent.under.iter().filter_map(|at| was.tree.get(*at));
        let least = (was.whole.instructions / LEAST).max(1);
        for branch in gone {
            if !named.contains(branch.name.as_str()) && branch.whole >= least {
                drawn.push(page::Branch {
                    says: "gone".to_owned(),
                    full: branch.name.clone(),
                    ..small(
                        last_two(&branch.name),
                        0,
                        Some(each(branch.whole, was.frames)),
                    )
                });
            }
        }
    }
    drawn
}

/// The last two names of a path: the type and its function.
fn last_two(path: &str) -> String {
    let names: Vec<_> = path.rsplitn(3, "::").take(2).collect();
    names.into_iter().rev().collect::<Vec<_>>().join("::")
}

/// The steps, the functions and the copies of `case`, beside those of its namesake among `before`,
/// `most` functions of each list. One that `before` has not is counted there as nothing.
fn of_case(case: &Case, before: Option<&[Case]>, most: usize, trees: bool) -> Block {
    let was = named(before, &case.name);
    let mut steps = Table {
        heads: heads([("step", Column::Text)]),
        rows: Vec::new(),
    };
    steps
        .heads
        .extend(compared(before.is_some(), "before", "instructions"));
    for step in &case.words.steps {
        let of = |case: &Case| {
            let at = case.words.steps.iter().position(|of| of == step);
            let total = at.and_then(|at| case.steps.get(at)).copied();
            each(total.unwrap_or(0), case.frames)
        };
        let was = before.map(|_| was.map_or(0, of));
        if (of(case), was.unwrap_or(0)) != (0, 0) {
            let mut row = vec![format!("`{}`", last(step))];
            row.extend(beside(of(case), was));
            steps.rows.push(row);
        }
    }
    let mut blocks = Vec::new();
    if trees {
        let was = match (before, was) {
            (None, _) => Before::Alone,
            (Some(_), None) => Before::New,
            (Some(_), Some(was)) => was
                .tree
                .get(0)
                .map_or(Before::New, |top| Before::Same(was, top)),
        };
        blocks.push(Block::Says(
            "Who called whom, by the frame: a function's instructions with those of all under it, those of its own dark, and how \
             often it was called. What is inlined stands where it was written."
                .to_owned(),
        ));
        blocks.push(Block::Tree(branches(case, was), cost(case)));
    }
    if !steps.rows.is_empty() {
        blocks.push(Block::Says("Steps; one lies in another.".to_owned()));
        blocks.push(Block::Table(steps));
    }
    for (title, now, was) in [
        (
            "Functions as they were written, wherever they are inlined.",
            &case.written,
            was.map(|was| (&was.written, was.frames)),
        ),
        (
            "Functions of the image, with what is inlined in each.",
            &case.placed,
            was.map(|was| (&was.placed, was.frames)),
        ),
    ] {
        blocks.push(Block::Says(title.to_owned()));
        blocks.push(Block::Table(functions(
            (now, case.goes, case.frames),
            was,
            most,
        )));
    }
    blocks.extend(copiers(case, most));
    Block::Folds(case.name.clone(), blocks)
}

/// The whole report of `now`, beside `before` where there is one, `most` functions of each list. Of the cases of a way that
/// grows its curve stands for each, and `all` are the functions of the programs, where every case was counted.
fn blocks(
    now: &[Case],
    before: Option<&[Case]>,
    all: Option<&Functions>,
    (most, trees): (usize, bool),
) -> Vec<Block> {
    let growth = growth::blocks(now, before);
    let now: &Vec<_> = &alone(now);
    let before = before.map(alone);
    let before = before.as_deref();
    let of = |name: &str| named(before, name);
    let mut cases = Table {
        heads: heads([("case", Column::Text)]),
        rows: Vec::new(),
    };
    cases
        .heads
        .extend(compared(before.is_some(), "before", "instructions"));
    cases.heads.extend(heads([
        ("lines", Column::Number),
        ("around it", Column::Number),
    ]));
    for case in now {
        let was = before
            .map(|_| of(&case.name).map_or(0, |was| each(was.whole.instructions, was.frames)));
        let mut row = vec![case.name.clone()];
        row.extend(beside(each(case.whole.instructions, case.frames), was));
        row.push(each(case.whole.lines, case.goes).to_string());
        row.push(match of(&case.name) {
            Some(was) => format!(
                "{} (before {})",
                each(case.around, case.frames),
                each(was.around, was.frames)
            ),
            None => each(case.around, case.frames).to_string(),
        });
        cases.rows.push(row);
    }
    let mut blocks = vec![
        Block::Says(
            "Instructions a frame of what is counted, and what stands around it in the case apart. A case counts by what it \
             handles: a frame, a datagram, a segment, or a pass that has nothing. Lines are those of 64 octets of code that \
             one pass of the case runs through."
                .to_owned(),
        ),
        Block::Table(cases),
    ];
    if now.is_empty() {
        blocks.clear();
    }
    blocks.extend(growth);
    blocks.extend(all.iter().flat_map(|all| all.blocks(most)));
    let subjects = subjects(now);
    blocks.extend(subjects.iter().flat_map(over_devices));
    blocks.extend(copied(now, before));
    blocks.extend(subjects.iter().flat_map(conditions));
    blocks.extend(now.iter().map(|case| of_case(case, before, most, trees)));
    blocks
}

/// Those of `cases` that are no point of a way that grows.
fn alone(cases: &[Case]) -> Vec<Case> {
    let alone = cases.iter().filter(|case| case.point.is_none());
    alone.cloned().collect()
}

/// The report as Markdown, `most` functions of each list, with the trees of the calls where `trees`.
pub(crate) fn text(
    now: &[Case],
    before: Option<&[Case]>,
    all: Option<&Functions>,
    wanted: (usize, bool),
) -> String {
    markdown(&blocks(now, before, all, wanted))
}

/// So many rows has a list of the [`screen`].
const SCREEN: usize = 12;

/// How far a price moved, in thousandths of what it was; the whole of one that is new.
fn moved((_, was, now): &growth::Price) -> u64 {
    let was = was.unwrap_or(0);
    let by = now.abs_diff(was).saturating_mul(1_000);
    by.checked_div(was).unwrap_or(1_000)
}

/// What a reader wants first, on one screen: beside another revision what moved by a hundredth and more, the most first; the
/// dearest frames and prices; what is steep; and where the rest is.
pub(crate) fn screen(now: &[Case], before: Option<&[Case]>) -> String {
    let (single, was) = (alone(now), before.map(alone));
    let was = was.as_deref();
    let costs = single.iter().map(|case| {
        let was = named(was, &case.name).map(cost);
        (case.name.clone(), was, cost(case))
    });
    let mut costs: Vec<growth::Price> = costs.collect();
    let mut prices = growth::prices(now, before);
    let table = |rows: &[&growth::Price]| {
        let mut table = Table {
            heads: heads([("", Column::Text)]),
            rows: Vec::new(),
        };
        table
            .heads
            .extend(compared(before.is_some(), "before", "instructions"));
        table.rows.extend(rows.iter().map(|(name, was, now)| {
            let was = before.map(|_| was.unwrap_or(0));
            let mut row = vec![name.clone()];
            row.extend(beside(*now, was));
            row
        }));
        Block::Table(table)
    };
    let mut blocks = vec![Block::Says(format!(
        "{} cases by the frame, and {} prices of what grows by the go, in instructions.",
        costs.len(),
        prices.len()
    ))];
    if before.is_some() {
        let all = costs.iter().chain(&prices);
        let mut far: Vec<_> = all.filter(|of| moved(of) >= 10).collect();
        far.sort_by_key(|of| core::cmp::Reverse(moved(of)));
        blocks.push(Block::Says(match far.len() {
            0 => "Nothing moved by a hundredth.".to_owned(),
            count => format!("Moved by a hundredth and more: {count}, the most first."),
        }));
        far.truncate(SCREEN);
        if !far.is_empty() {
            blocks.push(table(&far));
        }
    }
    for (says, of) in [
        ("The dearest frames.", &mut costs),
        ("The dearest of what grows.", &mut prices),
    ] {
        of.sort_by_key(|(_, _, now)| core::cmp::Reverse(*now));
        let dearest: Vec<_> = of.iter().take(CALLS).collect();
        if !dearest.is_empty() {
            blocks.push(Block::Says(says.to_owned()));
            blocks.push(table(&dearest));
        }
    }
    if let Some(steepest) = growth::calls(now).filter(|of| !of.rows.is_empty()) {
        let says: Vec<_> = steepest.rows.iter().map(|row| row.says.as_str()).collect();
        blocks.push(Block::Says(format!("The steepest: {}.", says.join("; "))));
    }
    blocks.push(Block::Says(
        "The rest is on the page. `--case <name>` prints a case with its steps, its functions and its calls, `--at <numbers>` \
         beside it one point of what grows, and `--whole` everything."
            .to_owned(),
    ));
    markdown(&blocks)
}

/// So many cases stand among what calls for attention, of each kind.
const CALLS: usize = 3;

/// The instructions a frame of `case`.
fn cost(case: &Case) -> u64 {
    each(case.whole.instructions, case.frames)
}

/// What calls for attention: beside another revision what grew most, and the dearest frames.
fn calls(now: &[Case], before: Option<&[Case]>) -> Vec<Kind> {
    let mut kinds = Vec::new();
    if before.is_some() {
        let mut grew: Vec<_> = now
            .iter()
            .filter_map(|case| {
                let was = cost(named(before, &case.name)?);
                let more = cost(case).checked_sub(was).filter(|more| *more > 0)?;
                let thousandths = more.saturating_mul(1_000).checked_div(was)?;
                Some((thousandths, more, case))
            })
            .collect();
        grew.sort_by_key(|(thousandths, more, _)| core::cmp::Reverse((*thousandths, *more)));
        let rows = grew
            .into_iter()
            .take(CALLS)
            .map(|(thousandths, more, case)| {
                let says = format!(
                    "{}: {} instructions a frame more, {}.{} % of what it cost",
                    case.name,
                    page::grouped(more),
                    thousandths / 10,
                    thousandths % 10
                );
                // Less than a hundredth is no reason to look.
                let state = if thousandths < 10 {
                    State::Told
                } else {
                    State::Warn
                };
                Row::new(state, says, anchor(&case.name))
            });
        kinds.push(Kind {
            title: "What grew most",
            none: "No case costs more than before.",
            rows: rows.collect(),
        });
    }
    let mut dearest: Vec<_> = now.iter().collect();
    dearest.sort_by_key(|case| core::cmp::Reverse(cost(case)));
    let rows = dearest.into_iter().take(CALLS).map(|case| {
        let says = format!(
            "{}: {} instructions a frame",
            case.name,
            page::grouped(cost(case))
        );
        Row::new(State::Told, says, anchor(&case.name))
    });
    kinds.push(Kind {
        title: "The dearest frames",
        none: "No case was counted.",
        rows: rows.collect(),
    });
    kinds
}

/// The report as a page, whose heading says of which revisions it is.
pub(crate) fn page(
    now: &[Case],
    before: Option<&[Case]>,
    all: Option<&Functions>,
    of: &str,
) -> String {
    let tables = blocks(now, before, all, (PAGE_FUNCTIONS, true));
    let steepest = growth::calls(now);
    let now: &Vec<_> = &alone(now);
    let before = before.map(alone);
    let before = before.as_deref();
    let most = now
        .iter()
        .map(|case| each(case.whole.instructions, case.frames))
        .max()
        .unwrap_or(0);
    let mut attention = calls(now, before);
    attention.extend(steepest);
    let mut body = page::calls(&attention);
    body.push_str("<h2>The cases</h2>");
    for (words, cases) in subjects(now) {
        let whole = ["what is counted"];
        let owners = words.owners.iter().map(|owner| owner.name.as_str());
        let names: Vec<&str> = match words.owners.as_slice() {
            [] => whole.to_vec(),
            _ => owners.collect(),
        };
        let colours: Vec<_> = COLOURS.into_iter().zip(names).collect();
        body.push_str(&page::legend(&colours));
        body.push_str("<table class=\"bars\"><tbody>");
        for case in cases {
            let all = cost(case);
            let parts = match words.owners.as_slice() {
                [] => vec![all],
                _ => parts(case),
            };
            let parts: Vec<_> = colours
                .iter()
                .zip(parts)
                .map(|((class, name), of)| (of, *class, *name))
                .collect();
            body.push_str(&format!(
                "<tr><th>{}</th><td>{}</td><td class=\"n\">{}</td></tr>",
                page::escape(&case.name),
                page::stacked(&parts, most, "instructions a frame"),
                page::grouped(all),
            ));
        }
        body.push_str("</tbody></table>");
    }
    body.push_str(&html(&tables));
    page::document(
        "What a pass costs",
        "What the cases of the passes cost in instructions",
        &page::escape(of),
        &body,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    use crate::copies::{Copied, Copy};
    use crate::words::{Condition, Owner, Price, Turn};

    fn of(instructions: u64, lines: u64) -> Of {
        Of {
            instructions,
            lines,
            octets: 0,
        }
    }

    /// Words with these owners, two events, a step and a condition.
    fn words() -> Arc<Words> {
        let owner = |name: &str| Owner {
            name: name.to_owned(),
            of: Vec::new(),
            turn: Turn::First,
        };
        let price = |name: &str, hundredths| Price {
            name: name.to_owned(),
            hundredths,
        };
        Arc::new(Words {
            owners: vec![owner("the engine"), owner("the driver")],
            events: vec!["rounds".to_owned(), "wakes".to_owned()],
            steps: vec!["oer_a::gone".to_owned(), "oer_a::Engine::intake".to_owned()],
            condition: Some(Condition {
                says: "what it may cost".to_owned(),
                prices: vec![price("cached", 210), price("as on the board", 370)],
                most: vec![Most {
                    cases: "received together".to_owned(),
                    cycles: 26_900,
                }],
            }),
            ..Words::default()
        })
    }

    fn case(functions: &[(&str, u64)]) -> Case {
        Case {
            name: String::from("sent"),
            goes: 2,
            frames: 4,
            whole: of(functions.iter().map(|(_, of)| of).sum(), 10),
            written: functions
                .iter()
                .map(|(name, instructions)| ((*name).to_owned(), of(*instructions, 6)))
                .collect(),
            ..Case::default()
        }
    }

    /// Beside another revision what moved stands first, the most at its head, and a hair's breadth not at all; the dearest
    /// stand in any case, and no case's functions do.
    #[test]
    fn a_screen_has_what_moved_and_what_is_dear_and_no_more() {
        let named = |name: &str, instructions| Case {
            name: name.to_owned(),
            ..case(&[("oer_a::gone", instructions)])
        };
        let before = [
            named("dear", 40_000),
            named("grew", 400),
            named("fell", 4_000),
        ];
        let now = [
            named("dear", 40_100),
            named("grew", 800),
            named("fell", 3_600),
        ];
        let text = screen(&now, Some(&before));
        let moved = text
            .split("The dearest frames.")
            .next()
            .expect("the first part");
        assert!(moved.contains("more: 2, the most first"), "{moved}");
        let (grew, fell) = (moved.find("| grew |"), moved.find("| fell |"));
        assert!(grew.is_some() && grew < fell, "{moved}");
        assert!(!moved.contains("| dear |"), "{moved}");
        assert!(
            text.contains("| dear |") && !text.contains("oer_a::gone"),
            "{text}"
        );
        let text = screen(&now, None);
        assert!(!text.contains("Moved"), "{text}");
        assert!(text.lines().count() < 50, "{text}");
    }

    /// State and the frames' octets stand apart, by the frame, and the largest of each stand first.
    #[test]
    fn a_case_tells_what_it_copies_and_who_asked() {
        let copy = |moved, by: &str, octets, times| {
            let by = by.to_owned();
            let copied = Copied {
                times,
                instructions: times.saturating_mul(10),
            };
            (Copy { moved, by, octets }, copied)
        };
        let now = Case {
            copies: Copies::from([
                copy(Moved::State, "`a`", 8, 2),
                copy(Moved::State, "`b`", 64, 4),
                copy(Moved::Frame, "`c`", 34, 4),
            ]),
            ..case(&[("one", 4)])
        };
        let before = Case {
            copies: Copies::from([copy(Moved::State, "`b`", 64, 8)]),
            ..case(&[("one", 4)])
        };
        let alone = text(std::slice::from_ref(&now), None, None, (9, false));
        assert!(
            alone.contains("| sent | 68 | 1.50 | 34 | 1.00 |"),
            "{alone}"
        );
        let rows = "| `b` | 64 | 1.00 | 64 | 10 |\n| `a` | 8 | 0.50 | 4 | 5 |\n";
        assert!(alone.contains(rows), "{alone}");
        let of_both = text(&[now], Some(&[before]), None, (9, false));
        let row = "| sent | 128 | 68 | -60 (-46 %) | 1.50 | 34 | 1.00 |";
        assert!(of_both.contains(row), "{of_both}");
    }

    /// A case over a chip's devices has its instructions by whose they are, its events and its accesses by the frame; one
    /// over nothing has no row of them.
    #[test]
    fn a_case_over_devices_has_its_owners_apart() {
        let model = Case {
            words: words(),
            bus: Some(Bus::Nothing),
            owners: vec![400, 0],
            ..case(&[("a", 400)])
        };
        let port = Case {
            name: String::from("port sent"),
            bus: Some(Bus::Devices),
            owners: vec![300, 100],
            events: vec![6, 4],
            accesses: [2, 0],
            ..model.clone()
        };
        let text = text(&[model, port], None, None, (1, false));
        for row in [
            "| case | the engine | the driver | rounds | wakes | loads | stores |",
            "| port sent | 75 | 25 | 1.50 | 1.00 | 0.50 | 0.00 |",
        ] {
            assert!(text.contains(row), "{row}\n{text}");
        }
        assert!(!text.contains("| sent | 100 | 0 |"));
    }

    /// A step is beside its namesake of the other revision, wherever that has it among its own.
    #[test]
    fn a_step_stands_beside_the_same_one_before() {
        let now = Case {
            words: words(),
            steps: vec![0, 400],
            ..case(&[("a", 400)])
        };
        let before = Case {
            words: Arc::new(Words {
                steps: vec!["oer_a::Engine::intake".to_owned()],
                ..Words::default()
            }),
            steps: vec![800],
            ..case(&[("a", 800)])
        };
        let text = text(&[now], Some(&[before]), None, (1, false));
        let row = "| `intake` | 200 | 100 | -100 (-50 %) |";
        assert!(text.contains(row), "{text}");
    }

    /// Two subjects have a table each, by their own owners, and one without words is counted whole.
    #[test]
    fn a_subject_has_its_own_owners() {
        let radio = Case {
            words: words(),
            bus: Some(Bus::Devices),
            owners: vec![300, 100],
            events: vec![0, 0],
            ..case(&[("a", 400)])
        };
        let plain = Case {
            name: String::from("sealed"),
            bus: Some(Bus::Nothing),
            ..case(&[("a", 400)])
        };
        let page = page(&[radio, plain], None, None, "a");
        assert!(
            page.contains("<title>the driver: 25 instructions a frame</title>"),
            "{page}"
        );
        assert!(
            page.contains("<title>what is counted: 100 instructions a frame</title>"),
            "{page}"
        );
    }

    #[test]
    fn an_aggregate_stands_beside_what_a_packet_may_cost() {
        let together = Case {
            name: String::from("received together with 1 client"),
            words: words(),
            ..case(&[("one", 40_000)])
        };
        let other = || Case {
            words: words(),
            ..case(&[("one", 4)])
        };
        let of_both = text(&[together, other()], None, None, (9, false));
        assert!(
            of_both.contains("| received together with 1 client | 21000 | 37000 | 26900 |"),
            "{of_both}"
        );
        assert!(!text(&[other()], None, None, (9, false)).contains("may cost"));
    }

    #[test]
    fn a_function_that_is_gone_or_new_has_its_row() {
        let text = text(
            &[case(&[("stays", 400), ("comes", 200)])],
            Some(&[case(&[("stays", 800), ("goes", 1_200)])]),
            None,
            (9, false),
        );
        for row in [
            "| sent | 500 | 150 | -350 (-70 %) | 5 | 0 (before 0) |",
            "| `goes` | 300 | 0 | -300 (-100 %) | 0 |",
            "| `stays` | 200 | 100 | -100 (-50 %) | 3 |",
            "| `comes` | 0 | 50 | +50 (new) | 3 |",
        ] {
            assert!(text.contains(row), "{row}\n{text}");
        }
    }

    /// The page begins with the cases that grew, the most of its own cost first, and the dearest.
    #[test]
    fn what_grew_and_what_is_dearest_call_for_attention() {
        let of = |name: &str, instructions| Case {
            name: name.to_owned(),
            ..case(&[("a", instructions)])
        };
        let now = [
            of("small", 440),
            of("large", 40_400),
            of("cheaper", 400),
            of("as it was", 800),
        ];
        let before = [
            of("small", 400),
            of("large", 40_000),
            of("cheaper", 800),
            of("as it was", 800),
        ];
        let says = |kinds: &[Kind]| -> Vec<Vec<String>> {
            let of_kind = |kind: &Kind| kind.rows.iter().map(|row| row.says.clone()).collect();
            kinds.iter().map(of_kind).collect()
        };
        let dearest = vec![
            "large: 10\u{202f}100 instructions a frame".to_owned(),
            "as it was: 200 instructions a frame".to_owned(),
            "small: 110 instructions a frame".to_owned(),
        ];
        assert_eq!(
            says(&calls(&now, Some(&before))),
            [
                vec![
                    "small: 10 instructions a frame more, 10.0 % of what it cost".to_owned(),
                    "large: 100 instructions a frame more, 1.0 % of what it cost".to_owned(),
                ],
                dearest.clone(),
            ]
        );
        assert_eq!(says(&calls(&now, None)), [dearest]);
        let states = |before: &[Case]| -> Vec<State> {
            let kinds = calls(&now, Some(before));
            kinds
                .iter()
                .take(1)
                .flat_map(|kind| &kind.rows)
                .map(|row| row.state)
                .collect()
        };
        assert_eq!(states(&[of("large", 40_000)]), [State::Warn]);
        assert_eq!(states(&[of("large", 40_004)]), [State::Told]);
        assert!(page(&now, None, None, "a").contains("<a href=\"#as-it-was\">as it was: 200"));
    }

    /// The page has each case's parts as a bar whose hovers name them, and what the text has.
    #[test]
    fn the_page_has_a_bar_of_each_case_s_parts_and_the_text_s_tables() {
        let port = Case {
            name: String::from("port <sent>"),
            words: words(),
            bus: Some(Bus::Devices),
            owners: vec![300, 100],
            events: vec![0, 0],
            ..case(&[("a", 400)])
        };
        let before = case(&[("a", 800)]);
        let page = page(
            &[port, case(&[("a", 400)])],
            Some(&[before]),
            None,
            "a beside b",
        );
        for part in [
            "<th>port &lt;sent&gt;</th>",
            "<title>the engine: 75 instructions a frame</title>",
            "<title>the driver: 25 instructions a frame</title>",
            "<div class=\"meta\">a beside b</div>",
            "<td class=\"n good\" data-head=\"change\">-100 (-50 %)</td>",
            "<details id=\"sent\"><summary>sent</summary>",
        ] {
            assert!(page.contains(part), "{part}\n{page}");
        }
        assert!(!page.contains("<script"));
        assert!(!page.contains("the driver: 0"));
    }

    /// A branch has its difference to the same calls before, what is small is one, and what is called no more is there.
    #[test]
    fn the_calls_stand_beside_those_before() {
        let of = |chains: &[(&[&str], u64, u64)]| {
            let tree = crate::calls::Tree::of(chains);
            Case {
                whole: of(tree.get(0).unwrap().whole, 1),
                tree,
                ..case(&[])
            }
        };
        let now = of(&[
            (&["oer_a::E::turn"], 4_000, 8),
            (&["oer_a::E::turn", "oer_a::E::asks"], 8_000, 0),
            (&["oer_a::E::turn", "oer_a::E::tiny"], 4, 0),
        ]);
        let before = of(&[
            (&["oer_a::E::turn"], 4_000, 8),
            (&["oer_a::E::turn", "oer_a::E::asks"], 4_000, 0),
            (&["oer_a::E::turn", "oer_a::E::walks"], 800, 4),
        ]);
        let text = text(&[now], Some(&[before]), None, (1, true));
        let list = "- 3001 `oer_a::E::turn`, 1000 of its own, 2.00 calls (before 2200)\n  \
                    - 2000 `oer_a::E::asks`, inlined (before 1000)\n  \
                    - 1 `a small one` (before 0)\n  \
                    - 0 `oer_a::E::walks`, gone (before 200)\n";
        assert!(text.contains(list), "{text}");
    }
}
