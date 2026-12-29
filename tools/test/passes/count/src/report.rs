//! The report: Markdown, as a run of CI shows it.

use std::collections::{BTreeMap, BTreeSet};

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
             a bus, and is given no price here.\n\n| case | the engine | the driver | rounds | loads | stores |\n|---|---:|---:|---:|---:|---:|\n",
        );
        for case in now.iter().filter(|case| case.driver != 0) {
            let a_frame = |count: u64| {
                let hundredths = each(count.saturating_mul(100), case.frames);
                format!("{}.{:02}", hundredths / 100, hundredths % 100)
            };
            let [loads, stores] = case.accesses.map(a_frame);
            text.push_str(&format!(
                "| {} | {} | {} | {} | {loads} | {stores} |\n",
                case.name,
                each(
                    case.engine.instructions.saturating_sub(case.driver),
                    case.frames
                ),
                each(case.driver, case.frames),
                a_frame(case.rounds),
            ));
        }
    }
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
        text.push_str("\n</details>\n");
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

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

    /// A case over the chip's port has its driver's part, its rounds and its accesses by the frame; one over the
    /// model has no row of them.
    #[test]
    fn a_case_over_the_port_has_its_driver_apart() {
        let model = case(&[("a", 400)]);
        let port = Case {
            name: String::from("port sent"),
            driver: 100,
            rounds: 6,
            accesses: [2, 0],
            ..case(&[("a", 400)])
        };
        let text = text(&[model, port], None, 1);
        assert!(
            text.contains("| port sent | 75 | 25 | 1.50 | 0.50 | 0.00 |"),
            "{text}"
        );
        assert!(!text.contains("| sent | 75 |"));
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
