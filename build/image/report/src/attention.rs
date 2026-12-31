//! What of an image calls for attention, computed from its record alone: what is to be mended, what
//! stands near its limit, and what costs most. The page begins with it, and the index counts the
//! first two.

use std::collections::BTreeMap;

use crate::copies::{CopySite, Repeated};
use crate::page::{grouped, kib};
use crate::panics::{Budgeted, PanicSite, Panics};
use crate::{Analyzed, CheckedElf, Part, Report, Verdict};

/// How pressing a row is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum State {
    Bad,
    Warn,
    Told,
}

/// One thing that calls for attention.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Row {
    pub state: State,
    /// A sentence with its figure and its limit, plain text.
    pub says: String,
    /// The function it is of, by its whole name.
    pub function: Option<String>,
    /// The lines it lies at, the innermost first.
    pub source: Vec<String>,
    /// The place of the page that has all of its kind.
    pub section: String,
}

impl Row {
    /// The row that says `says` of what `section` has.
    pub fn new(state: State, says: impl Into<String>, section: impl Into<String>) -> Self {
        Self {
            state,
            says: says.into(),
            function: None,
            source: Vec::new(),
            section: section.into(),
        }
    }

    fn of(self, function: &str) -> Self {
        Self {
            function: Some(function.to_owned()),
            ..self
        }
    }
}

/// The rows of one kind.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Kind {
    pub title: &'static str,
    /// What is said where it has no row.
    pub none: &'static str,
    /// The most pressing first.
    pub rows: Vec<Row>,
}

/// The name of the panics' check among the gates.
const PANICS: &str = "panics";

/// So many of each sort stand among what costs most.
const DEAREST: usize = 3;

/// Whether `value` stands at nine tenths of `limit` or more.
fn near(value: u64, limit: u64) -> bool {
    value.saturating_mul(10) >= limit.saturating_mul(9)
}

/// `value` of `limit` in whole per cent.
fn share(value: u64, limit: u64) -> u64 {
    value.saturating_mul(100).checked_div(limit).unwrap_or(0)
}

/// What stands at `value` against `limit`.
fn against(value: u64, limit: u64) -> State {
    if value > limit {
        State::Bad
    } else {
        State::Warn
    }
}

/// `count` of `one`, which more than one are `many`.
fn counted(count: usize, one: &str, many: &str) -> String {
    match count {
        1 => format!("1 {one}"),
        count => format!("{count} {many}"),
    }
}

/// What calls for attention in `report`: to mend, near its limit, and what costs most.
pub fn of(report: &Report) -> [Kind; 3] {
    let analyzed = &report.analysis;
    [
        Kind {
            title: "To mend",
            none: "Nothing to mend: every check passed, and none warns.",
            rows: to_mend(analyzed),
        },
        Kind {
            title: "Near its limit",
            none: "Nothing stands at nine tenths of its limit.",
            rows: near_limit(analyzed),
        },
        Kind {
            title: "What costs most",
            none: "The record names no copy, frame, future or function.",
            rows: dearest(analyzed),
        },
    ]
}

/// The calls that panic above the budget of their layer, or of the hardware contexts, by the
/// function that holds them.
fn panics(elf: CheckedElf, panics: &Panics) -> Vec<Row> {
    let is_over = |budgeted: &Budgeted| budgeted.sites > budgeted.budget;
    let from_hardware = |site: &PanicSite| {
        let hardware = panics.roots.iter().filter(|root| root.hardware);
        hardware
            .into_iter()
            .any(|root| site.roots.contains(&root.label))
    };
    let mut sites = BTreeMap::<_, usize>::new();
    for site in &panics.sites {
        let mut layers = panics
            .layers
            .iter()
            .filter(|layer| layer.name == site.class);
        if layers.any(is_over) || (is_over(&panics.hardware) && from_hardware(site)) {
            let count = sites.entry((&site.caller, &site.entry)).or_default();
            *count = count.saturating_add(1);
        }
    }
    let rows = sites.into_iter().map(|((caller, entry), count)| {
        let calls = counted(count, "call that panics", "calls that panic");
        let entry = crate::page::short(entry, 64);
        let says = format!("{calls}, of {entry}, in the {}", elf.name());
        Row::new(State::Bad, says, "panics").of(caller)
    });
    rows.collect()
}

fn to_mend(analyzed: &Analyzed) -> Vec<Row> {
    let of_panics = |elf| {
        analyzed.parts.iter().find_map(|part| match part {
            Part::Panics {
                elf: of,
                panics: found,
            } if *of == elf => Some(panics(elf, found)),
            _ => None,
        })
    };
    let (mut refused, mut reported) = (Vec::new(), Vec::new());
    for elf in [CheckedElf::Runtime, CheckedElf::Bootstrap] {
        let mut by_function = of_panics(elf).unwrap_or_default();
        for gate in analyzed.gates.iter().filter(|gate| gate.elf == elf) {
            // Its sites stand by their functions, which say more.
            if gate.check == PANICS && !by_function.is_empty() {
                continue;
            }
            let row = |state, did: &str, why| {
                let why = crate::page::finding_text(why);
                let says = format!(
                    "The {} check of the {} {did}: {why}",
                    gate.check,
                    elf.name()
                );
                Row::new(state, says, "gates")
            };
            match &gate.verdict {
                Verdict::Passed(_) => {}
                Verdict::Refused(why) => {
                    refused.push(row(State::Bad, "refuses the image", why));
                }
                Verdict::ReportOnly(why) => {
                    reported.push(row(State::Warn, "is not held, and is reported only", why));
                }
            }
        }
        refused.append(&mut by_function);
    }
    refused.append(&mut reported);
    let warnings = analyzed.warnings.iter();
    refused.extend(warnings.map(|warning| Row::new(State::Warn, warning.as_str(), "warnings")));
    refused
}

/// The copies that a root reaches, which the limit is for, each line of a function once.
fn reached<'a>(sites: &'a [CopySite]) -> Vec<(u32, &'a CopySite)> {
    let mut found: Vec<(u32, &'a CopySite)> = Vec::new();
    for site in sites.iter().filter(|site| !site.roots.is_empty()) {
        let Some(bytes) = site.bytes else { continue };
        let is_known = found.iter().any(|(known, other)| {
            (*known, &other.caller.name, &other.source) == (bytes, &site.caller.name, &site.source)
        });
        if !is_known {
            found.push((bytes, site));
        }
    }
    found.sort_by_key(|(bytes, site)| (std::cmp::Reverse(*bytes), site.source.first()));
    found
}

fn copy(state: State, says: String, site: &CopySite) -> Row {
    Row {
        source: site.source.clone(),
        ..Row::new(state, says, "copies").of(&site.caller.name)
    }
}

/// The first of each sort, then the second of each, and so on.
fn in_turn(sorts: Vec<Vec<Row>>) -> Vec<Row> {
    let mut sorts: Vec<_> = sorts.into_iter().map(Vec::into_iter).collect();
    let mut rows = Vec::new();
    loop {
        let before = rows.len();
        rows.extend(sorts.iter_mut().filter_map(Iterator::next));
        if rows.len() == before {
            return rows;
        }
    }
}

fn near_limit(analyzed: &Analyzed) -> Vec<Row> {
    let (mut memory, mut frames, mut copies, mut futures) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let mut unknown = Vec::new();
    for part in &analyzed.parts {
        match part {
            Part::InterruptStack { stack } => {
                let Some(data) = &stack.data else { continue };
                if near(data.sram_placed, data.sram_usable) {
                    memory.push(Row::new(
                        against(data.sram_placed, data.sram_usable),
                        format!(
                            "The SRAM holds {} of {}, {} %",
                            kib(data.sram_placed),
                            kib(data.sram_usable),
                            share(data.sram_placed, data.sram_usable)
                        ),
                        "memory",
                    ));
                }
            }
            Part::Frames { frames: found, .. } => {
                for frame in found
                    .listed
                    .iter()
                    .filter(|frame| near(frame.bytes, found.limit))
                {
                    let says = format!(
                        "A frame of {} octets, {} % of the {} that one may have{}",
                        grouped(frame.bytes),
                        share(frame.bytes, found.limit),
                        grouped(found.limit),
                        if frame.excepted {
                            ", by an exception"
                        } else {
                            ""
                        }
                    );
                    let row = Row::new(against(frame.bytes, found.limit), says, "frames");
                    frames.push(row.of(&frame.function));
                }
            }
            Part::Copies { copies: found } => {
                let limit = u64::from(found.limit);
                for (bytes, site) in reached(&found.sites) {
                    let bytes = u64::from(bytes);
                    if near(bytes, limit) {
                        let says = format!(
                            "A copy of {} octets, {} % of the {} that one may have",
                            grouped(bytes),
                            share(bytes, limit),
                            grouped(limit)
                        );
                        copies.push(copy(against(bytes, limit), says, site));
                    }
                }
                let sizeless = found
                    .sites
                    .iter()
                    .filter(|site| site.bytes.is_none())
                    .count();
                if sizeless > 0 {
                    unknown.push(Row::new(
                        State::Told,
                        format!(
                            "{} of a size that the analysis does not know: none of them is held against the {}",
                            counted(sizeless, "copy", "copies"),
                            grouped(limit)
                        ),
                        "copies",
                    ));
                }
            }
            Part::Futures { futures: found } => {
                for future in found
                    .futures
                    .iter()
                    .filter(|future| near(future.own(), found.own_limit))
                {
                    let says = format!(
                        "A future that holds {} octets of its own across a wait, {} % of the {} that one may",
                        grouped(future.own()),
                        share(future.own(), found.own_limit),
                        grouped(found.own_limit)
                    );
                    let row = Row::new(against(future.own(), found.own_limit), says, "futures");
                    futures.push(row.of(&future.name));
                }
            }
            _ => {}
        }
    }
    let mut rows = in_turn(vec![memory, frames, copies, futures]);
    rows.sort_by_key(|row| row.state != State::Bad);
    rows.extend(unknown);
    rows
}

/// The labels of the interrupt levels that run a task between the handlers and the application.
fn level_tasks(analyzed: &Analyzed) -> Vec<String> {
    let mut labels = Vec::new();
    for part in &analyzed.parts {
        if let Part::InterruptStack { stack } = part {
            let tasks = stack
                .classes
                .entries
                .iter()
                .filter(|entry| entry.class == "level task");
            labels.extend(tasks.map(|entry| format!("hart{}-P{}", entry.core, entry.level)));
        }
    }
    labels
}

/// The largest of each sort that do not stand near a limit already.
fn dearest(analyzed: &Analyzed) -> Vec<Row> {
    let levels = level_tasks(analyzed);
    let (mut copies, mut frames, mut futures, mut functions) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for part in &analyzed.parts {
        match part {
            Part::Copies { copies: found } => {
                let limit = u64::from(found.limit);
                let repeated = reached(&found.sites).into_iter().filter(|(bytes, site)| {
                    !near(u64::from(*bytes), limit)
                        && matches!(site.repeated, Repeated::Yes { .. })
                        && site.roots.iter().any(|root| levels.contains(root))
                });
                copies.extend(repeated.map(|(bytes, site)| {
                    let says = format!(
                        "A copy of {} octets in a loop of a level's task",
                        grouped(u64::from(bytes))
                    );
                    (u64::from(bytes), copy(State::Told, says, site))
                }));
            }
            Part::Frames { frames: found, .. } => {
                let small = found
                    .listed
                    .iter()
                    .filter(|frame| !near(frame.bytes, found.limit));
                frames.extend(small.map(|frame| {
                    let says = format!("A frame of {} octets", grouped(frame.bytes));
                    let row = Row::new(State::Told, says, "frames").of(&frame.function);
                    (frame.bytes, row)
                }));
            }
            Part::Futures { futures: found } => {
                let small = found
                    .futures
                    .iter()
                    .filter(|future| !near(future.own(), found.own_limit) && future.own() > 0);
                futures.extend(small.map(|future| {
                    let says = format!(
                        "A future that holds {} octets of its own across a wait, {} in all",
                        grouped(future.own()),
                        grouped(future.bytes)
                    );
                    let row = Row::new(State::Told, says, "futures").of(&future.name);
                    (future.own(), row)
                }));
            }
            Part::Generics { generics } => {
                functions.extend(generics.largest.iter().map(|found| {
                    let instances = usize::try_from(found.code.instances).unwrap_or(usize::MAX);
                    let says = format!(
                        "{} octets of code in {}",
                        grouped(found.code.bytes),
                        counted(instances, "function", "instances of a function")
                    );
                    let row = Row::new(State::Told, says, "functions").of(&found.name);
                    (found.code.bytes, row)
                }));
            }
            _ => {}
        }
    }
    let largest = |mut rows: Vec<(u64, Row)>| -> Vec<Row> {
        rows.sort_by_key(|(bytes, _)| std::cmp::Reverse(*bytes));
        rows.into_iter().take(DEAREST).map(|(_, row)| row).collect()
    };
    in_turn([copies, frames, futures, functions].map(largest).into())
}

#[cfg(test)]
mod tests;
