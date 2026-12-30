//! The report: Markdown, as a run of CI shows it.

use std::collections::{BTreeMap, BTreeSet};

use crate::copies::{Copies, Moved, largest, total};
use crate::count::{Case, Of, STEPS};

/// What a packet of an aggregate may cost in cycles, both harts together and everything on them
/// counted: the condition of the throughput that is asked for, 112 Mb/s received.
const CONDITIONS: [(&str, u64); 2] = [("received together", 26_900), ("sent together", 24_700)];

/// Hundredths of a cycle an instruction takes: with its code in the cache, and as a board ran whole
/// passes of the engine, the waits for lines among them.
const PRICES: [u64; 2] = [210, 370];

/// The engine's part of [`CONDITIONS`].
fn conditions(now: &[Case]) -> String {
    let mut text = String::new();
    for case in now {
        let Some((_, most)) = CONDITIONS
            .iter()
            .find(|(name, _)| case.name.starts_with(name))
        else {
            continue;
        };
        let instructions = each(case.engine.instructions, case.frames);
        let [cached, seen] = PRICES.map(|price| instructions.saturating_mul(price) / 100);
        text.push_str(&format!("| {} | {cached} | {seen} | {most} |\n", case.name));
    }
    if text.is_empty() {
        return text;
    }
    format!(
        "\nThe same in cycles a packet, beside what one may cost on both harts together, with the \
         port, the network's stack and the application in it. An instruction is 2.1 cycles with its \
         code in the cache, and 3.7 as a board ran whole passes.\n\n\
         | case | the engine, cached | the engine, as on the board | may cost, all of it |\n\
         |---|---:|---:|---:|\n{text}"
    )
}

/// `total` over `count`, to the nearest.
fn each(total: u64, count: u64) -> u64 {
    total
        .saturating_add(count / 2)
        .checked_div(count)
        .unwrap_or(0)
}

/// `now` beside `before`: the two and the difference; `now` alone without another checkout.
fn beside(now: u64, before: Option<u64>) -> String {
    let Some(before) = before else {
        return format!("{now} |");
    };
    let more = i128::from(now).saturating_sub(i128::from(before));
    let part = match more.saturating_mul(100).checked_div(i128::from(before)) {
        Some(part) => format!("{part:+} %"),
        None => String::from("new"),
    };
    match more {
        0 => format!("{before} | {now} | |"),
        _ => format!("{before} | {now} | {more:+} ({part}) |"),
    }
}

/// The heads of [`beside`]'s cells.
const fn heads(compared: bool) -> (&'static str, &'static str) {
    if compared {
        (" before | now | |", "---:|---:|---:|")
    } else {
        (" instructions |", "---:|")
    }
}

/// `count` over `frames`, in hundredths.
fn hundredths(count: u64, frames: u64) -> String {
    let of = each(count.saturating_mul(100), frames);
    format!("{}.{:02}", of / 100, of % 100)
}

/// What each case copies a frame, the program's state apart from the frames' octets.
fn copied(now: &[Case], before: Option<&[Case]>) -> String {
    let (head, line) = match before {
        Some(_) => (" state, before | now | |", "---:|---:|---:|"),
        None => (" state, octets |", "---:|"),
    };
    let mut text = format!(
        "\nWhat is copied a frame by calls of `memcpy` and `memmove`. State is a value of the program's that moves; the \
         frames' are octets copied as a slice, the headers written into them too. A copy that the compiler makes in place \
         is not among them. Who asked for each stands in the case.\n\n\
         | case |{head} copies | the frames', octets | copies |\n|---|{line}---:|---:|---:|\n"
    );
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
        text.push_str(&format!(
            "| {} | {} {times} | {frame} | {of_frame} |\n",
            case.name,
            beside(state, was)
        ));
    }
    text
}

/// Who copied in a case, `most` of each kind, those that move the most first.
fn copiers(text: &mut String, case: &Case, most: usize) {
    for (moved, title) in [
        (Moved::State, "State that is copied"),
        (Moved::Frame, "Octets of frames that are copied"),
    ] {
        let rows = largest(&case.copies, moved);
        if rows.is_empty() {
            continue;
        }
        text.push_str(&format!(
            "\n{title}, by who asked for it, a frame.\n\n| who | octets of one | copies | octets | instructions |\n|---|---:|---:|---:|---:|\n"
        ));
        for (copy, copied) in rows.into_iter().take(most) {
            text.push_str(&format!(
                "| {} | {} | {} | {} | {} |\n",
                copy.by,
                copy.octets,
                hundredths(copied.times, case.frames),
                each(copied.times.saturating_mul(copy.octets.into()), case.frames),
                each(copied.instructions, case.frames),
            ));
        }
    }
}

fn functions(
    text: &mut String,
    (now, goes, frames): (&BTreeMap<String, Of>, u64, u64),
    before: Option<(&BTreeMap<String, Of>, u64)>,
    most: usize,
) {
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
    let (head, line) = heads(before.is_some());
    let (octets, under) = if sized {
        (" octets |", "---:|")
    } else {
        ("", "")
    };
    text.push_str(&format!(
        "| function |{head} lines |{octets}\n|---|{line}---:|{under}\n"
    ));
    for (instructions, before, name) in rows.into_iter().take(most) {
        let of = now.get(name).cloned().unwrap_or_default();
        text.push_str(&format!(
            "| `{name}` | {} {} |",
            beside(instructions, before),
            each(of.lines, goes)
        ));
        if sized {
            text.push_str(&format!(" {} |", of.octets));
        }
        text.push('\n');
    }
}

/// The whole report of `now`, beside `before` where there is one, `most` functions of each list.
pub(crate) fn text(now: &[Case], before: Option<&[Case]>, most: usize) -> String {
    let mut text = String::from(
        "Instructions a frame of the data engine, or of the network's service in its own cases, \
         the model of the port and the network of a case apart. Lines are those of 64 octets of code that one pass of the case runs through.\n\n",
    );
    let of = |name: &str| before.and_then(|before| before.iter().find(|case| case.name == name));
    let (head, line) = heads(before.is_some());
    text.push_str(&format!(
        "| case |{head} lines | port and network |\n|---|{line}---:|---:|\n"
    ));
    for case in now {
        let was = before
            .map(|_| of(&case.name).map_or(0, |was| each(was.engine.instructions, was.frames)));
        text.push_str(&format!(
            "| {} | {} {} | {} |\n",
            case.name,
            beside(each(case.engine.instructions, case.frames), was),
            each(case.engine.lines, case.goes),
            match of(&case.name) {
                Some(was) => format!(
                    "{} (before {})",
                    each(case.around, case.frames),
                    each(was.around, was.frames)
                ),
                None => each(case.around, case.frames).to_string(),
            }
        ));
    }
    if now.iter().any(|case| case.driver != 0) {
        text.push_str(
            "\nOf them, over the chip's own port. A round is a turn of the radio's level. An access of a register waits for \
             a bus, and is given no price here. The bridge has two ends: the radio's runs in its rounds, and the \
             network's in a turn of its own, on another hart where the image has two. A wake tells the end that it names. \
             The station's cases have the network's service too, and one hart's order.\n\n\
             | case | the engine | the driver | the bridge, the radio's end | the network's end | the network | rounds | loads | stores | \
             wakes of the radio | of the network |\n|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|\n",
        );
        for case in now.iter().filter(|case| case.driver != 0) {
            let a_frame = |count: u64| hundredths(count, case.frames);
            let [loads, stores] = case.accesses.map(a_frame);
            let [radio, network] = case.wakes.map(a_frame);
            let others = [case.driver, case.bridge, case.network, case.service];
            text.push_str(&format!(
                "| {} | {} | {} | {} | {} | {} | {} | {loads} | {stores} | {radio} | {network} |\n",
                case.name,
                each(
                    others.iter().fold(case.engine.instructions, |left, of| left
                        .saturating_sub(*of)),
                    case.frames
                ),
                each(case.driver, case.frames),
                each(case.bridge, case.frames),
                each(case.network, case.frames),
                each(case.service, case.frames),
                a_frame(case.rounds),
            ));
        }
    }
    text.push_str(&copied(now, before));
    text.push_str(&conditions(now));
    for case in now {
        let was = of(&case.name);
        text.push_str(&format!("\n<details><summary>{}</summary>\n\nSteps; one lies in another.\n\n| step |{head}\n|---|{line}\n",
            case.name
        ));
        for (at, step) in STEPS.iter().enumerate() {
            let of = |case: &Case| {
                let total = case.steps.get(at).copied().unwrap_or(0);
                each(total, case.frames)
            };
            let was = before.map(|_| was.map_or(0, of));
            if (of(case), was.unwrap_or(0)) != (0, 0) {
                text.push_str(&format!("| `{step}` | {}\n", beside(of(case), was)));
            }
        }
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
            text.push_str(&format!("\n{title}\n\n"));
            functions(&mut text, (now, case.goes, case.frames), was, most);
        }
        copiers(&mut text, case, most);
        text.push_str("\n</details>\n");
    }
    text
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
}
