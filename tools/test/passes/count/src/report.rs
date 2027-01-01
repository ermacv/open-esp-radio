//! The report: what the counts say, as blocks that are written as Markdown or as a page.

use std::collections::{BTreeMap, BTreeSet};

use oer_build_image_report::attention::{Kind, Row, State};
use oer_build_image_report::page;

use crate::copies::{Copies, Moved, largest, total};
use crate::count::{Case, Of, STEPS};
use crate::document::{Block, Column, Table, anchor, html, markdown};

/// What a packet of an aggregate may cost in cycles, both harts together and everything on them
/// counted: the condition of the throughput that is asked for, 112 Mb/s received.
const CONDITIONS: [(&str, u64); 2] = [("received together", 26_900), ("sent together", 24_700)];

/// Hundredths of a cycle an instruction takes: with its code in the cache, and as a board ran whole
/// passes of the engine, the waits for lines among them.
const PRICES: [u64; 2] = [210, 370];

/// The functions of each list on the page.
const PAGE_FUNCTIONS: usize = 60;

fn heads<const N: usize>(heads: [(&str, Column); N]) -> Vec<(String, Column)> {
    heads
        .into_iter()
        .map(|(head, column)| (head.to_owned(), column))
        .collect()
}

/// The engine's part of [`CONDITIONS`]; nothing where no case is under one.
fn conditions(now: &[Case]) -> Vec<Block> {
    let mut rows = Vec::new();
    for case in now {
        let Some((_, most)) = CONDITIONS
            .iter()
            .find(|(name, _)| case.name.starts_with(name))
        else {
            continue;
        };
        let instructions = each(case.engine.instructions, case.frames);
        let [cached, seen] = PRICES.map(|price| instructions.saturating_mul(price) / 100);
        rows.push(vec![
            case.name.clone(),
            cached.to_string(),
            seen.to_string(),
            most.to_string(),
        ]);
    }
    if rows.is_empty() {
        return Vec::new();
    }
    vec![
        Block::Says(
            "The same in cycles a packet, beside what one may cost on both harts together, with the \
             port, the network's stack and the application in it. An instruction is 2.1 cycles with its \
             code in the cache, and 3.7 as a board ran whole passes."
                .to_owned(),
        ),
        Block::Table(Table {
            heads: heads([
                ("case", Column::Text),
                ("the engine, cached", Column::Number),
                ("the engine, as on the board", Column::Number),
                ("may cost, all of it", Column::Number),
            ]),
            rows,
        }),
    ]
}

/// `total` over `count`, to the nearest.
fn each(total: u64, count: u64) -> u64 {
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

/// The instructions a frame of `case` by whose they are: the engine's, the driver's, the bridge's
/// two ends and the network's.
fn parts(case: &Case) -> [u64; 5] {
    let others = [case.driver, case.bridge, case.network, case.service];
    let engine = others.iter().fold(case.engine.instructions, |left, of| {
        left.saturating_sub(*of)
    });
    let [driver, bridge, network, service] = others;
    [engine, driver, bridge, network, service].map(|of| each(of, case.frames))
}

/// The cases over the chip's own port, by whose the instructions are, with their accesses and wakes.
fn over_the_port(now: &[Case]) -> Vec<Block> {
    if now.iter().all(|case| case.driver == 0) {
        return Vec::new();
    }
    let rows = now.iter().filter(|case| case.driver != 0).map(|case| {
        let a_frame = |count: u64| hundredths(count, case.frames);
        let mut row = vec![case.name.clone()];
        row.extend(parts(case).map(|of| of.to_string()));
        row.push(a_frame(case.rounds));
        row.extend(case.accesses.map(a_frame));
        row.extend(case.wakes.map(a_frame));
        row
    });
    vec![
        Block::Says(
            "Of them, over the chip's own port. A round is a turn of the data's level. An access of a register waits for \
             a bus, and is given no price here. The bridge has two ends: the radio's runs in its rounds, and the \
             network's in a turn of its own, on another hart where the image has two. A wake tells the end that it names. \
             The cases of a station and of an access point have the network's service too, and one hart's order."
                .to_owned(),
        ),
        Block::Table(Table {
            heads: heads([
                ("case", Column::Text),
                ("the engine", Column::Number),
                ("the driver", Column::Number),
                ("the bridge, the radio's end", Column::Number),
                ("the network's end", Column::Number),
                ("the network", Column::Number),
                ("rounds", Column::Number),
                ("loads", Column::Number),
                ("stores", Column::Number),
                ("wakes of the radio", Column::Number),
                ("of the network", Column::Number),
            ]),
            rows: rows.collect(),
        }),
    ]
}

/// The case of `name` among `before`.
fn named<'c>(before: Option<&'c [Case]>, name: &str) -> Option<&'c Case> {
    before.and_then(|before| before.iter().find(|case| case.name == name))
}

/// The steps, the functions and the copies of `case`, beside those of its namesake among `before`,
/// `most` functions of each list. One that `before` has not is counted there as nothing.
fn of_case(case: &Case, before: Option<&[Case]>, most: usize) -> Block {
    let was = named(before, &case.name);
    let mut steps = Table {
        heads: heads([("step", Column::Text)]),
        rows: Vec::new(),
    };
    steps
        .heads
        .extend(compared(before.is_some(), "before", "instructions"));
    for (at, step) in STEPS.iter().enumerate() {
        let of = |case: &Case| {
            let total = case.steps.get(at).copied().unwrap_or(0);
            each(total, case.frames)
        };
        let was = before.map(|_| was.map_or(0, of));
        if (of(case), was.unwrap_or(0)) != (0, 0) {
            let mut row = vec![format!("`{step}`")];
            row.extend(beside(of(case), was));
            steps.rows.push(row);
        }
    }
    let mut blocks = vec![
        Block::Says("Steps; one lies in another.".to_owned()),
        Block::Table(steps),
    ];
    for (title, now, was) in [
        (
            "Functions as they were written, wherever they are inlined.",
            &case.written,
            was.map(|was| (&was.written, was.frames)),
        ),
        (
            "Functions of the image, with what is inlined in each: what `#[hot]` can move.",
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

/// The whole report of `now`, beside `before` where there is one, `most` functions of each list.
fn blocks(now: &[Case], before: Option<&[Case]>, most: usize) -> Vec<Block> {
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
        ("port and network", Column::Number),
    ]));
    for case in now {
        let was = before
            .map(|_| of(&case.name).map_or(0, |was| each(was.engine.instructions, was.frames)));
        let mut row = vec![case.name.clone()];
        row.extend(beside(each(case.engine.instructions, case.frames), was));
        row.push(each(case.engine.lines, case.goes).to_string());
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
            "Instructions a frame of the data engine, or of the network's service in its own cases, \
             the model of the port and the network of a case apart. Lines are those of 64 octets of code that one pass of the case runs through."
                .to_owned(),
        ),
        Block::Table(cases),
    ];
    blocks.extend(over_the_port(now));
    blocks.extend(copied(now, before));
    blocks.extend(conditions(now));
    blocks.extend(now.iter().map(|case| of_case(case, before, most)));
    blocks
}

/// The report as Markdown, `most` functions of each list.
pub(crate) fn text(now: &[Case], before: Option<&[Case]>, most: usize) -> String {
    markdown(&blocks(now, before, most))
}

/// So many cases stand among what calls for attention, of each kind.
const CALLS: usize = 3;

/// The engine's instructions a frame of `case`.
fn engine(case: &Case) -> u64 {
    each(case.engine.instructions, case.frames)
}

/// What calls for attention: beside another revision what grew most, and the dearest frames.
fn calls(now: &[Case], before: Option<&[Case]>) -> Vec<Kind> {
    let mut kinds = Vec::new();
    if before.is_some() {
        let mut grew: Vec<_> = now
            .iter()
            .filter_map(|case| {
                let was = engine(named(before, &case.name)?);
                let more = engine(case).checked_sub(was).filter(|more| *more > 0)?;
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
    dearest.sort_by_key(|case| core::cmp::Reverse(engine(case)));
    let rows = dearest.into_iter().take(CALLS).map(|case| {
        let says = format!(
            "{}: {} instructions a frame",
            case.name,
            page::grouped(engine(case))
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
pub(crate) fn page(now: &[Case], before: Option<&[Case]>, of: &str) -> String {
    const PARTS: [(&str, &str); 5] = [
        ("s1", "the engine"),
        ("s2", "the driver"),
        ("s3", "the bridge, the radio's end"),
        ("s4", "the bridge, the network's end"),
        ("s5", "the network"),
    ];
    let most = now
        .iter()
        .map(|case| each(case.engine.instructions, case.frames))
        .max()
        .unwrap_or(0);
    let mut body = page::calls(&calls(now, before));
    body.push_str("<h2>The cases</h2>");
    body.push_str(&page::legend(&PARTS));
    body.push_str("<table class=\"bars\"><tbody>");
    for case in now {
        let parts: Vec<_> = PARTS
            .iter()
            .zip(parts(case))
            .map(|((class, name), of)| (of, *class, *name))
            .collect();
        body.push_str(&format!(
            "<tr><th>{}</th><td>{}</td><td class=\"n\">{}</td></tr>",
            page::escape(&case.name),
            page::stacked(&parts, most, "instructions a frame"),
            page::grouped(each(case.engine.instructions, case.frames)),
        ));
    }
    body.push_str("</tbody></table>");
    body.push_str(&html(&blocks(now, before, PAGE_FUNCTIONS)));
    page::document(
        "What a pass costs",
        "What a pass of the data engine and a turn of the network cost",
        &page::escape(of),
        &body,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::copies::{Copied, Copy};

    fn of(instructions: u64, lines: u64) -> Of {
        Of {
            instructions,
            lines,
            octets: 0,
        }
    }

    fn case(functions: &[(&str, u64)]) -> Case {
        Case {
            name: String::from("sent"),
            goes: 2,
            frames: 4,
            engine: of(functions.iter().map(|(_, of)| of).sum(), 10),
            written: functions
                .iter()
                .map(|(name, instructions)| ((*name).to_owned(), of(*instructions, 6)))
                .collect(),
            ..Case::default()
        }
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
        let alone = text(std::slice::from_ref(&now), None, 9);
        assert!(
            alone.contains("| sent | 68 | 1.50 | 34 | 1.00 |"),
            "{alone}"
        );
        let rows = "| `b` | 64 | 1.00 | 64 | 10 |\n| `a` | 8 | 0.50 | 4 | 5 |\n";
        assert!(alone.contains(rows), "{alone}");
        let of_both = text(&[now], Some(&[before]), 9);
        let row = "| sent | 128 | 68 | -60 (-46 %) | 1.50 | 34 | 1.00 |";
        assert!(of_both.contains(row), "{of_both}");
    }

    /// A case over the chip's port has its driver's part, its rounds and its accesses by the frame; one over the
    /// model has no row of them.
    #[test]
    fn a_case_over_the_port_has_its_driver_apart() {
        let model = case(&[("a", 400)]);
        let port = Case {
            name: String::from("port sent"),
            driver: 100,
            bridge: 40,
            network: 60,
            service: 20,
            wakes: [4, 2],
            rounds: 6,
            accesses: [2, 0],
            ..case(&[("a", 400)])
        };
        let text = text(&[model, port], None, 1);
        assert!(
            text.contains(
                "| port sent | 45 | 25 | 10 | 15 | 5 | 1.50 | 0.50 | 0.00 | 1.00 | 0.50 |"
            ),
            "{text}"
        );
        assert!(!text.contains("| sent | 50 |"));
    }

    #[test]
    fn an_aggregate_stands_beside_what_a_packet_may_cost() {
        let together = Case {
            name: String::from("received together with 1 client"),
            ..case(&[("one", 40_000)])
        };
        let of_both = text(&[together, case(&[("one", 4)])], None, 9);
        assert!(
            of_both.contains("| received together with 1 client | 21000 | 37000 | 26900 |"),
            "{of_both}"
        );
        assert!(!text(&[case(&[("one", 4)])], None, 9).contains("may cost"));
    }

    #[test]
    fn a_function_that_is_gone_or_new_has_its_row() {
        let text = text(
            &[case(&[("stays", 400), ("comes", 200)])],
            Some(&[case(&[("stays", 800), ("goes", 1_200)])]),
            9,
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
        assert!(page(&now, None, "a").contains("<a href=\"#as-it-was\">as it was: 200"));
    }

    /// The page has each case's parts as a bar whose hovers name them, and what the text has.
    #[test]
    fn the_page_has_a_bar_of_each_case_s_parts_and_the_text_s_tables() {
        let port = Case {
            name: String::from("port <sent>"),
            driver: 100,
            ..case(&[("a", 400)])
        };
        let before = case(&[("a", 800)]);
        let page = page(&[port, case(&[("a", 400)])], Some(&[before]), "a beside b");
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
}
