//! Two records of an image compared (`cargo fw compare`): what grew and
//! shrank in memory ([`crate::growth`]), each stack's bound and its
//! deepest chain, the interrupt table's entries, the gates' verdicts, the
//! panic sites, indirect sites and copies on repeated paths that came and
//! went, the futures that grew, came or went and the values copied in a
//! poll that came and went; as text, and as a page with both columns. The build's steps are
//! shown as figures and left out of whether the two are the same.
//!
//! A site is known across the builds by what does not move with the code
//! around it: a panic site by its layer, caller and entry; an indirect
//! site by its root and function; a copy by its caller, its bytes and its
//! source file. The same key twice is counted twice.

use std::collections::BTreeMap;

use crate::copies::Repeated;
use crate::futures::VALUE_BYTES;
use crate::page::{STYLE, bars, escape, finding_text, grouped, named, short, task_profiles};
use crate::stack::RootProfile;
use crate::{Analysis, Analyzed, CheckedElf, Part, Pass, Report, Verdict};

/// A gate's verdict, read for the comparison.
fn verdict(verdict: &Verdict) -> String {
    match verdict {
        Verdict::Passed(Pass::Holds) => "passed".to_owned(),
        Verdict::Passed(Pass::NotApplicable(why)) => format!("not applicable: {why}"),
        Verdict::Refused(finding) => format!("refused: {}", finding_text(finding)),
        Verdict::ReportOnly(finding) => format!("report only: {}", finding_text(finding)),
    }
}

fn elf_name(elf: CheckedElf) -> &'static str {
    match elf {
        CheckedElf::Runtime => "runtime",
        CheckedElf::Bootstrap => "bootstrap",
    }
}

/// One thing in the base, the head, or both, by its name.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Changed<T> {
    pub name: String,
    pub base: Option<T>,
    pub head: Option<T>,
}

/// What came and went between the two, by key, counted.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Came {
    pub new: Vec<(String, usize)>,
    pub gone: Vec<(String, usize)>,
}

impl Came {
    fn of(base: Vec<String>, head: Vec<String>) -> Self {
        let mut counts: BTreeMap<String, (usize, usize)> = BTreeMap::new();
        for key in base {
            let count = counts.entry(key).or_default();
            count.0 = count.0.saturating_add(1);
        }
        for key in head {
            let count = counts.entry(key).or_default();
            count.1 = count.1.saturating_add(1);
        }
        let mut came = Self::default();
        for (key, (base, head)) in counts {
            match head.cmp(&base) {
                std::cmp::Ordering::Greater => came.new.push((key, head.saturating_sub(base))),
                std::cmp::Ordering::Less => came.gone.push((key, base.saturating_sub(head))),
                std::cmp::Ordering::Equal => {}
            }
        }
        came
    }

    fn is_empty(&self) -> bool {
        self.new.is_empty() && self.gone.is_empty()
    }
}

/// A stack's bound: its bytes and whether it is proven.
pub type Bound = (u64, bool);

/// The two records compared.
pub struct Comparison {
    /// The memory's growth, or why the two do not compare in memory.
    pub memory: std::result::Result<(crate::growth::Verdict, i128, String), String>,
    /// The gates whose verdict differs.
    pub gates: Vec<Changed<String>>,
    /// The stacks whose bound differs.
    pub stacks: Vec<Changed<Bound>>,
    /// The task roots whose deepest chain differs: each step's function
    /// and frame.
    pub chains: Vec<Changed<Vec<(String, u64)>>>,
    pub interrupts: Came,
    pub panics: Came,
    pub indirect: Came,
    pub copies: Came,
    /// The futures of at least [`VALUE_BYTES`] on either side whose size
    /// differs, new ones and gone ones, by name.
    pub futures: Vec<Changed<u64>>,
    /// The values copied in a poll, by the poll's future, their bytes and
    /// what each is read as.
    pub values: Came,
    /// Each step's time in milliseconds, in the head's order then the
    /// base's own.
    pub steps: Vec<Changed<u64>>,
}

impl Comparison {
    /// Whether the two records are the same but for their times.
    pub fn same(&self) -> bool {
        matches!(&self.memory, Ok((crate::growth::Verdict::Same, _, _)))
            && self.gates.is_empty()
            && self.stacks.is_empty()
            && self.chains.is_empty()
            && self.interrupts.is_empty()
            && self.panics.is_empty()
            && self.indirect.is_empty()
            && self.copies.is_empty()
            && self.futures.is_empty()
            && self.values.is_empty()
    }
}

fn analyzed(report: &Report) -> Option<&Analyzed> {
    match &report.analysis {
        Analysis::Analyzed(analyzed) => Some(analyzed),
        Analysis::NotAnalyzed { .. } => None,
    }
}

/// Pairs of `base` and `head` by name, in `head`'s order and then the
/// names only `base` has, those that differ.
fn changed<T: PartialEq + Clone>(base: &[(String, T)], head: &[(String, T)]) -> Vec<Changed<T>> {
    let find = |list: &[(String, T)], name: &str| {
        list.iter()
            .find(|(known, _)| known == name)
            .map(|(_, value)| value.clone())
    };
    let mut out = Vec::new();
    for (name, value) in head {
        let before = find(base, name);
        if before.as_ref() != Some(value) {
            out.push(Changed {
                name: name.clone(),
                base: before,
                head: Some(value.clone()),
            });
        }
    }
    for (name, value) in base {
        if find(head, name).is_none() {
            out.push(Changed {
                name: name.clone(),
                base: Some(value.clone()),
                head: None,
            });
        }
    }
    out
}

fn gates(report: &Report) -> Vec<(String, String)> {
    analyzed(report).map_or_else(Vec::new, |analyzed| {
        analyzed
            .gates
            .iter()
            .map(|gate| {
                (
                    format!("{} {}", elf_name(gate.elf), gate.check),
                    verdict(&gate.verdict),
                )
            })
            .collect()
    })
}

fn stacks(report: &Report) -> Vec<(String, Bound)> {
    report
        .memory
        .elfs
        .iter()
        .flat_map(|(elf, measured)| {
            measured
                .bounds
                .iter()
                .map(move |(name, bound)| (format!("{elf} {name}"), (bound.bytes, bound.complete)))
        })
        .collect()
}

fn chains(report: &Report) -> Vec<(String, Vec<(String, u64)>)> {
    analyzed(report).map_or_else(Vec::new, |analyzed| {
        task_profiles(analyzed)
            .into_iter()
            .filter_map(|profile| match profile {
                RootProfile::Read { label, worst, .. } => Some((
                    label.clone(),
                    worst
                        .steps
                        .iter()
                        .map(|step| (step.function.clone(), step.frame))
                        .collect(),
                )),
                RootProfile::Differs { .. } => None,
            })
            .collect()
    })
}

fn keys(report: &Report, key: impl Fn(&Part) -> Vec<String>) -> Vec<String> {
    analyzed(report).map_or_else(Vec::new, |analyzed| {
        analyzed.parts.iter().flat_map(key).collect()
    })
}

fn interrupt_keys(part: &Part) -> Vec<String> {
    match part {
        Part::InterruptStack { stack } => stack
            .classes
            .entries
            .iter()
            .map(|entry| {
                format!(
                    "{}: {} (hart {}, level {}, {})",
                    entry.handler, entry.entry, entry.core, entry.level, entry.class
                )
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn panic_keys(part: &Part) -> Vec<String> {
    match part {
        Part::Panics { elf, panics } => panics
            .sites
            .iter()
            .map(|site| {
                format!(
                    "{} {}: {} in {}",
                    elf_name(*elf),
                    site.class,
                    site.entry,
                    site.caller
                )
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn indirect_keys(part: &Part) -> Vec<String> {
    match part {
        Part::IndirectSites { elf, sites } => sites
            .roots
            .iter()
            .flat_map(|root| {
                root.sites.iter().map(move |site| {
                    format!("{} {}: {}", elf_name(*elf), root.label, site.function)
                })
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn copy_keys(part: &Part) -> Vec<String> {
    match part {
        Part::Copies { copies } => copies
            .sites
            .iter()
            .filter(|site| matches!(site.repeated, Repeated::Yes { .. }))
            .map(|site| {
                format!(
                    "{}: {} bytes at {}",
                    site.caller.name,
                    site.bytes
                        .map_or_else(|| "unknown".to_owned(), |bytes| bytes.to_string()),
                    site.source.first().map_or("", |line| file_of(line))
                )
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// Every future of `report`, by name, with its size.
fn futures(report: &Report) -> Vec<(String, u64)> {
    analyzed(report)
        .into_iter()
        .flat_map(|analyzed| analyzed.parts.iter())
        .flat_map(|part| match part {
            Part::Futures { futures } => futures
                .futures
                .iter()
                .map(|future| (future.name.clone(), future.bytes))
                .collect(),
            _ => Vec::new(),
        })
        .collect()
}

/// The futures whose size differs, by name, where either side's is at
/// least [`VALUE_BYTES`].
fn futures_changed(base: &Report, head: &Report) -> Vec<Changed<u64>> {
    changed(&futures(base), &futures(head))
        .into_iter()
        .filter(|future| {
            future.base.unwrap_or(0) >= VALUE_BYTES || future.head.unwrap_or(0) >= VALUE_BYTES
        })
        .collect()
}

fn value_keys(part: &Part) -> Vec<String> {
    match part {
        Part::Futures { futures } => futures
            .values
            .iter()
            .map(|value| {
                format!(
                    "{}: {} bytes, {}",
                    value.poll,
                    value.bytes,
                    value.reading.text()
                )
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// A source line's file: `path:line` without its line, which moves with
/// any edit above it.
fn file_of(line: &str) -> &str {
    match line.rsplit_once(':') {
        Some((file, number))
            if !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()) =>
        {
            file
        }
        _ => line,
    }
}

fn steps(report: &Report) -> Vec<(String, u64)> {
    report
        .steps
        .iter()
        .map(|step| {
            (
                step.name.clone(),
                u64::try_from(step.took.as_millis()).unwrap_or(u64::MAX),
            )
        })
        .collect()
}

/// `base` and `head` compared.
pub fn compare(base: &Report, head: &Report) -> Comparison {
    let (base_steps, head_steps) = (steps(base), steps(head));
    // A step's name may repeat (a cold build runs cargo twice): the n-th of
    // a name in the head stands beside the n-th in the base.
    let nth = |list: &[(String, u64)], name: &str, n: usize| {
        list.iter()
            .filter(|(known, _)| known == name)
            .nth(n)
            .map(|(_, ms)| *ms)
    };
    let seen_before = |list: &[(String, u64)], at: usize, name: &str| {
        list.iter()
            .take(at)
            .filter(|(known, _)| known == name)
            .count()
    };
    let mut steps_changed = Vec::new();
    for (at, (name, after)) in head_steps.iter().enumerate() {
        steps_changed.push(Changed {
            name: name.clone(),
            base: nth(&base_steps, name, seen_before(&head_steps, at, name)),
            head: Some(*after),
        });
    }
    for (at, (name, before)) in base_steps.iter().enumerate() {
        if nth(&head_steps, name, seen_before(&base_steps, at, name)).is_none() {
            steps_changed.push(Changed {
                name: name.clone(),
                base: Some(*before),
                head: None,
            });
        }
    }
    Comparison {
        memory: crate::growth::compare(base, head).map_err(|error| error.to_string()),
        gates: changed(&gates(base), &gates(head)),
        stacks: changed(&stacks(base), &stacks(head)),
        chains: changed(&chains(base), &chains(head)),
        interrupts: Came::of(keys(base, interrupt_keys), keys(head, interrupt_keys)),
        panics: Came::of(keys(base, panic_keys), keys(head, panic_keys)),
        indirect: Came::of(keys(base, indirect_keys), keys(head, indirect_keys)),
        copies: Came::of(keys(base, copy_keys), keys(head, copy_keys)),
        futures: futures_changed(base, head),
        values: Came::of(keys(base, value_keys), keys(head, value_keys)),
        steps: steps_changed,
    }
}

fn or_none<T>(value: Option<&T>, show: impl Fn(&T) -> String) -> String {
    value.map_or_else(|| "none".to_owned(), show)
}

fn bound_text(bound: &Bound) -> String {
    format!("{}{}", bound.0, if bound.1 { "" } else { " + ?" })
}

fn signed(base: u64, head: u64) -> String {
    if head >= base {
        format!("+{}", head.saturating_sub(base))
    } else {
        format!("-{}", base.saturating_sub(head))
    }
}

fn came_text(out: &mut String, title: &str, came: &Came) {
    push_line!(out, "\n## {title}");
    if came.is_empty() {
        push_line!(out, "no change");
        return;
    }
    for (key, count) in &came.new {
        push_line!(out, "new ({count}): {key}");
    }
    for (key, count) in &came.gone {
        push_line!(out, "gone ({count}): {key}");
    }
}

impl Comparison {
    /// The comparison as text.
    pub fn render(&self, base: &Report, head: &Report) -> String {
        let mut out = String::new();
        push_line!(
            out,
            "# {}: {} → {}",
            head.provenance.package,
            base.provenance.build(),
            head.provenance.build()
        );
        push_line!(out, "\n## Memory");
        match &self.memory {
            Ok((verdict, code, text)) => {
                push_line!(out, "net code growth {code:+} B; {verdict}");
                out.push_str(text);
            }
            Err(why) => push_line!(out, "not compared: {why}"),
        }
        push_line!(out, "\n## Gates");
        if self.gates.is_empty() {
            push_line!(out, "no change");
        }
        for gate in &self.gates {
            push_line!(
                out,
                "{}: {} → {}",
                gate.name,
                or_none(gate.base.as_ref(), Clone::clone),
                or_none(gate.head.as_ref(), Clone::clone)
            );
        }
        push_line!(out, "\n## Stacks");
        if self.stacks.is_empty() {
            push_line!(out, "no change");
        }
        for stack in &self.stacks {
            push_line!(
                out,
                "{}: {} → {}",
                stack.name,
                or_none(stack.base.as_ref(), bound_text),
                or_none(stack.head.as_ref(), bound_text)
            );
        }
        for chain in &self.chains {
            push_line!(out, "deepest chain of {}:", chain.name);
            for (side, steps) in [("base", &chain.base), ("head", &chain.head)] {
                let shown = steps.as_ref().map_or_else(
                    || "none".to_owned(),
                    |steps| {
                        steps
                            .iter()
                            .map(|(function, frame)| format!("{} ({frame})", short(function, 60)))
                            .collect::<Vec<_>>()
                            .join(" → ")
                    },
                );
                push_line!(out, "  {side}: {shown}");
            }
        }
        came_text(&mut out, "Interrupt table", &self.interrupts);
        came_text(&mut out, "Panic sites", &self.panics);
        came_text(&mut out, "Indirect sites", &self.indirect);
        came_text(&mut out, "Copies on repeated paths", &self.copies);
        push_line!(out, "\n## Futures of at least {VALUE_BYTES} bytes");
        if self.futures.is_empty() {
            push_line!(out, "no change");
        }
        for future in &self.futures {
            let bytes = |bytes: &u64| bytes.to_string();
            push_line!(
                out,
                "{}: {} → {}",
                future.name,
                or_none(future.base.as_ref(), bytes),
                or_none(future.head.as_ref(), bytes)
            );
        }
        came_text(&mut out, "Values copied in a poll", &self.values);
        push_line!(out, "\n## Steps (ms; not compared)");
        for step in &self.steps {
            let shown = |ms: Option<&u64>| or_none(ms, ToString::to_string);
            push_line!(
                out,
                "{}: {} → {}",
                step.name,
                shown(step.base.as_ref()),
                shown(step.head.as_ref())
            );
        }
        push_line!(
            out,
            "\noverall: {}",
            if self.same() { "same" } else { "differs" }
        );
        out
    }

    /// The comparison as a page with both columns.
    pub fn page(&self, base: &Report, head: &Report) -> String {
        let mut out = String::new();
        out.push_str(&format!(
            "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>{}: two builds</title><style>{STYLE}</style></head><body><main>\
             <h1>{}</h1><div class=\"meta\">base <code>{}</code> · head <code>{}</code> · {}</div>",
            escape(&head.provenance.package),
            escape(&head.provenance.package),
            escape(&base.provenance.build()),
            escape(&head.provenance.build()),
            if self.same() {
                "<b class=\"good\">same but for the times</b>"
            } else {
                "<b class=\"warn\">differs</b>"
            },
        ));
        self.memory_page(&mut out, base, head);
        out.push_str("<h2>Gates</h2>");
        side_table(
            &mut out,
            &self.gates,
            |verdict| escape(verdict),
            None::<fn(&String, &String) -> String>,
        );
        out.push_str("<h2>Stacks</h2>");
        side_table(
            &mut out,
            &self.stacks,
            |bound| grouped(bound.0) + if bound.1 { "" } else { " + ?" },
            Some(|base: &Bound, head: &Bound| signed(base.0, head.0)),
        );
        for chain in &self.chains {
            out.push_str(&format!(
                "<h3>{}: the deepest chain (bytes)</h3><div class=\"two\">",
                escape(&chain.name)
            ));
            for (side, steps) in [("base", &chain.base), ("head", &chain.head)] {
                out.push_str(&format!("<div><h3>{side}</h3>"));
                let rows: Vec<(String, u64, String)> = steps
                    .iter()
                    .flatten()
                    .map(|(function, frame)| (named(function, 50), *frame, short(function, 60)))
                    .collect();
                out.push_str(&bars(&rows, "bytes"));
                out.push_str("</div>");
            }
            out.push_str("</div>");
        }
        out.push_str(&format!(
            "<h2>Futures of at least {} bytes</h2>",
            grouped(VALUE_BYTES)
        ));
        side_table(
            &mut out,
            &self.futures,
            |bytes| grouped(*bytes),
            Some(|base: &u64, head: &u64| signed(*base, *head)),
        );
        for (title, came) in [
            ("Interrupt table", &self.interrupts),
            ("Panic sites", &self.panics),
            ("Indirect sites", &self.indirect),
            ("Copies on repeated paths", &self.copies),
            ("Values copied in a poll", &self.values),
        ] {
            out.push_str(&format!("<h2>{title}</h2>"));
            if came.is_empty() {
                out.push_str("<div class=\"meta\">no change</div>");
                continue;
            }
            out.push_str("<div class=\"two\"><div><h3>gone (in the base only)</h3><table><tbody>");
            for (key, count) in &came.gone {
                out.push_str(&format!(
                    "<tr><td>{}</td><td class=\"n\">{count}</td></tr>",
                    named(key, 400)
                ));
            }
            out.push_str(
                "</tbody></table></div><div><h3>new (in the head only)</h3><table><tbody>",
            );
            for (key, count) in &came.new {
                out.push_str(&format!(
                    "<tr><td>{}</td><td class=\"n\">{count}</td></tr>",
                    named(key, 400)
                ));
            }
            out.push_str("</tbody></table></div></div>");
        }
        out.push_str("<h2>The build's steps</h2><div class=\"meta\">Milliseconds; figures, not compared.</div><table><thead><tr><th>step</th><th class=\"n\">base</th><th class=\"n\">head</th><th class=\"n\">change</th></tr></thead><tbody>");
        for step in &self.steps {
            let ms = |ms: Option<&u64>| ms.map_or_else(|| "—".to_owned(), |ms| grouped(*ms));
            let change = match (step.base, step.head) {
                (Some(base), Some(head)) => signed(base, head),
                _ => "—".to_owned(),
            };
            out.push_str(&format!(
                "<tr><td>{}</td><td class=\"n\">{}</td><td class=\"n\">{}</td><td class=\"n\">{change}</td></tr>",
                escape(&step.name),
                ms(step.base.as_ref()),
                ms(step.head.as_ref())
            ));
        }
        out.push_str("</tbody></table></main></body></html>\n");
        out
    }

    fn memory_page(&self, out: &mut String, base: &Report, head: &Report) {
        out.push_str("<h2>Memory</h2>");
        if let Err(why) = &self.memory {
            out.push_str(&format!(
                "<div class=\"note\"><b>Not compared.</b> {}</div>",
                escape(why)
            ));
            return;
        }
        let sections = |report: &Report| -> BTreeMap<String, u64> {
            report
                .memory
                .elfs
                .iter()
                .flat_map(|(elf, measured)| {
                    measured
                        .sections
                        .iter()
                        .map(move |(name, section)| (format!("{elf} {name}"), section.bytes))
                })
                .collect()
        };
        let (before, after) = (sections(base), sections(head));
        let mut names: Vec<&String> = before.keys().chain(after.keys()).collect();
        names.sort();
        names.dedup();
        out.push_str("<table><thead><tr><th>section</th><th class=\"n\">base</th><th class=\"n\">head</th><th class=\"n\">change</th></tr></thead><tbody>");
        let mut unchanged: usize = 0;
        for name in names {
            let (b, h) = (
                before.get(name).copied().unwrap_or(0),
                after.get(name).copied().unwrap_or(0),
            );
            if b == h {
                unchanged = unchanged.saturating_add(1);
                continue;
            }
            out.push_str(&format!(
                "<tr><td><code>{}</code></td><td class=\"n\">{}</td><td class=\"n\">{}</td><td class=\"n {}\">{}</td></tr>",
                escape(name),
                grouped(b),
                grouped(h),
                if h > b { "warn" } else { "good" },
                signed(b, h)
            ));
        }
        out.push_str(&format!(
            "</tbody></table><div class=\"meta\">{unchanged} sections the same. The whole growth report, types, frames and bounds included, is the text's.</div>"
        ));
    }
}

/// A table of what changed, base beside head, with the change where
/// `delta` gives one.
fn side_table<T>(
    out: &mut String,
    rows: &[Changed<T>],
    show: impl Fn(&T) -> String,
    delta: Option<impl Fn(&T, &T) -> String>,
) {
    if rows.is_empty() {
        out.push_str("<div class=\"meta\">no change</div>");
        return;
    }
    out.push_str("<table><thead><tr><th></th><th>base</th><th>head</th>");
    if delta.is_some() {
        out.push_str("<th class=\"n\">change</th>");
    }
    out.push_str("</tr></thead><tbody>");
    for row in rows {
        let side = |value: Option<&T>| value.map_or_else(|| "—".to_owned(), &show);
        out.push_str(&format!(
            "<tr><th>{}</th><td>{}</td><td>{}</td>",
            escape(&row.name),
            side(row.base.as_ref()),
            side(row.head.as_ref())
        ));
        if let Some(delta) = &delta {
            let change = match (&row.base, &row.head) {
                (Some(base), Some(head)) => delta(base, head),
                _ => "—".to_owned(),
            };
            out.push_str(&format!("<td class=\"n\">{change}</td>"));
        }
        out.push_str("</tr>");
    }
    out.push_str("</tbody></table>");
}

#[cfg(test)]
mod tests;
